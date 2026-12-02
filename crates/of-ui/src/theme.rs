//! Shared colours and panel chrome for the desktop demos.

use egui::{Color32, Frame, Margin};

pub(crate) const TEAL: Color32 = Color32::from_rgb(99, 222, 199);
pub(crate) const LED_RED: Color32 = Color32::from_rgb(255, 93, 97);
pub(crate) const PANEL: Color32 = Color32::from_rgb(22, 26, 32);

/// How the moving-current wires draw (COD-13): the wire tint from 0 V
/// (`cold`) to the highest net voltage (`hot`), its width, and the current
/// dots, in schematic units (they scale with the drawing).
pub(crate) struct WireFlowStyle {
    pub cold: Color32,
    pub hot: Color32,
    pub width: f32,
    pub dot: Color32,
    pub dot_radius: f32,
    pub dot_spacing: f32,
}

pub(crate) const WIRE_FLOW: WireFlowStyle = WireFlowStyle {
    cold: Color32::from_rgb(58, 66, 78),
    hot: TEAL,
    width: 2.0,
    dot: Color32::from_rgb(255, 204, 92),
    dot_radius: 2.2,
    dot_spacing: 16.0,
};

pub(crate) fn panel() -> Frame {
    Frame::new().fill(PANEL).corner_radius(8).inner_margin(Margin::same(14))
}
