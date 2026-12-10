//! XC6206P332MR macromodel, placed through the parts bridge, against the
//! Torex datasheet (ETR03005-008b) typical values at 25 °C for the 3.3 V
//! part.

mod common;

use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_analog::{Circuit, Options, analysis};
use slabvolt_components::analog::{Board, Placement, build};

/// The regulator from in to out with `stimulus` (driving `in`, loading
/// `out`) added.
fn reg(stimulus: &str) -> Circuit {
    let lib = common::library();
    let board = Board {
        placements: vec![Placement::new(
            "U1",
            "torex.xc6206p332mr",
            &[("VIN", "in"), ("VOUT", "out"), ("VSS", "0")],
        )],
        ..Board::default()
    };
    let mut b = build(&lib, &board).unwrap();
    let deck = slabvolt_netlist::spice::parse_str(&format!("stimulus\n{stimulus}\n.end\n")).unwrap();
    add_deck(&mut b.circuit, &deck, &BuildEnv::default(), &mut Vec::new()).unwrap();
    b.circuit
}

fn op(stimulus: &str, sig: &str) -> f64 {
    let mut c = reg(stimulus);
    analysis::operating_point(&mut c, &Options::default())
        .unwrap()
        .get(sig)
        .unwrap()
}

/// The input voltage at which the output falls to 98 % of its value at
/// VIN = 4.3 V with `il` amps of load, less that output (*6: Vdif).
fn dropout(il: f64) -> f64 {
    let stim = format!("VIN in 0 4.3\nIL out 0 {il}");
    let nominal = op(&stim, "v(out)");
    let mut c = reg(&stim);
    let s = analysis::dc_sweep(&mut c, &Options::default(), "vin", 4.3, 3.0, -0.001).unwrap();
    let vout = s.signal("v(out)").unwrap();
    let k = vout.iter().position(|&v| v < 0.98 * nominal).unwrap();
    s.x[k] - vout[k]
}

#[test]
fn output_voltage_and_supply_current() {
    // VOUT(E) 3.234..3.366 V at 30 mA, VIN = 4.3 V (*1, ±2 %); the model is
    // the typical part.
    let v = op("VIN in 0 4.3\nIL out 0 30m", "v(out)");
    assert!((v - 3.3).abs() < 5e-3, "{v}");
    // IDD 1.0 µA typ, 3.0 max, flat from 4 to 6 V (Fig. 5).
    for vin in [4.3, 5.0, 6.0] {
        let idd = -op(&format!("VIN in 0 {vin}"), "i(vin)");
        assert!((0.9e-6..1.2e-6).contains(&idd), "{vin} V: {idd}");
    }
    // In dropout the supply current rises to about 13 µA just below VOUT(T)
    // and about 9 µA at 2 V (Fig. 5, XC6206P302).
    let peak = -op("VIN in 0 3.0", "i(vin)");
    assert!((10e-6..16e-6).contains(&peak), "{peak}");
    let two = -op("VIN in 0 2.0", "i(vin)");
    assert!((7e-6..12e-6).contains(&two), "{two}");
}

#[test]
fn line_and_load_regulation() {
    // Line: 0.05 %/V typ (0.25 max) from 4.3 to 6 V at 30 mA.
    let a = op("VIN in 0 4.3\nIL out 0 30m", "v(out)");
    let b = op("VIN in 0 6\nIL out 0 30m", "v(out)");
    let line = (b - a) / 1.7 / 3.3 * 100.0;
    assert!((0.03..0.08).contains(&line), "line {line} %/V");
    // Load: 1 mA to 100 mA, max 60 mV (chart E-1); the typical is a few mV
    // (Fig. 1).
    let load = op("VIN in 0 4.3\nIL out 0 1m", "v(out)") - op("VIN in 0 4.3\nIL out 0 100m", "v(out)");
    assert!((0.0..10e-3).contains(&load), "load {load}");
}

#[test]
fn dropout_voltage() {
    // Vdif1 at 30 mA: typ 75 mV (max 350); Vdif2 at 100 mA: typ 250 mV
    // (max 680), chart E-2, E-3.
    let d1 = dropout(30e-3);
    assert!((0.055..0.095).contains(&d1), "Vdif1 {d1}");
    let d2 = dropout(100e-3);
    assert!((0.2..0.3).contains(&d2), "Vdif2 {d2}");
}

#[test]
fn foldback_current_limit() {
    // IOUTMAX at least 200 mA with VOUT >= 0.9 VOUT(E) (chart E-4); Fig. 2
    // peaks near 0.4 A and folds back to ISHORT, 100 mA typ (chart E-5).
    let i = op("VIN in 0 4.3\nVO out 0 2.97", "i(vo)");
    assert!((0.2..0.5).contains(&i), "limit {i}");
    let short = op("VIN in 0 4.3\nVO out 0 0", "i(vo)");
    assert!((0.08..0.12).contains(&short), "short-circuit {short}");
}

#[test]
fn starts_up_with_a_1uf_ceramic_capacitor_without_ringing() {
    // *7: a low-ESR ceramic CL of 1 µF or more is stable.
    let mut c = reg("VIN in 0 PULSE(0 4.3 10u 10u 10u 1 2)\nCL out 0 1u\nCIN in 0 1u\nRL out 0 330");
    let req = analysis::TranRequest {
        tstep: 1e-6,
        tstop: 400e-6,
        // The loop has no internal pole; resolve the 0.3 V/µs charge-up.
        tmax: 0.1e-6,
        ..Default::default()
    };
    let w = analysis::transient(&mut c, &Options::default(), &req).unwrap();
    let v = w.signal("v(out)").unwrap();
    let peak = v.iter().cloned().fold(f64::MIN, f64::max);
    let last = *v.last().unwrap();
    assert!((last - 3.3).abs() < 5e-3, "settles at {last}");
    assert!(peak < 3.3 * 1.02, "overshoot to {peak}");
    // Settled: the last 100 µs stay within 1 mV.
    let k = w.x.iter().position(|&t| t >= 300e-6).unwrap();
    assert!(v[k..].iter().all(|x| (x - last).abs() < 1e-3));
}
