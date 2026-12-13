//! Distant lights viewer (`distantlights*.dat`): a pannable, zoomable top-down plot of the light
//! nodes with the cell grid, the path list and the file statistics.

use cw_formats::distantlights::DistantLightsFile;
use cw_render::egui;

use super::{ViewCtx, Viewer};
use crate::filetype::LoadedFile;

/// Distant lights viewer.
pub struct DistantLightsViewer {
    name: String,
    file: DistantLightsFile,
    /// World units per screen pixel.
    scale: f32,
    /// World position at the centre of the plot.
    centre: egui::Vec2,
    show_grid: bool,
    show_paths: bool,
    selected_path: Option<usize>,
    framed: bool,
}

fn path_colour(i: usize) -> egui::Color32 {
    let hue = (i as f32 * 0.618_034) % 1.0;
    egui::ecolor::Hsva::new(hue, 0.7, 1.0, 1.0).into()
}

impl DistantLightsViewer {
    /// Parse a distant lights file; `distantlights_hd` files use the HD grid.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let hd = file.name.to_ascii_lowercase().contains("_hd");
        let f = DistantLightsFile::from_bytes(&file.bytes, hd)
            .map_err(|e| format!("{}: {e}", file.name))?;
        Ok(Self {
            name: file.name.clone(),
            file: f,
            scale: 16.0,
            centre: egui::Vec2::ZERO,
            show_grid: true,
            show_paths: true,
            selected_path: None,
            framed: false,
        })
    }
}

impl Viewer for DistantLightsViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _cx: &mut ViewCtx<'_>) {
        let f = &self.file;
        egui::Panel::left("dl_side")
            .resizable(true)
            .default_size(260.0)
            .size_range(100.0..=700.0)
            .show(ui, |ui| {
                ui.label(format!(
                    "{} nodes, {} paths, {} cells ({}x{} of {} units){}",
                    f.nodes.len(),
                    f.paths.len(),
                    f.cell_count,
                    f.grid_size,
                    f.grid_size,
                    f.cell_size,
                    if f.hd { ", HD" } else { "" }
                ));
                ui.checkbox(&mut self.show_grid, "Cell grid");
                ui.checkbox(&mut self.show_paths, "Connect nodes of a path");
                ui.separator();
                let rh = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                egui::ScrollArea::both()
                    .id_salt("distant_lights_scroll_1")
                    .auto_shrink([false; 2])
                    .show_rows(ui, rh, f.paths.len(), |ui, range| {
                        for i in range {
                            let p = &f.paths[i];
                            let t = format!(
                                "Path {i}: {} nodes at ({}, {}) size {}x{}",
                                p.node_count, p.center_x, p.center_y, p.size_x, p.size_y
                            );
                            if ui
                                .selectable_label(self.selected_path == Some(i), t)
                                .clicked()
                            {
                                self.selected_path = Some(i);
                                self.centre = egui::vec2(p.center_x as f32, p.center_y as f32);
                                self.scale = (p.size_x.max(p.size_y) as f32 / 300.0).max(0.2);
                            }
                        }
                    });
            });
        let avail = ui.available_size();
        let (rect, resp) = ui.allocate_exact_size(avail, egui::Sense::click_and_drag());
        if !self.framed {
            self.framed = true;
            let world = (f.grid_size * f.cell_size) as f32;
            self.scale = (world / rect.width().min(rect.height()).max(1.0)).max(0.1);
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            self.centre += egui::vec2(-d.x, d.y) * self.scale;
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.scale = (self.scale * (1.0 - scroll * 0.002)).clamp(0.05, 200.0);
            }
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(14));
        let to_screen = |x: f32, y: f32| {
            egui::pos2(
                rect.center().x + (x - self.centre.x) / self.scale,
                rect.center().y - (y - self.centre.y) / self.scale,
            )
        };
        if self.show_grid {
            let origin = -8192.0f32;
            let cs = f.cell_size as f32;
            let stroke = egui::Stroke::new(1.0, egui::Color32::from_gray(45));
            for i in 0..=f.grid_size {
                let v = origin + i as f32 * cs;
                painter.line_segment(
                    [
                        to_screen(v, origin),
                        to_screen(v, origin + f.grid_size as f32 * cs),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        to_screen(origin, v),
                        to_screen(origin + f.grid_size as f32 * cs, v),
                    ],
                    stroke,
                );
            }
        }
        for (pi, p) in f.paths.iter().enumerate() {
            let selected = self.selected_path == Some(pi);
            let col = if selected {
                egui::Color32::WHITE
            } else {
                path_colour(pi)
            };
            let nodes = f.path_nodes(p);
            let mut prev: Option<egui::Pos2> = None;
            for n in nodes {
                let pt = to_screen(n.x as f32, n.y as f32);
                if !rect.expand(4.0).contains(pt) {
                    prev = None;
                    continue;
                }
                painter.circle_filled(pt, if selected { 2.5 } else { 1.5 }, col);
                if self.show_paths
                    && let Some(a) = prev
                {
                    painter.line_segment([a, pt], egui::Stroke::new(0.5, col.gamma_multiply(0.5)));
                }
                prev = Some(pt);
            }
        }
        if let Some(pos) = resp.hover_pos() {
            let wx = (pos.x - rect.center().x) * self.scale + self.centre.x;
            let wy = -(pos.y - rect.center().y) * self.scale + self.centre.y;
            painter.text(
                rect.left_bottom() + egui::vec2(6.0, -6.0),
                egui::Align2::LEFT_BOTTOM,
                format!("{wx:.0}, {wy:.0}"),
                egui::FontId::monospace(12.0),
                egui::Color32::LIGHT_GRAY,
            );
        }
    }
}
