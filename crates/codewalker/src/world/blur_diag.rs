//! Real data diagnostic of blurry world areas (`GTA_FOLDER`; run with
//! `cargo test --release -p codewalker blur_diag -- --ignored --nocapture`).
//!
//! Flies a downtown path (Legion Square -> Pillbox Hill -> Vinewood Blvd) at street and rooftop
//! height with the user's settings (`%APPDATA%/codewalker-rs/settings.json`: DLC level, mods, HD
//! textures, "wait for children") through the world view's own pipeline: one `World` for the
//! whole flight, `visible_entities_with` with the app's "model ready" rule, slots keyed like
//! `WorldView::slots`, conversions through `convert_world_drawable_ex` with the app's
//! `known_textures` set and a GPU texture cache that keeps the first upload of a key like
//! `Renderer::resolve_texture`. It records
//! - every conversion failure with its reason and the drawable's geometries,
//! - every HD texture dictionary that could not be loaded,
//! - every drawn texture that came from a non-HD dictionary although an HD dictionary of the
//!   archetype has it, and every texture whose GPU copy (first upload of its key) is smaller than
//!   the texture the model asked for,
//! - cache memory over the flight.
//!
//! `CW_HEADLESS_DIR` also renders the photo cameras with the flight's renderer state
//! (`blur_<label>.png`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use cw_core::JenkIndex;
use cw_world::{
    CacheOptions, DrawableRef, GameFileCache, LoadState, LodLevel, VisibilityOptions,
    VisibleEntity, World,
};
use glam::Vec3;
use parking_lot::RwLock;

use super::drawable_name;
use crate::convert::{shader_name, shader_textures, texture_key};

fn name(h: u32) -> String {
    JenkIndex::global().name_or_hex(h)
}

/// The cache as the app builds it from the user's settings.
fn app_cache() -> Option<(Arc<GameFileCache>, crate::settings::Settings)> {
    let settings = crate::settings::Settings::load();
    let folder = std::env::var("GTA_FOLDER").ok().or_else(|| {
        settings
            .game_folder
            .as_ref()
            .map(|p| p.display().to_string())
    })?;
    let keys = cw_crypto::GtaKeys::load_for_game(&folder, false, None).ok()?;
    let opts = cw_rpf::manager::RpfManagerOptions {
        enable_mods: settings.enable_mods,
        keys: Some(keys),
        build_jenk_index: true,
        extended_jenk_index: true,
        ..Default::default()
    };
    let rpf = Arc::new(cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).ok()?);
    let dlc = std::env::var("CW_DLC")
        .ok()
        .unwrap_or_else(|| settings.dlc_level.clone());
    let copts = CacheOptions {
        dlc_level: (!dlc.is_empty()).then_some(dlc),
        enable_mods: settings.enable_mods,
        enable_dlc: settings.world_panel.enable_dlc,
        ..Default::default()
    };
    println!(
        "settings: dlc {:?} mods {} dlc on {} hd textures {} wait for children {} max lod {} lod mult {}",
        copts.dlc_level,
        copts.enable_mods,
        copts.enable_dlc,
        settings.world_panel.hd_textures,
        settings.world_panel.wait_for_children,
        settings.world_panel.max_lod,
        settings.lod_multiplier
    );
    let cache = Arc::new(GameFileCache::new(rpf, copts));
    cache.init(|_| {});
    println!("selected DLC: {}", cache.selected_dlc());
    super::materials::set_hd_textures(settings.world_panel.hd_textures);
    // CW_PROXIES=1 draws proxy models like the code before the fix did
    super::materials::set_show_proxies(
        settings.world_panel.show_proxies || std::env::var("CW_PROXIES").is_ok(),
    );
    Some((cache, settings))
}

enum SimState {
    Ready,
    Failed,
}

struct SimSlot {
    archetype: u32,
    state: SimState,
    last_used: u64,
    model: Option<cw_render::ModelId>,
}

/// What the GPU texture cache holds for a key: `(width, height, levels)` of the first upload.
type GpuTextures = HashMap<u64, (u32, u32, usize)>;

#[derive(Default)]
struct Report {
    failures: BTreeMap<String, (usize, String)>,
    hd_unloadable: BTreeMap<String, String>,
    /// `(archetype, texture)` -> description
    sd_although_hd: BTreeMap<(String, String), String>,
    /// `(archetype, texture)` -> description
    stale_gpu: BTreeMap<(String, String), String>,
    memory: Vec<(Vec3, usize, usize)>,
    conversions: usize,
}

struct Sim {
    cache: Arc<GameFileCache>,
    world: World,
    opts: VisibilityOptions,
    slots: HashMap<(usize, usize), SimSlot>,
    known: Arc<RwLock<HashSet<u64>>>,
    gpu: GpuTextures,
    frame: u64,
    report: Report,
    max_jobs: usize,
    /// Headless renderer fed like the app's (`CW_HEADLESS_DIR`).
    renderer: Option<cw_render::Renderer>,
}

impl Sim {
    /// One app frame at `cam`: select, convert what is new (at most `max_jobs`), "upload".
    /// Returns the entities drawn this frame and the number of conversions started.
    fn frame(&mut self, cam: Vec3) -> (Vec<VisibleEntity>, usize) {
        self.frame += 1;
        self.cache.begin_frame();
        self.world.update(cam);
        let slots = &self.slots;
        let ready = |e: &VisibleEntity| {
            e.drawable.as_ref().is_some_and(|d| {
                slots
                    .get(&d.id())
                    .is_some_and(|s| s.archetype == e.archetype_hash)
            })
        };
        let vis = self.world.visible_entities_with(cam, &self.opts, &ready);
        let mut todo: Vec<VisibleEntity> = Vec::new();
        let mut queued = HashSet::new();
        let mut drawn = Vec::new();
        for e in &vis {
            let Some(dr) = &e.drawable else { continue };
            let id = dr.id();
            match self.slots.get_mut(&id) {
                Some(s) if s.archetype == e.archetype_hash => {
                    s.last_used = self.frame;
                    if matches!(s.state, SimState::Ready) {
                        drawn.push(e.clone());
                    }
                }
                _ => {
                    if todo.len() < self.max_jobs && queued.insert(id) {
                        todo.push(e.clone());
                    }
                }
            }
        }
        let n = todo.len();
        let known = self.known.clone();
        let cache = self.cache.clone();
        let supports_bc = self.renderer.as_ref().is_none_or(|r| r.supports_bc());
        let extras = self.renderer.is_some();
        let results: Vec<_> = {
            use rayon::prelude::*;
            todo.par_iter()
                .map(|e| {
                    let dr = e.drawable.as_ref().expect("filtered");
                    let r = super::convert_world_drawable_ex(
                        &cache,
                        dr,
                        e.archetype_hash,
                        e.archetype.texture_dict(),
                        supports_bc,
                        &known,
                        extras,
                    );
                    (e, r)
                })
                .collect()
        };
        for (e, r) in results {
            let dr = e.drawable.as_ref().expect("filtered");
            self.report.conversions += 1;
            let mut model_id = None;
            let state = match r {
                Ok((model, keys, _, mex)) => {
                    // the renderer keeps the first upload of a key
                    for m in &model.meshes {
                        for t in [&m.material.diffuse, &m.material.normal]
                            .into_iter()
                            .flatten()
                        {
                            if let Some(k) = t.key
                                && !t.mips.is_empty()
                            {
                                self.gpu
                                    .entry(k)
                                    .or_insert((t.width, t.height, t.mips.len()));
                            }
                        }
                    }
                    self.known.write().extend(keys);
                    if let Some(r) = &mut self.renderer {
                        model_id = Some(r.upload_model_with_extras(&model, mex));
                    }
                    self.check_textures(e);
                    SimState::Ready
                }
                Err(err) => {
                    let key = format!(
                        "{} (archetype {}, ymap {}, {:?})",
                        drawable_name(dr),
                        name(e.archetype_hash),
                        name(e.ymap_hash),
                        e.lod_level
                    );
                    let ent = self
                        .report
                        .failures
                        .entry(key)
                        .or_insert_with(|| (0, format!("{err}: {}", describe_geometries(dr))));
                    ent.0 += 1;
                    SimState::Failed
                }
            };
            let old = self.slots.insert(
                dr.id(),
                SimSlot {
                    archetype: e.archetype_hash,
                    state,
                    last_used: self.frame,
                    model: model_id,
                },
            );
            if let (Some(r), Some(m)) = (&mut self.renderer, old.and_then(|o| o.model)) {
                r.remove_model(m);
            }
        }
        // the app's model eviction (MAX_MODELS)
        if self.slots.len() > super::MAX_MODELS {
            let cutoff = self.frame.saturating_sub(300);
            let renderer = &mut self.renderer;
            self.slots.retain(|_, s| {
                let keep = s.last_used >= cutoff;
                if !keep && let (Some(r), Some(m)) = (renderer.as_mut(), s.model) {
                    r.remove_model(m);
                }
                keep
            });
        }
        (drawn, n)
    }

    /// Run frames at `cam` until nothing new is converted for a few frames.
    fn settle(&mut self, cam: Vec3, max_frames: usize) -> Vec<VisibleEntity> {
        let mut quiet = 0;
        let mut drawn = Vec::new();
        for _ in 0..max_frames {
            let (d, n) = self.frame(cam);
            drawn = d;
            if n == 0 && self.cache.stats().pending == 0 {
                quiet += 1;
                if quiet > 3 {
                    break;
                }
            } else {
                quiet = 0;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let st = self.cache.stats();
        self.report.memory.push((cam, st.used_bytes, st.files));
        drawn
    }

    /// Texture provenance of a converted entity.
    fn check_textures(&mut self, e: &VisibleEntity) {
        let Some(dr) = &e.drawable else { return };
        let Some(group) = super::drawable_shader_group(dr) else {
            return;
        };
        let txd = e.archetype.texture_dict();
        let set = super::world_texture_set(&self.cache, Some(group), e.archetype_hash, txd);
        // HD dictionaries of the archetype (asset, dictionary and parents)
        let mut hd: Vec<u32> = Vec::new();
        let mut cands = vec![e.archetype.asset_hash(), e.archetype_hash];
        if txd != 0 {
            cands.extend(self.cache.texture_chain(txd));
        }
        for c in cands {
            if let Some(h) = self.cache.hd_txd_hash(c)
                && h != c
                && !hd.contains(&h)
            {
                hd.push(h);
            }
        }
        let mut hd_dicts = Vec::new();
        for h in &hd {
            match self.cache.load_ytd(*h) {
                LoadState::Loaded(d) => hd_dicts.push((*h, d)),
                other => {
                    let why = match other {
                        LoadState::Missing => "missing from the index".to_string(),
                        LoadState::Error(e) => format!("error {e}"),
                        LoadState::Pending => "pending".into(),
                        LoadState::Loaded(_) => unreachable!(),
                    };
                    self.report
                        .hd_unloadable
                        .insert(name(*h), format!("{why} (for {})", name(e.archetype_hash)));
                }
            }
        }
        for sh in &group.shaders {
            for (p, t, h) in shader_textures(sh) {
                let Some((dh, tex)) = set.find(&t, h) else {
                    continue;
                };
                let th = if tex.name_hash != 0 { tex.name_hash } else { h };
                let key = texture_key(dh, th);
                let is_hd = hd.contains(&dh);
                if !is_hd
                    && let Some((hh, ht)) = hd_dicts
                        .iter()
                        .find_map(|(hh, d)| d.find(h).map(|x| (*hh, x)))
                {
                    self.report.sd_although_hd.insert(
                        (name(e.archetype_hash), t.clone()),
                        format!(
                            "{p}: used {}x{} from {}, HD {}x{} in {}",
                            tex.width,
                            tex.height,
                            name(dh),
                            ht.width,
                            ht.height,
                            name(hh)
                        ),
                    );
                }
                if let Some(&(gw, gh, gl)) = self.gpu.get(&key)
                    && (gw < tex.width as u32 || gh < tex.height as u32)
                {
                    self.report.stale_gpu.insert(
                        (name(e.archetype_hash), t.clone()),
                        format!(
                            "{p}: key {key:016x} ({}) on GPU {gw}x{gh} ({gl} mips), wanted {}x{}",
                            name(dh),
                            tex.width,
                            tex.height
                        ),
                    );
                }
            }
        }
    }
}

impl Sim {
    /// Render the entities drawn at `pos` with the flight's GPU state (`blur_<label>_<mode>.png`).
    fn render(
        &mut self,
        drawn: &[VisibleEntity],
        label: &str,
        pos: Vec3,
        yaw: f32,
        pitch: f32,
        modes: &[(&str, cw_render::RenderMode)],
    ) {
        let Some(dir) = std::env::var("CW_HEADLESS_DIR").ok() else {
            return;
        };
        let Some(r) = self.renderer.as_mut() else {
            return;
        };
        let mut scene = cw_render::Scene::default();
        for e in drawn {
            let Some(dr) = &e.drawable else { continue };
            if let Some(s) = self.slots.get(&dr.id())
                && s.archetype == e.archetype_hash
                && let Some(m) = s.model
            {
                scene
                    .instances
                    .push(cw_render::Instance::new(m, e.world_matrix));
            }
        }
        let (w, h) = (1000u32, 640u32);
        let mut cam = cw_render::Camera::fly(pos, yaw, pitch);
        cam.fov_y = 1.0;
        for (mname, mode) in modes {
            let target = r.create_target(w, h);
            r.render(
                &target,
                &cam,
                &scene,
                &cw_render::ViewOptions {
                    show_grid: false,
                    vertex_colours: true,
                    render_mode: *mode,
                    ..Default::default()
                },
            );
            let px = r.read_pixels(&target);
            let path = format!("{dir}/blur_{label}_{mname}.png");
            image::save_buffer(&path, &px, w, h, image::ColorType::Rgba8).expect("png");
            println!("wrote {path}");
        }
    }
}

impl Sim {
    /// Entities drawn under pixel `(x, y)` of a 1000x640 photo (model bounds hit by the ray),
    /// nearest first, with their geometries' shaders and diffuse textures.
    fn probe(&self, drawn: &[VisibleEntity], pos: Vec3, yaw: f32, pitch: f32, px: (f32, f32)) {
        let Some(r) = self.renderer.as_ref() else {
            return;
        };
        let mut cam = cw_render::Camera::fly(pos, yaw, pitch);
        cam.fov_y = 1.0;
        let ray = cam.screen_ray(glam::Vec2::new(px.0, px.1), glam::Vec2::new(1000.0, 640.0));
        let mut hits = Vec::new();
        for e in drawn {
            let Some(dr) = &e.drawable else { continue };
            let Some(m) = self.slots.get(&dr.id()).and_then(|s| s.model) else {
                continue;
            };
            if r.model_info(m).is_none_or(|i| i.meshes == 0) {
                continue;
            }
            let Some(b) = r.model_aabb(m) else { continue };
            let inv = e.world_matrix.inverse();
            let o = inv.transform_point3(ray.origin);
            let d = inv.transform_vector3(ray.dir);
            let (mut t0, mut t1) = (0.0f32, f32::MAX);
            for k in 0..3 {
                let (a, bb) = ((b.min[k] - o[k]) / d[k], (b.max[k] - o[k]) / d[k]);
                t0 = t0.max(a.min(bb));
                t1 = t1.min(a.max(bb));
            }
            if t0 <= t1 {
                hits.push((t0 * d.length() / ray.dir.length(), e));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        println!("  probe {px:?}: {} hits", hits.len());
        for (t, e) in hits.iter().take(8) {
            let dr = e.drawable.as_ref().expect("drawn");
            let txd = e.archetype.texture_dict();
            println!(
                "    {:.0} m {:?} {} [{}] txd {} hd {:?}",
                t,
                e.lod_level,
                name(e.archetype_hash),
                name(e.ymap_hash),
                name(txd),
                self.cache.hd_txd_hash(txd).map(name)
            );
            let group = super::drawable_shader_group(dr);
            let set = super::world_texture_set(&self.cache, group, e.archetype_hash, txd);
            let Some(base) = dr.base() else { continue };
            let models = crate::convert::LODS
                .iter()
                .map(|l| base.models_for_lod(*l))
                .find(|m| !m.is_empty())
                .unwrap_or(&[]);
            for m in models {
                for g in &m.geometries {
                    let Some(sh) = group.and_then(|gr| gr.shaders.get(g.shader_id as usize)) else {
                        continue;
                    };
                    let mut texs = Vec::new();
                    for (p, t, h) in shader_textures(sh) {
                        let f = set
                            .find(&t, h)
                            .map(|(dh, x)| format!("{}x{} {}", x.width, x.height, name(dh)))
                            .unwrap_or_else(|| "missing".into());
                        texs.push(format!("{p}={t} ({f})"));
                    }
                    let mask = sh
                        .parameters_list
                        .vector_by_name("DirtDecalMask")
                        .map(|v| format!(" DirtDecalMask {v}"))
                        .unwrap_or_default();
                    println!(
                        "      {} bucket {}{mask}: {}",
                        shader_name(sh),
                        sh.render_bucket,
                        texs.join(", ")
                    );
                }
            }
        }
    }
}

/// Midday environment like `lod_diag::street_level_render`.
fn set_environment(r: &mut cw_render::Renderer, cache: &GameFileCache) {
    use cw_world::timecycle::Timecycle;
    use cw_world::weather::{GlobalLights, LightingOptions, Weather};
    let rpf = cache.rpf().clone();
    let (Some(mut tc), Some(mut weather)) = (Timecycle::load(&rpf), Weather::load(&rpf, true))
    else {
        return;
    };
    weather.set_next_weather("EXTRASUNNY");
    weather.current_weather_type = weather.next_weather_type;
    tc.set_time(13.0);
    weather.update(0.0, &tc);
    let lights = GlobalLights::compute(&tc, &weather, 13.0, &LightingOptions::default());
    let eo = super::env_panel::EnvOptions::default();
    let env = super::env_panel::build_environment(&weather.current_values, &lights, &eo);
    r.set_environment(Some(env));
}

/// Shader, vertex count and decode result of every geometry of every LOD.
fn describe_geometries(dr: &DrawableRef) -> String {
    let Some(base) = dr.base() else {
        return "no base".into();
    };
    let group = super::drawable_shader_group(dr);
    let mut out = Vec::new();
    for (li, lod) in crate::convert::LODS.iter().enumerate() {
        let models = base.models_for_lod(*lod);
        if models.is_empty() {
            continue;
        }
        let mut gs = Vec::new();
        for m in models {
            for g in &m.geometries {
                let sn = group
                    .and_then(|gr| gr.shaders.get(g.shader_id as usize))
                    .map(shader_name)
                    .unwrap_or_else(|| format!("shader #{} missing", g.shader_id));
                let d = match g.decode_mesh() {
                    Ok(m) => format!("{} verts", m.positions.len()),
                    Err(e) => format!("decode error {e}"),
                };
                gs.push(format!("{sn} {d}"));
            }
        }
        out.push(format!("lod{li} [{}]", gs.join(", ")));
    }
    if out.is_empty() {
        "no models in any LOD".into()
    } else {
        out.join(" ")
    }
}

/// Points every `step` metres along the waypoints.
fn path(points: &[Vec3], step: f32) -> Vec<Vec3> {
    let mut out = Vec::new();
    for w in points.windows(2) {
        let d = w[1] - w[0];
        let n = (d.length() / step).ceil().max(1.0) as usize;
        for i in 0..n {
            out.push(w[0] + d * (i as f32 / n as f32));
        }
    }
    if let Some(l) = points.last() {
        out.push(*l);
    }
    out
}

/// Photo cameras: `(label, position, yaw, pitch)`.
fn photo_cams() -> Vec<(&'static str, Vec3, f32, f32)> {
    use std::f32::consts::{FRAC_PI_2, PI};
    vec![
        ("legion_top", Vec3::new(195.0, -935.0, 110.0), 0.0, -1.45),
        // the user's saved camera (Vespucci canals)
        ("user_top", Vec3::new(-1020.0, -1425.0, 90.0), 0.0, -1.45),
        ("user_n", Vec3::new(-1020.0, -1425.0, 35.0), 0.0, -0.25),
        (
            "user_e",
            Vec3::new(-1020.0, -1425.0, 35.0),
            FRAC_PI_2,
            -0.25,
        ),
        ("user_s", Vec3::new(-1020.0, -1425.0, 35.0), PI, -0.25),
        (
            "user_w",
            Vec3::new(-1020.0, -1425.0, 35.0),
            3.0 * FRAC_PI_2,
            -0.25,
        ),
        (
            "legion_street",
            Vec3::new(200.0, -900.0, 36.0),
            FRAC_PI_2,
            -0.15,
        ),
        ("pillbox_top", Vec3::new(60.0, -750.0, 130.0), 0.0, -1.45),
        ("pillbox_facade", Vec3::new(30.0, -800.0, 70.0), 0.9, -0.1),
        (
            "vinewood_street",
            Vec3::new(300.0, 180.0, 112.0),
            2.8,
            -0.15,
        ),
        ("vinewood_top", Vec3::new(300.0, 180.0, 190.0), 0.0, -1.45),
    ]
}

fn flight_points(rooftop: bool) -> Vec<Vec3> {
    // Legion Square -> Pillbox Hill -> Alta St -> Vinewood Blvd
    let z = |street: f32| if rooftop { street + 90.0 } else { street + 8.0 };
    vec![
        Vec3::new(195.0, -935.0, z(30.0)),
        Vec3::new(60.0, -750.0, z(32.0)),
        Vec3::new(240.0, -650.0, z(30.0)),
        Vec3::new(260.0, -300.0, z(45.0)),
        Vec3::new(300.0, 0.0, z(70.0)),
        Vec3::new(300.0, 180.0, z(104.0)),
    ]
}

#[test]
#[ignore = "needs GTA_FOLDER (or the game folder of the settings)"]
fn downtown_flight() {
    let Some((cache, settings)) = app_cache() else {
        return;
    };
    let po = &settings.world_panel;
    let opts = VisibilityOptions {
        lod_dist_mult: settings.lod_multiplier.clamp(0.1, 5.0),
        show_timed: po.show_timed_entities,
        always_show_timed: po.timed_always,
        show_proxies: po.show_proxies,
        show_scripted_ymaps: po.show_scripted_ymaps,
        max_lod: super::tool_panel::max_lod_level(po.max_lod),
        wait_for_children: po.wait_for_children,
        ..Default::default()
    };
    let mut sim = Sim {
        world: World::new(cache.clone()),
        cache: cache.clone(),
        opts,
        slots: HashMap::new(),
        known: Arc::new(RwLock::new(HashSet::new())),
        gpu: HashMap::new(),
        frame: 0,
        report: Report::default(),
        max_jobs: 24,
        renderer: std::env::var("CW_HEADLESS_DIR")
            .is_ok()
            .then(super::lod_diag::headless)
            .flatten(),
    };
    if let Some(r) = sim.renderer.as_mut() {
        set_environment(r, &cache);
    }
    let user_mode = super::tool_panel::render_mode_of(po.render_mode).unwrap_or_default();
    let modes = [
        ("user", user_mode),
        ("default", cw_render::RenderMode::Default),
    ];
    let step: f32 = std::env::var("CW_STEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40.0);
    let t0 = std::time::Instant::now();
    for rooftop in [false, true] {
        for p in path(&flight_points(rooftop), step) {
            // a flying camera: a few frames per position, not settled
            for _ in 0..4 {
                sim.frame(p);
            }
            let st = cache.stats();
            sim.report.memory.push((p, st.used_bytes, st.files));
        }
    }
    let mut photos = Vec::new();
    let only = std::env::var("CW_ONLY").ok();
    for (label, pos, yaw, pitch) in photo_cams() {
        if only
            .as_ref()
            .is_some_and(|o| !o.split(',').any(|x| x == label))
        {
            continue;
        }
        let drawn = sim.settle(pos, 400);
        sim.render(&drawn, label, pos, yaw, pitch, &modes);
        for pr in std::env::var("CW_PROBE").unwrap_or_default().split(';') {
            let Some((l, xy)) = pr.split_once(':') else {
                continue;
            };
            let v: Vec<f32> = xy
                .split(',')
                .filter_map(|x| x.trim().parse().ok())
                .collect();
            if l == label && v.len() == 2 {
                sim.probe(&drawn, pos, yaw, pitch, (v[0], v[1]));
            }
        }
        let lods = drawn
            .iter()
            .filter(|e| !matches!(e.lod_level, LodLevel::Hd | LodLevel::OrphanHd))
            .count();
        // proxy models and colour-less decals that end up in the drawn models
        let (mut proxy_ents, mut proxy_geoms, mut dirt, mut hidden_decals) = (0, 0, 0, 0);
        for e in &drawn {
            let Some(dr) = &e.drawable else { continue };
            let Some(base) = dr.base() else { continue };
            let group = super::drawable_shader_group(dr);
            let high = crate::convert::LODS
                .iter()
                .map(|l| base.models_for_lod(*l))
                .find(|m| !m.is_empty())
                .unwrap_or(&[]);
            let p: usize = high
                .iter()
                .filter(|m| super::materials::is_proxy_model(m))
                .map(|m| m.geometries.len())
                .sum();
            if p > 0 && super::materials::show_proxies() {
                proxy_ents += 1;
                proxy_geoms += p;
            }
            for g in high.iter().flat_map(|m| m.geometries.iter()) {
                let sn = group
                    .and_then(|gr| gr.shaders.get(g.shader_id as usize))
                    .map(shader_name)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if sn == "decal_dirt" {
                    dirt += 1;
                } else if super::materials::shader_not_drawn(&sn) && sn.contains("decal") {
                    hidden_decals += 1;
                }
            }
        }
        println!(
            "photo {label} {pos}: {} drawn ({lods} LOD/SLOD), proxy models drawn: {proxy_geoms} geometries in {proxy_ents} entities, decal_dirt geometries {dirt}, normal/spec-only decal geometries {hidden_decals}",
            drawn.len()
        );
        photos.push((label, drawn.len()));
    }
    let r = &sim.report;
    println!(
        "\n{} conversions in {:.0}s, {} slots",
        r.conversions,
        t0.elapsed().as_secs_f32(),
        sim.slots.len()
    );
    println!("\n== conversion failures: {}", r.failures.len());
    for (k, (n, why)) in &r.failures {
        println!("  {n}x {k}: {why}");
    }
    println!(
        "\n== HD dictionaries that could not be loaded: {}",
        r.hd_unloadable.len()
    );
    for (k, v) in r.hd_unloadable.iter().take(40) {
        println!("  {k}: {v}");
    }
    println!(
        "\n== textures from non-HD dictionaries although an HD one has them: {}",
        r.sd_although_hd.len()
    );
    for ((a, t), v) in r.sd_although_hd.iter().take(40) {
        println!("  {a} {t}: {v}");
    }
    println!(
        "\n== textures whose GPU copy is smaller than wanted: {}",
        r.stale_gpu.len()
    );
    for ((a, t), v) in r.stale_gpu.iter().take(40) {
        println!("  {a} {t}: {v}");
    }
    let max = r.memory.iter().map(|m| m.1).max().unwrap_or(0);
    println!(
        "\n== cache memory: max {} MB of {} MB; samples {:?}",
        max >> 20,
        cache.stats().budget_bytes >> 20,
        r.memory
            .iter()
            .step_by((r.memory.len() / 12).max(1))
            .map(|m| (m.1 >> 20, m.2))
            .collect::<Vec<_>>()
    );
}
