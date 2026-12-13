//! Model viewer (`ModelForm`) for YDR / YDD / YFT / YBN: orbit camera, drawable list, LOD
//! selector, model / geometry tree with visibility toggles, shader and texture names, and view
//! options (wireframe, textures, vertex colours, shading, collision, skeleton, bounding boxes,
//! grid).
//!
//! Textures come from the embedded dictionary, a same-named YTD next to the file on disk, and
//! (with the game loaded) same-named YTDs in the archives (`name`, `name` without `_hi`,
//! `name+hi`), found with `RpfManager::entries_by_short_name_hash`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cw_core::{JenkIndex, joaat_lower};
use cw_render::{
    Aabb, CameraMode, Instance, LineVertex, ModelId, ModelInput, Renderer, Scene, Shading,
    Viewport3d, ViewportOutput, egui,
};
use cw_resource::drawable::{LightAttributes, Skeleton};
use cw_resource::pose::SkeletonPose;
use cw_resource::shader::{ShaderFx, ShaderParamValue};
use cw_resource::texture::TextureDictionary;
use cw_rpf::RpfManager;
use glam::{Mat3, Mat4, Quat, Vec3, Vec4};

use super::anim::{AnimPlayer, GamePicker};
use super::{OpenCtx, Pending, ViewCtx, Viewer, poll_save};
use crate::convert::{
    ConvertedDrawable, LODS, ModelFile, TextureCtx, TextureSet, build_material, collision_colour,
    convert_drawable, lod_name,
};
use crate::filetype::{FileSource, LoadedFile, ViewMode};
use crate::world::widget::{TransformWidget, WidgetChange, WidgetMode, WidgetView};

/// Everything the viewer needs, built on a worker thread.
pub struct ModelData {
    drawables: Vec<ConvertedDrawable>,
    /// Light attributes per drawable.
    lights: Vec<Vec<LightAttributes>>,
    /// The texture dictionaries (kept to rebuild materials after parameter edits).
    texset: Arc<TextureSet>,
    collision: Vec<[Vec3; 3]>,
    texture_summary: String,
    missing_textures: Vec<String>,
}

/// GPU state of one drawable.
#[derive(Default)]
struct DrawableGpu {
    /// `[lod][model][geometry]` uploaded model ids (`None` = empty/failed geometry).
    ids: [Vec<Vec<Option<ModelId>>>; 4],
    uploaded: [bool; 4],
    model_visible: [Vec<bool>; 4],
    geom_visible: [Vec<Vec<bool>>; 4],
}

static VIEWER_UID: AtomicU64 = AtomicU64::new(1);

/// Which geometry the materials window shows: `(drawable, lod, model, geometry)`.
type GeomRef = (usize, usize, usize, usize);

/// The model viewer.
pub struct ModelViewer {
    name: String,
    source: FileSource,
    ext: String,
    data: ModelData,
    gpu: Vec<DrawableGpu>,
    selected: usize,
    show_all: bool,
    lod: usize,
    viewport: Viewport3d,
    scene: Scene,
    framed: bool,
    show_collision: bool,
    show_skeleton: bool,
    show_bboxes: bool,
    show_geometry: bool,
    extra_ytds: Vec<PathBuf>,
    rebuild: Option<Pending<ModelData>>,
    ocx: OpenCtx,
    save: Option<Pending<String>>,
    error: Option<String>,
    uid: u64,
    /// Animation playback.
    anim: AnimPlayer,
    /// Pose per drawable (from its own or the external skeleton).
    poses: Vec<Option<SkeletonPose>>,
    pose_dirty: bool,
    /// Skeleton taken from another file (peds: the fragment skeleton for a drawable dictionary).
    ext_skeleton: Option<(String, Skeleton)>,
    skel_job: Option<Pending<(String, Skeleton)>>,
    skel_picker: GamePicker,
    materials_open: bool,
    mat_sel: Option<GeomRef>,
    mat_changed: Option<GeomRef>,
    lights_open: bool,
    light_sel: usize,
    show_light_gizmos: bool,
    /// The transform widget of the selected light (`ModelForm.Widget`), shown while the Lights
    /// window is open.
    widget: TransformWidget,
    /// Absolute transform of the bone of the selected light (for the widget), from the last scene.
    widget_bone: Option<Mat4>,
    /// Height of the 3D view in points (for the widget size), from the last frame.
    view_height: f32,
    control_light_dir: bool,
    sun_angles: (f32, f32),
}

fn load_ytd_entry(mgr: &RpfManager, short_name: &str) -> Option<(u32, TextureDictionary)> {
    let h = joaat_lower(short_name);
    let e = mgr.entries_by_short_name_hash(h).into_iter().find(|e| {
        e.entry().extension().eq_ignore_ascii_case("ytd")
            || e.name().to_ascii_lowercase().ends_with(".ytd")
    })?;
    let r = e.extract_resource().ok()?;
    match TextureDictionary::from_resource(&r) {
        Ok(d) => Some((joaat_lower(e.path()), d)),
        Err(err) => {
            log::warn!("{}: {err}", e.path());
            None
        }
    }
}

fn load_ytd_disk(p: &std::path::Path) -> Result<TextureDictionary, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let r = cw_rpf::parse_rsc7(&bytes).map_err(|e| format!("{}: {e}", p.display()))?;
    TextureDictionary::from_resource(&r).map_err(|e| format!("{}: {e}", p.display()))
}

/// Build the viewer data for a model file (blocking).
pub fn build_model_data(
    file: &LoadedFile,
    ocx: &OpenCtx,
    extra_ytds: &[PathBuf],
) -> Result<ModelData, String> {
    let model = ModelFile::parse(&file.ext, file.resource()?)?;
    let stem = file.stem().to_string();
    let salt = file.source.salt();

    // texture dictionaries: embedded, extra, sibling on disk, same-named in the game
    let mut set = TextureSet::default();
    for (i, d) in model.embedded_textures().into_iter().enumerate() {
        set.add(salt.wrapping_add(i as u32), d.clone());
    }
    for p in extra_ytds {
        match load_ytd_disk(p) {
            Ok(d) => set.add(joaat_lower(&p.display().to_string()), d),
            Err(e) => log::warn!("{e}"),
        }
    }
    if let FileSource::Disk(p) = &file.source {
        for cand in [
            format!("{stem}.ytd"),
            format!("{}.ytd", stem.trim_end_matches("_hi")),
        ] {
            let sib = p.with_file_name(&cand);
            if sib.is_file()
                && let Ok(d) = load_ytd_disk(&sib)
            {
                set.add(joaat_lower(&sib.display().to_string()), d);
            }
        }
    }
    if let Some(mgr) = &ocx.manager {
        let mut cands = vec![stem.clone()];
        if let Some(s) = stem.strip_suffix("_hi") {
            cands.push(s.to_string());
        }
        cands.push(format!("{stem}+hi"));
        for c in cands {
            if let Some((h, d)) = load_ytd_entry(mgr, &c) {
                set.add(h, d);
            }
        }
    }

    let set = Arc::new(set);
    let with_children = false;
    let sources = model.sources(&stem, with_children);
    let lights: Vec<Vec<LightAttributes>> = sources.iter().map(|s| s.lights.to_vec()).collect();
    let mut tex = TextureCtx {
        set: &set,
        supports_bc: ocx.supports_bc,
        emitted: Default::default(),
        sources: Default::default(),
        known: None,
    };
    let mut drawables = Vec::new();
    for s in &sources {
        let shader_for = |g: &cw_resource::drawable::DrawableGeometry| s.shader_for(g);
        drawables.push(convert_drawable(
            &s.name,
            s.base,
            &shader_for,
            &mut tex,
            None,
        ));
    }
    let mut collision = Vec::new();
    for b in model.collision() {
        collision.extend(b.to_triangles());
    }
    let mut missing: Vec<String> = drawables
        .iter()
        .flat_map(|d| d.lods.iter().flatten())
        .flat_map(|m| &m.geometries)
        .flat_map(|g| &g.info.textures)
        .filter(|(_, _, found)| !found)
        .map(|(_, t, _)| t.clone())
        .collect();
    missing.sort();
    missing.dedup();
    Ok(ModelData {
        texture_summary: format!(
            "{} dictionaries, {} textures, {} missing",
            set.dicts.len(),
            set.texture_count(),
            missing.len()
        ),
        missing_textures: missing,
        drawables,
        lights,
        texset: set,
        collision,
    })
}

impl ModelViewer {
    /// Parse and convert a model file (blocking).
    pub fn new(file: &LoadedFile, ocx: &OpenCtx) -> Result<Self, String> {
        let data = build_model_data(file, ocx, &[])?;
        if data.drawables.is_empty() && data.collision.is_empty() {
            return Err(format!("{}: nothing to display", file.name));
        }
        let ybn = file.ext == "ybn";
        let mut v = Self {
            name: file.name.clone(),
            source: file.source.clone(),
            ext: file.ext.clone(),
            gpu: Vec::new(),
            data,
            selected: 0,
            show_all: false,
            lod: 0,
            viewport: Viewport3d::orbit(),
            scene: Scene::default(),
            framed: false,
            show_collision: ybn,
            show_skeleton: false,
            show_bboxes: false,
            show_geometry: true,
            extra_ytds: Vec::new(),
            rebuild: None,
            ocx: ocx.clone(),
            save: None,
            error: None,
            uid: VIEWER_UID.fetch_add(1, Ordering::Relaxed),
            anim: AnimPlayer::new(),
            poses: Vec::new(),
            pose_dirty: true,
            ext_skeleton: None,
            skel_job: None,
            skel_picker: GamePicker::default(),
            materials_open: false,
            mat_sel: None,
            mat_changed: None,
            lights_open: false,
            light_sel: 0,
            show_light_gizmos: true,
            widget: TransformWidget {
                visible: false,
                ..Default::default()
            },
            widget_bone: None,
            view_height: 600.0,
            control_light_dir: false,
            sun_angles: (0.6, 0.9),
        };
        // `ModelForm`: Widget.SnapAngleDegrees = 0
        v.widget.set_snap_angle_degrees(0.0);
        v.reset_gpu_state();
        v.rebuild_poses();
        v.lod = v
            .data
            .drawables
            .first()
            .and_then(|d| d.best_lod(0))
            .unwrap_or(0);
        Ok(v)
    }

    fn reset_gpu_state(&mut self) {
        self.gpu = self
            .data
            .drawables
            .iter()
            .map(|d| {
                let mut g = DrawableGpu::default();
                for l in 0..4 {
                    g.model_visible[l] = vec![true; d.lods[l].len()];
                    g.geom_visible[l] = d.lods[l]
                        .iter()
                        .map(|m| vec![true; m.geometries.len()])
                        .collect();
                }
                g
            })
            .collect();
    }

    fn free_gpu(&mut self, renderer: &mut Renderer) {
        for g in &mut self.gpu {
            for lod in &mut g.ids {
                for id in lod.iter().flatten().flatten() {
                    renderer.remove_model(*id);
                }
                lod.clear();
            }
            g.uploaded = [false; 4];
        }
    }

    /// Upload the LOD of a drawable if needed; true when something was uploaded.
    fn ensure_uploaded(&mut self, renderer: &mut Renderer, d: usize, lod: usize) -> bool {
        let (Some(conv), Some(gpu)) = (self.data.drawables.get_mut(d), self.gpu.get_mut(d)) else {
            return false;
        };
        if gpu.uploaded[lod] {
            return false;
        }
        gpu.uploaded[lod] = true;
        gpu.ids[lod] = conv.lods[lod]
            .iter_mut()
            .map(|m| {
                m.geometries
                    .iter_mut()
                    .map(|g| {
                        if g.mesh.positions.is_empty() {
                            return None;
                        }
                        // keep the mesh: material edits and skeleton changes re-upload it
                        Some(renderer.upload_model(&ModelInput {
                            meshes: vec![g.mesh.clone()],
                        }))
                    })
                    .collect()
            })
            .collect();
        true
    }

    /// Recreate the skeleton poses (after loading or after a skeleton change).
    fn rebuild_poses(&mut self) {
        let ext = self.ext_skeleton.as_ref().map(|e| &e.1);
        self.poses = self
            .data
            .drawables
            .iter()
            .map(|d| ext.or(d.skeleton.as_ref()).map(SkeletonPose::new))
            .collect();
        self.pose_dirty = true;
    }

    /// Use `skel` for every drawable (re-uploads the models).
    fn set_ext_skeleton(&mut self, name: String, skel: Skeleton, renderer: Option<&mut Renderer>) {
        let n = skel.bones.len();
        for d in &mut self.data.drawables {
            d.bind_skeleton(n);
        }
        self.ext_skeleton = Some((name, skel));
        if let Some(r) = renderer {
            self.free_gpu(r);
        }
        self.rebuild_poses();
    }

    /// The light the widget edits: the selected light of the selected drawable while the Lights
    /// window is open (`ModelForm.selectedLight` with `editingLights`).
    fn widget_light(&self) -> Option<&LightAttributes> {
        if !self.lights_open || self.data.drawables.is_empty() {
            return None;
        }
        let d = self.selected.min(self.data.drawables.len() - 1);
        self.data.lights.get(d)?.get(self.light_sel)
    }

    fn widget_view(&self, ray: cw_render::Ray) -> WidgetView {
        let proj = self.viewport.camera.projection != cw_render::ProjectionMode::Perspective;
        WidgetView {
            cam_pos: self.viewport.camera.eye(),
            ray,
            height_px: self.view_height.max(1.0),
            ortho_size: proj.then_some(self.viewport.camera.ortho_size),
        }
    }

    /// `ModelLightForm.UpdateWidgetTransform`: put the widget on the selected light (not while it
    /// is being dragged), and add its geometry to the scene.
    fn draw_light_widget(&mut self) {
        let bone = self.widget_bone;
        let Some((pos, rot, scale)) = self.widget_light().map(|l| {
            let mut pos = l.position;
            if let Some(m) = bone {
                pos = m.transform_point3(pos);
            }
            let scale = match l.light_type {
                4 => Vec3::new(l.falloff, l.falloff, l.extent.x),
                2 => Vec3::new(l.cone_outer_angle, l.cone_inner_angle, l.falloff),
                _ => Vec3::splat(l.falloff),
            };
            (pos, light_orientation(l), scale)
        }) else {
            self.widget.visible = false;
            return;
        };
        self.widget.visible = true;
        if !self.widget.is_dragging() {
            self.widget.set_transform(pos, rot, scale);
        }
        let ray = cw_render::Ray {
            origin: self.viewport.camera.eye(),
            dir: Vec3::Z,
        };
        let view = self.widget_view(ray);
        self.widget.draw(&mut self.scene, &view);
    }

    /// Hit test and drag of the light widget with this frame's mouse (`ModelForm_MouseDown` /
    /// `Widget_OnPositionChange`, `Widget_OnRotationChange`, `Widget_OnScaleChange`).
    fn update_light_widget(&mut self, out: &ViewportOutput) {
        self.view_height = out.rect.height();
        if !self.widget.visible || self.widget_light().is_none() {
            self.viewport.mouse_grabbed = false;
            return;
        }
        let Some(ray) = out.hover_ray.or(out.primary_pressed_ray) else {
            if !out.left_down {
                self.widget.set_dragging(false);
            }
            self.viewport.mouse_grabbed = self.widget.is_dragging();
            return;
        };
        let view = self.widget_view(ray);
        let mut change = None;
        if !self.widget.is_dragging() {
            self.widget.update(&view);
            if out.primary_pressed_ray.is_some() && self.widget.is_under_mouse() {
                self.widget.set_dragging(true);
            }
        }
        if self.widget.is_dragging() {
            if out.left_down {
                change = self.widget.update(&view);
            } else {
                self.widget.set_dragging(false);
            }
        }
        if let Some(ch) = change {
            self.apply_widget_change(ch);
        }
        self.viewport.mouse_grabbed = self.widget.is_under_mouse() || self.widget.is_dragging();
    }

    fn apply_widget_change(&mut self, ch: WidgetChange) {
        let bone = self.widget_bone;
        let d = self
            .selected
            .min(self.data.drawables.len().saturating_sub(1));
        let Some(l) = self
            .data
            .lights
            .get_mut(d)
            .and_then(|l| l.get_mut(self.light_sel))
        else {
            return;
        };
        match ch {
            WidgetChange::Position { new, .. } => {
                l.position = match bone {
                    Some(m) => m.inverse().transform_point3(new),
                    None => new,
                };
            }
            WidgetChange::Rotation { new, .. } => set_light_orientation(l, new),
            WidgetChange::Scale { new, .. } => match l.light_type {
                4 => {
                    l.falloff = new.x;
                    l.extent = Vec3::splat(new.z);
                }
                2 => {
                    l.falloff = new.z;
                    l.cone_inner_angle = new.y;
                    l.cone_outer_angle = new.x;
                }
                _ => l.falloff = new.z,
            },
        }
    }

    fn visible_drawables(&self) -> Vec<usize> {
        if self.show_all {
            (0..self.data.drawables.len()).collect()
        } else if self.data.drawables.is_empty() {
            Vec::new()
        } else {
            vec![self.selected.min(self.data.drawables.len() - 1)]
        }
    }

    fn build_scene(&mut self, renderer: &mut Renderer) {
        self.scene.clear();
        let lod = self.lod;
        let mut bounds = Aabb::EMPTY;
        let visible = self.visible_drawables();
        let mut repose = std::mem::take(&mut self.pose_dirty);
        for &d in &visible {
            repose |= self.ensure_uploaded(renderer, d, lod);
        }
        if repose {
            // evaluate the animation and skin the skinned meshes
            for &d in &visible {
                let Some(Some(pose)) = self.poses.get_mut(d) else {
                    continue;
                };
                self.anim.apply(pose);
                let palette = pose.skin().to_vec();
                for id in self.gpu[d].ids[lod].iter().flatten().flatten() {
                    if renderer.is_skinned_model(*id) {
                        renderer.set_skin_pose(*id, &palette);
                    }
                }
            }
        }
        self.widget_bone = None;
        for &d in &visible {
            let conv = &self.data.drawables[d];
            let gpu = &self.gpu[d];
            let pose = self.poses.get(d).and_then(|p| p.as_ref());
            let has_transforms = pose.is_some()
                && self
                    .ext_skeleton
                    .as_ref()
                    .map(|e| &e.1)
                    .or(conv.skeleton.as_ref())
                    .is_some_and(|s| !s.transformations.is_empty());
            if self.show_geometry {
                for (mi, model) in gpu.ids[lod].iter().enumerate() {
                    if !gpu.model_visible[lod].get(mi).copied().unwrap_or(true) {
                        continue;
                    }
                    // models attached to a bone (not skinned) follow it
                    let cm = &conv.lods[lod][mi];
                    let transform = match pose {
                        Some(p) if has_transforms && !cm.is_skin => p
                            .abs()
                            .get(cm.bone_index as usize)
                            .copied()
                            .unwrap_or(Mat4::IDENTITY),
                        _ => Mat4::IDENTITY,
                    };
                    for (gi, id) in model.iter().enumerate() {
                        let vis = gpu.geom_visible[lod]
                            .get(mi)
                            .and_then(|v| v.get(gi))
                            .copied()
                            .unwrap_or(true);
                        if let (true, Some(id)) = (vis, id) {
                            self.scene.instances.push(Instance::new(*id, transform));
                            if let Some(b) = renderer.model_aabb(*id) {
                                bounds = bounds.union(&b.transformed(&transform));
                            }
                        }
                    }
                }
            }
            if self.show_bboxes {
                let (mn, mx) = conv.bbox;
                if mn.cmple(mx).all() {
                    self.scene
                        .add_aabb_lines(&Aabb::new(mn, mx), [255, 255, 0, 255]);
                }
                for m in &conv.lods[lod] {
                    for g in &m.geometries {
                        let (mn, mx) = g.info.aabb;
                        if mn.cmple(mx).all() {
                            self.scene
                                .add_aabb_lines(&Aabb::new(mn, mx), [0, 200, 255, 200]);
                        }
                    }
                }
            }
            if self.show_skeleton {
                let lines: Vec<(Vec3, Vec3)> = match pose {
                    Some(p) => (0..p.len())
                        .filter_map(|i| {
                            let par = p.parent_of(i)?;
                            Some((p.abs()[par].w_axis.truncate(), p.abs()[i].w_axis.truncate()))
                        })
                        .collect(),
                    None => conv.skeleton_lines.clone(),
                };
                for (a, b) in lines {
                    self.scene
                        .overlay_lines
                        .push(LineVertex::new(a, [255, 120, 255, 255]));
                    self.scene
                        .overlay_lines
                        .push(LineVertex::new(b, [255, 255, 255, 255]));
                }
            }
            if self.lights_open
                && self.show_light_gizmos
                && d == self.selected.min(self.data.drawables.len() - 1)
                && let Some(l) = self.data.lights.get(d).and_then(|l| l.get(self.light_sel))
            {
                let bone = pose.and_then(|p| p.bone_index(l.bone_id).map(|i| p.abs()[i]));
                light_gizmo(&mut self.scene, l, bone);
                self.widget_bone = bone;
            }
        }
        self.draw_light_widget();
        if self.show_collision {
            for t in &self.data.collision {
                let c = collision_colour(t, [255, 140, 40, 110]);
                self.scene.add_triangle(t[0], t[1], t[2], c);
                bounds = bounds.union(&Aabb::from_points(t.iter().copied()));
            }
        }
        if !self.framed {
            self.framed = true;
            if !bounds.is_valid() {
                bounds = Aabb::from_points(
                    self.data.collision.iter().flatten().copied().chain(
                        self.data
                            .drawables
                            .iter()
                            .flat_map(|d| [d.bbox.0, d.bbox.1]),
                    ),
                );
            }
            if bounds.is_valid() {
                self.viewport.camera.frame_aabb(&bounds);
                self.viewport.options.grid_z = bounds.min.z;
            }
        }
    }

    fn skeleton_and_anim_ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        // external skeleton job
        if let Some(j) = &mut self.skel_job
            && let Some(r) = j.poll()
        {
            self.skel_job = None;
            match r {
                Ok((n, sk)) => {
                    cx.toasts
                        .info(format!("skeleton {n}: {} bones", sk.bones.len()));
                    self.set_ext_skeleton(n, sk, cx.renderer.as_deref_mut());
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        let bones = self
            .poses
            .get(self.selected)
            .and_then(|p| p.as_ref())
            .map(|p| p.len());
        egui::CollapsingHeader::new("Skeleton and animation")
            .default_open(bones.is_some())
            .show(ui, |ui| {
                match (&self.ext_skeleton, bones) {
                    (Some((n, _)), Some(b)) => ui.label(format!("Skeleton: {n} ({b} bones)")),
                    (None, Some(b)) => ui.label(format!("Skeleton: own ({b} bones)")),
                    _ => ui.label("No skeleton (animations need one)"),
                };
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("Load skeleton...")
                        .on_hover_text("YFT / YDR file")
                        .clicked()
                        && self.skel_job.is_none()
                        && let Some(p) = rfd::FileDialog::new()
                            .add_filter("Model", &["yft", "ydr", "ydd"])
                            .pick_file()
                    {
                        self.skel_job =
                            Some(Pending::spawn(ui.ctx(), "loading skeleton", move || {
                                let bytes = std::fs::read(&p)
                                    .map_err(|e| format!("{}: {e}", p.display()))?;
                                skeleton_from_bytes(&p.display().to_string(), &bytes)
                            }));
                    }
                    ui.add_enabled_ui(self.ocx.manager.is_some(), |ui| {
                        if ui.button("Skeleton from game...").clicked()
                            && let Some(m) = &self.ocx.manager
                        {
                            self.skel_picker.toggle(ui.ctx(), m, &[".yft", ".ydr"]);
                        }
                    });
                    if self.ext_skeleton.is_some() && ui.button("Own skeleton").clicked() {
                        self.ext_skeleton = None;
                        self.rebuild_poses();
                    }
                });
                if let Some(p) = self.skel_picker.ui(ui, "skel_list")
                    && let (Some(m), true) = (self.ocx.manager.clone(), self.skel_job.is_none())
                {
                    self.skel_job = Some(Pending::spawn(ui.ctx(), "loading skeleton", move || {
                        let bytes = m
                            .get_resource(&p)
                            .ok_or_else(|| format!("{p}: not found"))?
                            .map_err(|e| e.to_string())?;
                        skeleton_from_resource(&p, &bytes)
                    }));
                }
                ui.separator();
                self.anim.ui(ui, self.ocx.manager.as_ref());
            });
        ui.separator();
    }

    fn side_panel(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        super::panel_scroll(ui, "model_side_scroll", |ui| {
            ui.heading(&self.name);
            ui.label(&self.data.texture_summary);
            if !self.data.missing_textures.is_empty() {
                ui.collapsing("Missing textures", |ui| {
                    for t in &self.data.missing_textures {
                        ui.label(egui::RichText::new(t).color(egui::Color32::LIGHT_RED));
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Reset camera").clicked() {
                    self.framed = false;
                    self.viewport.camera.set_mode(CameraMode::Orbit);
                }
                if self.ext != "ybn" && ui.button("Textures").clicked() {
                    cx.actions.push(super::AppAction::Open(
                        self.source.clone(),
                        ViewMode::Texture,
                    ));
                }
                if self.ext != "ybn"
                    && ui
                        .button("Load YTD...")
                        .on_hover_text("Add a texture dictionary from disk")
                        .clicked()
                    && self.rebuild.is_none()
                {
                    let picked = rfd::FileDialog::new()
                        .add_filter("Texture dictionary", &["ytd"])
                        .pick_files();
                    if let Some(p) = picked {
                        self.extra_ytds.extend(p);
                        let src = self.source.clone();
                        let ocx = self.ocx.clone();
                        let extra = self.extra_ytds.clone();
                        self.rebuild = Some(Pending::spawn(ui.ctx(), "reloading", move || {
                            let f = src.load()?;
                            build_model_data(&f, &ocx, &extra)
                        }));
                    }
                }
                if self.ext != "ybn" && ui.button("Export OBJ...").clicked() && self.save.is_none()
                {
                    let src = self.source.clone();
                    let name = format!("{}.obj", crate::filetype::stem(&self.name));
                    self.save = Some(Pending::spawn_thread(ui.ctx(), "exporting", move || {
                        let Some(path) = rfd::FileDialog::new()
                            .set_file_name(&name)
                            .add_filter("Wavefront OBJ", &["obj"])
                            .save_file()
                        else {
                            return Ok(String::new());
                        };
                        let f = src.load()?;
                        crate::export::export_obj(&f, &path, None)
                    }));
                }
            });
            ui.horizontal_wrapped(|ui| {
                if self.ext != "ybn" {
                    ui.toggle_value(&mut self.materials_open, "Materials");
                    ui.toggle_value(&mut self.lights_open, "Lights");
                    if ui
                        .button("Save...")
                        .on_hover_text(
                            "Write the model with the edited shader parameters and lights \
                             (resource writer)",
                        )
                        .clicked()
                        && self.save.is_none()
                    {
                        let src = self.source.clone();
                        let edits = self.edits();
                        let stem = crate::filetype::stem(&self.name).to_string();
                        let name = self.name.clone();
                        self.save = Some(Pending::spawn_thread(ui.ctx(), "saving", move || {
                            let Some(path) = rfd::FileDialog::new()
                                .set_file_name(&name)
                                .add_filter("Model", &[stem_ext(&name)])
                                .save_file()
                            else {
                                return Ok(String::new());
                            };
                            let f = src.load()?;
                            let bytes = save_model_bytes(&f, &stem, &edits)?;
                            std::fs::write(&path, &bytes)
                                .map_err(|e| format!("{}: {e}", path.display()))?;
                            Ok(format!("Saved {} ({} bytes)", path.display(), bytes.len()))
                        }));
                    }
                }
            });
            ui.separator();

            // skeleton + animation
            self.skeleton_and_anim_ui(ui, cx);

            // drawables
            if self.data.drawables.len() > 1 {
                ui.checkbox(&mut self.show_all, "Show all drawables");
                egui::ScrollArea::vertical()
                    .id_salt("drawables")
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for (i, d) in self.data.drawables.iter().enumerate() {
                            if ui.selectable_label(i == self.selected, &d.name).clicked() {
                                self.selected = i;
                                self.framed = false;
                                if let Some(l) = d.best_lod(self.lod) {
                                    self.lod = l;
                                }
                            }
                        }
                    });
                ui.separator();
            }

            // LOD
            if let Some(d) = self.data.drawables.get(self.selected) {
                ui.horizontal(|ui| {
                    ui.label("LOD:");
                    for (i, l) in LODS.iter().enumerate() {
                        let enabled = !d.lods[i].is_empty();
                        ui.add_enabled_ui(enabled, |ui| {
                            ui.selectable_value(&mut self.lod, i, lod_name(*l));
                        });
                    }
                });
                ui.label(format!(
                    "LOD distances: {:.0} / {:.0} / {:.0} / {:.0}",
                    d.lod_dists[0], d.lod_dists[1], d.lod_dists[2], d.lod_dists[3]
                ));
                if d.bone_count > 0 {
                    ui.label(format!("Skeleton: {} bones", d.bone_count));
                }
            }
            ui.separator();

            // view options
            ui.collapsing("Options", |ui| {
                let o = &mut self.viewport.options;
                let line = cx
                    .renderer
                    .as_ref()
                    .is_some_and(|r| r.supports_polygon_line());
                ui.add_enabled(line, egui::Checkbox::new(&mut o.wireframe, "Wireframe"));
                ui.checkbox(&mut o.textured, "Textured");
                ui.checkbox(&mut o.vertex_colours, "Vertex colours");
                ui.checkbox(&mut o.backface_cull, "Back-face culling");
                ui.horizontal(|ui| {
                    ui.label("Shading:");
                    ui.selectable_value(&mut o.shading, Shading::Lit, "Lit");
                    ui.selectable_value(&mut o.shading, Shading::Unlit, "Unlit");
                    ui.selectable_value(&mut o.shading, Shading::Normals, "Normals");
                });
                ui.checkbox(
                    &mut self.control_light_dir,
                    "Control light direction (right-drag)",
                );
                if ui
                    .add(
                        egui::Slider::new(
                            &mut self.sun_angles.0,
                            -std::f32::consts::PI..=std::f32::consts::PI,
                        )
                        .text("Light azimuth"),
                    )
                    .changed()
                    | ui.add(
                        egui::Slider::new(&mut self.sun_angles.1, 0.05..=1.57)
                            .text("Light elevation"),
                    )
                    .changed()
                {
                    let (az, el) = self.sun_angles;
                    o.sun_dir = Vec3::new(az.cos() * el.cos(), az.sin() * el.cos(), el.sin());
                }
                ui.checkbox(&mut o.show_grid, "Grid");
                ui.checkbox(&mut o.show_sky, "Sky");
                ui.checkbox(&mut self.show_geometry, "Show geometry");
                ui.checkbox(&mut self.show_collision, "Show collision")
                    .on_hover_text(format!("{} triangles", self.data.collision.len()));
                ui.checkbox(&mut self.show_skeleton, "Show skeleton");
                ui.checkbox(&mut self.show_bboxes, "Show bounding boxes");
            });
            ui.separator();

            // model / geometry tree
            let lod = self.lod;
            let sel = self.selected;
            if let (Some(d), Some(gpu)) = (self.data.drawables.get(sel), self.gpu.get_mut(sel)) {
                let (mut verts, mut tris) = (0, 0);
                for (mi, m) in d.lods[lod].iter().enumerate() {
                    let id = ui.make_persistent_id(("model", sel, lod, mi));
                    egui::collapsing_header::CollapsingState::load_with_default_open(
                        ui.ctx(),
                        id,
                        true,
                    )
                    .show_header(ui, |ui| {
                        if let Some(v) = gpu.model_visible[lod].get_mut(mi) {
                            ui.checkbox(v, "");
                        }
                        ui.label(format!(
                            "Model {mi} ({} geometries, mask {:#x})",
                            m.geometries.len(),
                            m.render_mask
                        ));
                    })
                    .body(|ui| {
                        for (gi, g) in m.geometries.iter().enumerate() {
                            verts += g.info.vertices;
                            tris += g.info.triangles;
                            ui.horizontal(|ui| {
                                if let Some(v) = gpu.geom_visible[lod]
                                    .get_mut(mi)
                                    .and_then(|v| v.get_mut(gi))
                                {
                                    ui.checkbox(v, "");
                                }
                                let label = format!("Geometry {gi}: {}", g.info.shader);
                                ui.collapsing(label, |ui| {
                                    ui.label(format!(
                                        "{} vertices, {} triangles, bucket {}, {:?}",
                                        g.info.vertices,
                                        g.info.triangles,
                                        g.info.render_bucket,
                                        g.info.alpha
                                    ));
                                    if let Some(e) = &g.info.error {
                                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                                    }
                                    for (p, t, found) in &g.info.textures {
                                        let c = if *found {
                                            egui::Color32::LIGHT_GREEN
                                        } else {
                                            egui::Color32::LIGHT_RED
                                        };
                                        ui.colored_label(c, format!("{p}: {t}"));
                                    }
                                });
                            });
                        }
                    });
                }
                ui.separator();
                ui.label(format!(
                    "{verts} vertices, {tris} triangles (expanded models)"
                ));
            }
            if let Some(r) = cx.renderer.as_ref() {
                let s = r.stats;
                ui.label(format!(
                    "Drawn: {} instances, {} draw calls, {} triangles",
                    s.instances_drawn, s.draw_calls, s.triangles
                ));
            }
        });
    }
}

/// The first skeleton of a model resource (YFT / YDR / YDD).
fn skeleton_from_resource(
    name: &str,
    res: &cw_core::RawResource,
) -> Result<(String, Skeleton), String> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let model = ModelFile::parse(&ext, res)?;
    let short = name.rsplit(['/', '\\']).next().unwrap_or(name).to_string();
    model
        .sources("", false)
        .iter()
        .find_map(|s| s.base.skeleton.clone())
        .map(|sk| (short, sk))
        .ok_or_else(|| format!("{name}: no skeleton"))
}

/// As [`skeleton_from_resource`] for file bytes.
fn skeleton_from_bytes(name: &str, bytes: &[u8]) -> Result<(String, Skeleton), String> {
    let res = cw_rpf::parse_rsc7(bytes).map_err(|e| format!("{name}: {e}"))?;
    skeleton_from_resource(name, &res)
}

fn circle_lines(scene: &mut Scene, c: Vec3, a: Vec3, b: Vec3, r: f32, col: [u8; 4]) {
    const N: usize = 32;
    let mut prev = c + a * r;
    for i in 1..=N {
        let t = i as f32 / N as f32 * std::f32::consts::TAU;
        let p = c + a * (r * t.cos()) + b * (r * t.sin());
        scene.overlay_lines.push(LineVertex::new(prev, col));
        scene.overlay_lines.push(LineVertex::new(p, col));
        prev = p;
    }
}

fn overlay_line(scene: &mut Scene, a: Vec3, b: Vec3, col: [u8; 4]) {
    scene.overlay_lines.push(LineVertex::new(a, col));
    scene.overlay_lines.push(LineVertex::new(b, col));
}

/// Draw the shape of a light (`Renderer.RenderSelectionDrawableLight`): circles for a point light,
/// two cones for a spot light, a capsule outline for a capsule light. `bone` is the absolute
/// transform of the bone the light is attached to.
fn light_gizmo(scene: &mut Scene, l: &LightAttributes, bone: Option<Mat4>) {
    let blue = [0, 0, 255, 255];
    let white = [255, 255, 255, 255];
    let mut pos = l.position;
    let mut dir = l.direction;
    let mut tx = l.tangent;
    if let Some(m) = bone {
        pos = m.transform_point3(pos);
        dir = m.transform_vector3(dir);
        tx = m.transform_vector3(tx);
    }
    let ty = dir.cross(tx).normalize_or_zero();
    let extent = l.falloff;
    let deg = 0.017_453_29;
    let inner = l.cone_inner_angle.min(l.cone_outer_angle) * deg;
    let outer = l.cone_inner_angle.max(l.cone_outer_angle) * deg;
    let cone = |scene: &mut Scene, ang: f32, col: [u8; 4]| {
        let (r, h) = (ang.sin() * extent, ang.cos() * extent);
        let c = pos + dir * h;
        circle_lines(scene, c, tx, ty, r, col);
        for v in [tx, -tx, ty, -ty] {
            overlay_line(scene, pos, c + v * r, col);
        }
    };
    match l.light_type {
        1 => {
            circle_lines(scene, pos, Vec3::X, Vec3::Z, extent, white);
            circle_lines(scene, pos, Vec3::X, Vec3::Y, extent, white);
            circle_lines(scene, pos, Vec3::Y, Vec3::Z, extent, white);
        }
        2 => {
            cone(scene, outer, blue);
            cone(scene, inner, white);
        }
        4 => {
            let half = l.extent.x * 0.5;
            let (a, b) = (pos + tx * half, pos - tx * half);
            overlay_line(scene, a, b, white);
            for c in [a, b] {
                circle_lines(scene, c, dir, ty, extent, white);
                circle_lines(scene, c, dir, tx, extent, white);
            }
            for v in [dir, -dir, ty, -ty] {
                overlay_line(scene, a + v * extent, b + v * extent, white);
            }
        }
        _ => {
            // unknown type: a small cross
            for v in [Vec3::X, Vec3::Y, Vec3::Z] {
                overlay_line(scene, pos - v * 0.1, pos + v * 0.1, white);
            }
        }
    }
    // direction marker
    overlay_line(scene, pos, pos + dir * 0.3, [255, 200, 0, 255]);
}

/// `LightAttributes.Orientation` (getter): rows tangent, `direction x tangent`, direction; the
/// identity for point lights.
fn light_orientation(l: &LightAttributes) -> Quat {
    match l.light_type {
        2 | 4 => {
            let tx = l.tangent.normalize_or_zero();
            let ty = l.direction.cross(l.tangent).normalize_or_zero();
            if tx == Vec3::ZERO || ty == Vec3::ZERO {
                return Quat::IDENTITY;
            }
            Quat::from_mat3(&Mat3::from_cols(tx, ty, l.direction)).normalize()
        }
        _ => Quat::IDENTITY,
    }
}

/// `LightAttributes.Orientation` (setter): rotate direction and tangent by the change.
fn set_light_orientation(l: &mut LightAttributes, q: Quat) {
    let delta = q * light_orientation(l).inverse();
    l.direction = (delta * l.direction).normalize_or_zero();
    l.tangent = (delta * l.tangent).normalize_or_zero();
}

fn vec3_edit(ui: &mut egui::Ui, label: &str, v: &mut Vec3) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        for c in [&mut v.x, &mut v.y, &mut v.z] {
            changed |= ui.add(egui::DragValue::new(c).speed(0.01)).changed();
        }
    });
    changed
}

fn f32_edit(ui: &mut egui::Ui, label: &str, v: &mut f32) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(v).speed(0.01)).changed()
    })
    .inner
}

fn u8_edit(ui: &mut egui::Ui, label: &str, v: &mut u8) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(v)).changed()
    })
    .inner
}

fn hex_edit(ui: &mut egui::Ui, label: &str, v: &mut u32) -> bool {
    let mut t = format!("{v:#x}");
    let r = ui
        .horizontal(|ui| {
            ui.label(label);
            ui.add(egui::TextEdit::singleline(&mut t).desired_width(90.0))
        })
        .inner;
    if r.changed() {
        let tt = t.trim().trim_start_matches("0x").trim_start_matches("0X");
        if let Ok(n) = u32::from_str_radix(tt, 16) {
            *v = n;
            return true;
        }
    }
    false
}

/// The edits of the viewer that [`save_model_bytes`] writes back into the file.
pub struct ModelEdits {
    /// Edited shader copy per `[drawable][lod][model][geometry]`.
    shaders: Vec<[Vec<Vec<Option<ShaderFx>>>; 4]>,
    /// Edited light attributes per drawable.
    lights: Vec<Vec<LightAttributes>>,
}

fn stem_ext(name: &str) -> &str {
    name.rsplit_once('.').map_or("ydr", |(_, e)| e)
}

fn same_value(a: &ShaderParamValue, b: &ShaderParamValue) -> bool {
    match (a, b) {
        (ShaderParamValue::Vector(x), ShaderParamValue::Vector(y)) => x == y,
        (ShaderParamValue::Array(x), ShaderParamValue::Array(y)) => x == y,
        _ => true,
    }
}

/// Re-parse `file`, apply the shader parameter and light edits and build the resource file
/// (`to_resource_bytes` of the YDR / YDD / YFT writers).
pub fn save_model_bytes(
    file: &LoadedFile,
    stem: &str,
    edits: &ModelEdits,
) -> Result<Vec<u8>, String> {
    let mut model = ModelFile::parse(&file.ext, file.resource()?)?;
    // phase 1: which shaders of which drawable changed
    let mut changed: Vec<(usize, usize, ShaderFx)> = Vec::new();
    {
        let sources = model.sources(stem, false);
        for (d, s) in sources.iter().enumerate() {
            for (li, lod) in LODS.iter().enumerate() {
                for (mi, m) in s.base.models_for_lod(*lod).iter().enumerate() {
                    for (gi, g) in m.geometries.iter().enumerate() {
                        let Some(Some(fx)) = edits
                            .shaders
                            .get(d)
                            .and_then(|x| x[li].get(mi))
                            .and_then(|m| m.get(gi))
                        else {
                            continue;
                        };
                        let Some(orig) = s.shader_for(g) else {
                            continue;
                        };
                        let diff = fx.parameters_list.parameters.len()
                            == orig.parameters_list.parameters.len()
                            && fx
                                .parameters_list
                                .parameters
                                .iter()
                                .zip(&orig.parameters_list.parameters)
                                .any(|(a, b)| !same_value(&a.data, &b.data));
                        if diff
                            && !changed
                                .iter()
                                .any(|c| c.0 == d && c.1 == g.shader_id as usize)
                        {
                            changed.push((d, g.shader_id as usize, fx.clone()));
                        }
                    }
                }
            }
        }
    }
    // phase 2: write the values into the shader groups and the lights into the drawables
    let apply =
        |group: Option<&mut cw_resource::shader::ShaderGroup>, sid: usize, fx: &ShaderFx| {
            if let Some(dst) = group.and_then(|g| g.shaders.get_mut(sid)) {
                for (p, e) in dst
                    .parameters_list
                    .parameters
                    .iter_mut()
                    .zip(&fx.parameters_list.parameters)
                {
                    if matches!(
                        e.data,
                        ShaderParamValue::Vector(_) | ShaderParamValue::Array(_)
                    ) {
                        p.data = e.data.clone();
                    }
                }
            }
        };
    match &mut model {
        ModelFile::Ydr(dr) => {
            for (d, sid, fx) in &changed {
                if *d == 0 {
                    apply(dr.base.shader_group.as_mut(), *sid, fx);
                }
            }
            if let Some(l) = edits.lights.first() {
                dr.light_attributes.clone_from(l);
            }
            dr.to_resource_bytes().map_err(|e| e.to_string())
        }
        ModelFile::Ydd(dd) => {
            for (d, sid, fx) in &changed {
                if let Some(dr) = dd.drawables.get_mut(*d) {
                    apply(dr.base.shader_group.as_mut(), *sid, fx);
                }
            }
            for (dr, l) in dd.drawables.iter_mut().zip(&edits.lights) {
                dr.light_attributes.clone_from(l);
            }
            dd.to_resource_bytes().map_err(|e| e.to_string())
        }
        ModelFile::Yft(f) => {
            // every drawable of the fragment indexes the parent drawable's shader group
            for (_, sid, fx) in &changed {
                let parent = if f.drawable.is_some() {
                    f.drawable.as_mut()
                } else {
                    f.drawable_cloth.as_mut()
                };
                apply(parent.and_then(|d| d.base.shader_group.as_mut()), *sid, fx);
            }
            f.to_resource_bytes().map_err(|e| e.to_string())
        }
        ModelFile::Ybn(b) => b.to_resource_bytes().map_err(|e| e.to_string()),
    }
}

impl ModelViewer {
    /// Snapshot of the editable state (shader parameters, lights) for saving.
    fn edits(&self) -> ModelEdits {
        ModelEdits {
            shaders: self
                .data
                .drawables
                .iter()
                .map(|d| {
                    std::array::from_fn(|l| {
                        d.lods[l]
                            .iter()
                            .map(|m| m.geometries.iter().map(|g| g.shader.clone()).collect())
                            .collect()
                    })
                })
                .collect(),
            lights: self.data.lights.clone(),
        }
    }

    /// Rebuild the material of a geometry from its (edited) shader and upload it again.
    fn rebuild_material(&mut self, renderer: &mut Renderer, g: GeomRef) {
        let (d, lod, mi, gi) = g;
        let set = self.data.texset.clone();
        let mut tex = TextureCtx {
            set: &set,
            supports_bc: self.ocx.supports_bc,
            emitted: Default::default(),
            sources: Default::default(),
            known: None,
        };
        let Some(conv) = self
            .data
            .drawables
            .get_mut(d)
            .and_then(|x| x.lods[lod].get_mut(mi))
            .and_then(|m| m.geometries.get_mut(gi))
        else {
            return;
        };
        let Some(sh) = conv.shader.as_ref() else {
            return;
        };
        conv.mesh.material = build_material(sh, &mut tex, true);
        tex.restore_orphans(std::iter::once(&mut conv.mesh.material));
        let Some(slot) = self
            .gpu
            .get_mut(d)
            .and_then(|x| x.ids[lod].get_mut(mi))
            .and_then(|m| m.get_mut(gi))
        else {
            return;
        };
        if let Some(id) = slot.take() {
            renderer.remove_model(id);
        }
        *slot = Some(renderer.upload_model(&ModelInput {
            meshes: vec![conv.mesh.clone()],
        }));
        self.pose_dirty = true;
    }

    /// `ModelMatForm`: shader and parameters of the geometries of the selected LOD; vector values
    /// are editable and rebuild the material live.
    #[allow(deprecated)] // egui::Id::new is the right call for a per-window id; IdSalt migration is out of scope
    fn materials_window(&mut self, ctx: &egui::Context) {
        if !self.materials_open {
            return;
        }
        let mut open = self.materials_open;
        let d = self
            .selected
            .min(self.data.drawables.len().saturating_sub(1));
        let lod = self.lod;
        let mut changed = None;
        egui::Window::new("Materials")
            .id(egui::Id::new(("model_materials", self.uid)))
            .open(&mut open)
            .default_size([420.0, 460.0])
            .min_size([260.0, 200.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                let Some(conv) = self.data.drawables.get_mut(d) else {
                    ui.label("No drawable");
                    return;
                };
                let mut sel = self.mat_sel.filter(|s| s.0 == d && s.1 == lod);
                egui::ScrollArea::vertical()
                    .id_salt("mat_list")
                    .max_height(120.0)
                    .show(ui, |ui| {
                        for (mi, m) in conv.lods[lod].iter().enumerate() {
                            for (gi, g) in m.geometries.iter().enumerate() {
                                let me = (d, lod, mi, gi);
                                let label = format!("Model {mi} geometry {gi}: {}", g.info.shader);
                                if ui.selectable_label(sel == Some(me), label).clicked() {
                                    sel = Some(me);
                                }
                            }
                        }
                    });
                self.mat_sel = sel;
                ui.separator();
                let Some((_, _, mi, gi)) = sel else {
                    ui.label("Select a geometry.");
                    return;
                };
                let Some(g) = conv.lods[lod]
                    .get_mut(mi)
                    .and_then(|m| m.geometries.get_mut(gi))
                else {
                    return;
                };
                ui.label(format!(
                    "Shader: {}   bucket {}   {:?}",
                    g.info.shader, g.info.render_bucket, g.info.alpha
                ));
                let Some(sh) = g.shader.as_mut() else {
                    ui.label("No shader");
                    return;
                };
                egui::ScrollArea::both()
                    .id_salt("mat_params")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let hashes = sh.parameters_list.hashes.clone();
                        for (i, p) in sh.parameters_list.parameters.iter_mut().enumerate() {
                            let name = hashes.get(i).map_or_else(
                                || format!("param {i}"),
                                |h| JenkIndex::global().name_or_hex(h.0),
                            );
                            match &mut p.data {
                                ShaderParamValue::Texture(t) => {
                                    ui.horizontal(|ui| {
                                        ui.label(format!("{name}:"));
                                        ui.monospace(&t.name);
                                    });
                                }
                                ShaderParamValue::Vector(v) => {
                                    if vec4_edit(ui, &name, v) {
                                        changed = Some((d, lod, mi, gi));
                                    }
                                }
                                ShaderParamValue::Array(a) => {
                                    ui.label(format!("{name}[{}]", a.len()));
                                    for (k, v) in a.iter_mut().enumerate() {
                                        if vec4_edit(ui, &format!("  [{k}]"), v) {
                                            changed = Some((d, lod, mi, gi));
                                        }
                                    }
                                }
                                ShaderParamValue::None => {
                                    ui.label(format!("{name}: (none)"));
                                }
                            }
                        }
                    });
            });
        self.materials_open = open;
        if changed.is_some() {
            self.mat_changed = changed;
        }
    }

    /// `ModelLightForm`: the light attributes of the selected drawable; edits apply immediately
    /// to the line visualisation in the view.
    #[allow(deprecated)] // see materials_window
    fn lights_window(&mut self, ctx: &egui::Context) {
        if !self.lights_open {
            return;
        }
        let mut open = self.lights_open;
        let d = self
            .selected
            .min(self.data.drawables.len().saturating_sub(1));
        egui::Window::new("Lights")
            .id(egui::Id::new(("model_lights", self.uid)))
            .open(&mut open)
            .default_size([360.0, 480.0])
            .min_size([240.0, 200.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                let Some(lights) = self.data.lights.get_mut(d) else {
                    ui.label("No drawable");
                    return;
                };
                ui.checkbox(&mut self.show_light_gizmos, "Show light shapes");
                // widget toolbar (`ModelLightForm` move / rotate / scale buttons, snap angle)
                ui.horizontal(|ui| {
                    for (mode, label) in [
                        (WidgetMode::Position, "Move"),
                        (WidgetMode::Rotation, "Rotate"),
                        (WidgetMode::Scale, "Scale"),
                    ] {
                        let on = self.widget.mode == mode;
                        if ui.selectable_label(on, label).clicked() {
                            self.widget.mode = if on { WidgetMode::Default } else { mode };
                        }
                    }
                    ui.checkbox(&mut self.widget.object_space, "Object space");
                    let mut snap = self.widget.snap_angle_degrees();
                    ui.label("Snap");
                    if ui
                        .add(
                            egui::DragValue::new(&mut snap)
                                .range(0.0..=180.0)
                                .suffix("°"),
                        )
                        .changed()
                    {
                        self.widget.set_snap_angle_degrees(snap);
                    }
                });
                if lights.is_empty() {
                    ui.label("This drawable has no lights.");
                    return;
                }
                self.light_sel = self.light_sel.min(lights.len() - 1);
                egui::ScrollArea::vertical()
                    .id_salt("light_list")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for (i, l) in lights.iter().enumerate() {
                            let t = match l.light_type {
                                1 => "Point",
                                2 => "Spot",
                                4 => "Capsule",
                                _ => "?",
                            };
                            if ui
                                .selectable_label(self.light_sel == i, format!("Light {i} ({t})"))
                                .clicked()
                            {
                                self.light_sel = i;
                            }
                        }
                    });
                ui.separator();
                let l = &mut lights[self.light_sel];
                egui::ScrollArea::both()
                    .id_salt("light_attrs")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::ComboBox::from_label("Type")
                            .selected_text(match l.light_type {
                                1 => "Point",
                                2 => "Spot",
                                4 => "Capsule",
                                _ => "Unknown",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut l.light_type, 1, "Point");
                                ui.selectable_value(&mut l.light_type, 2, "Spot");
                                ui.selectable_value(&mut l.light_type, 4, "Capsule");
                            });
                        vec3_edit(ui, "Position", &mut l.position);
                        vec3_edit(ui, "Direction", &mut l.direction);
                        vec3_edit(ui, "Tangent", &mut l.tangent);
                        vec3_edit(ui, "Extent", &mut l.extent);
                        let mut rgb = [l.color_r, l.color_g, l.color_b];
                        ui.horizontal(|ui| {
                            ui.label("Colour");
                            if ui.color_edit_button_srgb(&mut rgb).changed() {
                                l.color_r = rgb[0];
                                l.color_g = rgb[1];
                                l.color_b = rgb[2];
                            }
                        });
                        f32_edit(ui, "Intensity", &mut l.intensity);
                        u8_edit(ui, "Flashiness", &mut l.flashiness);
                        f32_edit(ui, "Falloff", &mut l.falloff);
                        f32_edit(ui, "Falloff exponent", &mut l.falloff_exponent);
                        f32_edit(ui, "Cone inner angle", &mut l.cone_inner_angle);
                        f32_edit(ui, "Cone outer angle", &mut l.cone_outer_angle);
                        hex_edit(ui, "Flags", &mut l.flags);
                        hex_edit(ui, "Time flags", &mut l.time_flags);
                        ui.horizontal(|ui| {
                            ui.label("Bone id");
                            ui.add(egui::DragValue::new(&mut l.bone_id));
                        });
                        u8_edit(ui, "Group id", &mut l.group_id);
                        vec3_edit(ui, "Culling plane normal", &mut l.culling_plane_normal);
                        f32_edit(ui, "Culling plane offset", &mut l.culling_plane_offset);
                        u8_edit(ui, "Shadow blur", &mut l.shadow_blur);
                        f32_edit(ui, "Shadow near clip", &mut l.shadow_near_clip);
                        f32_edit(ui, "Volume intensity", &mut l.volume_intensity);
                        f32_edit(ui, "Volume size scale", &mut l.volume_size_scale);
                        let mut vrgb = [
                            l.volume_outer_color_r,
                            l.volume_outer_color_g,
                            l.volume_outer_color_b,
                        ];
                        ui.horizontal(|ui| {
                            ui.label("Volume outer colour");
                            if ui.color_edit_button_srgb(&mut vrgb).changed() {
                                l.volume_outer_color_r = vrgb[0];
                                l.volume_outer_color_g = vrgb[1];
                                l.volume_outer_color_b = vrgb[2];
                            }
                        });
                        f32_edit(ui, "Volume outer intensity", &mut l.volume_outer_intensity);
                        f32_edit(ui, "Volume outer exponent", &mut l.volume_outer_exponent);
                        f32_edit(ui, "Corona size", &mut l.corona_size);
                        f32_edit(ui, "Corona intensity", &mut l.corona_intensity);
                        f32_edit(ui, "Corona z bias", &mut l.corona_z_bias);
                        u8_edit(ui, "Light fade distance", &mut l.light_fade_distance);
                        u8_edit(ui, "Shadow fade distance", &mut l.shadow_fade_distance);
                        u8_edit(ui, "Specular fade distance", &mut l.specular_fade_distance);
                        u8_edit(
                            ui,
                            "Volumetric fade distance",
                            &mut l.volumetric_fade_distance,
                        );
                        let mut ph = l.projected_texture_hash.0;
                        if hex_edit(ui, "Projected texture", &mut ph) {
                            l.projected_texture_hash = cw_core::MetaHash(ph);
                        }
                    });
            });
        self.lights_open = open;
    }
}

fn vec4_edit(ui: &mut egui::Ui, label: &str, v: &mut Vec4) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        for c in v.as_mut().iter_mut() {
            changed |= ui.add(egui::DragValue::new(c).speed(0.01)).changed();
        }
    });
    changed
}

impl Viewer for ModelViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        if let Some(p) = &mut self.rebuild
            && let Some(r) = p.poll()
        {
            self.rebuild = None;
            match r {
                Ok(d) => {
                    if let Some(rd) = cx.renderer.as_deref_mut() {
                        self.free_gpu(rd);
                    }
                    self.data = d;
                    self.reset_gpu_state();
                    cx.toasts
                        .info(format!("{}: {}", self.name, self.data.texture_summary));
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        if self.anim.tick(ui.input(|i| i.stable_dt) as f64) {
            self.pose_dirty = true;
        }
        if self.anim.playing && self.anim.clip().is_some() {
            ui.ctx().request_repaint();
        }
        egui::Panel::right("model_side")
            .resizable(true)
            .default_size(300.0)
            .size_range(160.0..=900.0)
            .show(ui, |ui| self.side_panel(ui, cx));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(renderer) = cx.renderer.as_deref_mut() else {
                ui.label("3D rendering is not available (no wgpu device).");
                return;
            };
            if let Some(e) = &self.error {
                ui.colored_label(egui::Color32::LIGHT_RED, e);
            }
            if let Some(g) = self.mat_changed.take() {
                self.rebuild_material(renderer, g);
            }
            self.build_scene(renderer);
            let out = self.viewport.show(ui, renderer, &self.scene);
            self.update_light_widget(&out);
            if self.control_light_dir && out.right_down {
                let d = ui.input(|i| i.pointer.delta());
                self.sun_angles.0 += d.x * 0.01;
                self.sun_angles.1 = (self.sun_angles.1 + d.y * 0.01).clamp(0.05, 1.57);
                let (az, el) = self.sun_angles;
                self.viewport.options.sun_dir =
                    Vec3::new(az.cos() * el.cos(), az.sin() * el.cos(), el.sin());
            }
        });
        self.materials_window(ui.ctx());
        self.lights_window(ui.ctx());
    }

    fn on_close(&mut self, renderer: Option<&mut Renderer>) {
        if let Some(r) = renderer {
            self.free_gpu(r);
        }
    }
}

#[cfg(test)]
mod save_tests {
    use super::*;
    use crate::viewers::gamedata::entries_named;

    /// Edit one shader vector of a real `.ydr`, save through the resource writer, parse again.
    #[test]
    #[ignore = "needs a GTA V install"]
    fn ydr_shader_edit_round_trips() {
        let game = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
        if !std::path::Path::new(&game).is_dir() {
            return;
        }
        let cache = std::path::PathBuf::from(std::env::var("APPDATA").unwrap())
            .join("codewalker-rs")
            .join("keys.bin");
        let keys =
            cw_crypto::GtaKeys::load_for_game(std::path::Path::new(&game), false, Some(&cache))
                .unwrap();
        let opts = cw_rpf::RpfManagerOptions {
            keys: Some(keys),
            key_cache: Some(cache),
            ..Default::default()
        };
        let mgr = RpfManager::init(&game, &opts).unwrap();
        let e = [
            "prop_bench_01a.ydr",
            "prop_bin_01a.ydr",
            "prop_cs_beer_bot_01.ydr",
            "prop_barrel_01a.ydr",
        ]
        .iter()
        .find_map(|n| entries_named(&mgr, n).into_iter().next())
        .expect("a prop ydr");
        let raw = e.extract_resource().unwrap();
        let file = LoadedFile::new(
            "prop_bench_01a.ydr".into(),
            FileSource::Entry(e),
            vec![],
            Some(raw),
        );
        let model = ModelFile::parse("ydr", file.resource().unwrap()).unwrap();
        let mut shaders: Vec<[Vec<Vec<Option<ShaderFx>>>; 4]> = Vec::new();
        let mut target = None;
        {
            let src = model.sources("prop_bench_01a", false);
            for s in &src {
                shaders.push(std::array::from_fn(|li| {
                    s.base
                        .models_for_lod(LODS[li])
                        .iter()
                        .map(|m| {
                            m.geometries
                                .iter()
                                .map(|g| {
                                    let mut fx = s.shader_for(g).cloned();
                                    if li == 0
                                        && target.is_none()
                                        && let Some(f) = fx.as_mut()
                                        && let Some((pi, p)) = f
                                            .parameters_list
                                            .parameters
                                            .iter_mut()
                                            .enumerate()
                                            .find(|(_, p)| {
                                                matches!(p.data, ShaderParamValue::Vector(_))
                                            })
                                        && let ShaderParamValue::Vector(v) = &mut p.data
                                    {
                                        v.x += 0.123;
                                        target = Some((g.shader_id as usize, pi, v.x));
                                    }
                                    fx
                                })
                                .collect()
                        })
                        .collect()
                }));
            }
        }
        let (sid, pi, want) = target.expect("a vector parameter");
        let edits = ModelEdits {
            shaders,
            lights: Vec::new(),
        };
        let bytes = save_model_bytes(&file, "prop_bench_01a", &edits).unwrap();
        let raw2 = cw_rpf::parse_rsc7(&bytes).unwrap();
        let back = ModelFile::parse("ydr", &raw2).unwrap();
        let src = back.sources("prop_bench_01a", false);
        let fx = &src[0].group.unwrap().shaders[sid];
        let ShaderParamValue::Vector(v) = &fx.parameters_list.parameters[pi].data else {
            panic!("not a vector")
        };
        println!("saved {} bytes, x {} want {want}", bytes.len(), v.x);
        assert!((v.x - want).abs() < 1e-5);
    }
}

#[cfg(test)]
mod light_widget_tests {
    use super::*;

    fn spot() -> LightAttributes {
        LightAttributes {
            light_type: 2,
            direction: Vec3::new(0.0, 0.0, -1.0),
            tangent: Vec3::new(1.0, 0.0, 0.0),
            ..Default::default()
        }
    }

    #[test]
    fn orientation_maps_axes_to_tangent_bitangent_direction() {
        // `LightAttributes.Orientation`: rows tangent, direction x tangent, direction
        let l = spot();
        let q = light_orientation(&l);
        assert!((q * Vec3::X - Vec3::X).length() < 1e-5);
        assert!((q * Vec3::Y - Vec3::new(0.0, -1.0, 0.0)).length() < 1e-5);
        assert!((q * Vec3::Z - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-5);
        // point lights have no orientation
        let p = LightAttributes {
            light_type: 1,
            ..spot()
        };
        assert_eq!(light_orientation(&p), Quat::IDENTITY);
    }

    #[test]
    fn setting_the_orientation_rotates_direction_and_tangent() {
        let mut l = spot();
        let q = light_orientation(&l);
        let turn = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        set_light_orientation(&mut l, turn * q);
        // direction (0,0,-1) stays, tangent x -> y
        assert!((l.direction - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-5);
        assert!((l.tangent - Vec3::Y).length() < 1e-5);
        // and the getter returns what was set
        let back = light_orientation(&l);
        assert!(back.dot(turn * q).abs() > 0.9999);
    }
}
