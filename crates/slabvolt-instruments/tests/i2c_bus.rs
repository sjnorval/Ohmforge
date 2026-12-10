//! B1 acceptance (`docs/design/buses.md` §8): a scripted I²C controller
//! exchanges bytes with a register-file target at both simulation levels,
//! and the pin-level traffic, decoded from the bus lines, matches the
//! transaction-level router's. At the pin level the pads are open-drain
//! stages in the analog solver with real pull-ups and bus capacitance, so
//! the rise times follow 0.8473 · Rp · Cb (NXP UM10204 Rev. 7.0 §7.1) and
//! are checked against Table 11.

use std::sync::{Arc, Mutex};

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_component_api::bus::i2c::{I2cEvent, I2cLine, I2cMode, I2cOp, I2cTarget, RISE_FACTOR, rise_time};
use slabvolt_component_api::{Component, ComponentInfo, ElabCtx, ElabError, Health, PinKind, PinSpec, SolutionView};
use slabvolt_components::i2c::{
    ControllerLog, I2cBus, I2cMonitor, I2cPinTarget, I2cRegisterFile, I2cScriptedController, MonitorLog, OpenDrainPad,
};
use slabvolt_core::SimTime;
use slabvolt_engine::{EngineBuilder, Session, SessionConfig};
use slabvolt_instruments::i2c::decode;

/// Supply, pull-ups and bus wiring capacitance as SPICE elements.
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

const VDD: f64 = 3.3;
/// Pin capacitance on each line: the controller's and the target's 10 pF.
const C_PINS: f64 = 20e-12;

struct Rig {
    session: Session,
    ctl: Arc<Mutex<ControllerLog>>,
    mon: Arc<Mutex<MonitorLog>>,
    target: Arc<Mutex<Box<dyn I2cTarget>>>,
}

fn rig(mode: I2cMode, clock_hz: f64, rp: f64, c_wiring: f64, ops: Vec<I2cOp>) -> Rig {
    rig_with_pad(mode, clock_hz, rp, c_wiring, ops, None)
}

/// As [`rig`], with the controller's pad replaced by `pad`.
fn rig_with_pad(
    mode: I2cMode,
    clock_hz: f64,
    rp: f64,
    c_wiring: f64,
    ops: Vec<I2cOp>,
    pad: Option<OpenDrainPad>,
) -> Rig {
    let nets = ["vdd", "sda", "scl"];
    let mut eng = EngineBuilder::new("gnd");
    for n in nets {
        eng.net(n);
    }
    let bench = Bench {
        info: ComponentInfo {
            part_id: "test.bench".into(),
            refdes: "BENCH".into(),
            pins: nets
                .iter()
                .map(|n| PinSpec {
                    name: (*n).into(),
                    kind: PinKind::Passive,
                })
                .collect(),
        },
        deck: format!(
            "VDD vdd 0 DC {VDD}\nRPSDA vdd sda {rp}\nRPSCL vdd scl {rp}\nCBSDA sda 0 {c_wiring:e}\nCBSCL scl 0 {c_wiring:e}"
        ),
    };
    eng.add(
        Box::new(bench),
        &[("vdd", "vdd"), ("sda", "sda"), ("scl", "scl")],
        &[],
        0,
    )
    .unwrap();
    let bus = [("SDA", "sda"), ("SCL", "scl"), ("VDD", "vdd"), ("GND", "gnd")];
    let mut ctl = I2cScriptedController::new("U1", mode, clock_hz, ops);
    if let Some(pad) = pad {
        ctl = ctl.with_pad(pad);
    }
    let ctl_log = ctl.log();
    eng.add(Box::new(ctl), &bus, &[], 0).unwrap();
    let tgt = I2cPinTarget::new("U2", mode, Box::new(I2cRegisterFile::new(0x50, 16)));
    let target = tgt.device();
    eng.add(Box::new(tgt), &bus, &[], 0).unwrap();
    let mon = I2cMonitor::new("M1", mode);
    let mon_log = mon.log();
    eng.add(Box::new(mon), &bus, &[], 0).unwrap();
    let session = eng
        .elaborate()
        .unwrap()
        .into_session(SessionConfig {
            quantum: SimTime::from_us(1),
            max_step: 2e-7,
            ..SessionConfig::default()
        })
        .unwrap();
    Rig {
        session,
        ctl: ctl_log,
        mon: mon_log,
        target,
    }
}

impl Rig {
    /// Run until the script is done (and the bus has settled), committing
    /// as the app does; returns every warning raised.
    fn run(&mut self, limit: SimTime) -> Vec<(String, String)> {
        let mut warnings = Vec::new();
        let mut t = SimTime::ZERO;
        while t < limit {
            t = t.saturating_add(SimTime::from_us(50));
            self.session.run_until(t).unwrap();
            for (refdes, h) in self.session.commit().unwrap() {
                if let Health::Warning(w) = h {
                    warnings.push((refdes, w));
                }
            }
            if self.ctl.lock().unwrap().done {
                break;
            }
        }
        assert!(self.ctl.lock().unwrap().done, "script did not finish by {limit:?}");
        warnings
    }

    fn decoded(&self) -> Vec<I2cEvent> {
        decode(self.mon.lock().unwrap().edges.iter().map(|e| (e.line, e.high)))
    }
}

fn script() -> Vec<I2cOp> {
    vec![
        // Pointer 0x02, then two data bytes.
        I2cOp::Write {
            addr: 0x50,
            data: vec![0x02, 0xA5, 0x3C],
        },
        // Pointer back to 0x02, repeated START, read both back.
        I2cOp::WriteRead {
            addr: 0x50,
            data: vec![0x02],
            len: 2,
        },
        // Nobody at 0x23: NACK, STOP.
        I2cOp::Write {
            addr: 0x23,
            data: vec![0x00],
        },
    ]
}

fn reference(ops: &[I2cOp]) -> (Vec<I2cEvent>, I2cRegisterFile) {
    struct Shared(Arc<Mutex<I2cRegisterFile>>);
    impl I2cTarget for Shared {
        fn responds_to(&self, a: u8) -> bool {
            self.0.lock().unwrap().responds_to(a)
        }
        fn addressed(&mut self, r: bool) -> bool {
            self.0.lock().unwrap().addressed(r)
        }
        fn write(&mut self, b: u8) -> bool {
            self.0.lock().unwrap().write(b)
        }
        fn read(&mut self) -> u8 {
            self.0.lock().unwrap().read()
        }
    }
    let dev = Arc::new(Mutex::new(I2cRegisterFile::new(0x50, 16)));
    let mut bus = I2cBus::new();
    bus.add(Box::new(Shared(Arc::clone(&dev))));
    let ev = bus.run(ops);
    let d = dev.lock().unwrap().clone();
    (ev, d)
}

#[test]
fn pin_level_traffic_matches_the_transaction_level() {
    let ops = script();
    let mut r = rig(I2cMode::Standard, 100e3, 4.7e3, 100e-12, ops.clone());
    let warnings = r.run(SimTime::from_ms(5));
    assert!(warnings.is_empty(), "{warnings:?}");
    let ctl = r.ctl.lock().unwrap().clone();
    assert!(ctl.errors.is_empty(), "{:?}", ctl.errors);
    let (want, want_dev) = reference(&ops);
    assert_eq!(ctl.events, want, "controller's view");
    assert_eq!(r.decoded(), want, "decoded from the bus lines");
    // The target's registers end the same at both levels.
    let mut probe = r.target.lock().unwrap();
    let mut got = Vec::new();
    // Read the register file through its own model (pointer 0, 16 bytes).
    probe.addressed(false);
    probe.write(0);
    probe.addressed(true);
    for _ in 0..16 {
        got.push(probe.read());
    }
    assert_eq!(got, want_dev.regs());
    assert!(want.contains(&I2cEvent::Data { byte: 0x3C, ack: false }));
    assert!(want.contains(&I2cEvent::Address {
        addr: 0x23,
        read: false,
        ack: false
    }));
}

#[test]
fn rise_time_follows_the_rc_of_the_pull_up_and_bus() {
    let (rp, cw) = (4.7e3, 100e-12);
    let mut r = rig(I2cMode::Standard, 100e3, rp, cw, script());
    r.run(SimTime::from_ms(5));
    let want = rise_time(rp, cw + C_PINS);
    let log = r.mon.lock().unwrap();
    for line in [I2cLine::Sda, I2cLine::Scl] {
        let rises = &log.rise[line as usize];
        assert!(rises.len() > 10, "{line:?}: {} rises", rises.len());
        for &tr in rises {
            assert!(
                ((tr - want) / want).abs() < 0.02,
                "{line:?} tr {:.1} ns, RC predicts {:.1} ns",
                tr * 1e9,
                want * 1e9
            );
        }
        // Falls are through the 133 Ω pad: far inside the 300 ns limit.
        for &tf in &log.fall[line as usize] {
            assert!(tf < 50e-9, "{line:?} tf {:.1} ns", tf * 1e9);
        }
    }
    assert!((RISE_FACTOR - 0.8473).abs() < 1e-4);
}

#[test]
fn fast_mode_with_10k_on_400pf_breaks_the_rise_time_limit() {
    // 0.8473 × 10 kΩ × 420 pF = 3.56 µs against tr(max) = 300 ns.
    let mut r = rig(I2cMode::Fast, 400e3, 10e3, 400e-12, script());
    let warnings = r.run(SimTime::from_ms(5));
    let m1: Vec<&String> = warnings.iter().filter(|(d, _)| d == "M1").map(|(_, w)| w).collect();
    assert!(!m1.is_empty(), "{warnings:?}");
    assert!(
        m1.iter()
            .any(|w| w.starts_with("M1: S") && w.contains("rise time") && w.contains("Fast-mode limit of 300 ns")),
        "{m1:?}"
    );
    // The controller synchronises to the slow SCL (UM10204 §3.1.7), so the
    // transfer still completes, only slower; no other fault is raised.
    let ctl = r.ctl.lock().unwrap().clone();
    assert!(ctl.errors.is_empty(), "{:?}", ctl.errors);
    assert_eq!(r.decoded(), reference(&script()).0);
    let log = r.mon.lock().unwrap();
    let tr = log.rise[I2cLine::Scl as usize].iter().copied().fold(0.0, f64::max);
    let want = rise_time(10e3, 400e-12 + C_PINS);
    assert!(
        ((tr - want) / want).abs() < 0.02,
        "tr {:.0} ns, want {:.0} ns",
        tr * 1e9,
        want * 1e9
    );
}

#[test]
fn fast_mode_with_2k2_on_400pf_also_breaks_it() {
    // 0.8473 × 2.2 kΩ × 420 pF = 783 ns: Rp(max) on 400 pF in Fast-mode is
    // 885 Ω, below Rp(min) = 967 Ω at 3.3 V, so no pull-up passes there.
    let mut r = rig(I2cMode::Fast, 400e3, 2.2e3, 400e-12, script());
    let warnings = r.run(SimTime::from_ms(5));
    assert!(
        warnings.iter().any(|(d, w)| d == "M1" && w.contains("rise time")),
        "{warnings:?}"
    );
}

#[test]
fn fast_mode_inside_the_pull_up_window_is_clean() {
    // Rp(min) at 3.3 V is 967 Ω; Rp(max) on 120 pF is 2.95 kΩ. 1.5 kΩ:
    // tr = 0.8473 × 1.5 kΩ × 120 pF = 153 ns.
    let ops = script();
    let mut r = rig(I2cMode::Fast, 400e3, 1.5e3, 100e-12, ops.clone());
    let warnings = r.run(SimTime::from_ms(2));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(r.decoded(), reference(&ops).0);
}

#[test]
fn a_pull_up_too_strong_for_the_pad_is_reported_by_name() {
    // 100 Ω against a 133 Ω pad: SCL only falls to 1.9 V, above VIL (0.99 V).
    let mut r = rig(I2cMode::Standard, 100e3, 100.0, 100e-12, script());
    let warnings = r.run(SimTime::from_ms(5));
    let ctl = r.ctl.lock().unwrap().clone();
    assert_eq!(ctl.errors.len(), 1, "{:?}", ctl.errors);
    assert!(ctl.errors[0].starts_with("U1: SCL did not fall"), "{}", ctl.errors[0]);
    assert!(warnings.iter().any(|(d, w)| d == "U1" && w == &ctl.errors[0]));
    // Bus released afterwards: both lines back at VDD.
    let v = r.session.value("v(scl)").unwrap();
    assert!((v - VDD).abs() < 0.01, "SCL at {v} V");
}

#[test]
fn falls_faster_than_the_solver_resolves_are_measured() {
    // A 2 Ω controller pad on 25 pF falls in about 40 ps: VIH and VIL are
    // crossed in one solver step and arrive together. The monitor must
    // still take VIH first, or it measures from the previous fall (a whole
    // SCL period) and reports a false Table 11 violation.
    let pad = OpenDrainPad {
        r_on: 2.0,
        c_pin: 10e-12,
    };
    let mut r = rig_with_pad(I2cMode::Standard, 100e3, 4.7e3, 5e-12, script(), Some(pad));
    let warnings = r.run(SimTime::from_ms(5));
    assert!(warnings.is_empty(), "{warnings:?}");
    let log = r.mon.lock().unwrap();
    assert!(log.violations.is_empty(), "{:?}", log.violations);
    let falls = &log.fall[I2cLine::Scl as usize];
    assert!(falls.len() > 10, "{} SCL falls", falls.len());
    for &tf in falls {
        assert!(tf < 5e-9, "SCL tf {:.1} ns", tf * 1e9);
    }
    drop(log);
    assert_eq!(r.decoded(), reference(&script()).0);
}

/// Mean SCL period between consecutive rises, inside transfers (s).
fn scl_period(log: &MonitorLog) -> f64 {
    let rises: Vec<f64> = log
        .edges
        .iter()
        .filter(|e| e.line == I2cLine::Scl && e.high)
        .map(|e| e.at)
        .collect();
    let gaps: Vec<f64> = rises.windows(2).map(|w| w[1] - w[0]).collect();
    let short = gaps.iter().copied().fold(f64::MAX, f64::min);
    // Bits inside a byte only (the gaps across START/STOP are longer).
    let bits: Vec<f64> = gaps.into_iter().filter(|&g| g < 1.5 * short).collect();
    bits.iter().sum::<f64>() / bits.len() as f64
}

#[test]
#[ignore = "prints the measured figures"]
fn report() {
    for (mode, hz, rp, cw) in [
        (I2cMode::Standard, 100e3, 4.7e3, 100e-12),
        (I2cMode::Fast, 400e3, 1.5e3, 100e-12),
        (I2cMode::Fast, 400e3, 2.2e3, 400e-12),
        (I2cMode::Fast, 400e3, 10e3, 400e-12),
    ] {
        let mut r = rig(mode, hz, rp, cw, script());
        let warnings = r.run(SimTime::from_ms(5));
        let max = |v: &Vec<f64>| v.iter().copied().fold(0.0, f64::max);
        let (tr, tf, f_scl) = {
            let log = r.mon.lock().unwrap();
            (
                max(&log.rise[I2cLine::Scl as usize]),
                max(&log.fall[I2cLine::Scl as usize]),
                1.0 / scl_period(&log),
            )
        };
        let decoded_ok = r.decoded() == reference(&script()).0;
        println!(
            "{} {:.0} kHz, Rp {:.1} kΩ, Cb {:.0} pF: SCL tr {:.1} ns (RC {:.1} ns), tf {:.1} ns, \
             SCL {:.1} kHz, decoded matches {decoded_ok}, warnings {:?}",
            mode.as_str(),
            hz / 1e3,
            rp / 1e3,
            (cw + C_PINS) * 1e12,
            tr * 1e9,
            rise_time(rp, cw + C_PINS) * 1e9,
            tf * 1e9,
            f_scl / 1e3,
            warnings.iter().map(|(_, w)| w).collect::<Vec<_>>()
        );
    }
}
