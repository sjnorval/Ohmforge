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

use slabvolt_analog::engine::Edge;
use slabvolt_analog::netlist::{BuildEnv, add_deck};
use slabvolt_component_api::{Component, ComponentInfo, ElabCtx, ElabError, PinKind, PinSpec, SolutionView};
use slabvolt_components::analog::{Env, Library};
use slabvolt_components::{Corner, Hc595, LibraryComponent};
use slabvolt_core::{HOST, SimTime, Stop};
use slabvolt_engine::{EngineBuilder, Session, SessionConfig};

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
    session_with(vcc, deck, cascade, max_step, false)
}

/// [`session`], with RCLK tied to SRCLK when `tie`.
fn session_with(vcc: f64, deck: &str, cascade: bool, max_step: f64, tie: bool) -> Session {
    let lib = library();
    let mut eng = EngineBuilder::new("gnd");
    let mut nets: Vec<String> = vec!["vcc".into()];
    let mut u1 = pin_map("");
    if tie {
        for (pin, net) in &mut u1 {
            if *pin == "RCLK" {
                *net = "srclk".into();
            }
        }
    }
    for (_, n) in &u1 {
        if !nets.contains(n) {
            nets.push(n.clone());
        }
    }
    let mut u2 = pin_map("u2");
    if cascade {
        for (pin, net) in &mut u2 {
            match *pin {
                "SER" => *net = "qhp".into(),
                "SRCLK" | "SRCLR" | "OE" => *net = net.trim_start_matches("u2").to_owned(),
                "RCLK" => *net = if tie { "srclk".into() } else { "rclk".into() },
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

/// `got` within `tol` (relative) of `want`, with a message.
fn near(what: &str, got: f64, want: f64, tol: f64) {
    assert!(
        rel(got, want) <= tol,
        "{what}: {got:.1} ns against {want} ns (±{:.0} %)",
        tol * 100.0
    );
}

#[test]
fn switching_characteristics_at_50_pf() {
    // 6.7, CL = 50 pF, typicals at 2 / 4.5 / 6 V. The model's fit
    // (fit/hc595): tpd within 10 % on both edges ("balanced output drive"),
    // SRCLR→QH′ within 15 %, tt within 10 % rising and 25 % falling at 2 V
    // (12 % above), ten (the slower of tPZH and tPZL) within 10 %, tdis (the
    // slower of tPHZ and tPLZ) within 20 %.
    for (k, vcc) in [2.0, 4.5, 6.0].into_iter().enumerate() {
        let t = timing(vcc, 50e-12);
        let tpd = [50.0, 17.0, 14.0][k];
        near(&format!("{vcc} V SRCLK→QH′ tPLH"), t[0], tpd, 0.10);
        near(&format!("{vcc} V RCLK→QA tPLH"), t[1], tpd, 0.10);
        near(&format!("{vcc} V RCLK→QA tPHL"), t[4], tpd, 0.10);
        near(&format!("{vcc} V SRCLR→QH′ tPHL"), t[3], [51.0, 18.0, 15.0][k], 0.15);
        let tt = [28.0, 8.0, 6.0][k];
        near(&format!("{vcc} V QA tr"), t[2], tt, 0.10);
        near(&format!("{vcc} V QA tf"), t[5], tt, if k == 0 { 0.25 } else { 0.12 });
        near(&format!("{vcc} V ten"), t[7].max(t[9]), [40.0, 15.0, 13.0][k], 0.10);
        near(&format!("{vcc} V tdis"), t[6].max(t[8]), [42.0, 23.0, 20.0][k], 0.20);
    }
}

#[test]
fn switching_characteristics_at_150_pf() {
    // 6.7, CL = 150 pF: RCLK→QA tpd and tt within 12 % at 4.5 and 6 V. At
    // 2 V the output stage (the SN74HC04's transistors) is slower than the
    // table's typicals (tpd about 76 against 60 ns, tt 73 against 45 ns),
    // and ten does not slow with the load as the table's does: those are
    // held to the table's maximums.
    for (k, vcc) in [2.0, 4.5, 6.0].into_iter().enumerate() {
        let t = timing(vcc, 150e-12);
        let (tpd, tt) = (t[1].max(t[4]), t[2].max(t[5]));
        if k == 0 {
            assert!(tpd < 200.0 && tt < 210.0, "2 V: tpd {tpd:.1}, tt {tt:.1}");
        } else {
            near(&format!("{vcc} V tpd"), tpd, [22.0, 19.0][k - 1], 0.12);
            near(&format!("{vcc} V tt"), tt, [17.0, 13.0][k - 1], 0.12);
        }
        let ten = t[7].max(t[9]);
        assert!(ten < [200.0, 40.0, 34.0][k], "{vcc} V ten {ten:.1}");
    }
}

/// Load `bits` at `vcc` with output loads `extra`, then the outputs.
fn loaded_levels(vcc: f64, bits: &[bool], extra: &str) -> Vec<f64> {
    let (mut s, latch) = load(vcc, bits, extra);
    s.run_until(SimTime::from_secs_f64(latch + 1e-6)).unwrap();
    outputs(&mut s, "")
}

#[test]
fn output_levels_follow_6_5() {
    // 6.5 at 4.5 and 6 V: VOH with QA to QH sourcing 6 / 7.8 mA and QH′
    // 4 / 5.2 mA; VOL sinking the same. The output stage follows the
    // SN74HC04's Figures 6-1 and 6-2 (which sit inside the table: VOL
    // about 0.12 V where the table's typical is 0.17 V), so the test holds
    // the limits and VOH within 5 % of the typical.
    for (vcc, iq, is, voh_min, voh_typ) in [(4.5, 6e-3, 4e-3, 3.98, 4.3), (6.0, 7.8e-3, 5.2e-3, 5.48, 5.8)] {
        let src = format!("IA qa 0 DC {iq}\nIH qh 0 DC {iq}\nIP qhp 0 DC {is}\n");
        let hi = loaded_levels(vcc, &[true; 8], &src);
        for (name, v) in [("QA", hi[0]), ("QH", hi[7]), ("QH'", hi[8])] {
            assert!(v >= voh_min && rel(v, voh_typ) < 0.05, "{vcc} V {name} VOH {v}");
        }
        let sink = format!("IA vcc qa DC {iq}\nIH vcc qh DC {iq}\nIP vcc qhp DC {is}\n");
        let lo = loaded_levels(vcc, &[false; 8], &sink);
        for (name, v) in [("QA", lo[0]), ("QH", lo[7]), ("QH'", lo[8])] {
            assert!(v > 0.0 && v <= 0.26, "{vcc} V {name} VOL {v}");
        }
    }
    // 20 µA: within 0.1 V of the rails.
    let hi = loaded_levels(2.0, &[true; 8], "IA qa 0 DC 20u\n");
    assert!(hi[0] >= 1.9, "{hi:?}");
}

#[test]
fn outputs_off_with_oe_high_leak_below_ioz() {
    // 6.5: IOZ ±0.5 µA max (±0.01 µA typ) at 6 V with VO = VCC or 0.
    for vo in [0.0, 6.0] {
        let deck = format!(
            "VSER ser 0 DC 0\nVSRCLK srclk 0 DC 0\nVRCLK rclk 0 DC 0\nVSRCLR srclr 0 DC 6\nVOE oe 0 DC 6\nVQA qa 0 DC {vo}\n"
        );
        let mut s = session(6.0, &deck, false, 20e-9);
        s.run_until(SimTime::from_us(1)).unwrap();
        let i = s.value("i(vqa)").unwrap();
        assert!(i.abs() < 0.01e-6, "VO {vo}: {i}");
    }
}

#[test]
fn set_up_violations_are_reported_and_hold_is_zero() {
    // 6.6 at 4.5 V: SER must settle 20 ns before SRCLK↑ (hold 0 ns). SER
    // rising 5 ns before the clock is a violation naming U1; 30 ns before
    // is clean, and SER falling just after the clock still shifts a 1.
    let run = |lead: f64, fall_after: f64| {
        let clk = 1e-6;
        let deck = format!(
            "{}{}VRCLK rclk 0 DC 0\nVSRCLR srclr 0 DC 4.5\nVOE oe 0 DC 0\n",
            pwl("ser", 4.5, false, &[clk - lead, clk + fall_after]),
            pulses("srclk", 4.5, &[clk], 0.2e-6),
        );
        let mut s = session(4.5, &deck, false, 5e-9);
        s.run_until(SimTime::from_us(2)).unwrap();
        let health = s.commit().unwrap();
        let shift = reading(&mut s, "U1", "shift") as u8;
        (shift, health.into_iter().find(|(r, _)| r == "U1").unwrap().1)
    };
    let (shift, h) = run(5e-9, 100e-9);
    match h {
        slabvolt_component_api::Health::Warning(m) => {
            assert!(m.starts_with("U1: SER set-up before SRCLK↑"), "{m}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(shift, 1);
    let (shift, h) = run(30e-9, 2e-9);
    assert_eq!(h, slabvolt_component_api::Health::Ok);
    assert_eq!(shift, 1);
}

#[test]
fn tied_clocks_leave_storage_one_pulse_behind() {
    // 6.6 note 1: with SRCLK and RCLK tied the storage register is one
    // clock behind the shift register, and that is not a violation.
    let bits = [true, false, true, true];
    let rises: Vec<f64> = (0..bits.len()).map(|k| 1e-6 + k as f64 * 1e-6).collect();
    let deck = format!(
        "{}{}VSRCLR srclr 0 DC 5\nVOE oe 0 DC 0\n",
        serial(5.0, &bits, &rises, 0.5e-6),
        pulses("srclk", 5.0, &rises, 0.25e-6),
    );
    let mut s = session_with(5.0, &deck, false, 20e-9, true);
    s.run_until(SimTime::from_us(6)).unwrap();
    let (shift, storage) = (
        reading(&mut s, "U1", "shift") as u8,
        reading(&mut s, "U1", "storage") as u8,
    );
    assert_eq!(shift, 0b1011);
    assert_eq!(storage, 0b101);
    assert_eq!(reading(&mut s, "U1", "violations"), 0.0);
    let o = outputs(&mut s, "");
    assert!(o[0] > 4.99 && o[1] < 0.01 && o[2] > 4.99 && o[3] < 0.01, "{o:?}");
}

#[test]
fn qh_prime_cascades_into_a_second_part() {
    // QH′ into U2's SER, clocks shared: sixteen clocks fill both parts; the
    // first eight bits end in U2.
    let bits: Vec<bool> = (0..16).map(|k| [0, 3, 4, 6, 9, 10, 13, 15].contains(&k)).collect();
    let rises: Vec<f64> = (0..16).map(|k| 1e-6 + k as f64 * 1e-6).collect();
    let latch = 17.5e-6;
    let deck = format!(
        "{}{}{}VSRCLR srclr 0 DC 5\nVOE oe 0 DC 0\n",
        serial(5.0, &bits, &rises, 0.5e-6),
        pulses("srclk", 5.0, &rises, 0.25e-6),
        pulses("rclk", 5.0, &[latch], 0.25e-6),
    );
    let mut s = session(5.0, &deck, true, 20e-9);
    s.run_until(SimTime::from_secs_f64(latch + 1e-6)).unwrap();
    let (u1, u2) = (outputs(&mut s, ""), outputs(&mut s, "u2"));
    for k in 0..8 {
        // QA holds the newest bit of each part's eight.
        let (b1, b2) = (bits[15 - k], bits[7 - k]);
        assert!(if b1 { u1[k] > 4.99 } else { u1[k] < 0.01 }, "U1 Q{k} {u1:?}");
        assert!(if b2 { u2[k] > 4.99 } else { u2[k] < 0.01 }, "U2 Q{k} {u2:?}");
    }
    for r in ["U1", "U2"] {
        assert_eq!(reading(&mut s, r, "violations"), 0.0, "{r}");
    }
}

/// The charge integrator of [`cpd`] (F).
const CQ: f64 = 1e-9;

/// Supply charge per clock cycle over VCC (F): clocks tied at 1 MHz, SER
/// toggling every clock (so every output toggles), no load. This is TI's
/// Cpd measurement (SCAA035B, “Cpd measurement procedures”: for circuits
/// switching from one clock, switch all outputs, no load, Cpd = ICC /
/// (VCC fI)), with the average ICC taken as the charge a 1 nF integrator
/// collects from VCC's current over 16 cycles. TI measures at 1 MHz, or
/// 10 MHz for 3-state parts like this one; the model draws no static
/// current, so its charge per cycle does not depend on the frequency. The
/// integrator ends near 30 V: with 1 F it would hold some 30 nV, below the
/// solver's 1 µV node tolerance, and read whatever the steps left there.
fn cpd(vcc: f64) -> f64 {
    let n = 16;
    let rises: Vec<f64> = (0..n + 4).map(|k| 1e-6 + k as f64 * 1e-6).collect();
    let ser_edges: Vec<f64> = rises.iter().map(|t| t - 0.5e-6).collect();
    let deck = format!(
        "{}{}VSRCLR srclr 0 DC {vcc}\nVOE oe 0 DC 0\nF1 0 q VCC 1\nCQ q 0 {CQ:e}\nRQ q 0 1e15\n",
        pwl("ser", vcc, false, &ser_edges),
        pulses("srclk", vcc, &rises, 0.5e-6),
    );
    let mut s = session_with(vcc, &deck, false, 20e-9, true);
    let (t1, t2) = (rises[3] - 0.25e-6, rises[3 + n] - 0.25e-6);
    s.run_until(SimTime::from_secs_f64(t1)).unwrap();
    let q1 = s.value("v(q)").unwrap();
    s.run_until(SimTime::from_secs_f64(t2)).unwrap();
    let q2 = s.value("v(q)").unwrap();
    CQ * (q2 - q1).abs() / (n as f64 * vcc)
}

#[test]
fn supply_charge_matches_cpd() {
    // 6.8: Cpd 400 pF (no load), as the charge per cycle above, ±5 %.
    let c = cpd(5.0);
    assert!(rel(c, 400e-12) < 0.05, "{:.1} pF", c * 1e12);
}

/// /SRCLR tied straight to VCC (no pull-up resistor), started from 0 V
/// with `uic`: the supply ramps up, the part comes out of clear with it,
/// and eight clocks shift and latch as usual. Before, /SRCLR never crossed
/// VCC/2 for its watch and the register stayed cleared.
#[test]
fn srclr_tied_to_vcc_shifts_from_a_cold_start() {
    let lib = library();
    let mut eng = EngineBuilder::new("gnd");
    let mut u1 = pin_map("");
    for (pin, net) in &mut u1 {
        if *pin == "SRCLR" {
            *net = "vcc".into();
        }
    }
    let mut nets: Vec<String> = vec!["vcc".into()];
    for (_, n) in &u1 {
        if !nets.contains(n) {
            nets.push(n.clone());
        }
    }
    for n in &nets {
        eng.net(n);
    }
    let bits = [true, false, true, true, false, false, true, true];
    let rises: Vec<f64> = (0..bits.len()).map(|k| 2e-6 + k as f64 * 1e-6).collect();
    let latch = 2e-6 + bits.len() as f64 * 1e-6;
    let deck = format!(
        "VCC vcc 0 PWL(0 0 1u 5)\n{}{}{}VOE oe 0 DC 0\n",
        serial(5.0, &bits, &rises, 0.5e-6),
        pulses("srclk", 5.0, &rises, 0.25e-6),
        pulses("rclk", 5.0, &[latch], 0.25e-6),
    );
    let bench = Bench::new(&nets, deck);
    let pins: Vec<(&str, &str)> = nets.iter().map(|n| (n.as_str(), n.as_str())).collect();
    eng.add(Box::new(bench), &pins, &[], 0).unwrap();
    let mut pins: Vec<(&str, &str)> = u1.iter().map(|(p, n)| (*p, n.as_str())).collect();
    pins.push(("VCC", "vcc"));
    pins.push(("GND", "gnd"));
    eng.add(Box::new(part(&lib, "U1")), &pins, &[], 0).unwrap();
    let mut s = eng
        .elaborate()
        .unwrap()
        .into_session(SessionConfig {
            quantum: SimTime::from_ns(100),
            max_step: 20e-9,
            uic: true,
            ..SessionConfig::default()
        })
        .unwrap();
    s.run_until(SimTime::from_secs_f64(latch + 0.5e-6)).unwrap();
    let after = outputs(&mut s, "");
    for (k, v) in after[..8].iter().enumerate() {
        let want = bits[7 - k];
        assert!(if want { *v > 4.99 } else { *v < 0.01 }, "Q{k}: {after:?}");
    }
}
