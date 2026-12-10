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

use slabvolt_analog::engine::Edge;
use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_component_api::{Component, ComponentInfo, ElabCtx, ElabError, PinKind, PinSpec, SolutionView};
use slabvolt_components::analog::{Env, Library};
use slabvolt_components::{Corner, LibraryComponent, Tb6612};
use slabvolt_core::{HOST, SimTime, Stop};
use slabvolt_engine::{EngineBuilder, Session, SessionConfig};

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
        let deck =
            slabvolt_netlist::spice::parse_str(&format!("bench\n{}\n.end\n", self.deck)).map_err(ElabError::msg)?;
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
    session_with(deck, motor.then(BTreeMap::new), max_step, SimTime::from_ns(100))
}

/// As [`session`], with the FA-130's parameters overridden by `motor`
/// (`None`: no motor) and a kernel `quantum`.
fn session_with(deck: &str, motor: Option<BTreeMap<String, f64>>, max_step: f64, quantum: SimTime) -> Session {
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
    if let Some(params) = motor {
        let m1 = LibraryComponent::new(
            "M1",
            "mabuchi.fa-130ra-2270",
            Arc::clone(&lib),
            params,
            Corner::Typical,
            Env::default(),
        )
        .unwrap();
        eng.add(Box::new(m1), &[("+", "ao1"), ("-", "ao2")], &[], 0).unwrap();
    }
    eng.elaborate()
        .unwrap()
        .into_session(SessionConfig {
            quantum,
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

/// One page 4 row: (IN1, IN2, PWM, STBY), the outputs, the mode code.
type Row = ((bool, bool, bool, bool), (Out, Out), f64);

#[test]
fn h_sw_control_function_follows_page_4() {
    // Each output has 100 kΩ to VM and 100 kΩ to GND, so an off output sits
    // at VM/2; A and B take the same row.
    use Out::{H, L, Z};
    let rows: [Row; 9] = [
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

/// The pack's switch: the drop across one on switch at `i` amps (level-1
/// triode, kp 1.185, vg − vto 3.5 V).
fn v_switch(i: f64) -> f64 {
    let (kp, vov) = (1.185, 3.5);
    // kp·v·(vov − v/2) = i
    vov - (vov * vov - 2.0 * i / kp).sqrt()
}

/// The drop across a lower switch carrying `i` amps from source to drain
/// (the gate drive stays at 5 V above PGND, so vg − vto grows by the drop
/// `v`): kp·v·(3.5 + v/2) = i.
fn v_switch_reverse(i: f64) -> f64 {
    let (kp, vov) = (1.185, 3.5);
    -vov + (vov * vov + 2.0 * i / kp).sqrt()
}

/// The FA-130 pack's constants (ke, r, vb, tc, j).
const FA130: (f64, f64, f64, f64, f64) = (1.275e-3, 0.60751, 0.16349, 2.55e-4, J_LIGHT);

/// The armature inertia the engine test overrides the pack with (kg·m²):
/// the pack's 1.3e-7 gives a 90 ms settle in this circuit, which would
/// need seconds of simulated time per mode.
const J_LIGHT: f64 = 3e-8;

/// Steady no-load speed (rad/s) of the FA-130 across an H-bridge at `vm`.
fn steady_speed(vm: f64) -> f64 {
    let (ke, r, vb, tc, _) = FA130;
    let i = tc / ke;
    (vm - 2.0 * v_switch(i) - vb - r * i) / ke
}

/// Speed after `dt` seconds of short brake from `w0` (both lower switches
/// on): the back EMF drives the current through both switches while it
/// exceeds the brush drop; friction acts throughout.
fn braked(w0: f64, dt: f64) -> f64 {
    let (ke, r, vb, tc, j) = FA130;
    let mut w = w0;
    let n = 20_000;
    let h = dt / n as f64;
    for _ in 0..n {
        let e = ke * w - vb;
        // Solve e = r·i + 2·v_switch(i) by bisection.
        let i = if e <= 0.0 {
            0.0
        } else {
            let (mut lo, mut hi) = (0.0, e / r);
            for _ in 0..60 {
                let m = 0.5 * (lo + hi);
                if r * m + 2.0 * v_switch(m) > e { hi = m } else { lo = m }
            }
            lo
        };
        w -= h * (tc + ke * i) / j;
    }
    w
}

#[test]
fn drives_the_fa_130_through_every_mode() {
    // VM = 3 V, Vcc = 3.3 V, the motor from AO1 (+) to AO2 (−): CW from
    // 0 to 150 ms, CCW to 300 ms, short brake to 350 ms, CW again to
    // 500 ms, then standby (coasting).
    let vcc = 3.3;
    let pwl = |net: &str, pts: &[(f64, bool)]| {
        let mut s = format!("V{net} {net} 0 PWL(0 {}", if pts[0].1 { vcc } else { 0.0 });
        let mut h = pts[0].1;
        for &(t, lvl) in &pts[1..] {
            if lvl != h {
                s.push_str(&format!(
                    " {t:e} {} {:e} {}",
                    if h { vcc } else { 0.0 },
                    t + 10e-9,
                    if lvl { vcc } else { 0.0 }
                ));
                h = lvl;
            }
        }
        s.push_str(")\n");
        s
    };
    let deck = format!(
        "{}{}{}VPWMA pwma 0 DC {vcc}\n{}VBIN1 bin1 0 DC 0\nVBIN2 bin2 0 DC 0\nVPWMB pwmb 0 DC 0\n",
        supplies(vcc, 3.0),
        pwl("ain1", &[(0.0, true), (0.15, false), (0.3, true)]),
        pwl("ain2", &[(0.0, false), (0.15, true), (0.3, true), (0.35, false)]),
        pwl("stby", &[(0.0, true), (0.5, false)]),
    );
    // Motor mechanical times are tens of milliseconds; a 50 µs kernel
    // quantum (the session default) is plenty. The 100 ns quantum the
    // timing benches use would take this 510 ms sweep tens of minutes.
    let mut s = session_with(
        &deck,
        Some(BTreeMap::from([("j".to_owned(), J_LIGHT)])),
        2e-4,
        SimTime::from_us(50),
    );
    let w = |s: &mut Session| s.value("w(m1)").unwrap();
    let mode = |s: &mut Session| s.readings("U1")[0].1;
    let w_cw = steady_speed(3.0);

    // CW: within 1 % of the pack arithmetic (2·Vsat at 0.2 A, the motor's
    // own r, vb and tc), positive.
    s.run_until(SimTime::from_ms(145)).unwrap();
    let got = w(&mut s);
    eprintln!("CW {got:.1} rad/s, expected {w_cw:.1}");
    assert!(rel(got, w_cw) < 0.01, "CW {got} vs {w_cw}");
    assert_eq!(mode(&mut s), 1.0);

    // CCW: the same speed the other way.
    s.run_until(SimTime::from_ms(295)).unwrap();
    let got = w(&mut s);
    eprintln!("CCW {got:.1} rad/s");
    assert!(rel(got, -w_cw) < 0.01, "CCW {got}");
    assert_eq!(mode(&mut s), 2.0);

    // Short brake: 10 ms after the brake, the speed lost is what the
    // short-circuit current through both lower switches and the friction
    // give (within 3 %).
    s.run_until(SimTime::from_ms(300)).unwrap();
    let w0 = w(&mut s);
    s.run_until(SimTime::from_ms(310)).unwrap();
    let got = w(&mut s);
    let want = -braked(-w0, 10e-3);
    eprintln!("brake {w0:.1} -> {got:.1} rad/s, expected {want:.1}");
    assert!(rel(w0 - got, w0 - want) < 0.03, "brake {got} vs {want}");
    assert_eq!(mode(&mut s), 3.0);
    let brake_loss = (w0 - got).abs();

    // Standby: the outputs off, the motor coasts on its friction alone
    // (tc / j over 10 ms), far slower to stop than the short brake.
    s.run_until(SimTime::from_ms(495)).unwrap();
    let w0 = w(&mut s);
    assert!(rel(w0, w_cw) < 0.01, "CW again {w0}");
    s.run_until(SimTime::from_ms(510)).unwrap();
    let got = w(&mut s);
    let (_, _, _, tc, j) = FA130;
    let want = w0 - tc / j * 10e-3;
    eprintln!("coast {w0:.1} -> {got:.1} rad/s, expected {want:.1}");
    assert!(rel(w0 - got, w0 - want) < 0.03, "coast {got} vs {want}");
    assert_eq!(mode(&mut s), 4.0);
    assert!(brake_loss > 3.0 * (w0 - got), "brake {brake_loss} coast {}", w0 - got);
    // Standby draws nothing from Vcc.
    assert!(i(&mut s, "vcc").abs() < 1e-6);
}

#[test]
fn the_lower_body_diode_carries_the_motor_through_the_dead_time() {
    const T_US: u32 = 200;
    // CW at VM = 3 V, PWMA falls at 50 µs (AO1 H → L): while both AO1
    // switches are off, the winding's current comes up through the lower
    // regenerative diode, so AO1 sits at −VF(i) (the pack's diode: within
    // 30 mV) until the lower switch turns on, then at −Vsat.
    let deck = format!(
        "{}VAIN1 ain1 0 DC 3\nVAIN2 ain2 0 DC 0\nVPWMA pwma 0 PWL(0 3 {T_US}u 3 {T_US}.00001u 0)\n\
         VBIN1 bin1 0 DC 0\nVBIN2 bin2 0 DC 0\nVPWMB pwmb 0 DC 0\nVSTBY stby 0 DC 3\n",
        supplies(3.0, 3.0)
    );
    let mut s = session(&deck, true, 2e-9);
    s.run_until(SimTime::from_secs_f64(T_US as f64 * 1e-6)).unwrap();
    let im = s.value("i(m1)").unwrap();
    // Upper gate below vto about 76 ns after the edge, lower above it at
    // about 126 ns: sample in between.
    s.run_until(SimTime::from_secs_f64(T_US as f64 * 1e-6 + 110e-9))
        .unwrap();
    let vd = -s.value("v(ao1)").unwrap();
    let vf = 0.025_852 * (im / 1.73e-12).ln() + 0.3 * im;
    eprintln!("motor {im:.3} A, AO1 at {:.3} V in the dead time, VF {vf:.3}", -vd);
    assert!(im > 0.1, "{im}");
    assert!((vd - vf).abs() < 0.03, "{vd} vs {vf}");
    s.run_until(SimTime::from_secs_f64(T_US as f64 * 1e-6 + 1e-6)).unwrap();
    let vl = -s.value("v(ao1)").unwrap();
    let im = s.value("i(m1)").unwrap();
    eprintln!("after: AO1 {:.4} V at {im:.3} A", -vl);
    // The current now runs back through the channel, whose gate drive is
    // referred to PGND: the source is AO1, below ground by the drop itself.
    let want = v_switch_reverse(im);
    assert!((vl - want).abs() < 0.01, "{vl} vs {want}");
}
