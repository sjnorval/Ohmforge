//! The TI SN74HC04N, SN74HC00N and SN74HC14N packs, placed through the
//! parts bridge, against their datasheets (SCLS078H, SCLS181H, SCLS085L):
//! pinouts, function tables, input levels, output voltage against current
//! (the HC04's Figures 6-1 and 6-2 and the table limits), the Schmitt
//! thresholds, propagation delay and transition time against VCC with
//! CL = 50 pF (Figure 7-1), and the Cpd supply charge.
//!
//! Tolerances: ±5 % on the traced output curves (the PMOS fit is within
//! 4 %, the trace within about 2 %); the table limits as given; ±15 % on tpd
//! and tt (the HC14 lands at 48.8 / 12.7 / 9.8 ns against 55 / 12 / 11). Those typicals are whole nanoseconds (9 and 8 ns: ±6 % from
//! rounding alone), and one supply law covers 2 to 6 V; the table's 9 ns
//! at 4.5 V and 8 ns at 6 V are closer together than any internal-stage law
//! that also gives 45 ns at 2 V. ±5 % on the Schmitt thresholds (two-figure
//! typicals) and on the Cpd charge.

mod common;

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_analog::{Circuit, Options, analysis};
use slabvolt_components::analog::{Board, Placement, build};

const HC04: &str = "ti.sn74hc04n";
const HC00: &str = "ti.sn74hc00n";
const HC14: &str = "ti.sn74hc14n";

/// U1 (`part`) with every pin on a net of the pin's lower-case name (VCC on
/// `vcc`, GND on 0), then `deck`.
fn bench(part: &str, deck: &str) -> Circuit {
    let lib = common::library();
    let p = &lib.get(part).unwrap().part;
    let names: Vec<(String, String)> = p
        .pins
        .iter()
        .map(|pin| {
            let net = if pin.name == "GND" {
                "0".to_owned()
            } else {
                pin.name.to_ascii_lowercase()
            };
            (pin.name.clone(), net)
        })
        .collect();
    let map: Vec<(&str, &str)> = names.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let board = Board {
        placements: vec![Placement::new("U1", part, &map)],
        ..Board::default()
    };
    let mut b = build(&lib, &board).unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    let deck = slabvolt_netlist::spice::parse_str(&format!("bench\n{deck}\n.end\n")).unwrap();
    add_deck(&mut b.circuit, &deck, &BuildEnv::default(), &mut Vec::new()).unwrap();
    b.circuit
}

/// Every input of `part` tied to a DC level (`levels` by input pin name,
/// others 0 V), VCC at `vcc`, plus `extra`.
fn dc(part: &str, vcc: f64, levels: &[(&str, f64)], extra: &str) -> slabvolt_analog::OpPoint {
    let lib = common::library();
    let p = &lib.get(part).unwrap().part;
    let mut deck = format!("VCC vcc 0 DC {vcc}\n");
    for pin in p.pins.iter().filter(|p| p.kind.as_deref() == Some("input")) {
        let v = levels.iter().find(|(n, _)| *n == pin.name).map_or(0.0, |(_, v)| *v);
        deck.push_str(&format!("V{n} {n} 0 DC {v}\n", n = pin.name.to_ascii_lowercase()));
    }
    deck.push_str(extra);
    let mut c = bench(part, &deck);
    analysis::operating_point(&mut c, &Options::default()).unwrap()
}

fn rel(got: f64, want: f64) -> f64 {
    (got - want).abs() / want.abs()
}

#[test]
fn pinouts_follow_section_5() {
    let lib = common::library();
    let names = |id: &str| -> Vec<String> { lib.get(id).unwrap().part.pins.iter().map(|p| p.name.clone()).collect() };
    let inv = [
        "1A", "1Y", "2A", "2Y", "3A", "3Y", "GND", "4Y", "4A", "5Y", "5A", "6Y", "6A", "VCC",
    ];
    let nand = [
        "1A", "1B", "1Y", "2A", "2B", "2Y", "GND", "3Y", "3A", "3B", "4Y", "4A", "4B", "VCC",
    ];
    assert_eq!(names(HC04), inv);
    assert_eq!(names(HC14), inv);
    assert_eq!(names(HC00), nand);
    for id in [HC04, HC00, HC14] {
        let p = &lib.get(id).unwrap().part;
        for (k, pin) in p.pins.iter().enumerate() {
            assert_eq!(pin.number, (k + 1).to_string(), "{id}");
        }
    }
}

#[test]
fn function_tables() {
    // HC04/HC14: Y = !A. HC00: Y = !(A·B), all four input combinations.
    for part in [HC04, HC14] {
        let o = dc(part, 5.0, &[("1A", 5.0), ("3A", 5.0), ("5A", 5.0)], "");
        for (k, high) in [(1, false), (2, true), (3, false), (4, true), (5, false), (6, true)] {
            let y = o.get(&format!("v({k}y)")).unwrap();
            assert!(if high { y > 4.99 } else { y < 0.01 }, "{part} {k}Y {y}");
        }
    }
    let o = dc(HC00, 5.0, &[("2B", 5.0), ("3A", 5.0), ("4A", 5.0), ("4B", 5.0)], "");
    for (k, high) in [(1, true), (2, true), (3, true), (4, false)] {
        let y = o.get(&format!("v({k}y)")).unwrap();
        assert!(if high { y > 4.99 } else { y < 0.01 }, "HC00 {k}Y {y}");
    }
}

#[test]
fn input_levels() {
    // 6.3: VIL max and VIH min at 2, 4.5 and 6 V read as low and high.
    for (vcc, vil, vih) in [(2.0, 0.5, 1.5), (4.5, 1.35, 3.15), (6.0, 1.8, 4.2)] {
        let o = dc(HC04, vcc, &[("1A", vil), ("2A", vih)], "");
        assert!(o.get("v(1y)").unwrap() > 0.9 * vcc, "{vcc} V: VIL");
        assert!(o.get("v(2y)").unwrap() < 0.1 * vcc, "{vcc} V: VIH");
    }
}

/// HC04 output 1Y high and 2Y low at `vcc`, each loaded with `i` amps.
fn output_drops(vcc: f64, i: f64) -> (f64, f64) {
    let o = dc(
        HC04,
        vcc,
        &[("2A", vcc)],
        &format!("IH 1y 0 DC {i}\nIL vcc 2y DC {i}\n"),
    );
    (vcc - o.get("v(1y)").unwrap(), o.get("v(2y)").unwrap())
}

#[test]
fn output_voltage_against_current() {
    // Figures 6-1 and 6-2 (traced; end and mid points), ±5 %.
    for (vcc, i, drop_h, vol) in [
        (2.0, 1.5e-3, 0.28, 0.100),
        (2.0, 0.75e-3, 0.135, 0.050),
        (4.5, 4e-3, 0.17, 0.115),
        (4.5, 2e-3, 0.085, 0.057),
        (6.0, 5.5e-3, 0.15, 0.128),
        (6.0, 2.75e-3, 0.075, 0.064),
    ] {
        let (h, l) = output_drops(vcc, i);
        assert!(rel(h, drop_h) < 0.05, "{vcc} V {i} A: VCC - VOH {h} vs {drop_h}");
        assert!(rel(l, vol) < 0.05, "{vcc} V {i} A: VOL {l} vs {vol}");
    }
    // 6.5 limits: VOH ≥ VCC − 0.1 V and VOL ≤ 0.1 V at 20 µA; at 4 mA
    // (4.5 V) VOH ≥ 3.98 V and VOL ≤ 0.26 V; at 5.2 mA (6 V) VOH ≥ 5.48 V
    // and VOL ≤ 0.26 V.
    for vcc in [2.0, 4.5, 6.0] {
        let (h, l) = output_drops(vcc, 20e-6);
        assert!(h < 0.1 && l < 0.1, "{vcc} V at 20 uA: {h} {l}");
    }
    let (h, l) = output_drops(4.5, 4e-3);
    assert!(4.5 - h >= 3.98 && l <= 0.26);
    let (h, l) = output_drops(6.0, 5.2e-3);
    assert!(6.0 - h >= 5.48 && l <= 0.26);
}

/// The HC14's 1A swept up then down at `vcc` (a slow triangle): the input
/// voltages where 1Y falls and rises.
fn schmitt_thresholds(vcc: f64) -> (f64, f64) {
    let deck = format!(
        "VCC vcc 0 DC {vcc}\nV1a 1a 0 PWL(0 0 1m {vcc} 2m 0)\nV2a 2a 0 DC 0\nV3a 3a 0 DC 0\nV4a 4a 0 DC 0\nV5a 5a 0 DC 0\nV6a 6a 0 DC 0"
    );
    let mut c = bench(HC14, &deck);
    let req = analysis::TranRequest {
        tstep: 1e-6,
        tstop: 2e-3,
        tmax: 1e-6,
        ..Default::default()
    };
    let w = analysis::transient(&mut c, &Options::default(), &req).unwrap();
    let (a, y) = (w.signal("v(1a)").unwrap(), w.signal("v(1y)").unwrap());
    let fall = (1..y.len())
        .find(|&k| y[k] < vcc / 2.0 && y[k - 1] >= vcc / 2.0)
        .unwrap();
    let rise = (fall + 1..y.len()).find(|&k| y[k] > vcc / 2.0).unwrap();
    (a[fall], a[rise])
}

#[test]
fn schmitt_thresholds_against_vcc() {
    // SCLS085L 5.5: VT+ 1.2 / 2.5 / 3.3 V and VT− 0.6 / 1.6 / 2.0 V at 2,
    // 4.5 and 6 V (typ), so hysteresis 0.6 / 0.9 / 1.3 V.
    for (vcc, tp, tn) in [(2.0, 1.2, 0.6), (4.5, 2.5, 1.6), (6.0, 3.3, 2.0)] {
        let (up, down) = schmitt_thresholds(vcc);
        assert!(rel(up, tp) < 0.05, "{vcc} V: VT+ {up}");
        assert!(rel(down, tn) < 0.05, "{vcc} V: VT- {down}");
    }
}

/// tpd (the larger of tPLH and tPHL) and tt (the larger edge) of 1Y with
/// CL = 50 pF at `vcc`, from an input with 6 ns edges (Figure 7-1).
fn switching(part: &str, vcc: f64) -> (f64, f64) {
    let width = 400e-9;
    let mut deck = format!("VCC vcc 0 DC {vcc}\nV1a 1a 0 PULSE(0 {vcc} 50n 6n 6n {width} 1)\nCL 1y 0 50p\n");
    let lib = common::library();
    for pin in lib
        .get(part)
        .unwrap()
        .part
        .pins
        .iter()
        .filter(|p| p.kind.as_deref() == Some("input") && p.name != "1A")
    {
        let n = pin.name.to_ascii_lowercase();
        // A NAND's other input high so 1A controls 1Y.
        let v = if pin.name == "1B" { vcc } else { 0.0 };
        deck.push_str(&format!("V{n} {n} 0 DC {v}\n"));
    }
    let mut c = bench(part, &deck);
    let req = analysis::TranRequest {
        tstep: 0.1e-9,
        tstop: 50e-9 + 2.0 * width,
        tmax: 0.1e-9,
        ..Default::default()
    };
    let w = analysis::transient(&mut c, &Options::default(), &req).unwrap();
    let (t, y) = (&w.x, w.signal("v(1y)").unwrap());
    let cross = |from: f64, level: f64, up: bool| {
        let k = (1..t.len())
            .find(|&k| t[k] > from && if up { y[k] >= level } else { y[k] <= level })
            .unwrap();
        t[k - 1] + (level - y[k - 1]) * (t[k] - t[k - 1]) / (y[k] - y[k - 1])
    };
    let (t_in_up, t_in_down) = (53e-9, 53e-9 + width + 6e-9);
    let tphl = cross(50e-9, vcc / 2.0, false) - t_in_up;
    let tplh = cross(t_in_down - 3e-9, vcc / 2.0, true) - t_in_down;
    let tf = cross(50e-9, 0.1 * vcc, false) - cross(50e-9, 0.9 * vcc, false);
    let tr = cross(t_in_down - 3e-9, 0.9 * vcc, true) - cross(t_in_down - 3e-9, 0.1 * vcc, true);
    (tphl.max(tplh), tf.max(tr))
}

#[test]
fn switching_against_vcc() {
    // tpd / tt typ, CL = 50 pF: HC04 and HC00 45/9/8 and 38/8/6 ns, HC14
    // 55/12/11 and 38/8/6 ns, at 2, 4.5 and 6 V (±15 %).
    for (part, tpd) in [
        (HC04, [45e-9, 9e-9, 8e-9]),
        (HC00, [45e-9, 9e-9, 8e-9]),
        (HC14, [55e-9, 12e-9, 11e-9]),
    ] {
        for (k, vcc) in [2.0, 4.5, 6.0].into_iter().enumerate() {
            let (p, tt) = switching(part, vcc);
            let want_tt = [38e-9, 8e-9, 6e-9][k];
            assert!(rel(p, tpd[k]) < 0.15, "{part} {vcc} V: tpd {p:e} vs {:e}", tpd[k]);
            assert!(rel(tt, want_tt) < 0.15, "{part} {vcc} V: tt {tt:e} vs {want_tt:e}");
        }
    }
}

#[test]
fn supply_charge_per_cycle() {
    // Cpd 20 pF per gate: one unloaded output cycle draws Cpd·VCC from VCC
    // (plus the 3 pF input's charge, which the input source supplies).
    let vcc = 5.0;
    let deck = format!(
        "VCC vcc 0 DC {vcc}\nV1a 1a 0 PULSE(0 {vcc} 100n 6n 6n 200n 400n)\nV2a 2a 0 DC 0\nV3a 3a 0 DC 0\nV4a 4a 0 DC 0\nV5a 5a 0 DC 0\nV6a 6a 0 DC 0"
    );
    let mut c = bench(HC04, &deck);
    let req = analysis::TranRequest {
        tstep: 0.2e-9,
        tstop: 900e-9,
        tmax: 0.2e-9,
        ..Default::default()
    };
    let w = analysis::transient(&mut c, &Options::default(), &req).unwrap();
    let i = w.signal("i(vcc)").unwrap();
    // Two full cycles from 50 ns to 850 ns.
    let mut q = 0.0;
    for k in 1..w.x.len() {
        if w.x[k] > 50e-9 && w.x[k] <= 850e-9 {
            q += -0.5 * (i[k] + i[k - 1]) * (w.x[k] - w.x[k - 1]);
        }
    }
    let want = 2.0 * 20e-12 * vcc;
    assert!(rel(q, want) < 0.05, "{q:e} vs {want:e}");
}

/// Input 1A pulled below ground and above VCC through `r` from `drive`
/// volts (the other inputs grounded, VCC 5 V): the pin voltage and the
/// clamp current.
fn clamped_input(part: &str, drive: f64, r: f64) -> (f64, f64) {
    let lib = common::library();
    let p = &lib.get(part).unwrap().part;
    let mut deck = "VCC vcc 0 DC 5\n".to_owned();
    for pin in p.pins.iter().filter(|p| p.kind.as_deref() == Some("input")) {
        let n = pin.name.to_ascii_lowercase();
        if n == "1a" {
            deck.push_str(&format!("VD drv 0 DC {drive}\nRS drv 1a {r}\n"));
        } else {
            deck.push_str(&format!("V{n} {n} 0 DC 0\n"));
        }
    }
    let mut c = bench(part, &deck);
    let o = analysis::operating_point(&mut c, &Options::default()).unwrap();
    let v = o.get("v(1a)").unwrap();
    (v, (drive - v) / r)
}

#[test]
fn input_clamp_diodes_hold_the_iik_rating() {
    // Section 6.1: IIK ±20 mA when VI < −0.5 V or VI > VCC + 0.5 V. The
    // clamps conduct past half a volt and carry the rated 20 mA within a
    // diode drop; a µA-level overdrive (an RC oscillator's input resistor)
    // stays near −0.5 V. Every input of all three packs has them.
    for part in [HC04, HC00, HC14] {
        let (v, i) = clamped_input(part, -5.0, 215.0);
        assert!((i + 20e-3).abs() < 2e-3, "{part}: {i} A");
        assert!((-0.9..=-0.5).contains(&v), "{part}: {v} V at IIK");
        let (v, i) = clamped_input(part, 10.0, 215.0);
        assert!((i - 20e-3).abs() < 2e-3, "{part}: {i} A");
        assert!((5.5..=5.9).contains(&v), "{part}: {v} V at IIK");
        let (v, i) = clamped_input(part, -2.5, 220e3);
        assert!(i.abs() < 12e-6, "{part}: {i} A");
        assert!((-0.6..=-0.4).contains(&v), "{part}: {v} V through 220 kΩ");
    }
}
