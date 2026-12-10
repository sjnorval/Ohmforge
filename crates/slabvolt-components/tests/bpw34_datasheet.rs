//! Vishay BPW34 (`vishay.bpw34`), placed through the parts bridge, against
//! Vishay document 81521 Rev. 2.1 (23 August 2011), 25 °C typicals.
//! Ee = 1 mW/cm² is 10 W/m². The model is a junction diode plus a
//! photocurrent: `sensitivity` x irradiance at 950 nm, scaled by the
//! pack's `spectral` curve (Figure 7) at the placement's `wavelength`,
//! by its `angular` curve (Figure 8) at `angle`, and by `tk_iph` (TKIk)
//! with temperature, and by the depletion-width law `bias_a` (Figure 5)
//! with reverse bias. Each test states its tolerance. Curve points were
//! read off the figures at 300 dpi (about ±2 % reading error).

mod common;

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_analog::{Circuit, Options, analysis};
use slabvolt_components::analog::{Board, Env, Placement, build, to_spice};

/// D1 (anode `a`, cathode `k`) with `params` at `temp_c`, plus `stimulus`.
fn diode(params: &[(&str, f64)], stimulus: &str, temp_c: f64) -> Circuit {
    let lib = common::library();
    let mut pl = Placement::new("D1", "vishay.bpw34", &[("A", "a"), ("K", "k")]);
    for (k, v) in params {
        pl = pl.with(k, *v);
    }
    let board = Board {
        placements: vec![pl],
        env: Env { temp_c, tnom_c: 25.0 },
        ..Board::default()
    };
    let mut b = build(&lib, &board).unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    let deck = slabvolt_netlist::spice::parse_str(&format!("stimulus\n{stimulus}\n.end\n")).unwrap();
    add_deck(&mut b.circuit, &deck, &BuildEnv::default(), &mut Vec::new()).unwrap();
    b.circuit
}

fn op_at(params: &[(&str, f64)], stimulus: &str, sig: &str, temp_c: f64) -> f64 {
    let mut c = diode(params, stimulus, temp_c);
    analysis::operating_point(&mut c, &Options::default())
        .unwrap()
        .get(sig)
        .unwrap()
}

fn op(irradiance: f64, stimulus: &str, sig: &str) -> f64 {
    op_at(&[("irradiance", irradiance)], stimulus, sig, 25.0)
}

/// Short-circuit current (A, out of the anode) with `params`.
fn ik(params: &[(&str, f64)], temp_c: f64) -> f64 {
    op_at(params, "VK k 0 0\nVA a 0 0", "i(va)", temp_c)
}

fn rel(got: f64, want: f64) -> f64 {
    (got - want).abs() / want
}

#[test]
fn pinout_follows_the_kicad_symbol() {
    // The Vishay drawing marks the leads A and C (cathode marked) without
    // numbers; KiCad's Sensor_Optical:BPW34 and its Osram DIL2 footprint
    // number them 1 = K, 2 = A.
    let lib = common::library();
    let p = &lib.get("vishay.bpw34").unwrap().part;
    assert_eq!(p.pin("1").map(|p| p.name.as_str()), Some("K"));
    assert_eq!(p.pin("2").map(|p| p.name.as_str()), Some("A"));
}

#[test]
fn reverse_dark_current() {
    let dark = |t| -op_at(&[], "VK k 0 10\nVA a 0 0", "i(vk)", t);
    // Table: VR = 10 V, E = 0: typ 2 nA, max 30 nA.
    let i = dark(25.0);
    assert!(i > 0.0 && i <= 30e-9 && rel(i, 2e-9) < 0.05, "{i}");
    // Figure 1 (VR = 10 V) is a straight line on its log axis, 1.94 nA at
    // 25 °C to 772 nA at 93.6 °C; the diode's Arrhenius law (eg fitted by
    // least squares, xti 0) bends away from it, by up to 27 % (at 93.6 °C).
    for t in [40.0, 60.0, 80.0, 93.6] {
        let want = 1.94e-9 * (772.0f64 / 1.94).powf((t - 25.2) / 68.4);
        let got = dark(t);
        assert!(rel(got, want) < 0.3, "{t} °C: {got} vs {want}");
    }
}

#[test]
fn short_circuit_current_and_its_tempco() {
    // Table: Ee = 1 mW/cm², 950 nm: Ik typ 47 µA, out of the anode.
    let i = ik(&[("irradiance", 10.0)], 25.0);
    assert!(rel(i, 47e-6) < 0.01, "{i}");
    assert!(ik(&[], 25.0).abs() < 1e-12, "dark");
    // TKIk 0.1 %/K; Figure 2 reads 0.975 at 0 °C and 1.07 at 100 °C.
    let r0 = ik(&[("irradiance", 10.0)], 0.0) / i;
    let r100 = ik(&[("irradiance", 10.0)], 100.0) / i;
    assert!((r0 - 0.975).abs() < 0.01 && (r100 - 1.07).abs() < 0.015, "{r0} {r100}");
}

#[test]
fn open_circuit_voltage_and_its_tempco() {
    let voc = |t| op_at(&[("irradiance", 10.0)], "VK k 0 0\nRA a 0 1e12", "v(a)", t);
    // Table: Ee = 1 mW/cm², 950 nm: Vo typ 350 mV, TKVo -2.6 mV/K.
    let v = voc(25.0);
    assert!((v - 0.35).abs() < 0.005, "{v}");
    let tk = (voc(35.0) - voc(15.0)) / 20.0;
    assert!((tk + 2.6e-3).abs() < 0.3e-3, "TKVo {tk}");
}

#[test]
fn reverse_light_current() {
    // Table: Ee = 1 mW/cm², 950 nm, VR = 5 V: min 40, typ 50 µA. Figure 5's
    // 1 mW/cm² curve reads 48.7 µA there, so the typical is met to 3 %.
    let i = -op(10.0, "VK k 0 5\nVA a 0 0", "i(vk)");
    assert!(i >= 40e-6 && rel(i, 50e-6) < 0.03, "{i}");
    assert!(rel(i, 48.7e-6) < 0.01, "{i}");
}

#[test]
fn photocurrent_rises_with_reverse_bias() {
    // Figure 5, the 1 mW/cm² curve traced from the PDF and taken relative to
    // its zero-bias extrapolation (46.85 µA, the table's Ik of 47 µA): the depletion
    // region widening collects more light, +4 % at 5 V and +14 % at 50 V.
    // Tolerance 0.7 %, the trace's scatter around the fit.
    let at = |vr: f64| -op(10.0, &format!("VK k 0 {vr}\nVA a 0 0"), "i(vk)");
    let i0 = at(0.0);
    for (vr, want) in [
        (0.1, 1.0015),
        (1.0, 1.016),
        (5.0, 1.040),
        (10.0, 1.059),
        (20.0, 1.087),
        (43.0, 1.131),
        (50.0, 1.14),
    ] {
        let got = at(vr) / i0;
        assert!((got - want).abs() < 0.007, "{vr} V: {got} vs {want}");
    }
}

#[test]
fn photocurrent_follows_irradiance() {
    // Figure 3: reverse light current is linear in irradiance.
    let i1 = -op(1.0, "VK k 0 5\nVA a 0 0", "i(vk)");
    let i10 = -op(10.0, "VK k 0 5\nVA a 0 0", "i(vk)");
    assert!(((i10 - 2e-9) / (i1 - 2e-9) - 10.0).abs() < 0.01, "{i1} {i10}");
}

#[test]
fn spectral_response() {
    // Figure 7, relative to the 950 nm reference the sensitivity is quoted at
    // (0.981 there): peak 1.0 at 900 to 920 nm (λp 900 nm), and λ0.1 from
    // 430 to 1100 nm (the curve reads 0.096 and 0.144 at its ends).
    let i950 = ik(&[("irradiance", 10.0)], 25.0);
    let at = |nm: f64| ik(&[("irradiance", 10.0), ("wavelength", nm)], 25.0) / i950 * 0.981;
    for (nm, want) in [
        (430.0, 0.096),
        (550.0, 0.373),
        (700.0, 0.696),
        (850.0, 0.947),
        (920.0, 1.0),
        (1000.0, 0.78),
        (1050.0, 0.42),
        (1100.0, 0.144),
    ] {
        let got = at(nm);
        assert!((got - want).abs() < 0.03, "{nm} nm: {got} vs {want}");
    }
    assert!(at(300.0) < 1e-9 && at(1200.0) < 1e-9, "outside 350 to 1150 nm");
}

#[test]
fn angular_response() {
    // Figure 8: angle of half sensitivity ±65°.
    let i0 = ik(&[("irradiance", 10.0)], 25.0);
    let at = |deg: f64| ik(&[("irradiance", 10.0), ("angle", deg)], 25.0) / i0;
    assert!(
        (at(65.0) - 0.5).abs() < 0.02 && (at(-65.0) - 0.5).abs() < 0.02,
        "{}",
        at(65.0)
    );
    for (deg, want) in [(20.0, 0.99), (40.0, 0.845), (50.0, 0.73), (80.0, 0.23)] {
        assert!((at(deg) - want).abs() < 0.03, "{deg}°: {} vs {want}", at(deg));
    }
    assert!(at(95.0) < 1e-9, "from behind");
}

/// Junction capacitance (F) at reverse voltage `vr`, 1 MHz, dark.
fn cd(vr: f64) -> f64 {
    let mut c = diode(&[], &format!("VK k 0 DC {vr} AC 1\nVA a 0 0"), 25.0);
    let f = 1e6;
    let a = analysis::ac_analysis(&mut c, &Options::default(), &[f]).unwrap();
    a.mag("i(vk)").unwrap()[0] / (2.0 * std::f64::consts::PI * f)
}

#[test]
fn diode_capacitance() {
    // Table: 70 pF typ at VR = 0 V; 25 pF typ, 40 pF max at 3 V.
    assert!(rel(cd(0.0), 70e-12) < 0.03, "{}", cd(0.0));
    assert!(cd(3.0) <= 40e-12 && rel(cd(3.0), 25e-12) < 0.03, "{}", cd(3.0));
    // Figure 6 (pF at V); the fit is held to 10 %.
    for (v, want) in [
        (0.2, 61.1),
        (0.5, 50.0),
        (1.0, 40.4),
        (2.0, 30.4),
        (5.0, 20.5),
        (10.0, 15.2),
        (20.0, 11.5),
        (50.0, 8.4),
    ] {
        let got = cd(v) * 1e12;
        assert!(rel(got, want) < 0.1, "{v} V: {got} vs {want}");
    }
}

#[test]
#[ignore = "prints the fitted figures"]
fn report() {
    let dark = |t| -op_at(&[], "VK k 0 10\nVA a 0 0", "i(vk)", t);
    let voc = |t| op_at(&[("irradiance", 10.0)], "VK k 0 0\nRA a 0 1e12", "v(a)", t);
    let i = ik(&[("irradiance", 10.0)], 25.0);
    println!(
        "Ir0 {:e} Ik {:e} Voc {} TKVo {:e}",
        dark(25.0),
        i,
        voc(25.0),
        (voc(35.0) - voc(15.0)) / 20.0
    );
    for t in [40.0, 60.0, 80.0, 93.6] {
        let want = 1.94e-9 * (772.0f64 / 1.94).powf((t - 25.2) / 68.4);
        println!(
            "dark {t}: {:e} vs {want:e} ({:+.1}%)",
            dark(t),
            (dark(t) / want - 1.0) * 100.0
        );
    }
    println!(
        "Ik 0C {:.4} 100C {:.4}",
        ik(&[("irradiance", 10.0)], 0.0) / i,
        ik(&[("irradiance", 10.0)], 100.0) / i
    );
    for v in [0.0, 0.2, 0.5, 1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 50.0] {
        print!("CD {v}: {:.2}  ", cd(v) * 1e12);
    }
    println!();
    for nm in [430.0, 550.0, 700.0, 850.0, 920.0, 1000.0, 1050.0, 1100.0] {
        print!(
            "{nm}: {:.3}  ",
            ik(&[("irradiance", 10.0), ("wavelength", nm)], 25.0) / i * 0.981
        );
    }
    println!();
}

#[test]
fn spice_export_keeps_the_zero_bias_photocurrent_and_notes_the_bias_law() {
    // Slabvolt's SPICE reader has no B source, so the deck carries the
    // zero-bias photocurrent and the bias law for ngspice as a comment, and
    // reads back with Ik unchanged.
    let lib = common::library();
    let board = Board {
        placements: vec![Placement::new("D1", "vishay.bpw34", &[("A", "a"), ("K", "k")]).with("irradiance", 10.0)],
        ..Board::default()
    };
    let deck = to_spice(&lib, &board).unwrap();
    assert!(
        deck.contains("*(1+1.703e-2*(pwr(1+max(V(k,a),0)/3.06e-1,4.3e-1)-1))"),
        "{deck}"
    );
    assert!(deck.contains("\nId1_ph k a "), "{deck}");
    let text = format!("export\n{deck}VK k 0 0\nVA a 0 0\n.op\n.end\n");
    let parsed = slabvolt_netlist::spice::parse_str(&text).unwrap();
    let mut b = slabvolt_analog::netlist::build(&parsed).unwrap();
    let a = analysis::operating_point(&mut b.circuit, &b.options).unwrap();
    assert!(rel(a.get("i(va)").unwrap(), 47e-6) < 0.01);
}
