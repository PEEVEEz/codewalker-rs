//! REL audio data viewer (`RelForm`): item list with search, item details (typed fields, child
//! sounds, referenced hashes, hex), name table, file details and XML export.

use std::sync::Arc;

use cw_formats::rel::{RelData, RelFile, RelItem, hash_display};
use cw_render::egui;
use egui_extras::{Column, TableBuilder};

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::filetype::LoadedFile;
use crate::viewers::hex::hex_row;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Items,
    Xml,
    Names,
    Details,
}

/// REL viewer.
pub struct RelViewer {
    name: String,
    rel: Arc<RelFile>,
    tab: Tab,
    search: String,
    search_hash: bool,
    rows: Vec<usize>,
    selected: Option<usize>,
    xml: Option<String>,
    save: Option<Pending<String>>,
}

/// Parse a REL file (shared with the audio explorer).
pub fn parse_rel(file: &LoadedFile) -> Result<RelFile, String> {
    RelFile::from_bytes(&file.bytes, &file.name).map_err(|e| format!("{}: {e}", file.name))
}

impl RelViewer {
    /// Build the viewer.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let rel = parse_rel(file)?;
        let rows = (0..rel.datas.len()).collect();
        Ok(Self {
            name: file.name.clone(),
            rel: Arc::new(rel),
            tab: Tab::Items,
            search: String::new(),
            search_hash: false,
            rows,
            selected: None,
            xml: None,
            save: None,
        })
    }

    fn refilter(&mut self) {
        let q = self.search.trim().to_lowercase();
        let hash = if self.search_hash {
            cw_core::jenk_index::parse_hash(&self.search)
        } else {
            0
        };
        self.rows = self
            .rel
            .datas
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                if q.is_empty() {
                    return true;
                }
                if self.search_hash {
                    return d.name_hash == hash
                        || d.references.contains(&hash)
                        || matches!(&d.item, RelItem::Sound(s) if s.child_sounds.contains(&hash));
                }
                d.name_string().to_lowercase().contains(&q)
                    || self.rel.type_name(d).to_lowercase().contains(&q)
                    || matches!(&d.item, RelItem::Sound(s) if
                        s.fields.iter().any(|f| f.value.display().to_lowercase().contains(&q)))
            })
            .map(|(i, _)| i)
            .collect();
    }
}

/// Draw the details of one item. Returns a hash the user clicked to navigate to.
pub fn item_details_ui(ui: &mut egui::Ui, rel: &RelFile, d: &RelData) -> Option<u32> {
    let mut goto = None;
    ui.heading(d.name_string());
    egui::Grid::new("rel_item_base")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Type");
            ui.label(format!("{} ({})", rel.type_name(d), d.type_id));
            ui.end_row();
            ui.label("Name hash");
            ui.monospace(format!("0x{:08X}", d.name_hash));
            ui.end_row();
            ui.label("Offset / length");
            ui.label(format!("{} / {}", d.data_offset, d.data_length));
            ui.end_row();
        });
    let link = |ui: &mut egui::Ui, h: u32, goto: &mut Option<u32>| {
        let known = rel.get(h).is_some();
        let text = hash_display(h);
        if known {
            if ui.link(text).clicked() {
                *goto = Some(h);
            }
        } else {
            ui.label(text);
        }
    };
    match &d.item {
        RelItem::Sound(s) => {
            ui.separator();
            ui.strong(format!(
                "Header (flags 0x{:08X}, {} bytes)",
                s.header.flags, s.header.header_length
            ));
            egui::Grid::new("rel_hdr")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for f in &s.header.fields {
                        ui.label(&f.name);
                        ui.label(f.value.display());
                        ui.end_row();
                    }
                });
            ui.separator();
            ui.strong("Fields");
            egui::Grid::new("rel_fields")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for f in &s.fields {
                        ui.label(&f.name);
                        match &f.value {
                            cw_formats::rel::RelValue::Hash(h) => link(ui, *h, &mut goto),
                            v => {
                                ui.label(v.display());
                            }
                        }
                        ui.end_row();
                    }
                });
            if !s.audio_containers.is_empty() {
                ui.separator();
                ui.strong("Audio containers");
                for c in &s.audio_containers {
                    ui.label(hash_display(*c));
                }
            }
            if !s.unparsed.is_empty() {
                ui.separator();
                ui.strong(format!("Unparsed data ({} bytes)", s.unparsed.len()));
                for (i, c) in s.unparsed.chunks(16).enumerate() {
                    ui.monospace(hex_row(i * 16, c));
                }
            }
        }
        RelItem::Fields(fs) => {
            ui.separator();
            egui::Grid::new("rel_fields2")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for f in fs {
                        ui.label(&f.name);
                        match &f.value {
                            cw_formats::rel::RelValue::Hash(h) => link(ui, *h, &mut goto),
                            v => {
                                ui.label(v.display());
                            }
                        }
                        ui.end_row();
                    }
                });
        }
        RelItem::Raw => {
            if !d.references.is_empty() {
                ui.separator();
                ui.strong("References to other items");
                for h in &d.references {
                    link(ui, *h, &mut goto);
                }
            }
            ui.separator();
            ui.strong("Raw data");
            for (i, c) in d.data.chunks(16).enumerate() {
                ui.monospace(hex_row(i * 16, c));
            }
        }
    }
    goto
}

impl Viewer for RelViewer {
    fn title(&self) -> String {
        format!("{} [rel]", self.name)
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        super::toolbar_scroll(ui, "rel_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Items, "Items");
                if ui
                    .selectable_value(&mut self.tab, Tab::Xml, "XML")
                    .clicked()
                    && self.xml.is_none()
                {
                    self.xml = Some(self.rel.to_xml());
                }
                ui.selectable_value(&mut self.tab, Tab::Names, "Names");
                ui.selectable_value(&mut self.tab, Tab::Details, "Details");
                ui.separator();
                if ui.button("Save XML...").clicked() && self.save.is_none() {
                    let xml = self.rel.to_xml();
                    self.save = Some(save_as_job(
                        ui.ctx(),
                        format!("{}.xml", self.name),
                        ("XML", &["xml"]),
                        move || Ok(xml.into_bytes()),
                    ));
                }
            })
        });
        ui.separator();
        match self.tab {
            Tab::Items => self.items_ui(ui),
            Tab::Xml => {
                let mut t = self.xml.clone().unwrap_or_default();
                egui::ScrollArea::both()
                    .id_salt("rel_scroll_1")
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut t)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY),
                        );
                    });
            }
            Tab::Names => {
                egui::ScrollArea::vertical()
                    .id_salt("rel_scroll_2")
                    .show(ui, |ui| {
                        if self.rel.name_table.is_empty() {
                            ui.label("(no name table)");
                        }
                        for (i, n) in self.rel.name_table.iter().enumerate() {
                            ui.monospace(format!(
                                "{:5}  {:6}  {n}",
                                i,
                                self.rel.name_table_offsets.get(i).copied().unwrap_or(0)
                            ));
                        }
                    });
            }
            Tab::Details => {
                let r = &self.rel;
                egui::Grid::new("rel_file").num_columns(2).show(ui, |ui| {
                    for (k, v) in [
                        ("Type", r.rel_type.name()),
                        ("Items", r.datas.len().to_string()),
                        ("Data block length", r.data_length.to_string()),
                        ("Data version value", r.data_unk_val.to_string()),
                        ("Audio config", r.is_audio_config.to_string()),
                        (
                            "Name table",
                            format!(
                                "{} (length field {})",
                                r.name_table.len(),
                                r.name_table_length
                            ),
                        ),
                        ("Hash table", r.hash_table.len().to_string()),
                        ("Pack table", r.pack_table.len().to_string()),
                        ("Audio containers", r.audio_containers().len().to_string()),
                    ] {
                        ui.label(k);
                        ui.label(v);
                        ui.end_row();
                    }
                });
            }
        }
    }
}

impl RelViewer {
    fn items_ui(&mut self, ui: &mut egui::Ui) {
        let mut navigate: Option<u32> = None;
        super::toolbar_scroll(ui, "rel_find_row", |ui| {
            ui.horizontal(|ui| {
                ui.label("Find:");
                let mut changed = ui
                    .add(egui::TextEdit::singleline(&mut self.search).desired_width(220.0))
                    .changed();
                changed |= ui
                    .radio_value(&mut self.search_hash, false, "Text")
                    .changed();
                changed |= ui
                    .radio_value(&mut self.search_hash, true, "Hash")
                    .changed();
                if changed {
                    self.refilter();
                }
                ui.label(format!(
                    "{} / {} items",
                    self.rows.len(),
                    self.rel.datas.len()
                ));
            })
        });
        let avail = ui.available_height();
        egui::Panel::right("rel_details")
            .resizable(true)
            .default_size(ui.available_width() * 0.45)
            .size_range(100.0..=2000.0)
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("rel_scroll_3")
                    .show(ui, |ui| {
                        match self.selected.and_then(|i| self.rel.datas.get(i)) {
                            Some(d) => {
                                if let Some(h) = item_details_ui(ui, &self.rel, d) {
                                    navigate = Some(h);
                                }
                            }
                            None => {
                                ui.label("Select an item");
                            }
                        }
                    });
            });
        egui::ScrollArea::horizontal()
            .id_salt("rel_table_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .sense(egui::Sense::click())
                    .max_scroll_height(avail)
                    .column(Column::initial(240.0).resizable(true).clip(true))
                    .column(Column::initial(180.0).resizable(true).clip(true))
                    .column(Column::initial(70.0))
                    .column(Column::remainder())
                    .header(20.0, |mut h| {
                        for t in ["Name", "Type", "Offset", "Length"] {
                            h.col(|ui| {
                                ui.strong(t);
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(18.0, self.rows.len(), |mut row| {
                            let i = self.rows[row.index()];
                            let d = &self.rel.datas[i];
                            row.set_selected(self.selected == Some(i));
                            row.col(|ui| {
                                ui.label(d.name_string());
                            });
                            row.col(|ui| {
                                ui.label(self.rel.type_name(d));
                            });
                            row.col(|ui| {
                                ui.label(d.data_offset.to_string());
                            });
                            row.col(|ui| {
                                ui.label(d.data_length.to_string());
                            });
                            if row.response().clicked() {
                                self.selected = Some(i);
                            }
                        });
                    });
            });
        if let Some(h) = navigate
            && let Some(&i) = self.rel.data_dict.get(&h)
        {
            self.selected = Some(i);
            self.search.clear();
            self.refilter();
        }
    }
}
