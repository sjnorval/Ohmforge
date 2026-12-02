//! Brushed permanent-magnet DC motor: the armature circuit and the shaft.
//!
//! Electrical (branch `i(name)`, from `p` through the motor to `n`):
//! `V(p) − V(n) = R·i + L·di/dt + Vb·s(i/Ii) + Ke·ω`.
//! Mechanical (an internal node `v(name#w)` whose voltage is the shaft
//! speed ω in rad/s): `J·dω/dt = Kt·i − Tc·s(ω/ωc) − B·ω − T_load`.
//!
//! `s(x) = x / √(1 + x²)` is a smooth sign: the brush drop `Vb` and the
//! Coulomb friction `Tc` reverse with the current and the speed, rounded
//! over `Ii` = 10 mA and `ωc` = 1 rad/s so Newton has a slope through zero.
//! In SI units the torque constant equals the back-EMF constant, so one
//! `ke` (V·s/rad = N·m/A) serves both. Positive current from `p` to `n`
//! turns the shaft forward (positive ω).
//!
//! The shaft node behaves like a capacitor of `J` farads charged by a
//! current of `Kt·i` amperes, so it is integrated, error-controlled and
//! reported by the solver like any other node. `load` is the external
//! torque (N·m) opposing forward rotation and is a run-time parameter, as is
//! `j_load`, an extra inertia on the shaft.

use std::collections::BTreeMap;

use crate::circuit::{Device, LoadCtx, Mode, Setup, Var};
use crate::matrix::Slot;

/// Rounding current of the brush drop's sign (A).
const BRUSH_KNEE: f64 = 0.01;
/// Rounding speed of the Coulomb friction's sign (rad/s).
const FRICTION_KNEE: f64 = 1.0;

/// Smooth sign `x / √(1 + x²)` and its derivative.
fn smooth_sign(x: f64) -> (f64, f64) {
    let r = (1.0 + x * x).sqrt();
    (x / r, 1.0 / (r * r * r))
}

/// Brushed DC motor parameters (SI units).
#[derive(Debug, Clone, PartialEq)]
pub struct DcMotorModel {
    /// Armature resistance (Ω).
    pub r: f64,
    /// Armature inductance (H).
    pub l: f64,
    /// Back-EMF and torque constant (V·s/rad = N·m/A).
    pub ke: f64,
    /// Brush and commutator drop (V).
    pub vb: f64,
    /// Coulomb (dry) friction torque (N·m).
    pub tc: f64,
    /// Viscous friction (N·m·s/rad).
    pub b: f64,
    /// Rotor inertia (kg·m²).
    pub j: f64,
}

impl Default for DcMotorModel {
    fn default() -> Self {
        Self {
            r: 1.0,
            l: 1e-4,
            ke: 1e-3,
            vb: 0.0,
            tc: 0.0,
            b: 0.0,
            j: 1e-7,
        }
    }
}

impl DcMotorModel {
    /// From named parameters (`r`, `l`, `ke`, `vb`, `tc`, `b`, `j`); missing
    /// ones keep [`Default`].
    pub fn from_params(p: &BTreeMap<String, f64>) -> Self {
        let d = Self::default();
        Self {
            r: super::param(p, &["r"], d.r),
            l: super::param(p, &["l"], d.l),
            ke: super::param(p, &["ke", "kt"], d.ke),
            vb: super::param(p, &["vb"], d.vb),
            tc: super::param(p, &["tc"], d.tc),
            b: super::param(p, &["b"], d.b),
            j: super::param(p, &["j"], d.j),
        }
    }
}

/// A brushed DC motor between `p` and `n`.
#[derive(Debug, Clone)]
pub struct DcMotor {
    name: String,
    p: Var,
    n: Var,
    /// Parameters.
    pub model: DcMotorModel,
    /// Load torque opposing forward rotation (N·m).
    pub load: f64,
    /// Extra inertia coupled to the shaft (kg·m²).
    pub j_load: f64,
    /// Initial speed (rad/s) for `uic` runs.
    pub ic_speed: Option<f64>,
    b: Var,
    w: Var,
    pb: Slot,
    nb: Slot,
    bp: Slot,
    bn: Slot,
    bb: Slot,
    bw: Slot,
    wb: Slot,
    ww: Slot,
    state: usize,
}

impl DcMotor {
    /// Motor `name` from `p` to `n`.
    pub fn new(name: &str, p: Var, n: Var, model: DcMotorModel) -> Self {
        Self {
            name: name.into(),
            p,
            n,
            model,
            load: 0.0,
            j_load: 0.0,
            ic_speed: None,
            b: 0,
            w: 0,
            pb: Slot::NONE,
            nb: Slot::NONE,
            bp: Slot::NONE,
            bn: Slot::NONE,
            bb: Slot::NONE,
            bw: Slot::NONE,
            wb: Slot::NONE,
            ww: Slot::NONE,
            state: 0,
        }
    }

    /// The shaft-speed unknown (rad/s).
    pub fn speed_var(&self) -> Var {
        self.w
    }

    fn inertia(&self) -> f64 {
        (self.model.j + self.j_load).max(1e-15)
    }
}

impl Device for DcMotor {
    fn name(&self) -> &str {
        &self.name
    }
    fn setup_priority(&self) -> u8 {
        0
    }
    fn is_nonlinear(&self) -> bool {
        self.model.vb != 0.0 || self.model.tc != 0.0
    }
    fn setup(&mut self, s: &mut Setup<'_>) {
        self.b = s.branch(&self.name);
        self.w = s.internal_node(&self.name, "w");
        self.pb = s.slot(self.p, self.b);
        self.nb = s.slot(self.n, self.b);
        self.bp = s.slot(self.b, self.p);
        self.bn = s.slot(self.b, self.n);
        self.bb = s.slot(self.b, self.b);
        self.bw = s.slot(self.b, self.w);
        self.wb = s.slot(self.w, self.b);
        self.ww = s.slot(self.w, self.w);
        // Flux L·i and momentum J·ω, each with its derivative.
        self.state = s.states(4);
    }
    fn branch(&self) -> Option<Var> {
        Some(self.b)
    }
    fn initial_condition(&self, x: &mut [f64]) {
        if let Some(w) = self.ic_speed {
            x[self.w] = w;
        }
    }
    fn load(&mut self, cx: &mut LoadCtx<'_>) {
        let m = &self.model;
        let i = cx.v(self.b);
        let w = cx.v(self.w);
        let j = self.inertia();

        // Branch row: V(p) − V(n) − R·i − Vb·s(i) − Ke·ω − L·di/dt = 0.
        cx.add(self.pb, 1.0);
        cx.add(self.nb, -1.0);
        cx.add(self.bp, 1.0);
        cx.add(self.bn, -1.0);
        let (si, dsi) = smooth_sign(i / BRUSH_KNEE);
        let gi = m.vb * dsi / BRUSH_KNEE;
        cx.add(self.bb, -(m.r + gi));
        cx.add(self.bw, -m.ke);
        let mut rhs_b = m.vb * (si - dsi / BRUSH_KNEE * i);

        // Shaft row, as currents leaving node w:
        // J·dω/dt + B·ω + Tc·s(ω) + T_load − Kt·i = 0.
        let (sw, dsw) = smooth_sign(w / FRICTION_KNEE);
        let gw = m.tc * dsw / FRICTION_KNEE;
        // A tiny drag keeps the row non-singular with no friction at all.
        cx.add(self.ww, m.b + gw + 1e-12);
        cx.add(self.wb, -m.ke);
        let mut rhs_w = -(m.tc * (sw - dsw / FRICTION_KNEE * w)) - self.load;

        let (fl, mo) = (self.state, self.state + 2);
        match cx.mode {
            Mode::Dc => {
                cx.states.now[fl] = m.l * i;
                cx.states.now[mo] = j * w;
            }
            Mode::TranInit => {
                cx.states.now[fl] = m.l * i;
                cx.states.now[fl + 1] = 0.0;
                cx.states.now[mo] = j * w;
                cx.states.now[mo + 1] = 0.0;
            }
            Mode::Tran => {
                cx.states.now[fl] = m.l * i;
                let (req, v) = cx.integrate(fl, m.l);
                cx.add(self.bb, -req);
                rhs_b += v - req * i;
                cx.states.now[mo] = j * w;
                let (geq, iw) = cx.integrate(mo, j);
                cx.add(self.ww, geq);
                rhs_w -= iw - geq * w;
            }
        }
        cx.rhs(self.b, rhs_b);
        cx.rhs(self.w, rhs_w);
    }
    fn set_param(&mut self, name: &str, value: f64) -> bool {
        let m = &mut self.model;
        match name {
            "load" => self.load = value,
            "j_load" => self.j_load = value.max(0.0),
            "r" => m.r = value,
            "l" => m.l = value,
            "ke" | "kt" => m.ke = value,
            "vb" => m.vb = value,
            "tc" => m.tc = value,
            "b" => m.b = value,
            "j" => m.j = value,
            _ => return false,
        }
        true
    }
    fn get_param(&self, name: &str) -> Option<f64> {
        let m = &self.model;
        Some(match name {
            "load" => self.load,
            "j_load" => self.j_load,
            "r" => m.r,
            "l" => m.l,
            "ke" | "kt" => m.ke,
            "vb" => m.vb,
            "tc" => m.tc,
            "b" => m.b,
            "j" => m.j,
            _ => return None,
        })
    }
    fn probes(&self, x: &[f64], out: &mut Vec<(String, f64)>) {
        let w = x[self.w];
        out.push((format!("w({})", self.name), w));
        out.push((format!("rpm({})", self.name), w * 30.0 / std::f64::consts::PI));
        out.push((format!("torque({})", self.name), self.model.ke * x[self.b]));
    }
}
