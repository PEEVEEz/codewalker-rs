//! World effects state: water, grass, LOD / distant lights and the material variants.
//!
//! [`WorldFx`] lives inside the [`Renderer`](crate::Renderer) (`renderer.fx_mut()`); the app feeds
//! it plain data (water quads, grass batches, light sprites) and options, the renderer draws it
//! inside the main scene pass (see `fx_glue.rs`).
//!
//! Time of day: set [`FxOptions::night_factor`] (0 = day, 1 = night). Lights and `*emissivenight*`
//! materials follow it; if an environment system is present the app should feed its night factor.

use std::collections::HashMap;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;

use crate::clouds::{CloudLayerInput, CloudParams, CloudRenderer};
use crate::grass::{GrassBatchInput, GrassRenderer};
use crate::input::TextureInput;
use crate::lights::{LightSprite, LightsRenderer};
use crate::water::{WaterFrame, WaterQuadInput, WaterRenderer, WaterTextures};

/// Options of the world effects.
#[derive(Clone, Debug)]
pub struct FxOptions {
    /// Draw water quads ("Show water quads").
    pub water: bool,
    /// Draw grass batches ("Show grass").
    pub grass: bool,
    /// Draw LOD lights ("LOD lights").
    pub lod_lights: bool,
    /// Draw distant LOD lights.
    pub distant_lights: bool,
    /// Use the material variants (terrain blending, tint palettes, emissive, decals). When off,
    /// meshes with a material extension draw with the regular shader.
    pub material_variants: bool,
    /// 0 = day, 1 = full night.
    pub night_factor: f32,
    /// Animation time in seconds; `None` uses the time since the renderer was created.
    pub time: Option<f32>,
    /// Wind (x, y) for grass sway, roughly 0..1.
    pub wind: [f32; 2],
    /// Water colour used while the `waterfog` texture is missing (CodeWalker: 0.1, 0.18, 0.25,
    /// display space).
    pub water_colour: [f32; 3],
    /// Alpha of the water without the `waterfog` texture (CodeWalker: 0.8).
    pub water_opacity: f32,
    /// Specular highlight of the water (CodeWalker "Specular" light option).
    pub water_specular: bool,
    /// Ambient colour of the light, linear (the water is lit by this and the directional light
    /// only). Set from the environment by the renderer when it has one.
    pub light_ambient: Option<[f32; 3]>,
    /// Multiplier of the light sprite sizes.
    pub light_size: f32,
    /// Multiplier of the grass sway.
    pub grass_sway: f32,
}

impl Default for FxOptions {
    fn default() -> Self {
        Self {
            water: true,
            grass: true,
            lod_lights: true,
            distant_lights: true,
            material_variants: true,
            night_factor: 0.0,
            time: None,
            wind: [0.4, 0.2],
            water_colour: [0.1, 0.18, 0.25],
            water_opacity: 0.8,
            water_specular: true,
            light_ambient: None,
            light_size: 1.0,
            grass_sway: 1.0,
        }
    }
}

/// Counters of the last frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FxStats {
    /// Draw calls issued by the effects.
    pub draw_calls: u32,
    /// Grass instances drawn.
    pub grass_instances: u64,
    /// Variant pipeline meshes drawn.
    pub variant_meshes: u32,
    /// `set_pipeline` calls of the effects.
    pub pipeline_sets: u32,
    /// `set_bind_group` calls of the effects.
    pub bind_group_sets: u32,
    /// Vertex / index buffer binds of the effects.
    pub buffer_sets: u32,
}

impl FxStats {
    /// Add the counters of `o` (the effects drawn in several steps of a frame).
    pub fn add(&mut self, o: &FxStats) {
        self.draw_calls += o.draw_calls;
        self.grass_instances += o.grass_instances;
        self.variant_meshes += o.variant_meshes;
        self.pipeline_sets += o.pipeline_sets;
        self.bind_group_sets += o.bind_group_sets;
        self.buffer_sets += o.buffer_sets;
    }
}

/// GPU copy of the per-frame values (`FxGlobals` in `fx_common.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct FxGlobalsRaw {
    pub time: [f32; 4],
    pub water: [f32; 4],
    pub params: [f32; 4],
    /// Render mode of the grass (see `FxGlobals` in `fx_common.wgsl`).
    pub mode: [f32; 4],
}

/// Key of a material variant pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct VariantKey {
    pub terrain: bool,
    pub billboard: bool,
    pub blend: bool,
    pub decal: bool,
    /// `BasicPS` decal mode 3 (`decal_normal_only`, `mirror_decal`, `reflect_decal`: only the
    /// G-buffer normals) or 4 (`decal_spec_only`, `spec_decal`: only the specular), 0 = other.
    /// Only the blended G-buffer pipelines of a decal differ; forward draws them as decals.
    pub decal_mode: u8,
    pub cull: bool,
    pub polygon_line: bool,
    /// Deferred shading: the G-buffer pipeline (`fs_gbuffer`, opaque / cutout only).
    pub gbuffer: bool,
}

/// World effects (see the module docs).
pub struct WorldFx {
    /// Options; change freely between frames.
    pub options: FxOptions,
    /// Statistics of the last frame.
    pub stats: FxStats,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    start: Instant,
    pub(crate) fxg_buf: wgpu::Buffer,
    pub(crate) fxg_bg: wgpu::BindGroup,
    pub(crate) ext_layout: wgpu::BindGroupLayout,
    pub(crate) water: WaterRenderer,
    pub(crate) grass: GrassRenderer,
    pub(crate) lights: LightsRenderer,
    pub(crate) clouds: CloudRenderer,
    pub(crate) variants: HashMap<VariantKey, wgpu::RenderPipeline>,
    pub(crate) variant_shader: wgpu::ShaderModule,
    pub(crate) variant_layout: wgpu::PipelineLayout,
    pub(crate) has_variants: bool,
    /// Some mesh is a drawable `water_*` mesh (the water geometry pipelines are needed).
    pub(crate) has_water_meshes: bool,
    /// Some mesh is a decal of mode 3 / 4 (the G-buffer pipelines of those are needed).
    pub(crate) has_decal_modes: bool,
    /// The render mode of this frame for the grass and the water quads (set by the renderer):
    /// x 0 = regular shading, else 1 + kind, y index, z texture sampler, w texture coordinates.
    pub(crate) rm_mode: [f32; 4],
}

impl WorldFx {
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals_layout: &wgpu::BindGroupLayout,
        material_layout: &wgpu::BindGroupLayout,
        mesh_vertex: wgpu::VertexBufferLayout<'static>,
    ) -> Self {
        let fx_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw fx layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let fxg_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw fx globals"),
            size: std::mem::size_of::<FxGlobalsRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let fxg_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw fx bg"),
            layout: &fx_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: fxg_buf.as_entire_binding(),
            }],
        });
        let ext_layout = crate::materials::ext_layout(device);
        let variant_src = format!(
            "{}\n{}",
            crate::shader_src!("common.wgsl"),
            crate::shader_src!("materials.wgsl")
        );
        let variant_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw materials"),
            source: wgpu::ShaderSource::Wgsl(variant_src.into()),
        });
        let variant_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw materials layout"),
            bind_group_layouts: &[
                Some(globals_layout),
                Some(material_layout),
                Some(&ext_layout),
            ],
            immediate_size: 0,
        });
        Self {
            options: FxOptions::default(),
            stats: FxStats::default(),
            water: WaterRenderer::new(device, queue, globals_layout, material_layout),
            grass: GrassRenderer::new(
                device,
                globals_layout,
                material_layout,
                &fx_layout,
                mesh_vertex,
            ),
            lights: LightsRenderer::new(device, queue, globals_layout, &fx_layout),
            clouds: CloudRenderer::new(device, queue, globals_layout),
            device: device.clone(),
            queue: queue.clone(),
            start: Instant::now(),
            fxg_buf,
            fxg_bg,
            ext_layout,
            variants: HashMap::new(),
            variant_shader,
            variant_layout,
            has_variants: false,
            has_water_meshes: false,
            has_decal_modes: false,
            rm_mode: [0.0; 4],
        }
    }

    /// Take the shader modules and pipelines of `fresh` (a `WorldFx` made from the current WGSL
    /// sources, "Reload shaders"): water, grass, lights, clouds and the material variants. The
    /// variant pipelines are rebuilt on demand from the new module.
    pub(crate) fn swap_shaders(&mut self, fresh: &mut WorldFx) {
        self.water.swap_shaders(&mut fresh.water);
        self.grass.swap_shaders(&mut fresh.grass);
        self.lights.swap_shaders(&mut fresh.lights);
        self.clouds.swap_shaders(&mut fresh.clouds);
        std::mem::swap(&mut self.variant_shader, &mut fresh.variant_shader);
        self.variants.clear();
    }

    /// Animation time in seconds.
    pub fn time(&self) -> f32 {
        self.options
            .time
            .unwrap_or_else(|| self.start.elapsed().as_secs_f32())
    }

    pub(crate) fn write_globals(&self) {
        self.water.write_globals(&WaterFrame {
            time: self.time(),
            specular: self.options.water_specular,
            ambient: self.options.light_ambient,
            colour: self.options.water_colour,
            opacity: self.options.water_opacity,
            mode: self.rm_mode,
        });
        let o = &self.options;
        let g = FxGlobalsRaw {
            time: [
                self.time(),
                o.night_factor.clamp(0.0, 1.0),
                o.wind[0],
                o.wind[1],
            ],
            water: [
                o.water_colour[0],
                o.water_colour[1],
                o.water_colour[2],
                o.water_opacity,
            ],
            params: [o.light_size, o.grass_sway, 0.0, 0.0],
            mode: self.rm_mode,
        };
        self.queue
            .write_buffer(&self.fxg_buf, 0, bytemuck::bytes_of(&g));
    }

    // ---------------------------------------------------------------- water

    /// Replace the water quads to draw (upload happens now; call only when they change).
    pub fn set_water_quads(&mut self, quads: &[WaterQuadInput]) {
        self.water.set_quads(&self.device, quads);
    }

    /// Set the water shader textures of `graphics.ytd` (`waterbump`, `waterbump2`, `waterfog`).
    pub fn set_water_textures(&mut self, textures: &WaterTextures) {
        self.water.set_textures(textures);
    }

    /// Which water textures are loaded: `(bump textures, fog texture)`.
    pub fn water_textures_ready(&self) -> (bool, bool) {
        self.water.textures_ready()
    }

    /// Number of water quads currently uploaded.
    pub fn water_quad_count(&self) -> usize {
        self.water.quad_count
    }

    // ---------------------------------------------------------------- grass

    /// Is the grass batch with this key resident?
    pub fn has_grass_batch(&self, key: u64) -> bool {
        self.grass.contains(key)
    }

    /// Upload (or replace) a grass batch.
    pub fn upload_grass_batch(&mut self, key: u64, batch: &GrassBatchInput) {
        self.grass.upload(&self.device, key, batch);
    }

    /// Drop a grass batch.
    pub fn remove_grass_batch(&mut self, key: u64) {
        self.grass.remove(key);
    }

    /// Drop all grass batches.
    pub fn clear_grass(&mut self) {
        self.grass.clear();
    }

    /// Number of resident grass batches.
    pub fn grass_batch_count(&self) -> usize {
        self.grass.batch_count()
    }

    /// The batches to draw this frame (keys of uploaded batches; unknown keys are ignored).
    pub fn set_visible_grass(&mut self, keys: &[u64]) {
        self.grass.set_visible(keys);
    }

    // ---------------------------------------------------------------- clouds

    /// Replace the cloud hat layers (the drawables of one `CloudHatFrag`). Call when the fragment
    /// changes; pass an empty slice to remove the clouds.
    pub fn set_cloud_layers(&mut self, layers: &[CloudLayerInput]) {
        self.clouds.set_layers(layers);
    }

    /// Per frame cloud colour / UV offsets (see [`CloudParams`]).
    pub fn set_clouds(&mut self, params: CloudParams) {
        self.clouds.set_params(params);
    }

    /// Number of cloud layers uploaded.
    pub fn cloud_layer_count(&self) -> usize {
        self.clouds.layer_count()
    }

    // ---------------------------------------------------------------- lights

    /// Replace the LOD light sprites.
    pub fn set_lod_lights(&mut self, sprites: &[LightSprite]) {
        self.lights.set_lod_lights(&self.device, sprites);
    }

    /// Set the `distant_light` texture of `graphics.ytd` (`None` = procedural glow).
    pub fn set_distant_light_texture(&mut self, texture: Option<&TextureInput>) {
        self.lights.set_distant_texture(texture);
    }

    /// Replace the distant light sprites.
    pub fn set_distant_lights(&mut self, sprites: &[LightSprite]) {
        self.lights.set_distant_lights(&self.device, sprites);
    }

    /// `(lod lights, distant lights)` currently uploaded.
    pub fn light_counts(&self) -> (u32, u32) {
        (self.lights.lod_count(), self.lights.distant_count())
    }
}
