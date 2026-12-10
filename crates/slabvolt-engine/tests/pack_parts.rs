//! The MOSFET and photodiode packs on the engine: a light sensor (BPW34
//! into a load resistor) switching a 2N7002 low-side switch. The light
//! (irradiance, wavelength, angle) is set by host parameters like a pot's
//! position, and both parts report terminal currents that sum to zero and
//! match the circuit.

use std::collections::BTreeMap;

use slabvolt_analog::integrate::Method;
use std::sync::Arc;

use slabvolt_components::analog::{Env, Library};
use slabvolt_components::{BenchPsu, LibraryComponent, SupplySettings};
use slabvolt_core::SimTime;
use slabvolt_engine::{EngineBuilder, Session, SessionConfig};
use slabvolt_parts::Corner;

fn part(lib: &Arc<Library>, refdes: &str, id: &str, params: &[(&str, f64)]) -> Box<LibraryComponent> {
    let params: BTreeMap<String, f64> = params.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
    Box::new(LibraryComponent::new(refdes, id, Arc::clone(lib), params, Corner::Typical, Env::default()).unwrap())
}

/// 5 V; D1 (cathode on vdd) into R1 47 kΩ at `sense`, which drives Q1's
/// gate; Q1 sinks R2 1 kΩ from vdd at `drain`.
fn sensor() -> Session {
    sensor_with(SessionConfig::default())
}

fn sensor_with(cfg: SessionConfig) -> Session {
    let lib =
        Arc::new(Library::load_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parts")).unwrap());
    let mut eng = EngineBuilder::new("gnd");
    eng.net("vdd").net("sense").net("drain");
    let psu = BenchPsu::new(
        "PSU",
        SupplySettings {
            on: true,
            volts: 5.0,
            series_r: 0.1,
            current_limit: 0.5,
            rated: None,
        },
    );
    eng.add(Box::new(psu), &[("+", "vdd"), ("-", "gnd")], &[("volts", 5.0)], 0)
        .unwrap();
    eng.add(
        part(&lib, "D1", "vishay.bpw34", &[]),
        &[("A", "sense"), ("K", "vdd")],
        &[],
        0,
    )
    .unwrap();
    eng.add(
        part(&lib, "R1", "generic.resistor", &[("resistance", 47e3)]),
        &[("1", "sense"), ("2", "gnd")],
        &[("resistance", 47e3)],
        0,
    )
    .unwrap();
    eng.add(
        part(&lib, "Q1", "onsemi.2n7002", &[]),
        &[("D", "drain"), ("G", "sense"), ("S", "gnd")],
        &[],
        0,
    )
    .unwrap();
    eng.add(
        part(&lib, "R2", "generic.resistor", &[("resistance", 1e3)]),
        &[("1", "vdd"), ("2", "drain")],
        &[("resistance", 1e3)],
        0,
    )
    .unwrap();
    eng.elaborate().unwrap().into_session(cfg).unwrap()
}

#[test]
fn light_on_the_photodiode_turns_the_mosfet_on() {
    // Figure 5: the photocurrent rises with the reverse bias D1 is left
    // with, 5 V less the gate voltage (the pack's `bias_a`, `vj`, `m`).
    let rise = |sense: f64| 1.0 + 0.01703 * ((1.0 + (5.0 - sense) / 0.306f64).powf(0.43) - 1.0);
    let mut s = sensor();
    s.run_until(SimTime::from_ms(1)).unwrap();
    // Dark: about 2 nA x 47 kΩ on the gate, Q1 off, the drain at the rail.
    assert!(s.value("v(sense)").unwrap() < 1e-3, "{:?}", s.value("v(sense)"));
    assert!(s.value("v(drain)").unwrap() > 4.9);
    assert!(s.reports_terminal_currents("Q1") && s.reports_terminal_currents("D1"));

    // 1 mW/cm²: 47 µA x 47 kΩ = 2.2 V on the gate, just past VGS(th), plus
    // the Figure 5 rise at the 2.7 V reverse bias left across D1 (+2.9 %).
    s.set_param("D1", "irradiance", 10.0).unwrap();
    s.run_until(SimTime::from_ms(2)).unwrap();
    let sense = s.value("v(sense)").unwrap();
    assert!((sense - 47.09e-6 * rise(sense) * 47e3).abs() < 0.01, "{sense}");
    // 2 mW/cm²: 4.4 V on the gate, Q1 well on, the drain pulled low.
    s.set_param("D1", "irradiance", 20.0).unwrap();
    s.run_until(SimTime::from_ms(3)).unwrap();
    let drain = s.value("v(drain)").unwrap();
    assert!(drain < 0.1, "{drain}");

    // Terminal currents, in each part's `[analog] pins` order.
    let d1 = s.terminal_currents("D1").unwrap(); // A, K
    let q1 = s.terminal_currents("Q1").unwrap(); // D, G, S
    for (r, i) in [("D1", &d1), ("Q1", &q1)] {
        let sum: f64 = i.iter().sum();
        assert!(sum.abs() < 1e-9, "{r}: {i:?} sums to {sum}");
    }
    // KCL at `sense`: the current leaving D1's anode goes into R1 and Q1's
    // gate, which has settled (capacitor currents are read ringing-free,
    // so the trapezoidal sign-flipping residue is gone).
    let r1 = s.terminal_currents("R1").unwrap();
    let kcl = d1[0] + r1[0] + q1[1];
    assert!(kcl.abs() < 1e-9, "D1 {d1:?} R1 {r1:?} Q1 {q1:?}");
    // 2 mW/cm² x 4.7 µA per W/m² into the cathode, +0.9 % for the 0.5 V
    // of reverse bias left, all of it through R1.
    let sense = s.value("v(sense)").unwrap();
    let iph = sense / 47e3;
    assert!(
        (d1[1] - iph).abs() < 1e-3 * iph && (iph - 94.19e-6 * rise(sense)).abs() < 0.2e-6,
        "{d1:?} {sense}"
    );
    // Q1 sinks R2's current at the drain and returns it at the source.
    let id = (5.0 - drain) / 1e3;
    assert!((q1[0] - id).abs() < 1e-3 * id, "{q1:?} vs {id}");
    assert!(q1[1].abs() < 1e-8, "gate current {q1:?}");

    // Green light (550 nm, 0.373 of the 920 nm peak against 0.981 at the
    // 950 nm reference): 35.7 µA, +3.4 % at 3.3 V reverse, 1.74 V on the
    // gate, Q1 off again.
    s.set_param("D1", "wavelength", 550.0).unwrap();
    s.run_until(SimTime::from_ms(4)).unwrap();
    let sense = s.value("v(sense)").unwrap();
    let want = 20.0 * 4.7e-6 * 0.373 / 0.981 * 47e3 * rise(sense);
    assert!((sense - want).abs() < 0.02, "{sense} vs {want}");
    assert!(s.value("v(drain)").unwrap() > 4.5);
    // Back to 950 nm at 65° off axis, the half-sensitivity angle.
    s.set_param("D1", "wavelength", 950.0).unwrap();
    s.set_param("D1", "angle", 65.0).unwrap();
    s.run_until(SimTime::from_ms(5)).unwrap();
    let sense = s.value("v(sense)").unwrap();
    let want = 20.0 * 4.7e-6 * 0.509 * 47e3 * rise(sense);
    assert!((sense - want).abs() < 0.02, "{sense} vs {want}");
}

/// Under either integration method the per-part currents settle after the
/// light steps: the trapezoidal rule's own capacitor current flips sign
/// every step (i(n+1) = -i(n)) and never decays, but terminal currents are
/// reported as a combination of three steps, so the gate and D1 read their
/// settled values. The node voltages agree between the methods.
#[test]
fn terminal_currents_settle_under_both_methods() {
    let settle = |method| {
        let mut s = sensor_with(SessionConfig {
            method,
            ..SessionConfig::default()
        });
        s.run_until(SimTime::from_ms(1)).unwrap();
        s.set_param("D1", "irradiance", 20.0).unwrap();
        s.run_until(SimTime::from_ms(3)).unwrap();
        let mut ig = Vec::new();
        for k in 1..=2 {
            s.run_until(SimTime::from_us(3000 + 5 * k)).unwrap();
            ig.push(s.terminal_currents("Q1").unwrap()[1]);
        }
        let d1 = s.terminal_currents("D1").unwrap();
        (s.value("v(sense)").unwrap(), ig, d1)
    };
    let (v_trap, ig_trap, d1_trap) = settle(Method::Trapezoidal);
    let (v_gear, ig_gear, d1_gear) = settle(Method::Gear2);
    assert!((v_gear - v_trap).abs() < 1e-3, "{v_gear} vs {v_trap}");
    for (name, ig, d1, v) in [
        ("trapezoidal", ig_trap, d1_trap, v_trap),
        ("gear2", ig_gear, d1_gear, v_gear),
    ] {
        assert!(ig.iter().all(|i| i.abs() < 1e-8), "{name}: gate {ig:?}");
        let iph = v / 47e3;
        assert!((d1[1] - iph).abs() < 1e-3 * iph, "{name}: {d1:?}");
        assert!((d1[0] + d1[1]).abs() < 1e-12, "{name}: {d1:?}");
    }
}
