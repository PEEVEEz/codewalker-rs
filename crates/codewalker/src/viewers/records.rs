//! YVR vehicle record and YWR waypoint record viewers: a table plus a top-down path plot.

use cw_formats::yvr::YvrFile;
use cw_formats::ywr::YwrFile;
use cw_render::egui;
use egui_extras::{Column, TableBuilder};

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::filetype::LoadedFile;

/// One table row: position and a list of cell strings.
struct Rec {
    pos: [f32; 3],
    cells: Vec<String>,
}

/// Record viewer (YVR or YWR).
pub struct RecordsViewer {
    name: String,
    headers: Vec<&'static str>,
    recs: Vec<Rec>,
    xml: String,
    selected: Option<usize>,
    show_plot: bool,
    save: Option<Pending<String>>,
}

fn resource(file: &LoadedFile) -> Result<&cw_core::RawResource, String> {
    file.resource
        .as_ref()
        .ok_or_else(|| format!("{}: not a resource file", file.name))
}

impl RecordsViewer {
    /// Vehicle records.
    pub fn yvr(file: &LoadedFile) -> Result<Self, String> {
        let y =
            YvrFile::from_resource(resource(file)?).map_err(|e| format!("{}: {e}", file.name))?;
        let recs = y
            .entries
            .iter()
            .map(|e| {
                let (v, r, f) = (e.velocity(), e.right(), e.forward());
                Rec {
                    pos: e.position.to_array(),
                    cells: vec![
                        format!("{:.3}", e.position.x),
                        format!("{:.3}", e.position.y),
                        format!("{:.3}", e.position.z),
                        format!("{:.3}", e.time as f32 / 1000.0),
                        format!("{:.3}", v.x),
                        format!("{:.3}", v.y),
                        format!("{:.3}", v.z),
                        format!("{:.3}", r.x),
                        format!("{:.3}", r.y),
                        format!("{:.3}", r.z),
                        format!("{:.3}", f.x),
                        format!("{:.3}", f.y),
                        format!("{:.3}", f.z),
                        format!("{:.3}", e.steering()),
                        format!("{:.3}", e.gas_pedal()),
                        format!("{:.3}", e.brake_pedal()),
                        e.handbrake().to_string(),
                    ],
                }
            })
            .collect();
        Ok(Self {
            name: file.name.clone(),
            headers: vec![
                "X Pos",
                "Y Pos",
                "Z Pos",
                "Time",
                "X Velocity",
                "Y Velocity",
                "Z Velocity",
                "Right X",
                "Right Y",
                "Right Z",
                "Fwd X",
                "Fwd Y",
                "Fwd Z",
                "Steer Angle",
                "Gas Power",
                "Brake Power",
                "Handbrake",
            ],
            recs,
            xml: y.to_xml(),
            selected: None,
            show_plot: true,
            save: None,
        })
    }

    /// Waypoint records.
    pub fn ywr(file: &LoadedFile) -> Result<Self, String> {
        let y =
            YwrFile::from_resource(resource(file)?).map_err(|e| format!("{}: {e}", file.name))?;
        let recs = y
            .entries
            .iter()
            .map(|e| Rec {
                pos: e.position.to_array(),
                cells: vec![
                    format!("{:.3}", e.position.x),
                    format!("{:.3}", e.position.y),
                    format!("{:.3}", e.position.z),
                    e.unk0.to_string(),
                    e.unk1.to_string(),
                    e.unk2.to_string(),
                    e.unk3.to_string(),
                ],
            })
            .collect();
        Ok(Self {
            name: file.name.clone(),
            headers: vec![
                "Position X",
                "Position Y",
                "Position Z",
                "Unk0",
                "Unk1",
                "Unk2",
                "Unk3",
            ],
            recs,
            xml: y.to_xml(),
            selected: None,
            show_plot: true,
            save: None,
        })
    }

    fn plot(&self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), ui.available_height().max(150.0)),
            egui::Sense::hover(),
        );
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 2.0, egui::Color32::from_gray(24));
        if self.recs.is_empty() {
            return;
        }
        let (mut minx, mut maxx, mut miny, mut maxy) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for r in &self.recs {
            minx = minx.min(r.pos[0]);
            maxx = maxx.max(r.pos[0]);
            miny = miny.min(r.pos[1]);
            maxy = maxy.max(r.pos[1]);
        }
        let span = (maxx - minx).max(maxy - miny).max(0.001);
        let scale = (rect.width().min(rect.height()) - 20.0) / span;
        let map = |x: f32, y: f32| {
            egui::pos2(
                rect.left() + 10.0 + (x - minx) * scale,
                rect.bottom() - 10.0 - (y - miny) * scale,
            )
        };
        let n = self.recs.len();
        let pts: Vec<egui::Pos2> = self.recs.iter().map(|r| map(r.pos[0], r.pos[1])).collect();
        for (i, w) in pts.windows(2).enumerate() {
            let t = i as f32 / n.max(2) as f32;
            let c =
                egui::Color32::from_rgb((60.0 + 195.0 * t) as u8, (220.0 - 120.0 * t) as u8, 80);
            p.line_segment([w[0], w[1]], egui::Stroke::new(1.5, c));
        }
        if let Some(s) = self.selected.and_then(|i| pts.get(i)) {
            p.circle_filled(*s, 5.0, egui::Color32::YELLOW);
        }
    }
}

impl Viewer for RecordsViewer {
    fn title(&self) -> String {
        format!("{} [records]", self.name)
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        super::toolbar_scroll(ui, "records_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{} records", self.recs.len()));
                ui.checkbox(&mut self.show_plot, "Path plot");
                if ui.button("Copy to clipboard").clicked() {
                    let mut t = self.headers.join("\t");
                    for r in &self.recs {
                        t.push('\n');
                        t.push_str(&r.cells.join("\t"));
                    }
                    ui.ctx().copy_text(t);
                }
                if ui.button("Export XML...").clicked() && self.save.is_none() {
                    let x = self.xml.clone();
                    self.save = Some(save_as_job(
                        ui.ctx(),
                        format!("{}.xml", self.name),
                        ("XML", &["xml"]),
                        move || Ok(x.into_bytes()),
                    ));
                }
            })
        });
        if self.show_plot {
            egui::Panel::bottom("rec_plot")
                .default_size(220.0)
                .resizable(true)
                .show(ui, |ui| self.plot(ui));
        }
        egui::ScrollArea::horizontal()
            .id_salt("records_table_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut t = TableBuilder::new(ui)
                    .striped(true)
                    .sense(egui::Sense::click());
                for _ in &self.headers {
                    t = t.column(Column::auto().at_least(60.0));
                }
                t.header(20.0, |mut h| {
                    for n in &self.headers {
                        h.col(|ui| {
                            ui.strong(*n);
                        });
                    }
                })
                .body(|body| {
                    body.rows(18.0, self.recs.len(), |mut row| {
                        let i = row.index();
                        row.set_selected(self.selected == Some(i));
                        for c in &self.recs[i].cells {
                            row.col(|ui| {
                                ui.label(c);
                            });
                        }
                        if row.response().clicked() {
                            self.selected = Some(i);
                        }
                    });
                });
            });
    }
}
