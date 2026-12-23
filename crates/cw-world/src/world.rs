//! The streamed world (`Space.cs` + the entity part of `Renderer.cs`): loads the ymaps around the
//! camera and selects the visible entities with CodeWalker's LOD rules.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_core::glam::{Mat4, Quat, Vec3, Vec4};
use cw_formats::cachedat::BoundsStoreItem;
use cw_formats::{YndFile, YnvFile};
use cw_meta::YmapFile;

use crate::archetype::Archetype;
use crate::cache::GameFileCache;
use crate::index::GameIndex;
use crate::lod::{LodInput, LodLevel, LodSelectParams, LodTree};
use crate::space::{MapDataStore, NavGrid, NodeGrid};
use crate::types::{DrawableRef, LoadState};

mod diag;
mod views;
pub use diag::LodReport;
pub use views::{ViewOverride, YmapViewSpec};

/// Parameters of [`World::visible_entities`].
#[derive(Clone, Debug)]
pub struct VisibilityOptions {
    /// `LodDistMult`: scales all LOD distances.
    pub lod_dist_mult: f32,
    /// Show entities of the HD levels (`Hd`, `OrphanHd`).
    pub show_hd: bool,
    /// Show entities of the `Lod` level.
    pub show_lod: bool,
    /// Show entities of the SLOD levels.
    pub show_slod: bool,
    /// Game hour (0.0 - 24.0) for time archetypes and ymap hour masks.
    pub hour: f32,
    /// Add the entities inside MLO interiors.
    pub show_interiors: bool,
    /// Show time archetypes at all.
    pub show_timed: bool,
    /// Show time archetypes regardless of the hour.
    pub always_show_timed: bool,
    /// Show shadow / reflection proxy entities.
    pub show_proxies: bool,
    /// Show scripted ymaps.
    pub show_scripted_ymaps: bool,
    /// `MaxLOD`: do not show levels above it (`None` = no limit).
    pub max_lod: Option<LodLevel>,
    /// Also show a parent while its children's drawables are still loading.
    pub wait_for_children: bool,
    /// Resolve drawables (starts loading them). When false `drawable` stays `None`.
    pub resolve_drawables: bool,
    /// Frustum planes (inside = `dot(n, p) + d >= 0`) for culling; `None` disables culling.
    pub frustum: Option<[Vec4; 6]>,
    /// "Filter ymaps by time of day" (`worldymaptimefilter`): apply the manifest hour masks.
    pub ymap_time_filter: bool,
    /// Weather type hash for "Filter ymaps by weather" (`worldymapweatherfilter`); 0 = no filter.
    pub ymap_weather: u32,
}

impl Default for VisibilityOptions {
    fn default() -> Self {
        Self {
            lod_dist_mult: 1.0,
            show_hd: true,
            show_lod: true,
            show_slod: true,
            hour: 12.0,
            show_interiors: true,
            show_timed: true,
            always_show_timed: false,
            show_proxies: false,
            show_scripted_ymaps: true,
            max_lod: None,
            wait_for_children: true,
            resolve_drawables: true,
            frustum: None,
            ymap_time_filter: true,
            ymap_weather: 0,
        }
    }
}

/// An entity selected for drawing.
#[derive(Clone, Debug)]
pub struct VisibleEntity {
    /// Archetype (model) hash.
    pub archetype_hash: u32,
    /// The archetype.
    pub archetype: Arc<Archetype>,
    /// Local to world matrix.
    pub world_matrix: Mat4,
    /// LOD level of the entity.
    pub lod_level: LodLevel,
    /// The drawable when it is loaded.
    pub drawable: Option<DrawableRef>,
    /// The drawable is still loading.
    pub drawable_pending: bool,
    /// Name hash of the ymap holding the entity.
    pub ymap_hash: u32,
    /// Index into [`YmapFile::all_entities`] of that ymap (the MLO instance for interior entities).
    pub entity_index: usize,
    /// For entities inside an interior: index of the entity in the MLO archetype's entity list
    /// (entity set entities follow after the plain ones).
    pub interior_index: Option<usize>,
    /// Distance of the entity position to the camera.
    pub distance: f32,
    /// World space bounding sphere centre.
    pub bs_center: Vec3,
    /// World space bounding sphere radius.
    pub bs_radius: f32,
}

/// A navmesh grid cell `(x, y)` with its file state.
pub type NavCell = ((i32, i32), LoadState<Arc<YnvFile>>);

struct Slot {
    hash: u32,
    file: Arc<YmapFile>,
}

/// A LOD tree being built on a worker thread for a new ymap set.
struct TreeBuild {
    slots: Vec<Slot>,
    result: crossbeam_channel::Receiver<LodTree>,
}

fn same_slots(found: &[(u32, Arc<YmapFile>)], slots: &[Slot]) -> bool {
    found.len() == slots.len()
        && found
            .iter()
            .zip(slots)
            .all(|((h, f), s)| *h == s.hash && Arc::ptr_eq(f, &s.file))
}

fn build_tree(slots: &[Slot], idx: &GameIndex) -> LodTree {
    let inputs: Vec<LodInput<'_>> = slots
        .iter()
        .map(|s| LodInput {
            hash: s.hash,
            file: &s.file,
            parent_hash: s.file.cmap_data.parent,
        })
        .collect();
    LodTree::build(&inputs, &|h| idx.archetype(h).cloned())
}

/// The streamed world around the camera. All queries are non blocking: missing data is requested
/// from the [`GameFileCache`] and shows up in later calls.
pub struct World {
    cache: Arc<GameFileCache>,
    index: Arc<GameIndex>,
    store: MapDataStore,
    bounds_items: Vec<BoundsStoreItem>,
    slots: Vec<Slot>,
    tree: LodTree,
    /// Build the LOD tree of a changed ymap set on a worker thread (the old set stays in use
    /// until it is done) instead of in [`World::update`].
    background_build: bool,
    building: Option<TreeBuild>,
    groups: GroupMap,
    view: Option<ViewOverride>,
    view_children: Option<views::ChildMap>,
    lights: LightOverrides,
}

/// Moved LOD lights (see [`World::set_light_moves`]).
#[derive(Default)]
struct LightOverrides {
    /// Positions of the distant lights of a project ymap, by ymap name hash.
    project: HashMap<u32, Arc<Vec<Vec3>>>,
    /// Moves made in the world: `(lodlights ymap hash, light index)` to position.
    moves: HashMap<(u32, usize), Vec3>,
    /// Patched copies of the distant lights ymaps, by ymap name hash.
    patched: HashMap<u32, Patched>,
    /// Changes with every rebuild, see [`World::loaded_ymaps`].
    rev: u32,
}

/// A distant lights ymap with other light positions.
struct Patched {
    source: Arc<YmapFile>,
    file: Arc<YmapFile>,
}

/// Copies of the distant lights ymaps among `ymaps` with the positions of the project (whole
/// position lists, used when they have as many lights as the ymap) and the moved lights
/// (`YmapLODLight.SetPosition`: the position lives in the parent of the lights ymap).
pub fn patch_light_positions(
    ymaps: &[(u32, Arc<YmapFile>)],
    project: &HashMap<u32, Arc<Vec<Vec3>>>,
    moves: &HashMap<(u32, usize), Vec3>,
) -> HashMap<u32, Arc<YmapFile>> {
    let find = |h: u32| ymaps.iter().find(|(x, _)| *x == h).map(|(_, f)| f);
    let mut out: HashMap<u32, YmapFile> = HashMap::new();
    for (h, pos) in project {
        if let Some(f) = find(*h)
            && f.distant_lod_light_positions.len() == pos.len()
            && f.distant_lod_light_positions != **pos
        {
            let mut c = (**f).clone();
            c.distant_lod_light_positions = (**pos).clone();
            out.insert(*h, c);
        }
    }
    for ((child, index), v) in moves {
        let Some(parent) = find(*child).map(|c| c.cmap_data.parent) else {
            continue;
        };
        let Some(f) = find(parent) else { continue };
        if *index >= f.distant_lod_light_positions.len() {
            continue;
        }
        let current = out
            .get(&parent)
            .map_or(f.distant_lod_light_positions[*index], |c| {
                c.distant_lod_light_positions[*index]
            });
        if current != *v {
            let c = out.entry(parent).or_insert_with(|| (**f).clone());
            c.distant_lod_light_positions[*index] = *v;
        }
    }
    out.into_iter().map(|(h, f)| (h, Arc::new(f))).collect()
}

/// `Space.IsYmapAvailable`: the hour mask and weather list of the manifest map data groups of a
/// ymap. `hour` is `None` when the time filter is off, `weather` 0 when the weather filter is off.
/// A ymap that appears in several groups with weather lists is available when any list holds the
/// weather.
pub fn groups_allow<'a>(
    groups: impl Iterator<Item = &'a crate::manifest::YmfMapDataGroup>,
    hash: u32,
    hour: Option<u32>,
    weather: u32,
) -> bool {
    let mut has_weather_list = false;
    let mut weather_ok = false;
    for g in groups {
        if g.name != hash {
            continue;
        }
        if let Some(h) = hour
            && h < 24
            && g.hours_on_off != 0
            && (g.hours_on_off >> h) & 1 == 0
        {
            return false;
        }
        if weather != 0 && !g.weather_types.is_empty() {
            has_weather_list = true;
            weather_ok |= g.weather_types.contains(&weather);
        }
    }
    !has_weather_list || weather_ok
}

/// The manifest map data groups by name (for [`World::ymap_available`]).
type GroupMap = HashMap<u32, Vec<crate::manifest::YmfMapDataGroup>>;

fn group_map(idx: &GameIndex) -> GroupMap {
    let mut m: GroupMap = HashMap::new();
    for g in idx.manifests.iter().flat_map(|m| m.map_data_groups.iter()) {
        m.entry(g.name).or_default().push(g.clone());
    }
    m
}

const PROXY_ENTITY_FLAGS: [u32; 6] = [
    135_790_592,
    135_790_593,
    672_661_504,
    536_870_912,
    35_127_296,
    39_321_602,
];

fn final_render_ok(arch: &Archetype, entity_flags: u32, o: &VisibilityOptions) -> bool {
    if arch.is_time() && !(o.show_timed && (o.always_show_timed || arch.is_active_at(o.hour))) {
        return false;
    }
    if !o.show_proxies && (arch.flags() & 2048 != 0 || PROXY_ENTITY_FLAGS.contains(&entity_flags)) {
        return false;
    }
    true
}

fn level_shown(l: LodLevel, o: &VisibilityOptions) -> bool {
    match l {
        LodLevel::Hd | LodLevel::OrphanHd => o.show_hd,
        LodLevel::Lod => o.show_lod,
        _ => o.show_slod,
    }
}

impl World {
    /// Create the world for a cache.
    pub fn new(cache: Arc<GameFileCache>) -> Self {
        let mut w = Self {
            index: cache.index(),
            cache,
            store: MapDataStore::default(),
            bounds_items: Vec::new(),
            slots: Vec::new(),
            tree: LodTree::default(),
            background_build: false,
            building: None,
            groups: GroupMap::new(),
            view: None,
            view_children: None,
            lights: LightOverrides::default(),
        };
        w.reset_index();
        w
    }

    fn reset_index(&mut self) {
        let idx = self.index.clone();
        let mut nodes: Vec<_> = idx.ymap_hierarchy.values().cloned().collect();
        nodes.extend(idx.uncached_nodes.iter().cloned());
        nodes.sort_by_key(|n| n.name.0);
        self.store = MapDataStore::new(nodes);
        self.bounds_items = idx
            .cache_files
            .iter()
            .flat_map(|c| c.all_bounds_store_items.iter().cloned())
            .collect();
        self.slots.clear();
        self.tree = LodTree::default();
        self.building = None;
        self.groups = group_map(&idx);
    }

    /// `Space.IsYmapAvailable` (hour mask and weather list of the manifest map data groups).
    fn ymap_available(&self, hash: u32, o: &VisibilityOptions) -> bool {
        let hour = o.ymap_time_filter.then(|| o.hour.max(0.0) as u32 % 24);
        let groups = self.groups.get(&hash).map(|v| v.as_slice()).unwrap_or(&[]);
        groups_allow(groups.iter(), hash, hour, o.ymap_weather)
    }

    /// Build the LOD tree of a changed ymap set on a worker thread (for interactive use: the
    /// camera keeps flying while ~30k entities are linked). Off by default: then
    /// [`World::update`] builds it at once.
    pub fn set_background_build(&mut self, on: bool) {
        self.background_build = on;
    }

    /// A LOD tree is being built on a worker thread.
    pub fn is_building(&self) -> bool {
        self.building.is_some()
    }

    /// The cache used by this world.
    pub fn cache(&self) -> &Arc<GameFileCache> {
        &self.cache
    }

    /// The map data store (all ymap nodes).
    pub fn map_store(&self) -> &MapDataStore {
        &self.store
    }

    /// Ymaps currently part of the world: name hash and file. The distant lights ymaps of moved
    /// LOD lights come with their new positions ([`Self::set_light_moves`]); while there are
    /// any, one empty ymap with a changing name hash is listed as well, so that a consumer that
    /// rebuilds from the set of ymaps (the light sprites) notices every change.
    pub fn loaded_ymaps(&self) -> Vec<(u32, Arc<YmapFile>)> {
        let mut v: Vec<(u32, Arc<YmapFile>)> = self
            .slots
            .iter()
            .map(|s| {
                let file = match self.lights.patched.get(&s.hash) {
                    Some(p) if Arc::ptr_eq(&p.source, &s.file) => p.file.clone(),
                    _ => s.file.clone(),
                };
                (s.hash, file)
            })
            .collect();
        if !self.lights.patched.is_empty() {
            v.push((
                0x4C4F_4400u32.wrapping_add(self.lights.rev),
                Arc::new(YmapFile::default()),
            ));
        }
        v
    }

    /// Move LOD lights: `project` has the distant light positions of the project's ymaps (by
    /// ymap name hash), `moves` the lights moved in the world (`(lodlights ymap hash, light
    /// index)` to position). [`Self::loaded_ymaps`] then returns the distant lights ymaps with
    /// these positions, which moves the light sprites and the LOD light overlay without a reload.
    /// Cheap to call every frame; nothing happens when the input did not change.
    pub fn set_light_moves(
        &mut self,
        project: HashMap<u32, Arc<Vec<Vec3>>>,
        moves: HashMap<(u32, usize), Vec3>,
    ) {
        let same_project = project.len() == self.lights.project.len()
            && project.iter().all(|(h, a)| {
                self.lights
                    .project
                    .get(h)
                    .is_some_and(|b| Arc::ptr_eq(a, b) || **a == **b)
            });
        if same_project && moves == self.lights.moves {
            return;
        }
        self.lights.project = project;
        self.lights.moves = moves;
        self.rebuild_light_patches();
    }

    fn rebuild_light_patches(&mut self) {
        if self.lights.project.is_empty() && self.lights.moves.is_empty() {
            self.lights.patched.clear();
            return;
        }
        let ymaps: Vec<(u32, Arc<YmapFile>)> = self
            .slots
            .iter()
            .map(|s| (s.hash, s.file.clone()))
            .collect();
        let out = patch_light_positions(&ymaps, &self.lights.project, &self.lights.moves);
        let changed = out.len() != self.lights.patched.len()
            || out.iter().any(|(h, f)| {
                self.lights.patched.get(h).is_none_or(|p| {
                    p.file.distant_lod_light_positions != f.distant_lod_light_positions
                })
            });
        self.lights.patched = out
            .into_iter()
            .filter_map(|(h, file)| {
                let source = ymaps.iter().find(|(x, _)| *x == h)?.1.clone();
                Some((h, Patched { source, file }))
            })
            .collect();
        if changed {
            self.lights.rev = self.lights.rev.wrapping_add(1);
        }
    }

    /// The LOD arena of the loaded ymaps.
    pub fn lod_tree(&self) -> &LodTree {
        &self.tree
    }

    /// Request and collect the ymaps whose streaming extents contain the camera (and their parent
    /// ymaps), like `Space.GetVisibleYmaps`. Call every frame; loading happens in the background.
    pub fn update(&mut self, camera_pos: Vec3) {
        let cur = self.cache.index();
        if !Arc::ptr_eq(&cur, &self.index) {
            self.index = cur;
            self.reset_index();
        }
        if self.view.is_some() {
            self.update_view();
            return;
        }
        let mut found: Vec<(u32, Arc<YmapFile>)> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        for node in self.store.at_point(camera_pos) {
            let mut h = node.name.0;
            for _ in 0..8 {
                if !seen.insert(h) {
                    break;
                }
                match self.cache.request_ymap(h) {
                    LoadState::Loaded(f) => {
                        let parent = f.cmap_data.parent;
                        found.push((h, f));
                        if parent == 0 {
                            break;
                        }
                        h = parent;
                    }
                    _ => break,
                }
            }
        }
        // ymaps are only used once their parent is available
        let hashes: HashSet<u32> = found.iter().map(|(h, _)| *h).collect();
        found.retain(|(_, f)| f.cmap_data.parent == 0 || hashes.contains(&f.cmap_data.parent));
        found.sort_by_key(|(h, _)| *h);

        // a finished background build replaces the current set
        if let Some(b) = &self.building {
            match b.result.try_recv() {
                Ok(tree) => {
                    let b = self.building.take().expect("build");
                    self.slots = b.slots;
                    self.rebuild_light_patches();
                    // freeing ~30k nodes takes a while too
                    let old = std::mem::replace(&mut self.tree, tree);
                    std::thread::spawn(move || drop(old));
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
                Err(crossbeam_channel::TryRecvError::Disconnected) => self.building = None,
            }
        }
        if same_slots(&found, &self.slots) {
            // back to the current set: a running build is out of date
            self.building = None;
            return;
        }
        let slots: Vec<Slot> = found
            .into_iter()
            .map(|(hash, file)| Slot { hash, file })
            .collect();
        if !self.background_build || self.slots.is_empty() {
            self.building = None;
            self.tree = build_tree(&slots, &self.index);
            self.slots = slots;
            self.rebuild_light_patches();
            return;
        }
        // one build at a time: a newer set waits until the running one is done
        if self.building.is_some() {
            return;
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        let idx = self.index.clone();
        let files: Vec<Slot> = slots
            .iter()
            .map(|s| Slot {
                hash: s.hash,
                file: s.file.clone(),
            })
            .collect();
        std::thread::spawn(move || {
            let _ = tx.send(build_tree(&files, &idx));
        });
        self.building = Some(TreeBuild { slots, result: rx });
    }

    /// Select the entities to draw for the camera position (`RenderLodManager` plus the final
    /// render checks and MLO interiors).
    pub fn visible_entities(
        &self,
        camera_pos: Vec3,
        opts: &VisibilityOptions,
    ) -> Vec<VisibleEntity> {
        self.visible_entities_with(camera_pos, opts, &|_| true)
    }

    /// [`Self::visible_entities`] for a renderer that needs more than the parsed drawable before
    /// it can draw an entity (CodeWalker's `GetArchetypeRenderable` returns a renderable only once
    /// its model and textures are loaded). `ready(e)` tells whether a selected entity with a
    /// loaded drawable can be drawn now. With "wait for children" a LOD parent is also selected
    /// while any of its selected children is still loading or not ready (`RequiredParents` in
    /// `Renderer.RenderWorld`), so nothing disappears while the HD models are being prepared.
    /// Children without a drawable (missing or failed) never hold the parent back.
    pub fn visible_entities_with(
        &self,
        camera_pos: Vec3,
        opts: &VisibilityOptions,
        ready: &dyn Fn(&VisibleEntity) -> bool,
    ) -> Vec<VisibleEntity> {
        if self.view.is_some() {
            return self.visible_view(camera_pos, opts);
        }
        let avail: Vec<bool> = self
            .slots
            .iter()
            .map(|s| {
                (opts.show_scripted_ymaps || !s.file.is_scripted())
                    && self.ymap_available(s.hash, opts)
            })
            .collect();
        let params = LodSelectParams {
            camera: camera_pos,
            lod_dist_mult: opts.lod_dist_mult,
            max_lod: opts.max_lod,
            frustum: opts.frustum,
        };
        let leaves = self.tree.select_leaves(&params, &avail);
        let mut drawables: HashMap<u32, LoadState<DrawableRef>> = HashMap::new();
        let leaf_set: HashSet<usize> = leaves.iter().copied().collect();

        // the entries of every leaf (an MLO instance adds its interior entities)
        let per_leaf: Vec<(usize, Vec<VisibleEntity>)> = leaves
            .iter()
            .map(|&n| {
                let mut v = Vec::new();
                self.emit(n, camera_pos, opts, &mut drawables, &mut v);
                (n, v)
            })
            .collect();
        // parents to draw while their children load
        let mut waiting: HashSet<usize> = HashSet::new();
        if opts.wait_for_children {
            let mut checked: HashSet<usize> = HashSet::new();
            for (n, v) in &per_leaf {
                let Some(p) = self.tree.nodes[*n].parent else {
                    continue;
                };
                if leaf_set.contains(&p) || waiting.contains(&p) {
                    continue;
                }
                let not_ready = v
                    .iter()
                    .any(|e| e.interior_index.is_none() && e.drawable.is_some() && !ready(e));
                if not_ready
                    || (checked.insert(p) && self.children_loading(p, &avail, opts, &mut drawables))
                {
                    waiting.insert(p);
                }
            }
        }
        let mut out = Vec::with_capacity(per_leaf.len() + waiting.len());
        let mut emitted: HashSet<usize> = HashSet::new();
        for (n, v) in per_leaf {
            if let Some(p) = self.tree.nodes[n].parent
                && waiting.contains(&p)
                && emitted.insert(p)
            {
                self.emit(p, camera_pos, opts, &mut drawables, &mut out);
            }
            if emitted.insert(n) {
                out.extend(v);
            }
        }
        out
    }

    fn drawable_of(
        &self,
        n: usize,
        opts: &VisibilityOptions,
        cache: &mut HashMap<u32, LoadState<DrawableRef>>,
    ) -> LoadState<DrawableRef> {
        if !opts.resolve_drawables {
            return LoadState::Missing;
        }
        // the state depends on the archetype only: one lookup per archetype and call
        let Some(a) = &self.tree.nodes[n].archetype else {
            return LoadState::Missing;
        };
        if let Some(s) = cache.get(&a.hash) {
            return s.clone();
        }
        let s = self.cache.try_get_drawable(a);
        cache.insert(a.hash, s.clone());
        s
    }

    /// True when some child of `p` is shown by the settings but its drawable is still loading.
    fn children_loading(
        &self,
        p: usize,
        avail: &[bool],
        opts: &VisibilityOptions,
        cache: &mut HashMap<u32, LoadState<DrawableRef>>,
    ) -> bool {
        if self.tree.nodes[p].archetype.is_none() {
            return false;
        }
        for &c in &self.tree.nodes[p].children {
            let cn = &self.tree.nodes[c];
            if !avail.get(cn.ymap_slot).copied().unwrap_or(true) || cn.archetype.is_none() {
                continue;
            }
            if self.drawable_of(c, opts, cache).is_pending() {
                return true;
            }
        }
        false
    }

    fn emit(
        &self,
        n: usize,
        cam: Vec3,
        opts: &VisibilityOptions,
        drawables: &mut HashMap<u32, LoadState<DrawableRef>>,
        out: &mut Vec<VisibleEntity>,
    ) {
        let node = &self.tree.nodes[n];
        let Some(arch) = node.archetype.clone() else {
            return;
        };
        let level = LodLevel::from_i32(node.lod_level);
        let slot = &self.slots[node.ymap_slot];
        if node.is_mlo && opts.show_interiors {
            self.emit_interior(n, cam, opts, drawables, out);
        }
        if !level_shown(level, opts) || !final_render_ok(&arch, node.flags, opts) {
            return;
        }
        if node.is_mlo {
            return;
        }
        let state = self.drawable_of(n, opts, drawables);
        let pending = state.is_pending();
        out.push(VisibleEntity {
            archetype_hash: arch.hash,
            archetype: arch,
            world_matrix: node.matrix,
            lod_level: level,
            drawable: state.loaded(),
            drawable_pending: pending,
            ymap_hash: slot.hash,
            entity_index: node.entity_index,
            interior_index: None,
            distance: (node.position - cam).length(),
            bs_center: node.bs_center,
            bs_radius: node.bs_radius,
        });
    }

    fn emit_interior(
        &self,
        n: usize,
        cam: Vec3,
        opts: &VisibilityOptions,
        _drawables: &mut HashMap<u32, LoadState<DrawableRef>>,
        out: &mut Vec<VisibleEntity>,
    ) {
        let node = &self.tree.nodes[n];
        let Some(arch) = &node.archetype else {
            return;
        };
        // the project's ytyp wins, so its edits of the interior show
        let project_arch = self.cache.project_archetype(arch.hash);
        let arch = project_arch.as_ref().unwrap_or(arch);
        let Some(mlo) = arch.mlo() else {
            return;
        };
        let slot = &self.slots[node.ymap_slot];
        let Some(inst) = slot.file.all_entities.get(node.entity_index) else {
            return;
        };
        let r = inst.def.rotation;
        let mlo_q = Quat::from_xyzw(r.x, r.y, r.z, r.w);
        for c in interior_entities(
            &self.cache,
            mlo,
            node.position,
            mlo_q,
            &node.default_entity_sets,
        ) {
            if !final_render_ok(&c.archetype, c.flags, opts) || !level_shown(c.lod_level, opts) {
                continue;
            }
            let state = if opts.resolve_drawables {
                self.cache.try_get_drawable(&c.archetype)
            } else {
                LoadState::Missing
            };
            let pending = state.is_pending();
            out.push(VisibleEntity {
                archetype_hash: c.archetype.hash,
                bs_center: c.bs_center,
                bs_radius: c.bs_radius,
                archetype: c.archetype,
                world_matrix: c.matrix,
                lod_level: c.lod_level,
                drawable: state.loaded(),
                drawable_pending: pending,
                ymap_hash: slot.hash,
                entity_index: node.entity_index,
                interior_index: Some(c.index),
                distance: (c.position - cam).length(),
            });
        }
    }

    /// Path node files (`nodes{ID}.ynd`) within `cell_range` grid cells of the position, as
    /// `(cell id, state)`. Missing files are skipped.
    pub fn path_nodes_near(
        &self,
        pos: Vec3,
        cell_range: i32,
    ) -> Vec<(i32, LoadState<Arc<YndFile>>)> {
        NodeGrid::cells_around(pos, cell_range)
            .into_iter()
            .filter_map(|(x, y)| {
                let st = self.cache.request_ynd(NodeGrid::file_hash(x, y));
                match st {
                    LoadState::Missing => None,
                    s => Some((NodeGrid::cell_id(x, y), s)),
                }
            })
            .collect()
    }

    /// Navmesh files within `cell_range` grid cells of the position, as `((x, y), state)`.
    pub fn navmeshes_near(&self, pos: Vec3, cell_range: i32) -> Vec<NavCell> {
        NavGrid::cells_around(pos, cell_range)
            .into_iter()
            .filter_map(
                |(x, y)| match self.cache.request_ynv(NavGrid::file_hash(x, y)) {
                    LoadState::Missing => None,
                    s => Some(((x, y), s)),
                },
            )
            .collect()
    }

    /// Collision bounds store items overlapping a box (`SpaceBoundsStore`).
    pub fn bounds_in_box(&self, bmin: Vec3, bmax: Vec3) -> Vec<&BoundsStoreItem> {
        self.bounds_items
            .iter()
            .filter(|b| {
                b.min.x <= bmax.x
                    && b.max.x >= bmin.x
                    && b.min.y <= bmax.y
                    && b.max.y >= bmin.y
                    && b.min.z <= bmax.z
                    && b.max.z >= bmin.z
            })
            .collect()
    }
}

#[cfg(test)]
mod light_tests {
    use super::*;

    fn distant(positions: &[Vec3]) -> Arc<YmapFile> {
        Arc::new(YmapFile {
            distant_lod_light_positions: positions.to_vec(),
            ..Default::default()
        })
    }

    fn lights(parent: u32, n: usize) -> Arc<YmapFile> {
        let mut y = YmapFile::default();
        y.cmap_data.parent = parent;
        y.lod_light_directions = vec![Vec3::Z; n];
        Arc::new(y)
    }

    #[test]
    fn moved_lights_patch_the_distant_lights_ymap() {
        let parent = distant(&[Vec3::ZERO, Vec3::X, Vec3::Y]);
        let ymaps = vec![(10, parent.clone()), (20, lights(10, 3))];
        let moves: HashMap<(u32, usize), Vec3> =
            [((20, 1), Vec3::new(5.0, 6.0, 7.0))].into_iter().collect();
        let out = patch_light_positions(&ymaps, &HashMap::new(), &moves);
        assert_eq!(out.len(), 1);
        let p = &out[&10];
        assert_eq!(
            p.distant_lod_light_positions,
            vec![Vec3::ZERO, Vec3::new(5.0, 6.0, 7.0), Vec3::Y]
        );
        // the original is untouched
        assert_eq!(parent.distant_lod_light_positions[1], Vec3::X);
        // a move onto the same place, an unknown ymap and an index past the end change nothing
        let none: HashMap<(u32, usize), Vec3> = [
            ((20, 0), Vec3::ZERO),
            ((99, 0), Vec3::ONE),
            ((20, 7), Vec3::ONE),
        ]
        .into_iter()
        .collect();
        assert!(patch_light_positions(&ymaps, &HashMap::new(), &none).is_empty());
    }

    #[test]
    fn project_positions_replace_the_game_ones_when_the_counts_match() {
        let ymaps = vec![(10, distant(&[Vec3::ZERO, Vec3::X]))];
        let proj: HashMap<u32, Arc<Vec<Vec3>>> = [
            (10, Arc::new(vec![Vec3::ONE, Vec3::X])),
            (11, Arc::new(vec![Vec3::ONE])),
        ]
        .into_iter()
        .collect();
        let out = patch_light_positions(&ymaps, &proj, &HashMap::new());
        assert_eq!(out[&10].distant_lod_light_positions[0], Vec3::ONE);
        // a move wins over the project
        let moves: HashMap<(u32, usize), Vec3> = HashMap::new();
        assert_eq!(patch_light_positions(&ymaps, &proj, &moves).len(), 1);
        let bad: HashMap<u32, Arc<Vec<Vec3>>> =
            [(10, Arc::new(vec![Vec3::ONE]))].into_iter().collect();
        assert!(patch_light_positions(&ymaps, &bad, &moves).is_empty());
    }
}

/// An entity of an interior placed in the world.
#[derive(Clone, Debug)]
pub struct InteriorEntity {
    /// Index in the MLO's entity list (entity set entities follow the room entities).
    pub index: usize,
    /// The entity's archetype.
    pub archetype: Arc<Archetype>,
    /// World matrix.
    pub matrix: Mat4,
    /// World position.
    pub position: Vec3,
    /// LOD level.
    pub lod_level: LodLevel,
    /// Entity flags.
    pub flags: u32,
    /// Entity LOD distance (0 = the archetype's).
    pub lod_dist: f32,
    /// Bounding sphere centre in the world.
    pub bs_center: Vec3,
    /// Bounding sphere radius.
    pub bs_radius: f32,
}

/// The entities of an MLO placed at `pos` with rotation `rot`: the room entities and those of the
/// entity sets listed in `default_sets` (`MloInstanceData.CreateYmapEntities`). Entities whose
/// archetype is unknown are left out.
pub fn interior_entities(
    cache: &GameFileCache,
    mlo: &cw_meta::ytyp::MloData,
    pos: Vec3,
    rot: Quat,
    default_sets: &[u32],
) -> Vec<InteriorEntity> {
    let mut defs: Vec<(usize, &cw_meta::ymap::CEntityDef)> =
        mlo.entities.iter().enumerate().collect();
    let mut next = mlo.entities.len();
    for set in &mlo.entity_sets {
        if default_sets.contains(&set.def.name) {
            for d in &set.entities {
                defs.push((next, d));
                next += 1;
            }
        } else {
            next += set.entities.len();
        }
    }
    defs.into_iter()
        .filter_map(|(index, d)| {
            let archetype = cache.archetype(d.archetype_name)?;
            let position = pos + rot * d.position;
            let scale = d.scale();
            let matrix =
                Mat4::from_scale_rotation_translation(scale, rot * d.orientation(), position);
            Some(InteriorEntity {
                index,
                bs_center: matrix.transform_point3(archetype.bs_centre()),
                bs_radius: archetype.bs_radius() * scale.x.abs().max(scale.z.abs()),
                archetype,
                matrix,
                position,
                lod_level: LodLevel::from_i32(d.lod_level),
                flags: d.flags,
                lod_dist: d.lod_dist,
            })
        })
        .collect()
}
