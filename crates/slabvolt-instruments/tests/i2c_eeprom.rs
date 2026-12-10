//! The 24LC02B at the pin level (roadmap B2), against Microchip DS21709J:
//! a scripted UM10204 controller page-writes it, ACK-polls through the
//! write cycle and reads the page back, with real pull-ups and bus
//! capacitance in the analog solver. The checks are the datasheet's pin
//! limits: TOF (VIH to VIL) between 20 + 0.1·Cb ns and 250 ns, TAA (SCL
//! low to SDA valid) at most 900 ns, and no write below 1.5 V on VCC.

use std::sync::{Arc, Mutex};

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_component_api::bus::i2c::{I2cEvent, I2cLine, I2cMode, I2cOp};
use slabvolt_component_api::{Component, ComponentInfo, ElabCtx, ElabError, Health, PinKind, PinSpec, SolutionView};
use slabvolt_components::i2c::eeprom::{Eeprom24lc02b, Eeprom24xx02, T_AA_MIN, T_WC_TYP};
use slabvolt_components::i2c::{ControllerLog, I2cMonitor, I2cScriptedController, MonitorLog, OpenDrainPad};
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

/// A controller pad far stronger than the EEPROM's (2 Ω): its own falls
/// take well under a nanosecond, so every slower fall is the EEPROM's.
const STRONG: OpenDrainPad = OpenDrainPad {
    r_on: 2.0,
    c_pin: 10e-12,
};
/// The EEPROM's and the controller's pin capacitance on each line.
const C_PINS: f64 = 20e-12;

struct Rig {
    session: Session,
    ctl: Arc<Mutex<ControllerLog>>,
    mon: Arc<Mutex<MonitorLog>>,
    eeprom: Arc<Mutex<Eeprom24xx02>>,
}

fn rig(vdd: f64, rp: f64, c_wiring: f64, ops: Vec<I2cOp>) -> Rig {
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
            "VDD vdd 0 DC {vdd}\nRPSDA vdd sda {rp}\nRPSCL vdd scl {rp}\nCBSDA sda 0 {c_wiring:e}\nCBSCL scl 0 {c_wiring:e}"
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
    let ctl = I2cScriptedController::new("U1", I2cMode::Standard, 100e3, ops).with_pad(STRONG);
    let ctl_log = ctl.log();
    eng.add(Box::new(ctl), &bus, &[], 0).unwrap();
    let e = Eeprom24lc02b::new("U2");
    let eeprom = e.device();
    eng.add(
        Box::new(e),
        &[
            ("SDA", "sda"),
            ("SCL", "scl"),
            ("WP", "gnd"),
            ("VCC", "vdd"),
            ("VSS", "gnd"),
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
        eeprom,
    }
}

impl Rig {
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

    /// The EEPROM's SDA falls (the slower ones), and SCL low (VIL) to SDA
    /// low (VIL) for each SDA fall later than 350 ns after SCL low.
    fn eeprom_edges(&self) -> (Vec<f64>, Vec<f64>) {
        let log = self.mon.lock().unwrap();
        let tf: Vec<f64> = log.fall[I2cLine::Sda as usize]
            .iter()
            .copied()
            .filter(|&f| f > 3e-9)
            .collect();
        let mut taa = Vec::new();
        let mut scl_low = None;
        for e in &log.edges {
            match (e.line, e.high) {
                (I2cLine::Scl, false) => scl_low = Some(e.at),
                (I2cLine::Scl, true) => scl_low = None,
                (I2cLine::Sda, false) => {
                    if let Some(t0) = scl_low {
                        let d = e.at - t0;
                        if d > 350e-9 {
                            taa.push(d);
                        }
                    }
                }
                _ => {}
            }
        }
        (tf, taa)
    }
}

fn page_write_poll_read(polls: usize) -> Vec<I2cOp> {
    page_write_poll_read_data(polls, &[1, 2, 3, 4, 5, 6, 7, 8])
}

fn page_write_poll_read_data(polls: usize, page: &[u8]) -> Vec<I2cOp> {
    let mut data = vec![0x10];
    data.extend_from_slice(page);
    let mut ops = vec![I2cOp::Write { addr: 0x50, data }];
    for _ in 0..polls {
        ops.push(I2cOp::Write {
            addr: 0x50,
            data: vec![],
        });
    }
    ops.push(I2cOp::WriteRead {
        addr: 0x50,
        data: vec![0x10],
        len: 8,
    });
    ops
}

fn address_acks(ev: &[I2cEvent]) -> Vec<bool> {
    ev.iter()
        .filter_map(|e| match e {
            I2cEvent::Address { ack, .. } => Some(*ack),
            _ => None,
        })
        .collect()
}

#[test]
fn page_write_ack_polling_and_read_back_at_pin_level() {
    // A poll is START, address, STOP: about 10 SCL periods, 100 µs.
    let mut r = rig(3.3, 4.7e3, 100e-12, page_write_poll_read(40));
    let warnings = r.run(SimTime::from_ms(10));
    assert!(warnings.is_empty(), "{warnings:?}");
    let ev = r.decoded();
    assert_eq!(
        ev,
        r.ctl.lock().unwrap().events,
        "decoded from the lines = the controller's view"
    );
    let acks = address_acks(&ev);
    // Page write ACKed, polls NACKed until tWC has passed, then ACKed.
    assert!(acks[0]);
    let nacks = acks[1..41].iter().take_while(|a| !**a).count();
    assert!(acks[1 + nacks..].iter().all(|a| *a), "{acks:?}");
    let dev = r.eeprom.lock().unwrap();
    assert_eq!(nacks as u32, dev.polls_nacked());
    assert_eq!(&dev.memory()[0x10..0x18], &[1, 2, 3, 4, 5, 6, 7, 8]);
    let read: Vec<u8> = ev
        .iter()
        .rev()
        .filter_map(|e| match e {
            I2cEvent::Data { byte, .. } => Some(*byte),
            _ => None,
        })
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    assert_eq!(read, [1, 2, 3, 4, 5, 6, 7, 8]);
    eprintln!(
        "ACK polling: {nacks} NACKs over the {} ms write cycle",
        T_WC_TYP.as_secs_f64() * 1e3
    );
}

#[test]
fn fall_time_and_output_delay_meet_the_datasheet() {
    // 400 pF needs a stronger pull-up to keep tr under 1 µs (Table 11).
    for (rp, c_wiring) in [(4.7e3, 10e-12), (4.7e3, 100e-12), (2.2e3, 380e-12)] {
        // 0x55 reads back as eight falls per four bytes the EEPROM drives.
        let mut r = rig(3.3, rp, c_wiring, page_write_poll_read_data(40, &[0x55; 8]));
        r.run(SimTime::from_ms(10));
        let cb_pf = (c_wiring + C_PINS) * 1e12;
        let (tf, taa) = r.eeprom_edges();
        assert!(tf.len() >= 10, "{} EEPROM falls at {cb_pf} pF", tf.len());
        let (lo, hi) = (
            tf.iter().copied().fold(f64::MAX, f64::min),
            tf.iter().copied().fold(0.0, f64::max),
        );
        let min = (20.0 + 0.1 * cb_pf) * 1e-9;
        assert!(lo >= min, "Cb {cb_pf} pF: TOF {:.1} ns < {:.1} ns", lo * 1e9, min * 1e9);
        assert!(hi <= 250e-9, "Cb {cb_pf} pF: TOF {:.1} ns > 250 ns", hi * 1e9);
        assert!(!taa.is_empty());
        let taa_max = taa.iter().copied().fold(0.0, f64::max);
        // The slowest SDA change after SCL low is the EEPROM's (tSP, then
        // its internal TAA, then the output stage); the controller's own
        // data changes come 300 ns after it sees SCL low.
        assert!((T_AA_MIN.as_secs_f64()..=900e-9).contains(&taa_max), "TAA {taa_max:e}");
        eprintln!(
            "Rp {:.1} kΩ, Cb {cb_pf:.0} pF: {} falls TOF {:.1} to {:.1} ns (min {:.0} ns), TAA max {:.0} ns (limit 900 ns)",
            rp / 1e3,
            tf.len(),
            lo * 1e9,
            hi * 1e9,
            min * 1e9,
            taa_max * 1e9
        );
        let v = &r.mon.lock().unwrap().violations;
        assert!(v.is_empty(), "{v:?}");
    }
}

#[test]
fn no_write_below_the_inhibit_threshold() {
    // At 1.4 V the bus still works (the thresholds follow VCC) but the
    // write logic is disabled (§8.4): no write cycle, so the next control
    // byte is ACKed at once and the page reads back erased.
    for (vdd, written) in [(1.4, false), (1.6, true)] {
        let mut r = rig(vdd, 4.7e3, 50e-12, page_write_poll_read(1));
        r.run(SimTime::from_ms(5));
        let ev = r.decoded();
        let acks = address_acks(&ev);
        assert!(acks[0], "VCC {vdd} V: {acks:?}");
        assert_eq!(acks[1], !written, "VCC {vdd} V: the poll {acks:?}");
        let dev = r.eeprom.lock().unwrap();
        assert_eq!(dev.write_cycles(), u32::from(written), "VCC {vdd} V");
        let want: &[u8] = if written { &[1, 2, 3, 4, 5, 6, 7, 8] } else { &[0xff; 8] };
        assert_eq!(&dev.memory()[0x10..0x18], want, "VCC {vdd} V");
    }
}
