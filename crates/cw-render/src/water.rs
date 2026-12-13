//! Water surface rendering (water.xml quads) as CodeWalker's `WaterShader` draws them.
//!
//! CodeWalker draws every `WaterQuad` as a flat quad (or one of four triangles, by `Type`) with
//! the corner values `a1..a4` as vertex colour (`RenderableWaterQuad`) and shades it with
//! `WaterPS`: the surface normal is the "ripple normal" made of two animated lookups of
//! `waterbump` and `waterbump2` (`graphics.ytd`) whose strength follows the vertex value, the
//! colour is the `waterfog` texture looked up by the world XY position over the map
//! (-4000..4500, -4000..8000), and the result is lit by the directional light (and the shadow
//! map) with a specular term; there is no reflection or refraction.
//!
//! The ripple scrolls with `gFlowParams` (two phase shifted sawtooth timers blended by two
//! triangle waves) at `RippleSpeed 2.1`, `RippleScale 0.02`, `RippleBumpiness 4.5`, specular
//! intensity 4.2 like `WaterShader.RenderWaterQuad`.
//!
//! Water inside drawables: geometry whose shader is a `water_*` one (`water_river`,
//! `water_shallow`, `water_fountain`, `water_poolenv`, foam and decals, ...) is drawn by the same
//! shader like CodeWalker's `WaterShader.RenderGeometryBatches` does: [`WaterMesh`] holds the per
//! mesh data (foam / flow textures, shader mode, ripple parameters) and `shaders/water_geom.wgsl`
//! the vertex / pixel stage (flow from the `FlowSampler`, ripple normal, `BumpSampler` normal,
//! diffuse / foam colour, foam alpha modes). The meshes are drawn alpha blended without depth
//! writes in the blended pass of the scene (see `fx_glue.rs`).
//!
//! The app loads the textures from `graphics.ytd` and hands them over with
//! [`WorldFx::set_water_textures`](crate::fx::WorldFx::set_water_textures); without them the
//! surface is flat (neutral bump) with the default colour `(0.1, 0.18, 0.25, 0.8)`.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;

use crate::input::TextureInput;
use crate::renderer::{COLOR_FORMAT, DEPTH_FORMAT, SAMPLES};
use crate::texture::{self, GpuTexture};

/// One water quad as read from `water.xml`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterQuadInput {
    /// Minimum X/Y.
    pub min: [f32; 2],
    /// Maximum X/Y.
    pub max: [f32; 2],
    /// Water level.
    pub z: f32,
    /// Quad type: 0 = two triangles, 1..=4 = one triangle (corner omitted).
    pub ty: i32,
    /// Corner values `a1..a4` (0..255): minXminY, maxXminY, minXmaxY, maxXmaxY.
    pub alpha: [f32; 4],
    /// Wave amplitude of the wave quad covering this quad (not used by CodeWalker's shader).
    pub amplitude: f32,
    /// Wave direction (unit vector, XY; not used by CodeWalker's shader).
    pub direction: [f32; 2],
}

/// The textures of the water shader (`graphics.ytd`: `waterbump`, `waterbump2`, `waterfog`).
#[derive(Clone, Debug, Default)]
pub struct WaterTextures {
    /// `waterbump` (`WaterBumpSampler`).
    pub bump: Option<TextureInput>,
    /// `waterbump2` (`WaterBumpSampler2`).
    pub bump2: Option<TextureInput>,
    /// `waterfog` (`WaterFog`, the colour of the water over the map).
    pub fog: Option<TextureInput>,
}

/// Name hash of `waterbump` in `graphics.ytd`.
pub const WATERBUMP_HASH: u32 = 2_826_194_296;
/// Name hash of `waterbump2` in `graphics.ytd`.
pub const WATERBUMP2_HASH: u32 = 209_023_451;
/// Name hash of `waterfog` in `graphics.ytd`.
pub const WATERFOG_HASH: u32 = 4_047_019_542;

/// World rectangle covered by the `waterfog` texture (`WaterFogParams`: min and max corner).
pub const FOG_MIN: [f32; 2] = [-4000.0, -4000.0];
/// See [`FOG_MIN`].
pub const FOG_MAX: [f32; 2] = [4500.0, 8000.0];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct WaterVertex {
    pos: [f32; 3],
    /// Vertex colour value (`a / 255`, the shader's `Colour0.r`).
    value: f32,
    /// Texture coordinates (`RenderableWaterQuad`: metres from the quad's minimum corner).
    uv: [f32; 2],
}

/// Triangle vertices of a quad (`RenderableWaterQuad.Init`).
pub fn quad_vertices(q: &WaterQuadInput) -> Vec<[f32; 3]> {
    let c = [
        [q.min[0], q.min[1], q.z],
        [q.max[0], q.min[1], q.z],
        [q.min[0], q.max[1], q.z],
        [q.max[0], q.max[1], q.z],
    ];
    let idx: &[usize] = match q.ty {
        0 => &[0, 2, 1, 1, 2, 3],
        1 => &[0, 1, 2],
        2 => &[0, 3, 2],
        3 => &[1, 3, 2],
        4 => &[0, 1, 3],
        _ => &[],
    };
    idx.iter().map(|&i| c[i]).collect()
}

fn alpha_of(q: &WaterQuadInput, p: [f32; 3]) -> f32 {
    // nearest corner value
    let cx = if (p[0] - q.min[0]).abs() < (p[0] - q.max[0]).abs() {
        0
    } else {
        1
    };
    let cy = if (p[1] - q.min[1]).abs() < (p[1] - q.max[1]).abs() {
        0
    } else {
        1
    };
    q.alpha[cy * 2 + cx] / 255.0
}

/// Vertex list for all quads (6 vertices per full quad).
pub(crate) fn build_vertices(quads: &[WaterQuadInput]) -> Vec<WaterVertex> {
    let mut v = Vec::with_capacity(quads.len() * 6);
    for q in quads {
        for p in quad_vertices(q) {
            v.push(WaterVertex {
                pos: p,
                value: alpha_of(q, p),
                uv: [p[0] - q.min[0], p[1] - q.min[1]],
            });
        }
    }
    v
}

/// `gFlowParams` of `WaterShader.SetSceneVars` for a time in seconds.
pub fn flow_params(time: f32) -> [f32; 4] {
    let phspd = 4.0f32;
    let phspdi = 1.0 / phspd;
    let phspdh = phspd * 0.5;
    let t = time.rem_euclid(1000.0);
    let ta = t * 2.0;
    let tb = ta + phspdh;
    let t1 = (ta * phspdi - (ta * phspdi).floor()) * phspd;
    let t2 = (tb * phspdi - (tb * phspdi).floor()) * phspd;
    let s1 = (if t1 < phspdh { t1 } else { phspd - t1 }) * phspdi;
    let s2 = (if t2 < phspdh { t2 } else { phspd - t2 }) * phspdi;
    [t1 * 0.5, t2 * 0.5, s1, s2]
}

/// Uniform block `WaterGlobals` of `water.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct WaterUniform {
    /// `gFlowParams`.
    flow: [f32; 4],
    /// `WaterFogParams`: xy base location, zw inverse size.
    fog: [f32; 4],
    /// x `RippleSpeed`, y `RippleScale`, z `RippleBumpiness`, w specular intensity.
    ripple: [f32; 4],
    /// x bump textures ready, y fog texture ready, z time in seconds, w unused.
    flags: [f32; 4],
    /// Render mode: x 0 = regular shading, else 1 + kind (0 single texture, 1 tangents,
    /// 2 vertex colour, 3 texture coordinates).
    mode: [f32; 4],
    /// rgb light ambient colour (linear), w 1 when set (otherwise the hemisphere is used).
    amb: [f32; 4],
    /// rgb default water colour (display space), w alpha without the fog texture.
    colour: [f32; 4],
}

/// `GeomVars` of `water_geom.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GeomUniform {
    /// x diffuse texture used, y bump (normal) texture used, z foam texture used, w flow used.
    flags: [u32; 4],
    /// x `ShaderMode`.
    mode: [u32; 4],
    /// x `RippleSpeed`, y `RippleScale`, z `RippleBumpiness`.
    ripple: [f32; 4],
    /// `WaveOffset`, `WaterHeight`, `WaveMovement`, `HeightOpacity`.
    wave: [f32; 4],
}

/// Per mesh GPU data of a drawable `water_*` mesh (group 3 of `water_geom.wgsl`).
pub struct WaterMesh {
    pub(crate) bg: wgpu::BindGroup,
    /// Foam / decal shader: drawn with a depth bias over the water surface.
    pub(crate) overlay: bool,
    _ubuf: wgpu::Buffer,
    _textures: Vec<Arc<GpuTexture>>,
}

/// Per frame values of the water pass.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WaterFrame {
    pub time: f32,
    pub specular: bool,
    pub ambient: Option<[f32; 3]>,
    pub colour: [f32; 3],
    pub opacity: f32,
    /// Render mode (see [`WaterUniform::mode`]).
    pub mode: [f32; 4],
}

/// GPU state of the water pass.
pub struct WaterRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    supports_bc: bool,
    pub(crate) module: wgpu::ShaderModule,
    pipeline: wgpu::RenderPipeline,
    /// The water quads blended into the deferred G-buffer (`fs_gbuffer`, depth written like
    /// CodeWalker's water quads).
    pipeline_gbuffer: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// Pipeline layout of the drawable water meshes: globals, the water group, the mesh material
    /// (group 2 of `water_geom.wgsl`) and the per mesh water group.
    pub(crate) geom_layout: wgpu::PipelineLayout,
    mesh_layout: wgpu::BindGroupLayout,
    /// Pipelines of the drawable water meshes, by `(overlay, wireframe)`; built on demand by
    /// `fx_glue.rs`.
    pub(crate) geom_pipelines: HashMap<(bool, bool, bool), wgpu::RenderPipeline>,
    sampler: wgpu::Sampler,
    ubuf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    bump: Option<GpuTexture>,
    bump2: Option<GpuTexture>,
    fog: Option<GpuTexture>,
    /// 1x1 neutral textures standing in for missing ones.
    neutral: GpuTexture,
    vbuf: Option<wgpu::Buffer>,
    count: u32,
    /// Number of quads currently uploaded.
    pub quad_count: usize,
}

pub(crate) const ALPHA_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};

pub(crate) fn depth_no_write() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Greater),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

pub(crate) fn msaa() -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: SAMPLES,
        mask: !0,
        alpha_to_coverage_enabled: false,
    }
}

impl WaterRenderer {
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals_layout: &wgpu::BindGroupLayout,
        material_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let src = format!(
            "{}\n{}\n{}",
            crate::shader_src!("common.wgsl"),
            crate::shader_src!("water.wgsl"),
            crate::shader_src!("water_geom.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw water"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw water layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex(1),
                tex(2),
                tex(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw water pl"),
            bind_group_layouts: &[Some(globals_layout), Some(&layout)],
            immediate_size: 0,
        });
        // per mesh water group: geometry vars, foam, flow, sampler
        let mesh_tex = |binding, vis| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let mesh_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw water mesh layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: vf,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                mesh_tex(1, wgpu::ShaderStages::FRAGMENT),
                mesh_tex(2, vf),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: vf,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let geom_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw water geometry pl"),
            bind_group_layouts: &[
                Some(globals_layout),
                Some(&layout),
                Some(material_layout),
                Some(&mesh_layout),
            ],
            immediate_size: 0,
        });
        const ATTRS: [wgpu::VertexAttribute; 3] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x2];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cw water"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<WaterVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &ATTRS,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(depth_no_write()),
            multisample: msaa(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(ALPHA_BLEND),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let gbuffer_targets = crate::renderer::deferred::gbuffer_blend_targets();
        let pipeline_gbuffer = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cw water gbuffer"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<WaterVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &ATTRS,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                depth_write_enabled: Some(true),
                ..depth_no_write()
            }),
            multisample: msaa(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_gbuffer"),
                compilation_options: Default::default(),
                targets: &gbuffer_targets,
            }),
            multiview_mask: None,
            cache: None,
        });
        // `texsampler`: wrap, trilinear
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cw water sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw water globals"),
            size: std::mem::size_of::<WaterUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let supports_bc = device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        // neutral grey: the bump lookups then produce no ripple and the fog is a mid colour
        let neutral = texture::upload(
            device,
            queue,
            false,
            &TextureInput::rgba8(None, 1, 1, vec![128, 128, 128, 255]),
            false,
            "cw water neutral",
        )
        .expect("1x1 rgba8 texture");
        let bind_group = make_bind_group(device, &layout, &ubuf, [&neutral; 3], &sampler);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            supports_bc,
            module,
            pipeline,
            pipeline_gbuffer,
            layout,
            geom_layout,
            mesh_layout,
            geom_pipelines: HashMap::new(),
            sampler,
            bind_group,
            ubuf,
            bump: None,
            bump2: None,
            fog: None,
            neutral,
            vbuf: None,
            count: 0,
            quad_count: 0,
        }
    }

    /// Take the shader module and pipelines of `fresh` (a renderer made from the current WGSL
    /// sources) and forget the drawable water pipelines so they are rebuilt from the new module
    /// ("Reload shaders").
    pub(crate) fn swap_shaders(&mut self, fresh: &mut WaterRenderer) {
        std::mem::swap(&mut self.module, &mut fresh.module);
        std::mem::swap(&mut self.pipeline, &mut fresh.pipeline);
        std::mem::swap(&mut self.pipeline_gbuffer, &mut fresh.pipeline_gbuffer);
        self.geom_pipelines.clear();
    }

    /// Per mesh data of a drawable water mesh. `foam` / `flow` are the resolved textures (the
    /// neutral placeholder is bound when missing).
    pub(crate) fn make_mesh(
        &self,
        ext: &crate::materials::WaterExt,
        diffuse: bool,
        bump: bool,
        foam: Option<Arc<GpuTexture>>,
        flow: Option<Arc<GpuTexture>>,
        name: &str,
    ) -> WaterMesh {
        let u = GeomUniform {
            flags: [
                diffuse as u32,
                bump as u32,
                foam.is_some() as u32,
                flow.is_some() as u32,
            ],
            mode: [ext.mode, 0, 0, 0],
            ripple: [
                ext.ripple_speed,
                ext.ripple_scale,
                ext.ripple_bumpiness,
                0.0,
            ],
            wave: ext.wave,
        };
        let ubuf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cw water mesh uniform"),
                contents: bytemuck::bytes_of(&u),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let neutral = &self.neutral;
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(name),
            layout: &self.mesh_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &foam.as_ref().map_or(neutral, |t| t.as_ref()).view,
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &flow.as_ref().map_or(neutral, |t| t.as_ref()).view,
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        WaterMesh {
            bg,
            overlay: ext.mode != 0,
            _ubuf: ubuf,
            _textures: foam.into_iter().chain(flow).collect(),
        }
    }

    /// Does a drawable water mesh pipeline for this key exist?
    pub(crate) fn has_geom_pipeline(&self, overlay: bool, wireframe: bool, gbuffer: bool) -> bool {
        self.geom_pipelines
            .contains_key(&(overlay, wireframe, gbuffer))
    }

    /// The group 1 bind group (water globals, bump and fog textures) of the drawable meshes.
    pub(crate) fn globals_bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    fn rebuild_bind_group(&mut self) {
        let n = &self.neutral;
        self.bind_group = make_bind_group(
            &self.device,
            &self.layout,
            &self.ubuf,
            [
                self.bump.as_ref().unwrap_or(n),
                self.bump2.as_ref().unwrap_or(n),
                self.fog.as_ref().unwrap_or(n),
            ],
            &self.sampler,
        );
    }

    /// Replace the shader textures.
    pub(crate) fn set_textures(&mut self, t: &WaterTextures) {
        let up = |input: &Option<TextureInput>, srgb: bool, what: &str| {
            input.as_ref().and_then(|i| {
                texture::upload(&self.device, &self.queue, self.supports_bc, i, srgb, what)
                    .map_err(|e| log::warn!("{what}: {e}"))
                    .ok()
            })
        };
        self.bump = up(&t.bump, false, "cw waterbump");
        self.bump2 = up(&t.bump2, false, "cw waterbump2");
        self.fog = up(&t.fog, true, "cw waterfog");
        self.rebuild_bind_group();
    }

    /// Are both bump textures and the fog texture loaded?
    pub fn textures_ready(&self) -> (bool, bool) {
        (
            self.bump.is_some() && self.bump2.is_some(),
            self.fog.is_some(),
        )
    }

    /// Write the per frame uniforms.
    pub(crate) fn write_globals(&self, f: &WaterFrame) {
        let inv = [
            1.0 / (crate::water::FOG_MAX[0] - crate::water::FOG_MIN[0]),
            1.0 / (crate::water::FOG_MAX[1] - crate::water::FOG_MIN[1]),
        ];
        let (bumps, fog) = self.textures_ready();
        let amb = f.ambient.unwrap_or([0.0; 3]);
        let u = WaterUniform {
            flow: flow_params(f.time),
            fog: [FOG_MIN[0], FOG_MIN[1], inv[0], inv[1]],
            ripple: [2.1, 0.02, 4.5, if f.specular { 4.2 } else { 0.0 }],
            flags: [bumps as u32 as f32, fog as u32 as f32, f.time, 0.0],
            mode: f.mode,
            amb: [amb[0], amb[1], amb[2], f.ambient.is_some() as u32 as f32],
            colour: [f.colour[0], f.colour[1], f.colour[2], f.opacity],
        };
        self.queue
            .write_buffer(&self.ubuf, 0, bytemuck::bytes_of(&u));
    }

    /// Replace the quads to draw.
    pub(crate) fn set_quads(&mut self, device: &wgpu::Device, quads: &[WaterQuadInput]) {
        let v = build_vertices(quads);
        self.quad_count = quads.len();
        self.count = v.len() as u32;
        self.vbuf = if v.is_empty() {
            None
        } else {
            Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cw water vertices"),
                    contents: bytemuck::cast_slice(&v),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            )
        };
    }

    /// Record the draw. Group 0 (globals) must be bound; group 1 is set here.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) -> u32 {
        self.draw_with(pass, &self.pipeline)
    }

    /// Record the draw into the deferred G-buffer (see [`WaterRenderer::draw`]).
    pub(crate) fn draw_gbuffer(&self, pass: &mut wgpu::RenderPass<'_>) -> u32 {
        self.draw_with(pass, &self.pipeline_gbuffer)
    }

    fn draw_with(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline) -> u32 {
        let Some(buf) = &self.vbuf else { return 0 };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, buf.slice(..));
        pass.draw(0..self.count, 0..1);
        1
    }
}

fn make_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ubuf: &wgpu::Buffer,
    tex: [&GpuTexture; 3],
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: ubuf.as_entire_binding(),
    }];
    for (i, t) in tex.iter().enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: 1 + i as u32,
            resource: wgpu::BindingResource::TextureView(&t.view),
        });
    }
    entries.push(wgpu::BindGroupEntry {
        binding: 4,
        resource: wgpu::BindingResource::Sampler(sampler),
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cw water bg"),
        layout,
        entries: &entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(ty: i32) -> WaterQuadInput {
        WaterQuadInput {
            min: [0.0, 0.0],
            max: [10.0, 20.0],
            z: 3.0,
            ty,
            alpha: [10.0, 20.0, 30.0, 40.0],
            amplitude: 0.1,
            direction: [1.0, 0.0],
        }
    }

    #[test]
    fn triangle_counts() {
        assert_eq!(quad_vertices(&q(0)).len(), 6);
        for t in 1..=4 {
            assert_eq!(quad_vertices(&q(t)).len(), 3);
        }
        assert!(quad_vertices(&q(9)).is_empty());
        let v = build_vertices(&[q(0), q(1)]);
        assert_eq!(v.len(), 9);
        // corner (maxX, maxY) has a4
        assert!(v.iter().any(|x| x.pos[0] == 10.0
            && x.pos[1] == 20.0
            && (x.value - 40.0 / 255.0).abs() < 1e-6));
    }

    #[test]
    fn flow_params_cycle() {
        // two seconds make one period of the sawtooth timers
        let a = flow_params(0.3);
        let b = flow_params(2.3);
        for i in 0..4 {
            assert!((a[i] - b[i]).abs() < 1e-3, "{a:?} {b:?}");
        }
        // the triangle waves stay within 0..1 and the flow offsets within 0..2
        for k in 0..200 {
            let f = flow_params(k as f32 * 0.137);
            assert!(f[0] >= 0.0 && f[0] <= 2.0 && f[1] >= 0.0 && f[1] <= 2.0);
            assert!(f[2] >= 0.0 && f[2] <= 1.0 && f[3] >= 0.0 && f[3] <= 1.0);
        }
        // s1 and s2 are half a period apart: never both zero
        assert!(flow_params(0.0)[2] + flow_params(0.0)[3] > 0.4);
    }

    #[test]
    fn uniform_size() {
        assert_eq!(std::mem::size_of::<WaterUniform>(), 112);
        assert_eq!(std::mem::size_of::<WaterVertex>(), 24);
        assert_eq!(std::mem::size_of::<GeomUniform>(), 64);
    }
}
