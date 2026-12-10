//! The GY-BME280 breakout (4 pins: VIN, GND, SCL, SDA): a BME280 with the
//! module's own regulator, pull-ups and level shifters, all in the
//! circuit, so the supply current, the bus loading, the shifted lines and
//! their rise times come from the solver.
//!
//! The circuit is the common purple "GYBMEP" board, from its schematic
//! (AdriRobot, "Sensore BME280 pressione, umidità, temperatura",
//! <https://www.adrirobot.it/sensore-bme280-pressione-umidita-temperatura/>,
//! schematic image of August 2026; summarised by open-electronics.org) and
//! photos of the board:
//! - U4, XC6206P332MR (SOT-23, marking 662K): VIN to the 3.3 V rail BVCC,
//!   with C1 1 µF on VIN and C2 4.7 µF plus C3 100 nF on BVCC
//!   ([`XC6206`], the Torex macromodel in `parts/regulators/torex-xc6206`).
//! - IC2, BME280: VDD and VDDIO on BVCC, C4 100 nF decoupling, CSB tied to
//!   BVCC (I²C), SDO to GND through the S1 solder jumper (address 0x76;
//!   the other position, BVCC, gives 0x77).
//! - IC6, 2N7002DW (SOT-363, marking K72; drawn as "BSS138*2"): one
//!   N-MOSFET per line, gate on BVCC, source on the sensor side (BSDA,
//!   BSCL), drain on the connector side. This is the bidirectional shifter
//!   of NXP AN10441.
//! - R3, R4 10 kΩ from SCL and SDA to VIN; R5, R6 10 kΩ from BSCL and BSDA
//!   to BVCC (resistor array marked 103).
//!
//! Each MOSFET is the onsemi 2N7002 level-3 fit (`parts/discretes/2n7002`)
//! moved to the Diodes 2N7002DW datasheet (DS30120): VGS(th) 1.0 to
//! 2.0 V at 250 µA (no typical; the middle, 1.5 V, is used), RDS(on)
//! 3.2 Ω typ at VGS = 5 V, 50 mA, Ciss 22 pF, Coss 11 pF and Crss 2 pF typ.
//!
//! Other boards: the 6-pin "GY-BME280-3.3" (VCC, GND, SCL, SDA, CSB, SDO)
//! has no regulator or shifter, only pull-ups (10 kΩ on most; some sellers
//! list other values) and decoupling, and puts CSB and SDO on the header.
//! Place `bosch.bme280-lga` with your own parts for that one. Copies of the
//! regulator from other makers are also marked 662K and draw 3 to 7 µA
//! instead of 1 µA (see the XC6206 pack).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use slabvolt_analog::devices::{Capacitor, Resistor};
use slabvolt_analog::{Circuit, Var};
use slabvolt_component_api::bus::BusPort;
use slabvolt_component_api::{
    AttachCtx, Component, ComponentInfo, DeviceRef, ElabCtx, ElabError, Health, ParamValue, PinKind, PinSpec,
    SolutionView,
};
use slabvolt_core::{Engine, SimTime};
use slabvolt_parts::Corner;

use super::bme280::{ADDRESS, Bme280, Bme280Core, Bme280Settings};
use crate::analog::{Env, Library, Placement, add_placement};

/// The regulator's pack.
pub const XC6206: &str = "torex.xc6206p332mr";
/// The pack whose fit the level-shift MOSFETs start from.
pub const N_MOSFET: &str = "onsemi.2n7002";
/// The 2N7002DW's parameters over the onsemi fit: extrapolated threshold
/// (VGS(th) 1.5 V at 250 µA), transconductance (RDS(on) 3.2 Ω at 5 V,
/// 50 mA), gate-source overlap (Ciss − Crss 20 pF, from 16), gate-drain
/// junction (Crss 2 pF, from 4) and drain-body junction (Coss − Crss
/// 9 pF, from 7).
pub const MOSFET_PARAMS: [(&str, f64); 5] = [
    ("vto", 1.6702),
    ("kp", 0.23551),
    ("cgso", 1.345e-7 * 20.0 / 16.0),
    ("cgd_cj0", 39.52e-12 * 0.5),
    ("bd_cjo", 21.59e-12 * 9.0 / 7.0),
];
/// The pull-ups, R3 to R6 (Ω).
pub const R_PULL_UP: f64 = 10e3;
/// C1, on VIN (F).
pub const C_IN: f64 = 1e-6;
/// C2 and C3, on the 3.3 V rail (F).
pub const C_OUT: [f64; 2] = [4.7e-6, 100e-9];
/// C4, the sensor's decoupling (F).
pub const C_DECOUPLE: f64 = 100e-9;

/// The GY-BME280 module (pack `bosch.bme280`, model `rust:bme280`).
pub struct GyBme280 {
    info: ComponentInfo,
    lib: Arc<Library>,
    corner: Corner,
    env: Env,
    /// S1 in the BVCC position: address 0x77.
    sdo_high: bool,
    chip: Bme280,
}

impl GyBme280 {
    /// Part id of the pack entry.
    pub const PART_ID: &'static str = "bosch.bme280";

    /// A module `refdes` whose sensor has `settings`, with S1 at GND
    /// (0x76) or, if `sdo_high`, at BVCC (0x77).
    pub fn new(
        refdes: &str,
        lib: Arc<Library>,
        corner: Corner,
        env: Env,
        settings: Bme280Settings,
        sdo_high: bool,
    ) -> Self {
        let pins = [
            ("VDD", PinKind::Power),
            ("GND", PinKind::Ground),
            ("SCL", PinKind::Input),
            ("SDA", PinKind::Bidir),
        ]
        .into_iter()
        .map(|(name, kind)| PinSpec {
            name: name.into(),
            kind,
        })
        .collect();
        Self {
            info: ComponentInfo {
                part_id: Self::PART_ID.into(),
                refdes: refdes.to_owned(),
                pins,
            },
            lib,
            corner,
            env,
            sdo_high,
            chip: Bme280::from_settings(&format!("{refdes}.IC2"), settings),
        }
    }

    /// From part parameters: the sensor's ([`Bme280Settings::from_params`])
    /// and `address`, 0x76 (S1 at GND, as shipped) or 0x77.
    pub fn from_params(
        refdes: &str,
        lib: Arc<Library>,
        corner: Corner,
        env: Env,
        params: &BTreeMap<String, ParamValue>,
    ) -> Result<Self, ElabError> {
        let settings = Bme280Settings::from_params(refdes, params)?;
        let address = params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("address"))
            .map(|(_, v)| v);
        let sdo_high = match address {
            None => false,
            Some(v) => match v.as_f64() {
                Some(a) if a == f64::from(ADDRESS) => false,
                Some(a) if a == f64::from(ADDRESS + 1) => true,
                _ => {
                    return Err(ElabError::msg(format!(
                        "{refdes}: address must be 0x76 (S1 at GND, as shipped) or 0x77 (S1 at 3.3 V), not {v:?}"
                    )));
                }
            },
        };
        Ok(Self::new(refdes, lib, corner, env, settings, sdo_high))
    }

    /// The sensor model (shared with the running engine).
    pub fn device(&self) -> Arc<Mutex<Bme280Core>> {
        self.chip.device()
    }

    /// Solver net names of the module's internal nodes: the 3.3 V rail and
    /// the sensor-side SDA and SCL (`<refdes>.bvcc`, `.bsda`, `.bscl`).
    pub fn internal_nets(refdes: &str) -> [String; 3] {
        let n = refdes.to_ascii_lowercase();
        [format!("{n}.bvcc"), format!("{n}.bsda"), format!("{n}.bscl")]
    }

    fn place(&self, cx: &mut dyn ElabCtx, pl: Placement) -> Result<(), ElabError> {
        let refdes = &self.info.refdes;
        add_placement(cx.circuit_mut(), &self.lib, &pl, self.corner, &self.env)
            .map(|_| ())
            .map_err(|e| ElabError::msg(format!("{refdes}: {e}")))
    }
}

/// The sensor's view of the module: its pins on the module's nodes.
struct ChipCtx<'a> {
    cx: &'a mut dyn ElabCtx,
    pins: [(&'static str, Var); 8],
    refdes: String,
}

impl ElabCtx for ChipCtx<'_> {
    fn pin_node(&self, pin: &str) -> Result<Var, ElabError> {
        self.pins
            .iter()
            .find(|(p, _)| *p == pin)
            .map(|&(_, v)| v)
            .ok_or_else(|| ElabError::msg(format!("{}: no pin {pin}", self.refdes)))
    }
    fn internal_node(&mut self, name: &str) -> Var {
        self.cx.internal_node(&format!("ic2.{name}"))
    }
    fn add_device(&mut self, dev: Box<dyn slabvolt_analog::Device>) -> Result<DeviceRef, ElabError> {
        self.cx.add_device(dev)
    }
    fn circuit_mut(&mut self) -> &mut Circuit {
        self.cx.circuit_mut()
    }
    fn param(&self, _name: &str) -> Option<f64> {
        None
    }
    fn seed(&self) -> u64 {
        self.cx.seed()
    }
    fn refdes(&self) -> &str {
        &self.refdes
    }
    fn device_ref(&self, name: &str) -> Option<DeviceRef> {
        self.cx.device_ref(name)
    }
}

impl Component for GyBme280 {
    fn info(&self) -> &ComponentInfo {
        &self.info
    }
    fn bus_ports(&self) -> Vec<BusPort> {
        vec![BusPort::i2c("i2c", "SDA", "SCL")]
    }
    fn elaborate(&mut self, cx: &mut dyn ElabCtx) -> Result<(), ElabError> {
        let refdes = self.info.refdes.clone();
        let name = refdes.to_ascii_lowercase();
        let vin = cx.pin_node("VDD")?;
        let gnd = cx.pin_node("GND")?;
        let scl = cx.pin_node("SCL")?;
        let sda = cx.pin_node("SDA")?;
        let bvcc = cx.internal_node("bvcc");
        let bsda = cx.internal_node("bsda");
        let bscl = cx.internal_node("bscl");
        let net = |cx: &mut dyn ElabCtx, v: Var| crate::net_name(cx.circuit_mut(), v);
        let (n_vin, n_gnd, n_bvcc) = (net(cx, vin), net(cx, gnd), net(cx, bvcc));
        // U4 and its capacitors.
        self.place(
            cx,
            Placement::new(
                &format!("{refdes}.U4"),
                XC6206,
                &[("VIN", &n_vin), ("VOUT", &n_bvcc), ("VSS", &n_gnd)],
            ),
        )?;
        for (c, (p, f)) in [
            ("c1", (vin, C_IN)),
            ("c2", (bvcc, C_OUT[0])),
            ("c3", (bvcc, C_OUT[1])),
            ("c4", (bvcc, C_DECOUPLE)),
        ] {
            cx.add_device(Box::new(Capacitor::new(&format!("{name}.{c}"), p, gnd, f, None)))?;
        }
        // The shifter: pull-ups on both sides and IC6's two MOSFETs.
        for (a, b, ra, rb, q) in [(scl, bscl, "r3", "r5", "IC6A"), (sda, bsda, "r4", "r6", "IC6B")] {
            cx.add_device(Box::new(Resistor::new(&format!("{name}.{ra}"), vin, a, R_PULL_UP)))?;
            cx.add_device(Box::new(Resistor::new(&format!("{name}.{rb}"), bvcc, b, R_PULL_UP)))?;
            let (n_a, n_b) = (net(cx, a), net(cx, b));
            let mut pl = Placement::new(
                &format!("{refdes}.{q}"),
                N_MOSFET,
                &[("D", &n_a), ("G", &n_bvcc), ("S", &n_b)],
            );
            for (k, v) in MOSFET_PARAMS {
                pl = pl.with(k, v);
            }
            self.place(cx, pl)?;
        }
        // IC2 on the 3.3 V rail, CSB high, SDO through S1.
        let sdo = if self.sdo_high { bvcc } else { gnd };
        let mut inner = ChipCtx {
            pins: [
                ("VDD", bvcc),
                ("VDDIO", bvcc),
                ("GND_1", gnd),
                ("GND_7", gnd),
                ("CSB", bvcc),
                ("SDI", bsda),
                ("SCK", bscl),
                ("SDO", sdo),
            ],
            refdes: format!("{refdes}.IC2"),
            cx,
        };
        self.chip.elaborate(&mut inner)
    }
    fn attach(&mut self, cx: &mut dyn AttachCtx) -> Result<(), ElabError> {
        self.chip.attach(cx)
    }
    fn has_engine(&self) -> bool {
        true
    }
    fn take_engine(&mut self) -> Option<Box<dyn Engine>> {
        self.chip.take_engine()
    }
    fn commit(&mut self, view: &dyn SolutionView, t: SimTime) -> Health {
        self.chip.commit(view, t)
    }
    fn terminal_currents(&self, _view: &dyn SolutionView, out: &mut [f64]) {
        out.fill(0.0);
    }
    fn reports_terminal_currents(&self) -> bool {
        false
    }
    fn readings(&self, view: &dyn SolutionView, out: &mut Vec<(String, f64)>) {
        self.chip.readings(view, out);
    }
}
