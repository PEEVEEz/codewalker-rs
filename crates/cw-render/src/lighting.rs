//! Environment rendering: time of day lighting and the sky dome (CodeWalker's world view
//! environment). The app fills an [`Environment`] each frame (from the timecycle / weather data
//! in `cw-world`) and hands it over with [`Renderer::set_environment`]. Everything is optional:
//! without an environment the renderer keeps its simple sun + hemisphere lighting and gradient sky.
//!
//! This file is compiled as a child module of `renderer` (`#[path]`) so it can use the
//! renderer's private GPU state, like `fx_glue.rs`.

use std::sync::Arc;

use eframe::wgpu;
use glam::{Vec2, Vec3};
use wgpu::util::DeviceExt;

use super::{COMMON, Globals, Renderer};
use crate::input::TextureInput;
use crate::texture::GpuTexture;

#[path = "sky.rs"]
mod sky;

/// Per frame environment state: lights, ambient colours and sky parameters in the form
/// CodeWalker's shaders consume them (display "gamma" space colours, may exceed 1 with HDR).
#[derive(Clone, Debug)]
pub struct Environment {
    /// Apply the lights below to the lit meshes (replaces the default sun/hemisphere values).
    pub lighting: bool,
    /// Draw the sky dome (otherwise the renderer's default gradient sky).
    pub skydome: bool,
    /// Draw the procedural cloud layer.
    pub clouds: bool,
    /// Draw the moon.
    pub moon: bool,
    /// "HDR rendering": the scene keeps values above 1 and is tone mapped with eye adaptation
    /// and bloom (CodeWalker `PostProcessor`, see `post.rs`).
    pub hdr: bool,
    /// Bloom of the HDR post processing (CodeWalker always has it on).
    pub bloom: bool,
    /// "Shadows": cascaded shadow maps of the directional light (see `shadows.rs`).
    pub shadows: bool,
    /// Number of shadow cascades, 1..=8 (CodeWalker setting `ShadowCascades`, default 6).
    pub shadow_cascades: u32,
    /// "Deferred shading": draw the lights given to `Renderer::set_deferred_lights`
    /// (see `deferred.rs`).
    pub deferred: bool,

    /// Direction towards the sun (unit).
    pub sun_dir: Vec3,
    /// Direction towards the moon (unit).
    pub moon_dir: Vec3,
    /// Moon rotation axis.
    pub moon_axis: Vec3,
    /// Direction towards the active directional light (never below the horizon).
    pub light_dir: Vec3,
    /// Directional light colour including intensity.
    pub light_colour: Vec3,
    /// Directional ambient colour including intensity.
    pub light_amb_colour: Vec3,
    /// Natural ambient from above.
    pub natural_up: Vec3,
    /// Natural ambient from below.
    pub natural_down: Vec3,
    /// Artificial ambient from above.
    pub artificial_up: Vec3,
    /// Artificial ambient from below.
    pub artificial_down: Vec3,

    /// `sky_azimuth_east_col`.
    pub azimuth_east: Vec3,
    /// `sky_azimuth_west_col`.
    pub azimuth_west: Vec3,
    /// `sky_azimuth_transition_col`.
    pub azimuth_transition: Vec3,
    /// `sky_azimuth_transition_position`.
    pub azimuth_transition_pos: f32,
    /// `sky_zenith_col`.
    pub zenith: Vec3,
    /// `sky_zenith_transition_col`.
    pub zenith_transition: Vec3,
    /// (`blend_start`, `east_blend`, `west_blend`, `transition_position`).
    pub zenith_consts: [f32; 4],
    /// `sky_hdr` (the sky colour multiplier).
    pub sky_hdr: f32,
    /// Sun colour of the glow (`sky_sun_col * sky_sun_hdr`).
    pub sun_glow_colour: Vec3,
    /// Sun disc colour (`sky_sun_disc_col * sky_sun_hdr`).
    pub sun_disc_colour: Vec3,
    /// `sky_sun_disc_size`.
    pub sun_disc_size: f32,
    /// (`miephase`, `miescatter`, `mie_intensity_mult`).
    pub mie: [f32; 3],
    /// `sky_sun_influence_radius`.
    pub sun_influence_radius: f32,
    /// Star field intensity (`sky_stars_iten`, already multiplied by 5 like CodeWalker).
    pub stars_intensity: f32,
    /// `sky_moon_col`.
    pub moon_colour: Vec3,
    /// `sky_moon_iten`.
    pub moon_intensity: f32,
    /// `sky_moon_disc_size`.
    pub moon_disc_size: f32,

    /// Cloud coverage 0..1 of the procedural layer.
    pub cloud_coverage: f32,
    /// Opacity of the cloud layer 0..1.
    pub cloud_opacity: f32,
    /// Sunlit cloud colour.
    pub cloud_light: Vec3,
    /// Shadowed cloud colour.
    pub cloud_shadow: Vec3,
    /// Cloud layer altitude (scales the horizon perspective).
    pub cloud_altitude: f32,
    /// Cloud texture scale.
    pub cloud_scale: f32,
    /// Accumulated wind offset.
    pub cloud_wind: Vec2,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            lighting: true,
            skydome: true,
            clouds: false,
            moon: true,
            hdr: false,
            bloom: true,
            shadows: true,
            shadow_cascades: super::shadows::DEFAULT_CASCADES,
            deferred: true,
            sun_dir: Vec3::new(0.22, -0.52, 0.83),
            moon_dir: -Vec3::Z,
            moon_axis: Vec3::Y,
            light_dir: Vec3::new(0.22, -0.52, 0.83),
            light_colour: Vec3::splat(1.0),
            light_amb_colour: Vec3::splat(0.2),
            natural_up: Vec3::new(0.35, 0.45, 0.6),
            natural_down: Vec3::new(0.2, 0.2, 0.18),
            artificial_up: Vec3::ZERO,
            artificial_down: Vec3::ZERO,
            azimuth_east: Vec3::new(0.35, 0.5, 0.7),
            azimuth_west: Vec3::new(0.35, 0.5, 0.7),
            azimuth_transition: Vec3::new(0.45, 0.6, 0.8),
            azimuth_transition_pos: 0.5,
            zenith: Vec3::new(0.1, 0.25, 0.55),
            zenith_transition: Vec3::new(0.2, 0.35, 0.65),
            zenith_consts: [0.0, 0.0, 0.0, 1.0],
            sky_hdr: 1.0,
            sun_glow_colour: Vec3::new(1.0, 0.9, 0.7),
            sun_disc_colour: Vec3::new(1.0, 0.95, 0.8),
            sun_disc_size: 10.0,
            mie: [1.0, 1.0, 1.0],
            sun_influence_radius: 1.0,
            stars_intensity: 0.0,
            moon_colour: Vec3::splat(0.9),
            moon_intensity: 1.0,
            moon_disc_size: 10.0,
            cloud_coverage: 0.5,
            cloud_opacity: 0.85,
            cloud_light: Vec3::splat(0.95),
            cloud_shadow: Vec3::splat(0.45),
            cloud_altitude: 800.0,
            cloud_scale: 1.0,
            cloud_wind: Vec2::ZERO,
        }
    }
}

/// GPU resources of the sky pass, created on first use.
struct SkyGpu {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    ubuf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
}

/// Renderer state of the environment (field `env` of the renderer).
#[derive(Default)]
pub(super) struct EnvState {
    pub(in crate::renderer) env: Option<Environment>,
    gpu: Option<SkyGpu>,
    star_tex: Option<Arc<GpuTexture>>,
    moon_tex: Option<Arc<GpuTexture>>,
    textures_dirty: bool,
}

fn v4(v: Vec3, w: f32) -> [f32; 4] {
    [v.x, v.y, v.z, w]
}

/// CodeWalker computes in display space; our meshes are lit in linear space and encoded after,
/// so light colours get the same transfer curve to look the same.
fn to_linear(c: Vec3) -> Vec3 {
    Vec3::new(
        c.x.max(0.0).powf(2.2),
        c.y.max(0.0).powf(2.2),
        c.z.max(0.0).powf(2.2),
    )
}

fn pack_sky(e: &Environment, stars: bool, moon_tex: bool) -> sky::SkyUniform {
    let mut u = sky::SkyUniform::default();
    let hdr = if e.hdr { 1.0 } else { 0.0 };
    let v = &mut u.v;
    v[0] = v4(e.azimuth_east, 0.0);
    v[1] = v4(e.azimuth_west, 0.0);
    v[2] = v4(e.azimuth_transition, e.azimuth_transition_pos);
    v[3] = v4(e.zenith, 0.0);
    v[4] = v4(e.zenith_transition, 0.0);
    v[5] = e.zenith_consts;
    v[6] = [e.sky_hdr, e.stars_intensity, hdr, 0.15];
    v[7] = v4(e.sun_glow_colour, 0.0);
    v[8] = v4(e.sun_disc_colour, e.sun_disc_size * 0.008);
    let (phase, scatter, mult) = (e.mie[0], e.mie[1], e.mie[2]);
    v[9] = [
        phase * scatter,
        scatter,
        0.00003 * e.sun_influence_radius,
        mult,
    ];
    v[10] = v4(e.sun_dir.normalize_or(Vec3::Z), 0.0);
    v[11] = v4(e.moon_dir.normalize_or(-Vec3::Z), 0.0);
    v[12] = v4(e.moon_axis.normalize_or(Vec3::Y), 0.0);
    v[13] = v4(e.moon_colour * e.moon_intensity, e.moon_intensity);
    v[14] = [
        e.moon_disc_size * 0.008,
        if moon_tex { 1.0 } else { 0.0 },
        if stars { 1.0 } else { 0.0 },
        if e.moon { 1.0 } else { 0.0 },
    ];
    v[15] = [
        if e.clouds { 1.0 } else { 0.0 },
        e.cloud_coverage,
        e.cloud_scale,
        0.0,
    ];
    v[16] = v4(e.cloud_light, e.cloud_opacity);
    v[17] = v4(e.cloud_shadow, e.cloud_altitude);
    v[18] = [e.cloud_wind.x, e.cloud_wind.y, 0.0, 0.0];
    u
}

impl Renderer {
    /// Set (or clear with `None`) the environment used by the next frames. Without one the
    /// renderer keeps its default lighting and sky.
    pub fn set_environment(&mut self, env: Option<Environment>) {
        self.env.env = env;
    }

    /// The current environment.
    pub fn environment(&self) -> Option<&Environment> {
        self.env.env.as_ref()
    }

    /// Provide the star field and moon textures of `skydome.ytd` (both optional; they are
    /// uploaded once and kept). Without them the stars are skipped and the moon is a plain disc.
    pub fn set_sky_textures(&mut self, stars: Option<&TextureInput>, moon: Option<&TextureInput>) {
        self.env.star_tex = stars.and_then(|t| self.resolve_texture(t, false, "starfield"));
        self.env.moon_tex = moon.and_then(|t| self.resolve_texture(t, false, "moon"));
        self.env.textures_dirty = true;
    }

    /// Create the sky pass on first use, refresh its bind group after texture changes and
    /// upload the uniforms. Call before recording the frame.
    pub(super) fn env_prepare(&mut self) {
        let Some(env) = self.env.env.as_ref() else {
            return;
        };
        if !env.skydome {
            return;
        }
        if self.env.gpu.is_none() {
            // same entries as the renderer's group 0 layout (deduplicated by wgpu, so the
            // renderer's globals bind group is compatible)
            let globals_layout =
                self.device
                    .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("cw env globals layout"),
                        entries: &super::shadows::globals_layout_entries(),
                    });
            let layout = sky::layout(&self.device);
            let pipeline = sky::pipeline(&self.device, &globals_layout, &layout, COMMON);
            let ubuf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cw env sky ubuf"),
                    contents: bytemuck::bytes_of(&sky::SkyUniform::default()),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
            let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("cw env sky sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            });
            let bind_group = self.env_bind_group(&layout, &ubuf, &sampler);
            self.env.gpu = Some(SkyGpu {
                pipeline,
                layout,
                ubuf,
                sampler,
                bind_group,
            });
            self.env.textures_dirty = false;
        } else if self.env.textures_dirty {
            if let Some(gpu) = self.env.gpu.as_ref() {
                let bg = self.env_bind_group(&gpu.layout, &gpu.ubuf, &gpu.sampler);
                if let Some(gpu) = self.env.gpu.as_mut() {
                    gpu.bind_group = bg;
                }
            }
            self.env.textures_dirty = false;
        }
        let (Some(gpu), Some(env)) = (self.env.gpu.as_ref(), self.env.env.as_ref()) else {
            return;
        };
        let u = pack_sky(
            env,
            self.env.star_tex.is_some(),
            self.env.moon_tex.is_some(),
        );
        self.queue
            .write_buffer(&gpu.ubuf, 0, bytemuck::bytes_of(&u));
    }

    /// "Reload shaders" hook: a new sky pipeline from the current WGSL sources (see
    /// `crate::shader_src`), or `None` while the sky pass was never created. Install it with
    /// [`Renderer::env_install_sky_pipeline`] when no error was reported.
    pub(super) fn env_rebuild_sky_pipeline(&self) -> Option<wgpu::RenderPipeline> {
        let gpu = self.env.gpu.as_ref()?;
        let globals_layout =
            self.device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("cw env globals layout"),
                    entries: &super::shadows::globals_layout_entries(),
                });
        let common = crate::shader_src::get("common.wgsl", COMMON);
        Some(sky::pipeline(
            &self.device,
            &globals_layout,
            &gpu.layout,
            &common,
        ))
    }

    /// Counterpart of [`Renderer::env_rebuild_sky_pipeline`].
    pub(super) fn env_install_sky_pipeline(&mut self, pipeline: wgpu::RenderPipeline) {
        if let Some(gpu) = self.env.gpu.as_mut() {
            gpu.pipeline = pipeline;
        }
    }

    fn env_bind_group(
        &self,
        layout: &wgpu::BindGroupLayout,
        ubuf: &wgpu::Buffer,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        let stars = self.env.star_tex.as_ref().unwrap_or(&self.white);
        let moon = self.env.moon_tex.as_ref().unwrap_or(&self.white);
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw env sky bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&stars.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&moon.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    /// Override the lighting values of the globals with the environment's.
    pub(super) fn env_override_globals(&self, g: &mut Globals) {
        let Some(e) = self.env.env.as_ref() else {
            return;
        };
        // HDR target: the shaders keep values above 1 for the tone mapping (post.rs)
        g.grid[2] = if e.hdr { 1.0 } else { 0.0 };
        if !e.lighting {
            return;
        }
        let d = e.light_dir.normalize_or(Vec3::Z);
        g.sun_dir = [d.x, d.y, d.z, 0.0];
        let max_light = if e.hdr { 64.0 } else { 8.0 };
        let c = to_linear(e.light_colour.min(Vec3::splat(max_light)));
        g.sun_color = [c.x, c.y, c.z, 0.0];
        let amb = to_linear(e.light_amb_colour) * 0.5;
        let (nat_up, nat_down) = (to_linear(e.natural_up), to_linear(e.natural_down));
        let (art_up, art_down) = (to_linear(e.artificial_up), to_linear(e.artificial_down));
        g.amb_nat_up = [nat_up.x, nat_up.y, nat_up.z, 1.0];
        g.amb_nat_down = [nat_down.x, nat_down.y, nat_down.z, 1.0];
        g.amb_art_up = [art_up.x, art_up.y, art_up.z, 1.0];
        g.amb_art_down = [art_down.x, art_down.y, art_down.z, 1.0];
        g.amb_dir = [amb.x, amb.y, amb.z, 1.0];
        let up = nat_up + art_up + amb;
        let down = nat_down + art_down + amb;
        g.sky_zenith = [up.x, up.y, up.z, 1.0];
        g.sky_horizon = [up.x, up.y, up.z, 1.0];
        g.ground = [down.x, down.y, down.z, 1.0];
        g.params[3] = 1.0;
    }

    /// Draw the sky dome inside the main pass. Returns false when the environment has no sky
    /// (the caller then draws the default gradient).
    pub(super) fn env_draw_sky(&self, pass: &mut wgpu::RenderPass<'_>) -> bool {
        let (Some(env), Some(gpu)) = (self.env.env.as_ref(), self.env.gpu.as_ref()) else {
            return false;
        };
        if !env.skydome {
            return false;
        }
        pass.set_pipeline(&gpu.pipeline);
        pass.set_bind_group(1, &gpu.bind_group, &[]);
        pass.draw(0..3, 0..1);
        true
    }
}
