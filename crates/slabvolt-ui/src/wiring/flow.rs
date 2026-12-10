//! Moving-current wires (COD-13): conventional current in every drawn wire
//! segment, from the solver's pin currents and Kirchhoff's current law.
//!
//! Pure data, like the rest of `wiring`: the GUI overlay (`wire_flow`) draws
//! what this module solves.
//!
//! - [`infer_pin_currents`] fills in the pins of parts that do not report
//!   their own currents (capacitors, the NE555, the regulator) wherever KCL
//!   pins them down: a net with one unknown pin, or a part with one.
//! - [`net_segments`] splits a net's route into straight segments and solves
//!   each one's current from the pin currents at the wire ends. A routed net
//!   is a tree, so cutting a segment leaves two sides and the current through
//!   it is what one side's pins inject; a side holding a pin of unknown
//!   current leaves the segment unknown unless the other side is fully known.
//! - [`dot_speed`] maps |I| onto how fast the dots move (log scale).

use std::collections::{BTreeMap, HashMap};

use super::model::{Net, PinRef, Point, Schematic};

/// The current from a wire into one drawn pin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PinAmps {
    /// Amps into the pin (out of the wire).
    Known(f64),
    /// The part has no current model at this pin (and KCL cannot infer it).
    Unknown,
    /// A schematic-only symbol (a ground flag): no current of its own, but
    /// it joins this piece of wire to the rest of its net, so the piece's
    /// net imbalance can leave through it.
    Idle,
}

/// Lowercase `(refdes, pin)` key.
pub type PinKey = (String, String);

fn key(refdes: &str, pin: &str) -> PinKey {
    (refdes.to_ascii_lowercase(), pin.to_ascii_lowercase())
}

/// Every part's pin currents: `known` (lowercase `(refdes, pin)` to amps into
/// the pin) completed by KCL. `parts` is each part's `(refdes, [(pin, net)])`
/// in pin order; a pin with net `""` is unconnected. Pins that stay unknown
/// are left out of the result.
pub fn infer_pin_currents(
    parts: &[(String, Vec<(String, String)>)],
    known: &BTreeMap<PinKey, f64>,
) -> BTreeMap<PinKey, f64> {
    let mut out = known.clone();
    let mut nets: BTreeMap<String, Vec<PinKey>> = BTreeMap::new();
    let mut by_part: Vec<Vec<PinKey>> = Vec::with_capacity(parts.len());
    for (refdes, pins) in parts {
        let mut keys = Vec::with_capacity(pins.len());
        for (pin, net) in pins {
            let k = key(refdes, pin);
            if net.is_empty() {
                // An unconnected pin carries nothing.
                out.entry(k.clone()).or_insert(0.0);
            } else {
                nets.entry(net.to_ascii_lowercase()).or_default().push(k.clone());
            }
            keys.push(k);
        }
        by_part.push(keys);
    }
    // Each pass solves every group (a net's pins or a part's pins, both sum
    // to zero) with exactly one unknown; stop when a pass solves nothing.
    loop {
        let mut progress = false;
        for group in nets.values().chain(by_part.iter()) {
            let mut unknown = None;
            let mut count = 0;
            let mut sum = 0.0;
            for k in group {
                match out.get(k) {
                    Some(i) => sum += i,
                    None => {
                        count += 1;
                        unknown = Some(k);
                    }
                }
            }
            if count == 1
                && let Some(k) = unknown
            {
                out.insert(k.clone(), -sum);
                progress = true;
            }
        }
        if !progress {
            return out;
        }
    }
}

/// One straight piece of a routed wire with its current.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    /// Start and end, in route order.
    pub a: Point,
    pub b: Point,
    /// Index of the route polyline it belongs to.
    pub poly: usize,
    /// Distance along that polyline to `a` (keeps the dots of one polyline
    /// in step across its corners).
    pub start: f32,
    /// Conventional current from `a` to `b` (A), or `None` when KCL cannot
    /// pin it down.
    pub amps: Option<f64>,
}

impl Segment {
    pub fn len(&self) -> f32 {
        self.a.distance(self.b)
    }
}

/// What [`net_segments`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetFlow {
    pub segments: Vec<Segment>,
    /// Terminals whose current is unknown (their parts have no current model).
    pub unknown: Vec<PinRef>,
    /// Terminals not found on the drawn route (their current cannot be placed).
    pub unplaced: Vec<PinRef>,
}

/// Points closer than this are one vertex (schematic units).
const SNAP: f32 = 1e-3;

fn snap_key(p: Point) -> (i64, i64) {
    ((p.x / SNAP).round() as i64, (p.y / SNAP).round() as i64)
}

fn on_open(p: Point, a: Point, b: Point) -> bool {
    if p.distance(a) <= SNAP || p.distance(b) <= SNAP {
        return false;
    }
    let ab = a.distance(b);
    ab > SNAP && (a.distance(p) + p.distance(b) - ab).abs() <= 1e-3
}

/// Split `net`'s route into straight segments and solve each one's current.
/// `pin_amps` gives each terminal's current (see [`PinAmps`]).
pub fn net_segments(schematic: &Schematic, net: &Net, pin_amps: &dyn Fn(&PinRef) -> PinAmps) -> NetFlow {
    let mut flow = NetFlow::default();
    let Some(route) = &net.route else {
        return flow;
    };
    // Terminal positions.
    let terminals: Vec<(PinRef, Point, PinAmps)> = net
        .terminals
        .iter()
        .filter_map(|t| {
            let pin = schematic.component(&t.component)?.pins.iter().find(|p| p.id == t.pin)?;
            Some((t.clone(), pin.position, pin_amps(t)))
        })
        .collect();
    // Every vertex of the net (polyline corners, T-junction ends, pins) that
    // lies inside another segment splits it.
    let mut cuts: Vec<Point> = route.polylines.iter().flatten().copied().collect();
    cuts.extend(terminals.iter().map(|(_, p, _)| *p));

    let mut index: HashMap<(i64, i64), usize> = HashMap::new();
    let mut verts: Vec<Point> = Vec::new();
    let mut vid = |p: Point, verts: &mut Vec<Point>| -> usize {
        *index.entry(snap_key(p)).or_insert_with(|| {
            verts.push(p);
            verts.len() - 1
        })
    };
    // (segment, from vertex, to vertex)
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for (pi, poly) in route.polylines.iter().enumerate() {
        let mut start = 0.0f32;
        for w in poly.windows(2) {
            let (a, b) = (w[0], w[1]);
            let mut inner: Vec<Point> = cuts.iter().copied().filter(|&p| on_open(p, a, b)).collect();
            inner.sort_by(|x, y| a.distance(*x).total_cmp(&a.distance(*y)));
            inner.dedup_by(|x, y| x.distance(*y) <= SNAP);
            let mut prev = a;
            for p in inner.into_iter().chain(std::iter::once(b)) {
                if prev.distance(p) > SNAP {
                    let (u, v) = (vid(prev, &mut verts), vid(p, &mut verts));
                    flow.segments.push(Segment {
                        a: prev,
                        b: p,
                        poly: pi,
                        start,
                        amps: None,
                    });
                    edges.push((u, v));
                    start += prev.distance(p);
                }
                prev = p;
            }
        }
    }
    let n = verts.len();
    // Current the parts push into the wire at each vertex, and whether a
    // vertex holds a pin of unknown current.
    let mut inject = vec![0.0f64; n];
    let mut unknown = vec![false; n];
    let mut has_pin = vec![false; n];
    // A vertex holding only a schematic symbol (a ground flag): a net
    // connection, where current can leave this piece of wire for another.
    let mut flag = vec![false; n];
    for (t, p, amps) in &terminals {
        let Some(&v) = index.get(&snap_key(*p)) else {
            if *amps != PinAmps::Idle && *amps != PinAmps::Known(0.0) {
                flow.unplaced.push(t.clone());
            }
            continue;
        };
        has_pin[v] = true;
        match amps {
            PinAmps::Known(i) => inject[v] -= i,
            PinAmps::Unknown => {
                unknown[v] = true;
                flow.unknown.push(t.clone());
            }
            PinAmps::Idle => flag[v] = true,
        }
    }
    if !flow.unplaced.is_empty() {
        // A current we cannot place makes every segment's value a guess.
        return flow;
    }
    let mut adj: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    for (e, &(u, v)) in edges.iter().enumerate() {
        adj[u].push((v, e));
        adj[v].push((u, e));
    }

    let mut seen = vec![false; n];
    for root0 in 0..n {
        if seen[root0] {
            continue;
        }
        // The connected piece of wire holding root0.
        let mut piece = vec![root0];
        seen[root0] = true;
        let mut i = 0;
        while i < piece.len() {
            let v = piece[i];
            for &(w, _) in &adj[v] {
                if !seen[w] {
                    seen[w] = true;
                    piece.push(w);
                }
            }
            i += 1;
        }
        let total: f64 = piece.iter().map(|&v| inject[v]).sum();
        let scale = piece.iter().map(|&v| inject[v].abs()).fold(0.0, f64::max);
        let mut unk: Vec<bool> = piece.iter().map(|&v| unknown[v]).collect();
        if !unk.iter().any(|&u| u) && total.abs() > 1e-9 + 1e-6 * scale {
            // The net's current leaves this piece for another piece of the
            // same net: by a net symbol (a ground flag) or a labelled stub,
            // both ends of a wire. One such end is where it goes; with
            // several (or none) the split between them is not known.
            let ends: Vec<usize> = (0..piece.len())
                .filter(|&k| adj[piece[k]].len() == 1 && (!has_pin[piece[k]] || flag[piece[k]]))
                .collect();
            if ends.len() == 1 {
                unk[ends[0]] = true;
            } else {
                unk.iter_mut().for_each(|u| *u = true);
            }
        }
        let unknown_count = unk.iter().filter(|&&u| u).count();
        // Root at an unknown vertex when there is one, so a single unknown
        // still solves every segment.
        let root = unk.iter().position(|&u| u).map_or(root0, |i| piece[i]);
        let local: HashMap<usize, usize> = piece.iter().enumerate().map(|(i, &v)| (v, i)).collect();
        // BFS spanning tree from the root.
        let mut order = vec![root];
        let mut parent: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut in_tree = vec![false; piece.len()];
        in_tree[local[&root]] = true;
        let mut k = 0;
        while k < order.len() {
            let v = order[k];
            for &(w, e) in &adj[v] {
                if !in_tree[local[&w]] {
                    in_tree[local[&w]] = true;
                    parent.insert(w, (v, e));
                    order.push(w);
                }
            }
            k += 1;
        }
        // Subtree sums, leaves first.
        let mut sum: HashMap<usize, f64> = piece.iter().map(|&v| (v, inject[v])).collect();
        let mut unk_below: HashMap<usize, usize> = piece.iter().map(|&v| (v, usize::from(unk[local[&v]]))).collect();
        for &v in order.iter().rev() {
            if let Some(&(p, _)) = parent.get(&v) {
                let (s, u) = (sum[&v], unk_below[&v]);
                *sum.get_mut(&p).expect("parent in piece") += s;
                *unk_below.get_mut(&p).expect("parent in piece") += u;
            }
        }
        let has_loop = piece.iter().map(|&v| adj[v].len()).sum::<usize>() / 2 >= piece.len();
        for &v in &order {
            let Some(&(_, e)) = parent.get(&v) else { continue };
            if has_loop {
                // Wires in parallel: the split between them is not defined.
                continue;
            }
            // Current from v toward its parent.
            let toward_parent = if unk_below[&v] == 0 {
                Some(sum[&v])
            } else if unknown_count == unk_below[&v] {
                // Every unknown is below: the rest of the piece is known.
                Some(-(total - sum[&v]))
            } else {
                None
            };
            let (u, _) = edges[e];
            flow.segments[e].amps = toward_parent.map(|i| if u == v { i } else { -i });
        }
    }
    flow
}

/// Below this |I| (A) the dots stand still (leakage of an off pad, say).
pub const DOT_MIN_AMPS: f64 = 1e-6;
/// Dot speed at [`DOT_MIN_AMPS`] and at 1 A and above (schematic units/s).
pub const DOT_SLOWEST: f32 = 6.0;
pub const DOT_FASTEST: f32 = 90.0;

/// How fast the dots of a wire carrying `amps` move (schematic units per
/// second, never negative): 0 below [`DOT_MIN_AMPS`], then log-scaled from
/// [`DOT_SLOWEST`] at 1 µA to [`DOT_FASTEST`] at 1 A.
pub fn dot_speed(amps: f64) -> f32 {
    let a = amps.abs();
    if !a.is_finite() || a < DOT_MIN_AMPS {
        return 0.0;
    }
    let decades = ((a / DOT_MIN_AMPS).log10() / 6.0).clamp(0.0, 1.0) as f32;
    DOT_SLOWEST + (DOT_FASTEST - DOT_SLOWEST) * decades
}

/// Engineering text for a current: `3.96 mA`, `12.0 µA`, `1.250 A`.
pub fn format_amps(amps: f64) -> String {
    let a = amps.abs();
    if a >= 1.0 {
        format!("{amps:.3} A")
    } else if a >= 1e-3 {
        format!("{:.2} mA", amps * 1e3)
    } else if a >= 1e-6 {
        format!("{:.1} \u{00b5}A", amps * 1e6)
    } else {
        format!("{:.0} nA", amps * 1e9)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiring::model::{Component, Direction, NetKind, Pin, Rect, Route};
    use crate::wiring::{blink_board, dimmer_board};

    fn parts(list: &[(&str, &[(&str, &str)])]) -> Vec<(String, Vec<(String, String)>)> {
        list.iter()
            .map(|(r, pins)| {
                (
                    (*r).to_owned(),
                    pins.iter().map(|(p, n)| ((*p).to_owned(), (*n).to_owned())).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn kcl_fills_a_capacitor_and_a_chip_pin() {
        // PSU + -> R1 -> C1 -> gnd, with C1 unmodelled: the net between R1
        // and C1 has one unknown pin, then C1's other pin follows.
        let p = parts(&[
            ("PSU", &[("+", "vcc"), ("-", "gnd")]),
            ("R1", &[("1", "vcc"), ("2", "mid")]),
            ("C1", &[("1", "mid"), ("2", "gnd")]),
        ]);
        let mut known = BTreeMap::new();
        known.insert(key("PSU", "+"), -1e-3);
        known.insert(key("PSU", "-"), 1e-3);
        known.insert(key("R1", "1"), 1e-3);
        known.insert(key("R1", "2"), -1e-3);
        let all = infer_pin_currents(&p, &known);
        assert_eq!(all.get(&key("C1", "1")), Some(&1e-3));
        assert_eq!(all.get(&key("C1", "2")), Some(&-1e-3));
    }

    #[test]
    fn kcl_leaves_underdetermined_pins_unknown() {
        // Two unmodelled parts on one net: no single answer.
        let p = parts(&[
            ("R1", &[("1", "a"), ("2", "b")]),
            ("C1", &[("1", "b"), ("2", "gnd")]),
            ("U1", &[("THR", "b"), ("GND", "gnd")]),
        ]);
        let mut known = BTreeMap::new();
        known.insert(key("R1", "1"), 1e-3);
        known.insert(key("R1", "2"), -1e-3);
        let all = infer_pin_currents(&p, &known);
        assert!(!all.contains_key(&key("C1", "1")));
        assert!(!all.contains_key(&key("U1", "thr")));
    }

    /// Currents into each blink pin with the LED lit: GPIO8 high drives
    /// 3.96 mA through R1 and D1 to ground; U1 draws 23 mA quiescent from
    /// VDD; the PSU sources the sum.
    fn blink_lit(t: &PinRef) -> PinAmps {
        let led = 3.96e-3;
        let iq = 23e-3;
        match (t.component.as_str(), t.pin.as_str()) {
            ("u1", "gpio8") => PinAmps::Known(-led),
            ("r1", "1") => PinAmps::Known(led),
            ("r1", "2") => PinAmps::Known(-led),
            ("d1", "A") => PinAmps::Known(led),
            ("d1", "K") => PinAmps::Known(-led),
            ("u1", "vdd") => PinAmps::Known(iq + led),
            ("u1", "gnd") => PinAmps::Known(-iq),
            ("psu", "plus") => PinAmps::Known(-(iq + led)),
            ("psu", "minus") => PinAmps::Known(iq + led),
            _ => PinAmps::Idle,
        }
    }

    fn pin_at(board: &Schematic, c: &str, p: &str) -> Point {
        board
            .component(c)
            .and_then(|c| c.pins.iter().find(|x| x.id == p))
            .map(|p| p.position)
            .unwrap_or_else(|| panic!("{c}.{p}"))
    }

    /// The segment touching `p`, with its current flowing away from `p`.
    fn away_from(flow: &NetFlow, p: Point) -> f64 {
        let s = flow
            .segments
            .iter()
            .find(|s| s.a.distance(p) <= 1e-3 || s.b.distance(p) <= 1e-3)
            .expect("segment at the pin");
        let i = s.amps.expect("solved");
        if s.a.distance(p) <= 1e-3 { i } else { -i }
    }

    #[test]
    fn blink_led_loop_currents_match_the_pins() {
        let board = blink_board();
        for id in ["gpio8", "led_a", "vdd", "gnd"] {
            let net = board.net(id).expect(id);
            let flow = net_segments(&board, net, &blink_lit);
            assert!(!flow.segments.is_empty(), "{id}");
            assert!(flow.unknown.is_empty() && flow.unplaced.is_empty(), "{id}: {flow:?}");
            for s in &flow.segments {
                assert!(s.amps.is_some(), "{id}: unsolved segment {s:?}");
            }
        }
        // GPIO8 out to R1: 3.96 mA leaves the pad along the wire.
        let gpio = net_segments(&board, board.net("gpio8").unwrap(), &blink_lit);
        assert!((away_from(&gpio, pin_at(&board, "u1", "gpio8")) - 3.96e-3).abs() < 1e-12);
        assert!((away_from(&gpio, pin_at(&board, "r1", "1")) + 3.96e-3).abs() < 1e-12);
        // Every segment of a two-pin net carries the same current.
        let led = net_segments(&board, board.net("led_a").unwrap(), &blink_lit);
        assert!((away_from(&led, pin_at(&board, "r1", "2")) - 3.96e-3).abs() < 1e-12);
        // VDD: the PSU's 26.96 mA reaches U1's 3V3 pin.
        let vdd = net_segments(&board, board.net("vdd").unwrap(), &blink_lit);
        assert!((away_from(&vdd, pin_at(&board, "psu", "plus")) - 26.96e-3).abs() < 1e-12);
        assert!((away_from(&vdd, pin_at(&board, "u1", "vdd")) + 26.96e-3).abs() < 1e-12);
        // GND: the cathode's 3.96 mA and U1's 23 mA join and return to PSU −.
        let gnd = net_segments(&board, board.net("gnd").unwrap(), &blink_lit);
        assert!((away_from(&gnd, pin_at(&board, "d1", "K")) - 3.96e-3).abs() < 1e-12);
        assert!((away_from(&gnd, pin_at(&board, "u1", "gnd")) - 23e-3).abs() < 1e-12);
        assert!((away_from(&gnd, pin_at(&board, "psu", "minus")) + 26.96e-3).abs() < 1e-12);
    }

    #[test]
    fn kcl_holds_at_every_vertex() {
        // Sum of segment currents leaving each junction plus what the pins
        // take there is zero, on every net of the blink board.
        let board = blink_board();
        for net in &board.nets {
            let flow = net_segments(&board, net, &blink_lit);
            let mut points: Vec<Point> = flow.segments.iter().flat_map(|s| [s.a, s.b]).collect();
            points.dedup();
            for p in points {
                let mut out = 0.0;
                for s in &flow.segments {
                    let i = s.amps.unwrap();
                    if s.a.distance(p) <= 1e-3 {
                        out += i;
                    }
                    if s.b.distance(p) <= 1e-3 {
                        out -= i;
                    }
                }
                for t in &net.terminals {
                    if pin_at(&board, &t.component, &t.pin).distance(p) <= 1e-3
                        && let PinAmps::Known(i) = blink_lit(t)
                    {
                        out += i;
                    }
                }
                assert!(out.abs() < 1e-12, "{}: KCL off by {out} at {p:?}", net.id);
            }
        }
    }

    /// A divider drawn by hand: VCC feeds R1 (pin a) and, through a T, a
    /// voltmeter-less tap (pin t, idle); R1 to R2 through `mid`; R2 to ground.
    fn divider() -> (Schematic, Net) {
        let pin = |id: &str, x: f32, y: f32| Pin {
            id: id.into(),
            name: id.into(),
            position: Point::new(x, y),
            direction: Direction::North,
            net: Some("mid".into()),
            routed: true,
        };
        let comp = |id: &str, pins: Vec<Pin>| Component {
            id: id.into(),
            reference: id.to_uppercase(),
            body: Rect::from_min_max(Point::new(0.0, 0.0), Point::new(1.0, 1.0)),
            pins,
        };
        let s = Schematic {
            components: vec![
                comp("r1", vec![pin("2", 0.0, 0.0)]),
                comp("r2", vec![pin("1", 40.0, 0.0)]),
                comp("adc", vec![pin("in", 20.0, 20.0)]),
            ],
            ..Schematic::default()
        };
        let net = Net {
            id: "mid".into(),
            name: "MID".into(),
            kind: NetKind::Signal,
            terminals: vec![PinRef::new("r1", "2"), PinRef::new("r2", "1"), PinRef::new("adc", "in")],
            waypoints: Vec::new(),
            route: Some(Route {
                // The tap ends on the trunk's interior (a T-junction).
                polylines: vec![
                    vec![Point::new(0.0, 0.0), Point::new(40.0, 0.0)],
                    vec![Point::new(20.0, 20.0), Point::new(20.0, 0.0)],
                ],
                junctions: vec![Point::new(20.0, 0.0)],
                hops: Vec::new(),
            }),
        };
        (s, net)
    }

    #[test]
    fn divider_tap_splits_the_trunk_and_carries_the_adc_current() {
        // 1 mA down the divider; the ADC input takes 1 µA.
        let (s, net) = divider();
        let amps = |t: &PinRef| match (t.component.as_str(), t.pin.as_str()) {
            ("r1", "2") => PinAmps::Known(-1e-3),
            ("r2", "1") => PinAmps::Known(1e-3 - 1e-6),
            ("adc", "in") => PinAmps::Known(1e-6),
            _ => PinAmps::Idle,
        };
        let flow = net_segments(&s, &net, &amps);
        assert_eq!(flow.segments.len(), 3, "{flow:?}");
        let left = &flow.segments[0];
        let right = &flow.segments[1];
        let tap = &flow.segments[2];
        assert_eq!((left.a, left.b), (Point::new(0.0, 0.0), Point::new(20.0, 0.0)));
        assert!((left.amps.unwrap() - 1e-3).abs() < 1e-15);
        assert!((right.amps.unwrap() - (1e-3 - 1e-6)).abs() < 1e-15);
        // The tap runs from the ADC to the trunk: the µA flows against it.
        assert!((tap.amps.unwrap() + 1e-6).abs() < 1e-15);
        assert_eq!(right.start, 20.0, "distance along the trunk");
    }

    #[test]
    fn one_unknown_pin_is_solved_and_two_are_not() {
        let (s, net) = divider();
        let one = |t: &PinRef| match (t.component.as_str(), t.pin.as_str()) {
            ("r1", "2") => PinAmps::Known(-1e-3),
            ("r2", "1") => PinAmps::Known(1e-3),
            _ => PinAmps::Unknown,
        };
        let flow = net_segments(&s, &net, &one);
        assert_eq!(flow.unknown, vec![PinRef::new("adc", "in")]);
        assert!(flow.segments.iter().all(|s| s.amps.is_some()), "{flow:?}");
        assert!(flow.segments[2].amps.unwrap().abs() < 1e-15);

        let two = |t: &PinRef| match (t.component.as_str(), t.pin.as_str()) {
            ("r1", "2") => PinAmps::Known(-1e-3),
            _ => PinAmps::Unknown,
        };
        let flow = net_segments(&s, &net, &two);
        // R1's side of the trunk is still known; the rest is not.
        assert!((flow.segments[0].amps.unwrap() - 1e-3).abs() < 1e-15);
        assert!(flow.segments[1].amps.is_none());
        assert!(flow.segments[2].amps.is_none());
    }

    #[test]
    fn every_demo_net_splits_into_segments() {
        for board in [blink_board(), dimmer_board()] {
            for net in &board.nets {
                let flow = net_segments(&board, net, &|_| PinAmps::Known(0.0));
                let drawn: f32 = net
                    .route
                    .iter()
                    .flat_map(|r| r.polylines.iter())
                    .flat_map(|p| p.windows(2))
                    .map(|w| w[0].distance(w[1]))
                    .sum();
                let split: f32 = flow.segments.iter().map(Segment::len).sum();
                assert!((drawn - split).abs() < 1e-3, "{}: {drawn} vs {split}", net.id);
                assert!(flow.segments.iter().all(|s| s.amps == Some(0.0)), "{}", net.id);
            }
        }
    }

    #[test]
    fn dot_speed_is_log_scaled_and_bounded() {
        assert_eq!(dot_speed(0.0), 0.0);
        assert_eq!(dot_speed(5e-7), 0.0, "below 1 µA the dots stand still");
        assert_eq!(dot_speed(f64::NAN), 0.0);
        assert_eq!(dot_speed(1e-6), DOT_SLOWEST);
        assert_eq!(dot_speed(1.0), DOT_FASTEST);
        assert_eq!(dot_speed(20.0), DOT_FASTEST);
        assert_eq!(dot_speed(-3.96e-3), dot_speed(3.96e-3), "direction is not speed");
        // Each decade adds the same step.
        let step = |a: f64| dot_speed(a * 10.0) - dot_speed(a);
        assert!((step(1e-5) - step(1e-3)).abs() < 1e-3);
        assert!(dot_speed(3.96e-3) > dot_speed(1e-3) && dot_speed(3.96e-3) < dot_speed(1e-2));
    }

    #[test]
    fn amps_read_in_engineering_units() {
        assert_eq!(format_amps(3.96e-3), "3.96 mA");
        assert_eq!(format_amps(-26.96e-3), "-26.96 mA");
        assert_eq!(format_amps(1.2e-5), "12.0 \u{00b5}A");
        assert_eq!(format_amps(3e-9), "3 nA");
        assert_eq!(format_amps(1.25), "1.250 A");
    }
}
