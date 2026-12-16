//! Hex viewer (`HexForm`): virtualised rows of offset, bytes and ASCII, with a line size choice.

use std::fmt::Write as _;
use std::sync::Arc;

use cw_render::egui;

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::filetype::LoadedFile;

/// Largest file shown (`HexForm.UpdateTextBoxFromData`).
const MAX_SHOWN: usize = 1048576 * 5;
/// Text shown for files over the limit.
const TOO_BIG: &str = "[File size > 5MB - Not shown due to performance limitations - Please use an external viewer for this file.]";

/// Line size choices of the "Line size:" dropdown; 0 is "Text".
const LINE_SIZES: [usize; 4] = [8, 16, 32, 0];

fn line_label(n: usize) -> String {
    if n == 0 { "Text".into() } else { n.to_string() }
}

/// Hex dump of a file.
pub struct HexViewer {
    name: String,
    data: Arc<Vec<u8>>,
    goto: String,
    scroll_to: Option<usize>,
    save: Option<Pending<String>>,
    /// Bytes per line, 0 = UTF-8 text.
    line_size: usize,
    lines: Vec<String>,
    lines_for: Option<usize>,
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
            line_size: 16,
            lines: Vec::new(),
            lines_for: None,
        }
    }

    fn rebuild(&mut self) {
        self.lines = if self.data.len() > MAX_SHOWN {
            vec![TOO_BIG.to_string()]
        } else if self.line_size == 0 {
            String::from_utf8_lossy(&self.data)
                .lines()
                .map(str::to_string)
                .collect()
        } else {
            self.data
                .chunks(self.line_size)
                .enumerate()
                .map(|(i, c)| hex_line(i * self.line_size, c, self.line_size))
                .collect()
        };
        self.lines_for = Some(self.line_size);
    }
}

/// Format one row like `HexForm`: `XXXX: ` offset, `XX ` per byte, `| ` and the ASCII text.
pub fn hex_line(offset: usize, bytes: &[u8], line_size: usize) -> String {
    let mut s = String::with_capacity(8 + line_size * 4);
    let _ = write!(s, "{offset:04X}: ");
    for i in 0..line_size {
        match bytes.get(i) {
            Some(b) => {
                let _ = write!(s, "{b:02X} ");
            }
            None => s.push_str("   "),
        }
    }
    s.push_str("| ");
    for i in 0..line_size {
        match bytes.get(i) {
            // char.IsControl for 0..=0x1F and 0x7F..=0x9F; ASCII decoding turns the rest of the
            // high bytes into '?'.
            Some(&b) if b < 0x20 || (0x7F..=0x9F).contains(&b) => s.push('.'),
            Some(&b) if b >= 0x80 => s.push('?'),
            Some(&b) => s.push(b as char),
            None => s.push(' '),
        }
    }
    s
}

/// Format one 16 byte row with a 32-bit style offset (used by the other binary viewers).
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
                ui.label("Line size:");
                egui::ComboBox::from_id_salt("hex_line_size")
                    .selected_text(line_label(self.line_size))
                    .width(60.0)
                    .show_ui(ui, |ui| {
                        for n in LINE_SIZES {
                            ui.selectable_value(&mut self.line_size, n, line_label(n));
                        }
                    });
                ui.separator();
                ui.label("Go to offset (hex):");
                let r = ui.add(egui::TextEdit::singleline(&mut self.goto).desired_width(90.0));
                if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    || ui.button("Go").clicked()
                {
                    let t = self.goto.trim().trim_start_matches("0x");
                    match usize::from_str_radix(t, 16) {
                        Ok(o) => {
                            self.scroll_to = o.checked_div(self.line_size);
                        }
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
        if self.lines_for != Some(self.line_size) {
            self.rebuild();
        }
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        let rows = self.lines.len();
        let mut area = egui::ScrollArea::both()
            .id_salt("hex_scroll_1")
            .auto_shrink([false, false]);
        if let Some(r) = self.scroll_to.take() {
            let spacing = ui.spacing().item_spacing.y;
            area = area.vertical_scroll_offset(r.min(rows) as f32 * (row_h + spacing));
        }
        area.show_rows(ui, row_h, rows, |ui, range| {
            for r in range {
                ui.label(egui::RichText::new(&self.lines[r]).monospace());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_format() {
        let r = hex_line(0x10, b"AB\x00", 8);
        assert_eq!(r, "0010: 41 42 00                | AB.     ");
    }
}
