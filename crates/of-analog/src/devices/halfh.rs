//! One channel of a bipolar half-H driver (TI L293D class): a TTL input,
//! a shared enable, and a totem-pole output with a pseudo-Darlington source
//! and a Darlington sink.
//!
//! Terminals: `a` (input), `en` (enable), `y` (output), `vs` (VCC2, the
//! output supply), `vl` (VCC1, the logic supply) and `g` (ground).
//!
//! Timing runs through three internal state nodes, each a "voltage" in 0..1:
//! - `d` follows the input comparator `σ((V(a) − vth)/w)` with time constant
//!   `td_up` when rising and `td_dn` when falling (the propagation delay);
//! - `r` follows a sharp comparator on `d` with `tt` (the output edge);
//! - `e` follows the enable comparator (gated by VCC1) with `tt`.
//!
//! The output stage is a push-pull follower of the internal level
//! `b = V(g) + r·(V(vs) − V(g))`:
//! - source, `vs → y`: `Ih = lim(Jh(b − V(y)), e·ipk)`, two base-emitter
//!   junctions in series, `Jh(v) = is_h·(exp(v/(2·Vt)) − 1)`;
//! - sink, `y → g`: through `rl` to an internal node `m`, then
//!   `Il = lim(Jl(V(m) − b), e·ipk)`, `Jl(v) = is_l·(exp(v/Vt) − 1)`;
//! - `lim(J, L) = J·L/(√(J² + ε²) + L)` caps either side at the drive limit,
//!   and `e` = 0 turns both off (high impedance).
//!
//! With `r` = 1 the output sits two junction drops below VCC2 (VOH), with
//! `r` = 0 a junction plus `rl·I` above ground (VOL); in between the two
//! followers leave a dead band, so the stage cannot shoot through. Clamp
//! diodes are separate diode devices (the parts bridge adds them).
//!
//! Supply currents: VCC1 draws `icc1_z + e·(r·icc1_h + (1 − r)·icc1_l)` and
//! VCC2 `icc2_z + e·r·icc2_h`, each faded in over the first volt of supply.
//! The inputs draw `−iil·(1 − s) + iih·s` (`s` the input comparator): a
//! floating TTL input pulls itself towards its threshold.

use std::collections::BTreeMap;
use std::ops::{Add, Div, Mul, Neg, Sub};

use crate::circuit::{Device, LoadCtx, Mode, Setup, Var};
use crate::matrix::Slot;

/// Thermal voltage at 300.15 K (V).
const VT: f64 = 0.025_864;
/// Scale of the internal state rows: a 1 µF "capacitor" per state node, so
/// their conductances are about 1 S at microsecond time constants.
const CN: f64 = 1e-6;
/// Width of the comparator on the delay node.
const D_WIDTH: f64 = 0.02;
/// Exponent argument above which junctions continue linearly.
const EXP_MAX: f64 = 40.0;

/// Number of local unknowns: a, en, y, vs, vl, g, d, r, e, m.
const N: usize = 10;
const A: usize = 0;
const EN: usize = 1;
const Y: usize = 2;
const VS: usize = 3;
const VL: usize = 4;
const G: usize = 5;
const D: usize = 6;
const R: usize = 7;
const E: usize = 8;
const M: usize = 9;

/// A value and its derivatives with respect to the local unknowns.
#[derive(Debug, Clone, Copy)]
struct Dual {
    v: f64,
    d: [f64; N],
}

impl Dual {
    fn c(v: f64) -> Self {
        Self { v, d: [0.0; N] }
    }
    fn var(v: f64, k: usize) -> Self {
        let mut d = [0.0; N];
        d[k] = 1.0;
        Self { v, d }
    }
    fn map(self, f: f64, df: f64) -> Self {
        let mut d = self.d;
        for x in &mut d {
            *x *= df;
        }
        Self { v: f, d }
    }
    fn exp_lim(self) -> Self {
        if self.v <= EXP_MAX {
            let e = self.v.exp();
            self.map(e, e)
        } else {
            let e = EXP_MAX.exp();
            self.map(e * (1.0 + self.v - EXP_MAX), e)
        }
    }
    fn sqrt(self) -> Self {
        let s = self.v.sqrt();
        self.map(s, 0.5 / s)
    }
    /// Logistic `1 / (1 + exp(−x))`.
    fn sigmoid(self) -> Self {
        let s = if self.v >= 0.0 {
            1.0 / (1.0 + (-self.v).exp())
        } else {
            let e = self.v.exp();
            e / (1.0 + e)
        };
        self.map(s, s * (1.0 - s))
    }
}

impl Add for Dual {
    type Output = Self;
    fn add(mut self, o: Self) -> Self {
        self.v += o.v;
        for (a, b) in self.d.iter_mut().zip(o.d) {
            *a += b;
        }
        self
    }
}
impl Sub for Dual {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        self + -o
    }
}
impl Neg for Dual {
    type Output = Self;
    fn neg(self) -> Self {
        self.map(-self.v, -1.0)
    }
}
impl Mul for Dual {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        let mut d = [0.0; N];
        for (k, x) in d.iter_mut().enumerate() {
            *x = self.d[k] * o.v + self.v * o.d[k];
        }
        Self { v: self.v * o.v, d }
    }
}
impl Div for Dual {
    type Output = Self;
    fn div(self, o: Self) -> Self {
        let mut d = [0.0; N];
        let o2 = o.v * o.v;
        for (k, x) in d.iter_mut().enumerate() {
            *x = (self.d[k] * o.v - self.v * o.d[k]) / o2;
        }
        Self { v: self.v / o.v, d }
    }
}
impl Mul<f64> for Dual {
    type Output = Self;
    fn mul(self, k: f64) -> Self {
        self.map(self.v * k, k)
    }
}
impl Add<f64> for Dual {
    type Output = Self;
    fn add(mut self, k: f64) -> Self {
        self.v += k;
        self
    }
}

/// Half-H channel parameters (SI units).
#[derive(Debug, Clone, PartialEq)]
pub struct HalfHModel {
    /// Input and enable threshold (V).
    pub vth: f64,
    /// Comparator width (V): the input moves the output from 12 % to 88 %
    /// over ±2 widths.
    pub vw: f64,
    /// Delay node time constant, input rising (s).
    pub td_up: f64,
    /// Delay node time constant, input falling (s).
    pub td_dn: f64,
    /// Edge and enable time constant (s).
    pub tt: f64,
    /// Source junction saturation current (A), two junctions in series.
    pub is_h: f64,
    /// Sink junction saturation current (A).
    pub is_l: f64,
    /// Sink series resistance (Ω).
    pub rl: f64,
    /// Drive limit of each side (A).
    pub ipk: f64,
    /// Input current at 0 V, flowing out of the pin (A, positive).
    pub iil: f64,
    /// Input current when high, into the pin (A).
    pub iih: f64,
    /// Enable input currents (A), this channel's share.
    pub iil_en: f64,
    /// Enable input current when high (A), this channel's share.
    pub iih_en: f64,
    /// VCC1 current, disabled (A).
    pub icc1_z: f64,
    /// VCC1 current, output high (A).
    pub icc1_h: f64,
    /// VCC1 current, output low (A).
    pub icc1_l: f64,
    /// VCC2 current, disabled or low (A).
    pub icc2_z: f64,
    /// Extra VCC2 current, output high (A).
    pub icc2_h: f64,
}

impl Default for HalfHModel {
    fn default() -> Self {
        Self {
            vth: 1.9,
            vw: 0.05,
            td_up: 1e-6,
            td_dn: 0.5e-6,
            tt: 0.1e-6,
            is_h: 1e-12,
            is_l: 1e-12,
            rl: 0.5,
            ipk: 1.2,
            iil: 3e-6,
            iih: 0.2e-6,
            iil_en: 1e-6,
            iih_en: 0.1e-6,
            icc1_z: 2e-3,
            icc1_h: 3.25e-3,
            icc1_l: 8.75e-3,
            icc2_z: 0.5e-3,
            icc2_h: 3.0e-3,
        }
    }
}

impl HalfHModel {
    /// From named parameters (the field names); missing ones keep
    /// [`Default`]. Returns the names it did not know.
    pub fn from_params(p: &BTreeMap<String, f64>) -> (Self, Vec<String>) {
        let d = Self::default();
        let get = |k: &str, v: f64| super::param(p, &[k], v);
        let m = Self {
            vth: get("vth", d.vth),
            vw: get("vw", d.vw).max(1e-4),
            td_up: get("td_up", d.td_up).max(1e-12),
            td_dn: get("td_dn", d.td_dn).max(1e-12),
            tt: get("tt", d.tt).max(1e-12),
            is_h: get("is_h", d.is_h),
            is_l: get("is_l", d.is_l),
            rl: get("rl", d.rl).max(1e-6),
            ipk: get("ipk", d.ipk),
            iil: get("iil", d.iil),
            iih: get("iih", d.iih),
            iil_en: get("iil_en", d.iil_en),
            iih_en: get("iih_en", d.iih_en),
            icc1_z: get("icc1_z", d.icc1_z),
            icc1_h: get("icc1_h", d.icc1_h),
            icc1_l: get("icc1_l", d.icc1_l),
            icc2_z: get("icc2_z", d.icc2_z),
            icc2_h: get("icc2_h", d.icc2_h),
        };
        const KNOWN: [&str; 18] = [
            "vth", "vw", "td_up", "td_dn", "tt", "is_h", "is_l", "rl", "ipk", "iil", "iih", "iil_en", "iih_en",
            "icc1_z", "icc1_h", "icc1_l", "icc2_z", "icc2_h",
        ];
        let unknown = p.keys().filter(|k| !KNOWN.contains(&k.as_str())).cloned().collect();
        (m, unknown)
    }
}

/// One half-H driver channel.
#[derive(Debug, Clone)]
pub struct HalfH {
    name: String,
    /// External terminals: a, en, y, vs, vl, g.
    pins: [Var; 6],
    /// Parameters.
    pub model: HalfHModel,
    vars: [Var; N],
    slots: Vec<Slot>,
    state: usize,
    /// The point the last Newton iteration linearised about (junction
    /// limiting starts from it).
    last: Option<[f64; N]>,
}

/// Currents leaving each local node through the device (KCL rows), and the
/// charges of the three state nodes.
struct Eval {
    f: [Dual; N],
}

impl HalfH {
    /// Channel `name` with terminals `[a, en, y, vs, vl, g]`.
    pub fn new(name: &str, pins: [Var; 6], model: HalfHModel) -> Self {
        Self {
            name: name.into(),
            pins,
            model,
            vars: [0; N],
            slots: Vec::new(),
            state: 0,
            last: None,
        }
    }

    /// The static (non-charge) part of every row.
    fn eval(&self, x: &[f64; N]) -> Eval {
        let m = &self.model;
        let v: Vec<Dual> = (0..N).map(|k| Dual::var(x[k], k)).collect();
        let (a, en, y, vs, vl, g, d, r, e, mm) = (v[A], v[EN], v[Y], v[VS], v[VL], v[G], v[D], v[R], v[E], v[M]);
        let zero = Dual::c(0.0);
        let mut f = [zero; N];

        // Supply presence: fades in over the first volt.
        let k1 = ((vl - g + -1.0) * 5.0).sigmoid();
        let k2 = ((vs - g + -1.0) * 5.0).sigmoid();

        // Input comparators and input currents.
        let sa = ((a - g + -m.vth) * (1.0 / m.vw)).sigmoid();
        let se = ((en - g + -m.vth) * (1.0 / m.vw)).sigmoid();
        let ia = sa * m.iih - (Dual::c(1.0) - sa) * m.iil;
        let ie = se * m.iih_en - (Dual::c(1.0) - se) * m.iil_en;
        f[A] = f[A] + ia;
        f[EN] = f[EN] + ie;
        f[G] = f[G] - ia - ie;

        // Delay node: dd/dt = G(u)·u with u = sa − d, faster when rising.
        let u = sa - d;
        let up = (u * 100.0).sigmoid();
        let gd = up * (1.0 / m.td_up) + (Dual::c(1.0) - up) * (1.0 / m.td_dn);
        f[D] = f[D] - gd * u * CN;
        // Edge node follows a sharp comparator on d.
        let c = ((d + -0.5) * (1.0 / D_WIDTH)).sigmoid();
        f[R] = f[R] + (r - c) * (CN / m.tt);
        // Enable node, gated by VCC1.
        f[E] = f[E] + (e - se * k1) * (CN / m.tt);

        // Output stage around b = g + r·(vs − g).
        let b = g + r * (vs - g);
        let lim = |j: Dual, l: Dual| j * l / ((j * j + 1e-24).sqrt() + l + 1e-15);
        let drive = e * m.ipk;
        let jh = (((b - y) * (1.0 / (2.0 * VT))).exp_lim() + -1.0) * m.is_h;
        let ih = lim(jh, drive);
        f[VS] = f[VS] + ih;
        f[Y] = f[Y] - ih;
        let irl = (y - mm) * (1.0 / m.rl);
        f[Y] = f[Y] + irl;
        f[M] = f[M] - irl;
        let jl = (((mm - b) * (1.0 / VT)).exp_lim() + -1.0) * m.is_l;
        let il = lim(jl, drive);
        f[M] = f[M] + il;
        f[G] = f[G] - il;

        // Quiescent supply currents.
        let i1 = k1 * ((e * (r * m.icc1_h + (Dual::c(1.0) - r) * m.icc1_l)) + m.icc1_z);
        let i2 = k2 * ((e * r * m.icc2_h) + m.icc2_z);
        f[VL] = f[VL] + i1;
        f[VS] = f[VS] + i2;
        f[G] = f[G] - i1 - i2;
        Eval { f }
    }

    /// Junction arguments (exponent of each junction's law) at `x`.
    fn junction_args(&self, x: &[f64; N]) -> [f64; 2] {
        let b = x[G] + x[R] * (x[VS] - x[G]);
        [(b - x[Y]) / (2.0 * VT), (x[M] - b) / VT]
    }

    /// SPICE-style junction limiting, applied to the whole local step: if a
    /// junction's exponent would grow by more than its log from the last
    /// point (above its critical value), linearise at the point part-way
    /// there instead. Returns the point to linearise about.
    fn limit(&self, x: [f64; N]) -> ([f64; N], bool) {
        let Some(old) = self.last else {
            return (x, false);
        };
        let (a0, a1) = (self.junction_args(&old), self.junction_args(&x));
        let crit = [
            (2.0 * VT / (std::f64::consts::SQRT_2 * self.model.is_h.max(1e-30))).ln(),
            (VT / (std::f64::consts::SQRT_2 * self.model.is_l.max(1e-30))).ln(),
        ];
        let mut alpha: f64 = 1.0;
        for k in 0..2 {
            let step = a1[k] - a0[k];
            if a1[k] > crit[k] && step > 2.0 {
                let target = if a0[k] > 0.0 {
                    a0[k] + (1.0 + step).ln()
                } else {
                    crit[k]
                };
                alpha = alpha.min(((target - a0[k]) / step).clamp(0.0, 1.0));
            }
        }
        if alpha >= 1.0 {
            return (x, false);
        }
        let mut p = [0.0; N];
        for k in 0..N {
            p[k] = old[k] + alpha * (x[k] - old[k]);
        }
        (p, true)
    }

    fn local(&self, x: &[f64]) -> [f64; N] {
        let mut l = [0.0; N];
        for (k, &v) in self.vars.iter().enumerate() {
            l[k] = x[v];
        }
        l
    }
}

impl Device for HalfH {
    fn name(&self) -> &str {
        &self.name
    }
    fn is_nonlinear(&self) -> bool {
        true
    }
    fn setup(&mut self, s: &mut Setup<'_>) {
        self.vars[..6].copy_from_slice(&self.pins);
        self.vars[D] = s.internal_node(&self.name, "d");
        self.vars[R] = s.internal_node(&self.name, "r");
        self.vars[E] = s.internal_node(&self.name, "e");
        self.vars[M] = s.internal_node(&self.name, "m");
        self.slots.clear();
        for r in 0..N {
            for c in 0..N {
                self.slots.push(s.slot(self.vars[r], self.vars[c]));
            }
        }
        self.state = s.states(6);
    }
    fn load(&mut self, cx: &mut LoadCtx<'_>) {
        let mut x = self.local(cx.x);
        // Limiting helps the operating point find its way from a cold
        // start; inside a transient the predictor starts each step close
        // enough, and limiting there only slows Newton down.
        if matches!(cx.mode, Mode::Dc) && !(cx.no_limit || cx.small_signal) {
            let (p, limited) = self.limit(x);
            if limited {
                x = p;
                cx.limited = true;
            }
            self.last = Some(x);
        }
        let ev = self.eval(&x);
        let mut rhs = [0.0; N];
        for r in 0..N {
            let fr = &ev.f[r];
            let mut jx = 0.0;
            for c in 0..N {
                let j = fr.d[c];
                if j != 0.0 {
                    cx.add(self.slots[r * N + c], j);
                    jx += j * x[c];
                }
            }
            rhs[r] = jx - fr.v;
        }
        // The three state nodes carry CN farads each.
        for (k, node) in [D, R, E].into_iter().enumerate() {
            let st = self.state + 2 * k;
            match cx.mode {
                Mode::Dc => cx.states.now[st] = CN * x[node],
                Mode::TranInit => {
                    cx.states.now[st] = CN * x[node];
                    cx.states.now[st + 1] = 0.0;
                }
                Mode::Tran => {
                    cx.states.now[st] = CN * x[node];
                    let (geq, i) = cx.integrate(st, CN);
                    cx.add(self.slots[node * N + node], geq);
                    rhs[node] -= i - geq * x[node];
                }
            }
        }
        for r in 0..N {
            cx.rhs(self.vars[r], rhs[r]);
        }
    }
    fn set_param(&mut self, name: &str, value: f64) -> bool {
        let m = &mut self.model;
        let slot = match name {
            "vth" => &mut m.vth,
            "td_up" => &mut m.td_up,
            "td_dn" => &mut m.td_dn,
            "tt" => &mut m.tt,
            "ipk" => &mut m.ipk,
            _ => return false,
        };
        *slot = value;
        true
    }
    fn get_param(&self, name: &str) -> Option<f64> {
        let m = &self.model;
        Some(match name {
            "vth" => m.vth,
            "td_up" => m.td_up,
            "td_dn" => m.td_dn,
            "tt" => m.tt,
            "ipk" => m.ipk,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_numbers_differentiate() {
        let x = Dual::var(0.3, 0);
        let y = Dual::var(2.0, 1);
        let f = (x * y).exp_lim() / (y + 1.0) + (x * 4.0).sigmoid() - (y * y + 1.0).sqrt();
        let h = 1e-7;
        let g = |x: f64, y: f64| (x * y).exp() / (y + 1.0) + 1.0 / (1.0 + (-4.0 * x).exp()) - (y * y + 1.0).sqrt();
        assert!((f.v - g(0.3, 2.0)).abs() < 1e-12);
        assert!((f.d[0] - (g(0.3 + h, 2.0) - g(0.3 - h, 2.0)) / (2.0 * h)).abs() < 1e-6);
        assert!((f.d[1] - (g(0.3, 2.0 + h) - g(0.3, 2.0 - h)) / (2.0 * h)).abs() < 1e-6);
    }
}
