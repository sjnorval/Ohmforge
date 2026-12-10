//! The GY-BME280 breakout at the pin level (roadmap B2): the module's
//! regulator (XC6206), 10 kΩ pull-ups on both sides and 2N7002DW level
//! shifters are in the analog solver around the BME280 model. A scripted
//! UM10204 controller on the header, powered from the same rail as the
//! module's VIN, reads the sensor through the shifters at VIN = 3.3 V (an
//! ESP32-style 3.3 V controller) and 5 V (a 5 V controller). Monitors on
//! both sides of the shifter measure the rise and fall times; the module's
//! supply current is the VIN source's.

use std::path::Path;
use std::sync::{Arc, Mutex};

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_component_api::bus::i2c::{I2cEvent, I2cLine, I2cMode, I2cOp};
use slabvolt_component_api::{
    Component, ComponentInfo, ElabCtx, ElabError, Health, ParamValue, PinKind, PinSpec, SolutionView,
};
use slabvolt_components::analog::{Env, Library};
use slabvolt_components::i2c::bme280::{Ambient, SupplyPhase, T_STARTUP, Trim, reg};
use slabvolt_components::i2c::{ControllerLog, I2cMonitor, I2cScriptedController, MonitorLog};
use slabvolt_components::{Corner, register_builtin};
use slabvolt_core::SimTime;
use slabvolt_engine::{ComponentSpec, EngineBuilder, Registry, Session, SessionConfig};
use slabvolt_instruments::i2c::decode;

/// The supply and the header-side wiring capacitance as SPICE elements.
struct Bench {
    info: ComponentInfo,
    deck: String,
}

impl Component for Bench {
    fn info(&self) -> &ComponentInfo {
        &self.info
    }
    fn elaborate(&mut self, cx: &mut dyn ElabCtx) -> Result<(), ElabError> {
        let deck =
            slabvolt_netlist::spice::parse_str(&format!("bench\n{}\n.end\n", self.deck)).map_err(ElabError::msg)?;
        let mut w = Vec::new();
        add_deck(cx.circuit_mut(), &deck, &BuildEnv::default(), &mut w).map_err(ElabError::msg)
    }
    fn terminal_currents(&self, _view: &dyn SolutionView, out: &mut [f64]) {
        out.fill(0.0);
    }
    fn reports_terminal_currents(&self) -> bool {
        false
    }
}

fn registry() -> Registry {
    let parts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parts");
    let lib = Arc::new(Library::load_dir(&parts).expect("parts library"));
    let mut reg = Registry::new();
    register_builtin(&mut reg, lib, Corner::Typical, Env::default());
    reg
}

struct Rig {
    session: Session,
    ctl: Arc<Mutex<ControllerLog>>,
    /// Header side (VIN), sensor side (3.3 V rail).
    mon: [Arc<Mutex<MonitorLog>>; 2],
}

/// Wiring capacitance per header line (F).
const CB: &str = "50p";

fn rig(vin: f64, params: &[(&str, ParamValue)], ops: Vec<I2cOp>) -> Result<Rig, String> {
    let [bvcc, bsda, bscl] = slabvolt_components::i2c::gy_bme280::GyBme280::internal_nets("U2");
    let mut eng = EngineBuilder::new("gnd");
    for n in ["vin", "sda", "scl"] {
        eng.net(n);
    }
    // The module's internal nets carry one pin, the second monitor's: the
    // engine ties such a net to ground through 1 TΩ (3 pA here).
    for n in [&bvcc, &bsda, &bscl] {
        eng.no_connect(n);
    }
    let bench = Bench {
        info: ComponentInfo {
            part_id: "test.bench".into(),
            refdes: "BENCH".into(),
            pins: ["vin", "sda", "scl"]
                .iter()
                .map(|n| PinSpec {
                    name: (*n).into(),
                    kind: PinKind::Passive,
                })
                .collect(),
        },
        deck: format!("VIN vin 0 DC {vin}\nCBSDA sda 0 {CB}\nCBSCL scl 0 {CB}"),
    };
    eng.add(
        Box::new(bench),
        &[("vin", "vin"), ("sda", "sda"), ("scl", "scl")],
        &[],
        0,
    )
    .unwrap();
    let header = [("SDA", "sda"), ("SCL", "scl"), ("VDD", "vin"), ("GND", "gnd")];
    let ctl = I2cScriptedController::new("U1", I2cMode::Standard, 100e3, ops)
        .with_start(T_STARTUP.saturating_add(SimTime::from_us(10)));
    let ctl_log = ctl.log();
    eng.add(Box::new(ctl), &header, &[], 0).unwrap();
    let reg = registry();
    let params = params.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    let module = reg
        .build(
            "rust:bme280",
            ComponentSpec {
                refdes: "U2",
                part_id: "bosch.bme280",
                params: &params,
                firmware: None,
                pins: &[],
                seed: 0,
            },
        )
        .map_err(|e| e.to_string())?;
    eng.add(
        module,
        &[("VDD", "vin"), ("GND", "gnd"), ("SCL", "scl"), ("SDA", "sda")],
        &[],
        0,
    )
    .unwrap();
    let m1 = I2cMonitor::new("M1", I2cMode::Standard);
    let m2 = I2cMonitor::new("M2", I2cMode::Standard);
    let mon = [m1.log(), m2.log()];
    eng.add(Box::new(m1), &header, &[], 0).unwrap();
    eng.add(
        Box::new(m2),
        &[
            ("SDA", bsda.as_str()),
            ("SCL", bscl.as_str()),
            ("VDD", bvcc.as_str()),
            ("GND", "gnd"),
        ],
        &[],
        0,
    )
    .unwrap();
    let session = eng
        .elaborate()
        .map_err(|e| e.to_string())?
        .into_session(SessionConfig {
            quantum: SimTime::from_us(1),
            max_step: 2e-7,
            ..SessionConfig::default()
        })
        .map_err(|e| e.to_string())?;
    Ok(Rig {
        session,
        ctl: ctl_log,
        mon,
    })
}

impl Rig {
    /// Run until the script is done; the warnings on the way.
    fn run(&mut self, limit: SimTime) -> Vec<(String, String)> {
        let mut warnings = Vec::new();
        let mut t = self.session.now();
        while t < limit && !self.ctl.lock().unwrap().done {
            t = t.saturating_add(SimTime::from_us(100));
            self.session.run_until(t).unwrap();
            for (refdes, h) in self.session.commit().unwrap() {
                if let Health::Warning(w) = h {
                    warnings.push((refdes, w));
                }
            }
        }
        assert!(self.ctl.lock().unwrap().done, "script did not finish by {limit:?}");
        warnings
    }

    /// The module's supply current (A) sampled every `step` for `span`.
    fn supply(&mut self, span: SimTime, step: SimTime) -> Vec<(f64, f64)> {
        let end = self.session.now().saturating_add(span);
        let mut out = Vec::new();
        while self.session.now() < end {
            let t = self.session.now().saturating_add(step);
            self.session.run_until(t).unwrap();
            out.push((t.as_secs_f64(), -self.session.value("i(vin)").unwrap()));
        }
        out
    }

    fn decoded(&self, side: usize) -> Vec<I2cEvent> {
        decode(self.mon[side].lock().unwrap().edges.iter().map(|e| (e.line, e.high)))
    }

    fn worst(&self, side: usize, rise: bool, line: I2cLine) -> f64 {
        let log = self.mon[side].lock().unwrap();
        let v = if rise { &log.rise } else { &log.fall };
        v[line as usize].iter().copied().fold(0.0, f64::max)
    }
}

/// The bytes read in each read transfer, in order.
fn reads(ev: &[I2cEvent]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut reading = false;
    for e in ev {
        match e {
            I2cEvent::Address { read, ack, .. } => {
                reading = *read && *ack;
                if reading {
                    out.push(Vec::new());
                }
            }
            I2cEvent::Data { byte, .. } if reading => out.last_mut().unwrap().push(*byte),
            I2cEvent::Stop | I2cEvent::Start { .. } => reading = false,
            _ => {}
        }
    }
    out
}

fn read(addr: u8, register: u8, len: usize) -> I2cOp {
    I2cOp::WriteRead {
        addr,
        data: vec![register],
        len,
    }
}

const POLLS: usize = 40;
const AIR: Ambient = Ambient {
    temperature: 21.37,
    pressure: 98765.4,
    humidity: 43.21,
};

/// Id, calibration, a forced ×1/×1/×1 measurement (8 ms), status polls and
/// the data burst.
fn measure_script(addr: u8) -> Vec<I2cOp> {
    let mut ops = vec![
        read(addr, reg::ID, 1),
        read(addr, reg::CALIB00, 26),
        read(addr, reg::CALIB26, 7),
        I2cOp::Write {
            addr,
            data: vec![reg::CTRL_HUM, 0b001, reg::CTRL_MEAS, (0b001 << 5) | (0b001 << 2) | 0b01],
        },
    ];
    ops.extend((0..POLLS).map(|_| read(addr, reg::STATUS, 1)));
    ops.push(read(addr, reg::PRESS_MSB, 8));
    ops
}

/// What firmware computes from the reads: (°C, Pa, %RH).
fn compensated(r: &[Vec<u8>]) -> (Trim, f64, f64, f64) {
    let trim = Trim::from_registers(&r[1].clone().try_into().unwrap(), &r[2].clone().try_into().unwrap());
    let d = r.last().unwrap();
    let b20 = |k: usize| (i32::from(d[k]) << 12) | (i32::from(d[k + 1]) << 4) | (i32::from(d[k + 2]) >> 4);
    let (t, t_fine) = trim.compensate_t(b20(3));
    let p = f64::from(trim.compensate_p(b20(0), t_fine)) / 256.0;
    let h = f64::from(trim.compensate_h((i32::from(d[6]) << 8) | i32::from(d[7]), t_fine)) / 1024.0;
    (trim, f64::from(t) / 100.0, p, h)
}

fn air_params() -> Vec<(&'static str, ParamValue)> {
    vec![
        ("temperature", ParamValue::Number(AIR.temperature)),
        ("pressure", ParamValue::Number(AIR.pressure)),
        ("humidity", ParamValue::Number(AIR.humidity)),
    ]
}

/// Read the air through the module at `vin`; checks both sides of the
/// shifter and returns (header rise, header fall, sensor rise, sensor
/// fall) worst cases in ns, SDA and SCL together.
fn reads_the_air_at(vin: f64) -> [f64; 4] {
    let mut r = rig(vin, &air_params(), measure_script(0x76)).unwrap();
    // The 3.3 V rail and both sides' idle levels at the operating point.
    let v = |r: &mut Rig, n: &str| r.session.value(&format!("v({n})")).unwrap();
    let rail = v(&mut r, "u2.bvcc");
    let (sda, bsda) = (v(&mut r, "sda"), v(&mut r, "u2.bsda"));
    eprintln!("VIN {vin} V: 3.3 V rail {rail:.4} V, SDA idles at {sda:.4} V, sensor-side SDA at {bsda:.4} V");
    assert!((sda - vin).abs() < 1e-3, "the header side idles at VIN: {sda}");
    assert!((bsda - rail).abs() < 1e-3, "the sensor side idles at the rail: {bsda}");
    if vin > 3.4 {
        assert!((rail - 3.3).abs() < 5e-3, "regulated: {rail}");
    } else {
        // In dropout the rail is VIN less the pass device's drop.
        assert!(rail < vin && rail > vin - 0.01, "{rail}");
    }
    let warnings = r.run(SimTime::from_ms(40));
    assert!(warnings.is_empty(), "{warnings:?}");
    let ev = r.decoded(0);
    assert_eq!(
        ev,
        r.ctl.lock().unwrap().events,
        "header: decoded = the controller's view"
    );
    assert_eq!(r.decoded(1), ev, "the sensor side carries the same traffic");
    for (k, m) in r.mon.iter().enumerate() {
        let log = m.lock().unwrap();
        assert!(log.violations.is_empty(), "side {k}: {:?}", log.violations);
    }
    let rd = reads(&ev);
    assert_eq!(rd.len(), 3 + POLLS + 1);
    assert_eq!(rd[0], [0x60]);
    let (trim, t, p, h) = compensated(&rd);
    assert_eq!(trim, Trim::TYPICAL);
    eprintln!("  T {t:.2} °C, P {p:.2} Pa, H {h:.3} %RH (air {AIR:?})");
    assert!((t - AIR.temperature).abs() <= 0.01, "{t}");
    assert!((p - AIR.pressure).abs() <= 1.5, "{p}");
    assert!((h - AIR.humidity).abs() <= 0.01, "{h}");
    let worst = |side, rise| r.worst(side, rise, I2cLine::Sda).max(r.worst(side, rise, I2cLine::Scl)) * 1e9;
    let times = [worst(0, true), worst(0, false), worst(1, true), worst(1, false)];
    eprintln!(
        "  VIN {vin} V: header tr {:.0} ns tf {:.1} ns; sensor side tr {:.0} ns tf {:.1} ns",
        times[0], times[1], times[2], times[3]
    );
    times
}

#[test]
fn reads_the_air_through_the_shifters_at_3v3() {
    let [tr_a, tf_a, tr_b, tf_b] = reads_the_air_at(3.3);
    // Header: 10 kΩ against 50 pF of wiring plus the controller's, the
    // MOSFET's drain and the monitor's pins; tr = 0.847·R·C.
    assert!((400.0..1000.0).contains(&tr_a), "{tr_a}");
    // Sensor side: 10 kΩ against the BME280's pin and the MOSFET's source
    // (no wiring), faster.
    assert!(tr_b > 50.0 && tr_b < tr_a, "{tr_b}");
    assert!(tf_a < 300.0 && tf_b < 300.0, "{tf_a} {tf_b}");
}

#[test]
fn reads_the_air_through_the_shifters_at_5v() {
    let [tr_a, _, tr_b, _] = reads_the_air_at(5.0);
    assert!((400.0..1000.0).contains(&tr_a), "{tr_a}");
    assert!(tr_b > 50.0 && tr_b < tr_a, "{tr_b}");
}

/// The module's VIN current while the sensor sleeps and through one forced
/// measurement with the bus idle (§9.5 charge), at `vin`: (idle A, peak A,
/// measurement charge C).
fn supply_at(vin: f64) -> (f64, f64, f64) {
    let ops = vec![
        read(0x76, reg::ID, 1),
        I2cOp::Write {
            addr: 0x76,
            data: vec![reg::CTRL_HUM, 0b001, reg::CTRL_MEAS, (0b001 << 5) | (0b001 << 2) | 0b01],
        },
    ];
    let mut r = rig(vin, &air_params(), ops).unwrap();
    let before = r.session.value("i(vin)").map(|i| -i).unwrap();
    r.run(SimTime::from_ms(10));
    let start = r.ctl.lock().unwrap().events.len();
    assert!(start > 0);
    let s = r.supply(SimTime::from_ms(12), SimTime::from_us(20));
    let idle = s.last().unwrap().1;
    let peak = s.iter().map(|x| x.1).fold(0.0, f64::max);
    let dt = 20e-6;
    let q: f64 = s.iter().map(|x| (x.1 - idle) * dt).sum();
    eprintln!(
        "VIN {vin} V: {:.3} µA before any traffic, {:.3} µA asleep after, peak {:.1} µA, measurement charge {:.3} µC",
        before * 1e6,
        idle * 1e6,
        peak * 1e6,
        q * 1e6
    );
    (idle, peak, q)
}

#[test]
fn supply_current_comes_from_the_regulator_and_the_sensor() {
    // §9.5: 205 + 350·2 + 714·2.5 + 340·2.5 µA·ms for T, P, H ×1.
    let charge = (205.0 + 350.0 * 2.0 + 714.0 * 2.5 + 340.0 * 2.5) * 1e-9;
    for vin in [3.3, 5.0] {
        let (idle, peak, q) = supply_at(vin);
        // XC6206 IDD 1 µA (more at the dropout edge) plus IDDSL 0.1 µA.
        assert!((0.9e-6..16e-6).contains(&idle), "{vin} V idle {idle}");
        // IDDP 714 µA through the regulator; C2 to C4 smooth the steps.
        assert!(
            peak > SupplyPhase::Pressure.current() * 0.9 && peak < 800e-6,
            "{vin} V peak {peak}"
        );
        assert!((q - charge).abs() < 0.05 * charge, "{vin} V charge {q} vs {charge}");
    }
    let (idle5, _, _) = supply_at(5.0);
    assert!(idle5 < 1.5e-6, "regulating at 5 V: {idle5}");
}

#[test]
fn the_address_jumper_and_a_pasted_calibration_dump() {
    let part = Trim {
        t1: 28485,
        t2: 26584,
        p1: 37865,
        h2: 359,
        h4: 330,
        ..Trim::TYPICAL
    };
    let (a, b) = part.registers();
    let hex = |x: &[u8]| x.iter().map(|v| format!("{v:02X}")).collect::<Vec<_>>().join(" ");
    let mut params = air_params();
    params.push(("address", ParamValue::Number(f64::from(0x77))));
    params.push(("calib_88", ParamValue::Text(hex(&a))));
    params.push(("calib_e1", ParamValue::Text(hex(&b))));
    let mut ops = vec![read(0x76, reg::ID, 1)];
    ops.extend(measure_script(0x77));
    let mut r = rig(3.3, &params, ops).unwrap();
    r.run(SimTime::from_ms(40));
    let ev = r.decoded(0);
    assert!(
        matches!(
            ev[1],
            I2cEvent::Address {
                addr: 0x76,
                ack: false,
                ..
            }
        ),
        "{ev:?}"
    );
    let rd = reads(&ev);
    let (trim, t, p, h) = compensated(&rd);
    assert_eq!(trim, part, "the dump reads back");
    assert!((t - AIR.temperature).abs() <= 0.01 && (p - AIR.pressure).abs() <= 1.5 && (h - AIR.humidity).abs() <= 0.01);
    // A bad jumper value or calibration names the module.
    for (k, v, want) in [
        ("address", ParamValue::Number(0x78 as f64), "0x76"),
        ("dig_h4", ParamValue::Number(4096.0), "signed 12-bit"),
    ] {
        let e = rig(3.3, &[(k, v)], vec![]).err().expect(want);
        assert!(e.contains("U2") && e.contains(want), "{e}");
    }
}
