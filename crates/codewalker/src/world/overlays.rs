//! World overlays (the "Show" options of `WorldForm`): collision meshes, path nodes, navmeshes,
//! train tracks, scenarios, population zones, car generators, occluders, timecycle modifiers,
//! MLO rooms / portals / entity sets, entity bounds, LOD hierarchy lines.
//!
//! [`Overlays::update`] runs once per frame: it streams the data around the camera, adds the
//! debug geometry to the [`Scene`] and keeps the loaded data in [`OverlayFrame`] so the selection
//! code can pick it.

use std::collections::HashMap;
use std::sync::Arc;

use cw_core::JenkIndex;
use cw_formats::popzones::PopZones;
use cw_formats::trains::TrainTrack;
use cw_formats::{YndFile, YnvFile};
use cw_meta::YmapFile;
use cw_render::{Aabb, LineVertex, Scene};
use cw_resource::bounds::BoundsMaterialTypes;
use cw_world::collision::{CollisionMesh, CollisionStreamer, load_material_types};
use cw_world::popzones::load_popzones;
use cw_world::scenarios::{ScenarioRegion, Scenarios};
use cw_world::space::NodeGrid;
use cw_world::trains::Trains;
use cw_world::water::Water;
use cw_world::{GameFileCache, LoadState, VisibleEntity, World};
use glam::{Mat4, Quat, Vec3};
use parking_lot::Mutex;

use super::audio::AudioZones;
use super::exts::ArchExtCache;
use super::maps::{ChunkCache, Heightmaps, Watermaps};
use super::selection::SelectionMode;

/// The "Show" options of the world view (names and defaults like CodeWalker).
#[derive(Clone, Debug)]
pub struct OverlayOptions {
    /// Show collision meshes.
    pub collision: bool,
    /// Streaming radius of the collision meshes.
    pub collision_radius: f32,
    /// Show paths (ynd).
    pub paths: bool,
    /// Show nav meshes (ynv).
    pub nav_meshes: bool,
    /// Show nav mesh points and portals.
    pub nav_points: bool,
    /// Show train paths.
    pub train_tracks: bool,
    /// Show scenarios.
    pub scenarios: bool,
    /// Show population zones.
    pub pop_zones: bool,
    /// Show car generators.
    pub car_generators: bool,
    /// Show occluders.
    pub occluders: bool,
    /// Show time cycle modifier boxes.
    pub timecycle_mods: bool,
    /// Show MLO rooms.
    pub mlo_rooms: bool,
    /// Show MLO portals.
    pub mlo_portals: bool,
    /// Show MLO entity sets.
    pub mlo_entity_sets: bool,
    /// Show the bounding boxes of the visible entities.
    pub entity_bounds: bool,
    /// Show the bounding spheres of the visible entities.
    pub entity_spheres: bool,
    /// Show lines between LOD parents and children.
    pub lod_lines: bool,
    /// Show the heightmap.
    pub heightmap: bool,
    /// Show the watermap.
    pub watermap: bool,
    /// Show the water quads.
    pub water_quads: bool,
    /// Show the audio zones, rules and emitters.
    pub audio_zones: bool,
    /// Show the outer (activation) bounds of the audio zones.
    pub audio_outer: bool,
    /// Show the selection bounds.
    pub selection_bounds: bool,
    /// "Bounds range" track bar value (`renderboundsmaxdist = v * v`).
    pub bounds_range: f32,
    /// "Path bounds": boxes around the path / nav mesh cells while their mode is selected.
    pub path_bounds: bool,
    /// Collision layer "Drawable": the bounds embedded in the drawables of the visible entities.
    pub collision_drawable: bool,
    /// Show the transform widget.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub widget: bool,
}

impl Default for OverlayOptions {
    fn default() -> Self {
        Self {
            collision: false,
            collision_radius: 120.0,
            paths: false,
            nav_meshes: false,
            nav_points: false,
            train_tracks: false,
            scenarios: false,
            pop_zones: false,
            car_generators: false,
            occluders: false,
            timecycle_mods: false,
            mlo_rooms: false,
            mlo_portals: false,
            mlo_entity_sets: false,
            entity_bounds: false,
            entity_spheres: false,
            lod_lines: false,
            heightmap: false,
            watermap: false,
            water_quads: false,
            audio_zones: false,
            audio_outer: false,
            selection_bounds: true,
            bounds_range: 100.0,
            path_bounds: true,
            collision_drawable: true,
            widget: true,
        }
    }
}

/// Geometry of one cell.
#[derive(Default)]
struct CellGeo {
    lines: Vec<LineVertex>,
    tris: Vec<LineVertex>,
}

/// A value computed once on a worker thread.
struct Lazy<T> {
    slot: Arc<Mutex<LazyState<T>>>,
}

enum LazyState<T> {
    Idle,
    Loading,
    Ready(Arc<T>),
}

impl<T: Send + Sync + 'static> Lazy<T> {
    fn new() -> Self {
        Self {
            slot: Arc::new(Mutex::new(LazyState::Idle)),
        }
    }

    /// The value when ready; starts `f` on a worker thread the first time.
    fn get(&self, f: impl FnOnce() -> T + Send + 'static) -> Option<Arc<T>> {
        let mut s = self.slot.lock();
        match &*s {
            LazyState::Ready(v) => Some(v.clone()),
            LazyState::Loading => None,
            LazyState::Idle => {
                *s = LazyState::Loading;
                drop(s);
                let slot = self.slot.clone();
                rayon::spawn(move || {
                    let v = Arc::new(f());
                    *slot.lock() = LazyState::Ready(v);
                });
                None
            }
        }
    }

    fn reset(&self) {
        *self.slot.lock() = LazyState::Idle;
    }
}

/// The data the overlays loaded for this frame (used for picking).
#[derive(Default)]
pub struct OverlayFrame {
    /// Path node files near the camera: `(cell id, file)`.
    pub ynds: Vec<(i32, Arc<YndFile>)>,
    /// Navmeshes near the camera: `((x, y), file)`.
    pub ynvs: Vec<((i32, i32), Arc<YnvFile>)>,
    /// Collision meshes near the camera.
    pub collision: Vec<Arc<CollisionMesh>>,
    /// Train tracks.
    pub trains: Option<Arc<Trains>>,
    /// Scenario regions near the camera.
    pub scenario_regions: Vec<Arc<ScenarioRegion>>,
    /// Population zones.
    pub pop_zones: Option<Arc<PopZones>>,
    /// Water quads, calming quads and wave quads.
    pub water: Option<Arc<Water>>,
    /// Audio zones, rules and emitters.
    pub audio: Option<Arc<AudioZones>>,
    /// Heightmap files.
    pub heightmaps: Option<Arc<Heightmaps>>,
    /// The watermap.
    pub watermaps: Option<Arc<Watermaps>>,
    /// LOD light ymaps near the camera: `(child hash, child, parent)`.
    pub lod_lights: Vec<(u32, Arc<YmapFile>, Arc<YmapFile>)>,
    /// Archetype extensions (loaded per ytyp in the background).
    pub arch_exts: Option<Arc<ArchExtCache>>,
    /// What the project window published: its scenario and audio files replace the game's files
    /// of the same name (`GetVisibleScenarios`, `GetVisibleAudioFiles`).
    pub project: Option<Arc<crate::project::overlay::Overlay>>,
}

impl OverlayFrame {
    /// All audio placements: the game's (without the files the project replaces, and none when
    /// "Render GTAV Map" is off) followed by the project's.
    pub fn audio_placements(&self) -> impl Iterator<Item = &super::audio::AudioPlacement> {
        let hide_all = self.project.as_ref().is_some_and(|p| p.hide_gtav_map);
        let files = self.project.as_ref().map(|p| &p.world_items.audio_files);
        let game = self
            .audio
            .iter()
            .flat_map(|a| a.placements.iter())
            .filter(move |pl| !hide_all && !files.is_some_and(|f| f.contains(&pl.file)));
        let project = self
            .project
            .iter()
            .flat_map(|p| p.world_items.audio.placements.iter());
        game.chain(project)
    }

    /// The placement of item `index` of audio file `file`.
    pub fn audio_find(&self, file: u32, index: usize) -> Option<&super::audio::AudioPlacement> {
        self.audio_placements()
            .find(|p| p.file == file && p.index == index)
    }
}

/// What the overlays need from the world view each frame.
pub struct OverlayCtx<'a> {
    /// The world.
    pub world: &'a World,
    /// The game file cache.
    pub cache: &'a Arc<GameFileCache>,
    /// Camera position.
    pub cam: Vec3,
    /// Entities drawn this frame.
    pub entities: &'a [VisibleEntity],
    /// Current selection mode (data of that mode is streamed even when its overlay is off).
    pub mode: SelectionMode,
}

/// All overlays with their caches.
pub struct Overlays {
    /// Options.
    pub opts: OverlayOptions,
    /// Data loaded this frame.
    pub frame: OverlayFrame,
    collision: CollisionStreamer,
    materials: Lazy<BoundsMaterialTypes>,
    coll_geo: HashMap<(u32, usize), Arc<Vec<LineVertex>>>,
    /// Meshes of the project's ybn files by name and bounds pointer.
    proj_coll: HashMap<(u32, usize), Arc<CollisionMesh>>,
    drawable_coll_geo: HashMap<(usize, usize), Arc<Vec<LineVertex>>>,
    path_geo: HashMap<i32, Arc<CellGeo>>,
    nav_geo: HashMap<((i32, i32), usize), Arc<CellGeo>>,
    trains: Lazy<Trains>,
    popzones: Lazy<PopZones>,
    scenarios: Lazy<Scenarios>,
    water: Lazy<Water>,
    audio: Lazy<AudioZones>,
    heightmaps: Lazy<Heightmaps>,
    watermaps: Lazy<Watermaps>,
    height_chunks: ChunkCache,
    arch_exts: Arc<ArchExtCache>,
    /// Stream the collision meshes even when they are not shown (ped mode walks on them).
    pub force_collision: bool,
}

impl Default for Overlays {
    fn default() -> Self {
        Self {
            opts: OverlayOptions::default(),
            frame: OverlayFrame::default(),
            collision: CollisionStreamer::default(),
            materials: Lazy::new(),
            coll_geo: HashMap::new(),
            proj_coll: HashMap::new(),
            drawable_coll_geo: HashMap::new(),
            path_geo: HashMap::new(),
            nav_geo: HashMap::new(),
            trains: Lazy::new(),
            popzones: Lazy::new(),
            scenarios: Lazy::new(),
            water: Lazy::new(),
            audio: Lazy::new(),
            heightmaps: Lazy::new(),
            watermaps: Lazy::new(),
            height_chunks: ChunkCache::default(),
            arch_exts: Arc::new(ArchExtCache::default()),
            force_collision: false,
        }
    }
}

// ------------------------------------------------------------------------- shape helpers

/// Add the lines of a circle.
pub fn circle_lines(scene: &mut Scene, c: Vec3, a1: Vec3, a2: Vec3, r: f32, col: [u8; 4]) {
    let n = 24;
    let mut prev = c + a1 * r;
    for k in 1..=n {
        let a = k as f32 / n as f32 * std::f32::consts::TAU;
        let p = c + (a1 * a.cos() + a2 * a.sin()) * r;
        scene.add_line(prev, p, col);
        prev = p;
    }
}

/// Add three circles making a sphere.
pub fn sphere_lines(scene: &mut Scene, c: Vec3, r: f32, col: [u8; 4]) {
    circle_lines(scene, c, Vec3::X, Vec3::Y, r, col);
    circle_lines(scene, c, Vec3::X, Vec3::Z, r, col);
    circle_lines(scene, c, Vec3::Y, Vec3::Z, r, col);
}

/// Add a small cross at a point.
pub fn cross_lines(scene: &mut Scene, p: Vec3, r: f32, col: [u8; 4]) {
    scene.add_line(p - Vec3::X * r, p + Vec3::X * r, col);
    scene.add_line(p - Vec3::Y * r, p + Vec3::Y * r, col);
    scene.add_line(p - Vec3::Z * r, p + Vec3::Z * r, col);
}

pub fn ymaps_near(world: &World, cam: Vec3, range: f32) -> Vec<(u32, Arc<cw_meta::YmapFile>)> {
    // Ymap view: the listed ymaps are what the user looks at, wherever the camera is
    let all = world.view().is_some();
    world
        .loaded_ymaps()
        .into_iter()
        .filter(|(_, y)| {
            if all {
                return true;
            }
            let (lo, hi) = (y.entities_extents_min, y.entities_extents_max);
            // ymaps without entities report zero extents; use the streaming extents then
            let (lo, hi) = if lo == hi {
                (y.streaming_extents_min, y.streaming_extents_max)
            } else {
                (lo, hi)
            };
            cam.cmpge(lo - Vec3::splat(range)).all() && cam.cmple(hi + Vec3::splat(range)).all()
        })
        .collect()
}

/// World matrix of a MLO instance entity (also used for room / portal placement).
pub fn mlo_matrix(e: &cw_meta::ymap::YmapEntity) -> Mat4 {
    e.world_matrix()
}

// ------------------------------------------------------------------------- path geometry

fn path_cell_geo(f: &YndFile, extra: &HashMap<(u16, u16), Vec3>) -> CellGeo {
    let mut g = CellGeo::default();
    let own: HashMap<(u16, u16), Vec3> = f
        .nodes
        .iter()
        .map(|n| ((n.area_id(), n.node_id()), n.position))
        .collect();
    let lookup = |a: u16, n: u16| own.get(&(a, n)).or_else(|| extra.get(&(a, n))).copied();
    let col = |c: [f32; 4]| -> [u8; 4] { c.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8) };
    for n in &f.nodes {
        let p = n.position;
        let c = col(n.colour());
        let c = [c[0].max(60), c[1].max(60), c[2].max(60), 255];
        // node marker: vertical line with a small cross
        g.lines.push(LineVertex::new(p, c));
        g.lines.push(LineVertex::new(p + Vec3::Z * 1.5, c));
        g.lines.push(LineVertex::new(p - Vec3::X * 0.4, c));
        g.lines.push(LineVertex::new(p + Vec3::X * 0.4, c));
        g.lines.push(LineVertex::new(p - Vec3::Y * 0.4, c));
        g.lines.push(LineVertex::new(p + Vec3::Y * 0.4, c));
        let a_off = n.off_road();
        let ped = n.is_ped_node();
        for l in &n.links {
            let Some(q) = lookup(l.area_id, l.node_id) else {
                continue;
            };
            let dir = (q - p).normalize_or_zero();
            let ax = dir.cross(Vec3::Z).normalize_or_zero();
            let shortcut = l.shortcut();
            let lane_w = if shortcut || ped {
                0.5
            } else if l.dont_use_for_navigation() {
                2.5
            } else if l.narrow_road() {
                4.0
            } else {
                5.5
            };
            // lane colour (YndLink.GetColour)
            let mut c = [0.0f32, 0.0, 0.0, 0.5];
            if shortcut {
                c[1] = 0.2;
                c[2] = 0.2;
            } else if ped {
                c[0] = 0.2;
                c[1] = 0.15;
            } else if a_off {
                c = [0.196, 0.156, 0.043, 0.5];
            } else if l.dont_use_for_navigation() {
                c[0] = 0.2;
                c[2] = 0.2;
            } else if l.lane_count_forward() == 0 {
                c[0] = 0.5;
            } else {
                c[1] = 0.2;
            }
            // brighten for visibility (CodeWalker blends them over the road)
            let tc = [
                (c[0] * 255.0 + 40.0).min(255.0) as u8,
                (c[1] * 255.0 + 40.0).min(255.0) as u8,
                (c[2] * 255.0 + 40.0).min(255.0) as u8,
                150,
            ];
            let fwd = l.lane_count_forward() as f32;
            let back = l.lane_count_backward() as f32;
            let lanestot = fwd + back;
            let mut inner = l.lane_offset() * lane_w;
            let mut outer = inner + lane_w * fwd;
            let half = lanestot * lane_w * 0.5;
            if l.lane_count_backward() == 0 {
                inner -= half;
                outer -= half;
            }
            if l.lane_count_forward() == 0 {
                inner += half;
                outer += half;
            }
            let (a, b, cc, d) = (
                q + ax * inner,
                p + ax * inner,
                q + ax * outer,
                p + ax * outer,
            );
            for v in [a, b, cc, cc, b, d] {
                g.tris.push(LineVertex::new(v + Vec3::Z * 0.1, tc));
            }
            // link line with a direction arrow in the middle
            let lc = if l.is_two_way() {
                [90, 255, 130, 230]
            } else {
                [255, 110, 90, 230]
            };
            let mid = (p + q) * 0.5 + Vec3::Z * 0.3;
            g.lines.push(LineVertex::new(p + Vec3::Z * 0.3, lc));
            g.lines.push(LineVertex::new(q + Vec3::Z * 0.3, lc));
            let tip = mid + dir * 1.2;
            for s in [-1.0f32, 1.0] {
                g.lines.push(LineVertex::new(tip, lc));
                g.lines.push(LineVertex::new(mid + ax * (0.8 * s), lc));
            }
        }
    }
    g
}

fn nav_cell_geo(f: &YnvFile) -> CellGeo {
    let mut g = CellGeo::default();
    for t in f.triangles() {
        let c = [
            (t.colour[0].clamp(0.0, 1.0) * 255.0) as u8,
            (t.colour[1].clamp(0.0, 1.0) * 255.0) as u8,
            (t.colour[2].clamp(0.0, 1.0) * 255.0) as u8,
            110,
        ];
        for v in t.vertices {
            g.tris.push(LineVertex::new(v + Vec3::Z * 0.05, c));
        }
    }
    for poly in &f.polys {
        let v = &poly.vertices;
        for i in 0..v.len() {
            g.lines.push(LineVertex::new(v[i], [20, 20, 20, 170]));
            g.lines
                .push(LineVertex::new(v[(i + 1) % v.len()], [20, 20, 20, 170]));
        }
    }
    g
}

impl Overlays {
    /// Forget cached data (game reload).
    pub fn reset(&mut self) {
        self.collision.clear();
        self.coll_geo.clear();
        self.proj_coll.clear();
        self.path_geo.clear();
        self.nav_geo.clear();
        self.trains.reset();
        self.popzones.reset();
        self.scenarios.reset();
        self.materials.reset();
        self.water.reset();
        self.audio.reset();
        self.heightmaps.reset();
        self.watermaps.reset();
        self.height_chunks.clear();
        self.arch_exts.clear();
        self.frame = OverlayFrame::default();
    }

    /// Cached summary for the status bar.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn summary(&self) -> String {
        format!("collision {} meshes", self.collision.len())
    }

    /// Stream the data and add the debug geometry for this frame.
    pub fn update(&mut self, c: &OverlayCtx, scene: &mut Scene) {
        let o = self.opts.clone();
        self.frame = OverlayFrame::default();
        self.frame.project = crate::project::overlay::current();
        let need_coll = o.collision || c.mode == SelectionMode::Collision || self.force_collision;
        let need_path = o.paths || c.mode == SelectionMode::Path;
        let need_nav = o.nav_meshes || c.mode == SelectionMode::NavMesh;
        let need_train = o.train_tracks || c.mode == SelectionMode::TrainTrack;
        let need_scen = o.scenarios || c.mode == SelectionMode::Scenario;
        let need_pop = o.pop_zones || c.mode == SelectionMode::PopZone;

        if need_coll {
            self.update_collision(c, scene, o.collision);
        }
        if need_path {
            self.update_paths(c, scene, o.paths);
        }
        if need_nav {
            self.update_nav(c, scene, o.nav_meshes || c.mode == SelectionMode::NavMesh);
        }
        if need_train {
            let rpf = c.cache.rpf().clone();
            if let Some(t) = self.trains.get(move || Trains::load(&rpf)) {
                if o.train_tracks {
                    draw_trains(scene, &t.tracks, &super::selection::live_drag_edits());
                }
                super::project_items::set_game_trains(t.clone());
                self.frame.trains = Some(t);
            }
        }
        if need_scen {
            let rpf = c.cache.rpf().clone();
            let dlc = c.cache.options().enable_dlc;
            if let Some(s) = self.scenarios.get(move || Scenarios::new(rpf, dlc)) {
                let mut regions = s.regions_near(c.cam, 150.0);
                if let Some(pr) = &self.frame.project {
                    regions =
                        pr.world_items
                            .merge_scenarios(regions, c.cam, 150.0, pr.hide_gtav_map);
                }
                if o.scenarios {
                    let live = super::selection::live_drag_edits();
                    for r in &regions {
                        draw_scenarios(scene, r, c.cam, &live);
                    }
                }
                self.frame.scenario_regions = regions;
            }
        }
        if need_pop {
            let rpf = c.cache.rpf().clone();
            let dlc = c.cache.options().enable_dlc;
            if let Some(z) = self.popzones.get(move || load_popzones(&rpf, dlc)) {
                if o.pop_zones {
                    draw_popzones(scene, &z);
                }
                self.frame.pop_zones = Some(z);
            }
        }
        self.update_extra(c, scene);
        self.draw_ymap_overlays(c, scene);
        if o.entity_bounds || o.entity_spheres {
            // `Renderer.renderboundsmaxdist` (the track bar value squared)
            let max_dist = o.bounds_range * o.bounds_range;
            for e in c.entities {
                if (e.bs_center - c.cam).length() >= max_dist {
                    continue;
                }
                if o.entity_bounds {
                    let a = Aabb::new(e.archetype.bb_min(), e.archetype.bb_max());
                    if a.is_valid() {
                        scene.add_box_lines(&a, &e.world_matrix, [255, 255, 255, 255]);
                    }
                }
                if o.entity_spheres {
                    sphere_lines(scene, e.bs_center, e.bs_radius, [120, 200, 255, 255]);
                }
            }
        }
        if o.lod_lines {
            let tree = c.world.lod_tree();
            for n in &tree.nodes {
                if (n.position - c.cam).length() > 400.0 {
                    continue;
                }
                if let Some(p) = n.parent {
                    let pn = &tree.nodes[p];
                    scene.add_line(n.position, pn.position, [255, 160, 40, 200]);
                }
            }
        }
    }

    fn update_collision(&mut self, c: &OverlayCtx, scene: &mut Scene, draw: bool) {
        let rpf = c.cache.rpf().clone();
        let dlc = c.cache.options().enable_dlc;
        let mats = self.materials.get(move || load_material_types(&rpf, dlc));
        let mut meshes = self
            .collision
            .update(c.world, c.cache, c.cam, self.opts.collision_radius);
        // `GetVisibleYbns`: the project's ybn files replace the game's of the same name, and
        // "Render GTAV Map" off hides the game's
        if let Some(pr) = self.frame.project.clone() {
            if pr.hide_gtav_map {
                meshes.clear();
            }
            let ours: std::collections::HashSet<u32> =
                pr.world_items.ybns.iter().map(|y| y.name).collect();
            meshes.retain(|m| !ours.contains(&m.name));
            let reach = self.opts.collision_radius;
            let mut keep = std::collections::HashSet::new();
            for y in &pr.world_items.ybns {
                let key = (y.name, Arc::as_ptr(&y.bounds) as usize);
                keep.insert(key);
                let m = self
                    .proj_coll
                    .entry(key)
                    .or_insert_with(|| Arc::new(CollisionMesh::from_bounds(y.name, &y.bounds)))
                    .clone();
                if m.tris.is_empty() {
                    continue;
                }
                let b = Aabb::new(m.min - Vec3::splat(reach), m.max + Vec3::splat(reach));
                if b.is_valid() && c.cam.cmpge(b.min).all() && c.cam.cmple(b.max).all() {
                    meshes.push(m);
                }
            }
            self.proj_coll.retain(|k, _| keep.contains(k));
        } else if !self.proj_coll.is_empty() {
            self.proj_coll.clear();
        }
        if draw {
            for m in &meshes {
                let key = (m.name, Arc::as_ptr(m) as usize);
                let geo = self.coll_geo.entry(key).or_insert_with(|| {
                    let mut v = Vec::with_capacity(m.tris.len() * 3);
                    for t in &m.tris {
                        let base = mats
                            .as_ref()
                            .map(|m2| m2.colour(t.material))
                            .unwrap_or([200, 200, 200, 255]);
                        let k = 0.55 + 0.45 * t.normal().z.abs();
                        let col = [
                            (base[0] as f32 * k) as u8,
                            (base[1] as f32 * k) as u8,
                            (base[2] as f32 * k) as u8,
                            110,
                        ];
                        for p in t.v {
                            v.push(LineVertex::new(p, col));
                        }
                    }
                    Arc::new(v)
                });
                scene.triangles.extend_from_slice(geo);
            }
        }
        if self.coll_geo.len() > 600 {
            let keep: std::collections::HashSet<(u32, usize)> = meshes
                .iter()
                .map(|m| (m.name, Arc::as_ptr(m) as usize))
                .collect();
            self.coll_geo.retain(|k, _| keep.contains(k));
        }
        if draw && self.opts.collision_drawable {
            self.draw_drawable_collision(c, scene, mats.as_deref());
        }
        self.frame.collision = meshes;
    }

    /// Collision layer "Drawable" (`Renderer.rendercollisionmeshlayerdrawable`): the bound
    /// embedded in the drawable of every visible entity within the collision range.
    fn draw_drawable_collision(
        &mut self,
        c: &OverlayCtx,
        scene: &mut Scene,
        mats: Option<&BoundsMaterialTypes>,
    ) {
        let range = self.opts.collision_radius;
        let mut budget = 400;
        for e in c.entities {
            if budget == 0 {
                break;
            }
            if (e.world_matrix.w_axis.truncate() - c.cam).length() > range {
                continue;
            }
            let Some(dr) = &e.drawable else { continue };
            let Some(bound) = dr.drawable().and_then(|d| d.bound.as_ref()) else {
                continue;
            };
            budget -= 1;
            let geo = self.drawable_coll_geo.entry(dr.id()).or_insert_with(|| {
                let mut tris = Vec::new();
                cw_world::collision::collect_collision_tris(bound, Mat4::IDENTITY, &mut tris);
                let mut v = Vec::with_capacity(tris.len() * 3);
                for t in &tris {
                    let base = mats
                        .map(|m| m.colour(t.material))
                        .unwrap_or([200, 200, 200, 255]);
                    let k = 0.55 + 0.45 * t.normal().z.abs();
                    let col = [
                        (base[0] as f32 * k) as u8,
                        (base[1] as f32 * k) as u8,
                        (base[2] as f32 * k) as u8,
                        110,
                    ];
                    for p in t.v {
                        v.push(LineVertex::new(p, col));
                    }
                }
                Arc::new(v)
            });
            scene.triangles.extend(geo.iter().map(|lv| {
                LineVertex::new(
                    e.world_matrix.transform_point3(Vec3::from(lv.position)),
                    lv.color,
                )
            }));
        }
        if self.drawable_coll_geo.len() > 800 {
            self.drawable_coll_geo.clear();
        }
    }

    /// Collision layers 0, 1 and 2 of the bounds store to show.
    pub fn set_collision_layers(&mut self, layers: [bool; 3]) {
        self.collision.layers = layers;
    }

    /// Material name of a collision material index (empty until loaded).
    pub fn material_name(&self, idx: u8) -> String {
        match &*self.materials.slot.lock() {
            LazyState::Ready(m) => m.name(idx).to_string(),
            _ => String::new(),
        }
    }

    fn update_paths(&mut self, c: &OverlayCtx, scene: &mut Scene, draw: bool) {
        let cells = NodeGrid::cells_around(c.cam, 1);
        let mut files: Vec<(i32, Arc<YndFile>)> = Vec::new();
        for (x, y) in cells {
            if let LoadState::Loaded(f) = c.cache.request_ynd(NodeGrid::file_hash(x, y)) {
                files.push((NodeGrid::cell_id(x, y), f));
            }
        }
        if self.opts.path_bounds && c.mode == SelectionMode::Path {
            // `renderpathbounds`: a box around every path node file
            for (_, f) in &files {
                let a = Aabb::new(f.bb_min, f.bb_max);
                if a.is_valid() {
                    scene.add_box_lines(&a, &Mat4::IDENTITY, [255, 255, 255, 255]);
                }
            }
        }
        if draw {
            let mut extra: Option<HashMap<(u16, u16), Vec3>> = None;
            for (id, f) in &files {
                let geo = match self.path_geo.get(id) {
                    Some(g) => g.clone(),
                    None => {
                        let ex = extra.get_or_insert_with(|| {
                            files
                                .iter()
                                .flat_map(|(_, f)| {
                                    f.nodes
                                        .iter()
                                        .map(|n| ((n.area_id(), n.node_id()), n.position))
                                })
                                .collect()
                        });
                        let g = Arc::new(path_cell_geo(f, ex));
                        self.path_geo.insert(*id, g.clone());
                        g
                    }
                };
                scene.lines.extend_from_slice(&geo.lines);
                scene.triangles.extend_from_slice(&geo.tris);
            }
        }
        if self.path_geo.len() > 64 {
            self.path_geo.clear();
        }
        self.frame.ynds = files;
    }

    fn update_nav(&mut self, c: &OverlayCtx, scene: &mut Scene, draw: bool) {
        let mut out = Vec::new();
        let mine = self.frame.project.clone();
        let mut game: Vec<_> = c.world.navmeshes_near(c.cam, 1).into_iter().collect();
        // the project's navmesh replaces the game's cell (`GetVisibleNavmeshes` style) and is
        // shown when it is near, even if the game cell is not loaded
        if let Some(pr) = &mine {
            if pr.hide_gtav_map {
                game.clear();
            }
            for (cell, y) in &pr.world_items.ynvs {
                game.retain(|(c2, _)| c2 != cell);
                let near = cw_world::space::NavGrid::cells_around(c.cam, 1).contains(cell);
                if near {
                    game.push((*cell, LoadState::Loaded(y.clone())));
                }
            }
        }
        for (cell, st) in game {
            if let LoadState::Loaded(f) = st {
                if self.opts.path_bounds
                    && c.mode == SelectionMode::NavMesh
                    && let Some(t) = &f.nav.sector_tree
                {
                    let a = Aabb::new(t.aabb_min.truncate(), t.aabb_max.truncate());
                    if a.is_valid() {
                        scene.add_box_lines(&a, &Mat4::IDENTITY, [255, 255, 255, 255]);
                    }
                }
                if draw {
                    let g = self
                        .nav_geo
                        .entry((cell, Arc::as_ptr(&f) as usize))
                        .or_insert_with(|| Arc::new(nav_cell_geo(&f)))
                        .clone();
                    scene.triangles.extend_from_slice(&g.tris);
                    scene.lines.extend_from_slice(&g.lines);
                    if self.opts.nav_points {
                        let live = super::selection::live_drag_edits();
                        for (i, p) in f.points.iter().enumerate() {
                            // a point being dragged is drawn where the mouse has it
                            let pos = live
                                .get(&super::selection::ItemRef::NavPoint { cell, index: i })
                                .map_or(p.position, |t| t.position);
                            cross_lines(scene, pos, 0.4, [255, 255, 0, 255]);
                        }
                        for pt in &f.portals {
                            scene.add_line(pt.position_from, pt.position_to, [255, 0, 255, 255]);
                        }
                    }
                }
                out.push((cell, f));
            }
        }
        if self.nav_geo.len() > 64 {
            self.nav_geo.clear();
        }
        // only the game's cells may be copied into the project
        let game_only: Vec<_> = out
            .iter()
            .filter(|(cell, f)| {
                !mine.as_ref().is_some_and(|p| {
                    p.world_items
                        .ynvs
                        .iter()
                        .any(|(c2, y)| c2 == cell && Arc::ptr_eq(y, f))
                })
            })
            .cloned()
            .collect();
        super::project_items::set_game_ynvs(&game_only);
        self.frame.ynvs = out;
    }

    fn draw_ymap_overlays(&mut self, c: &OverlayCtx, scene: &mut Scene) {
        let o = &self.opts;
        let want_cg = o.car_generators || c.mode == SelectionMode::CarGenerator;
        let want_oc = o.occluders || c.mode == SelectionMode::Occlusion;
        let want_tc = o.timecycle_mods || c.mode == SelectionMode::TimeCycleModifier;
        let want_mlo = o.mlo_rooms
            || o.mlo_portals
            || o.mlo_entity_sets
            || c.mode == SelectionMode::MloInstance;
        let want_gr = c.mode == SelectionMode::Grass;
        if !(want_cg || want_oc || want_tc || want_mlo || want_gr) {
            return;
        }
        for (_h, y) in ymaps_near(c.world, c.cam, 300.0) {
            if want_cg {
                for cg in &y.car_generators {
                    if (cg.position - c.cam).length() > 800.0 {
                        continue;
                    }
                    draw_car_gen(scene, cg);
                }
            }
            if want_oc {
                for b in &y.box_occluders {
                    let m = Mat4::from_rotation_translation(
                        Quat::from_rotation_z(b.angle()),
                        b.position(),
                    );
                    let half = b.size() * 0.5;
                    scene.add_box_lines(&Aabb::new(-half, half), &m, [90, 120, 255, 255]);
                }
                for m in &y.occlude_models {
                    scene.add_aabb_lines(&Aabb::new(m.bmin, m.bmax), [90, 160, 255, 255]);
                }
            }
            if want_tc {
                for t in &y.time_cycle_modifiers {
                    scene.add_aabb_lines(
                        &Aabb::new(t.min_extents.truncate(), t.max_extents.truncate()),
                        [200, 90, 255, 255],
                    );
                }
            }
            if want_gr {
                for gb in &y.grass_batches {
                    scene.add_aabb_lines(
                        &Aabb::new(gb.batch.aabb_min.truncate(), gb.batch.aabb_max.truncate()),
                        [90, 255, 90, 255],
                    );
                }
            }
            if want_mlo {
                for ent in &y.all_entities {
                    if ent.mlo.is_none() {
                        continue;
                    }
                    let Some(arch) = c.cache.archetype(ent.def.archetype_name) else {
                        continue;
                    };
                    let Some(mlo) = arch.mlo() else { continue };
                    let m = mlo_matrix(ent);
                    if (m.w_axis.truncate() - c.cam).length() > 600.0 {
                        continue;
                    }
                    if o.mlo_rooms || c.mode == SelectionMode::MloInstance {
                        for r in &mlo.rooms {
                            scene.add_box_lines(
                                &Aabb::new(r.bb_min, r.bb_max),
                                &m,
                                [60, 220, 255, 255],
                            );
                        }
                    }
                    if o.mlo_portals {
                        for p in &mlo.portals {
                            let n = p.corners.len();
                            for i in 0..n {
                                scene.add_line(
                                    m.transform_point3(p.corners[i]),
                                    m.transform_point3(p.corners[(i + 1) % n]),
                                    [255, 80, 255, 255],
                                );
                            }
                        }
                    }
                    if o.mlo_entity_sets {
                        for s in &mlo.entity_sets {
                            for d in &s.entities {
                                let p = m.transform_point3(d.position);
                                cross_lines(scene, p, 0.6, [255, 170, 40, 255]);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn draw_car_gen(scene: &mut Scene, cg: &cw_meta::ymap::CCarGen) {
    let hlen = cg.perpendicular_length * 0.5;
    let q = cg.orientation();
    let m = Mat4::from_rotation_translation(q, cg.position);
    scene.add_box_lines(
        &Aabb::new(Vec3::splat(-hlen), Vec3::splat(hlen)),
        &m,
        [255, 120, 40, 255],
    );
    let len = (cg.perpendicular_length * 1.5).max(5.0);
    let tip = cg.position + q * Vec3::new(len, 0.0, 0.0);
    scene.add_line(cg.position, tip, [255, 220, 40, 255]);
}

fn draw_trains(
    scene: &mut Scene,
    tracks: &[TrainTrack],
    live: &HashMap<super::selection::ItemRef, super::selection::Transform>,
) {
    use super::selection::ItemRef;
    for (ti, t) in tracks.iter().enumerate() {
        // the nodes being dragged are drawn where the mouse has them
        let pos = |ni: usize| {
            live.get(&ItemRef::TrainNode {
                track: ti,
                node: ni,
            })
            .map_or(t.nodes[ni].position, |x| x.position)
        };
        for (i, w) in t.nodes.windows(2).enumerate() {
            let (a, b) = (&w[0], &w[1]);
            let (pa, pb) = (pos(i), pos(i + 1));
            // colour the two halves by their node colours like CodeWalker's vertex colours
            let mid = (pa + pb) * 0.5;
            scene.add_line(pa, mid, a.colour());
            scene.add_line(mid, pb, b.colour());
        }
        for (i, n) in t.nodes.iter().enumerate() {
            cross_lines(
                scene,
                pos(i),
                if n.node_type == 0 { 0.8 } else { 2.0 },
                n.colour(),
            );
        }
    }
}

/// Heading (yaw) of the `offsetRotation` quaternion of an entity override point.
pub fn entity_point_heading(q: glam::Vec4) -> f32 {
    (2.0 * (q.w * q.z + q.x * q.y)).atan2(1.0 - 2.0 * (q.y * q.y + q.z * q.z))
}

fn draw_scenarios(
    scene: &mut Scene,
    r: &ScenarioRegion,
    cam: Vec3,
    live: &HashMap<super::selection::ItemRef, super::selection::Transform>,
) {
    use super::selection::ItemRef;
    // the items being dragged are drawn where the mouse has them (`live`), so the lines to and
    // from them follow as in CodeWalker, where the dragged object itself moves
    let rh = if live.is_empty() {
        0
    } else {
        super::selection::region_hash(&r.def.name)
    };
    for (i, p) in r.points.iter().enumerate() {
        let (position, direction) = match live.get(&ItemRef::ScenarioPoint {
            region: rh,
            point: i,
        }) {
            Some(t) => (t.position, t.rotation.to_euler(glam::EulerRot::ZYX).0),
            None => (p.position, p.direction),
        };
        if (position - cam).length() > 400.0 {
            continue;
        }
        let col = if p.cluster.is_some() {
            [255, 160, 60, 255]
        } else {
            [80, 255, 160, 255]
        };
        let d = Vec3::new(direction.cos(), direction.sin(), 0.0);
        scene.add_line(position, position + Vec3::Z * 1.5, col);
        scene.add_line(
            position + Vec3::Z * 0.75,
            position + Vec3::Z * 0.75 + d * 1.2,
            col,
        );
        cross_lines(scene, position, 0.25, col);
    }
    // points of entity overrides: a line to their entity, then the point like the others
    for e in &r.entity_points {
        let (pos, heading) = match live.get(&ItemRef::ScenarioEntityPoint {
            region: rh,
            entity: e.entity,
            point: e.point,
        }) {
            Some(t) => (
                t.position,
                entity_point_heading(glam::Vec4::new(
                    t.rotation.x,
                    t.rotation.y,
                    t.rotation.z,
                    t.rotation.w,
                )),
            ),
            None => (e.position, entity_point_heading(e.rotation)),
        };
        if (pos - cam).length() > 400.0 {
            continue;
        }
        let col = [255, 120, 220, 255];
        let d = Vec3::new(heading.cos(), heading.sin(), 0.0);
        scene.add_line(e.entity_position, pos, [255, 120, 220, 110]);
        scene.add_line(pos, pos + Vec3::Z * 1.5, col);
        scene.add_line(pos + Vec3::Z * 0.75, pos + Vec3::Z * 0.75 + d * 1.2, col);
        cross_lines(scene, pos, 0.25, col);
    }
    // CodeWalker moves a cluster's sphere only with the cluster node itself, not with its points
    for c in &r.clusters {
        if (c.centre - cam).length() < 400.0 {
            sphere_lines(scene, c.centre, c.radius, [255, 200, 120, 120]);
        }
    }
    let node_pos: Vec<Vec3> = r
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            live.get(&ItemRef::ScenarioNode {
                region: rh,
                node: i,
            })
            .map_or(n.position, |t| t.position)
        })
        .collect();
    for e in &r.edges {
        let (Some(&a), Some(&b)) = (node_pos.get(e.from as usize), node_pos.get(e.to as usize))
        else {
            continue;
        };
        if (a - cam).length() > 400.0 {
            continue;
        }
        scene.add_line(a, b, [255, 255, 80, 255]);
        let dir = (b - a).normalize_or_zero();
        let tip = (a + b) * 0.5 + dir;
        let side = dir.cross(Vec3::Z).normalize_or_zero() * 0.5;
        let back = tip - dir * 1.0;
        scene.add_line(tip, back + side, [255, 255, 80, 255]);
        scene.add_line(tip, back - side, [255, 255, 80, 255]);
    }
    for n in &node_pos {
        if (*n - cam).length() < 400.0 {
            cross_lines(scene, *n, 0.5, [255, 255, 255, 255]);
        }
    }
}

fn draw_popzones(scene: &mut Scene, z: &PopZones) {
    for g in z.groups.values() {
        let c = g.colour();
        for b in &g.boxes {
            let (lo, hi) = (b.min, b.max);
            // like CodeWalker: flat triangles at z = 0 plus the box outline
            let (v1, v2, v3, v4) = (
                Vec3::new(lo.x, lo.y, 0.0),
                Vec3::new(hi.x, lo.y, 0.0),
                Vec3::new(lo.x, hi.y, 0.0),
                Vec3::new(hi.x, hi.y, 0.0),
            );
            scene.add_triangle(v1, v2, v3, c);
            scene.add_triangle(v3, v2, v4, c);
        }
    }
}

// ------------------------------------------------------------------------- water, audio, maps

const WATER_COL: [u8; 4] = [70, 130, 255, 255];
const CALM_COL: [u8; 4] = [90, 255, 170, 255];
const WAVE_COL: [u8; 4] = [255, 200, 80, 255];

fn rect_lines(scene: &mut Scene, min: [f32; 2], max: [f32; 2], z: f32, col: [u8; 4]) {
    let p = [
        Vec3::new(min[0], min[1], z),
        Vec3::new(max[0], min[1], z),
        Vec3::new(max[0], max[1], z),
        Vec3::new(min[0], max[1], z),
    ];
    for i in 0..4 {
        scene.add_line(p[i], p[(i + 1) % 4], col);
    }
}

fn draw_water(scene: &mut Scene, w: &Water, cam: Vec3, quads: bool, calming: bool, waves: bool) {
    let near =
        |b: &cw_world::water::QuadBounds| (b.bs_center() - cam).length() < 3000.0 + b.bs_radius();
    if quads {
        for q in w.water_quads.iter().filter(|q| near(&q.bounds)) {
            let b = &q.bounds;
            rect_lines(
                scene,
                [b.min_x, b.min_y],
                [b.max_x, b.max_y],
                b.z,
                WATER_COL,
            );
            let c = [70, 130, 255, 50];
            let p = [
                Vec3::new(b.min_x, b.min_y, b.z),
                Vec3::new(b.max_x, b.min_y, b.z),
                Vec3::new(b.min_x, b.max_y, b.z),
                Vec3::new(b.max_x, b.max_y, b.z),
            ];
            for v in [p[0], p[2], p[1], p[1], p[2], p[3]] {
                scene.triangles.push(LineVertex::new(v, c));
            }
        }
    }
    if calming {
        for q in w.calming_quads.iter().filter(|q| near(&q.bounds)) {
            let b = &q.bounds;
            rect_lines(scene, [b.min_x, b.min_y], [b.max_x, b.max_y], b.z, CALM_COL);
        }
    }
    if waves {
        for q in w.wave_quads.iter().filter(|q| near(&q.bounds)) {
            let b = &q.bounds;
            rect_lines(scene, [b.min_x, b.min_y], [b.max_x, b.max_y], b.z, WAVE_COL);
            let c = q.bounds.bs_center();
            let d = Vec3::new(q.x_direction, q.y_direction, 0.0).normalize_or_zero();
            scene.add_line(c, c + d * 10.0, WAVE_COL);
        }
    }
}

fn draw_audio(scene: &mut Scene, a: &[&super::audio::AudioPlacement], cam: Vec3, outer: bool) {
    use super::audio::{AudioKind, ZoneShape};
    for p in a.iter().copied() {
        if (p.position - cam).length() > 700.0 + p.outer_radius.min(500.0) {
            continue;
        }
        let col = match p.kind {
            AudioKind::AmbientZone => [255, 210, 60, 255],
            AudioKind::AmbientRule => [80, 230, 255, 255],
            AudioKind::StaticEmitter => [255, 100, 220, 255],
        };
        match p.shape {
            ZoneShape::Box | ZoneShape::Line => {
                scene.add_box_lines(
                    &Aabb::new(p.inner_min, p.inner_max),
                    &Mat4::from_rotation_translation(p.inner_ori, p.inner_pos),
                    col,
                );
                if outer {
                    scene.add_box_lines(
                        &Aabb::new(p.outer_min, p.outer_max),
                        &Mat4::from_rotation_translation(p.outer_ori, p.outer_pos),
                        [col[0] / 2, col[1] / 2, col[2] / 2, 255],
                    );
                }
            }
            ZoneShape::Sphere => {
                if p.inner_pos == Vec3::ZERO && p.outer_pos == Vec3::ZERO {
                    continue;
                }
                sphere_lines(scene, p.inner_pos, p.inner_radius.max(0.25), col);
                if outer && p.outer_radius > 0.0 {
                    sphere_lines(
                        scene,
                        p.outer_pos,
                        p.outer_radius,
                        [col[0] / 2, col[1] / 2, col[2] / 2, 255],
                    );
                }
            }
        }
    }
}

impl Overlays {
    /// Water quads, audio zones, heightmap, watermap, LOD lights and archetype extensions.
    fn update_extra(&mut self, c: &OverlayCtx, scene: &mut Scene) {
        let o = self.opts.clone();
        let mode = c.mode;
        let rpf = c.cache.rpf().clone();
        let dlc = c.cache.options().enable_dlc;
        self.frame.arch_exts = Some(self.arch_exts.clone());

        let (qw, qc, qv) = (
            o.water_quads || mode == SelectionMode::WaterQuad,
            mode == SelectionMode::CalmingQuad,
            mode == SelectionMode::WaveQuad,
        );
        if qw || qc || qv {
            let r = rpf.clone();
            if let Some(w) = self.water.get(move || Water::load(&r, dlc)) {
                draw_water(scene, &w, c.cam, qw, qc, qv);
                self.frame.water = Some(w);
            }
        }
        if o.audio_zones || mode == SelectionMode::Audio {
            let r = rpf.clone();
            if let Some(a) = self.audio.get(move || AudioZones::load(&r, dlc)) {
                self.frame.audio = Some(a);
                let placements: Vec<&super::audio::AudioPlacement> =
                    self.frame.audio_placements().collect();
                draw_audio(scene, &placements, c.cam, o.audio_outer);
            }
        }
        if o.heightmap || mode == SelectionMode::Heightmap {
            let r = rpf.clone();
            if let Some(h) = self.heightmaps.get(move || Heightmaps::load(&r, dlc)) {
                if o.heightmap || mode == SelectionMode::Heightmap {
                    self.draw_heightmaps(&h, c.cam, scene);
                }
                self.frame.heightmaps = Some(h);
            }
        }
        if o.watermap || mode == SelectionMode::Watermap {
            let r = rpf.clone();
            if let Some(w) = self.watermaps.get(move || Watermaps::load(&r)) {
                scene.triangles.extend_from_slice(&w.tris);
                self.frame.watermaps = Some(w);
            }
        }
        if mode == SelectionMode::LodLights {
            let all = c.world.loaded_ymaps();
            let by_hash: HashMap<u32, &Arc<YmapFile>> = all.iter().map(|(h, y)| (*h, y)).collect();
            for (h, y) in &all {
                if y.lod_light_directions.is_empty() {
                    continue;
                }
                if let Some(p) = by_hash.get(&y.cmap_data.parent) {
                    self.frame.lod_lights.push((*h, y.clone(), (*p).clone()));
                }
            }
            let mut n = 0;
            for (_, _, p) in &self.frame.lod_lights {
                for (i, pos) in p.distant_lod_light_positions.iter().enumerate() {
                    if (*pos - c.cam).length() > 300.0 {
                        continue;
                    }
                    let (col, _) = cw_world::lodlights::unpack_colour(
                        p.distant_lod_light_rgbi
                            .get(i)
                            .copied()
                            .unwrap_or(0xFFFF_FFFF),
                    );
                    let col = [
                        (col[0] * 255.0) as u8,
                        (col[1] * 255.0) as u8,
                        (col[2] * 255.0) as u8,
                        255,
                    ];
                    cross_lines(scene, *pos, 0.4, col);
                    n += 1;
                    if n > 4000 {
                        break;
                    }
                }
            }
        }
    }

    fn draw_heightmaps(&mut self, h: &Heightmaps, cam: Vec3, scene: &mut Scene) {
        use super::maps::{CHUNK, cell_size, chunk_counts, stride_for};
        let mut budget: usize = 700_000;
        for (fi, (_, f)) in h.files.iter().enumerate() {
            let cs = cell_size(f);
            let (nx, ny) = chunk_counts(f);
            let span = Vec3::new(cs.x * CHUNK as f32, cs.y * CHUNK as f32, 0.0);
            let mut chunks: Vec<(f32, usize, usize)> = Vec::new();
            for cy in 0..ny {
                for cx in 0..nx {
                    let centre = Vec3::new(
                        f.bb_min.x + (cx as f32 + 0.5) * span.x,
                        f.bb_min.y + (cy as f32 + 0.5) * span.y,
                        cam.z,
                    );
                    let d = (centre - cam).length();
                    if d < 2500.0 + span.x {
                        chunks.push((d, cx, cy));
                    }
                }
            }
            chunks.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (d, cx, cy) in chunks {
                let stride = stride_for(f, d);
                let g = self.height_chunks.get(fi, f, cx, cy, stride);
                if g.len() > budget {
                    return;
                }
                budget -= g.len();
                scene.triangles.extend_from_slice(&g);
            }
        }
    }
}

/// Name of a hash for display.
#[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
pub fn hash_name(h: u32) -> String {
    if h == 0 {
        "-".into()
    } else {
        JenkIndex::global().name_or_hex(h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::selection::{ItemRef, Transform, region_hash};
    use cw_world::scenarios::{ScenarioChainEdge, ScenarioChainNode, ScenarioRegionDef};

    fn region() -> ScenarioRegion {
        let node = |x: f32| ScenarioChainNode {
            position: Vec3::new(x, 0.0, 0.0),
            ..Default::default()
        };
        ScenarioRegion {
            def: ScenarioRegionDef {
                name: "platform:/levels/gta5/scenario/ALTA".into(),
                ..Default::default()
            },
            nodes: vec![node(0.0), node(10.0)],
            edges: vec![ScenarioChainEdge {
                from: 0,
                to: 1,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn has_point(scene: &Scene, p: Vec3) -> bool {
        scene
            .lines
            .iter()
            .any(|v| Vec3::from(v.position).distance(p) < 1e-4)
    }

    /// The chaining edges of a scenario region follow a node that is being dragged: the lines are
    /// drawn to the live position, not to the position of the file (CodeWalker moves the node
    /// itself, so the edge goes with it).
    #[test]
    fn scenario_edges_follow_a_node_that_is_dragged() {
        let r = region();
        let mut live = HashMap::new();
        let mut scene = Scene::default();
        draw_scenarios(&mut scene, &r, Vec3::ZERO, &live);
        assert!(has_point(&scene, Vec3::new(10.0, 0.0, 0.0)));

        let moved = Vec3::new(10.0, 25.0, 3.0);
        live.insert(
            ItemRef::ScenarioNode {
                region: region_hash(&r.def.name),
                node: 1,
            },
            Transform {
                position: moved,
                ..Transform::IDENTITY
            },
        );
        let mut scene = Scene::default();
        draw_scenarios(&mut scene, &r, Vec3::ZERO, &live);
        assert!(has_point(&scene, moved), "the edge ends at the live node");
        assert!(
            !has_point(&scene, Vec3::new(10.0, 0.0, 0.0)),
            "nothing is drawn at the old position"
        );
        // the other end stays
        assert!(has_point(&scene, Vec3::ZERO));
    }

    /// Live positions of points and entity override points are used for their markers.
    #[test]
    fn scenario_points_are_drawn_at_their_live_position() {
        let mut r = region();
        r.points.push(cw_world::scenarios::ScenarioPoint {
            position: Vec3::new(1.0, 1.0, 1.0),
            ..Default::default()
        });
        r.entity_points
            .push(cw_world::scenarios::ScenarioEntityPoint {
                entity: 0,
                point: 0,
                entity_position: Vec3::new(50.0, 0.0, 0.0),
                position: Vec3::new(51.0, 0.0, 0.0),
                rotation: glam::Vec4::new(0.0, 0.0, 0.0, 1.0),
            });
        let rh = region_hash(&r.def.name);
        let at = |p: Vec3| Transform {
            position: p,
            ..Transform::IDENTITY
        };
        let live: HashMap<_, _> = [
            (
                ItemRef::ScenarioPoint {
                    region: rh,
                    point: 0,
                },
                at(Vec3::new(7.0, 8.0, 9.0)),
            ),
            (
                ItemRef::ScenarioEntityPoint {
                    region: rh,
                    entity: 0,
                    point: 0,
                },
                at(Vec3::new(60.0, 1.0, 2.0)),
            ),
        ]
        .into_iter()
        .collect();
        let mut scene = Scene::default();
        draw_scenarios(&mut scene, &r, Vec3::ZERO, &live);
        assert!(has_point(&scene, Vec3::new(7.0, 8.0, 9.0)));
        assert!(!has_point(&scene, Vec3::new(1.0, 1.0, 1.0)));
        assert!(has_point(&scene, Vec3::new(60.0, 1.0, 2.0)));
        // the line to the entity goes to the live point
        assert!(has_point(&scene, Vec3::new(50.0, 0.0, 0.0)));
        assert!(!has_point(&scene, Vec3::new(51.0, 0.0, 0.0)));
    }
}
