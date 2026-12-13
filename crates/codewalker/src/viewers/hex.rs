//! Hex viewer (`HexForm`): virtualised rows of offset, 16 bytes and ASCII.

use std::fmt::Write as _;
use std::sync::Arc;

use cw_render::egui;

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::filetype::LoadedFile;

/// Hex dump of a file.
pub struct HexViewer {
    name: String,
    data: Arc<Vec<u8>>,
    goto: String,
    scroll_to: Option<usize>,
    save: Option<Pending<String>>,
}

impl HexViewer {
    /// Viewer for the file's bytes (resources: decompressed system + graphics data).
    pub fn new(file: &LoadedFile) -> Self {
        Self {
            name: file.name.clone(),
            data: file.bytes.clone(),
            goto: String::new(),
            scroll_to: None,
            save: None,
        }
    }
}

/// Format one 16 byte row.
pub fn hex_row(offset: usize, bytes: &[u8]) -> String {
    let mut s = String::with_capacity(80);
    let _ = write!(s, "{offset:08X}  ");
    for i in 0..16 {
        match bytes.get(i) {
            Some(b) => {
                let _ = write!(s, "{b:02X} ");
            }
            None => s.push_str("   "),
        }
        if i == 7 {
            s.push(' ');
        }
    }
    s.push(' ');
    for &b in bytes {
        s.push(if b.is_ascii_graphic() || b == b' ' {
            b as char
        } else {
            '.'
        });
    }
    s
}

impl Viewer for HexViewer {
    fn title(&self) -> String {
        format!("{} [hex]", self.name)
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        super::toolbar_scroll(ui, "hex_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{} bytes", self.data.len()));
                ui.separator();
                ui.label("Go to offset (hex):");
                let r = ui.add(egui::TextEdit::singleline(&mut self.goto).desired_width(90.0));
                if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    || ui.button("Go").clicked()
                {
                    let t = self.goto.trim().trim_start_matches("0x");
                    match usize::from_str_radix(t, 16) {
                        Ok(o) => self.scroll_to = Some(o / 16),
                        Err(_) => cx.toasts.error(format!("bad offset: {}", self.goto)),
                    }
                }
                ui.separator();
                if ui.button("Save as...").clicked() && self.save.is_none() {
                    let data = self.data.clone();
                    self.save = Some(save_as_job(
                        ui.ctx(),
                        self.name.clone(),
                        ("Binary", &["*"]),
                        move || Ok(data.to_vec()),
                    ));
                }
            })
        });
        ui.separator();
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        let rows = self.data.len().div_ceil(16);
        let mut area = egui::ScrollArea::both()
            .id_salt("hex_scroll_1")
            .auto_shrink([false, false]);
        if let Some(r) = self.scroll_to.take() {
            let spacing = ui.spacing().item_spacing.y;
            area = area.vertical_scroll_offset(r.min(rows) as f32 * (row_h + spacing));
        }
        area.show_rows(ui, row_h, rows, |ui, range| {
            for r in range {
                let start = r * 16;
                let end = (start + 16).min(self.data.len());
                ui.label(egui::RichText::new(hex_row(start, &self.data[start..end])).monospace());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_format() {
        let r = hex_row(0x10, b"AB\x00");
        assert!(r.starts_with("00000010  41 42 00 "));
        assert!(r.ends_with("AB."));
    }
}
