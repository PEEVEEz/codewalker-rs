//! Toolbar icons: the [Phosphor](https://phosphoricons.com) icon font (MIT), loaded as its own
//! font family so its private-use codepoints never mix with the system symbol font.

use cw_render::egui;
pub use egui_phosphor::regular as ph;

/// Name of the icon font family.
const FAMILY: &str = "phosphor";

/// Register the icon font (call once at startup).
pub fn install(ctx: &egui::Context) {
    let data = egui::FontData::from_static(egui_phosphor::Variant::Regular.font_bytes()).tweak(
        egui::FontTweak {
            // egui puts glyphs on the text baseline, which leaves icons slightly high
            y_offset_factor: 0.1,
            ..Default::default()
        },
    );
    ctx.add_font(egui::epaint::text::FontInsert::new(
        FAMILY,
        data,
        vec![egui::epaint::text::InsertFontFamily {
            family: egui::FontFamily::Name(FAMILY.into()),
            priority: egui::epaint::text::FontPriority::Highest,
        }],
    ));
}

/// An icon (one of the [`ph`] constants) at `size` points.
pub fn icon(glyph: &str, size: f32) -> egui::RichText {
    egui::RichText::new(glyph)
        .family(egui::FontFamily::Name(FAMILY.into()))
        .size(size)
}
