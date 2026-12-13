//! Cloth dictionary viewer (YLD): the cloths of the dictionary with their controllers, verlet
//! simulations, bone ids and a plot of the simulation vertices.

use cw_core::JenkIndex;
use cw_formats::yld::{CharacterCloth, ClothDictionary};
use cw_render::egui;
use egui_extras::{Column, TableBuilder};

use super::{ViewCtx, Viewer};
use crate::filetype::LoadedFile;

/// Cloth dictionary viewer.
pub struct YldViewer {
    name: String,
    dict: ClothDictionary,
    selected: usize,
    /// Verlet cloth shown in the vertex table and plot.
    verlet: usize,
    /// Plot axes: 0 = XY, 1 = XZ, 2 = YZ.
    plane: usize,
}

fn cloth_label(c: &CharacterCloth) -> String {
    JenkIndex::global()
        .get(c.name_hash)
        .unwrap_or_else(|| format!("0x{:08X}", c.name_hash))
}

fn plot(ui: &mut egui::Ui, pts: &[[f32; 2]]) {
    let size = egui::vec2(ui.available_width().min(420.0), 300.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, egui::Color32::from_gray(24));
    if pts.is_empty() {
        return;
    }
    let (mut min, mut max) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in pts {
        for k in 0..2 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    let span = [(max[0] - min[0]).max(1e-4), (max[1] - min[1]).max(1e-4)];
    let scale = ((rect.width() - 20.0) / span[0]).min((rect.height() - 20.0) / span[1]);
    let centre = egui::pos2(rect.center().x, rect.center().y);
    let mid = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5];
    for p in pts {
        let x = centre.x + (p[0] - mid[0]) * scale;
        let y = centre.y - (p[1] - mid[1]) * scale;
        painter.circle_filled(
            egui::pos2(x, y),
            2.0,
            egui::Color32::from_rgb(120, 200, 255),
        );
    }
}

impl YldViewer {
    /// Parse a YLD file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let dict = ClothDictionary::from_resource(file.resource()?)
            .map_err(|e| format!("{}: {e}", file.name))?;
        Ok(Self {
            name: file.name.clone(),
            dict,
            selected: 0,
            verlet: 0,
            plane: 0,
        })
    }

    fn detail(&mut self, ui: &mut egui::Ui) {
        let Some(c) = self.dict.cloths.get(self.selected) else {
            ui.label("Empty cloth dictionary");
            return;
        };
        ui.heading(cloth_label(c));
        egui::Grid::new("yld_props")
            .striped(true)
            .num_columns(2)
            .show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    ui.label(k);
                    ui.label(v);
                    ui.end_row();
                };
                row("Name hash", format!("0x{:08X}", c.name_hash));
                row("Vertices (Unknown_10h)", c.vertices.len().to_string());
                row("Bone ids", c.bone_ids.len().to_string());
                row("Unknown_90h", c.unknown_90h.len().to_string());
                row(
                    "Bound",
                    c.bound
                        .as_ref()
                        .map_or("none".into(), |b| format!("{:?}", b.bounds_type)),
                );
                let t = c.transform.to_cols_array();
                row(
                    "Transform translation",
                    format!("{:.3}, {:.3}, {:.3}", t[12], t[13], t[14]),
                );
                if let Some(ct) = &c.controller {
                    row("Controller name", ct.name.clone());
                    row("Controller type", ct.kind.to_string());
                    row(
                        "Bridge vertex count",
                        format!("{:?}", ct.bridge_vertex_count),
                    );
                    row("Has morph controller", ct.has_morph_controller.to_string());
                    row("Verlet cloths", ct.verlet_cloths.len().to_string());
                    row("Indices", ct.indices.len().to_string());
                    row("Controller vertices", ct.vertices.len().to_string());
                    row(
                        "Bone weights/indices",
                        ct.bone_weights_inds.len().to_string(),
                    );
                    row("Controller bone ids", ct.bone_ids.len().to_string());
                }
            });
        let Some(ct) = &c.controller else { return };
        if ct.verlet_cloths.is_empty() {
            return;
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Verlet cloth");
            for i in 0..ct.verlet_cloths.len() {
                ui.selectable_value(&mut self.verlet, i, (i + 1).to_string());
            }
            ui.separator();
            ui.label("Plot");
            for (i, l) in ["XY", "XZ", "YZ"].iter().enumerate() {
                ui.selectable_value(&mut self.plane, i, *l);
            }
        });
        let v = &ct.verlet_cloths[self.verlet.min(ct.verlet_cloths.len() - 1)];
        ui.label(format!(
            "{} vertices, {} constraints, bounding box {:?} .. {:?}",
            v.vertices.len(),
            v.constraint_count,
            v.bb_min,
            v.bb_max
        ));
        let axes = [[0, 1], [0, 2], [1, 2]][self.plane];
        let pts: Vec<[f32; 2]> = v
            .vertices
            .iter()
            .map(|p| {
                let a = p.to_array();
                [a[axes[0]], a[axes[1]]]
            })
            .collect();
        plot(ui, &pts);
        ui.add_space(6.0);
        TableBuilder::new(ui)
            .id_salt("yld_verts")
            .striped(true)
            .column(Column::auto())
            .column(Column::auto())
            .column(Column::auto())
            .column(Column::auto())
            .column(Column::remainder())
            .max_scroll_height(260.0)
            .header(18.0, |mut h| {
                for t in ["#", "X", "Y", "Z", "W"] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(16.0, v.vertices.len(), |mut row| {
                    let i = row.index();
                    let p = v.vertices[i];
                    row.col(|ui| {
                        ui.label(i.to_string());
                    });
                    for x in [p.x, p.y, p.z, p.w] {
                        row.col(|ui| {
                            ui.monospace(format!("{x:.4}"));
                        });
                    }
                });
            });
    }
}

impl Viewer for YldViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _cx: &mut ViewCtx<'_>) {
        egui::Panel::left("yld_list")
            .resizable(true)
            .default_size(240.0)
            .size_range(100.0..=700.0)
            .show(ui, |ui| {
                ui.label(format!("{} cloths", self.dict.cloths.len()));
                egui::ScrollArea::both()
                    .id_salt("yld_scroll_1")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        for (i, c) in self.dict.cloths.iter().enumerate() {
                            if ui
                                .selectable_label(self.selected == i, cloth_label(c))
                                .clicked()
                            {
                                self.selected = i;
                                self.verlet = 0;
                            }
                        }
                    });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::both()
                .id_salt("yld_scroll_2")
                .auto_shrink([false; 2])
                .show(ui, |ui| self.detail(ui));
        });
    }
}
