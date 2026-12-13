//! Text viewer (`TextForm`) and XML viewer (`XmlForm` / `MetaForm`): monospace, selectable,
//! with a filter box and Save As. Large texts are shown as virtualised lines.

use cw_render::egui;

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::export::to_xml;
use crate::filetype::LoadedFile;

/// Texts above this size are shown line by line instead of in one text box.
const BIG_TEXT: usize = 512 * 1024;

/// Text or XML document.
pub struct TextViewer {
    name: String,
    text: String,
    xml: bool,
    line_starts: Vec<usize>,
    filter: String,
    filtered: Option<Vec<usize>>,
    save: Option<Pending<String>>,
}

impl TextViewer {
    fn new(name: String, text: String, xml: bool) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self {
            name,
            text,
            xml,
            line_starts,
            filter: String::new(),
            filtered: None,
            save: None,
        }
    }

    /// Plain text view of a file (UTF-8, lossy; a UTF-8 BOM is skipped).
    pub fn from_file(file: &LoadedFile) -> Self {
        let b = file
            .bytes
            .strip_prefix(b"\xEF\xBB\xBF")
            .unwrap_or(&file.bytes);
        let text = String::from_utf8_lossy(b).into_owned();
        let xml = matches!(file.ext.as_str(), "xml" | "meta");
        Self::new(file.name.clone(), text, xml)
    }

    /// XML conversion of a Meta / PSO / RBF file.
    pub fn xml(file: &LoadedFile) -> Result<Self, String> {
        // already XML text (e.g. a .ymt that is plain XML)
        if file.resource.is_none() && file.bytes.trim_ascii_start().starts_with(b"<") {
            return Ok(Self::from_file(file));
        }
        let text = to_xml(file)?;
        Ok(Self::new(format!("{}.xml", file.name), text, true))
    }

    fn line(&self, i: usize) -> &str {
        let s = self.line_starts[i];
        let e = self
            .line_starts
            .get(i + 1)
            .copied()
            .unwrap_or(self.text.len());
        self.text
            .get(s..e)
            .unwrap_or("")
            .trim_end_matches(['\n', '\r'])
    }
}

impl Viewer for TextViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        super::toolbar_scroll(ui, "text_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{} lines, {} chars",
                    self.line_starts.len(),
                    self.text.len()
                ));
                ui.separator();
                ui.label("Filter lines:");
                if ui
                    .add(egui::TextEdit::singleline(&mut self.filter).desired_width(180.0))
                    .changed()
                {
                    self.filtered = if self.filter.is_empty() {
                        None
                    } else {
                        let f = self.filter.to_lowercase();
                        Some(
                            (0..self.line_starts.len())
                                .filter(|&i| self.line(i).to_lowercase().contains(&f))
                                .collect(),
                        )
                    };
                }
                if let Some(f) = &self.filtered {
                    ui.label(format!("{} matches", f.len()));
                }
                ui.separator();
                if ui.button("Copy all").clicked() {
                    ui.ctx().copy_text(self.text.clone());
                }
                if ui.button("Save as...").clicked() && self.save.is_none() {
                    let text = self.text.clone();
                    let filter: (&'static str, &'static [&'static str]) = if self.xml {
                        ("XML", &["xml"])
                    } else {
                        ("Text", &["txt"])
                    };
                    self.save = Some(save_as_job(
                        ui.ctx(),
                        self.name.clone(),
                        filter,
                        move || Ok(text.into_bytes()),
                    ));
                }
            })
        });
        ui.separator();
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        if let Some(f) = &self.filtered {
            egui::ScrollArea::both()
                .id_salt("text_scroll_1")
                .auto_shrink([false, false])
                .show_rows(ui, row_h, f.len(), |ui, range| {
                    for &i in &f[range] {
                        ui.label(
                            egui::RichText::new(format!("{:>6}  {}", i + 1, self.line(i)))
                                .monospace(),
                        );
                    }
                });
        } else if self.text.len() > BIG_TEXT {
            egui::ScrollArea::both()
                .id_salt("text_scroll_2")
                .auto_shrink([false, false])
                .show_rows(ui, row_h, self.line_starts.len(), |ui, range| {
                    for i in range {
                        ui.label(egui::RichText::new(self.line(i)).monospace());
                    }
                });
        } else {
            egui::ScrollArea::both()
                .id_salt("text_scroll_3")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut s = self.text.as_str();
                    ui.add(
                        egui::TextEdit::multiline(&mut s)
                            .code_editor()
                            .desired_width(f32::INFINITY),
                    );
                });
        }
    }
}
