//! Device models.

pub mod bjt;
pub mod cmos;
pub mod diode;
pub(crate) mod dual;
pub mod halfh;
pub mod limit;
pub mod mosfet;
pub mod motor;
pub mod passive;
pub mod sources;
pub mod supply;
pub mod switch;

use std::collections::BTreeMap;

pub use bjt::{Bjt, BjtModel};
pub use cmos::{CmosGate, CmosGateModel, CmosOutput, CmosOutputModel, GateKind, OutputFet};
pub use diode::{Diode, DiodeModel};
pub use halfh::{HalfH, HalfHModel};
pub use mosfet::MosGeometry;
pub use mosfet::{MosModel, Mosfet};
pub use motor::{DcMotor, DcMotorModel};
pub use passive::{Capacitor, Inductor, JunctionCapacitor, MutualInductance, Resistor};
pub use sources::{
    BiasedCurrentSource, Control, ControlledSource, CurrentSource, PinDriver, PolyKind, PolySource, SourceValue,
    VoltageSource,
};
pub use supply::BenchSupply;
pub use switch::{Switch, SwitchControl, SwitchModel};

/// First of `names` present in `p`, else `default`.
pub(crate) fn param(p: &BTreeMap<String, f64>, names: &[&str], default: f64) -> f64 {
    names.iter().find_map(|n| p.get(*n).copied()).unwrap_or(default)
}
