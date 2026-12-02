//! The FA-130 motor pack on the engine: a bench supply at 1.5 V straight
//! into M1. The shaft load is a host parameter like a pot's position, the
//! speed is readable while the circuit runs, and the motor reports terminal
//! currents that sum to zero and match the supply.

use std::collections::BTreeMap;
use std::sync::Arc;

use of_components::analog::{Env, Library};
use of_components::{BenchPsu, LibraryComponent, SupplySettings};
use of_core::SimTime;
use of_engine::{EngineBuilder, Session, SessionConfig};
use of_parts::Corner;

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
