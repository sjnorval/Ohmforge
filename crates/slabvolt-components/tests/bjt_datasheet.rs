//! The NPN transistor packs, placed through the parts bridge, against their
//! onsemi datasheets at 25 °C unless stated:
//! - `onsemi.2n3904`: 2N3904/D Rev. 3 (October 2024);
//! - `onsemi.p2n2222a`: P2N2222A/D Rev. 7 (January 2013);
//! - `onsemi.bc547b`: BC546/D Rev. 8 (August 2021).
//!
//! Each model is SPICE Gummel-Poon with Slabvolt's own least-squares fit
//! (the fit record is in `docs/design/component-packs.md`). Figure values
//! were traced from the PDFs at 600 dpi (about ±1 % of a decade, ±3 mV on
//! the voltage plots). Each check states its tolerance: the fit's residual
//! rounded up, wider where two figures of one datasheet disagree (noted at
//! the check), and always inside the table's min/max.

mod common;

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_analog::{Circuit, Options, analysis};
use slabvolt_components::analog::{Board, Env, Placement, build};

const Q2N3904: &str = "onsemi.2n3904";
const Q2222: &str = "onsemi.p2n2222a";
const QBC547: &str = "onsemi.bc547b";

/// Q1 (collector `c`, base `b`, emitter `e`) plus `stimulus` at `temp_c`.
fn bench(id: &str, stimulus: &str, temp_c: f64) -> Circuit {
    let lib = common::library();
    let board = Board {
        placements: vec![Placement::new("Q1", id, &[("C", "c"), ("B", "b"), ("E", "e")])],
        env: Env { temp_c, tnom_c: 25.0 },
        ..Board::default()
    };
    let mut b = build(&lib, &board).unwrap();
    assert!(b.warnings.is_empty(), "{id}: {:?}", b.warnings);
    let deck = slabvolt_netlist::spice::parse_str(&format!("stimulus\n{stimulus}\n.end\n")).unwrap();
    add_deck(&mut b.circuit, &deck, &BuildEnv::default(), &mut Vec::new()).unwrap();
    b.circuit
}

fn op(id: &str, stimulus: &str, temp_c: f64) -> slabvolt_analog::OpPoint {
    let mut c = bench(id, stimulus, temp_c);
    analysis::operating_point(&mut c, &Options::default()).unwrap()
}

/// Base current and VBE (external pins) for collector current `ic` at
/// `vce`, by bisection on VBE.
fn forward(id: &str, ic: f64, vce: f64, temp_c: f64) -> (f64, f64) {
    let (mut lo, mut hi) = (0.0, 1.4);
    let mut last = (0.0, 0.0);
    for _ in 0..60 {
        let vb = 0.5 * (lo + hi);
        let o = op(id, &format!("VC c 0 {vce}\nVB b 0 {vb}\nVE e 0 0"), temp_c);
        let (i_c, i_b) = (-o.get("i(vc)").unwrap(), -o.get("i(vb)").unwrap());
        last = (i_b, vb);
        if i_c > ic {
            hi = vb;
        } else {
            lo = vb;
        }
    }
    last
}

fn hfe(id: &str, ic: f64, vce: f64, temp_c: f64) -> f64 {
    ic / forward(id, ic, vce, temp_c).0
}

fn vbe_on(id: &str, ic: f64, vce: f64) -> f64 {
    forward(id, ic, vce, 25.0).1
}

/// (VCE(sat), VBE(sat)) with `ic` and `ib` forced into the pins.
fn sat(id: &str, ic: f64, ib: f64) -> (f64, f64) {
    let o = op(id, &format!("IC 0 c {ic}\nIB 0 b {ib}\nVE e 0 0"), 25.0);
    (o.get("v(c)").unwrap(), o.get("v(b)").unwrap())
}

/// fT = |h21| x f at `f`, with the base biased for `ic` at `vce`.
fn ft(id: &str, ic: f64, vce: f64, f: f64) -> f64 {
    let ib = forward(id, ic, vce, 25.0).0;
    let mut c = bench(id, &format!("VC c 0 {vce}\nIB 0 b DC {ib} AC 1\nVE e 0 0"), 25.0);
    let a = analysis::ac_analysis(&mut c, &Options::default(), &[f]).unwrap();
    a.mag("i(vc)").unwrap()[0] * f
}

/// Cobo (VCB reverse, emitter open) or Cibo (VEB reverse, collector open)
/// at 1 MHz.
fn cobo(id: &str, vcb: f64) -> f64 {
    let f = 1e6;
    let mut c = bench(id, &format!("VC c 0 DC {vcb} AC 1\nVB b 0 0\nRE e 0 1e12"), 25.0);
    let a = analysis::ac_analysis(&mut c, &Options::default(), &[f]).unwrap();
    a.mag("i(vc)").unwrap()[0] / (2.0 * std::f64::consts::PI * f)
}

fn cibo(id: &str, veb: f64) -> f64 {
    let f = 1e6;
    let mut c = bench(id, &format!("VE e 0 DC {veb} AC 1\nVB b 0 0\nRC c 0 1e12"), 25.0);
    let a = analysis::ac_analysis(&mut c, &Options::default(), &[f]).unwrap();
    a.mag("i(ve)").unwrap()[0] / (2.0 * std::f64::consts::PI * f)
}

/// Storage time (base drive edge to IC at 90 %) and fall time (90 to
/// 10 %) in the datasheet's switching circuit: `vcc` through `rl` to the
/// collector, the base driven from `vhi` to `vlo` through `rb`, a clamp
/// diode from `clamp` volts when given, and `cs` across the output.
#[allow(clippy::too_many_arguments)]
fn switching(id: &str, vcc: f64, rl: f64, vhi: f64, vlo: f64, rb: f64, cs: f64, clamp: Option<f64>) -> (f64, f64) {
    let clamp = clamp
        .map(|v| format!("VCL ncl 0 {v}\nDCL ncl b dcl\n.model dcl d (is=2.52n n=1.752 rs=0.568)\n"))
        .unwrap_or_default();
    let mut c = bench(
        id,
        &format!(
            "VCC vcc 0 {vcc}\nRL vcc c {rl}\nCS c 0 {cs}\nVIN in 0 PULSE({vhi} {vlo} 1u 1n 1n 5u 10u)\nRB in b {rb}\nVE e 0 0\n{clamp}"
        ),
        25.0,
    );
    let req = analysis::TranRequest {
        tstep: 0.5e-9,
        tstop: 2e-6,
        ..Default::default()
    };
    let w = analysis::transient(&mut c, &Options::default(), &req).unwrap();
    let vc = w.signal("v(c)").unwrap();
    let ic = |k: usize| (vcc - vc[k]) / rl;
    let on = (0..w.x.len()).filter(|&k| w.x[k] < 1e-6).map(ic).next_back().unwrap();
    let after = |frac: f64| {
        (0..w.x.len())
            .find(|&k| w.x[k] > 1e-6 && ic(k) < frac * on)
            .map(|k| w.x[k] - 1e-6)
            .unwrap()
    };
    let (t90, t10) = (after(0.9), after(0.1));
    (t90, t10 - t90)
}

fn rel(got: f64, want: f64) -> f64 {
    (got - want).abs() / want.abs()
}

fn pack(id: &str) -> slabvolt_parts::PartFile {
    let dir = match id {
        Q2N3904 => "2n3904",
        Q2222 => "p2n2222a",
        _ => "bc547b",
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../parts/discretes/{dir}/part.toml"));
    slabvolt_parts::parse_part(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn pinouts_follow_the_datasheets() {
    // 2N3904/D marking diagram: 1 emitter, 2 base, 3 collector. P2N2222A/D
    // and BC546/D, TO-92 case 29 style 17: 1 collector, 2 base, 3 emitter.
    for (id, want) in [
        (Q2N3904, ["E", "B", "C"]),
        (Q2222, ["C", "B", "E"]),
        (QBC547, ["C", "B", "E"]),
    ] {
        let p = pack(id);
        let pins: Vec<(&str, &str)> = p.pins.iter().map(|q| (q.number.as_str(), q.name.as_str())).collect();
        assert_eq!(pins, vec![("1", want[0]), ("2", want[1]), ("3", want[2])], "{id}");
        let a = p.analog.as_ref().unwrap();
        assert_eq!(
            (a.kind.as_str(), a.pins.clone()),
            ("npn", vec!["C".into(), "B".into(), "E".into()])
        );
        assert!(
            p.variants
                .iter()
                .all(|v| v.footprint.as_deref() == Some("Package_TO_SOT_THT:TO-92_Inline"))
        );
        assert_eq!(p.symbol.as_ref().unwrap().class, "npn");
    }
}

#[test]
fn q2n3904_dc_current_gain() {
    // Figure 1, VCE = 5 V, -40 / 25 / 125 °C. ±4 % at 25 °C (the fit is
    // within 3 % to 90 mA), ±12 % at the temperature ends (one XTB for both).
    for (ic, want) in [
        (0.1e-3, 230.9),
        (1e-3, 229.1),
        (10e-3, 222.5),
        (50e-3, 193.6),
        (90e-3, 167.5),
    ] {
        let h = hfe(Q2N3904, ic, 5.0, 25.0);
        assert!(rel(h, want) < 0.04, "{ic}: {h} vs {want}");
    }
    for (t, want) in [(-40.0, 143.7), (125.0, 377.0)] {
        let h = hfe(Q2N3904, 1e-3, 5.0, t);
        assert!(rel(h, want) < 0.12, "{t} °C: {h} vs {want}");
    }
    // Table minimums at VCE = 1 V, and 100 to 300 at 10 mA.
    for (ic, min) in [
        (0.1e-3, 40.0),
        (1e-3, 70.0),
        (10e-3, 100.0),
        (50e-3, 60.0),
        (100e-3, 30.0),
    ] {
        assert!(hfe(Q2N3904, ic, 1.0, 25.0) >= min, "{ic}");
    }
    assert!(hfe(Q2N3904, 10e-3, 1.0, 25.0) <= 300.0);
}

#[test]
fn q2n3904_on_and_saturation_voltages() {
    // Figure 4, VBE(on) at VCE = 5 V: ±15 mV.
    for (ic, want) in [(0.1e-3, 0.607), (1e-3, 0.667), (10e-3, 0.726), (90e-3, 0.792)] {
        let v = vbe_on(Q2N3904, ic, 5.0);
        assert!((v - want).abs() < 0.015, "{ic}: {v} vs {want}");
    }
    // Figures 2 and 3, IC/IB = 10: VCE(sat) ±8 mV, VBE(sat) ±20 mV.
    for (ic, vce, vbe) in [
        (0.1e-3, 0.0753, 0.610),
        (1e-3, 0.0531, 0.674),
        (10e-3, 0.0466, 0.759),
        (50e-3, 0.0868, 0.842),
        (90e-3, 0.124, 0.882),
    ] {
        let (c, b) = sat(Q2N3904, ic, ic / 10.0);
        assert!((c - vce).abs() < 0.008, "VCE(sat) {ic}: {c} vs {vce}");
        assert!((b - vbe).abs() < 0.020, "VBE(sat) {ic}: {b} vs {vbe}");
    }
    // Table: VCE(sat) <= 0.2 / 0.3 V, VBE(sat) 0.65 to 0.85 V and <= 0.95 V.
    let (c10, b10) = sat(Q2N3904, 10e-3, 1e-3);
    let (c50, b50) = sat(Q2N3904, 50e-3, 5e-3);
    assert!(c10 <= 0.2 && c50 <= 0.3 && (0.65..=0.85).contains(&b10) && b50 <= 0.95);
}

#[test]
fn q2n3904_ft_capacitances_and_storage_time() {
    // Figure 9 (IC = 10 mA, VCE = 40 V): |hfe| x f = 600 MHz; ±10 %. The
    // table's minimum is 300 MHz at 20 V.
    let f40 = ft(Q2N3904, 10e-3, 40.0, 100e6);
    assert!(rel(f40, 600e6) < 0.10, "{f40}");
    assert!(ft(Q2N3904, 10e-3, 20.0, 100e6) >= 300e6);
    // Figure 6: Cibo 4.0 pF at 0.5 V (±5 %), Cobo 2.0 pF at 5 V (±10 %, the
    // depletion law flattens less than the curve); table max 8 and 4 pF.
    let (ci, co) = (cibo(Q2N3904, 0.5), cobo(Q2N3904, 5.0));
    assert!(rel(ci, 4.0e-12) < 0.05 && ci <= 8e-12, "{ci}");
    assert!(rel(co, 2.0e-12) < 0.10 && co <= 4e-12, "{co}");
    // Figure 13 at 10 mA, IB1 = IB2 = 1 mA in the Figure 20 circuit: 116 ns
    // (±10 %); table max 200 ns.
    let (ts, _) = switching(Q2N3904, 3.0, 275.0, 10.9, -9.1, 10e3, 4e-12, None);
    assert!(rel(ts, 116e-9) < 0.10 && ts <= 200e-9, "{ts}");
}

#[test]
fn p2n2222a_dc_current_gain() {
    // Figure 3, 25 °C, VCE = 10 V and 1 V: ±5 % (the fit is within 2.7 %).
    for (ic, want) in [
        (0.1e-3, 107.5),
        (1e-3, 159.4),
        (10e-3, 221.8),
        (50e-3, 270.9),
        (150e-3, 254.5),
    ] {
        let h = hfe(Q2222, ic, 10.0, 25.0);
        assert!(rel(h, want) < 0.05, "10 V {ic}: {h} vs {want}");
    }
    for (ic, want) in [
        (0.1e-3, 95.3),
        (1e-3, 144.6),
        (10e-3, 207.3),
        (50e-3, 231.4),
        (100e-3, 222.0),
    ] {
        let h = hfe(Q2222, ic, 1.0, 25.0);
        assert!(rel(h, want) < 0.05, "1 V {ic}: {h} vs {want}");
    }
    // -55 °C and 125 °C at 10 V, 1 to 100 mA: ±25 % (one XTB over 180 K).
    for (t, ic, want) in [
        (-55.0, 1e-3, 67.3),
        (-55.0, 50e-3, 142.6),
        (125.0, 1e-3, 295.7),
        (125.0, 50e-3, 402.7),
    ] {
        let h = hfe(Q2222, ic, 10.0, t);
        assert!(rel(h, want) < 0.25, "{t} °C {ic}: {h} vs {want}");
    }
    // Table minimums (10 V unless noted), 100 to 300 at 150 mA.
    for (ic, vce, min) in [
        (0.1e-3, 10.0, 35.0),
        (1e-3, 10.0, 50.0),
        (10e-3, 10.0, 75.0),
        (150e-3, 1.0, 50.0),
        (500e-3, 10.0, 40.0),
    ] {
        assert!(hfe(Q2222, ic, vce, 25.0) >= min, "{ic} {vce}");
    }
    assert!(hfe(Q2222, 10e-3, 10.0, -55.0) >= 35.0);
    assert!(hfe(Q2222, 150e-3, 10.0, 25.0) <= 300.0);
}

#[test]
fn p2n2222a_on_and_saturation_voltages() {
    // Figure 11. Its two VBE(on) curves (1 V and 10 V) sit 16 mV apart at
    // every current, more than the Early effect gives; the model is held to
    // their mean ±30 mV. VBE(sat) ±35 mV: the figure's VBE slopes need
    // n = 1.17, and NF is held near 1 for the temperature coefficient.
    for (ic, want) in [(1e-3, 0.606), (10e-3, 0.672), (50e-3, 0.727), (150e-3, 0.781)] {
        let v = vbe_on(Q2222, ic, 5.0);
        assert!((v - want).abs() < 0.030, "VBE(on) {ic}: {v} vs {want}");
    }
    for (ic, vce, vbe) in [
        (1e-3, 0.0194, 0.641),
        (10e-3, 0.0294, 0.725),
        (50e-3, 0.0527, 0.796),
        (150e-3, 0.0979, 0.860),
        (300e-3, 0.151, 0.916),
    ] {
        let (c, b) = sat(Q2222, ic, ic / 10.0);
        assert!((c - vce).abs() < 0.010, "VCE(sat) {ic}: {c} vs {vce}");
        assert!((b - vbe).abs() < 0.035, "VBE(sat) {ic}: {b} vs {vbe}");
    }
    // Table: VCE(sat) <= 0.3 / 1.0 V, VBE(sat) 0.6 to 1.2 V and <= 2.0 V.
    let (c150, b150) = sat(Q2222, 150e-3, 15e-3);
    let (c500, b500) = sat(Q2222, 500e-3, 50e-3);
    assert!(c150 <= 0.3 && c500 <= 1.0 && (0.6..=1.2).contains(&b150) && b500 <= 2.0);
    // Figure 12: θVB -2.0 mV/K at 1 mA (±0.15 mV/K).
    let tc = (forward(Q2222, 1e-3, 10.0, 35.0).1 - forward(Q2222, 1e-3, 10.0, 15.0).1) / 20.0;
    assert!((tc + 2.0e-3).abs() < 0.15e-3, "{tc}");
}

#[test]
fn p2n2222a_ft_capacitances_and_switching() {
    // Figure 10 at 20 V: 291 / 322 / 298 MHz at 10 / 20 / 50 mA (±5 %);
    // table min 300 MHz at 20 mA.
    for (ic, want) in [(10e-3, 291e6), (20e-3, 322e6), (50e-3, 298e6)] {
        let f = ft(Q2222, ic, 20.0, 100e6);
        assert!(rel(f, want) < 0.05, "{ic}: {f} vs {want}");
    }
    assert!(ft(Q2222, 20e-3, 20.0, 100e6) >= 300e6);
    // Figure 9: Cib 20.1 pF at 0.5 V (±5 %), Cob 3.8 pF at 10 V (±10 %);
    // table max 25 and 8 pF.
    let (ci, co) = (cibo(Q2222, 0.5), cobo(Q2222, 10.0));
    assert!(rel(ci, 20.1e-12) < 0.05 && ci <= 25e-12, "{ci}");
    assert!(rel(co, 3.82e-12) < 0.10 && co <= 8e-12, "{co}");
    // Figure 6 in the Figure 2 circuit at 150 mA, IB1 = IB2 = 15 mA:
    // ts = t's + tf/8 = 131 ns (±10 %), tf 11 ns (±50 %, the fall is set by
    // the circuit's 10 pF and Cob; the model gives 14.5 ns); table max
    // 225 / 60 ns.
    let (ts, tf) = switching(Q2222, 30.0, 200.0, 16.0, -14.0, 1e3, 10e-12, Some(-4.0));
    assert!(rel(ts, 131e-9) < 0.10 && ts <= 225e-9, "{ts}");
    assert!(rel(tf, 11e-9) < 0.5, "{tf}");
}

#[test]
fn bc547b_dc_current_gain() {
    // Table typicals at VCE = 5 V: 150 at 10 µA (±10 %), 290 at 2 mA
    // (±5 %, min 200, max 450), 180 at 100 mA (±12 %; Figure 1 drops less).
    for (ic, want, tol) in [(10e-6, 150.0, 0.10), (2e-3, 290.0, 0.05), (100e-3, 180.0, 0.12)] {
        let h = hfe(QBC547, ic, 5.0, 25.0);
        assert!(rel(h, want) < tol, "{ic}: {h} vs {want}");
    }
    let h2 = hfe(QBC547, 2e-3, 5.0, 25.0);
    assert!((200.0..=450.0).contains(&h2));
    // Figure 1, normalised, at VCE = 10 V: the shape relative to 2 mA, ±6 %
    // (±15 % at 50 mA: Figure 1 rolls off later than the table's 180 at
    // 100 mA allows, and the fit splits the difference).
    let base = hfe(QBC547, 2e-3, 10.0, 25.0) / 0.9329;
    for (ic, want, tol) in [
        (0.2e-3, 0.639, 0.06),
        (1e-3, 0.855, 0.06),
        (10e-3, 1.055, 0.06),
        (50e-3, 0.981, 0.15),
    ] {
        let n = hfe(QBC547, ic, 10.0, 25.0) / base;
        assert!(rel(n, want) < tol, "{ic}: {n} vs {want}");
    }
}

#[test]
fn bc547b_on_and_saturation_voltages() {
    // Table: VBE(on) 0.55 to 0.7 V at 2 mA and <= 0.77 V at 10 mA (5 V).
    let v2 = vbe_on(QBC547, 2e-3, 5.0);
    assert!(
        (0.55..=0.70).contains(&v2) && vbe_on(QBC547, 10e-3, 5.0) <= 0.77,
        "{v2}"
    );
    // Figure 2, VBE(on) at 10 V: ±30 mV.
    for (ic, want) in [(0.1e-3, 0.5755), (1e-3, 0.6256), (10e-3, 0.7295), (50e-3, 0.868)] {
        let v = vbe_on(QBC547, ic, 10.0);
        assert!((v - want).abs() < 0.030, "{ic}: {v} vs {want}");
    }
    // Figure 2 at IC/IB = 10: VCE(sat) ±8 mV to 20 mA, VBE(sat) ±35 mV.
    for (ic, vce, vbe) in [
        (0.1e-3, 0.055, 0.597),
        (1e-3, 0.0595, 0.660),
        (10e-3, 0.0715, 0.796),
        (20e-3, 0.0949, 0.856),
    ] {
        let (c, b) = sat(QBC547, ic, ic / 10.0);
        assert!((c - vce).abs() < 0.008, "VCE(sat) {ic}: {c} vs {vce}");
        assert!((b - vbe).abs() < 0.035, "VBE(sat) {ic}: {b} vs {vbe}");
    }
    // Table typicals at IC/IB = 20. They disagree with Figure 2 (VBE(sat)
    // 0.70 V here against 0.79 V at IC/IB = 10; VCE(sat) 0.2 V at 100 mA
    // against 0.45 V), so the fit sits between: VCE(sat) 0.09 V ±15 mV and
    // 0.2 V ±60 mV, VBE(sat) 0.7 V ±50 mV; always under the table max.
    let (c10, b10) = sat(QBC547, 10e-3, 0.5e-3);
    let (c100, _) = sat(QBC547, 100e-3, 5e-3);
    assert!((c10 - 0.09).abs() < 0.015 && c10 <= 0.25, "{c10}");
    assert!((c100 - 0.2).abs() < 0.060 && c100 <= 0.6, "{c100}");
    assert!((b10 - 0.7).abs() < 0.050, "{b10}");
    // Figure 4: θVB -2.2 mV/K at 1 mA (±0.15 mV/K).
    let tc = (forward(QBC547, 1e-3, 5.0, 35.0).1 - forward(QBC547, 1e-3, 5.0, 15.0).1) / 20.0;
    assert!((tc + 2.2e-3).abs() < 0.15e-3, "{tc}");
}

#[test]
fn bc547b_ft_and_capacitances() {
    // Figure 6 at 10 V: 116 / 209 / 232 / 215 MHz at 1 / 5 / 10 / 20 mA
    // (±6 %). The table's 300 MHz typ at 10 mA, 5 V is above the figure;
    // the model meets its 150 MHz minimum.
    for (ic, want) in [(1e-3, 116e6), (5e-3, 209e6), (10e-3, 232e6), (20e-3, 215e6)] {
        let f = ft(QBC547, ic, 10.0, 100e6);
        assert!(rel(f, want) < 0.06, "{ic}: {f} vs {want}");
    }
    assert!(ft(QBC547, 10e-3, 5.0, 100e6) >= 150e6);
    // Figure 5: Cib 5.85 pF at 0.5 V (±10 %; the table's 10 pF typ is not
    // what the figure shows), Cob 1.75 pF at 10 V (±10 %; table 1.7 typ,
    // 4.5 max).
    let (ci, co) = (cibo(QBC547, 0.5), cobo(QBC547, 10.0));
    assert!(rel(ci, 5.85e-12) < 0.10, "{ci}");
    assert!(
        rel(co, 1.75e-12) < 0.10 && rel(co, 1.7e-12) < 0.10 && co <= 4.5e-12,
        "{co}"
    );
}
