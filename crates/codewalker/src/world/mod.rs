//! World view (port of the core of `WorldForm`): fly camera, map streaming around the camera
//! through `cw_world` ([`GameFileCache`] + [`World`]), entity drawing, picking and details.
//!
//! Drawables are converted to renderer models by background jobs (at most
//! [`WorldOptions::max_jobs`] in flight), keyed by the drawable identity
//! ([`DrawableRef::id`]); finished conversions are uploaded on the UI thread with a per-frame
//! budget ([`WorldOptions::upload_budget`]) so the UI stays responsive. Models not used for a
//! while are evicted when the model count gets large.
//!
//! Textures are resolved per archetype: the drawable's embedded dictionary, then the
//! archetype's texture dictionary and its parents (gtxd chain, loaded blocking inside the job),
//! then the global texture lookup of the cache.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use cw_render::{Instance, ModelId, ModelInput, Renderer, Scene, Viewport3d, egui};
use cw_rpf::RpfManager;
use cw_world::{
    CacheOptions, DrawableRef, GameFileCache, LoadState, VisibilityOptions, VisibleEntity, World,
};
use glam::{Mat4, Vec3, Vec4};
use parking_lot::{Mutex, RwLock};

use crate::convert::{
    GLOBAL_TXD, TextureCtx, TextureSet, convert_drawable_filtered, diffuse_texture, shader_name,
};
use crate::game::Pending;
use crate::settings::Settings;
use crate::toasts::Toasts;

pub mod audio;
pub mod exts;
pub mod maps;
pub mod model_view;
pub mod overlays;
pub mod ped_mode;
pub mod project_items;
pub mod render_extras;
pub mod search;
pub mod selection;
pub mod snap;
pub mod stats;
pub mod tool_panel;
pub mod toolbar;
pub mod widget;
pub mod world_info;

#[cfg(test)]
mod blur_diag;
pub mod camera;
pub mod clouds_glue;
pub mod env_panel;
pub mod fx;
pub mod fx_graphics;
pub mod gpu_budget;
pub mod headless;
pub mod input;
pub mod keybindings;
#[cfg(test)]
mod lod_diag;
pub mod marker_icons;
pub mod markers;
pub mod materials;
#[cfg(test)]
mod perf_bench;

/// Start position (Legion Square).
#[allow(dead_code)] // kept as API, no caller yet
pub const START_POS: Vec3 = Vec3::new(195.0, -933.0, 60.0);

/// Evict unused models once more than this many are resident.
const MAX_MODELS: usize = 6000;

/// World view options.
#[derive(Clone, Debug)]
pub struct WorldOptions {
    /// LOD distance multiplier.
    pub lod_mult: f32,
    /// Show HD entities.
    pub show_hd: bool,
    /// Show LOD entities.
    pub show_lod: bool,
    /// Show SLOD entities.
    pub show_slod: bool,
    /// Show interiors.
    pub show_interiors: bool,
    /// Game hour.
    pub hour: f32,
    /// Show path nodes.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub show_paths: bool,
    /// Show navmeshes.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub show_navmesh: bool,
    /// Show collision.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub show_collision: bool,
    /// Models uploaded per frame.
    pub upload_budget: usize,
    /// Conversion jobs in flight.
    pub max_jobs: usize,
    /// Pause streaming (keep the current set).
    pub frozen: bool,
}

impl Default for WorldOptions {
    fn default() -> Self {
        Self {
            lod_mult: 1.0,
            show_hd: true,
            show_lod: true,
            show_slod: true,
            show_interiors: true,
            hour: 12.0,
            show_paths: false,
            show_navmesh: false,
            show_collision: false,
            upload_budget: 12,
            max_jobs: 24,
            frozen: false,
        }
    }
}

enum ModelSlot {
    Converting,
    Ready(ModelId),
    /// Converted, but nothing of it is drawn (only proxy models or shaders CodeWalker skips).
    Empty,
    Failed,
}

struct Slot {
    state: ModelSlot,
    archetype: u32,
    last_used: u64,
    /// Time of the last use (the GPU cache time, see [`gpu_budget`]).
    used: Instant,
    /// Skeleton and lights for "Show skeletons" / "HD lights".
    extras: Option<Arc<render_extras::ModelExtras>>,
}

type DrawableId = (usize, usize);

struct Converted {
    id: DrawableId,
    model: ModelInput,
    keys: Vec<u64>,
    extras: Option<Arc<render_extras::ModelExtras>>,
    mesh_extras: Vec<cw_render::MeshExtras>,
    /// Geometry buffers and textures created by the conversion worker, so the UI thread only
    /// builds the materials.
    prepared: Option<cw_render::PreparedModel>,
}

enum State {
    Idle,
    Loading(Pending<(Arc<GameFileCache>, Box<World>)>),
    Ready {
        cache: Arc<GameFileCache>,
        world: Box<World>,
    },
    Failed(String),
}

/// The world view tab.
pub struct WorldView {
    viewport: Viewport3d,
    state: State,
    status: Arc<Mutex<String>>,
    generation: u64,
    /// The saved time of day was applied.
    hour_restored: bool,
    /// Options.
    pub options: WorldOptions,
    slots: HashMap<DrawableId, Slot>,
    jobs: Vec<(DrawableId, Pending<Converted>)>,
    ready: VecDeque<Converted>,
    known_textures: Arc<RwLock<HashSet<u64>>>,
    scene: Scene,
    instance_entities: Vec<VisibleEntity>,
    visible_count: usize,
    sel: selection::SelectionState,
    overlays: overlays::Overlays,
    view_in: selection::ViewInput,
    #[allow(dead_code)] // kept for parity/state; not read yet
    teleport: [String; 3],
    /// Camera / keyboard / controller input, markers (see [`input::WorldInput`]).
    pub input: input::WorldInput,
    frame: u64,
    /// Start of the current frame.
    clock: Instant,
    /// GPU memory limits and eviction bookkeeping.
    pub gpu: gpu_budget::GpuBudget,
    aspect: f32,
    last_frame_ms: f32,
    /// Frames counted for the next fps value, the time of the previous frame
    /// (`fps_start`), and the last measured frames per second.
    fps_frames: u32,
    /// Time those frames took, without the idle gaps.
    fps_time: f32,
    fps_start: Option<Instant>,
    fps: f32,
    dlc_names: Vec<String>,
    /// Water, grass and light streaming (see [`fx::FxState`]).
    pub fx: fx::FxState,
    /// Time of day, weather, sky and lighting (see [`env_panel::EnvPanel`]).
    pub env: env_panel::EnvPanel,
    /// First person (ped) control mode.
    pub ped: ped_mode::PedMode,
    /// "Performance Statistics" window.
    pub stats: stats::StatsWindow,
    /// Where the time of the recent frames went (shown in the statistics window).
    pub prof: stats::FrameProfile,
    /// "Selection Info" window.
    pub info: world_info::WorldInfoWindow,
    /// "World Search" window.
    pub search: search::SearchWindow,
    /// The tools panel and toolbar (see [`tool_panel::PanelState`]).
    pub panel: tool_panel::PanelState,
    /// "Show proxies" and "HD textures" the resident models were converted with; models are
    /// converted again when they change (CodeWalker picks both per frame while drawing).
    models_built_with: (bool, bool),
}

impl Default for WorldView {
    fn default() -> Self {
        Self {
            viewport: Viewport3d::fly(camera::DEFAULT_START_POSITION),
            state: State::Idle,
            status: Arc::new(Mutex::new(String::new())),
            generation: 0,
            hour_restored: false,
            options: WorldOptions::default(),
            slots: HashMap::new(),
            jobs: Vec::new(),
            ready: VecDeque::new(),
            known_textures: Arc::new(RwLock::new(HashSet::new())),
            scene: Scene::default(),
            instance_entities: Vec::new(),
            visible_count: 0,
            sel: Default::default(),
            overlays: Default::default(),
            view_in: Default::default(),
            teleport: Default::default(),
            input: Default::default(),
            frame: 0,
            clock: Instant::now(),
            gpu: Default::default(),
            aspect: 1.6,
            last_frame_ms: 0.0,
            fps_frames: 0,
            fps_time: 0.0,
            fps_start: None,
            fps: 0.0,
            dlc_names: Vec::new(),
            fx: Default::default(),
            env: Default::default(),
            ped: Default::default(),
            stats: Default::default(),
            prof: Default::default(),
            info: Default::default(),
            search: Default::default(),
            panel: Default::default(),
            models_built_with: (false, true),
        }
    }
}

/// Project positions per distant lights ymap, and the moved lights by (ymap, index).
type LightMoves = (HashMap<u32, Arc<Vec<Vec3>>>, HashMap<(u32, usize), Vec3>);

/// The LOD light positions the world view shows instead of the game's: the distant lights of the
/// project's ymaps and the lights moved with the widget (still being dragged or not yet reloaded).
fn lod_light_moves(sel: &selection::SelectionState) -> LightMoves {
    let project = crate::project::overlay::current()
        .map(|o| o.lod_light_positions.clone())
        .unwrap_or_default();
    let moves = sel
        .edited()
        .iter()
        .filter_map(|(r, t)| match r {
            selection::ItemRef::LodLight { ymap, index } => Some(((*ymap, *index), t.position)),
            _ => None,
        })
        .collect();
    (project, moves)
}

/// Six frustum planes (`dot(n, p) + d >= 0` inside) from a reverse-Z view-projection matrix;
/// the far plane is infinite (always passes).
pub fn frustum_planes(m: &Mat4) -> [Vec4; 6] {
    let (r0, r1, r2, r3) = (m.row(0), m.row(1), m.row(2), m.row(3));
    let mut p = [
        r3 + r0,
        r3 - r0,
        r3 + r1,
        r3 - r1,
        r3 - r2,
        Vec4::new(0.0, 0.0, 0.0, 1.0),
    ];
    for v in p.iter_mut() {
        let l = v.truncate().length();
        if l > 1e-12 {
            *v /= l;
        }
    }
    p
}

/// Sun direction (towards the sun) for a game hour: rises in the east at 6, sets at 18.
pub fn sun_direction(hour: f32) -> Vec3 {
    let a = (hour - 6.0) / 12.0 * std::f32::consts::PI;
    let elev = a.sin();
    let v = Vec3::new(a.cos(), -0.3, elev.max(-0.2) + 0.25);
    v.normalize_or(Vec3::Z)
}

/// Convert one world drawable (blocking; runs in a job).
pub(crate) fn convert_world_drawable(
    cache: &GameFileCache,
    dr: &DrawableRef,
    archetype: u32,
    txd: u32,
    supports_bc: bool,
    known: &RwLock<HashSet<u64>>,
) -> Result<(ModelInput, Vec<u64>), String> {
    convert_world_drawable_ex(cache, dr, archetype, txd, supports_bc, known, false)
        .map(|(m, k, _, _)| (m, k))
}

/// Texture lookup for conversion workers: like `GameFileCache::find_texture_ex` (HD dictionaries
/// first when "HD textures" is on), but waits for dictionaries that are still loading instead of
/// skipping them, so a model converted while its textures stream in does not keep a fallback.
pub(crate) fn find_texture_wait(
    cache: &GameFileCache,
    tex: u32,
    txd: u32,
    archetype: u32,
) -> Option<Arc<cw_resource::texture::TextureDictionary>> {
    let hd = materials::hd_textures();
    for _ in 0..400 {
        match cache.find_texture_ex(tex, txd, Some(archetype), hd) {
            cw_world::TextureLookup::Found(d, _) => return Some(d),
            cw_world::TextureLookup::NotFound => return None,
            cw_world::TextureLookup::Pending => {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
        }
    }
    None
}

type ConvertedEx = (
    ModelInput,
    Vec<u64>,
    Option<Arc<render_extras::ModelExtras>>,
    Vec<cw_render::MeshExtras>,
);

/// [`convert_world_drawable`] that can also fill the vertex streams of the render modes and
/// return the skeleton / lights of the drawable (`extras`).
fn convert_world_drawable_ex(
    cache: &GameFileCache,
    dr: &DrawableRef,
    archetype: u32,
    txd: u32,
    supports_bc: bool,
    known: &RwLock<HashSet<u64>>,
    extras: bool,
) -> Result<ConvertedEx, String> {
    let base = dr.base().ok_or("drawable has no data")?;
    let group = drawable_shader_group(dr);
    let set = world_texture_set(cache, group, archetype, txd);
    let known_fn = |k: u64| known.read().contains(&k);
    let mut tex = TextureCtx {
        set: &set,
        supports_bc,
        emitted: Default::default(),
        sources: Default::default(),
        known: Some(&known_fn),
    };
    let shader_for = |g: &cw_resource::drawable::DrawableGeometry| {
        group.and_then(|gr| gr.shaders.get(g.shader_id as usize))
    };
    // geometries CodeWalker does not draw are left out: those of proxy models (reflection /
    // shadow proxies, `RenderIsModelFinalRender`) unless "Show proxies" is on, and those of
    // shaders its batches skip (shadow proxy shaders)
    let proxies = if materials::show_proxies() {
        HashSet::new()
    } else {
        materials::proxy_geometries(base)
    };
    // a fragment's cloth drawable (`FragType.DrawableCloth`) is drawn after the main one like
    // CodeWalker's `RenderDrawable`: the full canopy / awning (a parasol's main drawable has
    // its own small top canopy, both are drawn)
    let cloth = match dr {
        DrawableRef::Frag(f) => f.drawable_cloth.as_ref().filter(|c| {
            c.base
                .models_for_lod(crate::convert::LODS[0])
                .iter()
                .any(|m| !m.geometries.is_empty())
        }),
        _ => None,
    };
    let keep = |g: &cw_resource::drawable::DrawableGeometry| {
        !proxies.contains(&(g as *const _ as usize))
            && !shader_for(g).is_some_and(|sh| materials::shader_not_drawn(&shader_name(sh)))
    };
    // rigid models bound to a bone sit at that bone (`Renderable.Init` model transforms): the
    // fragment's default pose, else the skeleton's transformations
    let pose: Vec<glam::Mat4> = match dr {
        DrawableRef::Frag(f) => f
            .bone_transforms
            .as_ref()
            .map(|b| {
                b.items
                    .iter()
                    .map(crate::viewers::vehicles::pose_matrix)
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let bake = |conv: &mut crate::convert::ConvertedDrawable,
                b: &cw_resource::drawable::DrawableBase,
                lod: usize| {
        if let Some(sk) = &b.skeleton
            && (!pose.is_empty() || !sk.transformations.is_empty())
        {
            conv.bake_model_transforms(lod, &|skin, bi| {
                if skin {
                    glam::Mat4::IDENTITY
                } else {
                    crate::viewers::vehicles::model_bone_transform(sk, &pose, bi)
                }
            });
        }
    };
    let mut conv = convert_drawable_filtered("", base, &shader_for, &mut tex, Some(0), &keep);
    let lod = conv.best_lod(0).ok_or("drawable has no models")?;
    bake(&mut conv, base, lod);
    let mut model = conv.take_model_input(lod);
    let main_meshes = model.meshes.len();
    let mut cloth_lod = None;
    if let Some(c) = cloth {
        let mut cc =
            convert_drawable_filtered("", &c.base, &shader_for, &mut tex, Some(lod), &keep);
        if let Some(cl) = cc.best_lod(lod) {
            bake(&mut cc, &c.base, cl);
            model.meshes.extend(cc.take_model_input(cl).meshes);
            cloth_lod = Some(cl);
        }
    }
    // nothing left to draw is a valid (empty) model, like a CodeWalker renderable whose models are
    // all filtered out; only geometries that are kept but cannot be decoded are a failure
    let kept = base
        .models_for_lod(crate::convert::LODS[lod])
        .iter()
        .flat_map(|m| m.geometries.iter())
        .filter(|g| keep(g))
        .count();
    if model.meshes.is_empty() && kept > 0 {
        return Err(format!(
            "no decodable geometry ({kept} geometries could not be decoded)"
        ));
    }
    let (ex, mex) = if extras {
        (render_extras::build_extras(dr), {
            let mut m = render_extras::mesh_extras(base, lod, main_meshes, &keep);
            if let (Some(c), Some(cl)) = (cloth, cloth_lod) {
                let rest = model.meshes.len() - main_meshes;
                m.extend(render_extras::mesh_extras(&c.base, cl, rest, &keep));
            }
            m
        })
    } else {
        (None, Vec::new())
    };
    Ok((model, tex.emitted.into_iter().collect(), ex, mex))
}

/// Name of a world drawable for messages (ydr / yft name, ydd entry name).
pub(crate) fn drawable_name(dr: &DrawableRef) -> String {
    match dr {
        DrawableRef::Drawable(d) => d.name.clone(),
        DrawableRef::Dict(d, i) => d
            .hashes
            .get(*i)
            .map(|h| cw_core::JenkIndex::global().name_or_hex(*h))
            .unwrap_or_default(),
        DrawableRef::Frag(f) => f.name.clone(),
    }
}

/// The shader group of a world drawable (a fragment's own group first).
pub(crate) fn drawable_shader_group(dr: &DrawableRef) -> Option<&cw_resource::shader::ShaderGroup> {
    let base = dr.base()?;
    match dr {
        DrawableRef::Frag(f) => f.shader_group().or(base.shader_group.as_ref()),
        _ => base.shader_group.as_ref(),
    }
}

/// The texture dictionaries of a world drawable, in search order (see
/// [`convert_world_drawable_ex`]).
pub(crate) fn world_texture_set(
    cache: &GameFileCache,
    group: Option<&cw_resource::shader::ShaderGroup>,
    archetype: u32,
    txd: u32,
) -> TextureSet {
    let mut set = TextureSet::default();
    // HD dictionaries first (CodeWalker's `TryGetHDTextureHash`, "HD textures" option), so an HD
    // texture also wins over an embedded one of the same name: the HD binding of the archetype
    // asset itself, then those of the dictionary and its parents.
    let plain = if txd != 0 {
        cache.texture_chain(txd)
    } else {
        Vec::new()
    };
    if materials::hd_textures()
        && let Some(h) = cache.hd_txd_hash(archetype)
        && let LoadState::Loaded(d) = cache.load_ytd(h)
    {
        set.add(h, d);
    }
    if txd != 0 {
        for t in materials::texture_chain(cache, txd) {
            if !plain.contains(&t)
                && let LoadState::Loaded(d) = cache.load_ytd(t)
            {
                set.add(t, d);
            }
        }
    }
    if let Some(d) = group.and_then(|g| g.texture_dictionary.as_ref()) {
        set.add(archetype ^ 0x5bd1_e995, d.clone());
    }
    for t in plain {
        if let LoadState::Loaded(d) = cache.load_ytd(t) {
            set.add(t, d);
        }
    }
    // global lookup for textures still missing
    if let Some(g) = group {
        for sh in &g.shaders {
            if let Some((n, h)) = diffuse_texture(sh)
                && !set.contains(&n, h)
                && let Some(d) = find_texture_wait(cache, h, txd, archetype)
            {
                set.add(GLOBAL_TXD, d);
            }
        }
        materials::add_global_textures(cache, &g.shaders, &mut set, txd);
    }
    set
}

impl WorldView {
    /// The world's game file cache (archetype index, file loading), shared with the object
    /// browser. Starts loading the world when it has not started yet, and finishes the load
    /// while the World tab is not shown. `Ok(None)` while loading, with the status text.
    pub fn shared_cache(
        &mut self,
        ctx: &egui::Context,
        manager: Option<Arc<RpfManager>>,
        generation: u64,
        settings: &Settings,
    ) -> Result<Option<Arc<GameFileCache>>, String> {
        if self.generation != generation {
            if !self.slots.is_empty() {
                // models on the GPU: the World tab resets with the renderer
                return Ok(None);
            }
            // the same switch the World tab makes, so it does not throw this load away
            self.reset(None);
            self.generation = generation;
            self.options.lod_mult = settings.lod_multiplier.clamp(0.1, 5.0);
            if let Some(p) = settings.world_camera {
                self.teleport(Vec3::from_array(p));
            }
        }
        if let State::Loading(p) = &mut self.state
            && let Some(r) = p.poll()
        {
            self.state = match r {
                Ok((cache, world)) => {
                    self.dlc_names = cache.dlc_names();
                    State::Ready { cache, world }
                }
                Err(e) => State::Failed(e),
            };
        }
        match (&self.state, manager) {
            (State::Idle, Some(m)) => {
                self.start(ctx, m, settings);
                Ok(None)
            }
            (State::Idle, None) => Err("load the game folder first (File → Settings)".into()),
            (State::Loading(_), _) => Ok(None),
            (State::Failed(e), _) => Err(e.clone()),
            (State::Ready { cache, .. }, _) => Ok(Some(cache.clone())),
        }
    }

    /// What the world is loading (shown while [`Self::shared_cache`] is `Ok(None)`).
    pub fn load_status(&self) -> String {
        self.status.lock().clone()
    }

    /// Move the camera pivot to `p` (CodeWalker `GoToPosition`).
    pub fn teleport(&mut self, p: Vec3) {
        self.viewport.camera.go_to(p);
    }

    /// The active world camera (view mode: `camera().projection`).
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn camera(&self) -> &cw_render::Camera {
        &self.viewport.camera
    }

    /// The active world camera, mutable.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn camera_mut(&mut self) -> &mut cw_render::Camera {
        &mut self.viewport.camera
    }

    /// Camera position.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn camera_position(&self) -> Vec3 {
        self.viewport.camera.eye()
    }

    /// DLC names known to the cache (for the settings window).
    pub fn dlc_names(&self) -> &[String] {
        &self.dlc_names
    }

    /// Selection, widget and transform edits (the project window drains the edits).
    pub fn selection_state(&mut self) -> &mut selection::SelectionState {
        &mut self.sel
    }

    /// Free all GPU models and forget the world (e.g. when the game is reloaded).
    pub fn reset(&mut self, renderer: Option<&mut Renderer>) {
        if let Some(r) = renderer {
            self.fx.reset(Some(&mut *r));
            for s in self.slots.values() {
                if let ModelSlot::Ready(id) = s.state {
                    r.remove_model(id);
                }
            }
            r.clear_texture_cache();
        }
        self.slots.clear();
        self.jobs.clear();
        self.ready.clear();
        self.known_textures.write().clear();
        self.scene.clear();
        self.instance_entities.clear();
        self.sel.reset();
        self.overlays.reset();
        self.state = State::Idle;
    }

    /// Drop every converted world model (they are converted again when next drawn).
    fn drop_models(&mut self, renderer: &mut Renderer) {
        for s in self.slots.values() {
            if let ModelSlot::Ready(id) = s.state {
                renderer.remove_model(id);
            }
        }
        self.slots.clear();
        self.jobs.clear();
        self.ready.clear();
    }

    fn start(&mut self, ctx: &egui::Context, mgr: Arc<RpfManager>, settings: &Settings) {
        let status = self.status.clone();
        let opts = CacheOptions {
            dlc_level: (!settings.dlc_level.is_empty()).then(|| settings.dlc_level.clone()),
            enable_mods: settings.enable_mods,
            enable_dlc: settings.world_panel.enable_dlc,
            ..Default::default()
        };
        *status.lock() = "Initialising game file cache...".into();
        let ctx2 = ctx.clone();
        self.state = State::Loading(Pending::spawn_thread(ctx, "loading world", move || {
            let cache = Arc::new(GameFileCache::new(mgr, opts));
            cache.init(|s| {
                *status.lock() = s.to_string();
                ctx2.request_repaint();
            });
            *status.lock() = "Building world...".into();
            let mut world = Box::new(World::new(cache.clone()));
            // ymap set changes relink ~30k entities: not on the UI thread
            world.set_background_build(true);
            *status.lock() = "World ready".into();
            Ok((cache, world))
        }));
    }

    fn poll_conversions(&mut self, renderer: &mut Renderer, laps: &mut stats::Laps) {
        let mut i = 0;
        while i < self.jobs.len() {
            if let Some(r) = self.jobs[i].1.poll() {
                let (id, _) = self.jobs.swap_remove(i);
                match r {
                    Ok(c) => self.ready.push_back(c),
                    Err(e) => {
                        log::warn!("world conversion failed (drawable {id:?}): {e}");
                        if let Some(s) = self.slots.get_mut(&id) {
                            s.state = ModelSlot::Failed;
                        }
                    }
                }
            } else {
                i += 1;
            }
        }
        let start = Instant::now();
        self.clock = start;
        let textures_before = renderer.texture_count();
        let mut up = stats::UploadStats::default();
        let mut n = 0;
        // after an out of memory error the uploads wait a moment while the limits shrink
        while self.frame >= self.gpu.pause_until
            && let Some(c) = self.ready.pop_front()
        {
            if c.model.meshes.is_empty() {
                if let Some(s) = self.slots.get_mut(&c.id) {
                    s.state = ModelSlot::Empty;
                    s.extras = c.extras;
                }
                continue;
            }
            let id = match c.prepared {
                Some(p) => renderer.upload_prepared(&c.model, p, c.mesh_extras),
                None => renderer.upload_model_with_extras(&c.model, c.mesh_extras),
            };
            up.models += 1;
            up.meshes += c.model.meshes.len() as u32;
            // textures the model asked for as cached references that the renderer evicted in
            // the meantime, or an upload that ran out of GPU memory: drop the model, it is
            // converted again (with the pixels of those textures) when it is next drawn
            let missing = renderer.take_missing_textures();
            if !missing.is_empty() || !renderer.has_model(id) {
                let mut known = self.known_textures.write();
                for k in &missing {
                    known.remove(k);
                }
                drop(known);
                renderer.remove_model(id);
                self.slots.remove(&c.id);
                n += 1;
                continue;
            }
            // only textures that really are on the GPU count as known (a failed upload is
            // not retried by every model)
            self.known_textures
                .write()
                .extend(c.keys.into_iter().filter(|k| renderer.has_texture(*k)));
            match self.slots.get_mut(&c.id) {
                Some(s) => {
                    s.state = ModelSlot::Ready(id);
                    s.extras = c.extras;
                }
                None => renderer.remove_model(id),
            }
            n += 1;
            if n >= self.options.upload_budget || start.elapsed().as_millis() > 12 {
                break;
            }
        }
        up.ms = start.elapsed().as_secs_f32() * 1000.0;
        up.textures = renderer.texture_count().saturating_sub(textures_before) as u32;
        up.waiting = self.ready.len() as u32;
        self.prof.uploads = up;
        laps.lap("conversion + upload");
        // eviction
        if self.slots.len() > MAX_MODELS {
            let cutoff = self.frame.saturating_sub(300);
            self.slots.retain(|_, s| {
                let keep = s.last_used >= cutoff || matches!(s.state, ModelSlot::Converting);
                if !keep && let ModelSlot::Ready(id) = s.state {
                    renderer.remove_model(id);
                }
                keep
            });
        }
        self.enforce_gpu_budget(renderer);
        laps.lap("gpu budget");
    }

    /// Unload models over the geometry / texture limits (CodeWalker `RenderableCache.UnloadProc`
    /// with byte limits): least recently used first, none used within the GPU cache time. The
    /// renderer frees the cached textures no model uses any more, oldest first.
    fn enforce_gpu_budget(&mut self, renderer: &mut Renderer) {
        let now = self.clock;
        // a texture the renderer evicted must be sent with its pixels again next time
        let forget = |known: &RwLock<HashSet<u64>>, keys: Vec<u64>| {
            if !keys.is_empty() {
                let mut k = known.write();
                for key in keys {
                    k.remove(&key);
                }
            }
        };
        renderer.set_texture_budget(self.gpu.texture_limit());
        forget(&self.known_textures, renderer.take_evicted_textures());
        if self
            .gpu
            .note_oom(renderer.gpu_memory().oom_events, self.frame)
        {
            log::warn!(
                "GPU memory ran out: the cache limits are now {} MB geometry, {} MB textures",
                self.gpu.geometry_limit() >> 20,
                self.gpu.texture_limit() >> 20
            );
        }
        if !self.gpu.flush_due(now) {
            return;
        }
        renderer.set_texture_budget(self.gpu.texture_limit());
        forget(&self.known_textures, renderer.trim_textures());
        let (geo, tex) = (self.gpu.geometry_limit(), self.gpu.texture_limit());
        for _ in 0..16 {
            let mem = renderer.gpu_memory();
            // after the trim only textures models use are left: over the limit means models go
            let over_geo = mem.model_bytes.saturating_sub(geo - geo / 10);
            let over_geo = if mem.model_bytes > geo { over_geo } else { 0 };
            let over_tex = mem.texture_bytes > tex;
            if over_geo == 0 && !over_tex {
                break;
            }
            let cands: Vec<(DrawableId, Instant, u64)> = self
                .slots
                .iter()
                .filter_map(|(k, s)| match s.state {
                    ModelSlot::Ready(id) => Some((*k, s.used, renderer.model_bytes(id)?)),
                    _ => None,
                })
                .collect();
            let min_count = if over_tex {
                (cands.len() / 50).max(32)
            } else {
                0
            };
            let victims =
                gpu_budget::pick_victims(&cands, now, self.gpu.cache_time, over_geo, min_count);
            if victims.is_empty() {
                break;
            }
            for k in victims {
                if let Some(s) = self.slots.remove(&k)
                    && let ModelSlot::Ready(id) = s.state
                {
                    self.gpu.models_evicted += 1;
                    self.gpu.model_bytes_evicted += renderer.model_bytes(id).unwrap_or(0);
                    renderer.remove_model(id);
                }
            }
            // their textures are only the cache's now
            forget(&self.known_textures, renderer.trim_textures());
        }
    }

    fn build_scene(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        laps: &mut stats::Laps,
    ) {
        // "Show proxies" / "HD textures" decide what the conversion keeps
        let built = (self.panel.opts.show_proxies, self.panel.opts.hd_textures);
        if built != self.models_built_with {
            materials::set_show_proxies(built.0);
            materials::set_hd_textures(built.1);
            self.drop_models(renderer);
            self.models_built_with = built;
        }
        // Ymap view / Model view (`WorldForm.rendermaps`, `renderworld`) and the ymap filters
        let view = self.view_override();
        let (ymap_time_filter, ymap_weather) = self.ymap_filters(&self.env.options.weather);
        let State::Ready { cache, world } = &mut self.state else {
            return;
        };
        let cam = camera::lod_eye(&self.viewport.camera, self.input.map_view_detail);
        cache.begin_frame();
        world.set_view(view.clone());
        if !self.options.frozen {
            world.update(cam);
        }
        // moved LOD lights (while dragging and from the project): their sprites follow
        let (light_project, light_moves) = lod_light_moves(&self.sel);
        world.set_light_moves(light_project, light_moves);
        laps.lap("world update");
        let vp = self.viewport.camera.view_proj(self.aspect);
        let o = &self.options;
        let po = &self.panel.opts;
        let slots = &self.slots;
        // "Wait for children to load": like CodeWalker's GetArchetypeRenderable, a child counts as
        // loaded once its GPU model is uploaded (failed conversions do not hold the parent back)
        let model_ready = |e: &VisibleEntity| {
            e.drawable.as_ref().is_some_and(|d| {
                slots.get(&d.id()).is_some_and(|s| {
                    s.archetype == e.archetype_hash && !matches!(s.state, ModelSlot::Converting)
                })
            })
        };
        let vis = world.visible_entities_with(
            cam,
            &VisibilityOptions {
                lod_dist_mult: o.lod_mult,
                show_hd: o.show_hd,
                show_lod: o.show_lod,
                show_slod: o.show_slod,
                hour: o.hour,
                show_interiors: o.show_interiors,
                show_timed: po.show_timed_entities,
                always_show_timed: po.timed_always,
                show_proxies: po.show_proxies,
                show_scripted_ymaps: po.show_scripted_ymaps,
                max_lod: tool_panel::max_lod_level(po.max_lod),
                wait_for_children: po.wait_for_children,
                frustum: Some(frustum_planes(&vp)),
                ymap_time_filter,
                ymap_weather,
                ..Default::default()
            },
            &model_ready,
        );
        let vis = crate::project::overlay::apply(
            cache,
            cam,
            self.viewport.camera.forward(),
            o.lod_mult,
            vis,
        );
        // Model view of a ydr / yft / ydd file name (`RenderSingleItem` loads the drawable directly)
        let vis = match &view {
            Some(cw_world::ViewOverride::Model(h)) if vis.is_empty() => {
                model_view::standalone_entities(cache, *h, cam).unwrap_or(vis)
            }
            _ => vis,
        };
        // Model view: look at the model once it is there
        if let Some(cw_world::ViewOverride::Model(h)) = &view
            && self.panel.model_framed != Some(*h)
            && let Some(e) = vis.first()
        {
            let r = Vec3::splat(e.bs_radius.max(1.0));
            self.viewport
                .camera
                .frame_aabb(&cw_render::Aabb::new(e.bs_center - r, e.bs_center + r));
            self.panel.model_framed = Some(*h);
        }
        laps.lap("visible entities");
        // "Show entities" (`Renderer.renderentities`)
        let vis = if po.show_entities { vis } else { Vec::new() };
        self.visible_count = vis.len();
        self.scene.clear();
        self.instance_entities.clear();
        let supports_bc = renderer.supports_bc();
        let uploader = renderer.uploader();
        // skeletons / drawable lights of the drawn instances ("Show skeletons", "HD lights")
        let hd_lights_on = po.hd_lights && self.env.options.deferred;
        let want_extras = po.show_skeletons || hd_lights_on;
        let mut frame_extras: Vec<(Mat4, Arc<render_extras::ModelExtras>)> = Vec::new();
        for e in vis {
            let Some(dr) = &e.drawable else { continue };
            let id = dr.id();
            let slot = self
                .slots
                .get_mut(&id)
                .filter(|s| s.archetype == e.archetype_hash);
            match slot {
                Some(s) => {
                    s.last_used = self.frame;
                    s.used = self.clock;
                    if let ModelSlot::Ready(mid) = s.state {
                        let mut inst = Instance::new(mid, self.sel.entity_matrix(&e));
                        inst.tint_index = self.fx.tint_index(e.ymap_hash, e.entity_index);
                        // interior entities cast no sun shadows (CodeWalker Renderer.cs
                        // `castshadow = (entity.MloParent == null)`)
                        inst.cast_shadow = e.interior_index.is_none();
                        if want_extras && let Some(x) = &s.extras {
                            frame_extras.push((inst.transform, x.clone()));
                        }
                        self.scene.instances.push(inst);
                        self.instance_entities.push(e);
                    }
                }
                None => {
                    if self.jobs.len() >= self.options.max_jobs {
                        continue;
                    }
                    if let Some(old) = self.slots.remove(&id)
                        && let ModelSlot::Ready(mid) = old.state
                    {
                        renderer.remove_model(mid);
                    }
                    self.slots.insert(
                        id,
                        Slot {
                            state: ModelSlot::Converting,
                            archetype: e.archetype_hash,
                            last_used: self.frame,
                            used: self.clock,
                            extras: None,
                        },
                    );
                    let cache = cache.clone();
                    let dr = dr.clone();
                    let arch = e.archetype_hash;
                    let txd = e.archetype.texture_dict();
                    let known = self.known_textures.clone();
                    let uploader = uploader.clone();
                    let job = Pending::spawn(ctx, "converting", move || {
                        convert_world_drawable_ex(&cache, &dr, arch, txd, supports_bc, &known, true)
                            .map(|(model, keys, extras, mesh_extras)| Converted {
                                id,
                                prepared: (!model.meshes.is_empty())
                                    .then(|| uploader.prepare(&model, &mesh_extras)),
                                model,
                                keys,
                                extras,
                                mesh_extras,
                            })
                            .map_err(|e| {
                                format!(
                                    "{} (archetype {}): {e}",
                                    drawable_name(&dr),
                                    cw_core::JenkIndex::global().name_or_hex(arch)
                                )
                            })
                    });
                    self.jobs.push((id, job));
                }
            }
        }
        laps.lap("build scene");
        // water, grass, LOD lights (fx.rs); the world's water and lights belong to the world view
        let toggles = (
            self.fx.toggles.water,
            self.fx.toggles.lod_lights,
            self.fx.toggles.distant_lights,
        );
        if view.is_some() {
            self.fx.toggles.water = false;
            self.fx.toggles.lod_lights = false;
            self.fx.toggles.distant_lights = false;
        }
        self.fx.update(
            ctx,
            renderer,
            cache,
            world,
            cam,
            self.options.hour,
            &self.known_textures,
            laps,
        );
        (
            self.fx.toggles.water,
            self.fx.toggles.lod_lights,
            self.fx.toggles.distant_lights,
        ) = toggles;
        // skeletons and HD lights (render_extras.rs)
        let eye = self.viewport.camera.eye();
        if po.show_skeletons {
            for (m, x) in &frame_extras {
                render_extras::skeleton_lines(&mut self.scene, x, m, eye);
            }
        }
        let mut hd: Vec<(f32, cw_render::DeferredLight)> = Vec::new();
        if hd_lights_on {
            for (m, x) in &frame_extras {
                render_extras::world_lights(x, m, eye, 250.0, &mut hd);
            }
            if hd.len() > 512 {
                hd.select_nth_unstable_by(512, |a, b| a.0.total_cmp(&b.0));
                hd.truncate(512);
            }
        }
        renderer.set_hd_lights(hd.into_iter().map(|(_, l)| l).collect());
        // overlays (paths, navmesh, collision, trains, scenarios, ...): see overlays.rs
        let octx = overlays::OverlayCtx {
            world,
            cache,
            cam,
            entities: &self.instance_entities,
            mode: self.sel.mode,
        };
        render_extras::update_overlays(
            &mut self.overlays,
            &octx,
            &mut self.scene,
            po.paths_depth_clip,
            po.bounds_depth_clip,
        );
        crate::project::overlay::draw(&mut self.scene);
        laps.lap("lights + overlays");
    }

    /// Run hover / click selection and the transform widget (inputs of the last viewport frame).
    fn selection_frame(&mut self, renderer: &Renderer) {
        let State::Ready { cache, world } = &self.state else {
            return;
        };
        let vi = std::mem::take(&mut self.view_in);
        self.view_in.height_px = vi.height_px;
        self.sel.mouse_select = self.input.mouse_select;
        let cam = self.viewport.camera.eye();
        let ortho = (self.viewport.camera.projection != cw_render::ProjectionMode::Perspective)
            .then_some(self.viewport.camera.ortho_size);
        let overlays = &self.overlays;
        let mat = |i: u8| overlays.material_name(i);
        let maabb = |m: ModelId| renderer.model_aabb(m);
        let fi = selection::FrameInput {
            cam,
            height_px: vi.height_px.max(1.0),
            ortho_size: ortho,
            hover_ray: vi.hover_ray,
            clicked_ray: vi.clicked_ray,
            hovered: vi.hover_ray.is_some(),
            primary_pressed: vi.primary_pressed,
            primary_down: vi.primary_down,
            ctrl: vi.ctrl,
            shift: vi.shift,
            // CodeWalker needs the project window, not a project (`ProjectForm != null`)
            clone_enabled: self.panel.project.has_project || self.panel.project.window_open,
            world,
            cache,
            entities: &self.instance_entities,
            frame: &overlays.frame,
            material_name: &mat,
            model_aabb: &maabb,
        };
        self.sel.frame(&fi, &mut self.scene);
        self.viewport.mouse_grabbed = self.sel.widget_active();
        self.viewport.edit_mode = self.sel.edit_mode();
        if let Some(b) = self.sel.take_focus_request() {
            self.viewport.camera.frame_aabb(&b);
        }
        self.view_in.hover_ray = vi.hover_ray;
    }

    /// The floating tool windows: statistics, selection info, world search.
    fn tool_windows(&mut self, ctx: &egui::Context, renderer: &Renderer) {
        if self.stats.open {
            let c = match &self.state {
                State::Ready { cache, .. } => Some(cache.stats()),
                _ => None,
            };
            let info = stats::StatsInfo {
                cam: self.viewport.camera.eye().to_array(),
                visible: self.visible_count,
                drawn: self.scene.instances.len(),
                converting: self.jobs.len(),
                queued_upload: self.ready.len(),
                frame_ms: self.last_frame_ms,
                fps: self.fps,
                cache_queue: c.map_or(0, |c| c.pending),
                cache_items: c.map_or(0, |c| c.files),
                cache_bytes: c.map_or(0, |c| c.used_bytes),
                cache_budget: c.map_or(0, |c| c.budget_bytes),
                render_queue: self.jobs.len() + self.ready.len(),
                render_items: self.slots.len(),
                textures: renderer.texture_count(),
                gpu: renderer.gpu_memory(),
                geometry_limit: self.gpu.geometry_limit(),
                texture_limit: self.gpu.texture_limit(),
                models_evicted: self.gpu.models_evicted,
                model_bytes_evicted: self.gpu.model_bytes_evicted,
            };
            self.stats.show(ctx, &info, &self.prof);
        }
        self.info
            .show(ctx, &mut self.sel, &mut self.input.mouse_select);
        let (cache, world) = match &self.state {
            State::Ready { cache, world } => (Some(cache.clone()), Some(&**world)),
            _ => (None, None),
        };
        let ev = self.search.show(ctx, cache.as_ref(), || {
            world.map(|w| w.loaded_ymaps()).unwrap_or_default()
        });
        match ev {
            Some(search::SearchEvent::GoTo(p, r)) => {
                self.viewport.camera.go_to_bounds(p, (r * 2.0).max(5.0));
            }
            Some(search::SearchEvent::Markers(m, to_text)) => {
                for (p, n) in m {
                    self.input.markers.add(p, &n, to_text);
                }
            }
            None => {}
        }
    }

    /// Draw the world view.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        renderer: Option<&mut Renderer>,
        manager: Option<Arc<RpfManager>>,
        generation: u64,
        settings: &mut Settings,
        toasts: &mut Toasts,
    ) {
        let t0 = Instant::now();
        // Frames per second over half a second of consecutive frames. The view
        // only repaints when something changes, so the idle gaps between
        // repaints are left out; otherwise an idle view would read as slow.
        if let Some(prev) = self.fps_start {
            let dt = t0.duration_since(prev).as_secs_f32();
            if dt < 0.1 {
                self.fps_frames += 1;
                self.fps_time += dt;
            }
            if self.fps_time >= 0.5 {
                self.fps = self.fps_frames as f32 / self.fps_time;
                self.fps_frames = 0;
                self.fps_time = 0.0;
            }
        }
        self.fps_start = Some(t0);
        let ctx = ui.ctx().clone();
        let Some(renderer) = renderer else {
            ui.label("3D rendering is not available (no wgpu device).");
            return;
        };
        if !self.hour_restored {
            self.hour_restored = true;
            if settings.controls.save_time_of_day
                && let Some(h) = settings.controls.saved_hour
            {
                self.options.hour = h.rem_euclid(24.0);
            }
        }
        if self.generation != generation {
            self.reset(Some(renderer));
            self.generation = generation;
            self.options.lod_mult = settings.lod_multiplier.clamp(0.1, 5.0);
            if let Some(p) = settings.world_camera {
                self.teleport(Vec3::from_array(p));
            }
        }
        // state transitions
        if let State::Loading(p) = &mut self.state
            && let Some(r) = p.poll()
        {
            self.state = match r {
                Ok((cache, world)) => {
                    self.dlc_names = cache.dlc_names();
                    toasts.info(format!("world ready (DLC level: {})", cache.selected_dlc()));
                    State::Ready { cache, world }
                }
                Err(e) => {
                    toasts.error(format!("world: {e}"));
                    State::Failed(e)
                }
            };
        }
        match (&self.state, &manager) {
            (State::Idle, Some(m)) => {
                let m = m.clone();
                self.start(&ctx, m, settings);
            }
            (State::Idle, None) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.heading("World view");
                    ui.label("Load the game folder first (File → Settings).");
                });
                return;
            }
            (State::Loading(_), _) => {
                let s = self.status.lock().clone();
                super::viewers::spinner(ui, &format!("Loading world: {s}"));
                return;
            }
            (State::Failed(e), _) => {
                let e = e.clone();
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        format!("World loading failed: {e}"),
                    );
                    if ui.button("Retry").clicked() {
                        self.state = State::Idle;
                    }
                });
                return;
            }
            _ => {}
        }

        if std::mem::take(&mut self.panel.restart_world) {
            // DLC level changed: rebuild the world with the new settings
            self.reset(Some(renderer));
            ctx.request_repaint();
            return;
        }
        let mut laps = stats::Laps::default();
        self.gpu.apply(settings);
        self.panel_apply(&ctx, settings);
        self.panel_apply_renderer(renderer, toasts);
        self.frame += 1;
        laps.lap("panel");
        self.poll_conversions(renderer, &mut laps);
        self.viewport.options.sun_dir = sun_direction(self.options.hour);
        if let State::Ready { cache, .. } = &self.state {
            let cache = cache.clone();
            let dt = ctx.input(|i| i.stable_dt);
            self.env
                .update(&ctx, renderer, &cache, dt, &mut self.options.hour);
        }
        laps.lap("environment");
        self.build_scene(&ctx, renderer, &mut laps);
        self.selection_frame(renderer);
        laps.lap("selection");

        // status bar (WorldForm StatusStrip: StatusLabel, MousedLabel, StatsLabel)
        if self.panel.opts.status_bar {
            let stats_text = format!(
                "Drawn: {} geom, Loaded: {} dr, {} tx, Vram: {}, Fps: {}",
                self.scene.instances.len(),
                self.slots.len(),
                renderer.texture_count(),
                stats::format_bytes(renderer.gpu_memory().total() as usize),
                self.fps.round() as i64
            );
            let status_text = "World loaded";
            let moused = self.sel.hover_name().unwrap_or("").to_string();
            egui::Panel::bottom("world_status").show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut open_stats = false;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        open_stats = ui
                            .add(egui::Label::new(&stats_text).sense(egui::Sense::click()))
                            .on_hover_text("Double click for the performance statistics")
                            .double_clicked();
                        ui.separator();
                        ui.add(egui::Label::new(&moused).truncate());
                        ui.separator();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(status_text).truncate());
                        });
                    });
                    if open_stats {
                        self.stats.open = true;
                    }
                });
            });
        }
        laps.lap("status bar");
        if self.panel.visible {
            egui::Panel::right("world_side")
                .resizable(true)
                .default_size(300.0)
                .min_size(220.0)
                .show(ui, |ui| {
                    self.tool_panel(ui, Some(&*renderer), settings, toasts)
                });
        }
        laps.lap("tool panel");
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.input
                .pre_frame(ui.ctx(), &mut self.viewport, &settings.controls);
            laps.lap("input");
            let out = self.viewport.show(ui, renderer, &self.scene);
            laps.lap("viewport (render)");
            let sz = out.rect.size();
            if sz.y > 1.0 {
                self.aspect = sz.x / sz.y;
            }
            let ev = self
                .input
                .post_frame(ui, &out, &mut self.viewport, &mut settings.controls);
            self.sel.apply_actions(&ev.actions);
            self.panel_actions(&ev.actions);
            self.panel_right_drag(&ctx, &out);
            if self.input.show_toolbar {
                self.toolbar_ui(ui, out.rect, settings);
            }
            if !self.panel.visible {
                self.panel_show_button(&ctx, out.rect);
            }
            self.ped_frame(&ctx, &ev.actions);
            self.input.widget_dragging = self.sel.widget.is_dragging();
            self.view_in = selection::ViewInput::from_output(&out);
            self.view_in.clicked_ray = ev.select_ray;
        });
        laps.lap("toolbar + input");
        self.tool_windows(&ctx, renderer);
        if settings.world_panel != self.panel.opts {
            settings.world_panel = self.panel.opts.clone();
        }
        if settings.controls.save_position {
            // CodeWalker saves the camera entity (pivot) position as StartPosition
            settings.world_camera = Some(self.viewport.camera.target.to_array());
        }
        if settings.controls.save_time_of_day {
            settings.controls.saved_hour = Some(self.options.hour);
        }
        // keep streaming while work is pending
        if !self.jobs.is_empty() || !self.ready.is_empty() {
            ctx.request_repaint();
        } else if let State::Ready { cache, world } = &self.state
            && (cache.stats().pending > 0 || world.is_building())
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        laps.lap("tool windows");
        self.prof
            .record(laps.out, &renderer.timings, renderer.stats);
        self.last_frame_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_is_up_at_noon() {
        assert!(sun_direction(12.0).z > 0.5);
        assert!(sun_direction(0.0).z < 0.3);
    }

    #[test]
    fn frustum_contains_point_in_front() {
        let cam = cw_render::Camera::fly(Vec3::ZERO, 0.0, 0.0);
        let p = frustum_planes(&cam.view_proj(1.5));
        let ahead = cam.forward() * 10.0;
        assert!(p.iter().all(|pl| pl.truncate().dot(ahead) + pl.w >= 0.0));
        let behind = -cam.forward() * 10.0;
        assert!(p.iter().any(|pl| pl.truncate().dot(behind) + pl.w < 0.0));
    }
}
