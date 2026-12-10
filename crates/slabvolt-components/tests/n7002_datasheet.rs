//! onsemi 2N7002 (`onsemi.2n7002`), placed through the parts bridge, against
//! onsemi NDS7002A/D Rev. 11 (March 2025), 25 °C typicals.
//!
//! The model is SPICE level 3 (mobility degradation THETA, velocity
//! saturation VMAX, weak inversion NFS) with a separate body diode and a
//! depletion gate-drain capacitance. Each test states its tolerance:
//! - Table figures (VGS(th), RDS(on), gFS, VSD, Ciss/Coss/Crss at 25 V)
//!   are fitted to the typical value and held to a few percent, and always
//!   inside the datasheet min/max.
//! - Curve points were read from the typical-performance figures at 300
//!   dpi (about ±2 % reading error). Figures 1 and 5 disagree with each
//!   other by up to 20 % (ID at VGS = 4 V: 0.40 A in Figure 1 at
//!   VDS = 4.5 V, 0.33 A in Figure 5 at 10 V), so the transfer curve gets
//!   a wider band than the output curves.

mod common;

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_analog::{Circuit, Options, analysis};
use slabvolt_components::analog::{Board, Env, Placement, build};

/// Q1 with drain on `d`, gate on `g`, source on ground, plus `stimulus`,
/// at `temp_c` (the model's nominal temperature is 25 °C).
fn fet_at(drain: &str, stimulus: &str, temp_c: f64) -> Circuit {
    let lib = common::library();
    let board = Board {
        placements: vec![Placement::new(
            "Q1",
            "onsemi.2n7002",
            &[("D", drain), ("G", "g"), ("S", "0")],
        )],
        env: Env { temp_c, tnom_c: 25.0 },
        ..Board::default()
    };
    let mut b = build(&lib, &board).unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    let deck = slabvolt_netlist::spice::parse_str(&format!("stimulus\n{stimulus}\n.end\n")).unwrap();
    add_deck(&mut b.circuit, &deck, &BuildEnv::default(), &mut Vec::new()).unwrap();
    b.circuit
}

fn op_at(drain: &str, stimulus: &str, sig: &str, temp_c: f64) -> f64 {
    let mut c = fet_at(drain, stimulus, temp_c);
    analysis::operating_point(&mut c, &Options::default())
        .unwrap()
        .get(sig)
        .unwrap()
}

fn op(drain: &str, stimulus: &str, sig: &str) -> f64 {
    op_at(drain, stimulus, sig, 25.0)
}

/// Drain current at `vgs`, `vds` (A, into the drain).
fn id(vgs: f64, vds: f64) -> f64 {
    -op("d", &format!("VG g 0 {vgs}\nVD d 0 {vds}"), "i(vd)")
}

fn crossing(f: impl Fn(f64) -> f64, target: f64, mut lo: f64, mut hi: f64) -> f64 {
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if f(mid) < target { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

fn rel(got: f64, want: f64) -> f64 {
    (got - want).abs() / want
}

/// VGS(th) at VDS = VGS, ID = 250 µA.
fn vth_at(temp_c: f64) -> f64 {
    crossing(
        |v| -op_at("g", &format!("VG g 0 {v}"), "i(vg)", temp_c),
        250e-6,
        0.5,
        3.0,
    )
}

#[test]
fn gate_threshold_voltage() {
    // VDS = VGS, ID = 250 µA: min 1.0, typ 2.1, max 2.5 V.
    let vth = vth_at(25.0);
    assert!((1.0..=2.5).contains(&vth), "{vth}");
    assert!((vth - 2.1).abs() < 0.02, "fit to typ 2.1 V: {vth}");
    // Figure 6 (ID = 1 mA, normalised to 25 °C): 0.875 at 125 °C.
    let ratio = vth_at(125.0) / vth;
    assert!((ratio - 0.875).abs() < 0.03, "Vth(125 °C) / Vth(25 °C) = {ratio}");
}

#[test]
fn on_resistance() {
    // Table: VGS = 10 V, ID = 500 mA: typ 1.2, max 7.5 Ω.
    let r10 = op("d", "VG g 0 10\nID 0 d 500m", "v(d)") / 0.5;
    assert!(r10 <= 7.5 && rel(r10, 1.2) < 0.05, "RDS(on) 10 V: {r10}");
    // Table: VGS = 5 V, ID = 50 mA: typ 1.7, max 7.5 Ω.
    let r5 = op("d", "VG g 0 5\nID 0 d 50m", "v(d)") / 50e-3;
    assert!(r5 <= 7.5 && rel(r5, 1.7) < 0.05, "RDS(on) 5 V: {r5}");
    // VGS = 4.5 V, ID = 75 mA: Figure 2 reads 1.55 x the 10 V value
    // (1.86 Ω; the 2N7000 row of the table gives 1.8 typ, 5.3 max).
    let r45 = op("d", "VG g 0 4.5\nID 0 d 75m", "v(d)") / 75e-3;
    assert!(rel(r45, 1.86) < 0.07, "RDS(on) 4.5 V: {r45}");
    // Table: 10 V, 500 mA at TC = 100 °C: typ 1.7, max 13.5 Ω.
    let hot = op_at("d", "VG g 0 10\nID 0 d 500m", "v(d)", 100.0) / 0.5;
    assert!(rel(hot, 1.7) < 0.1, "RDS(on) 10 V at 100 °C: {hot}");
}

#[test]
fn output_characteristics() {
    // Figure 1, ID (A) at VDS (columns) for VGS 3 to 10 V.
    const FIG1: &[(f64, &[(f64, f64)])] = &[
        (
            1.0,
            &[
                (10.0, 0.842),
                (8.0, 0.767),
                (6.0, 0.636),
                (5.0, 0.53),
                (4.0, 0.347),
                (3.0, 0.076),
            ],
        ),
        (
            2.0,
            &[
                (10.0, 1.512),
                (8.0, 1.352),
                (6.0, 1.054),
                (5.0, 0.78),
                (4.0, 0.394),
                (3.0, 0.079),
            ],
        ),
        (
            3.0,
            &[(9.0, 1.879), (7.0, 1.545), (6.0, 1.24), (5.0, 0.824), (4.0, 0.404)],
        ),
        (
            4.5,
            &[(7.0, 1.706), (6.0, 1.277), (5.0, 0.831), (4.0, 0.408), (3.0, 0.082)],
        ),
    ];
    let mut worst = 0.0f64;
    for (vds, row) in FIG1 {
        for (vgs, want) in *row {
            let got = id(*vgs, *vds);
            worst = worst.max(rel(got, *want));
            assert!(rel(got, *want) < 0.12, "VGS {vgs}, VDS {vds}: {got} vs {want}");
        }
    }
    eprintln!("Figure 1 worst error {:.1} %", worst * 100.0);
}

#[test]
fn transfer_characteristics() {
    // Figure 5, VDS = 10 V, 25 °C: VGS (V) at ID (A). The model follows
    // Figure 1, which puts about 30 % more current near threshold than
    // Figure 5 does, hence the band.
    #[expect(clippy::approx_constant, reason = "6.28 V is a curve reading, not τ")]
    const FIG5: &[(f64, f64)] = &[
        (3.22, 0.1),
        (3.6, 0.2),
        (4.02, 0.33),
        (4.49, 0.5),
        (5.78, 1.0),
        (6.28, 1.2),
        (7.06, 1.5),
    ];
    for (vgs, want) in FIG5 {
        let got = id(*vgs, 10.0);
        assert!(rel(got, *want) < 0.3, "VGS {vgs}: {got} vs {want}");
    }
}

#[test]
fn forward_transconductance() {
    // VDS = 10 V (>= 2 VDS(on)), ID = 200 mA: min 80 mS, typ 320 mS.
    let vg = crossing(|v| id(v, 10.0), 0.2, 2.0, 6.0);
    let gfs = (id(vg + 1e-3, 10.0) - id(vg - 1e-3, 10.0)) / 2e-3;
    assert!(gfs >= 0.08 && rel(gfs, 0.32) < 0.1, "gFS {gfs}");
}

#[test]
fn off_state_leakage() {
    // IDSS at VGS = 0 V, VDS = 60 V: max 1 µA.
    let i = id(0.0, 60.0);
    assert!(i.abs() < 1e-6, "{i}");
}

#[test]
fn body_diode() {
    let vsd = |i: f64, t: f64| -op_at("d", &format!("VG g 0 0\nIS d 0 {i}"), "v(d)", t);
    // Table: VGS = 0 V, IS = 115 mA: typ 0.88, max 1.5 V.
    let v = vsd(0.115, 25.0);
    assert!(v <= 1.5 && (v - 0.88).abs() < 0.02, "VSD {v}");
    // Figure 8 (25 °C): 56 mV from 1 mA to 10 mA, 209 mV from 0.1 A to 1 A.
    let low = vsd(10e-3, 25.0) - vsd(1e-3, 25.0);
    assert!((low - 0.056).abs() < 0.01, "1 to 10 mA: {low}");
    let high = vsd(1.0, 25.0) - vsd(0.1, 25.0);
    assert!((high - 0.209).abs() < 0.025, "0.1 to 1 A: {high}");
    // Figure 8 at 10 mA: 125 °C reads 0.193 V below 25 °C, -55 °C 0.148 V above.
    let hot = vsd(10e-3, 125.0) - vsd(10e-3, 25.0);
    assert!((hot + 0.193).abs() < 0.02, "125 °C shift {hot}");
    let cold = vsd(10e-3, -55.0) - vsd(10e-3, 25.0);
    assert!((cold - 0.148).abs() < 0.02, "-55 °C shift {cold}");
}

/// Small-signal capacitance (F) seen by `ac` (`VG` or `VD`) at 1 MHz.
fn capacitance(vds: f64, ac_on_drain: bool, probe: &str) -> f64 {
    let (g, d) = if ac_on_drain { ("", " AC 1") } else { (" AC 1", "") };
    let mut c = fet_at("d", &format!("VG g 0 DC 0{g}\nVD d 0 DC {vds}{d}"), 25.0);
    let f = 1e6;
    let a = analysis::ac_analysis(&mut c, &Options::default(), &[f]).unwrap();
    a.mag(probe).unwrap()[0] / (2.0 * std::f64::consts::PI * f)
}

#[test]
fn capacitances() {
    // Ciss = Cgs + Cgd (AC on the gate, drain AC-shorted), Coss = Cds + Cgd
    // (AC on the drain, gate AC-shorted), Crss = Cgd (the gate current
    // when the drain moves).
    let ciss = |v| capacitance(v, false, "i(vg)");
    let coss = |v| capacitance(v, true, "i(vd)");
    let crss = |v| capacitance(v, true, "i(vg)");
    // Table: VDS = 25 V, VGS = 0 V, 1 MHz: typ 20 / 11 / 4 pF, max 50 / 25 / 5.
    let (i, o, r) = (ciss(25.0), coss(25.0), crss(25.0));
    assert!(i <= 50e-12 && rel(i, 20e-12) < 0.06, "Ciss {i}");
    assert!(o <= 25e-12 && rel(o, 11e-12) < 0.06, "Coss {o}");
    assert!(r <= 5e-12 && rel(r, 4e-12) < 0.06, "Crss {r}");
    // Figure 9, pF at VDS: (VDS, Ciss, Coss, Crss).
    const FIG9: &[(f64, f64, f64, f64)] = &[
        (1.1, 39.3, 37.5, 19.4),
        (3.0, 30.0, 27.4, 12.3),
        (5.0, 27.4, 22.4, 9.5),
        (10.0, 24.2, 16.7, 6.6),
        (20.0, 21.7, 12.3, 4.5),
        (48.0, 19.1, 8.21, 2.77),
    ];
    for (v, wi, wo, wr) in FIG9 {
        let (i, o, r) = (ciss(*v) * 1e12, coss(*v) * 1e12, crss(*v) * 1e12);
        assert!(rel(i, *wi) < 0.08, "Ciss at {v} V: {i} vs {wi}");
        assert!(rel(o, *wo) < 0.08, "Coss at {v} V: {o} vs {wo}");
        assert!(rel(r, *wr) < 0.08, "Crss at {v} V: {r} vs {wr}");
    }
}

#[test]
#[ignore = "prints the fitted figures"]
fn report() {
    let vth = vth_at(25.0);
    println!("Vth {vth:.3} V, 125 °C ratio {:.3}", vth_at(125.0) / vth);
    for (vgs, i) in [(10.0, 0.5), (5.0, 0.05), (4.5, 0.075)] {
        let r = op("d", &format!("VG g 0 {vgs}\nID 0 d {i}"), "v(d)") / i;
        println!("RDS(on) {vgs} V {i} A: {r:.3} Ω");
    }
    println!(
        "RDS(on) 10 V 100 °C: {:.3} Ω",
        op_at("d", "VG g 0 10\nID 0 d 500m", "v(d)", 100.0) / 0.5
    );
    let vg = crossing(|v| id(v, 10.0), 0.2, 2.0, 6.0);
    println!("gfs {:.3} S", (id(vg + 1e-3, 10.0) - id(vg - 1e-3, 10.0)) / 2e-3);
    let vsd = |i: f64, t: f64| -op_at("d", &format!("VG g 0 0\nIS d 0 {i}"), "v(d)", t);
    println!(
        "VSD 115 mA {:.3}; 1-10 mA {:.3}; 0.1-1 A {:.3}; 125 °C {:+.3}; -55 °C {:+.3}",
        vsd(0.115, 25.0),
        vsd(10e-3, 25.0) - vsd(1e-3, 25.0),
        vsd(1.0, 25.0) - vsd(0.1, 25.0),
        vsd(10e-3, 125.0) - vsd(10e-3, 25.0),
        vsd(10e-3, -55.0) - vsd(10e-3, 25.0)
    );
    for vgs in [3.22, 4.02, 5.78, 7.06] {
        print!("ID({vgs}, 10 V) {:.3}  ", id(vgs, 10.0));
    }
    println!();
}
