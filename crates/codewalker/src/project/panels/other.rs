//! Remaining panels: `EditYbnPanel`, `EditYbnBoundsPanel`, `EditYbnBoundPolyPanel`,
//! `EditYbnBoundVertexPanel`, `EditScenarioYmtPanel` / `EditAudioFilePanel` (raw files),
//! `EditProjectPanel`, `WelcomePanel`, `EditMultiPanel`, `GenerateLODLightsPanel`,
//! `GenerateNavMeshPanel` and `DeleteGrassPanel`.

use cw_render::egui;
use cw_resource::bounds::{BoundPolygon, Bounds, BoundsData};
use glam::Vec3;

use super::widgets::*;
use super::{FileCtx, PanelCtx, item_buttons};
use crate::project::cwproj::ProjectFileKind;
use crate::project::model::Project;

/// `EditYbnPanel`.
pub fn ybn_panel(ui: &mut egui::Ui, cx: &mut FileCtx<'_>, path: &str, b: &mut Bounds) -> bool {
    grid(ui, "ybn_panel", |ui| {
        row(ui, "Type:", |ui| ui.label(format!("{:?}", b.bounds_type)));
        row(ui, "Children:", |ui| {
            ui.label(
                b.composite()
                    .map_or("-".to_string(), |c| c.children.len().to_string()),
            )
        });
        row(ui, "File location:", |ui| ui.label(path));
        row(ui, "Project path:", |ui| ui.label(&cx.project_path));
    });
    false
}

/// `EditYbnBoundsPanel`: the common bounds header fields.
pub fn bounds_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, b: &mut Bounds) -> bool {
    let mut c = false;
    ui.heading(format!("{:?}", b.bounds_type));
    grid(ui, "bounds", |ui| {
        row(ui, "BB Min:", |ui| c |= vec3_edit(ui, &mut b.box_min));
        row(ui, "BB Max:", |ui| c |= vec3_edit(ui, &mut b.box_max));
        row(ui, "BB Center:", |ui| c |= vec3_edit(ui, &mut b.box_center));
        row(ui, "BS Center:", |ui| {
            c |= vec3_edit(ui, &mut b.sphere_center)
        });
        row(ui, "BS Radius:", |ui| {
            c |= f32_edit(ui, &mut b.sphere_radius)
        });
        row(ui, "Margin:", |ui| c |= f32_edit(ui, &mut b.margin));
        row(ui, "Volume:", |ui| c |= f32_edit(ui, &mut b.volume));
        row(ui, "Unk Vector:", |ui| {
            c |= vec3_edit(ui, &mut b.unknown_60h)
        });
        row(ui, "Material:", |ui| {
            c |= int_edit(ui, &mut b.material_index)
        });
        row(ui, "Procedural ID:", |ui| {
            c |= int_edit(ui, &mut b.procedural_id)
        });
        row(ui, "Room ID / Ped Density:", |ui| {
            c |= int_edit(ui, &mut b.room_id_and_ped_density)
        });
        row(ui, "Unk Flags:", |ui| c |= int_edit(ui, &mut b.unk_flags));
        row(ui, "Poly Flags:", |ui| c |= int_edit(ui, &mut b.poly_flags));
        row(ui, "Material Colour:", |ui| {
            c |= int_edit(ui, &mut b.material_color_index)
        });
    });
    if cx.item.index > 0 {
        let (s, r, t) = b.transform.to_scale_rotation_translation();
        let mut pos = t;
        let mut scale = s;
        let mut rot = glam::Vec4::new(r.x, r.y, r.z, r.w);
        egui::CollapsingHeader::new("Composite child transform")
            .default_open(true)
            .show(ui, |ui| {
                grid(ui, "bounds_xform", |ui| {
                    let a = row(ui, "Position:", |ui| vec3_edit(ui, &mut pos));
                    let bb = row(ui, "Rotation:", |ui| vec4_edit(ui, &mut rot));
                    let cc = row(ui, "Scale:", |ui| vec3_edit(ui, &mut scale));
                    if a || bb || cc {
                        let q = glam::Quat::from_xyzw(rot.x, rot.y, rot.z, rot.w).normalize();
                        b.transform = glam::Mat4::from_scale_rotation_translation(scale, q, pos);
                        b.transform_inv = b.transform.inverse();
                        c = true;
                    }
                });
            });
    }
    match &b.data {
        BoundsData::Geometry(g) => ui.label(format!(
            "Geometry: {} vertices, {} polygons",
            g.vertices.len(),
            g.polygons.len()
        )),
        BoundsData::Bvh(g) => ui.label(format!(
            "BVH geometry: {} vertices, {} polygons",
            g.geometry.vertices.len(),
            g.geometry.polygons.len()
        )),
        BoundsData::Composite(cm) => ui.label(format!("Composite: {} children", cm.children.len())),
        _ => ui.label(""),
    };
    ui.separator();
    if cx.item.index > 0 {
        item_buttons(ui, cx, "Delete Bounds", Some(b.box_center));
    }
    c
}

/// `EditYbnBoundVertexPanel`.
pub fn bound_vertex_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, v: &mut Vec3) -> bool {
    let mut c = false;
    grid(ui, "bound_vertex", |ui| {
        row(ui, "Position:", |ui| c |= vec3_edit(ui, v));
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Vertex", Some(*v));
    c
}

/// `EditYbnBoundPolyPanel`.
pub fn bound_poly_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, p: &mut BoundPolygon) -> bool {
    let mut c = false;
    ui.heading(
        p.polygon_type()
            .map_or("Polygon".into(), |t| format!("{t:?}")),
    );
    grid(ui, "bound_poly", |ui| match p {
        BoundPolygon::Triangle(t) => {
            row(ui, "Area:", |ui| c |= f32_edit(ui, &mut t.tri_area));
            for (i, idx) in t.tri_index.iter_mut().enumerate() {
                row(ui, &format!("Vertex {}:", i + 1), |ui| {
                    c |= int_edit(ui, idx)
                });
            }
            for (i, idx) in t.edge_index.iter_mut().enumerate() {
                row(ui, &format!("Edge {}:", i + 1), |ui| c |= int_edit(ui, idx));
            }
        }
        BoundPolygon::Sphere(s) => {
            row(ui, "Vertex:", |ui| c |= int_edit(ui, &mut s.sphere_index));
            row(ui, "Radius:", |ui| c |= f32_edit(ui, &mut s.sphere_radius));
        }
        BoundPolygon::Capsule(s) => {
            row(ui, "Vertex 1:", |ui| {
                c |= int_edit(ui, &mut s.capsule_index1)
            });
            row(ui, "Vertex 2:", |ui| {
                c |= int_edit(ui, &mut s.capsule_index2)
            });
            row(ui, "Radius:", |ui| c |= f32_edit(ui, &mut s.capsule_radius));
        }
        BoundPolygon::Box(s) => {
            for (i, idx) in s.box_index.iter_mut().enumerate() {
                row(ui, &format!("Vertex {}:", i + 1), |ui| {
                    c |= int_edit(ui, idx)
                });
            }
        }
        BoundPolygon::Cylinder(s) => {
            row(ui, "Vertex 1:", |ui| {
                c |= int_edit(ui, &mut s.cylinder_index1)
            });
            row(ui, "Vertex 2:", |ui| {
                c |= int_edit(ui, &mut s.cylinder_index2)
            });
            row(ui, "Radius:", |ui| {
                c |= f32_edit(ui, &mut s.cylinder_radius)
            });
        }
        #[allow(unreachable_patterns)]
        _ => {
            row(ui, "", |ui| ui.label("Unknown polygon type"));
        }
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Polygon", None);
    c
}

/// Raw files (scenario ymt, audio rel, drawables, textures): file info only.
pub fn raw_file_panel(
    ui: &mut egui::Ui,
    cx: &mut FileCtx<'_>,
    kind: ProjectFileKind,
    name: &str,
    path: &str,
    bytes: &[u8],
) {
    ui.heading(name);
    grid(ui, "raw_file", |ui| {
        row(ui, "Type:", |ui| ui.label(kind.label()));
        row(ui, "Size:", |ui| {
            ui.label(crate::filetype::format_size(bytes.len() as u64))
        });
        row(ui, "File location:", |ui| ui.label(path));
        row(ui, "Project path:", |ui| ui.label(&cx.project_path));
    });
    let note = match kind {
        ProjectFileKind::Scenario => {
            "Scenario region editing (points, chains, clusters, entity overrides) is not available yet; the file is kept and saved unchanged."
        }
        ProjectFileKind::AudioRel => {
            "Audio rel editing (ambient zones / rules, static emitters, interiors) is not available yet; the file is kept and saved unchanged."
        }
        _ => "This file is part of the project and is saved unchanged.",
    };
    ui.weak(note);
}

/// `EditProjectPanel`.
pub fn project_panel(ui: &mut egui::Ui, p: &mut Project) -> bool {
    let mut c = false;
    grid(ui, "project_panel", |ui| {
        row(ui, "Name:", |ui| {
            c |= string_edit(ui, "proj_name", &mut p.file.name)
        });
        row(ui, "Version:", |ui| ui.label(p.file.version.to_string()));
        row(ui, "File:", |ui| {
            ui.label(p.file.filepath.display().to_string())
        });
        row(ui, "Files:", |ui| ui.label(p.files.len().to_string()));
    });
    if c {
        p.has_changed = true;
    }
    c
}

/// `WelcomePanel`.
pub fn welcome_panel(ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(30.0);
        ui.heading("Welcome to the CodeWalker Project Window!");
        ui.add_space(10.0);
        ui.label("Create a new project (File → New → Project) or open one (File → Open Project...).");
        ui.label("Add files with File → New / Open Files..., then add items from the file menus.");
        ui.label("Items of project files are drawn in the World view and replace the game's ymaps of the same name.");
    });
}

/// State of the tool panels.
#[derive(Clone, Debug)]
pub struct ToolState {
    /// `GenerateLODLightsPanel` name.
    pub lod_lights_name: String,
    /// `GenerateNavMeshPanel` min (x, y).
    pub nav_min: [f32; 2],
    /// `GenerateNavMeshPanel` max (x, y).
    pub nav_max: [f32; 2],
    /// `DeleteGrassPanel` mode (0 disabled, 1 batch, 2 ymap, 3 project ymaps, 4 any).
    pub delete_grass_mode: u8,
    /// Delete brush radius.
    pub delete_grass_radius: f32,
    /// Status line of the tool panels.
    pub status: String,
    /// A generator is running (its Generate button is disabled, `GenerateButton.Enabled`).
    pub busy: bool,
    /// Progress text written by the running generator (`UpdateStatus`).
    pub progress: std::sync::Arc<std::sync::Mutex<String>>,
}

impl Default for ToolState {
    fn default() -> Self {
        Self {
            lod_lights_name: "myproject".into(),
            nav_min: [0.0, 0.0],
            nav_max: [50.0, 50.0],
            delete_grass_mode: 0,
            delete_grass_radius: 5.0,
            status: "Ready to generate".into(),
            busy: false,
            progress: Default::default(),
        }
    }
}

/// Which tool panel is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolPanel {
    /// `GenerateLODLightsPanel`.
    LodLights,
    /// `GenerateNavMeshPanel`.
    NavMesh,
    /// `DeleteGrassPanel`.
    DeleteGrass,
    /// `EditProjectManifestPanel`.
    Manifest,
}

/// Tool panel result.
pub enum ToolResult {
    /// Nothing.
    None,
    /// Generate LOD lights from the project ymaps' light entities.
    GenerateLodLights,
    /// Generate nav meshes for the min / max area.
    GenerateNavMesh,
    /// Delete grass instances around the camera.
    DeleteGrass,
}

fn progress_label(ui: &mut egui::Ui, s: &ToolState) {
    if s.busy {
        let p = s.progress.lock().map(|p| p.clone()).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(p);
        });
    } else {
        ui.label(&s.status);
    }
}

/// Show a tool panel.
pub fn tool_panel(
    ui: &mut egui::Ui,
    t: ToolPanel,
    s: &mut ToolState,
    manifest: &str,
) -> ToolResult {
    let mut r = ToolResult::None;
    match t {
        ToolPanel::LodLights => {
            ui.heading("LOD Lights Generator");
            grid(ui, "gen_lodlights", |ui| {
                row(ui, "Name:", |ui| {
                    ui.text_edit_singleline(&mut s.lod_lights_name)
                });
            });
            if ui
                .add_enabled(!s.busy, egui::Button::new("Generate"))
                .clicked()
            {
                r = ToolResult::GenerateLodLights;
            }
            progress_label(ui, s);
        }
        ToolPanel::NavMesh => {
            ui.heading("Nav Mesh Generator");
            grid(ui, "gen_navmesh", |ui| {
                row(ui, "Min: (X, Y)", |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.nav_min[0]));
                        ui.add(egui::DragValue::new(&mut s.nav_min[1]));
                    })
                });
                row(ui, "Max: (X, Y)", |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.nav_max[0]));
                        ui.add(egui::DragValue::new(&mut s.nav_max[1]));
                    })
                });
            });
            ui.weak("(Nav meshes will only be generated for this area)");
            if ui
                .add_enabled(!s.busy, egui::Button::new("Generate"))
                .clicked()
            {
                r = ToolResult::GenerateNavMesh;
            }
            progress_label(ui, s);
        }
        ToolPanel::DeleteGrass => {
            ui.heading("Delete Grass");
            ui.label("Delete Grass Brush Mode");
            for (v, l) in [
                (0u8, "Disabled"),
                (1, "Delete In This Batch"),
                (2, "Delete In This YMAP"),
                (3, "Delete In Any Project YMAP"),
                (4, "Delete In Any YMAP"),
            ] {
                ui.radio_value(&mut s.delete_grass_mode, v, l);
            }
            ui.add(egui::Slider::new(&mut s.delete_grass_radius, 0.5..=50.0).text("Radius"));
            ui.weak("Deletes the grass instances within the radius around the camera focus.");
            if ui
                .add_enabled(s.delete_grass_mode != 0, egui::Button::new("Delete now"))
                .clicked()
            {
                r = ToolResult::DeleteGrass;
            }
            ui.label(&s.status);
        }
        ToolPanel::Manifest => {
            ui.heading("Manifest Generator");
            ui.label("_manifest.ymf content for the project ymaps (XML):");
            let mut text = manifest.to_string();
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .code_editor()
                    .desired_rows(20)
                    .desired_width(640.0),
            );
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(manifest.to_string());
            }
        }
    }
    r
}
