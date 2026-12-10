//! The TI L293DNE pack, placed through the parts bridge, against TI
//! SLRS008D: the pinout (section 5), the function table (Table 1), the
//! output and clamp voltages, input levels and currents, and supply currents
//! (6.5), the switching times in the Figure 2 test circuit (6.6), and a
//! full H-bridge driving the FA-130 motor.
//!
//! Tolerances: ±2 % on the fitted typicals (VOH, VOL, VOK, ICC), which the
//! model hits by construction; ±10 % on the switching times, which come from
//! a simulation of the test circuit; the input levels are the datasheet's
//! limits (low at VIL max, high at VIH min).

mod common;

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_analog::{Circuit, Options, analysis};
use slabvolt_components::analog::{Board, Placement, build};

const L293D: &str = "ti.l293dne";

/// U1 with every channel's pins on nets `a1..a4`, `y1..y4`, enables on
/// `en12`/`en34`, supplies `vcc1`/`vcc2` and the four grounds on 0, then
/// `deck` (sources and loads).
fn bench(deck: &str, extra: Vec<Placement>) -> Circuit {
    let lib = common::library();
    let u1 = Placement::new(
        "U1",
        L293D,
        &[
            ("1,2EN", "en12"),
            ("1A", "a1"),
            ("1Y", "y1"),
            ("GND4", "0"),
            ("GND5", "0"),
            ("2Y", "y2"),
            ("2A", "a2"),
            ("VCC2", "vcc2"),
            ("3,4EN", "en34"),
            ("3A", "a3"),
            ("3Y", "y3"),
            ("GND12", "0"),
            ("GND13", "0"),
            ("4Y", "y4"),
            ("4A", "a4"),
            ("VCC1", "vcc1"),
        ],
    );
    let mut placements = vec![u1];
    placements.extend(extra);
    let board = Board {
        placements,
        ..Board::default()
    };
    let mut b = build(&lib, &board).unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    let deck = slabvolt_netlist::spice::parse_str(&format!("bench\n{deck}\n.end\n")).unwrap();
    add_deck(&mut b.circuit, &deck, &BuildEnv::default(), &mut Vec::new()).unwrap();
    b.circuit
}

/// Supplies (VCC1 5 V, VCC2 `vcc2`), enables and inputs as DC levels.
fn supplies(vcc2: f64, en12: f64, en34: f64, a: [f64; 4]) -> String {
    format!(
        "V1 vcc1 0 DC 5\nV2 vcc2 0 DC {vcc2}\nVE1 en12 0 DC {en12}\nVE2 en34 0 DC {en34}\n\
         VA1 a1 0 DC {}\nVA2 a2 0 DC {}\nVA3 a3 0 DC {}\nVA4 a4 0 DC {}",
        a[0], a[1], a[2], a[3]
    )
}

fn op(c: &mut Circuit) -> slabvolt_analog::OpPoint {
    analysis::operating_point(c, &Options::default()).unwrap()
}

fn rel(got: f64, want: f64) -> f64 {
    (got - want).abs() / want.abs()
}

#[test]
fn pinout_follows_section_5() {
    let lib = common::library();
    let p = &lib.get(L293D).unwrap().part;
    let pins: Vec<_> = p.pins.iter().map(|p| (p.number.as_str(), p.name.as_str())).collect();
    let want = [
        "1,2EN", "1A", "1Y", "GND4", "GND5", "2Y", "2A", "VCC2", "3,4EN", "3A", "3Y", "GND12", "GND13", "4Y", "4A",
        "VCC1",
    ];
    for (k, (num, name)) in pins.iter().enumerate() {
        assert_eq!(*num, (k + 1).to_string());
        assert_eq!(*name, want[k]);
    }
    assert_eq!(p.analog.as_ref().unwrap().pins, want);
}

#[test]
fn function_table() {
    // Table 1: A H, EN H -> H; A L, EN H -> L; EN L -> Z. Each output has a
    // 10 kΩ pull to 12 V so Z reads 12 V.
    let pulls = "RL1 y1 m 10k\nRL2 y2 m 10k\nRL3 y3 m 10k\nRL4 y4 m 10k\nVM m 0 DC 12";
    let mut c = bench(
        &format!("{}\n{pulls}", supplies(24.0, 5.0, 0.0, [5.0, 0.0, 5.0, 0.0])),
        vec![],
    );
    let o = op(&mut c);
    let y = |k: usize| o.get(&format!("v(y{k})")).unwrap();
    assert!(y(1) > 22.5 && y(1) < 24.0, "1Y high: {}", y(1));
    assert!(y(2) < 1.0, "2Y low: {}", y(2));
    // Disabled: high impedance, so the pull-ups win (less than 1 µA leaks).
    assert!((y(3) - 12.0).abs() < 0.01, "3Y Z: {}", y(3));
    assert!((y(4) - 12.0).abs() < 0.01, "4Y Z: {}", y(4));
}

#[test]
fn output_voltages_at_600_ma() {
    // 6.5: VOH = VCC2 − 1.4 V at IOH = −0.6 A; VOL = 1.2 V at IOL = 0.6 A.
    let loads = "IL1 y1 0 DC 0.6\nIL2 vcc2 y2 DC 0.6";
    let mut c = bench(
        &format!("{}\n{loads}", supplies(24.0, 5.0, 0.0, [5.0, 0.0, 0.0, 0.0])),
        vec![],
    );
    let o = op(&mut c);
    let voh = 24.0 - o.get("v(y1)").unwrap();
    let vol = o.get("v(y2)").unwrap();
    assert!(rel(voh, 1.4) < 0.02, "VCC2 - VOH {voh}");
    assert!(rel(vol, 1.2) < 0.02, "VOL {vol}");
    // At 0.3 A both drops are smaller (a junction's log law).
    let loads = "IL1 y1 0 DC 0.3\nIL2 vcc2 y2 DC 0.3";
    let mut c = bench(
        &format!("{}\n{loads}", supplies(24.0, 5.0, 0.0, [5.0, 0.0, 0.0, 0.0])),
        vec![],
    );
    let o = op(&mut c);
    assert!(24.0 - o.get("v(y1)").unwrap() < voh);
    assert!(o.get("v(y2)").unwrap() < vol);
}

#[test]
fn clamp_diodes_at_600_ma() {
    // 6.5: VOKH = VCC2 + 1.3 V at IOK = −0.6 A, VOKL = −1.3 V at 0.6 A, on
    // disabled outputs (the clamps carry the whole current).
    let loads = "IK1 0 y1 DC 0.6\nIK2 y2 0 DC 0.6";
    let mut c = bench(&format!("{}\n{loads}", supplies(24.0, 0.0, 0.0, [0.0; 4])), vec![]);
    let o = op(&mut c);
    let vokh = o.get("v(y1)").unwrap() - 24.0;
    let vokl = -o.get("v(y2)").unwrap();
    assert!(rel(vokh, 1.3) < 0.02, "VOKH - VCC2 {vokh}");
    assert!(rel(vokl, 1.3) < 0.02, "VOKL {vokl}");
}

#[test]
fn input_levels_and_currents() {
    // 6.3: an input at VIL max (1.5 V) is low, at VIH min (2.3 V) high.
    let mut c = bench(&supplies(24.0, 2.3, 2.3, [1.5, 2.3, 1.5, 2.3]), vec![]);
    let o = op(&mut c);
    for (k, high) in [(1, false), (2, true), (3, false), (4, true)] {
        let y = o.get(&format!("v(y{k})")).unwrap();
        assert_eq!(y > 12.0, high, "{k}Y at {y}");
    }
    // 6.5: IIL −3 µA (A) and −2 µA (EN) at 0 V; IIH 0.2 µA at 7 V. A
    // source's current i(v) is the current into its + node from outside,
    // so the pin current is −i(v).
    let mut c = bench(&supplies(24.0, 0.0, 7.0, [0.0, 0.0, 7.0, 7.0]), vec![]);
    let o = op(&mut c);
    let pin = |src: &str| -o.get(&format!("i({src})")).unwrap();
    assert!(rel(pin("va1"), -3e-6) < 0.02, "IIL A {}", pin("va1"));
    assert!(rel(pin("ve1"), -2e-6) < 0.02, "IIL EN {}", pin("ve1"));
    assert!(rel(pin("va3"), 0.2e-6) < 0.02, "IIH A {}", pin("va3"));
    assert!(rel(pin("ve2"), 0.2e-6) < 0.02, "IIH EN {}", pin("ve2"));
}

#[test]
fn supply_currents() {
    // 6.5, IO = 0: ICC1 13 / 35 / 8 mA and ICC2 14 / 2 / 2 mA with all
    // outputs high / low / high impedance.
    for (en, a, icc1, icc2) in [
        (5.0, 5.0, 13e-3, 14e-3),
        (5.0, 0.0, 35e-3, 2e-3),
        (0.0, 0.0, 8e-3, 2e-3),
    ] {
        let mut c = bench(&supplies(24.0, en, en, [a; 4]), vec![]);
        let o = op(&mut c);
        let i1 = -o.get("i(v1)").unwrap();
        let i2 = -o.get("i(v2)").unwrap();
        assert!(rel(i1, icc1) < 0.02, "EN {en} A {a}: ICC1 {i1}");
        assert!(rel(i2, icc2) < 0.02, "EN {en} A {a}: ICC2 {i2}");
    }
}

/// Figure 2: VCC1 5 V, VCC2 24 V, CL 30 pF on 1Y, a 0 to 3 V input step
/// (rise and fall 10 ns). Returns (tPLH, tPHL, tTLH, tTHL).
fn switching_times() -> (f64, f64, f64, f64) {
    let deck = "V1 vcc1 0 DC 5\nV2 vcc2 0 DC 24\nVE1 en12 0 DC 5\nVE2 en34 0 DC 0\n\
                VA1 a1 0 PULSE(0 3 1u 10n 10n 5u 20u)\nVA2 a2 0 DC 0\nVA3 a3 0 DC 0\nVA4 a4 0 DC 0\n\
                CL y1 0 30p";
    let mut c = bench(deck, vec![]);
    let req = analysis::TranRequest {
        tstep: 2e-9,
        tstop: 12e-6,
        tmax: 2e-9,
        ..Default::default()
    };
    let w = analysis::transient(&mut c, &Options::default(), &req).unwrap();
    let y = w.signal("v(y1)").unwrap();
    let t = &w.x;
    let lo = y[t.iter().position(|&t| t > 0.9e-6).unwrap()];
    let hi = y[t.iter().position(|&t| t > 5.9e-6).unwrap()];
    // First time after `from` that y crosses `level` going `up`.
    let cross = |from: f64, level: f64, up: bool| {
        let k = (1..t.len())
            .find(|&k| t[k] > from && ((up && y[k] >= level) || (!up && y[k] <= level)))
            .unwrap();
        let (t0, t1, y0, y1) = (t[k - 1], t[k], y[k - 1], y[k]);
        t0 + (level - y0) * (t1 - t0) / (y1 - y0)
    };
    let level = |f: f64| lo + f * (hi - lo);
    // The input crosses 1.5 V (half of 3 V) 5 ns into each edge.
    let tplh = cross(1e-6, level(0.5), true) - 1.005e-6;
    let tphl = cross(6e-6, level(0.5), false) - 6.015e-6;
    let ttlh = cross(1e-6, level(0.9), true) - cross(1e-6, level(0.1), true);
    let tthl = cross(6e-6, level(0.1), false) - cross(6e-6, level(0.9), false);
    (tplh, tphl, ttlh, tthl)
}

#[test]
fn switching_times_in_the_test_circuit() {
    // 6.6, L293DNE: tPLH 800, tPHL 400, tTLH 300, tTHL 300 ns (±10 %).
    let (tplh, tphl, ttlh, tthl) = switching_times();
    assert!(rel(tplh, 800e-9) < 0.10, "tPLH {tplh}");
    assert!(rel(tphl, 400e-9) < 0.10, "tPHL {tphl}");
    assert!(rel(ttlh, 300e-9) < 0.10, "tTLH {ttlh}");
    assert!(rel(tthl, 300e-9) < 0.10, "tTHL {tthl}");
}

/// Channels 1 and 2 as an H-bridge across the FA-130 motor (M1 + on 1Y),
/// VCC2 4.5 V (the minimum), against a `load` torque (N·m).
fn motor_bridge(a1: f64, a2: f64, en: f64, load: f64) -> slabvolt_analog::OpPoint {
    let m1 = Placement::new("M1", "mabuchi.fa-130ra-2270", &[("+", "y1"), ("-", "y2")]).with("load", load);
    let mut c = bench(&supplies(4.5, en, 0.0, [a1, a2, 0.0, 0.0]), vec![m1]);
    op(&mut c)
}

#[test]
fn h_bridge_drives_the_fa130_both_ways() {
    // Forward against 0.3 mN·m: 1Y high, 2Y low. The motor current,
    // (tc + load) / ke = 0.435 A, leaves VCC2 through the source and returns
    // through the sink, so the motor sees VCC2 minus both drops (VCC2 − 2.6 V
    // at the datasheet's 0.6 A, a little less drop here).
    let f = motor_bridge(5.0, 0.0, 5.0, 0.3e-3);
    let i = f.get("i(m1)").unwrap();
    let want_i = (2.55e-4 + 0.3e-3) / 1.275e-3;
    assert!(rel(i, want_i) < 0.01, "{i}");
    let vm = f.get("v(y1)").unwrap() - f.get("v(y2)").unwrap();
    assert!(vm > 4.5 - 1.4 - 1.2 && vm < 4.5 - 2.0, "motor voltage {vm}");
    let rpm = f.get("rpm(m1)").unwrap();
    let want_rpm = (vm - 0.16349 - 0.60751 * want_i) / 1.275e-3 * 30.0 / std::f64::consts::PI;
    assert!(rel(rpm, want_rpm) < 0.01, "{rpm} vs {want_rpm}");
    // Unloaded, reverse is forward mirrored (a constant load torque would
    // help a reversed shaft, so the symmetry check runs without one).
    let fwd = motor_bridge(5.0, 0.0, 5.0, 0.0);
    let rev = motor_bridge(0.0, 5.0, 5.0, 0.0);
    let (nf, nr) = (fwd.get("rpm(m1)").unwrap(), rev.get("rpm(m1)").unwrap());
    assert!(nf > 5000.0 && rel(-nr, nf) < 1e-3, "{nf} vs {nr}");
    // Brake (both inputs low) and coast (EN low): no drive, no current.
    for (a1, en) in [(0.0, 5.0), (5.0, 0.0)] {
        let o = motor_bridge(a1, 0.0, en, 0.0);
        assert!(o.get("rpm(m1)").unwrap().abs() < 1.0, "{a1} {en}");
        assert!(o.get("i(m1)").unwrap().abs() < 1e-4, "{a1} {en}");
    }
}

#[test]
fn clamp_diodes_catch_the_inductive_kick() {
    // Running forward at 4.5 V against 0.3 mN·m (0.435 A), then EN low at
    // 1 ms: the armature current keeps flowing from 1Y to 2Y, so it pulls 1Y
    // below ground through 1Y's lower clamp and pushes 2Y above VCC2 through
    // 2Y's upper clamp, a diode drop each, instead of to hundreds of volts.
    let m1 = Placement::new("M1", "mabuchi.fa-130ra-2270", &[("+", "y1"), ("-", "y2")]).with("load", 0.3e-3);
    let deck = "V1 vcc1 0 DC 5\nV2 vcc2 0 DC 4.5\nVE1 en12 0 PULSE(5 0 1m 10n 10n 1 2)\nVE2 en34 0 DC 0\n\
                VA1 a1 0 DC 5\nVA2 a2 0 DC 0\nVA3 a3 0 DC 0\nVA4 a4 0 DC 0";
    let mut c = bench(deck, vec![m1]);
    let req = analysis::TranRequest {
        tstep: 1e-6,
        tstop: 1.5e-3,
        ..Default::default()
    };
    let w = analysis::transient(&mut c, &Options::default(), &req).unwrap();
    let (y1, y2) = (w.signal("v(y1)").unwrap(), w.signal("v(y2)").unwrap());
    let min_y1 = y1.iter().cloned().fold(f64::MAX, f64::min);
    let max_y2 = y2.iter().cloned().fold(f64::MIN, f64::max);
    assert!(min_y1 < -0.5 && min_y1 > -1.3, "1Y dip {min_y1}");
    assert!(max_y2 > 4.5 + 0.5 && max_y2 < 4.5 + 1.3, "2Y peak {max_y2}");
    // The current falls once the drive is gone.
    let i = w.signal("i(m1)").unwrap();
    let k0 = w.x.iter().position(|&t| t > 0.99e-3).unwrap();
    assert!(
        i.last().unwrap().abs() < 0.5 * i[k0].abs(),
        "{} vs {}",
        i.last().unwrap(),
        i[k0]
    );
}
