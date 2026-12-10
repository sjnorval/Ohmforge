//! BME280 end to end (roadmap B2): esp-hal firmware on the ESP32-C3's
//! I2C0 reads a BME280 through the analog circuit.
//!
//! `firmware/esp32c3-esp-hal-i2c`'s `i2c-bme280` app is booted the real
//! way (see `esp_hal_i2c.rs`) and placed on a board with 4.7 kΩ pull-ups
//! and 50 pF of wiring per line. The sensor is the datasheet model
//! (`Bme280`, BST-BME280-DS001-24) in air of a known temperature, pressure
//! and humidity. The app soft-resets it, reads the id and the calibration,
//! runs a forced measurement and polls `status` through it, then switches
//! to normal mode with the IIR filter, and prints both readings through
//! the datasheet's integer compensation. They must give back the air
//! within the output resolution.
//!
//! The second test puts the same app on a GY-BME280 breakout instead
//! (`rust:bme280` from the parts library: XC6206 regulator, 10 kΩ
//! pull-ups on both sides, 2N7002DW level shifters) with no pull-ups on
//! the board, and measures the rise times on both sides of the shifter and
//! the module's supply current, at 3.3 V with no warnings. The third
//! powers the breakout from 5 V: its header pull-ups then pull the
//! ESP32-C3's pins above VDD + 0.3 V (datasheet Table 5-4) into the pads'
//! ESD clamps, and the chip must warn once per pin with the pin voltage
//! and clamp current a hand calculation gives.
//!
//! These tests skip without the fetched ROM and bootloader unless
//! `OF_REQUIRE_ESP_ROM` is set.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use slabvolt_analog::devices::{Capacitor, Resistor, SourceValue, VoltageSource};
use slabvolt_component_api::bus::i2c::I2cMode;
use slabvolt_component_api::{
    Component, ComponentInfo, ElabCtx, ElabError, Health, ParamValue, PinKind, PinSpec, SolutionView,
};
use slabvolt_components::analog::{Env, Library};
use slabvolt_components::i2c::bme280::{Ambient, Bme280, measurement_time};
use slabvolt_components::i2c::{I2cMonitor, MonitorLog};
use slabvolt_components::{Corner, register_builtin};
use slabvolt_core::SimTime;
use slabvolt_engine::{ComponentSpec, EngineBuilder, Firmware, Registry, SessionConfig};
use slabvolt_soc_esp32c3::Esp32c3;
use slabvolt_soc_esp32c3::bootloader::espflash_flash_image;

const PARTITIONS: &[u8] = include_bytes!("../../../firmware/esp32c3-esp-hal-i2c/partitions.bin");
const APP: &[u8] = include_bytes!("../../../firmware/esp32c3-esp-hal-i2c/i2c_bme280.bin");
const BANNER: &str = "ohmforge esp-hal i2c bme280\n";
const VDD: f64 = 3.3;

/// The app booted from power-on until it has printed its banner (it then
/// waits 500 us before it touches I2C0).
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

/// The 3.3 V supply, the pull-ups (none for the breakout, which has its
/// own) and the wiring capacitance. With `vmod` the module's VIN has a
/// source of its own: at 3.3 V an ammeter in the 3V3 wire, at 5 V a 5 V
/// rail.
struct Board {
    info: ComponentInfo,
    rp: Option<f64>,
    cb: f64,
    vmod: Option<f64>,
}

impl Component for Board {
    fn info(&self) -> &ComponentInfo {
        &self.info
    }
    fn elaborate(&mut self, cx: &mut dyn ElabCtx) -> Result<(), ElabError> {
        let vdd = cx.pin_node("vdd")?;
        cx.add_device(Box::new(VoltageSource::new("board.vdd", vdd, 0, SourceValue::dc(VDD))))?;
        if let Some(v) = self.vmod {
            let vmod = cx.pin_node("vmod")?;
            cx.add_device(Box::new(VoltageSource::new("board.vmod", vmod, 0, SourceValue::dc(v))))?;
        }
        for line in ["sda", "scl"] {
            let n = cx.pin_node(line)?;
            if let Some(rp) = self.rp {
                cx.add_device(Box::new(Resistor::new(&format!("board.rp_{line}"), vdd, n, rp)))?;
            }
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
    /// The sensor's readings at the end (mode, measurement count, ...).
    sensor: Vec<(String, f64)>,
    /// The header (ESP32) side, then the sensor side of the breakout's
    /// shifter when there is one.
    mon: Vec<Arc<Mutex<MonitorLog>>>,
    warnings: Vec<(String, String)>,
    /// The breakout's VIN current (A), sampled every 100 us.
    supply: Vec<f64>,
    /// [`OP_PROBES`] at the operating point, before the app touches I2C0.
    op: Vec<f64>,
}

/// Read at the operating point: the lines, the 3V3 rail, the GPIO4 (SDA)
/// and GPIO5 (SCL) clamps to 3V3, and the 3V3 source's current.
const OP_PROBES: [&str; 6] = [
    "v(sda)",
    "v(scl)",
    "v(vdd)",
    "i(u1_gpio4_esd_vdd)",
    "i(u1_gpio5_esd_vdd)",
    "i(board.vdd)",
];

/// What the ESP32-C3 talks to.
#[derive(Clone, Copy)]
enum Fixture {
    /// A bare BME280 with 4.7 kΩ pull-ups on the board.
    Chip,
    /// The GY-BME280 breakout, its own pull-ups only, its VIN at `vin`.
    Breakout { vin: f64 },
}

/// Run the app against `fixture` until it prints `done` or `limit`.
fn run(air: Ambient, fixture: Fixture, limit: SimTime) -> Option<Run> {
    let soc = booted()?;
    let mut reg = Registry::new();
    slabvolt_soc_esp32c3::register(&mut reg);
    let vin = match fixture {
        Fixture::Breakout { vin } => Some(vin),
        Fixture::Chip => None,
    };
    let breakout = vin.is_some();
    if breakout {
        let parts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parts");
        let lib = Arc::new(Library::load_dir(&parts).expect("parts library"));
        register_builtin(&mut reg, lib, Corner::Typical, Env::default());
    }
    let mut eng = EngineBuilder::new("gnd");
    eng.net("vdd").net("sda").net("scl");
    let mut board_pins = vec![("vdd", "vdd"), ("sda", "sda"), ("scl", "scl")];
    if breakout {
        eng.net("vmod");
        board_pins.push(("vmod", "vmod"));
    }
    let board = Board {
        info: ComponentInfo {
            part_id: "test.board".into(),
            refdes: "BOARD".into(),
            pins: board_pins
                .iter()
                .map(|(n, _)| PinSpec {
                    name: (*n).into(),
                    kind: PinKind::Passive,
                })
                .collect(),
        },
        rp: (!breakout).then_some(4.7e3),
        cb: 50e-12,
        vmod: vin,
    };
    eng.add(Box::new(board), &board_pins, &[], 0).unwrap();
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

    let header = [("SDA", "sda"), ("SCL", "scl"), ("VDD", "vdd"), ("GND", "gnd")];
    let mut mons = Vec::new();
    let mon = I2cMonitor::new("M1", I2cMode::Standard);
    mons.push(mon.log());
    eng.add(Box::new(mon), &header, &[], 0).unwrap();
    if breakout {
        let [bvcc, bsda, bscl] = slabvolt_components::i2c::gy_bme280::GyBme280::internal_nets("U2");
        // The breakout's own nets carry one outside pin, the second
        // monitor's: the engine ties such a net to ground through 1 TΩ.
        for n in [&bvcc, &bsda, &bscl] {
            eng.no_connect(n);
        }
        let params: BTreeMap<String, ParamValue> = [
            ("temperature", air.temperature),
            ("pressure", air.pressure),
            ("humidity", air.humidity),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), ParamValue::Number(v)))
        .collect();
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
            .unwrap();
        eng.add(
            module,
            &[("VDD", "vmod"), ("GND", "gnd"), ("SCL", "scl"), ("SDA", "sda")],
            &[],
            0,
        )
        .unwrap();
        let mon = I2cMonitor::new("M2", I2cMode::Standard);
        mons.push(mon.log());
        eng.add(
            Box::new(mon),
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
    } else {
        let bme = Bme280::new("U2");
        bme.device().lock().unwrap().set_ambient(air);
        eng.add(
            Box::new(bme),
            &[
                ("VDD", "vdd"),
                ("VDDIO", "vdd"),
                ("GND_1", "gnd"),
                ("GND_7", "gnd"),
                ("CSB", "vdd"),
                ("SDI", "sda"),
                ("SCK", "scl"),
                ("SDO", "gnd"),
            ],
            &[],
            0,
        )
        .unwrap();
    }

    let mut s = eng
        .elaborate()
        .unwrap()
        .into_session(SessionConfig {
            quantum: SimTime::from_us(10),
            max_step: 2e-7,
            ..SessionConfig::default()
        })
        .unwrap();
    let op = OP_PROBES.iter().map(|n| s.value(n).unwrap_or(f64::NAN)).collect();
    let mut warnings = Vec::new();
    let mut supply = Vec::new();
    let mut t = SimTime::ZERO;
    let uart = loop {
        t = t.saturating_add(SimTime::from_us(100));
        s.run_until(t).unwrap();
        if breakout {
            supply.push(-s.value("i(board.vmod)").unwrap());
        }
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
    let sensor = s.readings("U2");
    Some(Run {
        uart,
        sensor,
        mon: mons,
        warnings,
        supply,
        op,
    })
}

fn lines(uart: &str) -> Vec<&str> {
    uart.split_once(BANNER).expect("banner").1.lines().collect()
}

/// "label: raw [..] T t P p H h" as °C, Pa, %RH.
fn reading<'a>(out: &[&'a str], label: &str) -> (f64, f64, f64, &'a str) {
    let line = out
        .iter()
        .find(|l| l.starts_with(&format!("{label}: raw")))
        .unwrap_or_else(|| panic!("no {label} reading: {out:?}"));
    let words: Vec<&str> = line.split(' ').collect();
    let num = |key: &str| -> f64 {
        let k = words.iter().position(|w| *w == key).unwrap();
        words[k + 1].parse().unwrap()
    };
    (num("T") / 100.0, num("P") / 256.0, num("H") / 1024.0, line)
}

/// One reading of the sensor's (`mode`, `measurements`).
fn sensor(r: &Run, key: &str) -> f64 {
    r.sensor
        .iter()
        .find(|(k, _)| k == key)
        .unwrap_or_else(|| panic!("no {key}: {:?}", r.sensor))
        .1
}

/// The app's output: both readings give back `air` within the output
/// resolution, and the sensor ended in normal mode.
fn check_readings(r: &Run, air: Ambient) {
    eprintln!("{}", r.uart);
    let out = lines(&r.uart);
    assert_eq!(out[0], "reset: ok", "{out:?}");
    assert_eq!(out[1], "id: 60", "{out:?}");
    assert!(out[2].starts_with("calib: T1 27504 T2 26435 P1 36477"), "{out:?}");
    assert_eq!(out[3], "forced: started", "{out:?}");
    // The conversion takes the typical 1 + 2·2 + (2·16 + 0.5) + (2·1 +
    // 0.5) = 40 ms (§9.1); the app sees it end within one status read.
    let meas = out[4];
    let us: f64 = meas.rsplit(' ').nth(1).unwrap().parse().unwrap();
    let tm = measurement_time(2, 16, 1).as_secs_f64() * 1e6;
    assert!(us >= tm - 400.0 && us <= tm + 400.0, "{meas}");
    // Output resolution (Table 1 to Table 3): 0.01 °C; pressure 0.18 Pa at
    // 20 bits plus up to 0.43 Pa from the integer formula's t_fine (see
    // slabvolt_components::i2c::bme280's tests); humidity 0.008 %RH plus its
    // 16-bit ADC step.
    for label in ["forced", "normal"] {
        let (t, p, h, line) = reading(&out, label);
        eprintln!(
            "{label}: T {t:.2} °C ({:+.3}), P {p:.3} Pa ({:+.3}), H {h:.3} %RH ({:+.4})",
            t - air.temperature,
            p - air.pressure,
            h - air.humidity
        );
        assert!((t - air.temperature).abs() <= 0.01, "{line}");
        assert!((p - air.pressure).abs() <= 0.6, "{line}");
        assert!((h - air.humidity).abs() <= 0.01, "{line}");
    }
    assert_eq!(*out.last().unwrap(), "done");
    assert_eq!(sensor(r, "mode"), 3.0, "normal mode");
    let n = sensor(r, "measurements");
    assert!(n > 5.0, "{n}");
    eprintln!("{n} measurements");
    for (k, log) in r.mon.iter().enumerate() {
        let log = log.lock().unwrap();
        assert!(log.violations.is_empty(), "monitor {k}: {:?}", log.violations);
    }
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

/// The worst rise and fall times (ns) a monitor saw, SDA and SCL together.
fn edges(log: &Arc<Mutex<MonitorLog>>) -> (f64, f64) {
    let log = log.lock().unwrap();
    let worst = |v: &[Vec<f64>; 2]| v.iter().flatten().copied().fold(0.0, f64::max) * 1e9;
    (worst(&log.rise), worst(&log.fall))
}

#[test]
fn forced_and_normal_readings_match_the_air() {
    let air = Ambient {
        temperature: 23.45,
        pressure: 100123.4,
        humidity: 41.7,
    };
    let Some(r) = run(air, Fixture::Chip, SimTime::from_ms(300)) else {
        return;
    };
    check_readings(&r, air);
}

#[test]
fn the_gy_bme280_breakout_reads_the_air_through_its_shifters() {
    let air = Ambient {
        temperature: 23.45,
        pressure: 100123.4,
        humidity: 41.7,
    };
    let Some(r) = run(air, Fixture::Breakout { vin: VDD }, SimTime::from_ms(300)) else {
        return;
    };
    check_readings(&r, air);
    // Rise times: the header lines have the breakout's 10 kΩ against the
    // wiring's 50 pF, the ESP32-C3's pad, the MOSFET's drain and the
    // monitor's pin; the sensor side 10 kΩ against the BME280's pin and the
    // MOSFET's source. UM10204 Table 10 allows 1000 ns in Standard-mode.
    let (tr_a, tf_a) = edges(&r.mon[0]);
    let (tr_b, tf_b) = edges(&r.mon[1]);
    eprintln!("header tr {tr_a:.0} ns tf {tf_a:.1} ns; sensor side tr {tr_b:.0} ns tf {tf_b:.1} ns");
    assert!((300.0..1000.0).contains(&tr_a), "{tr_a}");
    assert!(tr_b > 50.0 && tr_b < 1000.0, "{tr_b}");
    assert!(tf_a < 300.0 && tf_b < 300.0, "{tf_a} {tf_b}");
    // The breakout's VIN current: the XC6206's 1 µA plus the sensor asleep
    // before the app starts; IDDP 714 µA (§9.5) through the regulator while
    // a pressure conversion runs, more while the app pulls a line low
    // through the two 10 kΩ pull-ups of that line (0.66 mA).
    let before = r.supply[0];
    let peak = r.supply.iter().copied().fold(0.0, f64::max);
    let mean = r.supply.iter().sum::<f64>() / r.supply.len() as f64;
    eprintln!(
        "breakout current: {:.3} µA before traffic, mean {:.1} µA over {} ms, peak {:.1} µA",
        before * 1e6,
        mean * 1e6,
        r.supply.len() / 10,
        peak * 1e6
    );
    assert!((0.9e-6..16e-6).contains(&before), "{before}");
    assert!(peak > 700e-6 && peak < 2.2e-3, "{peak}");
    assert!(
        r.supply.iter().any(|&i| (700e-6..730e-6).contains(&i)),
        "a sample in a pressure conversion with the bus idle"
    );
}

/// The pin voltage and clamp current (V, A) for a pull-up of `rp` to `vin`
/// onto a pin whose ESD diode goes to a `vdd` rail: solve
/// I = (vin - vdd - Vd(I) - I·RS) / rp with Vd = N·Vt·ln(I/IS + 1), the
/// clamp model's own law, by bisection.
fn clamp_by_hand(vin: f64, vdd: f64, rp: f64) -> (f64, f64) {
    let m = slabvolt_soc_esp32c3::pad::clamp_model();
    // Vt at the model's 27 °C nominal temperature (300.15 K).
    let vt = 1.380649e-23 * 300.15 / 1.602176634e-19;
    let f = |i: f64| vin - vdd - m.n * vt * (i / m.is + 1.0).ln() - i * m.rs - i * rp;
    let (mut lo, mut hi) = (0.0, (vin - vdd) / rp);
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if f(mid) > 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let i = 0.5 * (lo + hi);
    (vin - i * rp, i)
}

#[test]
fn a_gy_bme280_at_5v_drives_the_esp32_pins_into_their_clamps() {
    let air = Ambient {
        temperature: 23.45,
        pressure: 100123.4,
        humidity: 41.7,
    };
    // Long enough for the soft reset, the id read and the calibration
    // burst: the lines toggle, the warning must not repeat.
    let Some(r) = run(air, Fixture::Breakout { vin: 5.0 }, SimTime::from_ms(20)) else {
        return;
    };
    let [sda, scl, vdd, i_sda, i_scl, i_vdd] = r.op[..] else {
        unreachable!()
    };
    // The breakout's 10 kΩ header pull-ups go to its 5 V VIN; the line
    // idles one clamp-diode drop above the ESP32-C3's 3V3. The MOSFET is
    // off (its gate at the sensor's 3.3 V, its source there too) and the
    // ESP32-C3's input leaks 1 GΩ, so the pull-up current is the clamp's.
    let (v_hand, i_hand) = clamp_by_hand(5.0, vdd, 10e3);
    eprintln!(
        "5 V breakout: SDA {sda:.4} V, SCL {scl:.4} V (hand {v_hand:.4} V); clamp {:.2} µA, {:.2} µA (hand {:.2} µA); 3V3 source {:.3} mA",
        i_sda * 1e6,
        i_scl * 1e6,
        i_hand * 1e6,
        -i_vdd * 1e3
    );
    for (v, i) in [(sda, i_sda), (scl, i_scl)] {
        assert!((v - v_hand).abs() < 2e-3, "{v} against {v_hand}");
        assert!((i - i_hand).abs() < 0.01 * i_hand, "{i} against {i_hand}");
    }
    // One warning per pin in the window, naming the part, pin, voltage and
    // current.
    let notes: Vec<&str> = r
        .warnings
        .iter()
        .filter(|(refdes, _)| refdes == "U1")
        .flat_map(|(_, w)| w.lines())
        .collect();
    eprintln!("{notes:#?}");
    for pin in ["GPIO4", "GPIO5"] {
        let mine: Vec<&&str> = notes.iter().filter(|n| n.starts_with(&format!("U1 {pin}:"))).collect();
        assert_eq!(mine.len(), 1, "{pin}: {notes:?}");
        let n = mine[0];
        assert!(
            n.contains("exceeds the ESP32-C3's maximum input of VDD + 0.3 V = 3.60 V")
                && n.contains("µA into the clamp to 3V3"),
            "{n}"
        );
    }
    assert!(!notes.iter().any(|n| n.contains("latch-up")), "{notes:?}");
    // The app still talks to the sensor: the pins read high, the pads pull
    // low.
    assert!(r.uart.contains("id: 60"), "{}", r.uart);
}
