//! Newton-Raphson iteration on the assembled MNA system.

use crate::circuit::{Circuit, LoadParams, VarKind};
use crate::integrate::{Integrator, States};
use crate::matrix::LinearError;

use super::{AnalysisError, Options};

/// Per-call settings.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NrParams {
    pub load: LoadParams,
    pub max_iter: usize,
    /// Limit node-voltage updates to this size (damped Newton), if set.
    pub damping: Option<f64>,
    /// Modified Newton: the integration coefficient (`Integrator::ag0`) of
    /// this solve. When the matrix's last factorisation was made for the
    /// same coefficient it is reused, and kept while the iteration
    /// contracts fast; otherwise (and as soon as it slows) every iteration
    /// factors as in plain Newton. `None`: plain Newton.
    pub lu_tag: Option<f64>,
}

/// Result of a Newton solve.
#[derive(Debug)]
pub(crate) enum NrOutcome {
    Converged(usize),
    NoConvergence,
    Singular(usize),
}

pub(crate) fn singular_error(ckt: &Circuit, var: Option<usize>) -> AnalysisError {
    let name = var
        .and_then(|v| ckt.vars().get(v))
        .map_or_else(|| "unknown".to_string(), |i| i.name.clone());
    AnalysisError::Singular(name)
}

/// What a modified-Newton solve may leave unconverged, as a fraction of
/// the tolerance (see [`NrParams::lu_tag`]).
const TAIL: f64 = 1e-3;

/// Iterate from `x` (variable numbering, `x[0] = 0`) until converged.
pub(crate) fn newton(
    ckt: &mut Circuit,
    x: &mut [f64],
    states: &mut States,
    integ: &Integrator,
    opts: &Options,
    p: NrParams,
) -> NrOutcome {
    if p.lu_tag.is_none() {
        return iterate(ckt, x, states, integ, opts, p, false).0;
    }
    let x0 = x.to_vec();
    match iterate(ckt, x, states, integ, opts, p, true) {
        // An old matrix can stall where a fresh one converges: before the
        // caller cuts the step, try again from the start with plain Newton.
        (NrOutcome::NoConvergence, true) => {
            x.copy_from_slice(&x0);
            iterate(ckt, x, states, integ, opts, p, false).0
        }
        (out, _) => out,
    }
}

/// [`newton`]'s iteration; `reuse` allows the modified-Newton steps of
/// [`NrParams::lu_tag`]. Also says whether any were taken.
fn iterate(
    ckt: &mut Circuit,
    x: &mut [f64],
    states: &mut States,
    integ: &Integrator,
    opts: &Options,
    p: NrParams,
    reuse: bool,
) -> (NrOutcome, bool) {
    let n = x.len();
    let mut rhs = vec![0.0; n];
    let mut lp = p.load;
    lp.gmin = opts.gmin;
    let mut init = lp.init_junctions;
    let same_scale = |t: f64, k: f64| (t - k).abs() <= 1e-12 * k.abs();
    let mut stale = reuse
        && p.lu_tag.is_some_and(|k| {
            ckt.system
                .as_ref()
                .and_then(|s| s.lu_tag())
                .is_some_and(|t| same_scale(t, k))
        });
    let mut ax = if p.lu_tag.is_some() { vec![0.0; n] } else { Vec::new() };
    let mut last_err = f64::INFINITY;
    let mut any_stale = false;
    let mut streak = 0;
    for iter in 0..p.max_iter.max(1) {
        lp.init_junctions = init;
        let limited = ckt.load(x, &mut rhs, &lp, integ, states);
        let was_init = init;
        init = false;
        let system = ckt.system.as_mut().expect("finalized");
        let used_stale = stale && {
            // x + A0^-1 (b - A x): the Newton update with the old matrix.
            system.mul_vec(x, &mut ax);
            let mut r: Vec<f64> = rhs.iter().zip(&ax).map(|(b, a)| b - a).collect();
            let ok = system.solve_with_last_lu(&mut r);
            if ok {
                for i in 1..n {
                    rhs[i] = x[i] + r[i];
                }
            }
            ok
        };
        if !used_stale {
            if let Err(LinearError::Singular(v)) = system.solve(&mut rhs) {
                return (NrOutcome::Singular(v.unwrap_or(0)), any_stale);
            }
            if let Some(k) = p.lu_tag {
                system.tag_lu(k);
            }
        }
        if let Some(dv) = p.damping {
            let max = (1..n)
                .filter(|&i| ckt.vars[i].kind == VarKind::Voltage)
                .map(|i| (rhs[i] - x[i]).abs())
                .fold(0.0, f64::max);
            if max > dv {
                let a = dv / max;
                for i in 1..n {
                    rhs[i] = x[i] + a * (rhs[i] - x[i]);
                }
            }
        }
        // Largest update relative to its tolerance: converged at or below 1.
        let mut err: f64 = 0.0;
        for i in 1..n {
            let (new, old) = (rhs[i], x[i]);
            let abs = if ckt.vars[i].kind == VarKind::Voltage {
                opts.vntol
            } else {
                opts.abstol
            };
            err = err.max((new - old).abs() / (opts.reltol * new.abs().max(old.abs()) + abs));
        }
        let mut converged = !limited && !was_init && iter > 0 && err <= 1.0;
        if used_stale {
            any_stale = true;
            streak += 1;
            // An old matrix converges linearly, at the rate `rho`: what is
            // left after this update is about `rho / (1 - rho)` of it. Stop
            // only when that is a thousandth of the tolerance: plain
            // Newton's last update leaves far less, and a tolerance-sized
            // remainder in every step adds up along a waveform. Factor from
            // the next iteration on once the rate slows past one half.
            let rho = err / last_err;
            // (0 / 0 when nothing moved twice: treat as slow.)
            if rho.is_nan() || rho >= 0.5 {
                converged = false;
                stale = false;
            } else if rho / (1.0 - rho) * err > TAIL {
                converged = false;
            }
            // Several in a row: factor once, so the end is quadratic.
            if streak >= 4 {
                stale = false;
            }
        }
        last_err = err;
        x.copy_from_slice(&rhs);
        x[0] = 0.0;
        if converged {
            return (NrOutcome::Converged(iter + 1), any_stale);
        }
    }
    (NrOutcome::NoConvergence, any_stale)
}
