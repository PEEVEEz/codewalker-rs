//! Marker and locator icons (`MapIcon`s of `WorldForm`): "Google Marker", "Glokon Marker" and
//! "Glokon Debug", loaded from CodeWalker's PNG files (embedded) into egui textures.

use cw_render::egui::{self, Vec2};

/// One icon choice of the "Marker style" / "Locator style" combo boxes.
pub struct IconDef {
    /// Name shown in the combo box.
    pub name: &'static str,
    bytes: &'static [u8],
    /// Image size in pixels.
    pub size: (u32, u32),
    /// Anchor (the map position) in image pixels.
    pub center: (f32, f32),
    /// Screen pixels per image pixel.
    pub scale: f32,
}

/// The icons in combo box order (`WorldForm.AddIcon` calls).
pub const ICONS: [IconDef; 3] = [
    IconDef {
        name: "Google Marker",
        bytes: include_bytes!("icons/icon_google_marker_64x64.png"),
        size: (64, 64),
        center: (11.0, 40.0),
        scale: 1.0,
    },
    IconDef {
        name: "Glokon Marker",
        bytes: include_bytes!("icons/icon_glokon_normal_32x32.png"),
        size: (32, 32),
        center: (11.0, 32.0),
        scale: 1.0,
    },
    IconDef {
        name: "Glokon Debug",
        bytes: include_bytes!("icons/icon_glokon_debug_32x32.png"),
        size: (32, 32),
        center: (11.5, 32.0),
        scale: 1.0,
    },
];

impl IconDef {
    /// Offset of the icon's top left corner from the anchor point on screen, and its size.
    pub fn rect_offset(&self) -> (Vec2, Vec2) {
        (
            Vec2::new(-self.center.0 * self.scale, -self.center.1 * self.scale),
            Vec2::new(self.size.0 as f32, self.size.1 as f32) * self.scale,
        )
    }
}

/// Names of the icons (combo box items).
pub fn names() -> [&'static str; 3] {
    [ICONS[0].name, ICONS[1].name, ICONS[2].name]
}

/// Loaded icon textures.
#[derive(Default)]
pub struct MarkerIcons {
    tex: [Option<egui::TextureHandle>; 3],
    failed: [bool; 3],
}

impl MarkerIcons {
    /// The texture of icon `idx` (loaded on first use); `None` when the PNG cannot be decoded.
    pub fn texture(&mut self, ctx: &egui::Context, idx: usize) -> Option<&egui::TextureHandle> {
        let i = idx.min(ICONS.len() - 1);
        if self.tex[i].is_none() && !self.failed[i] {
            match image::load_from_memory_with_format(ICONS[i].bytes, image::ImageFormat::Png) {
                Ok(img) => {
                    let rgba = img.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let ci = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                    self.tex[i] = Some(ctx.load_texture(
                        format!("cw_marker_icon_{i}"),
                        ci,
                        egui::TextureOptions::LINEAR,
                    ));
                }
                Err(e) => {
                    log::warn!("could not load map icon {}: {e}", ICONS[i].name);
                    self.failed[i] = true;
                }
            }
        }
        self.tex[i].as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icons_decode_to_declared_size() {
        for d in &ICONS {
            let img =
                image::load_from_memory_with_format(d.bytes, image::ImageFormat::Png).expect("png");
            assert_eq!((img.width(), img.height()), d.size, "{}", d.name);
        }
    }

    #[test]
    fn anchor_offset_is_negative_center() {
        let (o, s) = ICONS[1].rect_offset();
        assert_eq!((o.x, o.y, s.x, s.y), (-11.0, -32.0, 32.0, 32.0));
    }
}
