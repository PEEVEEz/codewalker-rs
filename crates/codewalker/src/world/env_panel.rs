//! Environment of the world view: time of day, weather, region, clouds, sky and lighting toggles
//! (CodeWalker's WorldForm options: "Time of day", "Pause time", weather / region / clouds combos,
//! "Skydome", "Shadows", "HDR rendering", "Natural / Artificial ambient light", ...).
//!
//! The data (timecycle, weather, clouds) is loaded on a worker through the cache's RPF manager;
//! each frame [`EnvPanel::update`] advances the time, evaluates the timecycle / weather and hands a
//! [`cw_render::Environment`] to the renderer.

use std::sync::Arc;

use cw_render::{Environment, Renderer, egui};
use cw_world::clouds::Clouds;
use cw_world::timecycle::Timecycle;
use cw_world::weather::{GlobalLights, LightingOptions, Weather, WeatherValues};
use cw_world::{GameFileCache, LoadState};
use glam::{Vec2, Vec3};

use crate::game::Pending;

/// Starfield texture of `skydome.ytd` (hash of `starfield`).
const STARFIELD_HASH: u32 = 1064311147;
/// Moon texture of `skydome.ytd` (hash of `moon-new`).
const MOON_HASH: u32 = 234339206;

/// Options of the environment (CodeWalker labels and defaults where they apply).
#[derive(Clone, Debug)]
pub struct EnvOptions {
    /// "Skydome".
    pub skydome: bool,
    /// "Shadows": cascaded shadow maps of the sun / moon light (CodeWalker default on).
    pub shadows: bool,
    /// "HDR rendering": HDR light intensities, tone mapping with eye adaptation and bloom
    /// (CodeWalker default on).
    pub hdr: bool,
    /// "Natural ambient light".
    pub natural_ambient: bool,
    /// "Artificial ambient light".
    pub artificial_ambient: bool,
    /// "Deferred shading": point / spot lights given to `Renderer::set_deferred_lights` are drawn
    /// (CodeWalker default on).
    pub deferred: bool,
    /// Draw the moon.
    pub moon: bool,
    /// Apply the timecycle lighting to the world (off keeps the renderer's simple lighting).
    pub timecycle_lighting: bool,
    /// "Pause time".
    pub pause_time: bool,
    /// "Time speed": game hours per real second.
    pub time_speed: f32,
    /// Selected weather type.
    pub weather: String,
    /// Selected region (`GLOBAL` / `URBAN`).
    pub region: String,
    /// Selected clouds ("None", or a cloud hat fragment name; CodeWalker default `contrails`).
    pub clouds: String,
    /// Light direction override ("Control light direction").
    pub control_light_dir: bool,
    /// Light direction azimuth, degrees.
    pub light_dir_x: f32,
    /// Light direction elevation, degrees.
    pub light_dir_y: f32,
}

impl Default for EnvOptions {
    fn default() -> Self {
        Self {
            skydome: true,
            shadows: true,
            hdr: true,
            natural_ambient: true,
            artificial_ambient: true,
            deferred: true,
            moon: true,
            timecycle_lighting: true,
            pause_time: true,
            time_speed: 0.2,
            weather: "EXTRASUNNY".into(),
            region: "GLOBAL".into(),
            clouds: "contrails".into(),
            control_light_dir: false,
            light_dir_x: 0.0,
            light_dir_y: 45.0,
        }
    }
}

/// Loaded environment data.
struct EnvData {
    timecycle: Timecycle,
    weather: Weather,
    clouds: Clouds,
}

enum Data {
    Unloaded,
    Loading(Pending<EnvData>),
    Ready(Box<EnvData>),
    #[allow(dead_code)] // kept for parity/state; not read yet
    Failed(String),
}

/// State of the environment: options, data and the sky textures.
pub struct EnvPanel {
    /// Options (edited by the UI).
    pub options: EnvOptions,
    data: Data,
    sky_textures: SkyTextures,
    wind: Vec2,
    cloud_names: Vec<String>,
    /// Real cloud layers (clouds_glue.rs).
    cloud_glue: super::clouds_glue::CloudsGlue,
    /// Counters for logs and the status line: (timecycle samples, weather types, cloud hat frags).
    pub counts: (usize, usize, usize),
}

enum SkyTextures {
    Waiting,
    Done,
}

impl Default for EnvPanel {
    fn default() -> Self {
        Self {
            options: EnvOptions::default(),
            data: Data::Unloaded,
            sky_textures: SkyTextures::Waiting,
            wind: Vec2::ZERO,
            cloud_names: Vec::new(),
            cloud_glue: Default::default(),
            counts: (0, 0, 0),
        }
    }
}

fn v3(v: glam::Vec4) -> Vec3 {
    v.truncate()
}

/// Rough coverage of the procedural cloud layer for a cloud hat fragment name.
fn coverage_for(name: &str) -> f32 {
    let n = name.to_ascii_lowercase();
    if n.contains("clear") || n.contains("contrail") {
        0.12
    } else if n.contains("wispy") || n.contains("light") {
        0.3
    } else if n.contains("overcast") || n.contains("storm") || n.contains("rain") {
        0.9
    } else if n.contains("snow") || n.contains("heavy") {
        0.8
    } else {
        0.6
    }
}

/// Colour of the cloud hat layers: CloudsPS returns `gSunColor`, the directional light colour
/// (`LightDirColour`, HDR scaled when HDR rendering is on, so the clouds are as bright as the
/// sky around them instead of darker).
fn cloud_colour(l: &GlobalLights, hdr: bool) -> [f32; 3] {
    if hdr {
        l.light_dir_colour.max(Vec3::ZERO).to_array()
    } else {
        l.light_dir_colour.clamp(Vec3::ZERO, Vec3::ONE).to_array()
    }
}

/// WinForms `ComboBox.FindString` followed by `Math.Max(index, 0)`: the first item starting with
/// `name` (case insensitive), else the first item.
fn find_string(items: &[String], name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    items
        .iter()
        .find(|i| i.to_lowercase().starts_with(&lower))
        .or(items.first())
        .cloned()
}

/// Build the renderer environment from the evaluated timecycle values and lights
/// (`Renderer.UpdateGlobalLights` / sky shader constants of CodeWalker).
pub fn build_environment(w: &WeatherValues, l: &GlobalLights, o: &EnvOptions) -> Environment {
    let hdr = o.hdr;
    let sky_hdr = if hdr { w.sky_hdr } else { w.sky_hdr.min(1.8) };
    let sun_hdr = if hdr {
        w.sky_sun_hdr
    } else {
        w.sky_sun_hdr.min(4.8)
    };
    // the renderer tone maps HDR values itself (eye adaptation), so they are passed unscaled
    let hdr_int = 1.0;
    Environment {
        lighting: o.timecycle_lighting,
        skydome: o.skydome,
        clouds: false,
        moon: o.moon,
        hdr,
        shadows: o.shadows,
        deferred: o.deferred,
        sun_dir: l.sun_dir,
        moon_dir: l.moon_dir,
        moon_axis: l.moon_axis,
        light_dir: l.light_dir,
        light_colour: if hdr {
            l.light_dir_colour / hdr_int
        } else {
            l.light_dir_colour
        },
        light_amb_colour: if hdr {
            l.light_dir_amb_colour / hdr_int
        } else {
            l.light_dir_amb_colour
        },
        natural_up: if hdr {
            l.natural_up / hdr_int
        } else {
            l.natural_up
        },
        natural_down: if hdr {
            l.natural_down / hdr_int
        } else {
            l.natural_down
        },
        artificial_up: if hdr {
            l.artificial_up / hdr_int
        } else {
            l.artificial_up
        },
        artificial_down: if hdr {
            l.artificial_down / hdr_int
        } else {
            l.artificial_down
        },
        azimuth_east: v3(w.sky_azimuth_east_col),
        azimuth_west: v3(w.sky_azimuth_west_col),
        azimuth_transition: v3(w.sky_azimuth_transition_col),
        azimuth_transition_pos: w.sky_azimuth_transition,
        zenith: v3(w.sky_zenith_col),
        zenith_transition: v3(w.sky_zenith_transition_col),
        zenith_consts: w.sky_zenith_transition.to_array(),
        sky_hdr,
        sun_glow_colour: w.sky_sun_col * sun_hdr,
        sun_disc_colour: w.sky_sun_disc_col * sun_hdr,
        sun_disc_size: w.sky_sun_disc_size,
        mie: w.sky_sun_mie.to_array(),
        sun_influence_radius: w.sky_sun_influence_radius,
        stars_intensity: w.sky_stars_iten * 5.0,
        moon_colour: w.sky_moon_col,
        moon_intensity: w.sky_moon_iten,
        moon_disc_size: w.sky_moon_disc_size,
        ..Default::default()
    }
}

impl EnvPanel {
    /// Names of the cloud hat fragments for the "Clouds" combo (select with `options.clouds`;
    /// "None" disables the clouds).
    pub fn cloud_names(&self) -> &[String] {
        &self.cloud_names
    }

    /// Weather type names for the "Weather" combo (empty until the data is loaded).
    pub fn weather_names(&self) -> Vec<String> {
        match &self.data {
            Data::Ready(d) => d
                .weather
                .weather_types
                .iter()
                .map(|t| t.name.clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Region names for the "Region" combo (empty until the data is loaded).
    pub fn region_names(&self) -> Vec<String> {
        match &self.data {
            Data::Ready(d) => d.timecycle.regions.clone(),
            _ => Vec::new(),
        }
    }

    /// Select the weather type (`Renderer.SetWeatherType`).
    pub fn set_weather(&mut self, name: &str) {
        self.options.weather = name.to_string();
        if let Data::Ready(d) = &mut self.data {
            d.weather.set_next_weather(name);
        }
    }

    /// Select the weather region (`weather.Region = ...`).
    pub fn set_region(&mut self, name: &str) {
        self.options.region = name.to_string();
        if let Data::Ready(d) = &mut self.data {
            d.weather.region = name.to_string();
        }
    }

    /// The cloud animation sliders ("Cloud param" combo: `display_name`, `min_value`,
    /// `max_value`, edit `current_value`); empty until the data is loaded.
    pub fn cloud_anim_settings_mut(&mut self) -> &mut [cw_world::clouds::CloudAnimSetting] {
        match &mut self.data {
            Data::Ready(d) => &mut d.clouds.anim_settings,
            _ => &mut [],
        }
    }

    /// Start loading the data once the game cache is ready, finish the load, upload the sky
    /// textures, advance the time and give the renderer the current environment.
    /// `hour` is the world's game hour (advanced here unless paused).
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        cache: &Arc<GameFileCache>,
        dt: f32,
        hour: &mut f32,
    ) {
        if matches!(self.data, Data::Unloaded) {
            let rpf = cache.rpf().clone();
            let dlc = cache.options().enable_dlc;
            self.data = Data::Loading(Pending::spawn(ctx, "environment data", move || {
                let timecycle = Timecycle::load(&rpf).ok_or("time.xml not found")?;
                let weather = Weather::load(&rpf, dlc).ok_or("weather.xml not found")?;
                let clouds = Clouds::load(&rpf, dlc).unwrap_or_default();
                Ok(EnvData {
                    timecycle,
                    weather,
                    clouds,
                })
            }));
        }
        if let Data::Loading(p) = &mut self.data
            && let Some(r) = p.poll()
        {
            self.data = match r {
                Ok(mut d) => {
                    self.counts = (
                        d.timecycle.samples.len(),
                        d.weather.weather_types.len(),
                        d.clouds.hat_manager.cloud_hat_frags.len(),
                    );
                    log::info!(
                        "environment data: {} timecycle samples, {} weather types, {} cloud hat frags, {} cloud settings",
                        self.counts.0,
                        self.counts.1,
                        self.counts.2,
                        d.clouds.settings_map.settings_map.len()
                    );
                    self.cloud_names = d
                        .clouds
                        .hat_manager
                        .cloud_hat_frags
                        .iter()
                        .map(|f| f.name.clone())
                        .collect();
                    // CodeWalker selects the saved name with `ComboBox.FindString` (case
                    // insensitive prefix, else the first item): "contrails" -> "Contrails"
                    if self.options.clouds != "None" {
                        self.options.clouds = find_string(&self.cloud_names, &self.options.clouds)
                            .unwrap_or_else(|| "None".into());
                    }
                    d.weather.region = self.options.region.clone();
                    d.weather.set_next_weather(&self.options.weather);
                    // switch immediately to the initial weather
                    d.weather.current_weather_type = d.weather.next_weather_type;
                    Data::Ready(Box::new(d))
                }
                Err(e) => {
                    log::warn!("environment data failed to load: {e}");
                    Data::Failed(e)
                }
            };
        }

        if matches!(self.sky_textures, SkyTextures::Waiting) {
            self.load_sky_textures(renderer, cache);
        }

        if !self.options.pause_time {
            *hour = (*hour + dt * self.options.time_speed).rem_euclid(24.0);
        }
        let Data::Ready(d) = &mut self.data else {
            return;
        };
        d.timecycle.set_time(*hour);
        d.weather.update(dt, &d.timecycle);
        d.clouds.update(dt);
        let lo = LightingOptions {
            control_light_dir: self.options.control_light_dir,
            light_dir_x: self.options.light_dir_x.to_radians(),
            light_dir_y: self.options.light_dir_y.to_radians(),
            swap_hemisphere: false,
            hdr: self.options.hdr,
            natural_ambient: self.options.natural_ambient,
            artificial_ambient: self.options.artificial_ambient,
        };
        let lights = GlobalLights::compute(&d.timecycle, &d.weather, *hour, &lo);
        let mut env = build_environment(&d.weather.current_values, &lights, &self.options);

        // real cloud hat layers of the selected "Clouds" entry (CodeWalker's RenderClouds)
        let cloud_colour = cloud_colour(&lights, self.options.hdr);
        self.cloud_glue.update(
            ctx,
            renderer,
            cache,
            &d.clouds,
            &self.options.clouds,
            cloud_colour,
            dt,
        );
        // procedural cloud layer when the real layers are not available
        if self.options.clouds != "None" && !self.cloud_glue.handles() {
            self.wind += Vec2::new(0.004, 0.0015) * dt;
            env.clouds = true;
            env.cloud_coverage = coverage_for(&self.options.clouds);
            env.cloud_wind = self.wind;
            let lit = lights.light_dir_colour.max_element().max(1e-3);
            env.cloud_light = (Vec3::splat(0.55) + lights.light_dir_colour / lit * 0.4)
                .min(Vec3::ONE)
                * (0.35 + 0.65 * (lit / lights.hdr_intensity.max(1.0)).clamp(0.0, 1.0));
            env.cloud_shadow = env.azimuth_transition.min(Vec3::ONE) * 0.6 + Vec3::splat(0.08);
        }
        renderer.set_environment(Some(env));
    }

    /// Fetch `skydome.ytd` and hand the starfield / moon textures to the renderer.
    fn load_sky_textures(&mut self, renderer: &mut Renderer, cache: &Arc<GameFileCache>) {
        let dict = match cache.load_ytd(cw_core::joaat_lower("skydome")) {
            LoadState::Loaded(d) => d,
            LoadState::Pending => return,
            LoadState::Missing | LoadState::Error(_) => {
                log::warn!("skydome.ytd is not available: stars and moon texture are skipped");
                self.sky_textures = SkyTextures::Done;
                return;
            }
        };
        let bc = renderer.supports_bc();
        let find = |hash: u32| {
            let i = dict.hashes.iter().position(|&h| h == hash)?;
            let tex = dict.textures.get(i)?;
            crate::convert::texture_input(tex, Some((1u64 << 40) + hash as u64), bc)
                .map_err(|e| log::warn!("sky texture {hash}: {e}"))
                .ok()
        };
        let stars = find(STARFIELD_HASH);
        let moon = find(MOON_HASH);
        log::info!(
            "sky textures: starfield {}, moon {}",
            stars.is_some(),
            moon.is_some()
        );
        renderer.set_sky_textures(stars.as_ref(), moon.as_ref());
        self.sky_textures = SkyTextures::Done;
    }
}

/// Headless renders on a real installation (`GTA_FOLDER`; `CW_HEADLESS_DIR` receives the PNGs).
/// Run with `cargo test --release -p codewalker headless -- --ignored --nocapture`.
#[cfg(test)]
mod headless_tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use cw_render::{Camera, Instance, Renderer, Scene, ViewOptions, wgpu};
    use cw_world::clouds::Clouds;
    use cw_world::timecycle::Timecycle;
    use cw_world::weather::{GlobalLights, LightingOptions, Weather};
    use cw_world::{CacheOptions, GameFileCache, LoadState, VisibilityOptions, World};
    use glam::Vec3;
    use parking_lot::RwLock;

    use super::{EnvOptions, EnvPanel, build_environment, find_string};

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let mut f = std::pin::pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }

    fn headless() -> Option<Renderer> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter =
            block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: cw_render::optional_features() & adapter.features(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .ok()?;
        Some(Renderer::from_device(device, queue))
    }

    fn cache() -> Option<Arc<GameFileCache>> {
        let folder = std::env::var("GTA_FOLDER").ok()?;
        cw_crypto::GtaKeys::load_for_game(&folder, false, None).ok()?;
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf = Arc::new(cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).ok()?);
        let cache = Arc::new(GameFileCache::new(rpf, CacheOptions::default()));
        cache.init(|_| {});
        Some(cache)
    }

    fn save(name: &str, px: &[u8], w: u32, h: u32) {
        if let Ok(dir) = std::env::var("CW_HEADLESS_DIR") {
            let path = format!("{dir}/{name}.png");
            image::save_buffer(&path, px, w, h, image::ColorType::Rgba8).expect("png");
            println!("wrote {path}");
        }
    }

    fn lum(p: &[u8]) -> f32 {
        0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
    }

    /// Pixels clearly brighter than both horizontal neighbours two pixels away (star dots).
    fn bright_dots(px: &[u8], w: u32, h: u32, y_max: u32) -> (usize, f32) {
        let (mut n, mut run_sum, mut runs) = (0usize, 0usize, 0usize);
        for y in 2..y_max.min(h - 2) {
            let mut run = 0;
            for x in 2..w - 2 {
                let i = ((y * w + x) * 4) as usize;
                let c = lum(&px[i..]);
                let l = lum(&px[i - 8..]);
                let r = lum(&px[i + 8..]);
                if c > l + 12.0 && c > r + 12.0 || (run > 0 && c > l + 12.0) {
                    n += 1;
                    run += 1;
                } else if run > 0 {
                    run_sum += run;
                    runs += 1;
                    run = 0;
                }
            }
        }
        (
            n,
            if runs > 0 {
                run_sum as f32 / runs as f32
            } else {
                0.0
            },
        )
    }

    #[test]
    fn find_string_matches_like_winforms() {
        let items = vec!["Cloudy 01".to_string(), "Contrails".to_string()];
        assert_eq!(
            find_string(&items, "contrails").as_deref(),
            Some("Contrails")
        );
        assert_eq!(find_string(&items, "nothing").as_deref(), Some("Cloudy 01"));
        assert_eq!(find_string(&[], "x"), None);
    }

    #[test]
    #[ignore = "needs GTA_FOLDER and a GPU"]
    fn headless_sky_noon_and_midnight() {
        let Some(cache) = cache() else { return };
        let Some(mut r) = headless() else { return };
        let rpf = cache.rpf().clone();
        let mut tc = Timecycle::load(&rpf).expect("time.xml");
        let mut weather = Weather::load(&rpf, true).expect("weather.xml");
        let clouds = Clouds::load(&rpf, true).expect("clouds");
        weather.set_next_weather("EXTRASUNNY");
        weather.current_weather_type = weather.next_weather_type;
        let mut panel = EnvPanel::default();
        panel.load_sky_textures(&mut r, &cache);
        let o = EnvOptions::default();
        let names: Vec<String> = clouds
            .hat_manager
            .cloud_hat_frags
            .iter()
            .map(|f| f.name.clone())
            .collect();
        let selected = super::find_string(&names, &o.clouds).expect("cloud names");
        let frag = clouds
            .hat_manager
            .find_frag(&selected)
            .expect("default clouds fragment")
            .clone();
        let layers = super::super::clouds_glue::load_layers(&cache, &frag, r.supports_bc());
        println!("clouds '{selected}': {} layers", layers.len());
        assert!(!layers.is_empty(), "no cloud layers");
        r.fx_mut().set_cloud_layers(&layers);

        let (w, h) = (640u32, 400u32);
        let opts = ViewOptions {
            show_grid: false,
            ..Default::default()
        };
        // far from the origin like the user's screenshot (Legion Square)
        let pos = Vec3::new(195.0, -935.0, 120.0);
        let mut report = Vec::new();
        for (name, hour) in [("noon", 12.0f32), ("midnight", 0.0)] {
            tc.set_time(hour);
            weather.update(0.0, &tc);
            // the lighting options of `EnvPanel::update`
            let lo = LightingOptions {
                hdr: o.hdr,
                ..Default::default()
            };
            let lights = GlobalLights::compute(&tc, &weather, hour, &lo);
            let env = build_environment(&weather.current_values, &lights, &o);
            let colour = super::cloud_colour(&lights, o.hdr);
            r.fx_mut().set_clouds(cw_render::CloudParams {
                enabled: true,
                colour,
                opacity: 1.0,
                uv_offset: [0.0, 0.0],
                scale: frag.scale.to_array(),
                time: 0.0,
                scroll: 1.0,
            });
            r.set_environment(Some(env));
            for (view, pitch) in [("up", 0.5f32), ("horizon", 0.12)] {
                let target = r.create_target(w, h);
                let mut cam = Camera::fly(pos, 0.8, pitch);
                cam.fov_y = 1.0;
                r.render(&target, &cam, &Scene::default(), &opts);
                let px = r.read_pixels(&target);
                save(&format!("sky_{name}_{view}"), &px, w, h);
                let (dots, run) = bright_dots(&px, w, h, h);
                let mean =
                    px.as_chunks::<4>().0.iter().map(|p| lum(p)).sum::<f32>() / (w * h) as f32;
                println!("{name} {view}: mean {mean:.1}, {dots} star pixels, mean run {run:.2}");
                report.push((name, view, dots, run));
            }
        }
        for (name, view, dots, run) in &report {
            if *name == "noon" {
                assert!(*dots < 40, "stars by day ({view}): {dots}");
            } else {
                assert!(*run < 2.5, "star streaks at night ({view}): {run}");
            }
        }
    }

    /// Counters of one simulated flight.
    #[derive(Debug, Default)]
    struct FlightStats {
        frames: usize,
        /// Selected entities drawn neither themselves nor through a drawn parent (holes).
        holes: usize,
        /// Holes of entities that have a LOD parent (the parent could have covered them).
        parented_holes: usize,
        /// Of those, the ones whose parent model was uploaded already.
        avoidable_holes: usize,
        /// Drawn entities whose LOD parent is drawn too (parent over its children).
        overlaps: usize,
        /// Drawn LOD parents with children in the selection.
        waiting_parents: usize,
        /// Holes in the last 30 frames (after hovering).
        final_holes: usize,
        final_overlaps: usize,
    }

    /// Fly over downtown like a user in the world view and run the view's model pipeline
    /// (conversion jobs, upload budget) each frame. `gpu_wait` selects the GPU aware
    /// "wait for children" (`visible_entities_with`) instead of the parsed-drawable one.
    fn fly(gpu_wait: bool) -> Option<FlightStats> {
        use std::collections::HashMap;
        use std::sync::mpsc;
        let cache = cache()?;
        let mut r = headless()?;
        let bc = r.supports_bc();
        let known = Arc::new(RwLock::new(HashSet::new()));
        let mut world = World::new(cache.clone());
        // id -> (archetype, state 0 converting / 1 ready / 2 failed)
        let mut slots: HashMap<(usize, usize), (u32, u8)> = HashMap::new();
        // (ymap, entity) -> drawable id last selected
        let mut ids: HashMap<(u32, usize), (usize, usize)> = HashMap::new();
        let (tx, rx) = mpsc::channel::<(
            (usize, usize),
            Option<cw_render::ModelInput>,
            Vec<cw_render::MeshExtras>,
            Vec<u64>,
        )>();
        let mut in_flight = 0usize;
        let mut ready_q = std::collections::VecDeque::new();
        let mut st = FlightStats::default();
        let (w, h) = (900u32, 560u32);
        let total: usize = 900;
        for frame in 0..total {
            // hover high over Legion Square, descend to the street, hover again
            let t = (frame.saturating_sub(300).min(250)) as f32 / 250.0;
            let pos = Vec3::new(195.0, -935.0, 600.0 - 560.0 * t);
            let mut cam = Camera::fly(pos, 0.3, -1.0);
            cam.fov_y = 1.0;
            let vp = cam.view_proj(w as f32 / h as f32);
            let opts = VisibilityOptions {
                frustum: Some(crate::world::frustum_planes(&vp)),
                ..Default::default()
            };
            cache.begin_frame();
            world.update(pos);
            let ready = |e: &cw_world::VisibleEntity| {
                e.drawable.as_ref().is_some_and(|d| {
                    slots
                        .get(&d.id())
                        .is_some_and(|s| s.0 == e.archetype_hash && s.1 != 0)
                })
            };
            let vis = if gpu_wait {
                world.visible_entities_with(pos, &opts, &ready)
            } else {
                world.visible_entities(pos, &opts)
            };
            // models uploaded when the selection was made
            let uploaded_before = slots.clone();
            while let Ok(m) = rx.try_recv() {
                in_flight -= 1;
                ready_q.push_back(m);
            }
            let start = std::time::Instant::now();
            let mut n = 0;
            while let Some((id, model, mex, keys)) = ready_q.pop_front() {
                match model {
                    Some(m) => {
                        let _ = r.upload_model_with_extras(&m, mex);
                        known.write().extend(keys);
                        if let Some(s) = slots.get_mut(&id) {
                            s.1 = 1;
                        }
                    }
                    None => {
                        if let Some(s) = slots.get_mut(&id) {
                            s.1 = 2;
                        }
                    }
                }
                n += 1;
                if n >= 12 || start.elapsed().as_millis() > 12 {
                    break;
                }
            }
            // node of every selected entry, what is drawn
            let tree = world.lod_tree();
            let ymaps = world.loaded_ymaps();
            let slot_of: HashMap<u32, usize> = ymaps
                .iter()
                .enumerate()
                .map(|(i, (h, _))| (*h, i))
                .collect();
            let node_of = |e: &cw_world::VisibleEntity| -> Option<usize> {
                let s = *slot_of.get(&e.ymap_hash)?;
                let base = tree.ymap_base[s];
                (base..base + tree.ymap_len[s])
                    .find(|&k| tree.nodes[k].entity_index == e.entity_index)
            };
            let mut drawn: HashSet<usize> = HashSet::new();
            let mut selected: Vec<usize> = Vec::new();
            // failed conversions are never drawn and do not hold their parent back
            let mut failed: HashSet<usize> = HashSet::new();
            type Ids = HashMap<(u32, usize), (usize, usize)>;
            type Slots = HashMap<(usize, usize), (u32, u8)>;
            let node_uploaded = |p: usize, ids: &Ids, slots: &Slots| {
                let Some(s) = (0..tree.ymap_base.len()).find(|&s| {
                    (tree.ymap_base[s]..tree.ymap_base[s] + tree.ymap_len[s]).contains(&p)
                }) else {
                    return false;
                };
                ids.get(&(ymaps[s].0, tree.nodes[p].entity_index))
                    .and_then(|id| slots.get(id))
                    .is_some_and(|s| s.1 == 1)
            };
            for e in &vis {
                if e.interior_index.is_some() {
                    continue;
                }
                let Some(node) = node_of(e) else { continue };
                selected.push(node);
                let Some(dr) = &e.drawable else { continue };
                let id = dr.id();
                ids.insert((e.ymap_hash, e.entity_index), id);
                match slots.get(&id) {
                    Some(s) if s.0 == e.archetype_hash => {
                        if s.1 == 1 {
                            drawn.insert(node);
                        } else if s.1 == 2 {
                            failed.insert(node);
                        }
                    }
                    _ => {
                        if in_flight >= 24 {
                            continue;
                        }
                        slots.insert(id, (e.archetype_hash, 0));
                        in_flight += 1;
                        let (cache, dr, tx, known) =
                            (cache.clone(), dr.clone(), tx.clone(), known.clone());
                        let (arch, txd) = (e.archetype_hash, e.archetype.texture_dict());
                        std::thread::spawn(move || {
                            let res = crate::world::convert_world_drawable_ex(
                                &cache, &dr, arch, txd, bc, &known, true,
                            );
                            let _ = match res {
                                Ok((m, keys, _, mex)) => tx.send((id, Some(m), mex, keys)),
                                Err(_) => tx.send((id, None, Vec::new(), Vec::new())),
                            };
                        });
                    }
                }
            }
            let mut holes = 0;
            let mut parented = 0;
            let mut avoidable = 0;
            let mut overlaps = 0;
            let mut waiting = 0;
            for &k in &selected {
                let parent = tree.nodes[k].parent;
                let parent_drawn = parent.is_some_and(|p| drawn.contains(&p));
                if drawn.contains(&k) {
                    if parent_drawn {
                        overlaps += 1;
                    }
                    if tree.nodes[k].children.iter().any(|c| selected.contains(c)) {
                        waiting += 1;
                    }
                } else if !parent_drawn && !failed.contains(&k) {
                    holes += 1;
                    if let Some(p) = parent {
                        parented += 1;
                        if node_uploaded(p, &ids, &uploaded_before) {
                            avoidable += 1;
                        }
                    }
                }
            }
            st.frames += 1;
            st.holes += holes;
            st.parented_holes += parented;
            st.avoidable_holes += avoidable;
            st.overlaps += overlaps;
            st.waiting_parents += waiting;
            if frame >= total - 30 {
                st.final_holes += holes;
                st.final_overlaps += overlaps;
            }
            if frame % 100 == 0 {
                println!(
                    "  frame {frame}: {} selected, {} drawn, {holes} holes, {overlaps} overlaps, {waiting} waiting parents, {in_flight} jobs",
                    selected.len(),
                    drawn.len()
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        Some(st)
    }

    #[test]
    #[ignore = "needs GTA_FOLDER and a GPU"]
    fn headless_flight_wait_for_children() {
        let Some(old) = fly(false) else { return };
        println!("parsed-drawable wait: {old:?}");
        let Some(new) = fly(true) else { return };
        println!("GPU-model wait:      {new:?}");
        // entities without a LOD parent show a hole until converted in either mode (CodeWalker
        // too); the ones with a parent are covered by it while they are being prepared
        assert!(
            old.avoidable_holes > 0,
            "expected holes with an uploaded parent before"
        );
        // (a parent whose drawable was evicted and parsed again since its upload counts as
        // uploaded here although it needs a new model, so allow a few)
        assert!(
            new.avoidable_holes * 20 < old.avoidable_holes,
            "holes with an uploaded parent {} -> {}",
            old.avoidable_holes,
            new.avoidable_holes
        );
        assert_eq!(new.final_holes, 0, "holes after hovering");
    }

    /// The world around Legion Square looking down at the road, rendered like the world view
    /// (visible entities, conversion, instances).
    #[test]
    #[ignore = "needs GTA_FOLDER and a GPU"]
    fn headless_world_legion_square() {
        let Some(cache) = cache() else { return };
        let Some(mut r) = headless() else { return };
        let rpf = cache.rpf().clone();
        let mut tc = Timecycle::load(&rpf).expect("time.xml");
        let mut weather = Weather::load(&rpf, true).expect("weather.xml");
        weather.set_next_weather("EXTRASUNNY");
        weather.current_weather_type = weather.next_weather_type;
        tc.set_time(13.0);
        weather.update(0.0, &tc);
        let lights = GlobalLights::compute(&tc, &weather, 13.0, &LightingOptions::default());
        let eo = EnvOptions {
            hdr: false, // one frame: no time for the eye adaptation
            ..Default::default()
        };
        let mut env = build_environment(&weather.current_values, &lights, &eo);
        env.shadows = false;
        r.set_environment(Some(env));

        let (w, h) = (900u32, 560u32);
        let aspect = w as f32 / h as f32;
        let pos = Vec3::new(
            std::env::var("CW_X")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(195.0),
            std::env::var("CW_Y")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(-935.0),
            std::env::var("CW_Z")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(110.0),
        );
        let mut cam = Camera::fly(pos, 0.3, -1.1);
        cam.fov_y = 1.0;
        let vp = cam.view_proj(aspect);
        let opts = VisibilityOptions {
            frustum: Some(crate::world::frustum_planes(&vp)),
            ..Default::default()
        };
        let mut world = World::new(cache.clone());
        let mut quiet = 0;
        let mut vis = Vec::new();
        for _ in 0..1500 {
            cache.begin_frame();
            world.update(pos);
            vis = world.visible_entities(pos, &opts);
            if vis.iter().all(|e| !e.drawable_pending) && cache.stats().pending == 0 {
                quiet += 1;
                if quiet > 10 {
                    break;
                }
            } else {
                quiet = 0;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let report = world.lod_report(pos, &opts);
        println!("{report:#?}");
        let known = RwLock::new(HashSet::new());
        let mut scene = Scene::default();
        let mut levels = std::collections::BTreeMap::new();
        let (mut failed, mut missing) = (0, 0);
        // embedded textures that hide a larger texture of the same name in an HD dictionary
        let (mut shadowed, mut shadow_models) = (0, 0);
        for e in &vis {
            let Some(dr) = &e.drawable else {
                missing += 1;
                continue;
            };
            let txd = e.archetype.texture_dict();
            if let Some(emb) = dr
                .base()
                .and_then(|b| b.shader_group.as_ref())
                .and_then(|g| g.texture_dictionary.as_ref())
            {
                let mut hd = Vec::new();
                for a in [e.archetype_hash, txd] {
                    if let Some(h) = cache.hd_txd_hash(a)
                        && let LoadState::Loaded(d) = cache.load_ytd(h)
                    {
                        hd.push(d);
                    }
                }
                let n = emb
                    .textures
                    .iter()
                    .filter(|t| {
                        let hit = hd
                            .iter()
                            .find_map(|d| d.find_by_name(&t.name).filter(|h| h.width > t.width));
                        if let Some(h) = hit {
                            println!("  {:?}: {} {} -> {}", e.lod_level, t.name, t.width, h.width);
                        }
                        hit.is_some()
                    })
                    .count();
                if n > 0 {
                    shadowed += n;
                    shadow_models += 1;
                }
            }
            match crate::world::convert_world_drawable_ex(
                &cache,
                dr,
                e.archetype_hash,
                txd,
                r.supports_bc(),
                &known,
                true,
            ) {
                Ok((model, keys, _, mex)) => {
                    let id = r.upload_model_with_extras(&model, mex);
                    known.write().extend(keys);
                    scene.instances.push(Instance::new(id, e.world_matrix));
                    *levels.entry(format!("{:?}", e.lod_level)).or_insert(0) += 1;
                }
                Err(_) => failed += 1,
            }
        }
        println!("{shadowed} embedded textures in {shadow_models} models hide a larger HD texture");
        println!(
            "{} visible, {} drawn {:?}, {} conversion failures, {} without drawable",
            vis.len(),
            scene.instances.len(),
            levels,
            failed,
            missing
        );
        let target = r.create_target(w, h);
        let vo = ViewOptions {
            show_grid: false,
            ..Default::default()
        };
        r.render(&target, &cam, &scene, &vo);
        let px = r.read_pixels(&target);
        save("world_legion_square", &px, w, h);
    }
}
