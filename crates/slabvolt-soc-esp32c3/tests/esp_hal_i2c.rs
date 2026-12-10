//! I²C end to end (roadmap B2): esp-hal firmware on the ESP32-C3's I2C0
//! talks to a 24LC02B EEPROM through the analog circuit.
//!
//! `firmware/esp32c3-esp-hal-i2c` is booted the real way (mask ROM,
//! ESP-IDF bootloader, app; see `esp_hal_blinky.rs`) and then placed on a
//! board: GPIO4 (SDA) and GPIO5 (SCL) are open-drain pads with the
//! internal pull-ups that esp-hal turns on, the board adds pull-ups to
//! 3.3 V and wiring capacitance, and the EEPROM is the datasheet-fitted
//! `Eeprom24lc02b` (open-drain SDA at VOL 0.4 V / 3 mA, 10 pF pins, the
//! 3 ms typical write cycle). The app page-writes "Ohmforge", ACK-polls
//! through the write cycle, reads the page back and addresses an absent
//! device; every level the chip and the EEPROM see comes from the solver's
//! 0.3 / 0.7 VDD crossings. These tests skip without the fetched ROM and
//! bootloader unless `OF_REQUIRE_ESP_ROM` is set.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use slabvolt_analog::devices::{Capacitor, Resistor, SourceValue, VoltageSource};
use slabvolt_component_api::bus::i2c::{I2cEvent, I2cLine, I2cMode};
use slabvolt_component_api::{
    Component, ComponentInfo, ElabCtx, ElabError, Health, ParamValue, PinKind, PinSpec, SolutionView,
};
use slabvolt_components::i2c::eeprom::{Eeprom24lc02b, Eeprom24xx02, T_WC_TYP};
use slabvolt_components::i2c::{I2cMonitor, MonitorLog};
use slabvolt_core::SimTime;
use slabvolt_engine::{ComponentSpec, EngineBuilder, Firmware, Registry, SessionConfig};
use slabvolt_soc_esp32c3::Esp32c3;
use slabvolt_soc_esp32c3::bootloader::espflash_flash_image;

const PARTITIONS: &[u8] = include_bytes!("../../../firmware/esp32c3-esp-hal-i2c/partitions.bin");
const APP: &[u8] = include_bytes!("../../../firmware/esp32c3-esp-hal-i2c/i2c_eeprom.bin");
const BANNER: &str = "ohmforge esp-hal i2c eeprom\n";
const VDD: f64 = 3.3;

/// The app booted from power-on until it has printed its banner; the app
/// then waits 500 us before it touches I2C0, so the board is attached in
/// time.
fn booted() -> Option<Esp32c3> {
    static SOC: OnceLock<Option<Esp32c3>> = OnceLock::new();
    SOC.get_or_init(|| {
        let (rom, bootloader) = (common::rom()?, common::bootloader()?);
        let mut soc = Esp32c3::new();
        soc.write_flash(0, &espflash_flash_image(&bootloader).expect("bootloader image"));
        soc.write_flash(0x8000, PARTITIONS);
        soc.write_flash(0x1_0000, APP);
        soc.power_on_rom(&rom);
        let mut t = SimTime::ZERO;
        while !soc.uart_text().contains(BANNER) {
            assert!(t < SimTime::from_ms(100), "no banner: {:?}", soc.uart_text());
            t = t.saturating_add(SimTime::from_us(100));
            soc.run_until(t);
        }
        assert!(soc.resets().is_empty(), "{:?}", soc.resets());
        Some(soc)
    })
    .clone()
}

/// The 3.3 V supply, the pull-ups and the wiring capacitance.
struct Board {
    info: ComponentInfo,
    rp: f64,
    cb: f64,
}

impl Component for Board {
    fn info(&self) -> &ComponentInfo {
        &self.info
    }
    fn elaborate(&mut self, cx: &mut dyn ElabCtx) -> Result<(), ElabError> {
        let vdd = cx.pin_node("vdd")?;
        cx.add_device(Box::new(VoltageSource::new("board.vdd", vdd, 0, SourceValue::dc(VDD))))?;
        for line in ["sda", "scl"] {
            let n = cx.pin_node(line)?;
            cx.add_device(Box::new(Resistor::new(&format!("board.rp_{line}"), vdd, n, self.rp)))?;
            cx.add_device(Box::new(Capacitor::new(
                &format!("board.cb_{line}"),
                n,
                0,
                self.cb,
                None,
            )))?;
        }
        Ok(())
    }
    fn terminal_currents(&self, _view: &dyn SolutionView, out: &mut [f64]) {
        out.fill(0.0);
    }
    fn reports_terminal_currents(&self) -> bool {
        false
    }
}

struct Run {
    uart: String,
    eeprom: Arc<Mutex<Eeprom24xx02>>,
    mon: Arc<Mutex<MonitorLog>>,
    warnings: Vec<(String, String)>,
    /// When the board was attached (the chip's time after booting).
    start: SimTime,
}

fn run(rp: f64, cb: f64) -> Option<Run> {
    let soc = booted()?;
    let start = soc.hart.local_time();
    let mut reg = Registry::new();
    slabvolt_soc_esp32c3::register(&mut reg);
    let mut eng = EngineBuilder::new("gnd");
    eng.net("vdd").net("sda").net("scl");
    let board = Board {
        info: ComponentInfo {
            part_id: "test.board".into(),
            refdes: "BOARD".into(),
            pins: ["vdd", "sda", "scl"]
                .iter()
                .map(|n| PinSpec {
                    name: (*n).into(),
                    kind: PinKind::Passive,
                })
                .collect(),
        },
        rp,
        cb,
    };
    eng.add(
        Box::new(board),
        &[("vdd", "vdd"), ("sda", "sda"), ("scl", "scl")],
        &[],
        0,
    )
    .unwrap();

    let params: BTreeMap<String, ParamValue> = [
        (
            "inputs".to_owned(),
            ParamValue::List(vec!["GPIO4".into(), "GPIO5".into()]),
        ),
        ("quiescent_a".to_owned(), ParamValue::Number(0.0)),
    ]
    .into_iter()
    .collect();
    let pins = [("3V3", "vdd"), ("GND", "gnd"), ("GPIO4", "sda"), ("GPIO5", "scl")];
    let names: Vec<String> = pins.iter().map(|(p, _)| (*p).to_owned()).collect();
    let chip = reg
        .build(
            "rust:esp32c3",
            ComponentSpec {
                refdes: "U1",
                part_id: "espressif.esp32-c3",
                params: &params,
                firmware: Some(Firmware::Booted(Box::new(soc))),
                pins: &names,
                seed: 0,
            },
        )
        .unwrap();
    eng.add(chip, &pins, &[], 0).unwrap();

    let eeprom = Eeprom24lc02b::new("U2");
    let model = eeprom.device();
    eng.add(
        Box::new(eeprom),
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
    let log = mon.log();
    eng.add(
        Box::new(mon),
        &[("SDA", "sda"), ("SCL", "scl"), ("VDD", "vdd"), ("GND", "gnd")],
        &[],
        0,
    )
    .unwrap();

    let mut s = eng
        .elaborate()
        .unwrap()
        .into_session(SessionConfig {
            quantum: SimTime::from_us(10),
            max_step: 2e-7,
            ..SessionConfig::default()
        })
        .unwrap();
    let mut warnings = Vec::new();
    // Session time counts from the origin (the chip's time at attach).
    let mut t = SimTime::ZERO;
    let limit = SimTime::from_ms(20);
    let uart = loop {
        t = t.saturating_add(SimTime::from_us(100));
        let stop = s.run_until(t).unwrap();
        assert_eq!(
            stop,
            slabvolt_core::Stop::Reached(s.origin().saturating_add(t)),
            "at {t:?}"
        );
        for (refdes, h) in s.commit().unwrap() {
            if let Health::Warning(w) = h {
                warnings.push((refdes, w));
            }
        }
        let uart = s
            .engine_as::<slabvolt_soc_esp32c3::Esp32c3Engine>("U1")
            .unwrap()
            .soc
            .uart_text()
            .to_owned();
        if uart.contains("done\n") || t >= limit {
            break uart;
        }
    };
    Some(Run {
        uart,
        eeprom: model,
        mon: log,
        warnings,
        start,
    })
}

fn lines(uart: &str) -> Vec<&str> {
    uart.split_once(BANNER).expect("banner").1.lines().collect()
}

#[test]
fn page_write_ack_poll_and_read_back() {
    // 4.7 kΩ and 50 pF of wiring: tr = 0.8473 · 4.7 kΩ · (50 + 10 + 10 +
    // the chip's pad) pF, well inside Standard-mode's 1000 ns.
    let Some(r) = run(4.7e3, 50e-12) else { return };
    eprintln!("{}", r.uart);
    let out = lines(&r.uart);
    assert_eq!(out[0], "write: ok", "{out:?}");
    let poll = out[1];
    assert!(poll.starts_with("poll: ") && !poll.contains("gave up"), "{out:?}");
    assert_eq!(out[2], "read: [4f, 68, 6d, 66, 6f, 72, 67, 65]", "{out:?}");
    // esp-hal guesses the NACK's source from the TX FIFO read pointer only
    // on chips where that was observed to work
    // (`i2c_master_can_estimate_nack_reason`); the C3 is not one of them.
    assert_eq!(out[3], "absent: AcknowledgeCheckFailed(Unknown)", "{out:?}");
    assert_eq!(out[4], "done");

    let dev = r.eeprom.lock().unwrap();
    assert_eq!(&dev.memory()[0x10..0x18], b"Ohmforge");
    assert_eq!(dev.write_cycles(), 1);
    // The polls the firmware counted are the ones the EEPROM refused.
    let nacks: u32 = poll
        .trim_start_matches("poll: ")
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(nacks, dev.polls_nacked(), "{poll}");
    let us: f64 = poll.rsplit(' ').nth(1).unwrap().parse().unwrap();
    // Ready within one poll (about 9 SCL periods plus software) after the
    // 3 ms write cycle.
    let t_wc = T_WC_TYP.as_secs_f64() * 1e6;
    assert!(us >= t_wc - 50.0 && us < t_wc + 250.0, "{poll}");

    let log = r.mon.lock().unwrap();
    assert!(log.violations.is_empty(), "{:?}", log.violations);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let ev = slabvolt_instruments::i2c::decode(log.edges.iter().map(|e| (e.line, e.high)));
    let writes: Vec<_> = ev
        .iter()
        .filter(|e| {
            matches!(
                e,
                I2cEvent::Address {
                    addr: 0x50,
                    read: false,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(
        writes.len() as u32,
        1 + nacks + 1 + 1,
        "page write, polls, the ready poll, read's write"
    );
    // SCL period from the monitor's VIH crossings during the page write.
    let rises: Vec<f64> = log
        .edges
        .iter()
        .filter(|e| e.line == I2cLine::Scl && e.high)
        .map(|e| e.at)
        .collect();
    let periods: Vec<f64> = rises.windows(2).map(|w| w[1] - w[0]).filter(|p| *p < 20e-6).collect();
    let mean = periods.iter().sum::<f64>() / periods.len() as f64;
    let tr = log.rise[I2cLine::Scl as usize].iter().copied().fold(0.0, f64::max);
    eprintln!(
        "attached at {:?}; SCL period {:.3} us ({:.2} kHz) over {} clocks; SCL tr max {:.0} ns; SDA tr max {:.0} ns; SDA tf max {:.1} ns",
        r.start,
        mean * 1e6,
        1e-3 / mean,
        periods.len(),
        tr * 1e9,
        log.rise[I2cLine::Sda as usize].iter().copied().fold(0.0, f64::max) * 1e9,
        log.fall[I2cLine::Sda as usize].iter().copied().fold(0.0, f64::max) * 1e9,
    );
}

/// buses.md B2 acceptance: at the pin level, 10 kΩ / 400 pF fails the
/// UM10204 rise-time check and 1.5 kΩ / 100 pF passes. The chip's own
/// pull-up (esp-hal turns it on) is in parallel with the board's, and the
/// pins add their capacitance, so the measured rise is a little off the
/// bare 0.8473 · Rp · Cb.
#[test]
fn rise_time_check_follows_rp_and_cb() {
    let Some(slow) = run(10e3, 400e-12) else { return };
    let log = slow.mon.lock().unwrap();
    let tr = log.rise[I2cLine::Scl as usize].iter().copied().fold(0.0, f64::max);
    eprintln!(
        "10 kΩ / 400 pF: SCL tr max {:.0} ns; {:?}\n{}",
        tr * 1e9,
        log.violations,
        slow.uart
    );
    assert!(tr > 1e-6, "tr {tr:e}");
    assert!(
        log.violations
            .iter()
            .any(|v| v.starts_with("M1: SCL rise time") && v.contains("Standard-mode")),
        "{:?}",
        log.violations
    );
    drop(log);

    let fast = run(1.5e3, 100e-12).unwrap();
    let log = fast.mon.lock().unwrap();
    let tr = log.rise[I2cLine::Scl as usize].iter().copied().fold(0.0, f64::max);
    eprintln!("1.5 kΩ / 100 pF: SCL tr max {:.0} ns", tr * 1e9);
    assert!(log.violations.is_empty(), "{:?}", log.violations);
    assert!(tr < 1e-6 && tr > 0.8 * 0.847_3 * 1.5e3 * 100e-12, "tr {tr:e}");
    assert!(
        lines(&fast.uart).contains(&"read: [4f, 68, 6d, 66, 6f, 72, 67, 65]"),
        "{}",
        fast.uart
    );
}
