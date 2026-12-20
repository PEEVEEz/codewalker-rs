//! The Project window (`ProjectForm.cs`): a CodeWalker project (`.cwproj`) holding ymap, ytyp,
//! ybn, ynd, ynv, train track, scenario and audio files, with an explorer tree, per item edit
//! panels, undo / redo, copy / paste and saving. Project items are drawn in the World view
//! through [`overlay`] and edited ymaps replace the game's ymaps of the same name.

pub mod cloning;
mod collision_world;
pub mod cwproj;
pub mod editing;
pub mod items;
pub mod lodlights;
pub mod menyoo;
pub mod model;
pub mod navgen;
pub mod overlay;
pub mod panels;
pub mod save;
pub mod toolbar_glue;
pub mod tools;
pub mod trains;
pub mod undo;
pub mod world_items;
pub mod ymaptools;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cw_core::JenkIndex;
use cw_render::egui;
use glam::{Vec3, Vec4};

use crate::game::Pending;
use crate::toasts::Toasts;
use crate::world::WorldView;
use crate::world::selection as wsel;

use cwproj::ProjectFileKind;
use items::{ItemKind, ItemRef, ItemValue, get_item, item_count};
use model::{FileData, FileId, Project, ProjectEntry};
use panels::other::{ToolPanel, ToolResult, ToolState};
use panels::{Action, FileCtx, PanelCtx};
use undo::{Change, UndoStack, UndoStep};

/// What the right side of the window shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sel {
    /// Welcome panel.
    #[default]
    None,
    /// `EditProjectPanel`.
    Project,
    /// A file panel.
    File(FileId),
    /// An item panel.
    Item(ItemRef),
    /// A tool panel.
    Tool(ToolPanel),
}

/// The Options menu.
#[derive(Clone, Copy, Debug)]
pub struct ProjectOptions {
    /// "Render GTAV Map".
    pub render_gtav_map: bool,
    /// "Render Project Items".
    pub render_project_items: bool,
    /// "Auto Calculate Ymap Flags".
    pub auto_calc_flags: bool,
    /// "Auto Calculate Ymap Extents".
    pub auto_calc_extents: bool,
    /// "Display Entity Indexes".
    pub display_entity_indexes: bool,
    /// "Separate Window": the project window is a window of its own that can be moved outside
    /// the main window (as CodeWalker's ProjectForm), instead of a panel inside it.
    pub separate_window: bool,
}

impl Default for ProjectOptions {
    fn default() -> Self {
        Self {
            render_gtav_map: true,
            render_project_items: true,
            auto_calc_flags: true,
            auto_calc_extents: true,
            display_entity_indexes: false,
            separate_window: true,
        }
    }
}

/// Result of a background save.
type SavedFile = (FileId, Result<(PathBuf, String), String>);

struct Saved {
    files: Vec<SavedFile>,
    project: Option<Result<PathBuf, String>>,
}

type Loaded = Vec<Result<(PathBuf, ProjectFileKind, String, FileData), String>>;

enum Job {
    OpenProject(Pending<Option<(Project, Vec<String>)>>),
    OpenFiles(Pending<Loaded>),
    SaveAsPath(SaveTarget, Pending<Option<PathBuf>>),
    Save(Pending<Saved>),
    Menyoo(Pending<Option<(String, Vec<menyoo::MenyooPlacement>)>>),
    LodLights(Pending<lodlights::LodLightsOutput>),
    NavMesh(Pending<(Vec<(String, cw_formats::YnvFile)>, String)>),
}

#[derive(Clone, Copy)]
enum SaveTarget {
    Project,
    File(FileId),
}

/// The project window.
pub struct ProjectWindow {
    /// Window visible.
    pub open: bool,
    project: Option<Project>,
    undo: UndoStack,
    sel: Sel,
    current: HashMap<ProjectFileKind, FileId>,
    clipboard: Option<ItemValue>,
    /// The next scenario point is blank ("New Point (Blank)"), not a copy of the selection.
    new_blank_point: bool,
    options: ProjectOptions,
    show_explorer: bool,
    tools: ToolState,
    manifest: String,
    jobs: Vec<Job>,
    status: String,
    dirty: bool,
    file_snapshot: Option<(FileId, FileData)>,
    last_world_sel: Option<wsel::ItemRef>,
    /// Project selection last sent to the world view (project -> world link).
    last_proj_sel: Sel,
    structure_changed: bool,
    /// Clones made from the world view, for their undo / redo.
    clones: HashMap<u64, cloning::CloneRecord>,
    next_clone: u64,
    /// Steps the project undid / redid itself (world tag, redo): the world view's history follows.
    world_follow: Vec<(u64, bool)>,
}

impl Default for ProjectWindow {
    fn default() -> Self {
        Self {
            open: false,
            project: None,
            undo: UndoStack::default(),
            sel: Sel::None,
            current: HashMap::new(),
            clipboard: None,
            new_blank_point: false,
            options: ProjectOptions::default(),
            show_explorer: true,
            tools: ToolState::default(),
            manifest: String::new(),
            jobs: Vec::new(),
            status: "Ready".into(),
            dirty: true,
            file_snapshot: None,
            last_world_sel: None,
            last_proj_sel: Sel::None,
            structure_changed: false,
            clones: HashMap::new(),
            next_clone: 1,
            world_follow: Vec::new(),
        }
    }
}

fn spawn_pos(dist: f32) -> Vec3 {
    let (eye, dir) = overlay::camera();
    eye + dir.normalize_or(Vec3::Y) * dist
}

fn arch_bounds(h: u32) -> Option<ymaptools::ArchetypeBounds> {
    let a = overlay::cache()?.archetype(h)?;
    Some(ymaptools::ArchetypeBounds {
        bb_min: a.bb_min(),
        bb_max: a.bb_max(),
        bs_radius: a.bs_radius(),
        lod_dist: a.lod_dist(),
    })
}

fn kind_label(kind: ItemKind) -> &'static str {
    kind.label()
}

/// Map a world selection item to a project item.
fn world_to_project(p: &Project, r: &wsel::ItemRef) -> Option<ItemRef> {
    use wsel::ItemRef as W;
    let ymap_item = |ymap: u32, kind: ItemKind, index: usize| {
        let e = p.ymap_by_name_hash(ymap)?;
        Some(ItemRef {
            file: e.id,
            kind,
            index,
        })
    };
    match r {
        W::Entity {
            ymap,
            index,
            interior: None,
        }
        | W::MloInstance { ymap, index } => ymap_item(*ymap, ItemKind::Entity, *index),
        W::CarGen { ymap, index } => ymap_item(*ymap, ItemKind::CarGen, *index),
        W::BoxOccluder { ymap, index } => ymap_item(*ymap, ItemKind::BoxOccluder, *index),
        W::GrassBatch { ymap, index } => ymap_item(*ymap, ItemKind::GrassBatch, *index),
        W::TimeCycleMod { ymap, index } => ymap_item(*ymap, ItemKind::TimeCycleModifier, *index),
        W::PathNode { cell, node } => {
            let e = p
                .files
                .iter()
                .find(|e| e.data.ynd().is_some_and(|y| y.area_id() == *cell))?;
            Some(ItemRef {
                file: e.id,
                kind: ItemKind::YndNode,
                index: *node,
            })
        }
        W::NavPoint { cell, index } => {
            let e = p.files.iter().find(|e| ynv_cell(e) == Some(*cell))?;
            Some(ItemRef {
                file: e.id,
                kind: ItemKind::YnvPoint,
                index: *index,
            })
        }
        W::NavPoly { cell, poly } => {
            let e = p.files.iter().find(|e| ynv_cell(e) == Some(*cell))?;
            Some(ItemRef {
                file: e.id,
                kind: ItemKind::YnvPoly,
                index: *poly,
            })
        }
        W::NavPortal { cell, index } => {
            let e = p.files.iter().find(|e| ynv_cell(e) == Some(*cell))?;
            Some(ItemRef {
                file: e.id,
                kind: ItemKind::YnvPortal,
                index: *index,
            })
        }
        W::CollisionPoly { ybn, child, poly } => Some(ItemRef {
            file: collision_world::ybn_entry(p, *ybn)?.id,
            kind: ItemKind::BoundPoly { bounds: *child },
            index: *poly,
        }),
        W::CollisionVertex { ybn, child, vertex } => Some(ItemRef {
            file: collision_world::ybn_entry(p, *ybn)?.id,
            kind: ItemKind::BoundVertex { bounds: *child },
            index: *vertex,
        }),
        W::CollisionBounds { ybn, child } => Some(ItemRef {
            file: collision_world::ybn_entry(p, *ybn)?.id,
            kind: ItemKind::Bounds,
            index: *child,
        }),
        W::TrainNode { track, node } => {
            let name = game_train_file(*track)?;
            let e = p.files.iter().find(|e| {
                e.kind == ProjectFileKind::Trains && e.name.eq_ignore_ascii_case(&name)
            })?;
            Some(ItemRef {
                file: e.id,
                kind: ItemKind::TrainNode,
                index: *node,
            })
        }
        W::Audio { file, index } => {
            let e = p.files.iter().find(|e| {
                e.kind == ProjectFileKind::AudioRel
                    && crate::world::project_items::audio_file_hash(&e.name) == *file
            })?;
            Some(ItemRef {
                file: e.id,
                kind: ItemKind::AudioItem,
                index: *index,
            })
        }
        // only the plain points and the chaining nodes are items (cluster points live in
        // their cluster)
        W::ScenarioPoint { region, point } => {
            scenario_item(p, *region, ItemKind::ScenarioPoint, *point)
        }
        W::ScenarioNode { region, node } => {
            scenario_item(p, *region, ItemKind::ScenarioNode, *node)
        }
        _ => None,
    }
}

/// The world grid cell of a project navmesh: the cell of `navmesh[x][y].ynv`, else the file's own.
pub(super) fn ynv_cell(e: &model::ProjectEntry) -> Option<(i32, i32)> {
    let y = e.data.ynv()?;
    let n = e.name.to_ascii_lowercase();
    let named = n
        .strip_prefix("navmesh[")
        .and_then(|r| r.strip_suffix("].ynv"))
        .and_then(|r| r.split_once("]["))
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
    named.or(Some((y.cell_x() as i32, y.cell_y() as i32)))
}

/// File name of the game's train track `track` as the world view numbers them.
pub(super) fn game_train_file(track: usize) -> Option<String> {
    let t = crate::world::project_items::game_trains()?;
    Some(crate::world::project_items::train_file_name(
        &t.tracks.get(track)?.filename,
    ))
}

/// The world view's number of the game train track stored in a file called `name`.
fn game_train_index(name: &str) -> Option<usize> {
    let t = crate::world::project_items::game_trains()?;
    t.tracks.iter().position(|k| {
        crate::world::project_items::train_file_name(&k.filename).eq_ignore_ascii_case(name)
    })
}

/// The scenario item `index` of the project scenario file for the world region `region`.
fn scenario_item(p: &Project, region: u32, kind: ItemKind, index: usize) -> Option<ItemRef> {
    let e = p.files.iter().find(|e| {
        e.kind == ProjectFileKind::Scenario
            && crate::world::project_items::region_hash_for_stem(&e.stem()) == region
    })?;
    let y = e.data.scenario()?;
    let n = if kind == ItemKind::ScenarioPoint {
        y.points.len()
    } else {
        y.nodes.len()
    };
    (index < n).then_some(ItemRef {
        file: e.id,
        kind,
        index,
    })
}

/// Map a project item to the world view's item (`ProjectForm` -> `WorldForm.SelectObject`).
fn project_to_world(p: &Project, r: ItemRef) -> Option<wsel::ItemRef> {
    use wsel::ItemRef as W;
    let e = p.entry(r.file)?;
    let ymap = || (e.kind == ProjectFileKind::Ymap).then(|| cw_core::joaat_lower(&e.stem()));
    match r.kind {
        ItemKind::Entity => Some(W::Entity {
            ymap: ymap()?,
            index: r.index,
            interior: None,
        }),
        ItemKind::CarGen => Some(W::CarGen {
            ymap: ymap()?,
            index: r.index,
        }),
        ItemKind::BoxOccluder => Some(W::BoxOccluder {
            ymap: ymap()?,
            index: r.index,
        }),
        ItemKind::GrassBatch => Some(W::GrassBatch {
            ymap: ymap()?,
            index: r.index,
        }),
        ItemKind::TimeCycleModifier => Some(W::TimeCycleMod {
            ymap: ymap()?,
            index: r.index,
        }),
        ItemKind::LodLight => Some(W::LodLight {
            ymap: ymap()?,
            index: r.index,
        }),
        ItemKind::YndNode => Some(W::PathNode {
            cell: e.data.ynd()?.area_id(),
            node: r.index,
        }),
        ItemKind::YnvPoint => Some(W::NavPoint {
            cell: ynv_cell(e)?,
            index: r.index,
        }),
        ItemKind::YnvPoly => Some(W::NavPoly {
            cell: ynv_cell(e)?,
            poly: r.index,
        }),
        ItemKind::YnvPortal => Some(W::NavPortal {
            cell: ynv_cell(e)?,
            index: r.index,
        }),
        ItemKind::BoundPoly { bounds } if e.kind == ProjectFileKind::Ybn => {
            Some(W::CollisionPoly {
                ybn: cw_core::joaat_lower(&e.stem()),
                child: bounds,
                poly: r.index,
            })
        }
        ItemKind::BoundVertex { bounds } if e.kind == ProjectFileKind::Ybn => {
            Some(W::CollisionVertex {
                ybn: cw_core::joaat_lower(&e.stem()),
                child: bounds,
                vertex: r.index,
            })
        }
        ItemKind::Bounds if e.kind == ProjectFileKind::Ybn => Some(W::CollisionBounds {
            ybn: cw_core::joaat_lower(&e.stem()),
            child: r.index,
        }),
        ItemKind::TrainNode => Some(W::TrainNode {
            track: game_train_index(&e.name)?,
            node: r.index,
        }),
        ItemKind::AudioItem if e.kind == ProjectFileKind::AudioRel => Some(W::Audio {
            file: crate::world::project_items::audio_file_hash(&e.name),
            index: r.index,
        }),
        ItemKind::ScenarioPoint => Some(W::ScenarioPoint {
            region: crate::world::project_items::region_hash_for_stem(&e.stem()),
            point: r.index,
        }),
        ItemKind::ScenarioNode => Some(W::ScenarioNode {
            region: crate::world::project_items::region_hash_for_stem(&e.stem()),
            node: r.index,
        }),
        _ => None,
    }
}

/// Apply a world transform to an item value.
fn apply_transform(v: &mut ItemValue, t: &wsel::Transform) {
    match v {
        ItemValue::Entity(e) => {
            e.def.position = t.position;
            let q = if e.mlo.is_some() {
                t.rotation
            } else {
                t.rotation.inverse()
            };
            e.def.rotation = Vec4::new(q.x, q.y, q.z, q.w);
            e.def.scale_xy = t.scale.x;
            e.def.scale_z = t.scale.z;
        }
        ItemValue::CarGen(c) => {
            c.position = t.position;
            let len = Vec3::new(c.orient_x, c.orient_y, 0.0).length().max(0.01);
            let d = t.rotation * Vec3::Y * len;
            c.orient_x = d.x;
            c.orient_y = d.y;
        }
        // the widget rotation of a scenario point is its heading
        ItemValue::ScenarioPoint(pt) => {
            pt.position = t.position;
            pt.direction = t.rotation.to_euler(glam::EulerRot::ZYX).0;
        }
        // `YnvPortal.SetPosition` moves both ends, `SetOrientation` sets the angle byte
        ItemValue::YnvPortal(pt) => {
            let delta = t.position - pt.position_from;
            pt.position_from = t.position;
            pt.position_to += delta;
            let dir = t.rotation * Vec3::X;
            let yaw = dir.y.atan2(dir.x);
            let a = (yaw * 255.0 / std::f32::consts::TAU).round() as i64;
            pt.raw.angle = a.rem_euclid(256) as u8;
        }
        other => other.set_position(t.position),
    }
}

impl ProjectWindow {
    fn has_project(&self) -> bool {
        self.project.is_some()
    }

    fn ensure_project(&mut self) -> &mut Project {
        if self.project.is_none() {
            self.new_project();
        }
        self.project.get_or_insert_with(Project::new)
    }

    fn select(&mut self, s: Sel) {
        self.sel = s;
        if let Some(p) = &self.project {
            let file = match s {
                Sel::File(f) => Some(f),
                Sel::Item(r) => Some(r.file),
                _ => None,
            };
            if let Some(e) = file.and_then(|f| p.entry(f)) {
                self.current.insert(e.kind, e.id);
            }
        }
        self.file_snapshot = None;
        self.dirty = true;
    }

    fn current_file(&self, kind: ProjectFileKind) -> Option<FileId> {
        let id = *self.current.get(&kind)?;
        self.project.as_ref()?.entry(id).map(|e| e.id)
    }

    fn selected_item(&self) -> Option<ItemRef> {
        match self.sel {
            Sel::Item(r) => Some(r),
            _ => None,
        }
    }

    fn selected_file(&self) -> Option<FileId> {
        match self.sel {
            Sel::File(f) => Some(f),
            Sel::Item(r) => Some(r.file),
            _ => None,
        }
    }

    // ------------------------------------------------------------------ project / files

    /// `NewProject`.
    pub fn new_project(&mut self) {
        self.project = Some(Project::new());
        self.undo.clear();
        self.current.clear();
        self.select(Sel::Project);
        self.status = "New project created".into();
    }

    /// `CloseProject`.
    pub fn close_project(&mut self, toasts: &mut Toasts) {
        if self.project.as_ref().is_some_and(|p| p.any_changes()) {
            toasts.info("Closed the project with unsaved changes");
        }
        self.project = None;
        self.undo.clear();
        self.current.clear();
        self.clipboard = None;
        self.select(Sel::None);
        overlay::publish(None);
    }

    /// `NewYmap` / `NewYtyp` / ...: add a new empty file of a kind.
    pub fn new_file(&mut self, kind: ProjectFileKind) {
        let (prefix, ext) = match kind {
            ProjectFileKind::Ymap => ("map", "ymap"),
            ProjectFileKind::Ytyp => ("types", "ytyp"),
            ProjectFileKind::Ybn => ("bounds", "ybn"),
            ProjectFileKind::Ynd => ("nodes", "ynd"),
            ProjectFileKind::Ynv => ("navmesh", "ynv"),
            ProjectFileKind::Trains => ("trains", "dat"),
            ProjectFileKind::Scenario => ("scenario", "ymt"),
            ProjectFileKind::AudioRel => ("audio", "rel"),
            _ => return,
        };
        let data = match kind {
            ProjectFileKind::Ymap => {
                let y = cw_meta::YmapFile::default();
                FileData::Ymap(Box::new(y))
            }
            ProjectFileKind::Ytyp => FileData::Ytyp(Box::default()),
            ProjectFileKind::Ynd => {
                // area from the camera position (YndFile.AreaID: 512 m cells from -8192)
                let pos = spawn_pos(0.0);
                let cx = (((pos.x + 8192.0) / 512.0).floor() as i32).clamp(0, 31);
                let cy = (((pos.y + 8192.0) / 512.0).floor() as i32).clamp(0, 31);
                let mut y = cw_formats::YndFile::default();
                y.set_area_id(cy * 32 + cx);
                FileData::Ynd(Box::new(y))
            }
            ProjectFileKind::Ynv => {
                // a navmesh for the camera's cell, with its sector tree (YnvBuilder layout)
                let (_, y) = cw_formats::YnvFile::new_for_cell(spawn_pos(0.0));
                FileData::Ynv(Box::new(y))
            }
            ProjectFileKind::Scenario => {
                FileData::Scenario(Box::new(cw_world::scenarios::ScenarioYmt::new_empty()))
            }
            ProjectFileKind::AudioRel => FileData::AudioRel(Box::new(editing::new_rel_file(""))),
            ProjectFileKind::Trains => FileData::Trains(Box::default()),
            ProjectFileKind::Ybn => match new_bounds() {
                Some(b) => FileData::Ybn(Box::new(b)),
                None => return,
            },
            _ => FileData::Raw(Vec::new()),
        };
        let p = self.ensure_project();
        let name = if kind == ProjectFileKind::AudioRel {
            editing::free_audio_name(p)
        } else {
            p.free_name(kind, prefix, ext)
        };
        let mut data = data;
        if let FileData::AudioRel(r) = &mut data {
            r.name = name.clone();
        }
        let path = p.file.full_path(&name);
        let Some(id) = p.add_entry(kind, name.clone(), path, data) else {
            return;
        };
        if let Some(e) = p.entry_mut(id) {
            e.has_changed = true;
            if let FileData::Ymap(y) = &mut e.data {
                ymaptools::set_ymap_name_from_file(y, &name);
            }
        }
        self.undo.clear();
        self.select(Sel::File(id));
        self.status = format!("Added {name}");
    }

    fn remove_file(&mut self, id: FileId) {
        let Some(p) = &mut self.project else {
            return;
        };
        if let Some(e) = p.remove_entry(id) {
            self.status = format!("Removed {} from the project", e.name);
        }
        self.current.retain(|_, v| *v != id);
        // undo steps refer to file ids; drop them so they can't touch a removed file
        self.undo.clear();
        self.select(Sel::Project);
    }

    fn open_project_dialog(&mut self, ctx: &egui::Context) {
        self.jobs.push(Job::OpenProject(Pending::spawn_thread(
            ctx,
            "Open project",
            || {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("CodeWalker Projects", &["cwproj"])
                    .pick_file()
                else {
                    return Ok(None);
                };
                Project::open(&path).map(Some)
            },
        )));
    }

    fn open_files_dialog(&mut self, ctx: &egui::Context, folder: bool) {
        self.jobs.push(Job::OpenFiles(Pending::spawn_thread(
            ctx,
            "Open files",
            move || {
                let paths: Vec<PathBuf> = if folder {
                    let Some(dir) = rfd::FileDialog::new().pick_folder() else {
                        return Ok(Vec::new());
                    };
                    let mut v = Vec::new();
                    collect_files(&dir, &mut v);
                    v
                } else {
                    rfd::FileDialog::new()
                        .add_filter(
                            "All supported",
                            &[
                                "ymap", "ytyp", "ybn", "ynd", "ynv", "dat", "ymt", "rel", "ydr",
                                "ydd", "yft", "ytd",
                            ],
                        )
                        .pick_files()
                        .unwrap_or_default()
                };
                Ok(load_files(&paths))
            },
        )));
    }

    fn add_loaded(&mut self, loaded: Loaded, toasts: &mut Toasts) {
        let mut last = None;
        let mut errors = Vec::new();
        let p = self.ensure_project();
        for r in loaded {
            match r {
                Ok((path, kind, name, data)) => match p.add_entry(kind, name.clone(), path, data) {
                    Some(id) => last = Some(id),
                    None => errors.push(format!("{name} is already in the project")),
                },
                Err(e) => errors.push(e),
            }
        }
        for e in errors {
            toasts.error(e);
        }
        if let Some(id) = last {
            self.select(Sel::File(id));
        }
    }

    // ------------------------------------------------------------------ saving

    fn prepare_save(&mut self, id: FileId) {
        let opts = self.options;
        let Some(p) = &mut self.project else {
            return;
        };
        let Some(e) = p.entry_mut(id) else {
            return;
        };
        if let FileData::Ymap(y) = &mut e.data {
            if opts.auto_calc_flags {
                ymaptools::calc_flags(y);
            }
            if opts.auto_calc_extents {
                ymaptools::calc_extents(y, &arch_bounds);
            }
            ymaptools::sync_cmap(y);
        }
    }

    /// Save files (and optionally the project file) on a worker.
    fn start_save(
        &mut self,
        ctx: &egui::Context,
        files: Vec<(FileId, Option<PathBuf>)>,
        project: Option<Option<PathBuf>>,
    ) {
        for (id, _) in &files {
            self.prepare_save(*id);
        }
        let Some(p) = &self.project else {
            return;
        };
        let entries: Vec<(ProjectEntry, Option<PathBuf>)> = files
            .into_iter()
            .filter_map(|(id, path)| p.entry(id).map(|e| (e.clone(), path)))
            .collect();
        let mut proj = if project.is_some() {
            Some(p.clone())
        } else {
            None
        };
        self.status = "Saving...".into();
        self.jobs
            .push(Job::Save(Pending::spawn(ctx, "Save project", move || {
                let mut out = Saved {
                    files: Vec::new(),
                    project: None,
                };
                for (mut e, path) in entries {
                    let r = save::save_entry(&mut e, path.as_deref())
                        .map(|_| (e.path.clone(), e.name.clone()));
                    if let (Ok((path, name)), Some(p)) = (&r, proj.as_mut())
                        && let Some(pe) = p.entry_mut(e.id)
                    {
                        pe.path = path.clone();
                        pe.name = name.clone();
                    }
                    out.files.push((e.id, r));
                }
                if let (Some(p), Some(target)) = (proj.as_mut(), project) {
                    out.project = Some(
                        p.save_project(target.as_deref())
                            .map(|_| p.file.filepath.clone()),
                    );
                }
                Ok(out)
            })));
    }

    fn apply_saved(&mut self, s: Saved, toasts: &mut Toasts) {
        let Some(p) = &mut self.project else {
            return;
        };
        let mut ok = 0;
        for (id, r) in s.files {
            match r {
                Ok((path, name)) => {
                    if let Some(e) = p.entry_mut(id) {
                        e.path = path;
                        e.name = name.clone();
                        e.has_changed = false;
                        if let FileData::Ymap(y) = &mut e.data {
                            ymaptools::set_ymap_name_from_file(y, &name);
                        }
                    }
                    ok += 1;
                }
                Err(e) => toasts.error(format!("Save failed: {e}")),
            }
        }
        match s.project {
            Some(Ok(path)) => {
                p.file.filepath = path;
                p.sync_filenames();
                p.has_changed = false;
                self.status = format!("Project saved ({ok} file(s))");
            }
            Some(Err(e)) => toasts.error(format!("Project save failed: {e}")),
            None => self.status = format!("Saved {ok} file(s)"),
        }
        self.dirty = true;
    }

    /// `SaveProject(saveas)`.
    fn save_project(&mut self, ctx: &egui::Context, save_as: bool) {
        let Some(p) = &self.project else {
            return;
        };
        if save_as || p.file.filepath.as_os_str().is_empty() {
            let name = p.file.file_name();
            self.jobs.push(Job::SaveAsPath(
                SaveTarget::Project,
                Pending::spawn_thread(ctx, "Save project as", move || {
                    Ok(rfd::FileDialog::new()
                        .add_filter("CodeWalker Projects", &["cwproj"])
                        .set_file_name(name)
                        .save_file())
                }),
            ));
            return;
        }
        let files = p
            .files
            .iter()
            .filter(|e| e.has_changed)
            .map(|e| (e.id, None))
            .collect();
        self.start_save(ctx, files, Some(None));
    }

    fn save_project_to(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Some(p) = &mut self.project else {
            return;
        };
        // files without a location yet go next to the project file
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut files = Vec::new();
        for e in &p.files {
            let new_file = !e.path.is_file();
            if new_file {
                files.push((e.id, Some(dir.join(&e.name))));
            } else if e.has_changed {
                files.push((e.id, None));
            }
        }
        self.start_save(ctx, files, Some(Some(path)));
    }

    /// `SaveItem(saveas)`: save the current file.
    fn save_item(&mut self, ctx: &egui::Context, save_as: bool) {
        let Some(id) = self.selected_file() else {
            return;
        };
        let Some(e) = self.project.as_ref().and_then(|p| p.entry(id)) else {
            return;
        };
        if save_as
            || !e.path.is_file()
                && self
                    .project
                    .as_ref()
                    .is_some_and(|p| p.file.filepath.as_os_str().is_empty())
        {
            let name = e.name.clone();
            let ext = name.rsplit('.').next().unwrap_or("").to_string();
            self.jobs.push(Job::SaveAsPath(
                SaveTarget::File(id),
                Pending::spawn_thread(ctx, "Save item as", move || {
                    Ok(rfd::FileDialog::new()
                        .add_filter(ext.to_uppercase(), &[ext.as_str()])
                        .set_file_name(name)
                        .save_file())
                }),
            ));
            return;
        }
        self.start_save(ctx, vec![(id, None)], None);
    }

    // ------------------------------------------------------------------ items

    /// Add a new item to the current file of the matching kind (`NewEntity`, `NewCarGen`, ...).
    fn new_item(&mut self, kind: ItemKind) {
        let file_kind = match kind {
            ItemKind::Entity
            | ItemKind::CarGen
            | ItemKind::LodLight
            | ItemKind::BoxOccluder
            | ItemKind::OccludeModel
            | ItemKind::GrassBatch
            | ItemKind::TimeCycleModifier => ProjectFileKind::Ymap,
            ItemKind::Archetype
            | ItemKind::MloEntity { .. }
            | ItemKind::MloRoom { .. }
            | ItemKind::MloPortal { .. }
            | ItemKind::MloEntitySet { .. } => ProjectFileKind::Ytyp,
            ItemKind::YndNode => ProjectFileKind::Ynd,
            ItemKind::YnvPoly | ItemKind::YnvPoint | ItemKind::YnvPortal => ProjectFileKind::Ynv,
            ItemKind::TrainNode => ProjectFileKind::Trains,
            ItemKind::ScenarioPoint
            | ItemKind::ScenarioNode
            | ItemKind::ScenarioEdge
            | ItemKind::ScenarioCluster
            | ItemKind::ScenarioEntity => ProjectFileKind::Scenario,
            ItemKind::AudioItem => ProjectFileKind::AudioRel,
            _ => ProjectFileKind::Ybn,
        };
        let file = match self.current_file(file_kind) {
            Some(f) => f,
            None => {
                self.new_file(file_kind);
                match self.current_file(file_kind) {
                    Some(f) => f,
                    None => return,
                }
            }
        };
        let pos = spawn_pos(10.0);
        let Some(p) = &self.project else {
            return;
        };
        // copy the current entity's archetype like CodeWalker does
        let cur_entity = self
            .selected_item()
            .filter(|r| r.kind == ItemKind::Entity)
            .and_then(|r| get_item(p, r));
        let value = match kind {
            ItemKind::Entity => {
                let mut d = items::new_entity_def(pos);
                if let Some(ItemValue::Entity(e)) = cur_entity {
                    d.archetype_name = e.def.archetype_name;
                }
                ItemValue::Entity(Box::new(items::ymap_entity(d)))
            }
            ItemKind::CarGen => ItemValue::CarGen(items::new_car_gen(pos)),
            ItemKind::LodLight => ItemValue::LodLight(items::new_lod_light()),
            ItemKind::BoxOccluder => ItemValue::BoxOccluder(items::new_box_occluder(pos)),
            ItemKind::GrassBatch => ItemValue::GrassBatch(Box::new(items::new_grass_batch(pos))),
            ItemKind::Archetype => {
                let n = item_count(p, file, ItemKind::Archetype);
                ItemValue::Archetype(Box::new(items::new_archetype(&format!(
                    "archetype{}",
                    n + 1
                ))))
            }
            ItemKind::MloEntity { .. } => {
                let mut d = items::new_entity_def(Vec3::ZERO);
                d.lod_level = 0;
                ItemValue::MloEntity(Box::new(d))
            }
            ItemKind::MloRoom { .. } => ItemValue::MloRoom(Box::new(items::new_mlo_room())),
            ItemKind::MloPortal { .. } => ItemValue::MloPortal(Box::new(items::new_mlo_portal())),
            ItemKind::MloEntitySet { .. } => {
                ItemValue::MloEntitySet(Box::new(items::new_mlo_entity_set()))
            }
            ItemKind::YndNode => {
                let Some(y) = p.entry(file).and_then(|e| e.data.ynd()) else {
                    return;
                };
                ItemValue::YndNode(Box::new(items::new_ynd_node(y, pos)))
            }
            ItemKind::TrainNode => ItemValue::TrainNode(trains::TrainNode {
                position: pos,
                node_type: 0,
            }),
            _ => {
                self.new_item_extra(kind, file, pos);
                return;
            }
        };
        let r = ItemRef {
            file,
            kind,
            index: usize::MAX,
        };
        self.insert(r, value, &format!("New {}", kind_label(kind)));
    }

    fn insert(&mut self, r: ItemRef, v: ItemValue, label: &str) {
        let Some(p) = &mut self.project else {
            return;
        };
        if let Some(r) = undo::do_insert(p, &mut self.undo, label, r, v) {
            self.structure_changed = true;
            self.select(Sel::Item(r));
            self.status = label.to_string();
        } else {
            self.status = format!("{label}: failed");
        }
    }

    fn delete_item(&mut self, r: ItemRef) {
        let Some(p) = &mut self.project else {
            return;
        };
        let label = format!("Delete {}", kind_label(r.kind));
        let ok = if r.kind == ItemKind::ScenarioNode {
            self.delete_scenario_node(r)
        } else if r.kind == ItemKind::YndNode {
            // path node deletion also removes links to the node: record the whole file
            undo::do_file_op(p, &mut self.undo, &label, r.file, |d| {
                let Some(y) = d.ynd_mut() else {
                    return false;
                };
                let Some(n) = y.nodes.get(r.index) else {
                    return false;
                };
                let (a, id) = (n.raw.area_id, n.raw.node_id);
                y.nodes.remove(r.index);
                items::remove_ynd_node_links(y, a, id);
                items::renumber_ynd_nodes(y);
                items::sync_ynd_links(y);
                true
            })
        } else {
            undo::do_remove(p, &mut self.undo, &label, r)
        };
        if ok {
            self.structure_changed = true;
            self.status = label;
            self.select(Sel::File(r.file));
        }
    }

    fn copy_item(&mut self) -> bool {
        let Some(r) = self.selected_item() else {
            return false;
        };
        let Some(p) = &self.project else {
            return false;
        };
        self.clipboard = get_item(p, r);
        self.status = format!("Copied {}", kind_label(r.kind));
        self.clipboard.is_some()
    }

    fn paste_item(&mut self) {
        let Some(v) = self.clipboard.clone() else {
            return;
        };
        let (kind, fk) = match &v {
            ItemValue::Entity(_) => (ItemKind::Entity, ProjectFileKind::Ymap),
            ItemValue::CarGen(_) => (ItemKind::CarGen, ProjectFileKind::Ymap),
            ItemValue::LodLight(_) => (ItemKind::LodLight, ProjectFileKind::Ymap),
            ItemValue::BoxOccluder(_) => (ItemKind::BoxOccluder, ProjectFileKind::Ymap),
            ItemValue::OccludeModel(_) => (ItemKind::OccludeModel, ProjectFileKind::Ymap),
            ItemValue::GrassBatch(_) => (ItemKind::GrassBatch, ProjectFileKind::Ymap),
            ItemValue::TimeCycleModifier(_) => (ItemKind::TimeCycleModifier, ProjectFileKind::Ymap),
            ItemValue::Archetype(_) => (ItemKind::Archetype, ProjectFileKind::Ytyp),
            ItemValue::YndNode(_) => (ItemKind::YndNode, ProjectFileKind::Ynd),
            ItemValue::YnvPoly(_) => (ItemKind::YnvPoly, ProjectFileKind::Ynv),
            ItemValue::YnvPoint(_) => (ItemKind::YnvPoint, ProjectFileKind::Ynv),
            ItemValue::YnvPortal(_) => (ItemKind::YnvPortal, ProjectFileKind::Ynv),
            ItemValue::TrainNode(_) => (ItemKind::TrainNode, ProjectFileKind::Trains),
            _ => {
                // items inside an archetype / bounds paste into the selected parent
                match self.selected_item() {
                    Some(r) if v.matches(r.kind) => (r.kind, ProjectFileKind::Ytyp),
                    _ => {
                        self.status = "Select an item of the same kind to paste into".into();
                        return;
                    }
                }
            }
        };
        let file = match self.selected_item() {
            Some(r) if v.matches(r.kind) => Some(r.file),
            _ => self.current_file(fk),
        };
        let Some(file) = file else {
            self.status = format!("No {} file to paste into", fk.label());
            return;
        };
        self.insert(
            ItemRef {
                file,
                kind,
                index: usize::MAX,
            },
            v,
            &format!("Paste {}", kind_label(kind)),
        );
    }

    fn undo_redo(&mut self, redo: bool) {
        let Some(p) = &mut self.project else {
            return;
        };
        let r = if redo {
            self.undo.redo(p)
        } else {
            self.undo.undo(p)
        };
        if let Some(r) = r {
            self.structure_changed = true;
            if let Some(k) = r.world {
                // the world view's history follows (see `sync_world`)
                self.world_follow.push((k, redo));
            }
            let sel = match (r.select, r.file) {
                (Some(i), _) if get_item(p, i).is_some() => Sel::Item(i),
                (_, Some(f)) => Sel::File(f),
                _ => self.sel,
            };
            self.select(sel);
            self.status = if redo { "Redo" } else { "Undo" }.into();
        }
    }

    // ------------------------------------------------------------------ world integration

    fn sync_world(&mut self, world: &mut WorldView) {
        let st = world.selection_state();
        let edits = st.take_edits();
        let primary = st.selection().primary().map(|s| s.item.clone());
        // CodeWalker needs the project window (`ProjectForm != null`), not a project: the
        // first edit or clone creates one (`OnWorld*Modified` -> `NewProject()`)
        if !self.has_project() && !self.open {
            self.last_world_sel = primary;
            return;
        }
        // the project undid / redid steps of the world view's history itself
        for (k, redo) in std::mem::take(&mut self.world_follow) {
            st.follow_project_history(k, redo);
        }
        // Shift + drag clones, and the undo / redo of those clones, come first
        let cloned = self.handle_world_clones(st);
        // the world view's own undo / redo pops the project steps recorded for the same world
        // step; what finds none is applied like a new edit
        let edits = self.pop_world_history(edits);
        for ed in edits {
            if !ed.finished {
                continue;
            }
            self.undo.tag = ed.step.filter(|_| ed.history == wsel::EditHistory::New);
            self.apply_world_edit(&ed);
            self.undo.tag = None;
        }
        // after a clone the original is still the world's selection for a frame or two
        if primary != self.last_world_sel && !cloned {
            if let Some(w) = &primary
                && let Some(p) = &self.project
                && let Some(r) = world_to_project(p, w)
            {
                self.select(Sel::Item(r));
            }
            self.last_world_sel = primary;
            // the world drove this change: do not send it back
            self.last_proj_sel = self.sel;
        }
        if self.sel != self.last_proj_sel {
            self.last_proj_sel = self.sel;
            if let Sel::Item(r) = self.sel
                && let Some(p) = &self.project
                && let Some(w) = project_to_world(p, r)
            {
                // the world view selects it (and the widget moves there)
                self.last_world_sel = Some(w.clone());
                st.request_select(vec![w]);
            }
        }
        if self.structure_changed {
            // indices of project items moved: drop the view's stale per-item transforms
            st.reset_after_structure_change();
            if !st.clone_pending() {
                self.last_world_sel = None;
            }
            self.structure_changed = false;
        }
    }

    /// A finished edit of the world view becomes a project step (`OnWorldSelectionModified`).
    fn apply_world_edit(&mut self, ed: &wsel::TransformEdit) {
        // collision, navmesh polys and interior entities have their own files
        if self.apply_collision_world_edit(ed)
            || self.apply_nav_poly_world_edit(ed)
            || self.apply_interior_world_edit(ed)
        {
            return;
        }
        // edits of game ymaps add the ymap to the project (`OnWorldEntityModified`)
        if let Some(h) = ed.item.ymap()
            && h != 0 // Model view entities have no ymap
            && self
                .project
                .as_ref()
                .is_some_and(|p| p.ymap_by_name_hash(h).is_none())
        {
            self.add_game_ymap(h);
        }
        // LOD lights, entity extensions and water quads have no item kind; audio and
        // scenario files of the game join the project first (`world_items.rs`)
        if self.apply_extra_world_edit(ed) {
            return;
        }
        self.ensure_world_item_file(&ed.item);
        let Some(p) = &mut self.project else {
            return;
        };
        let Some(r) = world_to_project(p, &ed.item) else {
            return;
        };
        let Some(mut v) = get_item(p, r) else {
            return;
        };
        apply_transform(&mut v, &ed.after);
        let label = format!("Move {}", kind_label(r.kind));
        if undo::do_set(p, &mut self.undo, &label, r, v, 0.0, false) {
            self.select(Sel::Item(r));
        }
    }

    /// The edits the world view's undo / redo made: when the project's history has the steps it
    /// recorded for that world step on top, they are undone / redone (popped, not added again).
    /// Returns the edits that still have to be applied.
    fn pop_world_history(&mut self, edits: Vec<wsel::TransformEdit>) -> Vec<wsel::TransformEdit> {
        let mut keep = Vec::new();
        let mut handled: Vec<(u64, bool)> = Vec::new();
        for ed in edits {
            let (Some(k), true) = (ed.step, ed.history != wsel::EditHistory::New) else {
                keep.push(ed);
                continue;
            };
            let redo = ed.history == wsel::EditHistory::Redo;
            if handled.contains(&(k, redo)) {
                continue;
            }
            if self.replay_world_step(k, redo) {
                handled.push((k, redo));
            } else {
                keep.push(ed);
            }
        }
        keep
    }

    /// Undo / redo the project steps tagged `key` that are on top of the history. False when the
    /// top step is not one of them.
    pub(super) fn replay_world_step(&mut self, key: u64, redo: bool) -> bool {
        let Some(p) = &mut self.project else {
            return false;
        };
        let mut last: Option<Sel> = None;
        loop {
            let tag = if redo {
                self.undo.redo_tag()
            } else {
                self.undo.undo_tag()
            };
            if tag != Some(key) {
                break;
            }
            let r = if redo {
                self.undo.redo(p)
            } else {
                self.undo.undo(p)
            };
            let Some(r) = r else { break };
            last = Some(match (r.select, r.file) {
                (Some(i), _) if get_item(p, i).is_some() => Sel::Item(i),
                (_, Some(f)) => Sel::File(f),
                _ => self.sel,
            });
        }
        let Some(sel) = last else {
            return false;
        };
        self.structure_changed = true;
        self.select(sel);
        // the world view drove this change: do not send it back
        self.last_proj_sel = self.sel;
        self.status = if redo { "Redo" } else { "Undo" }.into();
        true
    }

    /// Add a game ymap (by name hash) to the project (`AddYmapToProject`).
    fn add_game_ymap(&mut self, hash: u32) {
        let Some(cache) = overlay::cache() else {
            return;
        };
        let cw_world::LoadState::Loaded(y) = cache.load_ymap(hash) else {
            self.status = "Could not load the ymap".into();
            return;
        };
        let mut y = (*y).clone();
        let name = format!("{}.ymap", JenkIndex::global().name_or_hex(hash));
        ymaptools::set_ymap_name_from_file(&mut y, &name);
        let p = self.ensure_project();
        let path = p.file.full_path(&name);
        if let Some(id) = p.add_entry(
            ProjectFileKind::Ymap,
            name.clone(),
            path,
            FileData::Ymap(Box::new(y)),
        ) {
            p.set_changed(id);
            self.current.insert(ProjectFileKind::Ymap, id);
            self.status = format!("Added {name} to the project");
        }
        self.dirty = true;
    }

    // ------------------------------------------------------------------ actions

    fn handle_actions(&mut self, actions: Vec<Action>, world: &mut WorldView) {
        for a in actions {
            match a {
                Action::Delete(r) => self.delete_item(r),
                Action::GoTo(p) => world.teleport(p),
                Action::EditArchetype(h) => {
                    let found = self.project.as_ref().and_then(|p| {
                        p.files.iter().find_map(|e| {
                            let y = e.data.ytyp()?;
                            let i = y.archetypes.iter().position(|a| a.base.name == h)?;
                            Some(ItemRef {
                                file: e.id,
                                kind: ItemKind::Archetype,
                                index: i,
                            })
                        })
                    });
                    match found {
                        Some(r) => self.select(Sel::Item(r)),
                        None => {
                            self.status = format!(
                                "Archetype {} is not in a project ytyp",
                                JenkIndex::global().name_or_hex(h)
                            )
                        }
                    }
                }
                Action::NewMloEntity { file, archetype } => {
                    self.current.insert(ProjectFileKind::Ytyp, file);
                    let mut d = items::new_entity_def(Vec3::ZERO);
                    d.lod_level = 0;
                    self.insert(
                        ItemRef {
                            file,
                            kind: ItemKind::MloEntity { archetype },
                            index: usize::MAX,
                        },
                        ItemValue::MloEntity(Box::new(d)),
                        "New Mlo Entity",
                    );
                }
                Action::CalcYmapFlags(f) | Action::CalcYmapExtents(f) => {
                    let flags = matches!(a, Action::CalcYmapFlags(_));
                    if let Some(p) = &mut self.project {
                        let label = if flags {
                            "Calculate Ymap Flags"
                        } else {
                            "Calculate Ymap Extents"
                        };
                        undo::do_file_op(p, &mut self.undo, label, f, |d| {
                            let Some(y) = d.ymap_mut() else {
                                return false;
                            };
                            let c = if flags {
                                ymaptools::calc_flags(y)
                            } else {
                                ymaptools::calc_extents(y, &arch_bounds)
                            };
                            ymaptools::sync_cmap(y);
                            c
                        });
                    }
                }
                Action::OccludeGeometry { item, verts, inds } => {
                    if let Some(p) = &mut self.project {
                        undo::do_file_op(p, &mut self.undo, "Edit OccludeModel", item.file, |d| {
                            d.ymap_mut().is_some_and(|y| {
                                editing::set_occlude_geometry(y, item.index, &verts, &inds)
                            })
                        });
                    }
                }
                Action::Status(s) => self.status = s,
            }
            self.dirty = true;
        }
    }

    fn import_menyoo(
        &mut self,
        name: String,
        placements: Vec<menyoo::MenyooPlacement>,
        toasts: &mut Toasts,
    ) {
        let p = self.ensure_project();
        let fname = format!("{name}.ymap");
        let path = p.file.full_path(&fname);
        let mut y = cw_meta::YmapFile {
            content_flags: 65,
            ..Default::default()
        };
        let (ents, cars, peds, unk) = menyoo::import_into(&mut y, &placements);
        ymaptools::calc_flags(&mut y);
        ymaptools::calc_extents(&mut y, &arch_bounds);
        ymaptools::set_ymap_name_from_file(&mut y, &fname);
        ymaptools::sync_cmap(&mut y);
        match p.add_entry(
            ProjectFileKind::Ymap,
            fname.clone(),
            path,
            FileData::Ymap(Box::new(y)),
        ) {
            Some(id) => {
                p.set_changed(id);
                self.select(Sel::File(id));
                toasts.info(format!(
                    "{ents} entities imported. {cars} car generators imported. {peds} peds ignored. {unk} others ignored."
                ));
            }
            None => toasts.error(format!("{fname} is already in the project")),
        }
    }

    fn delete_grass(&mut self) {
        let Some(p) = &mut self.project else {
            return;
        };
        let centre = spawn_pos(self.tools.delete_grass_radius.max(5.0));
        let radius = self.tools.delete_grass_radius;
        let mode = self.tools.delete_grass_mode;
        let sel = self.sel;
        let cur_ymap = self.current.get(&ProjectFileKind::Ymap).copied();
        let targets: Vec<(FileId, Option<usize>)> = match mode {
            1 => match sel {
                Sel::Item(r) if r.kind == ItemKind::GrassBatch => vec![(r.file, Some(r.index))],
                _ => Vec::new(),
            },
            2 => cur_ymap.map(|f| vec![(f, None)]).unwrap_or_default(),
            _ => p
                .files
                .iter()
                .filter(|e| e.data.ymap().is_some())
                .map(|e| (e.id, None))
                .collect(),
        };
        let mut total = 0;
        for (f, batch) in targets {
            let mut n = 0;
            undo::do_file_op(p, &mut self.undo, "Delete Grass", f, |d| {
                let Some(y) = d.ymap_mut() else {
                    return false;
                };
                n = tools::delete_grass(y, batch, centre, radius);
                n > 0
            });
            total += n;
        }
        self.tools.status = format!("Deleted {total} grass instances");
        self.dirty = true;
    }

    // ------------------------------------------------------------------ jobs

    fn poll_jobs(&mut self, ctx: &egui::Context, toasts: &mut Toasts) {
        let mut i = 0;
        while i < self.jobs.len() {
            let done = match &mut self.jobs[i] {
                Job::OpenProject(j) => j.poll().map(|r| match r {
                    Ok(Some((p, errors))) => {
                        for e in errors {
                            toasts.error(e);
                        }
                        self.status = format!("Opened project {}", p.file.name);
                        self.project = Some(p);
                        self.undo.clear();
                        self.current.clear();
                        self.select(Sel::Project);
                        self.structure_changed = true;
                        None
                    }
                    Ok(None) => None,
                    Err(e) => {
                        toasts.error(format!("Open project failed: {e}"));
                        None
                    }
                }),
                Job::OpenFiles(j) => j
                    .poll()
                    .map(|r| match r {
                        Ok(l) => Some(l),
                        Err(e) => {
                            toasts.error(e);
                            None
                        }
                    })
                    .map(|l| {
                        if let Some(l) = l {
                            self.add_loaded(l, toasts);
                        }
                        None
                    }),
                Job::SaveAsPath(t, j) => {
                    let t = *t;
                    j.poll().map(|r| match r {
                        Ok(Some(path)) => Some((t, path)),
                        Ok(None) => None,
                        Err(e) => {
                            toasts.error(e);
                            None
                        }
                    })
                }
                Job::Save(j) => j.poll().map(|r| {
                    match r {
                        Ok(s) => self.apply_saved(s, toasts),
                        Err(e) => toasts.error(e),
                    }
                    None
                }),
                Job::Menyoo(j) => j.poll().map(|r| {
                    match r {
                        Ok(Some((name, pl))) => self.import_menyoo(name, pl, toasts),
                        Ok(None) => {}
                        Err(e) => toasts.error(format!("Menyoo import failed: {e}")),
                    }
                    None
                }),
                Job::LodLights(j) => j.poll().map(|r| {
                    self.apply_lod_lights(r, toasts);
                    None
                }),
                Job::NavMesh(j) => j.poll().map(|r| {
                    self.apply_navmesh(r, toasts);
                    None
                }),
            };
            match done {
                Some(next) => {
                    self.jobs.remove(i);
                    if let Some((t, path)) = next {
                        match t {
                            SaveTarget::Project => self.save_project_to(ctx, path),
                            SaveTarget::File(id) => {
                                self.start_save(ctx, vec![(id, Some(path))], None)
                            }
                        }
                    }
                    self.dirty = true;
                }
                None => i += 1,
            }
        }
    }

    // ------------------------------------------------------------------ UI

    /// Show the window and run the world integration. Call once per frame.
    pub fn show(&mut self, ctx: &egui::Context, world: &mut WorldView, toasts: &mut Toasts) {
        if overlay::take_open_request() {
            self.open = true;
        }
        self.poll_jobs(ctx, toasts);
        self.sync_world(world);
        if self.open {
            let mut open = true;
            let title = match &self.project {
                Some(p) => format!(
                    "Project - {}{}",
                    if p.any_changes() { "*" } else { "" },
                    p.file.name
                ),
                None => "Project - CodeWalker".to_string(),
            };
            let mut actions = Vec::new();
            if self.options.separate_window && !ctx.embed_viewports() {
                // a native window of its own (an egui viewport), drawn in the same frame
                let builder = egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([980.0, 640.0])
                    .with_min_inner_size([420.0, 260.0]);
                ctx.show_viewport_immediate(
                    egui::ViewportId::from_hash_of("cw_project_window"),
                    builder,
                    |ui, _class| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            self.ui(ui, &mut actions, toasts);
                        });
                        let vctx = ui.ctx().clone();
                        if vctx.input(|i| i.viewport().close_requested()) {
                            open = false;
                        }
                        if vctx.memory(|m| m.focused().is_none()) {
                            self.shortcuts(&vctx, toasts);
                        }
                    },
                );
            } else {
                egui::Window::new(title)
                    .id(egui::Id::unique("cw_project_window"))
                    .open(&mut open)
                    .default_size([980.0, 640.0])
                    .min_size([420.0, 260.0])
                    .resizable(true)
                    .constrain(true)
                    .show(ctx, |ui| self.ui(ui, &mut actions, toasts));
                if ctx.memory(|m| m.focused().is_none()) {
                    self.shortcuts(ctx, toasts);
                }
            }
            self.open = open;
            self.handle_actions(actions, world);
        }
        if self.dirty {
            self.dirty = false;
            match &self.project {
                Some(p) => {
                    let cache = overlay::cache();
                    overlay::publish(Some(tools::build_overlay(
                        p,
                        self.options.render_project_items,
                        self.options.render_gtav_map,
                        self.selected_item(),
                        cache.as_deref(),
                    )));
                }
                None => overlay::publish(None),
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context, toasts: &mut Toasts) {
        use egui::{Key, Modifiers};
        // a focused text field owns the keyboard: its own copy / paste / undo, not the project's
        if ctx.text_edit_focused() {
            return;
        }
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if pressed(Modifiers::COMMAND, Key::Z) {
            self.undo_redo(false);
        }
        if pressed(Modifiers::COMMAND, Key::Y) {
            self.undo_redo(true);
        }
        if pressed(Modifiers::COMMAND, Key::C) {
            self.copy_item();
        }
        if pressed(Modifiers::COMMAND, Key::X)
            && self.copy_item()
            && let Some(r) = self.selected_item()
        {
            self.delete_item(r);
        }
        if pressed(Modifiers::COMMAND, Key::V) {
            self.paste_item();
        }
        if pressed(Modifiers::SHIFT, Key::Delete)
            && let Some(r) = self.selected_item()
        {
            self.delete_item(r);
        }
        let _ = toasts;
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui, toasts: &mut Toasts) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                ui.menu_button("New", |ui| {
                    if ui.button("Project").clicked() {
                        self.new_project();
                        ui.close();
                    }
                    ui.separator();
                    for (k, l) in [
                        (ProjectFileKind::Ymap, "Ymap File"),
                        (ProjectFileKind::Ytyp, "Ytyp File"),
                        (ProjectFileKind::Ybn, "Ybn File"),
                        (ProjectFileKind::Ynd, "Ynd File"),
                        (ProjectFileKind::Ynv, "Ynv File"),
                        (ProjectFileKind::Trains, "Trains File"),
                        (ProjectFileKind::Scenario, "Scenario File"),
                        (ProjectFileKind::AudioRel, "Audio Dat File"),
                    ] {
                        if ui.button(l).clicked() {
                            self.new_file(k);
                            ui.close();
                        }
                    }
                });
                if ui.button("Open Project...").clicked() {
                    self.open_project_dialog(&ctx);
                    ui.close();
                }
                if ui.button("Open Files...").clicked() {
                    self.open_files_dialog(&ctx, false);
                    ui.close();
                }
                if ui.button("Open Folder...").clicked() {
                    self.open_files_dialog(&ctx, true);
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(self.has_project(), egui::Button::new("Close Project"))
                    .clicked()
                {
                    self.close_project(toasts);
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(self.has_project(), egui::Button::new("Save Project"))
                    .clicked()
                {
                    self.save_project(&ctx, false);
                    ui.close();
                }
                if ui
                    .add_enabled(self.has_project(), egui::Button::new("Save Project As..."))
                    .clicked()
                {
                    self.save_project(&ctx, true);
                    ui.close();
                }
                let item_name = self
                    .selected_file()
                    .and_then(|f| self.project.as_ref()?.entry(f))
                    .map(|e| e.name.clone());
                let has = item_name.is_some();
                let n = item_name.unwrap_or_default();
                // hidden, not greyed, without a current file (`SetCurrentSaveItem`)
                if has && ui.button(format!("Save {n}")).clicked() {
                    self.save_item(&ctx, false);
                    ui.close();
                }
                if has && ui.button(format!("Save {n} As...")).clicked() {
                    self.save_item(&ctx, true);
                    ui.close();
                }
            });
            ui.menu_button("Edit", |ui| {
                let undo_label = self
                    .undo
                    .undo_label()
                    .map(|l| format!("Undo {l}"))
                    .unwrap_or_else(|| "Undo".into());
                let redo_label = self
                    .undo
                    .redo_label()
                    .map(|l| format!("Redo {l}"))
                    .unwrap_or_else(|| "Redo".into());
                if ui
                    .add_enabled(
                        self.undo.can_undo(),
                        egui::Button::new(undo_label).shortcut_text("Ctrl+Z"),
                    )
                    .clicked()
                {
                    self.undo_redo(false);
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.undo.can_redo(),
                        egui::Button::new(redo_label).shortcut_text("Ctrl+Y"),
                    )
                    .clicked()
                {
                    self.undo_redo(true);
                    ui.close();
                }
                ui.separator();
                let has_item = self.selected_item().is_some();
                if ui
                    .add_enabled(
                        has_item,
                        egui::Button::new("Cut Item").shortcut_text("Ctrl+X"),
                    )
                    .clicked()
                {
                    if self.copy_item()
                        && let Some(r) = self.selected_item()
                    {
                        self.delete_item(r);
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(
                        has_item,
                        egui::Button::new("Copy Item").shortcut_text("Ctrl+C"),
                    )
                    .clicked()
                {
                    self.copy_item();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.clipboard.is_some(),
                        egui::Button::new("Paste Item").shortcut_text("Ctrl+V"),
                    )
                    .clicked()
                {
                    self.paste_item();
                    ui.close();
                }
                if ui
                    .add_enabled(has_item, egui::Button::new("Clone Item"))
                    .clicked()
                {
                    let saved = self.clipboard.clone();
                    if self.copy_item() {
                        self.paste_item();
                    }
                    self.clipboard = saved;
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        has_item,
                        egui::Button::new("Delete Item").shortcut_text("Shift+Del"),
                    )
                    .clicked()
                {
                    if let Some(r) = self.selected_item() {
                        self.delete_item(r);
                    }
                    ui.close();
                }
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.show_explorer, "Project Explorer");
                ui.menu_button("Theme", |ui| {
                    let mut pref = ui.ctx().options(|o| o.theme_preference);
                    let before = pref;
                    ui.radio_value(&mut pref, egui::ThemePreference::System, "Blue");
                    ui.radio_value(&mut pref, egui::ThemePreference::Light, "Light");
                    ui.radio_value(&mut pref, egui::ThemePreference::Dark, "Dark");
                    if pref != before {
                        ui.ctx().set_theme(pref);
                    }
                });
            });
            self.file_menus(ui);
            ui.menu_button("Tools", |ui| {
                for (t, l) in [
                    (ToolPanel::Manifest, "Manifest Generator"),
                    (ToolPanel::LodLights, "LOD Lights Generator"),
                    (ToolPanel::NavMesh, "Nav Mesh Generator"),
                ] {
                    if ui.button(l).clicked() {
                        if t == ToolPanel::Manifest {
                            self.refresh_manifest();
                        }
                        self.select(Sel::Tool(t));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Import Menyoo XML...").clicked() {
                    self.jobs.push(Job::Menyoo(Pending::spawn_thread(
                        &ctx,
                        "Import Menyoo XML",
                        || {
                            let Some(path) = rfd::FileDialog::new()
                                .add_filter("XML Files", &["xml"])
                                .pick_file()
                            else {
                                return Ok(None);
                            };
                            let text = std::fs::read_to_string(&path)
                                .map_err(|e| format!("{}: {e}", path.display()))?;
                            let name = path
                                .file_stem()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "menyoo".into());
                            Ok(Some((name, menyoo::parse(&text)?)))
                        },
                    )));
                    ui.close();
                }
                ui.separator();
                if ui.button("Delete Grass...").clicked() {
                    self.select(Sel::Tool(ToolPanel::DeleteGrass));
                    ui.close();
                }
            });
            ui.menu_button("Options", |ui| {
                let o = &mut self.options;
                let mut c = false;
                c |= ui
                    .checkbox(&mut o.render_gtav_map, "Render GTAV Map")
                    .changed();
                c |= ui
                    .checkbox(&mut o.render_project_items, "Render Project Items")
                    .changed();
                ui.separator();
                ui.checkbox(&mut o.auto_calc_flags, "Auto Calculate Ymap Flags");
                ui.checkbox(&mut o.auto_calc_extents, "Auto Calculate Ymap Extents");
                ui.separator();
                ui.checkbox(&mut o.display_entity_indexes, "Display Entity Indexes");
                ui.separator();
                ui.checkbox(&mut o.separate_window, "Separate Window")
                    .on_hover_text("A window of its own that can be moved outside the main window");
                if c {
                    self.dirty = true;
                }
            });
        });
    }

    fn refresh_manifest(&mut self) {
        if let Some(p) = &self.project {
            let cache = overlay::cache();
            self.manifest = tools::generate_manifest(p, cache.as_deref());
        }
    }

    /// The Ymap / Ytyp / Ybn / ... menus, shown when a file of that kind is current.
    fn file_menus(&mut self, ui: &mut egui::Ui) {
        let mut audio_new: Option<(FileId, u8)> = None;
        for kind in ProjectFileKind::ALL {
            let Some(id) = self.current_file(kind) else {
                continue;
            };
            let Some(name) = self
                .project
                .as_ref()
                .and_then(|p| p.entry(id))
                .map(|e| e.name.clone())
            else {
                continue;
            };
            let title = match kind {
                ProjectFileKind::AudioRel => "Audio",
                k => k.label(),
            };
            ui.menu_button(title, |ui| {
                ui.add_enabled(false, egui::Button::new(format!("({name})")));
                ui.separator();
                let mlo_arch = self.selected_item().and_then(|r| match r.kind {
                    ItemKind::Archetype if r.file == id => Some(r.index),
                    ItemKind::MloEntity { archetype }
                    | ItemKind::MloRoom { archetype }
                    | ItemKind::MloPortal { archetype }
                    | ItemKind::MloEntitySet { archetype }
                        if r.file == id =>
                    {
                        Some(archetype)
                    }
                    _ => None,
                });
                let sel_kind = self.selected_item().filter(|r| r.file == id);
                let geom_sel = sel_kind.is_some_and(|r| match r.kind {
                    ItemKind::BoundPoly { .. } | ItemKind::BoundVertex { .. } => true,
                    ItemKind::Bounds => self
                        .project
                        .as_ref()
                        .and_then(|p| get_item(p, r))
                        .is_some_and(
                            |v| matches!(v, ItemValue::Bounds(b) if b.geometry().is_some()),
                        ),
                    _ => false,
                });
                let point_sel = sel_kind.is_some_and(|r| r.kind == ItemKind::ScenarioPoint);
                let has_mlo = mlo_arch.is_some_and(|a| {
                    self.project
                        .as_ref()
                        .and_then(|p| p.entry(id)?.data.ytyp()?.archetypes.get(a)?.mlo.as_ref())
                        .is_some()
                });
                let want: std::cell::Cell<Option<(ItemKind, bool)>> = std::cell::Cell::new(None);
                let new = |ui: &mut egui::Ui, label: &str, k: Option<ItemKind>| match k {
                    Some(k) => {
                        if ui.button(label).clicked() {
                            want.set(Some((k, false)));
                            ui.close();
                        }
                    }
                    None => {
                        ui.add_enabled(false, egui::Button::new(label))
                            .on_disabled_hover_text("Not implemented");
                    }
                };
                match kind {
                    ProjectFileKind::Ymap => {
                        new(ui, "New Entity", Some(ItemKind::Entity));
                        new(ui, "New Car Generator", Some(ItemKind::CarGen));
                        new(ui, "New Grass Batch", Some(ItemKind::GrassBatch));
                        ui.separator();
                        new(ui, "New LOD Light", Some(ItemKind::LodLight));
                        new(ui, "New Box Occluder", Some(ItemKind::BoxOccluder));
                        new(ui, "New Occlude Model", Some(ItemKind::OccludeModel));
                        new(
                            ui,
                            "New Time Cycle Modifier",
                            Some(ItemKind::TimeCycleModifier),
                        );
                    }
                    ProjectFileKind::Ytyp => {
                        new(ui, "New Archetype", Some(ItemKind::Archetype));
                        new(ui, "New Archetype from YDR...", None);
                        let a = mlo_arch.unwrap_or(0);
                        let k = |k: ItemKind| has_mlo.then_some(k);
                        ui.add_enabled_ui(has_mlo, |ui| {
                            ui.menu_button("Mlo", |ui| {
                                new(ui, "New Entity", k(ItemKind::MloEntity { archetype: a }));
                                new(ui, "New Room", k(ItemKind::MloRoom { archetype: a }));
                                new(ui, "New Portal", k(ItemKind::MloPortal { archetype: a }));
                                new(
                                    ui,
                                    "New Entity Set",
                                    k(ItemKind::MloEntitySet { archetype: a }),
                                );
                            });
                        });
                    }
                    ProjectFileKind::Ybn => {
                        ui.menu_button("New Bounds", |ui| {
                            for l in [
                                "Box", "Sphere", "Capsule", "Cylinder", "Disc", "Cloth", "Geometry",
                            ] {
                                new(ui, l, None);
                            }
                            new(ui, "Geometry BVH", Some(ItemKind::Bounds));
                            new(ui, "Composite", None);
                        });
                        ui.add_enabled_ui(geom_sel, |ui| {
                            ui.menu_button("New Polygon", |ui| {
                                new(ui, "Triangle", Some(ItemKind::BoundPoly { bounds: 0 }));
                                for l in ["Sphere", "Capsule", "Box", "Cylinder"] {
                                    new(ui, l, None);
                                }
                            });
                        });
                    }
                    ProjectFileKind::Ynd => new(ui, "New Node", Some(ItemKind::YndNode)),
                    ProjectFileKind::Ynv => {
                        new(ui, "New Polygon", Some(ItemKind::YnvPoly));
                        ui.separator();
                        new(ui, "New Point", Some(ItemKind::YnvPoint));
                        new(ui, "New Portal", Some(ItemKind::YnvPortal));
                    }
                    ProjectFileKind::Trains => new(ui, "New Node", Some(ItemKind::TrainNode)),
                    ProjectFileKind::Scenario => {
                        if ui.button("New Point (Blank)").clicked() {
                            want.set(Some((ItemKind::ScenarioPoint, true)));
                            ui.close();
                        }
                        if ui
                            .add_enabled(point_sel, egui::Button::new("New Point (from Selected)"))
                            .clicked()
                        {
                            want.set(Some((ItemKind::ScenarioPoint, false)));
                            ui.close();
                        }
                        new(ui, "New Entity Override", Some(ItemKind::ScenarioEntity));
                        new(ui, "New Chain", Some(ItemKind::ScenarioNode));
                        new(ui, "New Cluster", Some(ItemKind::ScenarioCluster));
                        new(ui, "Import Chain...", None);
                        ui.separator();
                        new(ui, "New Chain Edge", Some(ItemKind::ScenarioEdge));
                    }
                    ProjectFileKind::AudioRel => {
                        for want in [
                            "New Ambient Rule",
                            "New Static Emitter",
                            "New Static Emitter List",
                            "New Ambient Zone",
                            "New Ambient Zone List",
                            "New Interior",
                            "New Interior Room",
                        ] {
                            if let Some((t, l)) =
                                editing::AUDIO_NEW_TYPES.iter().find(|x| x.1 == want)
                                && ui.button(*l).clicked()
                            {
                                audio_new = Some((id, *t));
                                ui.close();
                            }
                        }
                    }
                    _ => {}
                }
                if let Some((k, blank)) = want.take() {
                    self.current.insert(kind, id);
                    self.new_blank_point = blank;
                    self.new_item(k);
                }
                ui.separator();
                ui.add_enabled(false, egui::Button::new("Add to Project"))
                    .on_disabled_hover_text("Already in the project");
                if ui.button("Remove from Project").clicked() {
                    self.remove_file(id);
                    ui.close();
                }
            });
        }
        if let Some((id, t)) = audio_new {
            self.current.insert(ProjectFileKind::AudioRel, id);
            self.new_audio_item(id, t);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>, toasts: &mut Toasts) {
        egui::Panel::top("project_menu").show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("project_menu_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| self.menu_bar(ui, toasts));
        });
        egui::Panel::bottom("project_status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if !self.jobs.is_empty() {
                    ui.spinner();
                }
                ui.add(egui::Label::new(&self.status).truncate());
            });
        });
        if self.show_explorer {
            egui::Panel::left("project_explorer")
                .resizable(true)
                .default_size(280.0)
                .size_range(240.0..=600.0)
                .show(ui, |ui| {
                    let Some(p) = &self.project else {
                        ui.weak("No project");
                        return;
                    };
                    let out = panels::explorer::show(ui, p, &self.sel);
                    let goto = match out.activate {
                        Some(Sel::Item(r)) => get_item(p, r).and_then(|v| v.position()),
                        _ => None,
                    };
                    if let Some(pos) = goto {
                        actions.push(Action::GoTo(pos));
                    }
                    if let Some(s) = out.select {
                        self.select(s);
                    }
                    if let Some(f) = out.remove_file {
                        self.remove_file(f);
                    }
                    if let Some(f) = out.save_file {
                        self.select(Sel::File(f));
                        let ctx = ui.ctx().clone();
                        self.save_item(&ctx, false);
                    }
                });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            // Scroll both ways: wide rows (three DragValues) scroll sideways instead of running
            // off the window. Wrapping content still wraps at the panel width (at least 560).
            let w = ui.available_width() - ui.spacing().scroll.allocated_width();
            egui::ScrollArea::both()
                .id_salt("project_panel")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_min_width(w.clamp(1.0, 560.0));
                    ui.set_max_width(w.max(560.0));
                    self.panel(ui, actions)
                });
        });
    }

    fn panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let sel = self.sel;
        match sel {
            Sel::None => panels::other::welcome_panel(ui),
            Sel::Project => {
                if let Some(p) = &mut self.project
                    && panels::other::project_panel(ui, p)
                {
                    self.dirty = true;
                }
            }
            Sel::Tool(t) => {
                if t == ToolPanel::Manifest && ui.button("Refresh").clicked() {
                    self.refresh_manifest();
                }
                match panels::other::tool_panel(ui, t, &mut self.tools, &self.manifest) {
                    ToolResult::None => {}
                    ToolResult::GenerateLodLights => self.start_lod_lights(ui.ctx()),
                    ToolResult::GenerateNavMesh => self.start_navmesh(ui.ctx()),
                    ToolResult::DeleteGrass => self.delete_grass(),
                }
            }
            Sel::File(id) => {
                let Some(p) = &mut self.project else {
                    return;
                };
                let rel = p.entry(id).map(|e| p.entry_rel_path(e)).unwrap_or_default();
                let Some(e) = p.entry_mut(id) else {
                    self.sel = Sel::Project;
                    return;
                };
                if self.file_snapshot.as_ref().is_none_or(|(f, _)| *f != id) {
                    self.file_snapshot = Some((id, e.data.clone()));
                }
                let mut cx = FileCtx {
                    project_path: rel,
                    actions,
                };
                if panels::file_panel(ui, &mut cx, e) {
                    e.has_changed = true;
                    let after = e.data.clone();
                    if let Some((_, before)) = self.file_snapshot.replace((id, after.clone())) {
                        self.undo.push(UndoStep {
                            label: format!("Edit {}", e.kind.label()),
                            changes: vec![Change::File {
                                file: id,
                                before: Box::new(before),
                                after: Box::new(after),
                            }],
                            merge_key: None,
                            time: 0.0,
                            world: None,
                        });
                    }
                    self.dirty = true;
                }
            }
            Sel::Item(r) => {
                let Some(p) = &mut self.project else {
                    return;
                };
                let Some(mut v) = get_item(p, r) else {
                    self.sel = Sel::File(r.file);
                    return;
                };
                if self.options.display_entity_indexes {
                    ui.weak(format!("Index: {}", r.index));
                }
                let changed = {
                    let occlude = match (r.kind, p.entry(r.file).and_then(|e| e.data.ymap())) {
                        (ItemKind::OccludeModel, Some(y)) => y
                            .occlude_models
                            .get(r.index)
                            .and_then(|m| y.occlude_model_data(m).ok()),
                        _ => None,
                    };
                    let mut cx = PanelCtx {
                        item: r,
                        actions,
                        occlude,
                    };
                    panels::item_panel(ui, &mut cx, &mut v)
                };
                if changed {
                    let time = ui.ctx().input(|i| i.time);
                    let label = format!("Edit {}", kind_label(r.kind));
                    if undo::do_set(p, &mut self.undo, &label, r, v, time, true) {
                        self.dirty = true;
                    }
                }
            }
        }
    }
}

/// A new composite bounds (`NewYbn`).
fn new_bounds() -> Option<cw_resource::bounds::Bounds> {
    use cw_resource::bounds::{BoundComposite, Bounds, BoundsData, BoundsType};
    Some(Bounds {
        base: Default::default(),
        bounds_type: BoundsType::Composite,
        unknown_11h: 0,
        unknown_12h: 0,
        sphere_radius: 0.0,
        unknown_18h: 0,
        unknown_1ch: 0,
        box_max: Vec3::ZERO,
        margin: 0.04,
        box_min: Vec3::ZERO,
        unknown_3ch: 0,
        box_center: Vec3::ZERO,
        material_index: 0,
        procedural_id: 0,
        room_id_and_ped_density: 0,
        unk_flags: 0,
        sphere_center: Vec3::ZERO,
        poly_flags: 0,
        material_color_index: 0,
        unknown_5eh: 0,
        unknown_60h: Vec3::ONE,
        volume: 0.0,
        transform: glam::Mat4::IDENTITY,
        transform_inv: glam::Mat4::IDENTITY,
        composite_flags1: Default::default(),
        composite_flags2: Default::default(),
        data: BoundsData::Composite(Box::<BoundComposite>::default()),
    })
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_files(&p, out);
        } else if p
            .file_name()
            .and_then(|n| ProjectFileKind::from_file_name(&n.to_string_lossy()))
            .is_some()
        {
            out.push(p);
        }
    }
}

/// Load and parse files (worker thread).
fn load_files(paths: &[PathBuf]) -> Loaded {
    paths
        .iter()
        .map(|path| {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let kind = ProjectFileKind::from_file_name(&name)
                .ok_or_else(|| format!("{name}: unsupported file type"))?;
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let data = model::parse_file(kind, &name, bytes).map_err(|e| format!("{name}: {e}"))?;
            Ok((path.clone(), kind, name, data))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn transform_to_entity() {
        let mut v = ItemValue::Entity(Box::new(items::ymap_entity(items::new_entity_def(
            Vec3::ZERO,
        ))));
        let q = Quat::from_rotation_z(1.0);
        apply_transform(
            &mut v,
            &wsel::Transform {
                position: Vec3::new(1.0, 2.0, 3.0),
                rotation: q,
                scale: Vec3::new(2.0, 2.0, 3.0),
            },
        );
        let ItemValue::Entity(e) = v else {
            panic!("entity expected")
        };
        assert_eq!(e.def.position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(e.def.scale_xy, 2.0);
        assert_eq!(e.def.scale_z, 3.0);
        // stored rotation is the inverse of the orientation (CEntityDef convention)
        assert!(e.def.orientation().angle_between(q) < 1e-4);
    }
}
