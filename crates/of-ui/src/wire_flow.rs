//! Moving-current wires on the schematic (COD-13), off by default.
//!
//! When the header's "Current flow" box is ticked, every drawn wire is
//! tinted by its net voltage (dim at 0 V, bright at the highest net
//! voltage) and carries dots that move with the conventional current, at a
//! speed log-scaled to |I| ([`wiring::dot_speed`]). Hovering a wire shows
//! its voltage and current. The values come from the snapshot being drawn,
//! so a pinned (time-travel) view shows that instant and its dots stand
//! still; so do a paused run's.
//!
//! Each segment's current is solved by KCL from the parts' pin currents
//! ([`wiring::net_segments`]); parts without a current model are inferred
//! where KCL allows ([`wiring::infer_pin_currents`]) and otherwise named as
//! unknown in the hover text and legend, never drawn as 0 A.
//!
//! While running, the tint and the dot speed follow a short running average
//! (`SMOOTH_S`), as the eye sees a PWM-driven wire; the hover text gives the
//! instant values too.

use std::collections::{BTreeMap, HashMap};

use egui::{Color32, FontId, Id, Painter, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use of_circuit::CircuitFile;

use crate::kind::DemoKind;
use crate::live::Snapshot;
use crate::theme::WIRE_FLOW;
use crate::wiring::{self, PinAmps, PinRef, Point, Schematic};

/// Time constant of the running average while the simulation runs (s).
const SMOOTH_S: f64 = 0.15;
/// Pointer distance that counts as hovering a wire (screen points).
const HOVER_PX: f32 = 6.0;

/// The electrical state the overlay draws: one snapshot's net voltages and
/// pin currents, keyed the way the schematic names them.
pub(crate) struct Overlay {
    time: f64,
    /// Pinned or paused: no averaging, no motion.
    frozen: bool,
    /// The voltage drawn at full brightness (the highest net voltage, 1 V at least).
    rail: f64,
    /// Lowercase net name to volts.
    volts: HashMap<String, f64>,
    /// Schematic `(component id, pin id)` to its part's refdes and current.
    pins: HashMap<(String, String), (String, PinAmps)>,
    /// Parts whose pin currents are neither modelled nor inferred.
    unmodelled: Vec<String>,
}

impl Overlay {
    /// The overlay for `kind` drawing `snap`; `pinned` when the view is a
    /// time-travel snapshot. `None` only when the demo's file does not
    /// parse (the schematic then shows that error itself).
    pub(crate) fn new(kind: DemoKind, snap: &Snapshot, pinned: bool) -> Option<Self> {
        let file = crate::session_sim::parsed(kind).ok()?;
        Some(Self::from_file(file, snap, pinned || !snap.playing))
    }

    pub(crate) fn from_file(file: &CircuitFile, snap: &Snapshot, frozen: bool) -> Self {
        let parts: Vec<(String, Vec<(String, String)>)> =
            snap.layout.iter().map(|p| (p.refdes.clone(), p.pins.clone())).collect();
        let mut known = BTreeMap::new();
        for (refdes, currents) in &snap.circuit.pin_currents {
            let Some(part) = snap.layout.iter().find(|p| &p.refdes == refdes) else {
                continue;
            };
            for ((pin, _), i) in part.pins.iter().zip(currents) {
                if i.is_finite() {
                    known.insert((refdes.to_ascii_lowercase(), pin.to_ascii_lowercase()), *i);
                }
            }
        }
        let all = wiring::infer_pin_currents(&parts, &known);
        let mut pins = HashMap::new();
        let mut unmodelled = Vec::new();
        for c in &file.components {
            let Some(s) = &c.schematic else { continue };
            let refdes = c.reference().to_owned();
            let id = s.id.clone().unwrap_or_else(|| refdes.to_lowercase());
            for sp in &s.pins {
                let pin = sp.pin.get_ref();
                let pid = sp.id.clone().unwrap_or_else(|| pin.clone());
                let amps = all
                    .get(&(refdes.to_ascii_lowercase(), pin.to_ascii_lowercase()))
                    .map_or(PinAmps::Unknown, |i| PinAmps::Known(*i));
                if amps == PinAmps::Unknown && !snap.layout.is_empty() && !unmodelled.contains(&refdes) {
                    unmodelled.push(refdes.clone());
                }
                pins.insert((id.clone(), pid), (refdes.clone(), amps));
            }
        }
        for y in &file.symbols {
            let id = y.id.clone().unwrap_or_else(|| y.reference().to_lowercase());
            for sp in &y.pins {
                let pid = sp.id.clone().unwrap_or_else(|| sp.pin.get_ref().clone());
                pins.insert((id.clone(), pid), (y.reference().to_owned(), PinAmps::Idle));
            }
        }
        let mut volts: HashMap<String, f64> = snap
            .circuit
            .nodes
            .iter()
            .filter(|(_, v)| v.is_finite())
            .map(|(n, v)| (n.to_ascii_lowercase(), *v))
            .collect();
        if !volts.is_empty() {
            // The reference net is not an unknown of the solver: 0 V.
            volts
                .entry(file.circuit.ground.get_ref().to_ascii_lowercase())
                .or_insert(0.0);
        }
        let rail = volts.values().fold(1.0f64, |m, v| m.max(v.abs()));
        unmodelled.sort();
        Self {
            time: snap.time,
            frozen,
            rail,
            volts,
            pins,
            unmodelled,
        }
    }

    fn pin(&self, t: &PinRef) -> PinAmps {
        self.pins
            .get(&(t.component.clone(), t.pin.clone()))
            .map_or(PinAmps::Unknown, |(_, a)| *a)
    }

    fn refdes(&self, t: &PinRef) -> String {
        self.pins
            .get(&(t.component.clone(), t.pin.clone()))
            .map_or_else(|| t.component.clone(), |(r, _)| r.clone())
    }

    fn net_volts(&self, net: &str) -> Option<f64> {
        self.volts.get(&net.to_ascii_lowercase()).copied()
    }
}

/// Wire colour for `volts` on a `rail`: dim at 0 V, bright at the rail.
pub(crate) fn wire_color(volts: f64, rail: f64) -> Color32 {
    let t = if rail > 0.0 {
        (volts.abs() / rail).clamp(0.0, 1.0)
    } else {
        0.0
    } as f32;
    let (a, b) = (WIRE_FLOW.cold, WIRE_FLOW.hot);
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Volts for the legend and hover text.
fn format_volts(v: f64) -> String {
    format!("{v:.3} V")
}

/// Averaged values and dot phases between frames, per schematic.
#[derive(Clone, Default)]
struct Anim {
    volts: HashMap<String, f64>,
    /// `(net, segment)` to (averaged amps, dot phase along its polyline).
    segs: HashMap<(String, usize), (f64, f32)>,
}

/// A wire under the pointer candidate.
struct HoverWire {
    a: Pos2,
    b: Pos2,
    net: String,
    volts: Option<f64>,
    volts_avg: Option<f64>,
    amps: Option<f64>,
    amps_avg: Option<f64>,
    unknown: Vec<String>,
}

fn point_on(path: &[Point], frac: f32) -> Point {
    let total: f32 = path.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut left = frac.clamp(0.0, 1.0) * total;
    for w in path.windows(2) {
        let d = w[0].distance(w[1]);
        if left <= d && d > 0.0 {
            let k = left / d;
            return Point::new(w[0].x + (w[1].x - w[0].x) * k, w[0].y + (w[1].y - w[0].y) * k);
        }
        left -= d;
    }
    path.last().copied().unwrap_or(Point::new(0.0, 0.0))
}

fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> (f32, Pos2) {
    let ab = b - a;
    let len2 = ab.length_sq();
    let t = if len2 > 0.0 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let q = a + ab * t;
    (p.distance(q), q)
}

/// Draw the overlay for `board` on `painter` (screen points), after the
/// schematic's own drawing and before its meter layer. `to_screen` maps a
/// schematic point onto the screen; `canvas` names the drawing (it keys
/// the dots' state). Draws nothing when `overlay` is `None`.
pub(crate) fn paint(
    ui: &Ui,
    painter: &Painter,
    canvas: &str,
    board: &Schematic,
    overlay: Option<&Overlay>,
    to_screen: impl Fn(Point) -> Pos2,
) {
    let Some(o) = overlay else { return };
    let scale = (to_screen(Point::new(1.0, 0.0)).x - to_screen(Point::new(0.0, 0.0)).x)
        .abs()
        .max(0.05);
    let dt = if o.frozen {
        0.0
    } else {
        f64::from(ui.input(|i| i.stable_dt)).clamp(0.0, 0.1)
    };
    // Pinned or paused: show the instant itself.
    let alpha = if o.frozen { 1.0 } else { 1.0 - (-dt / SMOOTH_S).exp() };
    let ease = |prev: Option<f64>, now: f64| prev.map_or(now, |p| p + (now - p) * alpha);
    let id = Id::NULL.with(("wire-flow", canvas));
    let anim: Anim = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
    let mut next = Anim::default();
    let mut hover = Vec::new();
    let spacing = WIRE_FLOW.dot_spacing;

    for net in &board.nets {
        let Some(route) = &net.route else { continue };
        let volts = o.net_volts(&net.id);
        let shown_v = volts.map(|v| ease(anim.volts.get(&net.id).copied(), v));
        if let Some(v) = shown_v {
            next.volts.insert(net.id.clone(), v);
        }
        let color = shown_v.map(|v| wire_color(v, o.rail));
        let flow = wiring::net_segments(board, net, &|t| o.pin(t));
        let mut unknown: Vec<String> = flow.unknown.iter().chain(&flow.unplaced).map(|t| o.refdes(t)).collect();
        unknown.sort();
        unknown.dedup();
        for (k, seg) in flow.segments.iter().enumerate() {
            let path: Vec<Point> = wiring::poly_with_hops(&[seg.a, seg.b], &route.hops)
                .into_iter()
                .flatten()
                .fold(Vec::new(), |mut acc, p| {
                    if acc.last().is_none_or(|q: &Point| q.distance(p) > 1e-4) {
                        acc.push(p);
                    }
                    acc
                });
            if let Some(c) = color {
                painter.add(egui::Shape::line(
                    path.iter().map(|p| to_screen(*p)).collect(),
                    Stroke::new(WIRE_FLOW.width * scale, c),
                ));
            }
            let key = (net.id.clone(), k);
            let shown_i = seg.amps.map(|i| ease(anim.segs.get(&key).map(|s| s.0), i));
            if let Some(i) = shown_i {
                let phase = anim.segs.get(&key).map_or(0.0, |s| s.1);
                let speed = wiring::dot_speed(i) * if i < 0.0 { -1.0 } else { 1.0 };
                let phase = (phase + speed * dt as f32).rem_euclid(spacing);
                next.segs.insert(key, (i, phase));
                let len = seg.len();
                if speed != 0.0 && len > 0.0 {
                    let mut d = (phase - seg.start).rem_euclid(spacing);
                    while d <= len {
                        let p = to_screen(point_on(&path, d / len));
                        painter.circle_filled(p, (WIRE_FLOW.dot_radius * scale).max(1.5), WIRE_FLOW.dot);
                        d += spacing;
                    }
                }
            }
            hover.push(HoverWire {
                a: to_screen(seg.a),
                b: to_screen(seg.b),
                net: net.name.clone(),
                volts,
                volts_avg: shown_v,
                amps: seg.amps,
                amps_avg: shown_i,
                unknown: unknown.clone(),
            });
        }
        if let Some(c) = color {
            for j in &route.junctions {
                painter.circle_filled(to_screen(*j), 3.0 * scale, c);
            }
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, next));

    // Hover: the wire nearest the pointer, inside the drawing.
    let Some(pointer) = ui.ctx().pointer_hover_pos() else {
        return;
    };
    if !painter.clip_rect().contains(pointer) {
        return;
    }
    let near = hover
        .iter()
        .map(|w| (segment_distance(pointer, w.a, w.b), w))
        .filter(|((d, _), _)| *d <= HOVER_PX)
        .min_by(|a, b| a.0.0.total_cmp(&b.0.0));
    let Some(((_, at), wire)) = near else { return };
    let rect = Rect::from_center_size(at, vec2(2.0 * HOVER_PX, 2.0 * HOVER_PX));
    let text = hover_text(wire, o);
    ui.interact(rect, id.with("hover"), Sense::hover()).on_hover_ui(|ui| {
        ui.label(RichText::new(text).monospace());
    });
}

fn hover_text(w: &HoverWire, o: &Overlay) -> String {
    let mut lines = vec![w.net.clone()];
    match w.volts {
        Some(v) => lines.push(format!("V  {}", format_volts(v))),
        None => lines.push("V  not solved yet".to_owned()),
    }
    match w.amps {
        Some(i) => lines.push(format!(
            "I  {}{}",
            wiring::format_amps(i.abs()),
            if i.abs() < wiring::DOT_MIN_AMPS {
                ""
            } else {
                " (along the dots)"
            }
        )),
        None if w.unknown.is_empty() => lines.push("I  not known (wires in parallel)".to_owned()),
        None => lines.push(format!("I  not known: no current model for {}", w.unknown.join(", "))),
    }
    if !o.frozen {
        let differs = |a: Option<f64>, b: Option<f64>, tol: f64| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() > tol.max(0.02 * a.abs().max(b.abs())),
            _ => false,
        };
        if differs(w.volts, w.volts_avg, 1e-3) || differs(w.amps.map(f64::abs), w.amps_avg.map(f64::abs), 1e-7) {
            let v = w.volts_avg.map_or("-".to_owned(), format_volts);
            let i = w.amps_avg.map_or("-".to_owned(), |i| wiring::format_amps(i.abs()));
            lines.push(format!("avg {v}, {i} (what the tint and dots show)"));
        }
    }
    lines.push(format!("at t = {:.6} s", o.time));
    lines.join("\n")
}

/// The panel title, and the overlay's legend on the same line when it is
/// on. The legend is painted into the title's line, so turning the overlay
/// on or off moves nothing.
pub(crate) fn title(ui: &mut Ui, overlay: Option<&Overlay>) {
    let title = crate::theme::title(ui, "Schematic");
    let title_plain = title.text().to_string();
    let r = ui.label(title);
    let Some(o) = overlay else { return };
    let painter = ui.painter();
    let font = FontId::monospace(11.0);
    let weak = ui.visuals().weak_text_color();
    let gap = 6.0;
    const BAR: f32 = 48.0;
    let low = painter.layout_no_wrap("0 V".to_owned(), font.clone(), weak);
    let high = painter.layout_no_wrap(format!("{:.2} V", o.rail), font.clone(), weak);
    let cur = painter.layout_no_wrap("current".to_owned(), font, weak);
    let dot_w = 2.0 * WIRE_FLOW.dot_radius + 2.0;
    let width = low.size().x + BAR + high.size().x + 14.0 + dot_w + cur.size().x + 4.0 * gap;
    let right = ui.max_rect().right();
    let left = right - width;
    // The title's own text (in a justified column the label's rect spans
    // the whole row). Too narrow for the legend beside it: leave it out
    // (the hover text on the wires still explains them).
    let title_w = painter
        .layout_no_wrap(title_plain, egui::TextStyle::Body.resolve(ui.style()), weak)
        .size()
        .x;
    if left < r.rect.left() + title_w + 12.0 {
        return;
    }
    let y = r.rect.center().y;
    let mut x = left;
    let put = |x: &mut f32, g: std::sync::Arc<egui::Galley>| {
        let h = g.size().y;
        let w = g.size().x;
        painter.galley(pos2(*x, y - h * 0.5), g, weak);
        *x += w + gap;
    };
    put(&mut x, low);
    let steps = 12;
    for k in 0..steps {
        let t0 = k as f32 / steps as f32;
        let t1 = (k + 1) as f32 / steps as f32;
        let seg = Rect::from_min_max(pos2(x + BAR * t0, y - 2.0), pos2(x + BAR * t1, y + 2.0));
        painter.rect_filled(seg, 0.0, wire_color(f64::from(t0 + t1) * 0.5 * o.rail, o.rail));
    }
    x += BAR + gap;
    put(&mut x, high);
    x += 14.0 - gap;
    painter.circle_filled(pos2(x + dot_w * 0.5, y), WIRE_FLOW.dot_radius + 0.5, WIRE_FLOW.dot);
    x += dot_w + gap;
    put(&mut x, cur);
    let mut hint = format!(
        "Wire colour: net voltage, 0 V to {:.2} V.\nDots: conventional current, faster for more (log scale); still below 1 \u{00b5}A.\nHover a wire for its V and I.",
        o.rail
    );
    if !o.unmodelled.is_empty() {
        hint.push_str(&format!(
            "\nNo current model yet for {}: their wires show current only where KCL fixes it.",
            o.unmodelled.join(", ")
        ));
    }
    let legend = Rect::from_min_max(pos2(left, r.rect.top()), pos2(right, r.rect.bottom()));
    ui.interact(legend, Id::NULL.with("wire-flow-legend"), Sense::hover())
        .on_hover_text(hint);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{CircuitState, Snapshot};
    use crate::session_sim::{SessionSim, StartOptions};

    /// A running blink snapshot with the LED lit.
    fn blink_snapshot() -> Snapshot {
        let mut sim = SessionSim::start(DemoKind::Blink, StartOptions::default()).expect("blink needs no ROM");
        sim.advance(125e-6).unwrap();
        let mut snap = Snapshot::empty(DemoKind::Blink, crate::session_sim::file_supply(DemoKind::Blink));
        snap.time = sim.time();
        snap.playing = true;
        snap.layout = sim.layout();
        snap.circuit = sim.circuit_state(&snap.layout);
        snap
    }

    fn overlay(snap: &Snapshot, frozen: bool) -> Overlay {
        Overlay::from_file(crate::session_sim::parsed(DemoKind::Blink).unwrap(), snap, frozen)
    }

    #[test]
    fn colour_runs_from_dim_to_bright() {
        assert_eq!(wire_color(0.0, 3.3), WIRE_FLOW.cold);
        assert_eq!(wire_color(3.3, 3.3), WIRE_FLOW.hot);
        assert_eq!(wire_color(5.0, 3.3), WIRE_FLOW.hot, "clamped at the rail");
        assert_eq!(wire_color(-3.3, 3.3), WIRE_FLOW.hot, "magnitude");
    }

    #[test]
    fn blink_overlay_reads_the_real_circuit() {
        let snap = blink_snapshot();
        let o = overlay(&snap, false);
        assert!(
            o.unmodelled.is_empty(),
            "every blink part models its currents: {:?}",
            o.unmodelled
        );
        assert!((o.rail - 3.3).abs() < 0.05, "rail {}", o.rail);
        assert_eq!(o.net_volts("gnd"), Some(0.0));
        let board = crate::boards::board(DemoKind::Blink, None);
        // The LED loop: 3.96 mA (the R1 drop over 330 ohm) on GPIO8 and led_a.
        let led = match o.pin(&PinRef::new("r1", "1")) {
            PinAmps::Known(i) => i,
            other => panic!("R1.1 {other:?}"),
        };
        assert!((3.0e-3..4.5e-3).contains(&led), "{led} A");
        for id in ["gpio8", "led_a", "vdd", "gnd"] {
            let flow = wiring::net_segments(&board, board.net(id).unwrap(), &|t| o.pin(t));
            assert!(flow.unknown.is_empty() && flow.unplaced.is_empty(), "{id}: {flow:?}");
            assert!(flow.segments.iter().all(|s| s.amps.is_some()), "{id}");
            if id == "gpio8" || id == "led_a" {
                for s in &flow.segments {
                    assert!((s.amps.unwrap().abs() - led).abs() < 1e-9, "{id}: {s:?}");
                }
            }
        }
    }

    #[test]
    fn the_555_overlay_names_the_parts_without_a_current_model() {
        let kind = DemoKind::Ne555Astable;
        let Ok(mut sim) = SessionSim::start(kind, StartOptions::default()) else {
            return;
        };
        sim.advance(1e-3).unwrap();
        let mut snap = Snapshot::empty(kind, crate::session_sim::file_supply(kind));
        snap.layout = sim.layout();
        snap.circuit = sim.circuit_state(&snap.layout);
        let o = Overlay::from_file(crate::session_sim::parsed(kind).unwrap(), &snap, true);
        assert!(o.unmodelled.contains(&"C1".to_owned()), "{:?}", o.unmodelled);
        // The LED branch is still solved: R3 and D1 model their currents.
        assert!(matches!(o.pin(&PinRef::new("d1", "A")), PinAmps::Known(_)));
    }

    /// The shapes one frame of `kind`'s schematic paints, at `time` (s).
    fn frame(ctx: &egui::Context, kind: DemoKind, snap: &Snapshot, wires: Option<&Overlay>, time: f64) -> String {
        use crate::meters_ui::MeterView;
        let view = MeterView {
            arm: None,
            pending_a: None,
            meters: &[],
            readings: &[],
            bench: Default::default(),
            wires,
        };
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(980.0, 1200.0))),
            time: Some(time),
            predicted_dt: 1.0 / 60.0,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let _ = crate::demo::schematic(ui, kind, 0.0, 1.0, kind.has_pot().then_some(0.5), snap, &view);
            });
        });
        out.textures_delta.clear();
        format!("{:?}", out.shapes)
    }

    /// Off, every demo paints exactly what it painted before COD-13: the
    /// solved state in the snapshot changes nothing; on, the wires change.
    #[test]
    fn off_draws_the_classic_frame_on_every_demo() {
        let lit = blink_snapshot();
        for &kind in crate::kind::PICKER.iter() {
            let supply = crate::session_sim::file_supply(kind);
            let empty = Snapshot::empty(kind, supply);
            let mut solved = Snapshot::empty(kind, supply);
            solved.layout = lit.layout.clone();
            solved.circuit = lit.circuit.clone();
            let file = crate::session_sim::parsed(kind).unwrap();
            // Every net at 1 V, so every drawn wire gets a tint.
            solved.circuit.nodes = file.nets.iter().map(|n| (n.name().to_owned(), 1.0)).collect();
            let ctx = egui::Context::default();
            // Two frames each: the first measures the drawing, the second fits it.
            let mut classic = String::new();
            let mut off = String::new();
            for t in [0.0, 0.1] {
                classic = frame(&ctx, kind, &empty, None, t);
            }
            for t in [0.2, 0.3] {
                off = frame(&ctx, kind, &solved, None, t);
            }
            assert_eq!(classic, off, "{kind:?}: the overlay drew while off");
            let o = Overlay::from_file(file, &solved, true);
            let on = frame(&ctx, kind, &solved, Some(&o), 0.4);
            assert_ne!(classic, on, "{kind:?}: the overlay drew nothing while on");
        }
    }

    /// Live, the dots move from frame to frame; pinned (or paused), the
    /// same snapshot draws the same frame however much time passes.
    #[test]
    fn pinned_dots_stand_still_and_live_ones_move() {
        let snap = blink_snapshot();
        let ctx = egui::Context::default();
        let pinned = overlay(&snap, true);
        let mut frames = Vec::new();
        for k in 0..4 {
            frames.push(frame(&ctx, DemoKind::Blink, &snap, Some(&pinned), f64::from(k) * 0.1));
        }
        assert_eq!(frames[2], frames[3], "pinned dots moved");
        let live = overlay(&snap, false);
        let a = frame(&ctx, DemoKind::Blink, &snap, Some(&live), 0.5);
        let b = frame(&ctx, DemoKind::Blink, &snap, Some(&live), 0.6);
        assert_ne!(a, b, "live dots stood still");
    }

    /// The legend shows beside the title in the two-column page (whose
    /// columns are justified, so the title's rect spans the row) and
    /// leaves the row's height alone.
    #[test]
    fn the_legend_draws_in_a_justified_column_without_moving_anything() {
        let snap = blink_snapshot();
        let o = overlay(&snap, true);
        let ctx = egui::Context::default();
        let run = |wires: Option<&Overlay>| {
            let mut below = 0.0;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.columns(2, |cols| {
                            title(&mut cols[0], wires);
                            below = cols[0].cursor().top();
                        });
                    });
                },
            );
            out.textures_delta.clear();
            let text = format!("{:?}", out.shapes);
            (below, text)
        };
        let (off_y, off) = run(None);
        let (on_y, on) = run(Some(&o));
        assert_eq!(off_y, on_y, "the legend moved the layout");
        assert!(!off.contains("current"), "legend drawn while off");
        assert!(on.contains("current") && on.contains("3.30 V"), "no legend while on");
    }

    #[test]
    fn an_empty_snapshot_solves_nothing() {
        let snap = Snapshot::empty(DemoKind::Blink, crate::session_sim::file_supply(DemoKind::Blink));
        let o = overlay(&snap, false);
        assert!(o.volts.is_empty());
        assert_eq!(o.pin(&PinRef::new("r1", "1")), PinAmps::Unknown);
        assert!(o.unmodelled.is_empty(), "nothing to blame while booting");
        let _ = CircuitState::default();
    }
}
