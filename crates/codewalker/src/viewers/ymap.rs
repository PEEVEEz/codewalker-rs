//! YMAP viewer: entity table (archetype, position, LOD level, flags) plus the XML of the file.
//! Double-clicking an entity moves the world view camera there.

use std::sync::Arc;

use cw_core::JenkIndex;
use cw_meta::{YmapFile, meta_to_xml};
use cw_render::egui;
use egui_extras::{Column, TableBuilder};
use glam::Vec3;

use super::{AppAction, Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::filetype::LoadedFile;

/// Name of a `rage__eLodType` value.
pub fn lod_level_name(l: i32) -> &'static str {
    match l {
        0 => "DEPTH_HD",
        1 => "HD",
        2 => "LOD",
        3 => "SLOD1",
        4 => "SLOD2",
        5 => "SLOD3",
        6 => "SLOD4",
        7 => "ORPHANHD",
        _ => "?",
    }
}

/// YMAP viewer.
pub struct YmapViewer {
    name: String,
    ymap: Arc<YmapFile>,
    names: Vec<String>,
    filter: String,
    rows: Vec<usize>,
    show_xml: bool,
    xml: Option<String>,
    xml_job: Option<Pending<String>>,
    save: Option<Pending<String>>,
}

impl YmapViewer {
    /// Parse a YMAP.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let y =
            YmapFile::from_resource(file.resource()?).map_err(|e| format!("{}: {e}", file.name))?;
        let idx = JenkIndex::global();
        let names = y
            .all_entities
            .iter()
            .map(|e| idx.name_or_hex(e.def.archetype_name))
            .collect();
        let rows = (0..y.all_entities.len()).collect();
        Ok(Self {
            name: file.name.clone(),
            ymap: Arc::new(y),
            names,
            filter: String::new(),
            rows,
            show_xml: false,
            xml: None,
            xml_job: None,
            save: None,
        })
    }
}

impl Viewer for YmapViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        if let Some(j) = &mut self.xml_job
            && let Some(r) = j.poll()
        {
            self.xml_job = None;
            match r {
                Ok(x) => self.xml = Some(x),
                Err(e) => cx.toasts.error(e),
            }
        }
        let y = self.ymap.clone();
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.show_xml, false, "Entities");
            ui.selectable_value(&mut self.show_xml, true, "XML");
            ui.separator();
            ui.label(format!(
                "{} entities, {} car generators, {} timecycle modifiers, {} box occluders, {} occlude models, {} grass batches, {} LOD lights",
                y.all_entities.len(),
                y.car_generators.len(),
                y.time_cycle_modifiers.len(),
                y.box_occluders.len(),
                y.occlude_models.len(),
                y.grass_batches.len(),
                y.lod_light_hash.len(),
            ));
        });
        ui.label(format!(
            "name: {}  parent: {}  flags: {:#x}  content flags: {:#x}  streaming extents: {:.0?} - {:.0?}",
            y.name, y.parent, y.flags, y.content_flags, y.streaming_extents_min, y.streaming_extents_max
        ));
        ui.separator();
        if self.show_xml {
            if self.xml.is_none() && self.xml_job.is_none() {
                let y2 = y.clone();
                self.xml_job = Some(Pending::spawn(ui.ctx(), "converting", move || {
                    Ok(meta_to_xml(&y2.meta))
                }));
            }
            match &self.xml {
                Some(x) => {
                    if ui.button("Save XML...").clicked() && self.save.is_none() {
                        let x = x.clone();
                        self.save = Some(save_as_job(
                            ui.ctx(),
                            format!("{}.xml", self.name),
                            ("XML", &["xml"]),
                            move || Ok(x.into_bytes()),
                        ));
                    }
                    egui::ScrollArea::both()
                        .id_salt("ymap_scroll_1")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let mut s = x.as_str();
                            ui.add(
                                egui::TextEdit::multiline(&mut s)
                                    .code_editor()
                                    .desired_width(f32::INFINITY),
                            );
                        });
                }
                None => super::spinner(ui, "Converting to XML..."),
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.label("Filter archetype:");
            if ui
                .add(egui::TextEdit::singleline(&mut self.filter).desired_width(200.0))
                .changed()
            {
                let f = self.filter.to_lowercase();
                self.rows = (0..self.names.len())
                    .filter(|&i| f.is_empty() || self.names[i].to_lowercase().contains(&f))
                    .collect();
            }
            ui.label("(double-click a row to go there in the world view)");
        });
        let mut goto: Option<Vec3> = None;
        TableBuilder::new(ui)
            .striped(true)
            .sense(egui::Sense::click())
            .column(Column::exact(50.0))
            .column(Column::initial(200.0).resizable(true).clip(true))
            .column(Column::initial(200.0).resizable(true))
            .column(Column::initial(80.0))
            .column(Column::initial(70.0))
            .column(Column::initial(70.0))
            .column(Column::initial(60.0))
            .column(Column::remainder())
            .header(20.0, |mut h| {
                for t in [
                    "#",
                    "Archetype",
                    "Position",
                    "LOD level",
                    "LOD dist",
                    "Flags",
                    "Parent",
                    "Children",
                ] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(18.0, self.rows.len(), |mut row| {
                    let i = self.rows[row.index()];
                    let e = &y.all_entities[i];
                    let d = &e.def;
                    row.col(|ui| {
                        ui.label(i.to_string());
                    });
                    row.col(|ui| {
                        ui.label(&self.names[i]);
                    });
                    row.col(|ui| {
                        ui.label(format!(
                            "{:.2}, {:.2}, {:.2}",
                            d.position.x, d.position.y, d.position.z
                        ));
                    });
                    row.col(|ui| {
                        ui.label(lod_level_name(d.lod_level));
                    });
                    row.col(|ui| {
                        ui.label(format!("{:.0}", d.lod_dist));
                    });
                    row.col(|ui| {
                        ui.monospace(format!("{:#x}", d.flags));
                    });
                    row.col(|ui| {
                        ui.label(d.parent_index.to_string());
                    });
                    row.col(|ui| {
                        ui.label(d.num_children.to_string());
                    });
                    if row.response().double_clicked() {
                        goto = Some(d.position);
                    }
                });
            });
        if let Some(p) = goto {
            cx.actions
                .push(AppAction::ShowWorldAt(p + Vec3::new(0.0, -15.0, 8.0)));
        }
    }
}
