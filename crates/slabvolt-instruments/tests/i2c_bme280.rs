//! The BME280 at the pin level (roadmap B2), against Bosch
//! BST-BME280-DS001-24: a scripted UM10204 controller reads the chip id
//! and the calibration, starts a forced measurement, polls `status` until
//! the conversion is done and reads the data registers, with real pull-ups
//! and bus capacitance in the analog solver. The compensated readings (the
//! datasheet's integer formulas) must give back the ambient air.

use std::sync::{Arc, Mutex};

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_component_api::bus::i2c::{I2cEvent, I2cMode, I2cOp};
use slabvolt_component_api::{Component, ComponentInfo, ElabCtx, ElabError, Health, PinKind, PinSpec, SolutionView};
use slabvolt_components::i2c::bme280::{Ambient, Bme280, Bme280Core, T_STARTUP, Trim, measurement_time, reg};
use slabvolt_components::i2c::{ControllerLog, I2cMonitor, I2cScriptedController, MonitorLog};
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

struct Rig {
    session: Session,
    ctl: Arc<Mutex<ControllerLog>>,
    mon: Arc<Mutex<MonitorLog>>,
    sensor: Arc<Mutex<Bme280Core>>,
}

/// SDO and CSB as the board ties them.
#[derive(Clone, Copy)]
struct Straps {
    sdo_high: bool,
    csb_low: bool,
}

const I2C: Straps = Straps {
    sdo_high: false,
    csb_low: false,
};

fn rig(ambient: Ambient, straps: Straps, ops: Vec<I2cOp>) -> Rig {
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
        deck: "VDD vdd 0 DC 3.3\nRPSDA vdd sda 4.7k\nRPSCL vdd scl 4.7k\nCBSDA sda 0 50p\nCBSCL scl 0 50p".into(),
    };
    eng.add(
        Box::new(bench),
        &[("vdd", "vdd"), ("sda", "sda"), ("scl", "scl")],
        &[],
        0,
    )
    .unwrap();
    let bus = [("SDA", "sda"), ("SCL", "scl"), ("VDD", "vdd"), ("GND", "gnd")];
    // The part answers from tstartup on.
    let ctl = I2cScriptedController::new("U1", I2cMode::Standard, 100e3, ops)
        .with_start(T_STARTUP.saturating_add(SimTime::from_us(10)));
    let ctl_log = ctl.log();
    eng.add(Box::new(ctl), &bus, &[], 0).unwrap();
    let b = Bme280::new("U3");
    let sensor = b.device();
    sensor.lock().unwrap().set_ambient(ambient);
    let sdo = if straps.sdo_high { "vdd" } else { "gnd" };
    let csb = if straps.csb_low { "gnd" } else { "vdd" };
    eng.add(
        Box::new(b),
        &[
            ("VDD", "vdd"),
            ("VDDIO", "vdd"),
            ("GND_1", "gnd"),
            ("GND_7", "gnd"),
            ("CSB", csb),
            ("SDI", "sda"),
            ("SCK", "scl"),
            ("SDO", sdo),
        ],
        &[],
        0,
    )
    .unwrap();
    let mon = I2cMonitor::new("M1", I2cMode::Standard);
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
        sensor,
    }
}

impl Rig {
    fn run(&mut self, limit: SimTime) -> Vec<(String, String)> {
        let mut warnings = Vec::new();
        let mut t = SimTime::ZERO;
        while t < limit {
            t = t.saturating_add(SimTime::from_us(100));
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

/// The bytes read in each read transfer (after a read address), in order.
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

/// What firmware does with the calibration registers (Table 16).
fn trim_from(a: &[u8], b: &[u8]) -> Trim {
    let u = |k: usize| u16::from_le_bytes([a[k], a[k + 1]]);
    let s = |k: usize| u(k) as i16;
    Trim {
        t1: u(0),
        t2: s(2),
        t3: s(4),
        p1: u(6),
        p2: s(8),
        p3: s(10),
        p4: s(12),
        p5: s(14),
        p6: s(16),
        p7: s(18),
        p8: s(20),
        p9: s(22),
        h1: a[25],
        h2: i16::from_le_bytes([b[0], b[1]]),
        h3: b[2],
        h4: (i16::from(b[3] as i8) << 4) | i16::from(b[4] & 0x0f),
        h5: (i16::from(b[5] as i8) << 4) | i16::from(b[4] >> 4),
        h6: b[6] as i8,
    }
}

const POLLS: usize = 40;

fn measure_script(addr: u8) -> Vec<I2cOp> {
    let mut ops = vec![
        I2cOp::WriteRead {
            addr,
            data: vec![reg::ID],
            len: 1,
        },
        I2cOp::WriteRead {
            addr,
            data: vec![reg::CALIB00],
            len: 26,
        },
        I2cOp::WriteRead {
            addr,
            data: vec![reg::CALIB26],
            len: 7,
        },
        // osrs_h ×1; osrs_t ×1, osrs_p ×1, forced: 1 + 2 + 2.5 + 2.5 = 8 ms.
        I2cOp::Write {
            addr,
            data: vec![reg::CTRL_HUM, 0b001, reg::CTRL_MEAS, (0b001 << 5) | (0b001 << 2) | 0b01],
        },
    ];
    for _ in 0..POLLS {
        ops.push(I2cOp::WriteRead {
            addr,
            data: vec![reg::STATUS],
            len: 1,
        });
    }
    ops.push(I2cOp::WriteRead {
        addr,
        data: vec![reg::PRESS_MSB],
        len: 8,
    });
    ops
}

#[test]
fn forced_measurement_reads_back_the_ambient_air() {
    let air = Ambient {
        temperature: 21.37,
        pressure: 98765.4,
        humidity: 43.21,
    };
    let mut r = rig(air, I2C, measure_script(0x76));
    let warnings = r.run(SimTime::from_ms(40));
    assert!(warnings.is_empty(), "{warnings:?}");
    let ev = r.decoded();
    assert_eq!(
        ev,
        r.ctl.lock().unwrap().events,
        "decoded from the lines = the controller's view"
    );
    assert!(r.mon.lock().unwrap().violations.is_empty());
    let reads = reads(&ev);
    assert_eq!(reads.len(), 3 + POLLS + 1);
    assert_eq!(reads[0], [0x60], "chip id");
    let trim = trim_from(&reads[1], &reads[2]);
    assert_eq!(trim, Trim::TYPICAL);
    let status: Vec<u8> = reads[3..3 + POLLS].iter().map(|b| b[0]).collect();
    let busy = status.iter().take_while(|s| **s & 0x08 != 0).count();
    assert!(busy > 0 && status[busy..].iter().all(|s| *s == 0), "{status:?}");
    let d = &reads[3 + POLLS];
    let b20 = |k: usize| (i32::from(d[k]) << 12) | (i32::from(d[k + 1]) << 4) | (i32::from(d[k + 2]) >> 4);
    let (t, t_fine) = trim.compensate_t(b20(3));
    let p = f64::from(trim.compensate_p(b20(0), t_fine)) / 256.0;
    let h = f64::from(trim.compensate_h((i32::from(d[6]) << 8) | i32::from(d[7]), t_fine)) / 1024.0;
    let t = f64::from(t) / 100.0;
    // ×1 oversampling without the filter: 16-bit temperature and pressure
    // (5.0 mK and 2.6 Pa steps with this trim), 16-bit humidity.
    eprintln!(
        "{busy} status polls busy over {:.1} ms; T {t:.2} °C (air {}), P {p:.2} Pa (air {}), H {h:.3} %RH (air {})",
        measurement_time(1, 1, 1).as_secs_f64() * 1e3,
        air.temperature,
        air.pressure,
        air.humidity
    );
    assert!((t - air.temperature).abs() <= 0.01, "{t}");
    assert!((p - air.pressure).abs() <= 1.5, "{p}");
    assert!((h - air.humidity).abs() <= 0.01, "{h}");
    assert_eq!(r.sensor.lock().unwrap().measurements(), 1);
}

#[test]
fn sdo_high_moves_the_address_to_0x77() {
    let ops = vec![
        I2cOp::WriteRead {
            addr: 0x76,
            data: vec![reg::ID],
            len: 1,
        },
        I2cOp::WriteRead {
            addr: 0x77,
            data: vec![reg::ID],
            len: 1,
        },
    ];
    let mut r = rig(Ambient::ROOM, Straps { sdo_high: true, ..I2C }, ops);
    r.run(SimTime::from_ms(5));
    let ev = r.decoded();
    let acks: Vec<(u8, bool)> = ev
        .iter()
        .filter_map(|e| match e {
            I2cEvent::Address { addr, ack, .. } => Some((*addr, *ack)),
            _ => None,
        })
        .collect();
    assert_eq!(acks, [(0x76, false), (0x77, true), (0x77, true)]);
    assert_eq!(reads(&ev), [vec![0x60]]);
}

#[test]
fn csb_low_selects_spi_and_the_part_ignores_i2c() {
    let ops = vec![I2cOp::WriteRead {
        addr: 0x76,
        data: vec![reg::ID],
        len: 1,
    }];
    let mut r = rig(Ambient::ROOM, Straps { csb_low: true, ..I2C }, ops);
    let warnings = r.run(SimTime::from_ms(5));
    let ev = r.decoded();
    assert!(matches!(ev[1], I2cEvent::Address { ack: false, .. }), "{ev:?}");
    assert!(
        warnings
            .iter()
            .any(|(who, w)| who == "U3" && w.contains("U3") && w.contains("CSB")),
        "{warnings:?}"
    );
}
