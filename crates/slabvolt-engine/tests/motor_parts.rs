//! The FA-130 motor pack on the engine: a bench supply at 1.5 V straight
//! into M1. The shaft load is a host parameter like a pot's position, the
//! speed is readable while the circuit runs, and the motor reports terminal
//! currents that sum to zero and match the supply.

use std::collections::BTreeMap;
use std::sync::Arc;

use slabvolt_components::analog::{Env, Library};
use slabvolt_components::{BenchPsu, LibraryComponent, SupplySettings};
use slabvolt_core::SimTime;
use slabvolt_engine::{EngineBuilder, Session, SessionConfig};
use slabvolt_parts::Corner;

fn motor_on_supply() -> Session {
    let lib =
        Arc::new(Library::load_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parts")).unwrap());
    let mut eng = EngineBuilder::new("gnd");
    eng.net("vm");
    let psu = BenchPsu::new(
        "PSU",
        SupplySettings {
            on: true,
            volts: 1.5,
            series_r: 0.0,
            current_limit: 3.0,
            rated: None,
        },
    );
    eng.add(Box::new(psu), &[("+", "vm"), ("-", "gnd")], &[("volts", 1.5)], 0)
        .unwrap();
    let m1 = LibraryComponent::new(
        "M1",
        "mabuchi.fa-130ra-2270",
        Arc::clone(&lib),
        BTreeMap::new(),
        Corner::Typical,
        Env::default(),
    )
    .unwrap();
    eng.add(Box::new(m1), &[("+", "vm"), ("-", "gnd")], &[], 0).unwrap();
    eng.elaborate().unwrap().into_session(SessionConfig::default()).unwrap()
}

#[test]
fn the_motor_slows_under_a_host_set_load() {
    // The pack's fit (ke, r, vb, tc): speed = (V - vb - r·i) / ke with
    // i = (tc + load) / ke.
    let speed = |load: f64| {
        let (ke, r, vb, tc) = (1.275e-3, 0.60751, 0.16349, 2.55e-4);
        let i = (tc + load) / ke;
        ((1.5 - vb - r * i) / ke * 30.0 / std::f64::consts::PI, i)
    };
    let mut s = motor_on_supply();
    // From rest, about four 49 ms time constants to settle.
    s.run_until(SimTime::from_ms(300)).unwrap();
    let (n0, i0) = speed(0.0);
    let rpm = s.value("rpm(m1)").unwrap();
    assert!((rpm - n0).abs() < 0.005 * n0, "{rpm} vs {n0}");
    assert!(s.reports_terminal_currents("M1"));
    let t = s.terminal_currents("M1").unwrap();
    assert!((t[0] - i0).abs() < 0.005 * i0 && (t[0] + t[1]).abs() < 1e-12, "{t:?}");

    // The datasheet's maximum-efficiency load: 6990 r/min, 0.66 A.
    s.set_param("M1", "load", 0.59e-3).unwrap();
    // Read at slice ends on the way down too: a slice end must not stop the
    // shaft integrating (a sliver step once marked it quiet and held it).
    for ms in [320, 350, 400, 500] {
        s.run_until(SimTime::from_ms(ms)).unwrap();
    }
    s.run_until(SimTime::from_ms(600)).unwrap();
    let (n1, i1) = speed(0.59e-3);
    let rpm = s.value("rpm(m1)").unwrap();
    assert!((rpm - n1).abs() < 0.005 * n1, "{rpm} vs {n1}");
    let t = s.terminal_currents("M1").unwrap();
    assert!((t[0] - i1).abs() < 0.005 * i1, "{t:?} vs {i1}");
    assert!((t[0] - 0.66).abs() < 0.01 * 0.66);

    // Load off again: back to the no-load speed.
    s.set_param("M1", "load", 0.0).unwrap();
    s.run_until(SimTime::from_ms(900)).unwrap();
    let rpm = s.value("rpm(m1)").unwrap();
    assert!((rpm - n0).abs() < 0.005 * n0, "{rpm}");
}

/// An L293D H-bridge (channels 1 and 2) on a 5 V logic and 4.5 V motor
/// supply, driving M1 forward.
fn bridge_session() -> Session {
    let lib =
        Arc::new(Library::load_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parts")).unwrap());
    let mut eng = EngineBuilder::new("gnd");
    for (refdes, net, volts) in [("PSU1", "v5", 5.0), ("PSU2", "vm", 4.5)] {
        eng.net(net);
        let psu = BenchPsu::new(
            refdes,
            SupplySettings {
                on: true,
                volts,
                series_r: 0.0,
                current_limit: 3.0,
                rated: None,
            },
        );
        eng.add(Box::new(psu), &[("+", net), ("-", "gnd")], &[("volts", volts)], 0)
            .unwrap();
    }
    for n in ["y1", "y2"] {
        eng.net(n);
    }
    let u1 = LibraryComponent::new(
        "U1",
        "ti.l293dne",
        Arc::clone(&lib),
        BTreeMap::new(),
        Corner::Typical,
        Env::default(),
    )
    .unwrap();
    let pins = [
        ("1,2EN", "v5"),
        ("1A", "v5"),
        ("1Y", "y1"),
        ("GND4", "gnd"),
        ("GND5", "gnd"),
        ("2Y", "y2"),
        ("2A", "gnd"),
        ("VCC2", "vm"),
        ("3,4EN", "gnd"),
        ("3A", "gnd"),
        ("3Y", "gnd"),
        ("GND12", "gnd"),
        ("GND13", "gnd"),
        ("4Y", "gnd"),
        ("4A", "gnd"),
        ("VCC1", "v5"),
    ];
    eng.add(Box::new(u1), &pins, &[], 0).unwrap();
    let m1 = LibraryComponent::new(
        "M1",
        "mabuchi.fa-130ra-2270",
        Arc::clone(&lib),
        BTreeMap::new(),
        Corner::Typical,
        Env::default(),
    )
    .unwrap();
    eng.add(Box::new(m1), &[("+", "y1"), ("-", "y2")], &[], 0).unwrap();
    eng.elaborate().unwrap().into_session(SessionConfig::default()).unwrap()
}

#[test]
fn the_l293d_reports_pin_currents_that_balance() {
    let mut s = bridge_session();
    s.run_until(SimTime::from_ms(300)).unwrap();
    assert!(s.reports_terminal_currents("U1"));
    let u = s.terminal_currents("U1").unwrap();
    let m = s.terminal_currents("M1").unwrap();
    // 1Y sources the motor current and 2Y sinks it (pin currents are into
    // the part, so 1Y's is negative), within Newton's relative tolerance:
    // the driver's currents are re-evaluated at the solution, the motor's is
    // its branch unknown.
    assert!((u[2] + m[0]).abs() < 1e-3 * m[0].abs(), "1Y {} vs M1 {}", u[2], m[0]);
    assert!((u[5] + m[1]).abs() < 1e-3 * m[0].abs(), "2Y {} vs M1 {}", u[5], m[1]);
    assert!(m[0] > 0.15, "{m:?}");
    // The part's pins sum to zero (to Newton's tolerance, as above); pins
    // that share a net report once, on the first of them: EN, 1A and VCC1
    // on the 5 V net carry ICC1 (3.25 mA for 1Y high, 8.75 mA for 2Y low,
    // 2 mA for each disabled channel).
    let sum: f64 = u.iter().sum();
    assert!(sum.abs() < 1e-3 * m[0].abs(), "{u:?}");
    assert!((u[0] - 16e-3).abs() < 0.02 * 16e-3, "ICC1 {}", u[0]);
    assert_eq!((u[1], u[15]), (0.0, 0.0), "1A and VCC1 share the 1,2EN net");
    assert_eq!(u[4], 0.0, "GND5 shares GND4's net");
}

#[test]
fn an_hc04_chain_reports_pin_currents_that_balance() {
    // Six inverters in a chain from 1A = 0 on a 5 V supply: alternate
    // outputs high and low, and the package's pin currents sum to zero.
    let lib =
        Arc::new(Library::load_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parts")).unwrap());
    let mut eng = EngineBuilder::new("gnd");
    eng.net("v5");
    let psu = BenchPsu::new(
        "PSU",
        SupplySettings {
            on: true,
            volts: 5.0,
            series_r: 0.0,
            current_limit: 0.1,
            rated: None,
        },
    );
    eng.add(Box::new(psu), &[("+", "v5"), ("-", "gnd")], &[("volts", 5.0)], 0)
        .unwrap();
    for n in ["n1", "n2", "n3", "n4", "n5"] {
        eng.net(n);
    }
    let u1 = LibraryComponent::new(
        "U1",
        "ti.sn74hc04n",
        Arc::clone(&lib),
        BTreeMap::new(),
        Corner::Typical,
        Env::default(),
    )
    .unwrap();
    let pins = [
        ("1A", "gnd"),
        ("1Y", "n1"),
        ("2A", "n1"),
        ("2Y", "n2"),
        ("3A", "n2"),
        ("3Y", "n3"),
        ("GND", "gnd"),
        ("4Y", "n4"),
        ("4A", "n3"),
        ("5Y", "n5"),
        ("5A", "n4"),
        ("6Y", "gnd"),
        ("6A", "n5"),
        ("VCC", "v5"),
    ];
    eng.add(Box::new(u1), &pins, &[], 0).unwrap();
    let mut s = eng.elaborate().unwrap().into_session(SessionConfig::default()).unwrap();
    s.run_until(SimTime::from_ms(1)).unwrap();
    for (net, high) in [("n1", true), ("n2", false), ("n3", true), ("n4", false), ("n5", true)] {
        let v = s.value(&format!("v({net})")).unwrap();
        assert!(if high { v > 4.99 } else { v < 0.01 }, "{net} {v}");
    }
    assert!(s.reports_terminal_currents("U1"));
    let u = s.terminal_currents("U1").unwrap();
    let sum: f64 = u.iter().sum();
    assert!(sum.abs() < 1e-9, "{u:?}");
}
