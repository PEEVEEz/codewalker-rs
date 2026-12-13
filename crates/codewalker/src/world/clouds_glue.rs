//! Real clouds of the world view: streams the layer drawables of the selected cloud hat fragment
//! (`clouds.xml`, the "Clouds" combo) to the renderer's cloud pass (`cw_render::clouds`), the way
//! CodeWalker's `Renderer.RenderClouds` does: one fragment, each layer is a drawable looked up by
//! its archetype name, coloured with the sun colour and alpha from the density texture.

use std::sync::Arc;

use cw_core::{MetaHash, joaat_lower};
use cw_render::{CloudLayerInput, CloudParams, Renderer, egui};
use cw_resource::drawable::Lod;
use cw_world::clouds::{CloudHatFrag, Clouds};
use cw_world::{GameFileCache, LoadState};
use glam::Vec3;

use crate::convert::{GLOBAL_TXD, TextureSet, texture_input};
use crate::game::Pending;

/// `DensitySampler` shader parameter (`ShaderParamNames.DensitySampler`).
const DENSITY_SAMPLER: u32 = 3_828_368_598;

/// Result of the layer conversion job.
struct Loaded {
    layers: Vec<CloudLayerInput>,
}

/// State of the cloud streaming (lives in the environment panel).
#[derive(Default)]
pub struct CloudsGlue {
    /// Name of the fragment that is loaded / loading ("" or "None" for none).
    frag: String,
    job: Option<Pending<Loaded>>,
    /// Fragment scale of the loaded fragment.
    scale: Vec3,
    ready: bool,
    time: f32,
    /// Number of layers uploaded.
    pub layer_count: usize,
}

impl CloudsGlue {
    /// Is a real cloud fragment loading or drawn (the procedural layer must not draw)?
    pub fn handles(&self) -> bool {
        self.job.is_some() || self.active()
    }

    /// Is a real cloud fragment active (so the procedural cloud layer should not draw)?
    pub fn active(&self) -> bool {
        self.ready && self.layer_count > 0
    }

    /// Per frame update. `selected` is the "Clouds" combo value, `colour` the cloud colour
    /// (display space sun colour), `dt` the frame time.
    #[allow(clippy::too_many_arguments)] // per-frame inputs from the world view
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        cache: &Arc<GameFileCache>,
        clouds: &Clouds,
        selected: &str,
        colour: [f32; 3],
        dt: f32,
    ) {
        if self.frag != selected {
            self.frag = selected.to_string();
            self.job = None;
            self.ready = false;
            self.layer_count = 0;
            renderer.fx_mut().set_cloud_layers(&[]);
            renderer.fx_mut().set_clouds(CloudParams {
                enabled: false,
                ..Default::default()
            });
            if selected != "None"
                && !selected.is_empty()
                && clouds.inited
                && let Some(frag) = clouds.hat_manager.find_frag(selected)
            {
                self.scale = frag.scale;
                let frag = frag.clone();
                let cache = cache.clone();
                let bc = renderer.supports_bc();
                self.job = Some(Pending::spawn(ctx, "cloud layers", move || {
                    Ok(Loaded {
                        layers: load_layers(&cache, &frag, bc),
                    })
                }));
            }
        }
        if let Some(job) = &mut self.job
            && let Some(r) = job.poll()
        {
            self.job = None;
            match r {
                Ok(l) => {
                    self.layer_count = l.layers.len();
                    log::info!("clouds '{}': {} layers", self.frag, l.layers.len());
                    renderer.fx_mut().set_cloud_layers(&l.layers);
                    self.ready = true;
                }
                Err(e) => log::warn!("cloud layers: {e}"),
            }
        }
        self.time += dt;
        if self.ready {
            let uv = clouds.anim_overrides.uv_offset1;
            renderer.fx_mut().set_clouds(CloudParams {
                enabled: true,
                colour,
                opacity: 1.0,
                uv_offset: [uv.x, uv.y],
                scale: self.scale.to_array(),
                time: self.time,
                scroll: 1.0,
            });
        }
    }
}

/// Load and convert the layer drawables of a fragment (blocking; runs in a job).
pub(super) fn load_layers(
    cache: &GameFileCache,
    frag: &CloudHatFrag,
    supports_bc: bool,
) -> Vec<CloudLayerInput> {
    let mut out = Vec::new();
    // the slow scroll of the second uv set (`mUVVelocity`)
    let velocity = frag.uv_velocity.get(1).copied().unwrap_or_default();
    for layer in &frag.layers {
        let Some(arch) = cache.archetype(joaat_lower(&layer.filename)) else {
            log::debug!("cloud layer {}: no archetype", layer.filename);
            continue;
        };
        // wait for the drawable (the cache loads it on its own threads)
        let mut drawable = None;
        for _ in 0..500 {
            match cache.try_get_drawable(&arch) {
                LoadState::Loaded(d) => {
                    drawable = Some(d);
                    break;
                }
                LoadState::Pending => std::thread::sleep(std::time::Duration::from_millis(20)),
                _ => break,
            }
        }
        let Some(dr) = drawable else {
            log::debug!("cloud layer {}: drawable not available", layer.filename);
            continue;
        };
        let Some(base) = dr.base() else { continue };
        let group = base.shader_group.as_ref();
        let mut set = TextureSet::default();
        if let Some(d) = group.and_then(|g| g.texture_dictionary.as_ref()) {
            set.add(arch.hash ^ 0x5bd1_e995, d.clone());
        }
        let txd = arch.texture_dict();
        if txd != 0 {
            for t in cache.texture_chain(txd) {
                if let LoadState::Loaded(d) = cache.load_ytd(t) {
                    set.add(t, d);
                }
            }
        }
        let mut models = base.models_for_lod(Lod::High);
        if models.is_empty() {
            models = base.models_for_lod(Lod::Med);
        }
        for m in models {
            for g in &m.geometries {
                let Ok(mesh) = g.decode_mesh() else { continue };
                let n = mesh.positions.len();
                if n == 0 {
                    continue;
                }
                let sh = base.shader_for(g);
                let mut density = None;
                if let Some(sh) = sh
                    && let Some(t) = sh.parameters_list.texture(MetaHash(DENSITY_SAMPLER))
                {
                    let hash = if t.name.is_empty() {
                        t.name_hash.0
                    } else {
                        joaat_lower(&t.name)
                    };
                    let mut found = set.find(&t.name, hash).map(|(_, x)| x.clone());
                    if found.is_none()
                        && let Some((d, i)) = cache.find_texture(hash, txd)
                    {
                        set.add(GLOBAL_TXD, d.clone());
                        found = d.textures.get(i).cloned();
                    }
                    if let Some(tex) = found {
                        density = texture_input(&tex, None, supports_bc)
                            .map_err(|e| log::warn!("cloud density {}: {e}", t.name))
                            .ok();
                    }
                }
                out.push(CloudLayerInput {
                    positions: mesh.positions.clone(),
                    uvs: if mesh.texcoords[0].len() == n {
                        mesh.texcoords[0].clone()
                    } else {
                        Vec::new()
                    },
                    colours: if mesh.colours0.len() == n {
                        mesh.colours0.clone()
                    } else {
                        Vec::new()
                    },
                    indices: mesh.indices.clone(),
                    density,
                    height_trigger: layer.height_trigger,
                    uv_velocity: velocity,
                });
            }
        }
    }
    out
}
