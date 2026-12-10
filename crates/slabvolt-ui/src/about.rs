//! The About dialog: product name, version, licence and trademark notice.
//!
//! It is an ordinary egui `Window`, so it floats over the page and never
//! blocks the simulation. It opens from the "About" button in the Classic
//! page header and in the dashboard top bar, and closes with Esc, its Close
//! button or the window's own close cross.

use egui::{RichText, Ui};

pub(crate) const TRADEMARK_URL: &str = "https://github.com/slabvolt/slabvolt/blob/main/TRADEMARK.md";
pub(crate) const REPO_URL: &str = "https://github.com/slabvolt/slabvolt";
pub(crate) const COPYRIGHT: &str = "Copyright (c) 2026 Stefan Norval and Slabvolt contributors";
pub(crate) const TRADEMARK_LINE: &str = "Slabvolt\u{2122} is a trademark of Stefan Norval and Slabvolt contributors.";
pub(crate) const LICENCE_LINE: &str = "Licence: AGPL-3.0-or-later. The interop crates \
     (slabvolt-netlist, slabvolt-parts, slabvolt-bom, slabvolt-kicad, slabvolt-circuit-format) are MIT OR Apache-2.0.";
const DESCRIPTION: &str =
    "A true-to-life ESP32 circuit simulator: unmodified firmware on a SPICE-grade analog solver, with BOM tracking.";

/// Draws the dialog while `open` is true. Esc closes it and is taken from
/// the input, so the log console (which also uses Esc) does not react.
pub(crate) fn show(ctx: &egui::Context, open: &mut bool) {
    if !*open {
        return;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *open = false;
        return;
    }
    let mut close = false;
    egui::Window::new("About Slabvolt")
        .open(open)
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .show(ctx, |ui| {
            body(ui, &mut close);
        });
    if close {
        *open = false;
    }
}

fn body(ui: &mut Ui, close: &mut bool) {
    ui.heading(RichText::new(concat!("Slabvolt\u{2122} ", env!("CARGO_PKG_VERSION"))).strong());
    ui.label(DESCRIPTION);
    ui.weak("Formerly Ohmforge.");
    ui.add_space(6.0);
    ui.label(COPYRIGHT);
    ui.label(LICENCE_LINE);
    ui.label(TRADEMARK_LINE);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.hyperlink_to("Trademark policy", TRADEMARK_URL);
        ui.separator();
        ui.hyperlink_to("Source code on GitHub", REPO_URL);
    });
    ui.add_space(6.0);
    if ui.button("Close").clicked() {
        *close = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Pos2, RawInput, Rect, vec2};

    fn painted_text(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    fn frame(ctx: &Context, open: &mut bool) -> Vec<String> {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| show(ui.ctx(), open));
        out.textures_delta.clear();
        painted_text(&out.shapes)
    }

    #[test]
    fn about_shows_the_trademark_text_and_links() {
        let ctx = Context::default();
        let mut open = true;
        frame(&ctx, &mut open);
        let text = frame(&ctx, &mut open).join("\n");
        assert!(open);
        for want in [
            "Slabvolt\u{2122}",
            "Formerly Ohmforge.",
            COPYRIGHT,
            TRADEMARK_LINE,
            "AGPL-3.0-or-later",
            "MIT OR Apache-2.0",
            "Trademark policy",
            "Source code on GitHub",
            "Close",
        ] {
            assert!(text.contains(want), "missing {want:?} in\n{text}");
        }
        assert_eq!(
            TRADEMARK_URL,
            "https://github.com/slabvolt/slabvolt/blob/main/TRADEMARK.md"
        );
        assert_eq!(REPO_URL, "https://github.com/slabvolt/slabvolt");
    }

    #[test]
    fn escape_closes_the_about_dialog() {
        let ctx = Context::default();
        let mut open = true;
        frame(&ctx, &mut open);
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
            ..Default::default()
        };
        raw.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let mut out = ctx.run_ui(raw, |ui| show(ui.ctx(), &mut open));
        out.textures_delta.clear();
        assert!(!open);
    }

    #[test]
    fn closed_dialog_paints_nothing() {
        let ctx = Context::default();
        let mut open = false;
        let text = frame(&ctx, &mut open);
        assert!(!text.iter().any(|t| t.contains("About Slabvolt")));
    }
}
