//! Deferred shading (CodeWalker "Deferred shading", `Rendering/Shaders/DeferredScene.cs`).
//!
//! With deferred shading on (and lit shading, no wireframe, no debug render mode) the opaque and
//! cutout surfaces are drawn once, into a multisampled G-buffer (`GBufferOut` in `common.wgsl`:
//! albedo, normals, ambient occlusion / specular / emissive) plus the target's depth buffer,
//! instead of the forward scene pass. Then, into the scene colour target:
//! 1. the sky and clouds;
//! 2. a full screen directional light pass (CodeWalker `DirLightPS_MS`): sun / moon, ambient and
//!    cascaded shadows of every G-buffer sample, with the forward shaders' own lighting function
//!    (`surface_light`), so the result matches forward rendering;
//! 3. the point / spot / capsule lights given through [`Renderer::set_deferred_lights`] (and the
//!    HD lights), culled to the view, with CodeWalker's `DeferredLight` formula (`LightPS.hlsli`:
//!    `(1 - d) / (1 + d^2 * exponent)` attenuation, cone falloff, N.L).
//!
//! Both light passes run once per pixel over the MSAA samples and write the average to the
//! covered samples, so the final resolve gives the same antialiased edges as forward shading
//! (inside a surface, where every sample comes from one fragment, a pixel is lit once). Each
//! light is a screen rectangle at the depth of the far side of its bounds; the depth test drops
//! the surfaces behind them (CodeWalker draws light volumes) and a single sampled depth bounds
//! texture (nearest / farthest sample of each pixel) lets the shader drop the pixels out of reach
//! with one load.
//! Alpha blended meshes, decals, grass, water, LOD light sprites and the overlays are drawn
//! forward afterwards, depth tested against the G-buffer depth (renderer.rs).
//!
//! This file is compiled as a child module of `renderer` (`#[path]`).

use std::sync::OnceLock;

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use glam::Vec3;

use super::{AlphaMode, COMMON, DynBuffer, ModelId, RenderTarget, Renderer, SAMPLES, ViewOptions};

const SHADER: &str = include_str!("shaders/deferred.wgsl");

/// Type of a [`DeferredLight`] (CodeWalker `LightType` values).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeferredLightKind {
    /// Sphere of radius `falloff`.
    #[default]
    Point = 1,
    /// Cone along `direction`.
    Spot = 2,
    /// Line segment of length `capsule_extent` along `direction`, radius `falloff`.
    Capsule = 4,
}

/// A light drawn by the deferred light pass (CodeWalker `PSLightInstVars`).
#[derive(Clone, Copy, Debug)]
pub struct DeferredLight {
    /// Light type.
    pub kind: DeferredLightKind,
    /// World position.
    pub position: Vec3,
    /// Unit direction (spot axis, capsule axis).
    pub direction: Vec3,
    /// Colour including intensity, in display space (CodeWalker: `colour * intensity`;
    /// LOD lights use `rgb * intensity * 96`).
    pub colour: Vec3,
    /// Range.
    pub falloff: f32,
    /// Falloff exponent.
    pub falloff_exponent: f32,
    /// Spot inner cone angle (radians, from the axis).
    pub cone_inner: f32,
    /// Spot outer cone angle (radians, from the axis).
    pub cone_outer: f32,
    /// Capsule length.
    pub capsule_extent: f32,
}

impl Default for DeferredLight {
    fn default() -> Self {
        Self {
            kind: DeferredLightKind::Point,
            position: Vec3::ZERO,
            direction: -Vec3::Z,
            colour: Vec3::ONE,
            falloff: 10.0,
            falloff_exponent: 8.0,
            cone_inner: 0.3,
            cone_outer: 0.6,
            capsule_extent: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LightRaw {
    pos_falloff: [f32; 4],
    colour: [f32; 4],
    dir_exp: [f32; 4],
    cone: [f32; 4],
}

impl LightRaw {
    fn new(l: &DeferredLight) -> Self {
        let d = l.direction.normalize_or(-Vec3::Z);
        Self {
            pos_falloff: [
                l.position.x,
                l.position.y,
                l.position.z,
                l.falloff.max(1e-3),
            ],
            colour: [l.colour.x, l.colour.y, l.colour.z, 1.0],
            dir_exp: [d.x, d.y, d.z, l.falloff_exponent],
            cone: [
                l.cone_inner,
                l.cone_outer,
                l.capsule_extent,
                l.kind as u32 as f32,
            ],
        }
    }
}

/// Formats of the G-buffer targets (`GBufferOut` in `common.wgsl`).
const GB_FORMATS: [wgpu::TextureFormat; 3] = [
    wgpu::TextureFormat::Rgba8UnormSrgb,
    wgpu::TextureFormat::Rgba16Float,
    wgpu::TextureFormat::Rgba16Float,
];

/// Colour targets of the G-buffer pipelines (`fs_gbuffer` of `mesh.wgsl` / `materials.wgsl`).
pub(crate) fn gbuffer_targets() -> [Option<wgpu::ColorTargetState>; 3] {
    GB_FORMATS.map(|format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })
    })
}

/// Colour targets of the pipelines that blend a surface into the G-buffer (`fs_gbuffer_blend`
/// etc.): like CodeWalker's `bsDefault` on every G-buffer target, the colour channels are blended
/// by the target's own output alpha and the stored alpha is kept (it holds data of the opaque
/// surface below, see `GBufferOut` in `common.wgsl`).
pub(crate) fn gbuffer_blend_targets() -> [Option<wgpu::ColorTargetState>; 3] {
    GB_FORMATS.map(|format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: Some(GBUFFER_BLEND),
            write_mask: wgpu::ColorWrites::ALL,
        })
    })
}

/// Colour targets of the blended G-buffer pipelines of `BasicPS_Deferred`'s decal modes 3
/// (`decal_normal_only`, `mirror_decal`, `reflect_decal`: `a.xzw = 0`, only the normal target is
/// blended in) and 4 (`decal_spec_only`, `spec_decal`: `a.xyw = 0`, only the specular): the
/// targets they do not write have no write mask, and the normal target keeps its emissive
/// channel (blue), the specular target everything but the specular intensity (blue).
pub(crate) fn gbuffer_decal_targets(mode: u8) -> [Option<wgpu::ColorTargetState>; 3] {
    let mut t = gbuffer_blend_targets();
    let masks = if mode == 3 {
        [
            wgpu::ColorWrites::empty(),
            wgpu::ColorWrites::RED | wgpu::ColorWrites::GREEN,
            wgpu::ColorWrites::empty(),
        ]
    } else {
        [
            wgpu::ColorWrites::empty(),
            wgpu::ColorWrites::empty(),
            wgpu::ColorWrites::BLUE,
        ]
    };
    for (target, mask) in t.iter_mut().zip(masks) {
        if let Some(target) = target {
            target.write_mask = mask;
        }
    }
    t
}

/// Colour targets of the alpha to coverage pipelines (grass): written like an opaque surface on
/// the covered samples, except the albedo alpha (the coverage alpha, not the selection flag).
pub(crate) fn gbuffer_coverage_targets() -> [Option<wgpu::ColorTargetState>; 3] {
    let mut t = GB_FORMATS.map(|format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })
    });
    if let Some(a) = &mut t[0] {
        a.write_mask = wgpu::ColorWrites::COLOR;
    }
    t
}

/// The G-buffer blend state (see [`gbuffer_blend_targets`]).
pub(crate) const GBUFFER_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// Colour targets of a G-buffer pipeline: opaque or blended.
pub(crate) fn gbuffer_targets_for(blend: bool) -> [Option<wgpu::ColorTargetState>; 3] {
    if blend {
        gbuffer_blend_targets()
    } else {
        gbuffer_targets()
    }
}

/// Format of the depth bounds texture.
const BOUNDS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ParamsRaw {
    inv_view_proj_rel: [[f32; 4]; 4],
}

/// Multisampled G-buffer textures of one render target, created on first use (the depth is the
/// target's own depth buffer).
pub(super) struct GBuffer {
    views: [wgpu::TextureView; 3],
    _textures: [wgpu::Texture; 3],
    /// Single sampled: nearest and farthest depth of each pixel's samples (`fs_bounds`).
    bounds_view: wgpu::TextureView,
    _bounds: wgpu::Texture,
}

impl GBuffer {
    fn new(device: &wgpu::Device, w: u32, h: u32) -> Self {
        let make = |format, sample_count| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("cw gbuffer"),
                size: wgpu::Extent3d {
                    width: w.max(1),
                    height: h.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let textures = GB_FORMATS.map(|f| make(f, SAMPLES));
        let bounds = make(BOUNDS_FORMAT, 1);
        Self {
            bounds_view: bounds.create_view(&Default::default()),
            _bounds: bounds,
            views: [
                textures[0].create_view(&Default::default()),
                textures[1].create_view(&Default::default()),
                textures[2].create_view(&Default::default()),
            ],
            _textures: textures,
        }
    }
}

/// The part of the G-buffer pass a command buffer records. The pass draws the plain meshes of
/// all instance batches, then the material variants of all batches, then the blended meshes; a
/// part records the plain meshes of the batches `plain`, the variants of the batches `variants`
/// and (`blended`) the blended meshes. The first part clears the targets, the second loads
/// them: recorded in two parts on two threads the G-buffer gets the same draws in the same
/// order.
pub(super) struct GbufferPart {
    pub(super) plain: std::ops::Range<usize>,
    pub(super) variants: std::ops::Range<usize>,
    pub(super) blended: bool,
    pub(super) clear: bool,
}

impl GbufferPart {
    /// The whole pass.
    pub(super) fn whole() -> Self {
        Self {
            plain: 0..usize::MAX,
            variants: 0..usize::MAX,
            blended: true,
            clear: true,
        }
    }

    /// The two parts of a pass split after `at` of its draw steps (the plain meshes of each
    /// of the `n` batches, then the variants of each batch, then the blended meshes).
    pub(super) fn split(at: usize, n: usize) -> [Self; 2] {
        let (plain, variants) = if at <= n { (at, 0) } else { (n, at - n) };
        [
            Self {
                plain: 0..plain,
                variants: 0..variants,
                blended: false,
                clear: true,
            },
            Self {
                plain: plain..usize::MAX,
                variants: variants..usize::MAX,
                blended: true,
                clear: false,
            },
        ]
    }
}

/// Smallest pass (recording cost of [`Renderer::draw_costs`]) recorded in two parts.
pub(super) const PASS_SPLIT_MIN: usize = 1500;

/// The number of `steps` whose sum first reaches half of `total`.
pub(super) fn split_at_half(steps: &[usize], total: usize) -> usize {
    let mut acc = 0;
    for (i, s) in steps.iter().enumerate() {
        acc += s;
        if acc * 2 >= total {
            return i + 1;
        }
    }
    steps.len()
}

/// Per target deferred state (field of [`RenderTarget`]).
#[derive(Default)]
pub(super) struct DeferredTarget {
    gbuffer: OnceLock<GBuffer>,
}

/// Deferred shading pipelines and the light list (field `deferred` of the renderer).
pub(super) struct DeferredGpu {
    dir_pipeline: wgpu::RenderPipeline,
    light_pipeline: wgpu::RenderPipeline,
    bounds_pipeline: wgpu::RenderPipeline,
    read_layout: wgpu::BindGroupLayout,
    bounds_layout: wgpu::BindGroupLayout,
    params_buf: wgpu::Buffer,
    light_buf: DynBuffer,
    lights: Vec<DeferredLight>,
    /// Lights to draw this frame.
    active: u32,
}

impl DeferredGpu {
    /// Create the pipelines. `globals_layout` is the renderer's group 0.
    pub(super) fn new(device: &wgpu::Device, globals_layout: &wgpu::BindGroupLayout) -> Self {
        let shader_text = crate::shader_src::get("deferred.wgsl", SHADER);
        let common = crate::shader_src::get("common.wgsl", COMMON);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw deferred"),
            source: wgpu::ShaderSource::Wgsl(format!("{common}\n{shader_text}").into()),
        });
        let tex = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: true,
            },
            count: None,
        };
        let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
        let read_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw deferred gbuffer layout"),
            entries: &[
                tex(0, unfiltered),
                tex(1, unfiltered),
                tex(2, unfiltered),
                tex(3, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: unfiltered,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw deferred pipeline layout"),
            bind_group_layouts: &[Some(globals_layout), Some(&read_layout)],
            immediate_size: 0,
        });
        // the depth bounds pass reads only the depth buffer (its target is in read_layout)
        let bounds_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw deferred bounds layout"),
            entries: &[tex(3, wgpu::TextureSampleType::Depth)],
        });
        let bounds_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cw deferred depth bounds"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("cw deferred bounds pipeline layout"),
                    bind_group_layouts: &[Some(globals_layout), Some(&bounds_layout)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_bounds"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: BOUNDS_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        // drawn in the lighting pass, whose depth attachment (the G-buffer depth, also read by
        // the shaders) is read only. The depth test skips samples the light cannot reach (like
        // CodeWalker's light volumes): the directional light is drawn at depth 0 (reverse Z) and
        // skips the sky; a light's rectangle is at the depth of the far side of its bounds and
        // skips the surfaces behind them.
        let depth = Some(super::depth_state(false, wgpu::CompareFunction::LessEqual));
        let dir_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cw deferred directional light"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(super::depth_state(false, wgpu::CompareFunction::Less)),
            multisample: super::multisample(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_dir"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: super::COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4
        ];
        let light_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cw deferred lights"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_light"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<LightRaw>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRS,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: depth,
            multisample: super::multisample(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_light"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: super::COLOR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw deferred params"),
            size: std::mem::size_of::<ParamsRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            dir_pipeline,
            light_pipeline,
            bounds_pipeline,
            read_layout,
            bounds_layout,
            params_buf,
            light_buf: DynBuffer::new("cw deferred lights", wgpu::BufferUsages::VERTEX),
            lights: Vec::new(),
            active: 0,
        }
    }
}

impl DeferredGpu {
    /// Take the pipelines of `fresh` (built from the current WGSL sources, "Reload shaders").
    pub(super) fn swap_shaders(&mut self, fresh: &mut DeferredGpu) {
        std::mem::swap(&mut self.dir_pipeline, &mut fresh.dir_pipeline);
        std::mem::swap(&mut self.light_pipeline, &mut fresh.light_pipeline);
        std::mem::swap(&mut self.read_layout, &mut fresh.read_layout);
        std::mem::swap(&mut self.bounds_pipeline, &mut fresh.bounds_pipeline);
        std::mem::swap(&mut self.bounds_layout, &mut fresh.bounds_layout);
    }
}

impl Renderer {
    /// Set the lights of the deferred light pass (point, spot and capsule lights such as LOD
    /// lights or drawable lights). They are drawn while the environment has deferred shading on
    /// and kept until replaced.
    pub fn set_deferred_lights(&mut self, lights: Vec<DeferredLight>) {
        self.deferred.lights = lights;
    }

    /// The current deferred lights.
    pub fn deferred_lights(&self) -> &[DeferredLight] {
        &self.deferred.lights
    }

    /// Whether the frame is drawn deferred: the environment has deferred shading on and no
    /// wireframe is shown. Like CodeWalker, every shading and render mode goes through the
    /// G-buffer: the render modes and the vertex normals view are lit by the light passes,
    /// unlit shading shows the albedo.
    pub(super) fn deferred_wanted(&self, opts: &ViewOptions) -> bool {
        let Some(env) = self.env.env.as_ref() else {
            return false;
        };
        env.deferred && !opts.wireframe
    }

    /// Upload the parameters and lights of a deferred frame (`on`, see
    /// [`Renderer::deferred_wanted`]; unlit shading draws no lights). Call
    /// before recording. Only the lights whose bounds touch the view frustum are drawn: the
    /// others cannot reach a visible surface.
    pub(super) fn deferred_prepare(
        &mut self,
        opts: &ViewOptions,
        on: bool,
        frustum: &crate::aabb::Frustum,
        view_proj: &glam::Mat4,
        eye: Vec3,
        stats: &mut super::FrameStats,
    ) {
        self.deferred.active = 0;
        if !on {
            return;
        }
        // camera relative inverse view-projection, in double precision: world positions far from
        // the origin keep their precision (shadow lookups)
        let rel = view_proj.as_dmat4() * glam::DMat4::from_translation(eye.as_dvec3());
        let params = ParamsRaw {
            inv_view_proj_rel: rel.inverse().as_mat4().to_cols_array_2d(),
        };
        self.queue
            .write_buffer(&self.deferred.params_buf, 0, bytemuck::bytes_of(&params));
        if opts.shading == super::Shading::Unlit {
            return;
        }
        let raws: Vec<LightRaw> = self
            .deferred
            .lights
            .iter()
            .map(LightRaw::new)
            .filter(|l| {
                // the bounds of the shader's vs_light
                let p = Vec3::from_slice(&l.pos_falloff[..3]);
                let r = l.pos_falloff[3] + l.cone[2].abs() * 0.5;
                frustum.intersects_aabb(&crate::aabb::Aabb::new(
                    p - Vec3::splat(r),
                    p + Vec3::splat(r),
                ))
            })
            .collect();
        if raws.is_empty() {
            return;
        }
        stats.deferred_lights = raws.len() as u32;
        if self
            .deferred
            .light_buf
            .write(&self.device, &self.queue, bytemuck::cast_slice(&raws))
        {
            self.deferred.active = raws.len() as u32;
        }
    }

    /// The G-buffer pass, in CodeWalker's order (`ShaderManager.RenderQueued` with
    /// `DefScene.SetGBuffers`): the opaque and cutout meshes of `batches` (plain meshes with the
    /// mesh shader, material variants with theirs, or the render mode pipelines), then blended
    /// over them the decals, grass, water and the alpha blended / glass meshes of `blended`, back
    /// to front (see [`Renderer::fx_draw_gbuffer_blended`]). Everything a light can reach is in
    /// the G-buffer, so the light passes light it all. Returns the statistics of the effects
    /// drawn (already counted in `stats`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn deferred_encode_gbuffer(
        &self,
        enc: &mut wgpu::CommandEncoder,
        target: &RenderTarget,
        batches: &[(ModelId, u32, u32)],
        blended: &[(f32, ModelId, super::InstanceRaw)],
        blend_start: u32,
        opts: &ViewOptions,
        rm_on: bool,
        part: &GbufferPart,
        stats: &mut super::FrameStats,
    ) -> crate::fx::FxStats {
        let cull = opts.backface_cull;
        let gb = self.gbuffer_of(target);
        let clear = wgpu::Operations {
            load: if part.clear {
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            } else {
                wgpu::LoadOp::Load
            },
            store: wgpu::StoreOp::Store,
        };
        let attach = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: clear,
            })
        };
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cw gbuffer"),
            color_attachments: &[
                attach(&gb.views[0]),
                attach(&gb.views[1]),
                attach(&gb.views[2]),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: if part.clear {
                        wgpu::LoadOp::Clear(0.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.globals_bg, &[]);
        stats.bind_group_sets += 1;
        let calls_before = stats.draw_calls;
        let sub = |r: &std::ops::Range<usize>| {
            &batches[r.start.min(batches.len())..r.end.min(batches.len())]
        };
        let plain = sub(&part.plain);
        let mut fx = crate::fx::FxStats::default();
        if rm_on {
            // render modes: their own pipelines for every mesh (the variants are off)
            self.rm_draw(
                &mut pass,
                batches,
                blended,
                blend_start,
                opts,
                false,
                false,
                true,
                stats,
            );
        } else if let Some(ibuf) = self.instance_buf.get() {
            // plain meshes
            if let Some(pipeline) = self.mesh_pipelines.get(&super::MeshKey {
                blend: false,
                cull,
                polygon_line: false,
                line_list: false,
                gbuffer: true,
            }) {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(1, ibuf.slice(..));
                stats.pipeline_sets += 1;
                stats.buffer_sets += 1;
                let mut bound = super::BoundGeometry::default();
                for &(mid, first, n) in plain {
                    let Some(model) = self.models.get(&mid) else {
                        continue;
                    };
                    for mesh in model
                        .meshes
                        .iter()
                        .filter(|m| m.alpha_mode != AlphaMode::Blend && !self.fx_owns(m, false))
                    {
                        super::draw_mesh(
                            &mut pass,
                            &mut bound,
                            mesh,
                            first..first + n,
                            false,
                            stats,
                        );
                    }
                }
            }
            // material variants (terrain, tint, specular, emissive, billboards)
            fx.variant_meshes +=
                self.fx_draw_gbuffer(&mut pass, sub(&part.variants), ibuf, cull, stats);
        }
        if !part.blended {
            stats.gbuffer_draw_calls += stats.draw_calls - calls_before;
            return fx;
        }
        // decals, grass, water, alpha blended and glass meshes blended into the G-buffer
        let more =
            self.fx_draw_gbuffer_blended(&mut pass, blended, blend_start, opts, rm_on, stats);
        stats.draw_calls += more.draw_calls;
        stats.pipeline_sets += more.pipeline_sets;
        stats.bind_group_sets += more.bind_group_sets;
        stats.buffer_sets += more.buffer_sets;
        fx.add(&more);
        stats.gbuffer_draw_calls += stats.draw_calls - calls_before;
        fx
    }

    /// The G-buffer of `target`, created on first use. `render` creates it before the passes
    /// are recorded on their threads: the lighting pass reads it while the G-buffer pass is
    /// still being recorded.
    pub(super) fn gbuffer_of<'a>(&self, target: &'a RenderTarget) -> &'a GBuffer {
        target
            .deferred
            .gbuffer
            .get_or_init(|| GBuffer::new(&self.device, target.width, target.height))
    }

    /// The recording cost of the draws of a frame (in units of about a buffer or bind group set):
    /// `(plain meshes of each batch, material variants of each batch, blended meshes)`. Used
    /// to split a pass between two command buffers recorded in parallel.
    pub(super) fn draw_costs(
        &self,
        batches: &[(ModelId, u32, u32)],
        blended: &[(f32, ModelId, super::InstanceRaw)],
    ) -> (Vec<usize>, Vec<usize>, usize) {
        // a plain mesh binds its material (the geometry is mostly shared), a variant two
        // groups and three or four buffers
        const PLAIN: usize = 2;
        const VARIANT: usize = 5;
        const BLENDED: usize = 3;
        let mut plain = Vec::with_capacity(batches.len());
        let mut variants = Vec::with_capacity(batches.len());
        for (mid, _, _) in batches {
            let (mut p, mut v) = (0, 0);
            for m in self.models.get(mid).iter().flat_map(|m| m.meshes.iter()) {
                if m.alpha_mode == AlphaMode::Blend {
                    continue;
                }
                if self.fx_owns(m, false) {
                    v += 1;
                } else {
                    p += 1;
                }
            }
            plain.push(p * PLAIN);
            variants.push(v * VARIANT);
        }
        let rest: usize = blended
            .iter()
            .filter_map(|(_, m, _)| self.models.get(m))
            .map(|m| {
                m.meshes
                    .iter()
                    .filter(|x| x.alpha_mode == AlphaMode::Blend)
                    .count()
            })
            .sum::<usize>()
            * BLENDED;
        (plain, variants, rest)
    }

    /// Where the G-buffer pass is split between two command buffers recorded in parallel (a
    /// step for [`GbufferPart::split`], about half of the pass's recording work before it),
    /// `None` when the pass is small enough for one. The second part loads the targets the
    /// first stored, which costs some GPU bandwidth, so small passes stay whole.
    pub(super) fn gbuffer_split(
        &self,
        batches: &[(ModelId, u32, u32)],
        blended: &[(f32, ModelId, super::InstanceRaw)],
    ) -> Option<usize> {
        let (mut steps, variants, rest) = self.draw_costs(batches, blended);
        steps.extend(variants);
        let total = steps.iter().sum::<usize>() + rest;
        if total < PASS_SPLIT_MIN {
            return None;
        }
        Some(split_at_half(&steps, total))
    }

    /// The scene colour pass of a deferred frame: sky and clouds, the directional light of the
    /// G-buffer, then the point / spot lights, into the target's MSAA colour (kept for the
    /// forward pass that follows).
    pub(super) fn deferred_encode_lighting(
        &self,
        enc: &mut wgpu::CommandEncoder,
        target: &RenderTarget,
        opts: &ViewOptions,
        stats: &mut super::FrameStats,
    ) {
        let Some(gb) = target.deferred.gbuffer.get() else {
            return;
        };
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw deferred gbuffer bg"),
            layout: &self.deferred.read_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gb.views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&gb.views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&gb.views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&target.depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.deferred.params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&gb.bounds_view),
                },
            ],
        });
        let n = self.deferred.active;
        if n > 0 {
            // depth bounds of each pixel, for the light shaders' early rejection
            let bounds_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cw deferred bounds bg"),
                layout: &self.deferred.bounds_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&target.depth_view),
                }],
            });
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cw deferred depth bounds"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &gb.bounds_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.deferred.bounds_pipeline);
            pass.set_bind_group(0, &self.globals_bg, &[]);
            pass.set_bind_group(1, &bounds_bg, &[]);
            pass.draw(0..3, 0..1);
            stats.pipeline_sets += 1;
            stats.bind_group_sets += 2;
            stats.draw_calls += 1;
        }
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cw deferred lighting"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.msaa_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(super::clear_colour(opts)),
                    store: wgpu::StoreOp::Store,
                },
            })],
            // read only: the light shaders read it as a texture in this pass
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth_view,
                depth_ops: None,
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.globals_bg, &[]);
        stats.bind_group_sets += 1;
        self.draw_sky(&mut pass, opts, stats);
        pass.set_pipeline(&self.deferred.dir_pipeline);
        pass.set_bind_group(1, &bg, &[]);
        pass.draw(0..3, 0..1);
        stats.pipeline_sets += 1;
        stats.bind_group_sets += 1;
        stats.draw_calls += 1;
        if let (true, Some(buf)) = (n > 0, self.deferred.light_buf.get()) {
            pass.set_pipeline(&self.deferred.light_pipeline);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..6, 0..n);
            stats.pipeline_sets += 1;
            stats.buffer_sets += 1;
            stats.draw_calls += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_raw_layout() {
        assert_eq!(std::mem::size_of::<LightRaw>(), 64);
        let r = LightRaw::new(&DeferredLight {
            kind: DeferredLightKind::Spot,
            ..Default::default()
        });
        assert_eq!(r.cone[3], 2.0);
    }
}
