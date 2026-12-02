//! Pack format 1: the parts of a `part.toml` that make a part a
//! self-contained pack the core loads without a special case in Rust.
//!
//! A pack carries its pins, parameters and tiered model (the existing
//! `[part]`, `[[pin]]`, `[electrical]` and `[analog]` tables), plus:
//!
//! - `format` (top level, like circuit files): the schema generation. A
//!   newer format is refused with an error that names it.
//! - `[part] api`: the Component API generation the pack was written for,
//!   and `[part] capabilities`: the engine features it needs.
//! - `[part] bom`: `false` for bench equipment that is never bought.
//! - `[symbol]`: the schematic symbol, as data the shared painter in
//!   `of-ui` draws (see [`Symbol`]).
//! - `[[test]]`: pack-local benches with cited expected readings.
//!
//! The design is `docs/design/component-packs.md`.

use serde::Deserialize;

use crate::{PartFile, PartMeta};

/// The newest `part.toml` format this build reads.
pub const FORMAT: u32 = 1;

/// The Component API generation this build provides (RFC 0001).
pub const API: u32 = 1;

/// Every capability a pack may declare.
pub const CAPABILITIES: &[&str] = &[
    // `[analog]` maps onto a primitive device kind.
    "analog.primitive",
    // `[analog] kind = "subckt"`: a SPICE-subset subcircuit file.
    "analog.subckt",
    // A MOSFET device (levels 1 and 3 in of-analog).
    "analog.mosfet",
    // A brushed DC motor: armature circuit plus a shaft speed unknown.
    "analog.motor",
    // A behavioural bipolar half-H driver (of-analog `HalfH`, L293D class).
    "analog.driver",
    // Behavioural CMOS logic gates with analog I/O (of-analog `CmosGate`).
    "analog.logic",
    // An in-tree Rust model (`model = "rust:..."`, no `[analog]`).
    "rust.model",
    // `[symbol]`: a schematic symbol drawn from the pack.
    "symbol.schematic",
    // The model reports terminal currents that sum to zero.
    "currents.terminals",
    // `[[test]]` benches with datasheet values.
    "tests.datasheet",
    // A digital logic kernel (not in this build).
    "digital.logic",
    // Sandboxed WASM behaviour (P6, not in this build).
    "wasm.behaviour",
    // Self-heating and thermal limits (not in this build).
    "thermal",
];

/// The capabilities this build can run.
pub const SUPPORTED_CAPABILITIES: &[&str] = &[
    "analog.primitive",
    "analog.subckt",
    "analog.mosfet",
    "analog.motor",
    "analog.driver",
    "analog.logic",
    "rust.model",
    "symbol.schematic",
    "currents.terminals",
    "tests.datasheet",
];

/// Symbol classes the shared painter knows. The class picks the few things
/// that are behaviour rather than artwork (a box's pin labels, a switch's
/// press target, a pot's wiper, the supply's live readout); the shapes are
/// the artwork.
pub const SYMBOL_CLASSES: &[&str] = &[
    "box",
    "resistor",
    "potentiometer",
    "capacitor",
    "led",
    "diode",
    "photodiode",
    "nmos",
    "pmos",
    "npn",
    "pnp",
    "motor",
    "switch",
    "supply",
];

/// Shape kinds of a [`SymbolShape`].
pub const SHAPE_KINDS: &[&str] = &["line", "segment", "polygon", "circle", "zigzag"];

/// Stroke and fill roles: the painter maps each to the theme.
pub const PAINT_ROLES: &[&str] = &["wire", "lit", "led", "muted", "text"];

/// Conditions a shape may be drawn under.
pub const CONDITIONS: &[&str] = &["lit", "unlit", "closed", "open", "vertical", "horizontal"];

/// How symbol coordinates map onto the placement.
pub const FRAMES: &[&str] = &["body", "body-y", "pins"];

/// The schematic symbol of a pack.
///
/// Shapes are in symbol units in a frame set by the placement: `u` runs
/// along the symbol's axis (from the start end to the far end) and `v` is
/// at right angles to it (`v = (dir.y, -dir.x)`, "up" for an axis to the
/// right). A point is `[u, v]` about the centre of the body, or
/// `[u, v, end]` about the start end (`-1`) or the far end (`1`) of the
/// axis, so leads reach the pins of a stretched body. The frame is the
/// longer side of the body (`body`), always top to bottom (`body-y`) or
/// from the first to the second pin of `axis` (`pins`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Symbol {
    /// Drawing standard, `iec` (the default) or later `ansi`.
    #[serde(default = "iec")]
    pub standard: String,
    /// One of [`SYMBOL_CLASSES`].
    pub class: String,
    /// Text a `box` symbol prints under its reference (for example `NE555`).
    #[serde(default)]
    pub title: Option<String>,
    /// One of [`FRAMES`]; needed when there are shapes.
    #[serde(default)]
    pub frame: Option<String>,
    /// The two pins the `pins` frame runs between.
    #[serde(default)]
    pub axis: Option<[String; 2]>,
    /// Default body `[x0, y0, x1, y1]`; a circuit file may override it.
    pub body: [f32; 4],
    /// Default pin anchors (a `box` takes its pins from the placement).
    #[serde(default, rename = "anchor")]
    pub anchors: Vec<Anchor>,
    /// Artwork, painted in order.
    #[serde(default, rename = "shape")]
    pub shapes: Vec<SymbolShape>,
}

fn iec() -> String {
    "iec".into()
}

/// Where a pin meets the symbol, relative to the body origin.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    /// Pin name or number.
    pub pin: String,
    /// Position `[x, y]`.
    pub at: [f32; 2],
    /// Direction the wire leaves in: `N`, `E`, `S` or `W`.
    pub dir: String,
}

/// A stroke or fill.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Paint {
    /// One of [`PAINT_ROLES`].
    pub role: String,
    /// Stroke width in points (the role's own width when absent).
    #[serde(default)]
    pub width: Option<f32>,
    /// Opacity `a + b * brightness` (`[a, b]`), for light that follows a
    /// simulated value; full opacity when absent.
    #[serde(default)]
    pub alpha: Option<[f32; 2]>,
}

/// One drawing primitive of a [`Symbol`].
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SymbolShape {
    /// One of [`SHAPE_KINDS`]: `line` (open polyline), `segment` (two
    /// points), `polygon` (closed, convex), `circle` (`centre`, `radius`)
    /// or `zigzag` (from the start end to the far end of the axis).
    pub kind: String,
    /// Points, see [`Symbol`].
    #[serde(default, rename = "points")]
    pub raw_points: Vec<Vec<f32>>,
    /// Circle centre, a point like those in `points`.
    #[serde(default)]
    pub centre: Option<Vec<f32>>,
    /// Circle radius.
    #[serde(default)]
    pub radius: Option<f32>,
    /// Zigzag peaks.
    #[serde(default)]
    pub segments: Option<u32>,
    /// Zigzag amplitude.
    #[serde(default)]
    pub amplitude: Option<f32>,
    /// Outline.
    #[serde(default)]
    pub stroke: Option<Paint>,
    /// Outline while the part is lit (an LED conducting), instead of `stroke`.
    #[serde(default)]
    pub lit: Option<Paint>,
    /// Fill.
    #[serde(default)]
    pub fill: Option<Paint>,
    /// One of [`CONDITIONS`]; always drawn when absent.
    #[serde(default)]
    pub when: Option<String>,
    /// A lead to a pin: drawn only where the placement has pin ends.
    #[serde(default)]
    pub lead: bool,
}

/// Which point of the frame a [`SymbolPoint`] is measured from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The start end of the axis.
    Start,
    /// The centre of the body.
    Centre,
    /// The far end of the axis.
    Far,
}

/// A point of a symbol shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SymbolPoint {
    /// Along the axis.
    pub u: f32,
    /// Across the axis.
    pub v: f32,
    /// What it is measured from.
    pub end: End,
}

fn point(raw: &[f32]) -> Option<SymbolPoint> {
    let end = match raw.get(2).copied() {
        None | Some(0.0) => End::Centre,
        Some(-1.0) => End::Start,
        Some(1.0) => End::Far,
        Some(_) => return None,
    };
    match raw {
        [u, v] | [u, v, _] => Some(SymbolPoint { u: *u, v: *v, end }),
        _ => None,
    }
}

impl SymbolShape {
    /// The points (malformed ones, which [`PartFile::check`] reports, are
    /// left out).
    pub fn points(&self) -> Vec<SymbolPoint> {
        self.raw_points.iter().filter_map(|p| point(p)).collect()
    }

    /// The circle centre.
    pub fn centre(&self) -> Option<SymbolPoint> {
        self.centre.as_deref().and_then(point)
    }
}

/// A pack-local test bench.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PackTest {
    /// Name, unique in the pack.
    pub name: String,
    /// `dc` (operating point) or `tran` (transient).
    pub kind: String,
    /// The bench, a `*.circuit.toml` relative to the pack.
    pub circuit: String,
    /// Placement parameters for the part under test.
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, f64>,
    /// The expected reading.
    pub expect: Expect,
    /// Conditions and source.
    #[serde(default)]
    pub note: Option<String>,
}

/// An expected reading with a cited band.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// The signal, for example `i(D1.A)` or `v(out)`.
    pub signal: String,
    /// Minimum.
    #[serde(default)]
    pub min: Option<f64>,
    /// Typical.
    #[serde(default)]
    pub typ: Option<f64>,
    /// Maximum.
    #[serde(default)]
    pub max: Option<f64>,
    /// Relative tolerance about `typ`.
    #[serde(default)]
    pub tol: Option<f64>,
    /// SI unit.
    #[serde(default)]
    pub unit: Option<String>,
}

impl PartMeta {
    /// Whether the part belongs on a bill of materials (`bom`, default true).
    pub fn in_bom(&self) -> bool {
        self.bom.unwrap_or(true)
    }
}

impl PartFile {
    /// Whether the part belongs on a bill of materials.
    pub fn in_bom(&self) -> bool {
        self.part.in_bom()
    }

    /// Declared capabilities this build cannot run (empty when it can run
    /// the whole pack). A circuit that places such a part still opens; the
    /// caller skips the part with a named error.
    pub fn missing_capabilities(&self) -> Vec<&str> {
        self.part
            .capabilities
            .iter()
            .map(String::as_str)
            .filter(|c| !SUPPORTED_CAPABILITIES.contains(c))
            .collect()
    }

    /// Problems that keep the pack out of the official library under
    /// `parts/` ([`PartFile::check`] plus completeness and licence rules);
    /// `dir` is the folder of its `part.toml`. Personal packs only need
    /// [`PartFile::check`].
    pub fn check_official(&self, dir: &std::path::Path) -> Vec<String> {
        let mut out = self.check();
        if self.format != Some(FORMAT) {
            out.push(format!("format must be {FORMAT} (a top-level `format = {FORMAT}`)"));
        }
        if self.part.api.is_none() {
            out.push(format!("[part] api is missing (this build has API {API})"));
        }
        if self.part.capabilities.is_empty() {
            out.push("[part] capabilities is empty".into());
        }
        let missing = self.missing_capabilities();
        if !missing.is_empty() {
            out.push(format!("needs {}, which this build cannot run", missing.join(", ")));
        }
        if self.symbol.is_none() {
            out.push("no [symbol]".into());
        }
        if self.license.data != "CC-BY-SA-4.0" {
            out.push(format!(
                "license.data must be CC-BY-SA-4.0, got '{}'",
                self.license.data
            ));
        }
        if self.license.artwork != "CC-BY-SA-4.0" {
            out.push(format!(
                "license.artwork must be CC-BY-SA-4.0, got '{}'",
                self.license.artwork
            ));
        }
        if self.in_bom() && self.variants.is_empty() {
            out.push("on the BOM but has no orderable [[variant]] (or set `bom = false`)".into());
        }
        if let Some(f) = self.analog.as_ref().and_then(|a| a.file.as_ref())
            && !dir.join(f).is_file()
        {
            out.push(format!("analog file {f} is missing"));
        }
        for t in &self.tests {
            if !dir.join(&t.circuit).is_file() {
                out.push(format!("test '{}': bench {} is missing", t.name, t.circuit));
            }
        }
        out
    }

    /// Capabilities the pack's own tables need.
    fn needed_capabilities(&self) -> Vec<&'static str> {
        let mut need = Vec::new();
        match self.analog.as_ref().map(|a| a.kind.as_str()) {
            Some("subckt") => need.push("analog.subckt"),
            Some("nmos" | "pmos") => need.push("analog.mosfet"),
            Some("motor") => need.push("analog.motor"),
            Some("half_h") => need.push("analog.driver"),
            Some("hc_gates") => need.push("analog.logic"),
            Some(_) => need.push("analog.primitive"),
            None if self.part.model.starts_with("rust:") => need.push("rust.model"),
            None => {}
        }
        if self.symbol.is_some() {
            need.push("symbol.schematic");
        }
        if !self.tests.is_empty() {
            need.push("tests.datasheet");
        }
        need
    }

    /// Problems with the pack tables (part of [`PartFile::check`]).
    pub(crate) fn check_pack(&self, out: &mut Vec<String>) {
        if let Some(api) = self.part.api.filter(|&a| a > API) {
            out.push(format!(
                "{} needs Component API {api}; this build has API {API}",
                self.part.id
            ));
        }
        for c in &self.part.capabilities {
            if !CAPABILITIES.contains(&c.as_str()) {
                out.push(format!("unknown capability '{c}'"));
            }
        }
        if !self.part.capabilities.is_empty() {
            for c in self.needed_capabilities() {
                if !self.part.capabilities.iter().any(|d| d == c) {
                    out.push(format!("capabilities do not list '{c}', which the pack uses"));
                }
            }
        }
        if let Some(s) = &self.symbol {
            self.check_symbol(s, out);
        }
        for (name, c) in self.analog.iter().flat_map(|a| &a.curves) {
            out.extend(c.problems().into_iter().map(|p| format!("curve '{name}': {p}")));
        }
        let mut names = std::collections::BTreeSet::new();
        for t in &self.tests {
            if !names.insert(t.name.as_str()) {
                out.push(format!("test '{}' is listed twice", t.name));
            }
            if !matches!(t.kind.as_str(), "dc" | "tran") {
                out.push(format!("test '{}' has kind '{}', not dc or tran", t.name, t.kind));
            }
            let e = &t.expect;
            if e.typ.is_none() && e.min.is_none() && e.max.is_none() {
                out.push(format!("test '{}' has no expected value", t.name));
            }
            if e.tol.is_some() && e.typ.is_none() {
                out.push(format!("test '{}' has a tolerance but no typical value", t.name));
            }
        }
    }

    fn check_symbol(&self, s: &Symbol, out: &mut Vec<String>) {
        if !SYMBOL_CLASSES.contains(&s.class.as_str()) {
            out.push(format!("unknown symbol class '{}'", s.class));
        }
        if !matches!(s.standard.as_str(), "iec" | "ansi") {
            out.push(format!("unknown symbol standard '{}'", s.standard));
        }
        for a in &s.anchors {
            if self.pin(&a.pin).is_none() {
                out.push(format!("symbol anchor '{}' is not a pin of the part", a.pin));
            }
            if !matches!(a.dir.as_str(), "N" | "E" | "S" | "W") {
                out.push(format!(
                    "symbol anchor '{}' has direction '{}', not N/E/S/W",
                    a.pin, a.dir
                ));
            }
        }
        if s.class != "box" {
            for p in &self.pins {
                let anchored = s
                    .anchors
                    .iter()
                    .any(|a| a.pin == p.number || a.pin.eq_ignore_ascii_case(&p.name));
                if !anchored {
                    out.push(format!("pin {} has no symbol anchor", p.name));
                }
            }
        }
        match s.frame.as_deref() {
            None if !s.shapes.is_empty() => out.push("symbol shapes need a 'frame'".into()),
            Some(f) if !FRAMES.contains(&f) => out.push(format!("unknown symbol frame '{f}'")),
            Some("pins") if s.axis.is_none() => out.push("symbol frame 'pins' needs an 'axis'".into()),
            _ => {}
        }
        for p in s.axis.iter().flatten() {
            if self.pin(p).is_none() {
                out.push(format!("symbol axis pin '{p}' is not a pin of the part"));
            }
        }
        for (i, sh) in s.shapes.iter().enumerate() {
            let n = i + 1;
            if !SHAPE_KINDS.contains(&sh.kind.as_str()) {
                out.push(format!("symbol shape {n} has unknown kind '{}'", sh.kind));
            }
            for (j, p) in sh.raw_points.iter().enumerate() {
                if point(p).is_none() {
                    out.push(format!(
                        "symbol shape {n} point {} is not [u, v] or [u, v, -1|0|1]",
                        j + 1
                    ));
                }
            }
            let points = sh.raw_points.len();
            let bad_count = match sh.kind.as_str() {
                "line" => points < 2,
                "segment" => points != 2,
                "polygon" => points < 3,
                _ => false,
            };
            if bad_count {
                out.push(format!("symbol shape {n} ({}) has {points} points", sh.kind));
            }
            if sh.kind == "circle" && (sh.centre().is_none() || sh.radius.is_none()) {
                out.push(format!("symbol shape {n} (circle) needs 'centre' and 'radius'"));
            }
            if sh.kind == "zigzag" && (sh.segments.unwrap_or(0) == 0 || sh.amplitude.is_none()) {
                out.push(format!("symbol shape {n} (zigzag) needs 'segments' and 'amplitude'"));
            }
            if sh.stroke.is_none() && sh.fill.is_none() {
                out.push(format!("symbol shape {n} has neither 'stroke' nor 'fill'"));
            }
            for paint in [&sh.stroke, &sh.lit, &sh.fill].into_iter().flatten() {
                if !PAINT_ROLES.contains(&paint.role.as_str()) {
                    out.push(format!("symbol shape {n} has unknown paint role '{}'", paint.role));
                }
            }
            if let Some(w) = sh.when.as_deref().filter(|w| !CONDITIONS.contains(w)) {
                out.push(format!("symbol shape {n} has unknown condition '{w}'"));
            }
        }
    }
}
