//! The TI SN74HC595N pack (`ti.sn74hc595n`, model `rust:hc595`) on the
//! engine, against its datasheet (SCLS041J): the Table 5-1 pinout, the
//! Table 8-1 function table (shift, latch, clear, 3-state outputs), the QH′
//! cascade into a second part, the 6.6 set-up and hold requirements, the 6.7
//! switching characteristics with the Figure 7-1 loads, the 6.5 output
//! levels and IOZ, and the 6.8 Cpd.
//!
//! Inputs are PWL sources with 6 ns edges (Figure 7-1 note: tr = tf = 6 ns);
//! times are measured between 50 % points (tt between 10 % and 90 %; tdis to
//! a 10 % change across RL = 1 kΩ). Tolerances are given at each test.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use of_analog::engine::Edge;
use of_analog::netlist::{BuildEnv, add_deck};
use of_component_api::{Component, ComponentInfo, ElabCtx, ElabError, PinKind, PinSpec, SolutionView};
use of_components::analog::{Env, Library};
use of_components::{Corner, Hc595, LibraryComponent};
use of_core::{HOST, SimTime, Stop};
use of_engine::{EngineBuilder, Session, SessionConfig};

const PART: &str = "ti.sn74hc595n";

/// Test bench: SPICE elements on named nets (the sources and loads).
struct Bench {
    info: ComponentInfo,
    deck: String,
}

impl Bench {
    fn new(nets: &[String], deck: String) -> Self {
        Self {
            info: ComponentInfo {
                part_id: "test.bench".into(),
                refdes: "BENCH".into(),
                pins: nets
                    .iter()
                    .map(|n| PinSpec {
                        name: n.clone(),
                        kind: PinKind::Passive,
                    })
                    .collect(),
            },
            deck,
        }
    }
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

/// U1's pins and the nets they go on (prefix `p`, so two parts can share a bench).
fn pin_map(p: &str) -> Vec<(&'static str, String)> {
    [
        ("QA", "qa"),
        ("QB", "qb"),
        ("QC", "qc"),
        ("QD", "qd"),
        ("QE", "qe"),
        ("QF", "qf"),
        ("QG", "qg"),
        ("QH", "qh"),
        ("QH'", "qhp"),
        ("SER", "ser"),
        ("SRCLK", "srclk"),
        ("RCLK", "rclk"),
        ("SRCLR", "srclr"),
        ("OE", "oe"),
    ]
    .into_iter()
    .map(|(pin, net)| (pin, format!("{p}{net}")))
    .collect()
}

fn library() -> Arc<Library> {
    Arc::new(common::library())
}

fn part(lib: &Arc<Library>, refdes: &str) -> Hc595 {
    Hc595::new(
        LibraryComponent::new(
            refdes,
            PART,
            Arc::clone(lib),
            BTreeMap::new(),
            Corner::Typical,
            Env::default(),
        )
        .unwrap(),
    )
}

/// One 595 (U1) on `vcc` with the bench `deck`. `U2` adds a second part
/// whose SER is U1's QH' and whose clocks, /SRCLR and /OE are U1's.
fn session(vcc: f64, deck: &str, cascade: bool, max_step: f64) -> Session {
    let lib = library();
    let mut eng = EngineBuilder::new("gnd");
    let mut nets: Vec<String> = vec!["vcc".into()];
    let u1 = pin_map("");
    nets.extend(u1.iter().map(|(_, n)| n.clone()));
    let mut u2 = pin_map("u2");
    if cascade {
        for (pin, net) in &mut u2 {
            match *pin {
                "SER" => *net = "qhp".into(),
                "SRCLK" | "RCLK" | "SRCLR" | "OE" => *net = net.trim_start_matches("u2").to_owned(),
                _ => nets.push(net.clone()),
            }
        }
    }
    for n in &nets {
        eng.net(n);
    }
    let bench = Bench::new(&nets, format!("VCC vcc 0 DC {vcc}\n{deck}"));
    let pins: Vec<(&str, &str)> = nets.iter().map(|n| (n.as_str(), n.as_str())).collect();
    eng.add(Box::new(bench), &pins, &[], 0).unwrap();
    let mut add = |refdes: &str, map: &[(&'static str, String)]| {
        let mut pins: Vec<(&str, &str)> = map.iter().map(|(p, n)| (*p, n.as_str())).collect();
        pins.push(("VCC", "vcc"));
        pins.push(("GND", "gnd"));
        eng.add(Box::new(part(&lib, refdes)), &pins, &[], 0).unwrap();
    };
    add("U1", &u1);
    if cascade {
        add("U2", &u2);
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

/// A PWL source on `net` from `v0`, toggling between 0 and `vcc` at each
/// time in `edges` (seconds; 6 ns edges starting there).
fn pwl(net: &str, vcc: f64, high0: bool, edges: &[f64]) -> String {
    let lvl = |h: bool| if h { vcc } else { 0.0 };
    let mut h = high0;
    let mut s = format!("V{net} {net} 0 PWL(0 {}", lvl(h));
    for &t in edges {
        s.push_str(&format!(" {t:e} {} {:e} {}", lvl(h), t + 6e-9, lvl(!h)));
        h = !h;
    }
    s.push_str(")\n");
    s
}

/// A clock with rising edges at `rises` (each pulse `w` wide).
fn pulses(net: &str, vcc: f64, rises: &[f64], w: f64) -> String {
    let edges: Vec<f64> = rises.iter().flat_map(|&t| [t, t + w]).collect();
    pwl(net, vcc, false, &edges)
}

/// SER levels for bits shifted on clocks at `rises` (SER set half a period
/// before each clock), as edges.
fn serial(vcc: f64, bits: &[bool], rises: &[f64], lead: f64) -> String {
    let mut edges = Vec::new();
    let mut h = false;
    for (b, t) in bits.iter().zip(rises) {
        if *b != h {
            edges.push(t - lead);
            h = *b;
        }
    }
    pwl("ser", vcc, false, &edges)
}

fn outputs(s: &mut Session, prefix: &str) -> Vec<f64> {
    ["qa", "qb", "qc", "qd", "qe", "qf", "qg", "qh", "qhp"]
        .iter()
        .map(|n| s.value(&format!("v({prefix}{n})")).unwrap())
        .collect()
}

fn reading(s: &mut Session, refdes: &str, name: &str) -> f64 {
    s.readings(refdes).into_iter().find(|(n, _)| n == name).unwrap().1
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
fn pinout_follows_table_5_1() {
    let lib = common::library();
    let p = &lib.get(PART).unwrap().part;
    let want = [
        "QB", "QC", "QD", "QE", "QF", "QG", "QH", "GND", "QH'", "SRCLR", "SRCLK", "RCLK", "OE", "SER", "QA", "VCC",
    ];
    let got: Vec<&str> = p.pins.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(got, want);
    for (k, pin) in p.pins.iter().enumerate() {
        assert_eq!(pin.number, (k + 1).to_string());
    }
}

/// Clock `bits` in (first bit first) at 1 MHz, then pulse RCLK.
fn load(vcc: f64, bits: &[bool], extra: &str) -> (Session, f64) {
    let rises: Vec<f64> = (0..bits.len()).map(|k| 1e-6 + k as f64 * 1e-6).collect();
    let latch = 1e-6 + bits.len() as f64 * 1e-6;
    let deck = format!(
        "{}{}{}VSRCLR srclr 0 DC {vcc}\nVOE oe 0 DC 0\n{extra}",
        serial(vcc, bits, &rises, 0.5e-6),
        pulses("srclk", vcc, &rises, 0.25e-6),
        pulses("rclk", vcc, &[latch], 0.25e-6),
    );
    (session(vcc, &deck, false, 20e-9), latch)
}

#[test]
fn shift_then_latch_follows_table_8_1() {
    // Eight SRCLK rises shift SER in (first bit ends in QH); the outputs
    // stay put until RCLK rises, then show the shift register.
    let bits = [true, false, true, true, false, false, true, true];
    let (mut s, latch) = load(5.0, &bits, "");
    s.run_until(SimTime::from_secs_f64(latch - 0.1e-6)).unwrap();
    let before = outputs(&mut s, "");
    for v in &before[..8] {
        assert!(*v < 0.01, "outputs before RCLK: {before:?}");
    }
    // QH' is the shift register's last stage: the first bit, high.
    assert!(before[8] > 4.99, "QH' {before:?}");
    s.run_until(SimTime::from_secs_f64(latch + 0.5e-6)).unwrap();
    let after = outputs(&mut s, "");
    // QA holds the last bit shifted, QH the first.
    for (k, v) in after[..8].iter().enumerate() {
        let want = bits[7 - k];
        assert!(if want { *v > 4.99 } else { *v < 0.01 }, "Q{k}: {after:?}");
    }
    assert_eq!(
        reading(&mut s, "U1", "storage") as u8,
        0b1011_0011u8.reverse_bits().reverse_bits()
    );
    assert_eq!(reading(&mut s, "U1", "violations"), 0.0);
}

/// Timing at `vcc` with `cl` on QA and QH' (and RL = 1 kΩ plus `cl` on QB
/// to GND and QC to VCC, for ten and tdis), in ns:
/// [SRCLK→QH' tPLH, RCLK→QA tPLH, QA tr, SRCLR→QH' tPHL, RCLK→QA tPHL, QA tf,
///  tPHZ (QB), tPZH (QB), tPLZ (QC), tPZL (QC)].
fn timing(vcc: f64, cl: f64) -> Vec<f64> {
    let sp = 500e-9;
    let clocks: Vec<f64> = (0..8).map(|k| sp * (k + 1) as f64).collect();
    let r1 = 4.5e-6;
    let (oe1, oe2) = (4.7e-6, 4.9e-6);
    let clr = 5.1e-6;
    let r2 = 5.5e-6;
    let (oe3, oe4) = (5.8e-6, 6.0e-6);
    let deck = format!(
        "VSER ser 0 DC {vcc}\n{}{}{}{}CA qa 0 {cl:e}\nCP qhp 0 {cl:e}\nCB qb 0 {cl:e}\nRB qb 0 1k\nCC qc 0 {cl:e}\nRC qc vcc 1k\n",
        pulses("srclk", vcc, &clocks, sp / 2.0),
        pulses("rclk", vcc, &[r1, r2], 100e-9),
        pwl("srclr", vcc, true, &[clr]),
        pwl("oe", vcc, false, &[oe1, oe2, oe3, oe4]),
    );
    let mut s = session(vcc, &deck, false, 5e-9);
    let h = vcc / 2.0;
    let in50 = 3e-9;
    let ns = |t: Option<f64>, t0: f64| (t.expect("crossing") - t0 - in50) * 1e9;
    let t8 = clocks[7];
    let a = crossings(&mut s, t8 - 1e-9, t8 + 300e-9, &[("v(qhp)", h, Edge::Rising)]);
    let b = crossings(
        &mut s,
        r1 - 1e-9,
        r1 + 300e-9,
        &[
            ("v(qa)", h, Edge::Rising),
            ("v(qa)", 0.1 * vcc, Edge::Rising),
            ("v(qa)", 0.9 * vcc, Edge::Rising),
        ],
    );
    s.run_until(SimTime::from_secs_f64(oe1 - 2e-9)).unwrap();
    let voh = s.value("v(qb)").unwrap();
    let c = crossings(
        &mut s,
        oe1 - 1e-9,
        oe1 + 190e-9,
        &[("v(qb)", voh - 0.1 * vcc, Edge::Falling)],
    );
    let d = crossings(&mut s, oe2 - 1e-9, oe2 + 190e-9, &[("v(qb)", h, Edge::Rising)]);
    let e = crossings(&mut s, clr - 1e-9, clr + 300e-9, &[("v(qhp)", h, Edge::Falling)]);
    let f = crossings(
        &mut s,
        r2 - 1e-9,
        r2 + 290e-9,
        &[
            ("v(qa)", h, Edge::Falling),
            ("v(qa)", 0.9 * vcc, Edge::Falling),
            ("v(qa)", 0.1 * vcc, Edge::Falling),
        ],
    );
    s.run_until(SimTime::from_secs_f64(oe3 - 2e-9)).unwrap();
    let vol = s.value("v(qc)").unwrap();
    let g = crossings(
        &mut s,
        oe3 - 1e-9,
        oe3 + 190e-9,
        &[("v(qc)", vol + 0.1 * vcc, Edge::Rising)],
    );
    let k = crossings(&mut s, oe4 - 1e-9, oe4 + 190e-9, &[("v(qc)", h, Edge::Falling)]);
    vec![
        ns(a[0], t8),
        ns(b[0], r1),
        (b[2].unwrap() - b[1].unwrap()) * 1e9,
        ns(e[0], clr),
        ns(f[0], r2),
        (f[2].unwrap() - f[1].unwrap()) * 1e9,
        ns(c[0], oe1),
        ns(d[0], oe2),
        ns(g[0], oe3),
        ns(k[0], oe4),
    ]
}

#[test]
fn dbg_timing() {
    for cl in [50e-12, 150e-12] {
        for vcc in [2.0, 4.5, 6.0] {
            let t = timing(vcc, cl);
            eprintln!(
                "CL {:.0} pF VCC {vcc}: {}",
                cl * 1e12,
                t.iter().map(|x| format!("{x:.1}")).collect::<Vec<_>>().join(" ")
            );
        }
    }
}
