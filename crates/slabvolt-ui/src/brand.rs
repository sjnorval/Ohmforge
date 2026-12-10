//! Slabvolt brand art embedded in the app: the window icon bytes and the
//! header lockup of the Cyber-brutalist theme.
//!
//! The artwork is the original vector set in `assets/brand/` (CC-BY-SA-4.0);
//! the PNGs here are rendered from those SVGs by `assets/brand/tools/build_kit.py`. Classic
//! never shows the lockup: its header keeps the text label.

use egui::{ColorImage, Context, Id, Response, RichText, TextureHandle, TextureOptions, Ui, vec2};

/// The 256 px app icon (window and taskbar), PNG bytes.
pub const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/brand/png/slabvolt-icon-256.png");

/// Logical height of the header lockup, in points.
pub const HEADER_HEIGHT: f32 = 24.0;

const HEADER_1X: &[u8] = include_bytes!("../../../assets/brand/png/slabvolt-header-1x.png");
const HEADER_2X: &[u8] = include_bytes!("../../../assets/brand/png/slabvolt-header-2x.png");
const HEADER_3X: &[u8] = include_bytes!("../../../assets/brand/png/slabvolt-header-3x.png");

/// The PNG scale that suits the display: the next whole step up from
/// `pixels_per_point`, so it is only ever drawn smaller, never blown up.
fn scale_for(ctx: &Context) -> u8 {
    scale_for_ppp(ctx.pixels_per_point())
}

fn scale_for_ppp(pixels_per_point: f32) -> u8 {
    pixels_per_point.ceil().clamp(1.0, 3.0) as u8
}

fn header_bytes(scale: u8) -> &'static [u8] {
    match scale {
        1 => HEADER_1X,
        2 => HEADER_2X,
        _ => HEADER_3X,
    }
}

fn texture_id(scale: u8) -> Id {
    Id::unique(match scale {
        1 => "slabvolt-brand-header-1x",
        2 => "slabvolt-brand-header-2x",
        _ => "slabvolt-brand-header-3x",
    })
}

/// The header lockup as a texture (cached per scale), or `None` if the
/// embedded PNG did not decode.
fn header_texture(ctx: &Context) -> Option<(TextureHandle, u8)> {
    let scale = scale_for(ctx);
    let id = texture_id(scale);
    if let Some(texture) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some((texture, scale));
    }
    let rgba = image::load_from_memory(header_bytes(scale)).ok()?.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let image = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    let texture = ctx.load_texture(format!("slabvolt-header-{scale}x"), image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Some((texture, scale))
}

/// Draw the horizontal lockup at [`HEADER_HEIGHT`]. If the art cannot be
/// decoded, fall back to the text label in `fallback`.
pub fn header_lockup(ui: &mut Ui, fallback: egui::Color32) -> Response {
    match header_texture(ui.ctx()) {
        Some((texture, scale)) => {
            let [w, h] = texture.resolution();
            let size = vec2(w as f32, h as f32) / f32::from(scale);
            ui.add(egui::Image::new(egui::load::SizedTexture::new(texture.id(), size)).alt_text("Slabvolt"))
        }
        None => ui.label(RichText::new("SLABVOLT").strong().size(18.0).color(fallback)),
    }
}

/// Whether the lockup texture has been loaded for this display's scale.
#[cfg(test)]
pub(crate) fn header_loaded(ctx: &Context) -> bool {
    let id = texture_id(scale_for(ctx));
    ctx.data(|d| d.get_temp::<TextureHandle>(id).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dims(bytes: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory(bytes).expect("embedded brand PNG decodes");
        (img.width(), img.height())
    }

    #[test]
    fn the_app_icon_is_a_square_256_png() {
        assert_eq!(dims(APP_ICON_PNG), (256, 256));
    }

    #[test]
    fn the_header_pngs_are_the_same_lockup_at_1x_2x_and_3x_of_the_header_height() {
        let (w1, h1) = dims(HEADER_1X);
        let (w2, h2) = dims(HEADER_2X);
        let (w3, h3) = dims(HEADER_3X);
        assert_eq!((h1, h2, h3), (24, 48, 72));
        assert_eq!(h1 as f32, HEADER_HEIGHT);
        // Same aspect to within a pixel of rounding: it is one design.
        assert!(w2.abs_diff(w1 * 2) <= 2 && w3.abs_diff(w1 * 3) <= 3, "{w1} {w2} {w3}");
        assert!(w1 > h1 * 4, "a horizontal lockup is much wider than tall: {w1}x{h1}");
    }

    #[test]
    fn the_scale_steps_up_with_the_display_and_stops_at_3x() {
        for (ppp, want) in [(1.0, 1), (1.25, 2), (2.0, 2), (2.5, 3), (4.0, 3)] {
            assert_eq!(scale_for_ppp(ppp), want, "pixels_per_point {ppp}");
        }
    }
}
