//! GXT2 text table viewer (`GxtForm`): hash / name / text table with search.

use cw_core::JenkIndex;
use cw_formats::Gxt2File;
use cw_render::egui;
use egui_extras::{Column, TableBuilder};

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::filetype::LoadedFile;

/// GXT2 viewer.
pub struct Gxt2Viewer {
    name: String,
    file: Gxt2File,
    search: String,
    rows: Vec<usize>,
    save: Option<Pending<String>>,
}

impl Gxt2Viewer {
    /// Parse a GXT2 file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let g = Gxt2File::from_bytes(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
        let rows = (0..g.text_entries.len()).collect();
        Ok(Self {
            name: file.name.clone(),
            file: g,
            search: String::new(),
            rows,
            save: None,
        })
    }

    fn refilter(&mut self) {
        let q = self.search.to_lowercase();
        let idx = JenkIndex::global();
        self.rows = self
            .file
            .text_entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                q.is_empty()
                    || e.text.to_lowercase().contains(&q)
                    || format!("{:08x}", e.hash).contains(&q)
                    || idx
                        .get(e.hash)
                        .is_some_and(|n| n.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
    }
}

impl Viewer for Gxt2Viewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        super::toolbar_scroll(ui, "gxt2_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.label("Search:");
                if ui
                    .add(egui::TextEdit::singleline(&mut self.search).desired_width(240.0))
                    .changed()
                {
                    self.refilter();
                }
                ui.label(format!(
                    "{} / {} entries",
                    self.rows.len(),
                    self.file.text_entries.len()
                ));
                if ui.button("Save as text...").clicked() && self.save.is_none() {
                    let text = self.file.to_text();
                    self.save = Some(save_as_job(
                        ui.ctx(),
                        format!("{}.txt", crate::filetype::stem(&self.name)),
                        ("Text", &["txt"]),
                        move || Ok(text.into_bytes()),
                    ));
                }
            })
        });
        ui.separator();
        let idx = JenkIndex::global();
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::exact(80.0))
            .column(Column::initial(180.0).resizable(true).clip(true))
            .column(Column::remainder().clip(true))
            .header(20.0, |mut h| {
                h.col(|ui| {
                    ui.strong("Hash");
                });
                h.col(|ui| {
                    ui.strong("Name");
                });
                h.col(|ui| {
                    ui.strong("Text");
                });
            })
            .body(|body| {
                body.rows(18.0, self.rows.len(), |mut row| {
                    let e = &self.file.text_entries[self.rows[row.index()]];
                    row.col(|ui| {
                        ui.monospace(format!("{:08X}", e.hash));
                    });
                    row.col(|ui| {
                        ui.label(idx.get(e.hash).unwrap_or_default());
                    });
                    row.col(|ui| {
                        ui.label(&e.text);
                    });
                });
            });
    }
}
