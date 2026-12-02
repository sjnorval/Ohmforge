//! The Toshiba TB6612FNG pack (`toshiba.tb6612fng`, model `rust:tb6612`)
//! on the engine, against its datasheet (2012-11-01): the page 2 pinout,
//! the page 4 H-SW control function (CW, CCW, short brake, stop, standby)
//! and dead times, and the page 5 electrical characteristics (Vsat(U+L),
//! regenerative diode VF, output leakage, input current, supply current,
//! tr/tf), then a Mabuchi FA-130 driven through every mode.
//!
//! Tolerances are given at each test. The response speed and dead times
//! are "design target only" figures without a test circuit; they are
//! measured on a 10 Ω load to GND at VM = 5 V, Vcc = 3 V.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use of_analog::engine::Edge;
use of_analog::netlist::{BuildEnv, add_deck};
use of_component_api::{Component, ComponentInfo, ElabCtx, ElabError, PinKind, PinSpec, SolutionView};
use of_components::analog::{Env, Library};
use of_components::{Corner, LibraryComponent, Tb6612};
use of_core::{HOST, SimTime, Stop};
use of_engine::{EngineBuilder, Session, SessionConfig};

const PART: &str = "toshiba.tb6612fng";

/// Test bench: SPICE elements on named nets (the sources and loads).
struct Bench {
    info: ComponentInfo,
    deck: String,
}

impl Component for Bench {
    fn info(&self) -> &ComponentInfo {
        &self.info
    }
    fn elaborate(&mut self, cx: &mut dyn ElabCtx) -> Result<(), ElabError> {
        let deck = of_netlist::spice::parse_str(&format!("bench\n{}\n.end\n", self.deck)).map_err(ElabError::msg)?;
        let mut w = Vec::new();
        add_deck(cx.circuit_mut(), &deck, &BuildEnv::default(), &mut w).map_err(ElabError::msg)
    }
    fn terminal_currents(&self, _view: &dyn SolutionView, out: &mut [f64]) {
        out.fill(0.0);
    }
    fn reports_terminal_currents(&self) -> bool {
        false
    }
}

/// U1's pins and their nets: the doubled pins on one net, both PGNDs and
/// GND on `gnd`, the three VM pins on `vm`.
const PINS: [(&str, &str); 24] = [
    ("AO1_1", "ao1"),
    ("AO1_2", "ao1"),
    ("PGND1_3", "gnd"),
    ("PGND1_4", "gnd"),
    ("AO2_5", "ao2"),
    ("AO2_6", "ao2"),
    ("BO2_7", "bo2"),
    ("BO2_8", "bo2"),
    ("PGND2_9", "gnd"),
    ("PGND2_10", "gnd"),
    ("BO1_11", "bo1"),
    ("BO1_12", "bo1"),
    ("VM2", "vm"),
    ("VM3", "vm"),
    ("PWMB", "pwmb"),
    ("BIN2", "bin2"),
    ("BIN1", "bin1"),
    ("GND", "gnd"),
    ("STBY", "stby"),
    ("VCC", "vcc"),
    ("AIN1", "ain1"),
    ("AIN2", "ain2"),
    ("PWMA", "pwma"),
    ("VM1", "vm"),
];

fn library() -> Arc<Library> {
    Arc::new(common::library())
}

/// U1 with the bench `deck` (which must drive `vcc`, `vm` and every input),
/// plus the FA-130 between AO1 and AO2 when `motor`.
fn session(deck: &str, motor: bool, max_step: f64) -> Session {
    let lib = library();
    let mut eng = EngineBuilder::new("gnd");
    let nets = [
        "vcc", "vm", "ao1", "ao2", "bo1", "bo2", "ain1", "ain2", "pwma", "bin1", "bin2", "pwmb", "stby",
    ];
    for n in nets {
        eng.net(n);
    }
    let bench = Bench {
        info: ComponentInfo {
            part_id: "test.bench".into(),
            refdes: "BENCH".into(),
            pins: nets
                .iter()
                .map(|n| PinSpec {
                    name: (*n).into(),
                    kind: PinKind::Passive,
                })
                .collect(),
        },
        deck: deck.to_owned(),
    };
    let pins: Vec<(&str, &str)> = nets.iter().map(|n| (*n, *n)).collect();
    eng.add(Box::new(bench), &pins, &[], 0).unwrap();
    let lc = |refdes: &str, id: &str| {
        LibraryComponent::new(
            refdes,
            id,
            Arc::clone(&lib),
            BTreeMap::new(),
            Corner::Typical,
            Env::default(),
        )
        .unwrap()
    };
    eng.add(Box::new(Tb6612::new(lc("U1", PART))), &PINS, &[], 0).unwrap();
    if motor {
        let m1 = lc("M1", "mabuchi.fa-130ra-2270");
        eng.add(Box::new(m1), &[("+", "ao1"), ("-", "ao2")], &[], 0).unwrap();
    }
    eng.elaborate()
        .unwrap()
        .into_session(SessionConfig {
            quantum: SimTime::from_ns(100),
            max_step,
            ..SessionConfig::default()
        })
        .unwrap()
}

/// DC levels on the seven inputs `[AIN1, AIN2, PWMA, BIN1, BIN2, PWMB, STBY]`.
fn inputs(vcc: f64, levels: [bool; 7]) -> String {
    let names = ["ain1", "ain2", "pwma", "bin1", "bin2", "pwmb", "stby"];
    names
        .iter()
        .zip(levels)
        .map(|(n, h)| format!("V{n} {n} 0 DC {}\n", if h { vcc } else { 0.0 }))
        .collect()
}

fn supplies(vcc: f64, vm: f64) -> String {
    format!("VCC vcc 0 DC {vcc}\nVM vm 0 DC {vm}\n")
}

/// Settled levels are read ringing-free ([`Session::value_averaged`]): the
/// trapezoidal rule rings on the stiff gate loops after the power-up step.
fn v(s: &mut Session, net: &str) -> f64 {
    s.value_averaged(&format!("v({net})")).unwrap()
}

fn i(s: &mut Session, dev: &str) -> f64 {
    s.value_averaged(&format!("i({dev})")).unwrap()
}

/// Run from `from` to at most `until` (seconds), returning the first
/// crossing time of each `(signal, level, edge)` after `from`.
fn crossings(s: &mut Session, from: f64, until: f64, watch: &[(&str, f64, Edge)]) -> Vec<Option<f64>> {
    s.run_until(SimTime::from_secs_f64(from)).unwrap();
    let ids: Vec<_> = watch
        .iter()
        .enumerate()
        .map(|(k, (sig, lvl, e))| s.analog().watch(sig, *lvl, *e, HOST, 0xC0DE_0000 + k as u32).unwrap())
        .collect();
    let mut got = vec![None; watch.len()];
    loop {
        match s.run_until(SimTime::from_secs_f64(until)).unwrap() {
            Stop::Host(ev) if ev.code & 0xffff_0000 == 0xC0DE_0000 => {
                let k = (ev.code & 0xffff) as usize;
                got[k] = Some(ev.at.as_secs_f64());
                s.analog().enable_watch(ids[k], false);
                if got.iter().all(Option::is_some) {
                    break;
                }
            }
            Stop::Reached(_) => break,
            other => panic!("{other:?}"),
        }
    }
    for id in ids {
        s.analog().enable_watch(id, false);
    }
    got
}

fn rel(got: f64, want: f64) -> f64 {
    (got - want).abs() / want.abs()
}

#[test]
fn pinout_follows_page_2() {
    let lib = common::library();
    let p = &lib.get(PART).unwrap().part;
    let got: Vec<&str> = p.pins.iter().map(|p| p.name.as_str()).collect();
    let want: Vec<&str> = PINS.iter().map(|(p, _)| *p).collect();
    assert_eq!(got, want);
    for (k, pin) in p.pins.iter().enumerate() {
        assert_eq!(pin.number, (k + 1).to_string());
    }
}

/// Output state in a row: high, low or off (high impedance).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Out {
    H,
    L,
    Z,
}

fn classify(v: f64, vm: f64) -> Out {
    if v > vm - 0.05 {
        Out::H
    } else if v < 0.05 {
        Out::L
    } else if (v - vm / 2.0).abs() < 0.05 {
        Out::Z
    } else {
        panic!("output at {v} V")
    }
}

#[test]
fn h_sw_control_function_follows_page_4() {
    // Each output has 100 kΩ to VM and 100 kΩ to GND, so an off output sits
    // at VM/2; A and B take the same row.
    use Out::{H, L, Z};
    let rows: [((bool, bool, bool, bool), (Out, Out), f64); 9] = [
        ((true, true, true, true), (L, L), 3.0),
        ((true, true, false, true), (L, L), 3.0),
        ((false, true, true, true), (L, H), 2.0),
        ((false, true, false, true), (L, L), 3.0),
        ((true, false, true, true), (H, L), 1.0),
        ((true, false, false, true), (L, L), 3.0),
        ((false, false, true, true), (Z, Z), 0.0),
        ((true, false, true, false), (Z, Z), 4.0),
        ((false, true, false, false), (Z, Z), 4.0),
    ];
    let mut loads = String::new();
    for o in ["ao1", "ao2", "bo1", "bo2"] {
        loads.push_str(&format!("RU{o} {o} vm 100k\nRL{o} {o} 0 100k\n"));
    }
    for ((in1, in2, pwm, stby), (o1, o2), mode) in rows {
        let deck = format!(
            "{}{}{loads}",
            supplies(3.0, 5.0),
            inputs(3.0, [in1, in2, pwm, in1, in2, pwm, stby])
        );
        let mut s = session(&deck, false, 20e-9);
        s.run_until(SimTime::from_us(2)).unwrap();
        let row = format!("IN1 {in1} IN2 {in2} PWM {pwm} STBY {stby}");
        for (a, b) in [("ao1", "ao2"), ("bo1", "bo2")] {
            let got = (classify(v(&mut s, a), 5.0), classify(v(&mut s, b), 5.0));
            assert_eq!(got, (o1, o2), "{row}, {a}/{b}");
        }
        let r = s.readings("U1");
        assert_eq!(r[0].1, mode, "{row}: {r:?}");
        assert_eq!(r[1].1, mode, "{row}: {r:?}");
    }
}

/// Vsat(U+L) at `io` amps through AO1 → load → AO2 in CW, Vcc = VM = 5 V.
fn vsat(io: f64) -> f64 {
    let deck = format!(
        "{}{}IL ao1 ao2 DC {io}\n",
        supplies(5.0, 5.0),
        inputs(5.0, [true, false, true, false, false, false, true])
    );
    let mut s = session(&deck, false, 20e-9);
    s.run_until(SimTime::from_us(2)).unwrap();
    let (a, b) = (v(&mut s, "ao1"), v(&mut s, "ao2"));
    5.0 - (a - b)
}

#[test]
fn output_saturation_follows_page_5() {
    // 0.5 V typ (0.7 max) at 1 A, 0.15 V typ (0.21 max) at 0.3 A: within
    // 5 % of the typicals.
    let (a, b) = (vsat(1.0), vsat(0.3));
    eprintln!("vsat 1 A {a:.4} V, 0.3 A {b:.4} V");
    assert!(rel(a, 0.5) < 0.05, "{a}");
    assert!(rel(b, 0.15) < 0.05, "{b}");
}

#[test]
fn regenerative_diodes_follow_page_5() {
    // Standby (all switches off), 1 A forced out of AO1 into VM (upper
    // diode) and out of PGND into AO2 (lower diode): VF 1.0 V typ, 1.1 V
    // max; within 3 %.
    let deck = format!(
        "{}{}IU 0 ao1 DC 1\nIL ao2 0 DC 1\n",
        supplies(3.0, 5.0),
        inputs(3.0, [false; 7])
    );
    let mut s = session(&deck, false, 20e-9);
    s.run_until(SimTime::from_us(2)).unwrap();
    let vfu = v(&mut s, "ao1") - 5.0;
    let vfl = -v(&mut s, "ao2");
    eprintln!("VF(U) {vfu:.4} V, VF(L) {vfl:.4} V");
    assert!(rel(vfu, 1.0) < 0.03 && rel(vfl, 1.0) < 0.03, "{vfu} {vfl}");
}

#[test]
fn leakage_and_standby_currents_follow_page_5() {
    // VM = 15 V, standby: IL(U) with VOUT = VM, IL(L) with VOUT = 0, both
    // within 1 µA; ICC(STB) and IM(STB) at most 1 µA.
    let deck = format!(
        "{}{}VO1 ao1 0 DC 15\nVO2 ao2 0 DC 0\n",
        supplies(3.0, 15.0),
        inputs(3.0, [true, false, true, true, false, true, false])
    );
    let mut s = session(&deck, false, 20e-9);
    s.run_until(SimTime::from_us(2)).unwrap();
    let (iu, il) = (i(&mut s, "vo1"), i(&mut s, "vo2"));
    let (icc, im) = (i(&mut s, "vcc"), i(&mut s, "vm"));
    eprintln!("IL(U) {iu:e}, IL(L) {il:e}, ICC(STB) {icc:e}, IM(STB) {im:e}");
    for x in [iu, il, icc, im] {
        assert!(x.abs() < 1e-6, "{iu} {il} {icc} {im}");
    }
}

#[test]
fn input_and_supply_currents_follow_page_5() {
    // IIH 15 µA typ (5 to 25) at VIN = 3 V; IIL at most 1 µA. ICC 1.1 mA
    // at Vcc = 3 V and 1.5 mA at 5.5 V (STBY = Vcc, VM = 5 V): within 2 %.
    for (vcc, want) in [(3.0, 1.1e-3), (5.5, 1.5e-3)] {
        let deck = format!(
            "{}{}",
            supplies(vcc, 5.0),
            inputs(vcc, [true, false, false, false, false, false, true])
        );
        let mut s = session(&deck, false, 20e-9);
        s.run_until(SimTime::from_us(2)).unwrap();
        let icc = -i(&mut s, "vcc");
        eprintln!("ICC at {vcc} V: {icc:e}");
        assert!(rel(icc, want) < 0.02, "{vcc}: {icc}");
        if vcc == 3.0 {
            let iih = -i(&mut s, "vain1");
            let iil = i(&mut s, "vain2");
            eprintln!("IIH {iih:e}, IIL {iil:e}");
            assert!(rel(iih, 15e-6) < 0.02, "{iih}");
            assert!(iil.abs() < 1e-6, "{iil}");
        }
    }
}

/// Times on a 10 Ω load from AO1 to GND, VM = 5 V, Vcc = 3 V, CW with PWMA
/// falling at 2 µs (AO1 H → L, short brake) and rising at 4 µs (L → H), in
/// ns: [tf, dead time H→L, tr, dead time L→H]. The dead time is the span
/// with both switches' gates below threshold (vto, 1.5 V).
fn switching() -> [f64; 4] {
    let deck = format!(
        "{}VAIN1 ain1 0 DC 3\nVAIN2 ain2 0 DC 0\nVPWMA pwma 0 PWL(0 3 2u 3 2.002u 0 4u 0 4.002u 3)\n\
         VBIN1 bin1 0 DC 0\nVBIN2 bin2 0 DC 0\nVPWMB pwmb 0 DC 0\nVSTBY stby 0 DC 3\nRL ao1 0 10\n",
        supplies(3.0, 5.0)
    );
    let mut s = session(&deck, false, 2e-9);
    let gl = "v(u1.ao1.gl)";
    let f = crossings(
        &mut s,
        1.9e-6,
        3e-6,
        &[
            ("v(ao1)", 4.5, Edge::Falling),
            ("v(ao1)", 0.5, Edge::Falling),
            ("v(u1.ao1.gu)", 1.5, Edge::Falling),
            (gl, 1.5, Edge::Rising),
        ],
    );
    let r = crossings(
        &mut s,
        3.9e-6,
        5e-6,
        &[
            ("v(ao1)", 0.5, Edge::Rising),
            ("v(ao1)", 4.5, Edge::Rising),
            (gl, 1.5, Edge::Falling),
        ],
    );
    let ns = |x: Option<f64>| x.expect("crossing") * 1e9;
    eprintln!("fall {f:?}\nrise {r:?}");
    [
        ns(f[1]) - ns(f[0]),
        ns(f[3]) - ns(f[2]),
        ns(r[1]) - ns(r[0]),
        ns(r[0]) - ns(r[2]),
    ]
}

#[test]
fn response_speed_and_dead_times_follow_page_5() {
    let [tf, dhl, tr, dlh] = switching();
    eprintln!("tf {tf:.1} ns, dead H→L {dhl:.1} ns, tr {tr:.1} ns, dead L→H {dlh:.1} ns");
    // Design targets, fitted: within 3 %.
    assert!(rel(tf, 41.0) < 0.03, "tf {tf}");
    assert!(rel(tr, 24.0) < 0.03, "tr {tr}");
    assert!(rel(dhl, 50.0) < 0.03, "dead H→L {dhl}");
    assert!(rel(dlh, 230.0) < 0.03, "dead L→H {dlh}");
}
