//! World effects of the world view: water quads, grass batches, LOD and distant lights.
//!
//! The data comes from `cw-world` (`water.xml`, ymap grass batches, ymap LOD light data); this
//! module streams it to the renderer's [`cw_render::WorldFx`]: water quads and light sprites are
//! rebuilt when the camera or the loaded ymap set changes, grass batches are uploaded on demand
//! (budgeted per frame) with the blade drawable converted on a worker like any other model.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_render::{
    DeferredLight, DeferredLightKind, GrassBatchInput, GrassInstance, LightSprite, ModelId,
    ModelInput, Renderer, WaterQuadInput, egui,
};
use cw_world::grass::{self, GrassBatchRef};
use cw_world::lodlights::{self, LightSet};
use cw_world::water::Water;
use cw_world::{GameFileCache, LoadState, World};
use glam::Vec3;
use parking_lot::RwLock;

use crate::game::Pending;

/// Toggles of the world options window (CodeWalker labels).
#[derive(Clone, Debug)]
pub struct FxToggles {
    /// "Show water quads".
    pub water: bool,
    /// "Show grass".
    pub grass: bool,
    /// "LOD lights".
    pub lod_lights: bool,
    /// "Distant LOD lights".
    pub distant_lights: bool,
    /// Draw the LOD lights as glow sprites while "Deferred shading" is off (CodeWalker draws
    /// them only in its deferred pass; this fallback makes them visible without it).
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub lod_light_sprites: bool,
    /// Respect the on/off hours of the LOD lights (CodeWalker's LOD light shader ignores them).
    pub lod_light_time_flags: bool,
    /// Draw LOD lights within this distance of the camera in the deferred pass (metres).
    pub lod_light_range: f32,
    /// At most this many LOD lights in the deferred pass (the nearest ones).
    pub lod_light_max: usize,
    /// Specular highlight of the water.
    pub water_specular: bool,
}

impl Default for FxToggles {
    fn default() -> Self {
        Self {
            water: true,
            grass: true,
            lod_lights: true,
            distant_lights: true,
            lod_light_sprites: true,
            lod_light_time_flags: true,
            lod_light_range: 600.0,
            lod_light_max: 12_000,
            water_specular: true,
        }
    }
}

enum BladeState {
    Converting(Pending<(ModelInput, Vec<u64>)>),
    Ready(ModelId),
    Failed,
}

/// Counters for the status line / logs.
#[derive(Clone, Copy, Debug, Default)]
pub struct FxCounts {
    /// Water quads uploaded.
    pub water_quads: usize,
    /// Resident grass batches.
    pub grass_batches: usize,
    /// LOD light sprites.
    pub lod_lights: usize,
    /// Distant light sprites.
    pub distant_lights: usize,
    /// LOD lights in the deferred light pass.
    pub deferred_lod_lights: usize,
}

/// State of the effects streaming.
#[derive(Default)]
pub struct FxState {
    /// Toggles.
    pub toggles: FxToggles,
    /// Counters.
    pub counts: FxCounts,
    water: Option<Arc<Water>>,
    water_job: Option<Pending<Water>>,
    water_pos: Option<Vec3>,
    blades: HashMap<u32, BladeState>,
    resident: HashMap<u64, u32>,
    grass_pos: Option<Vec3>,
    lights_sig: Option<(usize, usize)>,
    graphics: super::fx_graphics::Graphics,
    /// Camera position / hour / deferred state the deferred LOD lights were built for.
    deferred_key: Option<(Vec3, i32, bool)>,
    light_mode: Option<(bool, bool)>,
    lights: Option<Arc<LightSet>>,
    /// The running light job of [`FxState::update_lights`].
    lights_job: Option<Pending<LightsBuilt>>,
    /// Signature of the ymaps in `ymap_files`.
    files_sig: Option<(usize, usize)>,
    ymap_files: HashMap<u32, Arc<cw_meta::YmapFile>>,
    last_hour: f32,
}

/// Result of a light job: the light set it used, the sprites when they were rebuilt (LOD,
/// distant) and the deferred LOD lights when they were picked again.
struct LightsBuilt {
    set: Arc<LightSet>,
    sprites: Option<(Vec<LightSprite>, Vec<LightSprite>)>,
    deferred: Option<Vec<DeferredLight>>,
}

fn batch_key(k: (u32, usize)) -> u64 {
    ((k.0 as u64) << 32) | k.1 as u64
}

/// Night factor for a game hour: 0 by day, 1 at night, smooth ramps around dawn and dusk.
pub fn night_factor(hour: f32) -> f32 {
    let h = hour.rem_euclid(24.0);
    let ramp = |a: f32, b: f32, x: f32| ((x - a) / (b - a)).clamp(0.0, 1.0);
    if h < 12.0 {
        1.0 - ramp(5.0, 7.0, h)
    } else {
        ramp(19.0, 21.0, h)
    }
}

impl FxState {
    /// Forget everything (game reload).
    pub fn reset(&mut self, renderer: Option<&mut Renderer>) {
        if let Some(r) = renderer {
            let fx = r.fx_mut();
            fx.clear_grass();
            fx.set_water_quads(&[]);
            fx.set_lod_lights(&[]);
            fx.set_distant_lights(&[]);
            r.set_deferred_lights(Vec::new());
            for b in self.blades.values() {
                if let BladeState::Ready(id) = b {
                    r.remove_model(*id);
                }
            }
        }
        *self = Self {
            toggles: self.toggles.clone(),
            ..Default::default()
        };
    }

    /// Tint palette row of an entity (`tint_value` of the placement), 0 when unknown.
    pub fn tint_index(&self, ymap: u32, entity: usize) -> u32 {
        self.ymap_files
            .get(&ymap)
            .and_then(|y| y.all_entities.get(entity))
            .map_or(0, |e| e.def.tint_value)
    }

    /// Per frame update; call after the world has been updated for the camera.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        cache: &Arc<GameFileCache>,
        world: &World,
        cam: Vec3,
        hour: f32,
        known: &Arc<RwLock<HashSet<u64>>>,
        laps: &mut super::stats::Laps,
    ) {
        // night factor: from the renderer's Environment (sun below the horizon) when present
        let night = match renderer.environment() {
            Some(e) => {
                let z = e.sun_dir.z;
                ((0.08 - z) / 0.2).clamp(0.0, 1.0)
            }
            None => night_factor(hour),
        };
        {
            let o = &mut renderer.fx_mut().options;
            o.water = self.toggles.water;
            o.grass = self.toggles.grass;
            o.lod_lights = self.toggles.lod_lights;
            o.distant_lights = self.toggles.distant_lights;
            o.night_factor = night;
            o.water_specular = self.toggles.water_specular;
        }
        if !self.graphics.is_done() {
            self.graphics.update(ctx, renderer, cache);
        }
        self.update_water(ctx, renderer, cache, cam);
        laps.lap("fx: water");
        let ymaps = world.loaded_ymaps();
        self.update_lights(ctx, renderer, &ymaps, hour, cam);
        laps.lap("fx: lights");
        if self.toggles.grass {
            self.update_grass(ctx, renderer, cache, &ymaps, cam, known);
        }
        laps.lap("fx: grass");
    }

    fn update_water(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        cache: &Arc<GameFileCache>,
        cam: Vec3,
    ) {
        if self.water.is_none() && self.water_job.is_none() {
            let rpf = cache.rpf().clone();
            self.water_job = Some(Pending::spawn(ctx, "loading water", move || {
                Ok(Water::load(&rpf, true))
            }));
        }
        if let Some(job) = &mut self.water_job
            && let Some(r) = job.poll()
        {
            self.water_job = None;
            match r {
                Ok(w) => {
                    log::info!(
                        "water: {} quads, {} calming, {} wave quads",
                        w.water_quads.len(),
                        w.calming_quads.len(),
                        w.wave_quads.len()
                    );
                    self.water = Some(Arc::new(w));
                    self.water_pos = None;
                }
                Err(e) => log::warn!("water.xml: {e}"),
            }
        }
        let Some(w) = &self.water else { return };
        if self.water_pos.is_some_and(|p| p.distance(cam) < 150.0) {
            return;
        }
        self.water_pos = Some(cam);
        let quads: Vec<WaterQuadInput> = w
            .quads_near(cam, 3000.0)
            .into_iter()
            .filter(|q| !q.is_invisible)
            .map(|q| {
                let b = &q.bounds;
                let wave = w.wave_at((b.min_x + b.max_x) * 0.5, (b.min_y + b.max_y) * 0.5);
                WaterQuadInput {
                    min: [b.min_x, b.min_y],
                    max: [b.max_x, b.max_y],
                    z: b.z,
                    ty: q.ty,
                    alpha: [q.a1, q.a2, q.a3, q.a4],
                    amplitude: wave.map_or(0.0, |v| v.amplitude),
                    direction: wave.map_or([0.7, 0.7], |v| [v.x_direction, v.y_direction]),
                }
            })
            .collect();
        self.counts.water_quads = quads.len();
        renderer.fx_mut().set_water_quads(&quads);
    }

    /// LOD and distant lights. Collecting them from the loaded ymaps and picking the deferred
    /// ones near the camera takes milliseconds, so it runs on a worker thread (one job at a
    /// time) and the result is applied when it is ready; the hitches of a ymap set change are
    /// gone, the lights follow a frame or two later.
    fn update_lights(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        ymaps: &[(u32, Arc<cw_meta::YmapFile>)],
        hour: f32,
        cam: Vec3,
    ) {
        if let Some(job) = &mut self.lights_job
            && let Some(r) = job.poll()
        {
            self.lights_job = None;
            match r {
                Ok(out) => self.apply_lights(renderer, out),
                Err(e) => {
                    log::warn!("LOD lights: {e}");
                    self.lights_sig = None;
                }
            }
        }
        let sig = (
            ymaps.len(),
            ymaps.iter().map(|(h, _)| *h as usize).sum::<usize>(),
        );
        if self.files_sig != Some(sig) {
            self.files_sig = Some(sig);
            self.ymap_files = ymaps.iter().cloned().collect();
        }
        // LOD lights go to the deferred light pass when "Deferred shading" is on (CodeWalker),
        // otherwise they are drawn as glow sprites if the fallback is enabled
        let deferred_on =
            renderer.environment().is_some_and(|e| e.deferred) && self.toggles.lod_lights;
        if !deferred_on && self.counts.deferred_lod_lights != 0 {
            self.counts.deferred_lod_lights = 0;
            renderer.set_deferred_lights(Vec::new());
        }
        if self.lights_job.is_some() {
            return;
        }
        let mode = (deferred_on, self.toggles.lod_light_time_flags);
        let hour_changed = (hour - self.last_hour).abs() > 0.25;
        let set_changed = self.lights_sig != Some(sig);
        let mode_changed = self.light_mode != Some(mode);
        let sprites = set_changed || hour_changed || mode_changed;
        // deferred LOD lights: the nearest ones, rebuilt when the camera moved or the hour changed
        let hbucket = (hour * 4.0) as i32;
        let deferred = deferred_on
            && (sprites
                || self
                    .deferred_key
                    .is_none_or(|(p, h, _)| p.distance(cam) > 40.0 || h != hbucket));
        if !sprites && !deferred {
            return;
        }
        let old = self.lights.clone();
        if !set_changed && old.is_none() {
            return;
        }
        let new_ymaps = set_changed.then(|| ymaps.to_vec());
        self.lights_sig = Some(sig);
        self.last_hour = hour;
        self.light_mode = Some(mode);
        if deferred {
            self.deferred_key = Some((cam, hbucket, true));
        }
        let t = self.toggles.clone();
        self.lights_job = Some(Pending::spawn_thread(ctx, "LOD lights", move || {
            let set = match (new_ymaps, old) {
                (Some(y), _) => Arc::new(lodlights::collect_lights(&y)),
                (None, Some(s)) => s,
                (None, None) => return Err("no light set".into()),
            };
            let sprites = sprites.then(|| {
                let time_flags = t.lod_light_time_flags;
                let lod: Vec<LightSprite> = if deferred_on {
                    Vec::new()
                } else {
                    set.lod_lights
                        .iter()
                        .filter(|l| !time_flags || l.is_on_at(hour))
                        .map(|l| {
                            LightSprite::new(
                                l.position.to_array(),
                                l.colour,
                                l.intensity,
                                0.6,
                                false,
                            )
                        })
                        .collect()
                };
                // distant lights: position and packed colour, the size comes from the intensity
                let distant: Vec<LightSprite> = set
                    .distant_lights
                    .iter()
                    .map(|l| {
                        LightSprite::new(l.position.to_array(), l.colour, l.intensity, 1.6, true)
                    })
                    .collect();
                (lod, distant)
            });
            let deferred = deferred.then(|| {
                deferred_lod_lights(
                    &set,
                    cam,
                    hour,
                    t.lod_light_time_flags,
                    t.lod_light_range,
                    t.lod_light_max,
                )
            });
            Ok(LightsBuilt {
                set,
                sprites,
                deferred,
            })
        }));
    }

    /// Hand the lights of a finished [`FxState::update_lights`] job to the renderer.
    fn apply_lights(&mut self, renderer: &mut Renderer, out: LightsBuilt) {
        let set = out.set;
        if let Some((lod, distant)) = out.sprites {
            if self.counts.lod_lights != lod.len() || self.counts.distant_lights != distant.len() {
                log::info!(
                    "lights: {} LOD sprites ({} lod light ymaps, {} lights), {} distant ({} ymaps)",
                    lod.len(),
                    set.lod_ymaps,
                    set.lod_lights.len(),
                    distant.len(),
                    set.distant_ymaps
                );
            }
            self.counts.lod_lights = lod.len();
            self.counts.distant_lights = distant.len();
            let fx = renderer.fx_mut();
            fx.set_lod_lights(&lod);
            fx.set_distant_lights(&distant);
        }
        if let Some(lights) = out.deferred {
            self.counts.deferred_lod_lights = lights.len();
            renderer.set_deferred_lights(lights);
        }
        self.lights = Some(set);
    }

    /// Whether a light job is running (the benchmark waits for it before a photo).
    #[cfg(test)]
    pub fn lights_busy(&self) -> bool {
        self.lights_job.is_some()
    }

    fn update_grass(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        cache: &Arc<GameFileCache>,
        ymaps: &[(u32, Arc<cw_meta::YmapFile>)],
        cam: Vec3,
        known: &Arc<RwLock<HashSet<u64>>>,
    ) {
        // poll blade conversions
        let supports_bc = renderer.supports_bc();
        let ids: Vec<u32> = self.blades.keys().copied().collect();
        for a in ids {
            let done = match self.blades.get_mut(&a) {
                Some(BladeState::Converting(job)) => job.poll(),
                _ => None,
            };
            match done {
                Some(Ok((model, keys))) => {
                    let id = renderer.upload_grass_model(&model);
                    known.write().extend(keys);
                    self.blades.insert(a, BladeState::Ready(id));
                }
                Some(Err(e)) => {
                    log::debug!("grass blade conversion failed: {e}");
                    self.blades.insert(a, BladeState::Failed);
                }
                None => {}
            }
        }
        // batch set: recompute when the camera moved or batches are missing
        let moved = self.grass_pos.is_none_or(|p| p.distance(cam) > 10.0);
        if !moved {
            return;
        }
        let resident = &self.resident;
        let wanted: Vec<GrassBatchRef> = grass::collect_batches_filtered(ymaps, cam, 1.0, &|k| {
            resident.contains_key(&batch_key(k))
        });
        let wanted_keys: HashSet<u64> = wanted.iter().map(|b| batch_key(b.key())).collect();
        let stale: Vec<u64> = self
            .resident
            .keys()
            .filter(|k| !wanted_keys.contains(k))
            .copied()
            .collect();
        for k in stale {
            renderer.fx_mut().remove_grass_batch(k);
            self.resident.remove(&k);
        }
        let mut uploaded = 0;
        let mut pending_any = false;
        for b in &wanted {
            let key = batch_key(b.key());
            if self.resident.contains_key(&key) {
                continue;
            }
            match self.blades.get(&b.archetype) {
                Some(BladeState::Ready(model)) => {
                    if uploaded >= 3 {
                        pending_any = true;
                        continue;
                    }
                    let instances = convert_instances(b);
                    renderer.fx_mut().upload_grass_batch(
                        key,
                        &GrassBatchInput {
                            model: *model,
                            instances,
                        },
                    );
                    self.resident.insert(key, b.archetype);
                    uploaded += 1;
                }
                Some(BladeState::Converting(_)) => pending_any = true,
                Some(BladeState::Failed) => {}
                None => {
                    pending_any = true;
                    let Some(arch) = cache.archetype(b.archetype) else {
                        self.blades.insert(b.archetype, BladeState::Failed);
                        continue;
                    };
                    match cache.try_get_drawable(&arch) {
                        LoadState::Loaded(dr) => {
                            let cache = cache.clone();
                            let known = known.clone();
                            let (ah, txd) = (b.archetype, arch.texture_dict());
                            self.blades.insert(
                                b.archetype,
                                BladeState::Converting(Pending::spawn(
                                    ctx,
                                    "grass blade",
                                    move || {
                                        super::convert_world_drawable(
                                            &cache,
                                            &dr,
                                            ah,
                                            txd,
                                            supports_bc,
                                            &known,
                                        )
                                    },
                                )),
                            );
                        }
                        LoadState::Missing => {
                            self.blades.insert(b.archetype, BladeState::Failed);
                        }
                        _ => {}
                    }
                }
            }
        }
        let visible: Vec<u64> = wanted_keys
            .iter()
            .copied()
            .filter(|k| self.resident.contains_key(k))
            .collect();
        renderer.fx_mut().set_visible_grass(&visible);
        self.counts.grass_batches = self.resident.len();
        if !pending_any {
            self.grass_pos = Some(cam);
        }
    }
}

/// Decode a batch's instances into renderer instances.
fn convert_instances(b: &GrassBatchRef) -> Vec<GrassInstance> {
    let fade = [
        b.lod_fade_start_dist.min(b.lod_dist),
        b.lod_dist.max(b.lod_fade_start_dist + 1.0),
    ];
    b.instances
        .iter()
        .map(|i| {
            let p = b.instance_position(i);
            let n = grass::instance_normal(i);
            // orient-to-terrain blends between straight up and the stored terrain normal
            let n = Vec3::Z
                .lerp(n, b.orient_to_terrain.clamp(0.0, 1.0))
                .normalize_or(Vec3::Z);
            let s = b.scale_range.x.max(0.05) * (0.4 + 0.6 * i.scale as f32 / 255.0);
            GrassInstance {
                position: p.to_array(),
                scale: s,
                colour: [i.color[0], i.color[1], i.color[2], i.ao],
                normal: GrassInstance::pack_normal(n.to_array()),
                fade,
            }
        })
        .collect()
}

/// The LOD lights near `cam` as deferred lights (`RenderableLODLights.Init`): point, spot and
/// capsule lights with colour `rgb * intensity * 96`, spot angles `byte * pi / 255` and capsule
/// half extent `byte * 0.25`. The nearest `max` lights within `range` metres (plus their own
/// falloff radius) are kept.
pub fn deferred_lod_lights(
    set: &LightSet,
    cam: Vec3,
    hour: f32,
    time_flags: bool,
    range: f32,
    max: usize,
) -> Vec<DeferredLight> {
    let mut near: Vec<(f32, &lodlights::LodLight)> = set
        .lod_lights
        .iter()
        .filter(|l| !time_flags || l.is_on_at(hour))
        .filter(|l| l.falloff > 0.0)
        .filter_map(|l| {
            let d = l.position.distance(cam);
            (d <= range + l.falloff).then_some((d, l))
        })
        .collect();
    if near.len() > max {
        near.select_nth_unstable_by(max, |a, b| a.0.total_cmp(&b.0));
        near.truncate(max);
    }
    near.iter()
        .filter_map(|(_, l)| {
            let kind = match l.light_type() {
                lodlights::LodLightType::Point => DeferredLightKind::Point,
                lodlights::LodLightType::Spot => DeferredLightKind::Spot,
                lodlights::LodLightType::Capsule => DeferredLightKind::Capsule,
                lodlights::LodLightType::Other(_) => return None,
            };
            Some(cw_render::lights::lod_light_to_deferred(
                kind,
                l.position.to_array(),
                l.direction.to_array(),
                l.colour,
                l.intensity,
                l.falloff,
                l.falloff_exponent,
                l.cone_inner_angle,
                l.cone_outer_angle_or_cap_ext,
            ))
        })
        .collect()
}
