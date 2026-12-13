//! Textures of `graphics.ytd` used by the world effects: the water shader's `waterbump`,
//! `waterbump2` and `waterfog` and the `distant_light` sprite of the distant LOD lights
//! (CodeWalker `ShaderManager` / `Renderer.RenderYmapDistantLODLights`).
//!
//! The archive entry is requested from the game cache (which loads it on its own threads); the
//! four textures are converted on a worker ([`Pending`]) and handed to the renderer once.

use std::sync::Arc;

use cw_core::joaat_lower;
use cw_render::{Renderer, TextureInput, WaterTextures, egui};
use cw_world::{GameFileCache, LoadState};

use crate::convert::texture_input;
use crate::game::Pending;

/// Name hash of `distant_light` in `graphics.ytd`.
pub const DISTANT_LIGHT_HASH: u32 = 2_236_244_673;

/// The converted textures.
pub struct Loaded {
    water: WaterTextures,
    distant: Option<TextureInput>,
}

/// Loading state of `graphics.ytd`.
#[derive(Default)]
pub enum Graphics {
    /// Not requested yet.
    #[default]
    Idle,
    /// The converter runs.
    Converting(Pending<Loaded>),
    /// Done (loaded or unavailable).
    Done,
}

impl Graphics {
    /// Is everything handed to the renderer (or unavailable)?
    pub fn is_done(&self) -> bool {
        matches!(self, Graphics::Done)
    }

    /// Per frame: request `graphics.ytd`, convert its textures and give them to the renderer.
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        cache: &Arc<GameFileCache>,
    ) {
        match self {
            Graphics::Idle => {
                let dict = match cache.request_ytd(joaat_lower("graphics")) {
                    LoadState::Loaded(d) => d,
                    LoadState::Pending => return,
                    LoadState::Missing | LoadState::Error(_) => {
                        log::warn!("graphics.ytd is not available: water uses flat defaults");
                        *self = Graphics::Done;
                        return;
                    }
                };
                let bc = renderer.supports_bc();
                *self = Graphics::Converting(Pending::spawn(ctx, "graphics.ytd", move || {
                    let find = |hash: u32| {
                        let i = dict.hashes.iter().position(|&h| h == hash)?;
                        let tex = dict.textures.get(i)?;
                        texture_input(tex, Some((2u64 << 40) + hash as u64), bc)
                            .map_err(|e| log::warn!("graphics.ytd texture {hash}: {e}"))
                            .ok()
                    };
                    Ok(Loaded {
                        water: WaterTextures {
                            bump: find(cw_render::water::WATERBUMP_HASH),
                            bump2: find(cw_render::water::WATERBUMP2_HASH),
                            fog: find(cw_render::water::WATERFOG_HASH),
                        },
                        distant: find(DISTANT_LIGHT_HASH),
                    })
                }));
            }
            Graphics::Converting(job) => {
                let Some(r) = job.poll() else { return };
                match r {
                    Ok(l) => {
                        log::info!(
                            "graphics.ytd: waterbump {}, waterbump2 {}, waterfog {}, distant_light {}",
                            l.water.bump.is_some(),
                            l.water.bump2.is_some(),
                            l.water.fog.is_some(),
                            l.distant.is_some()
                        );
                        let fx = renderer.fx_mut();
                        fx.set_water_textures(&l.water);
                        fx.set_distant_light_texture(l.distant.as_ref());
                    }
                    Err(e) => log::warn!("graphics.ytd: {e}"),
                }
                *self = Graphics::Done;
            }
            Graphics::Done => {}
        }
    }

    /// Forget the state (game reload): the textures are requested again.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn reset(&mut self) {
        *self = Graphics::Idle;
    }
}
