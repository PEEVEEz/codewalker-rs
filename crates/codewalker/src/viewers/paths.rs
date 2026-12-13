//! YND (path nodes) and YNV (navmesh) viewers: lines / translucent triangles in a 3D view.

use std::collections::HashMap;

use cw_formats::{YndFile, YnvFile};
use cw_render::{Aabb, Scene, Viewport3d, egui};
use glam::Vec3;

use super::{ViewCtx, Viewer};
use crate::filetype::LoadedFile;

/// Debug geometry for path nodes (shared with the world view).
pub fn ynd_geometry(f: &YndFile, scene: &mut Scene) {
    let pos: HashMap<(u16, u16), Vec3> = f
        .nodes
        .iter()
        .map(|n| ((n.area_id(), n.node_id()), n.position))
        .collect();
    for n in &f.nodes {
        let col = if n.off_road() {
            [120, 200, 255, 255]
        } else {
            [255, 200, 60, 255]
        };
        // small cross at the node
        let p = n.position;
        scene.add_line(p - Vec3::Z * 0.3, p + Vec3::Z * 1.0, col);
        for l in &n.links {
            if let Some(&q) = pos.get(&(l.area_id, l.node_id)) {
                let c = if l.is_two_way() {
                    [80, 255, 120, 220]
                } else {
                    [255, 90, 90, 220]
                };
                scene.add_line(p + Vec3::Z * 0.2, q + Vec3::Z * 0.2, c);
            }
        }
    }
}

/// Debug geometry for a navmesh (shared with the world view).
pub fn ynv_geometry(f: &YnvFile, scene: &mut Scene) {
    for poly in &f.polys {
        let v = &poly.vertices;
        if v.len() < 3 {
            continue;
        }
        let h = (poly.index as u32).wrapping_mul(2654435761);
        let c = [
            40 + (h & 0x3f) as u8,
            120 + ((h >> 8) & 0x7f) as u8,
            60 + ((h >> 16) & 0x3f) as u8,
            110,
        ];
        for i in 1..v.len() - 1 {
            scene.add_triangle(v[0], v[i], v[i + 1], c);
        }
        for i in 0..v.len() {
            scene.add_line(v[i], v[(i + 1) % v.len()], [20, 60, 30, 160]);
        }
    }
}

/// 3D viewer for path / navmesh data.
pub struct PathsViewer {
    name: String,
    scene: Scene,
    info: Vec<String>,
    viewport: Viewport3d,
    bounds: Aabb,
    framed: bool,
}

impl PathsViewer {
    fn new(name: String, scene: Scene, info: Vec<String>) -> Self {
        let bounds = Aabb::from_points(
            scene
                .lines
                .iter()
                .chain(&scene.triangles)
                .map(|v| Vec3::from_array(v.position)),
        );
        let mut viewport = Viewport3d::orbit();
        viewport.options.show_grid = false;
        Self {
            name,
            scene,
            info,
            viewport,
            bounds,
            framed: false,
        }
    }

    /// Path node viewer.
    pub fn ynd(file: &LoadedFile) -> Result<Self, String> {
        let f = YndFile::from_resource_named(file.resource()?, &file.name)
            .map_err(|e| format!("{}: {e}", file.name))?;
        let mut scene = Scene::default();
        ynd_geometry(&f, &mut scene);
        let info = vec![
            format!("Nodes: {}", f.nodes.len()),
            format!("Links: {}", f.links.len()),
            format!("Junctions: {}", f.junctions.len()),
            format!("Cell: {}, {}", f.cell_x, f.cell_y),
            format!("Bounds: {:.0?} - {:.0?}", f.bb_min, f.bb_max),
        ];
        Ok(Self::new(file.name.clone(), scene, info))
    }

    /// Navmesh viewer.
    pub fn ynv(file: &LoadedFile) -> Result<Self, String> {
        let f =
            YnvFile::from_resource(file.resource()?).map_err(|e| format!("{}: {e}", file.name))?;
        let mut scene = Scene::default();
        ynv_geometry(&f, &mut scene);
        let info = vec![
            format!("Vertices: {}", f.vertices.len()),
            format!("Polygons: {}", f.polys.len()),
            format!("Portals: {}", f.portals.len()),
            format!("Points: {}", f.points.len()),
        ];
        Ok(Self::new(file.name.clone(), scene, info))
    }
}

impl Viewer for PathsViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        egui::Panel::right("paths_side")
            .default_size(220.0)
            .resizable(true)
            .size_range(120.0..=700.0)
            .show(ui, |ui| {
                super::panel_scroll(ui, "paths_side_scroll", |ui| {
                    ui.heading(&self.name);
                    for l in &self.info {
                        ui.label(l);
                    }
                    ui.separator();
                    if ui.button("Reset camera").clicked() {
                        self.framed = false;
                    }
                    ui.checkbox(&mut self.viewport.options.show_grid, "Grid");
                    if self.bounds.is_valid() {
                        let c = self.bounds.center();
                        if ui
                            .button("Show in world view")
                            .on_hover_text("Teleport the world view camera here")
                            .clicked()
                        {
                            cx.actions
                                .push(super::AppAction::ShowWorldAt(c + Vec3::Z * 50.0));
                        }
                    }
                })
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(r) = cx.renderer.as_deref_mut() else {
                ui.label("3D rendering is not available.");
                return;
            };
            if !self.framed {
                self.framed = true;
                if self.bounds.is_valid() {
                    self.viewport.camera.frame_aabb(&self.bounds);
                    self.viewport.options.grid_z = self.bounds.min.z;
                }
            }
            let _ = self.viewport.show(ui, r, &self.scene);
        });
    }
}
