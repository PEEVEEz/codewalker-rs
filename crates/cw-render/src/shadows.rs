//! Cascaded shadow maps for the directional light (CodeWalker `Rendering/Utils/Shadowmap.cs`,
//! `Rendering/Shaders/ShadowShader.cs`, `Shadowmap.hlsli`).
//!
//! Each frame the camera frustum is split into cascades that all start at the camera and end at
//! CodeWalker's intervals (7, 20, 65, 160, 600, 3000 m ...). Every cascade gets an orthographic
//! projection along the light, padded to the frustum slice diagonal and snapped to whole texels
//! (no shimmering), with near / far fitted to the bounds of the casters. Casters are drawn into one
//! layer of a `Depth32Float` array texture per cascade. The lit shaders sample it through
//! `csm_shadow()` in `common.wgsl` (bind group 0, bindings 1..3): the first cascade that holds
//! the point is used, with a 3x3 PCF and a blend band towards the next cascade.
//!
//! This file is compiled as a child module of `renderer` (`#[path]`) so it can use the
//! renderer's private GPU state, like `fx_glue.rs`.

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use glam::{Mat4, Vec3, Vec4};

use super::{
    AlphaMode, DynBuffer, InstanceRaw, ModelId, Renderer, Scene, ViewOptions, instance_layout,
    mesh_vertex_layout,
};
use crate::camera::{Camera, ProjectionMode};

/// Size in texels of one cascade (CodeWalker: 1024).
pub const SHADOW_MAP_SIZE: u32 = 1024;
/// Maximum number of cascades (CodeWalker clamps the `ShadowCascades` setting to 8).
pub const MAX_CASCADES: usize = 8;
/// Default number of cascades (CodeWalker setting `ShadowCascades`).
pub const DEFAULT_CASCADES: u32 = 6;
/// Far end of each cascade in metres from the camera (`fCascadeIntervals`).
pub const CASCADE_INTERVALS: [f32; MAX_CASCADES] =
    [7.0, 20.0, 65.0, 160.0, 600.0, 3000.0, 5000.0, 10000.0];
/// Casters further than this are skipped and receivers beyond it are lit (`maxShadowDistance`).
pub const MAX_SHADOW_DISTANCE: f32 = 3000.0;
/// Fraction of a cascade at its border that is blended with the next one (`BlurBetweenCascades`).
const BLEND_BAND: f32 = 0.05;
/// The scene origin snaps to this grid (CodeWalker: 20 m).
const SNAP_SIZE: f32 = 20.0;
/// Casters with a radius below this many texels of a cascade are not drawn into it.
const MIN_CASTER_TEXELS: f32 = 5.0;
/// Offset of the cascade matrices in the dynamic uniform buffer.
const CASCADE_STRIDE: u64 = 256;

const SHADER: &str = include_str!("shaders/shadows.wgsl");

/// Uniform of the lit shaders (`CsmParams` in `common.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct ShadowUniform {
    /// World -> (u, v, depth) of each cascade.
    cascades: [[[f32; 4]; 4]; MAX_CASCADES],
    /// x: world units per texel, y: interval far, z: depth bias, w unused.
    texel: [[f32; 4]; MAX_CASCADES],
    /// x: cascade count (0 = off), y: 1 / texture size, z: max distance, w: blend band.
    params: [f32; 4],
    /// x, y unused, z: border padding min, w: border padding max.
    params2: [f32; 4],
}

/// One cascade of the current frame.
#[derive(Clone, Copy, Debug)]
pub struct Cascade {
    /// World -> light clip space (x, y in -1..1, depth 0..1).
    pub view_proj: Mat4,
    /// World size of one shadow map texel.
    pub world_units_per_texel: f32,
    /// Far end of the cascade (distance from the camera).
    pub interval_far: f32,
    /// Distance of the near and far planes along the light.
    pub z_range: (f32, f32),
}

/// Inputs of [`compute_cascades`] that describe the camera.
#[derive(Clone, Copy, Debug)]
pub struct CascadeCamera {
    /// Eye position.
    pub eye: Vec3,
    /// Unit view direction.
    pub forward: Vec3,
    /// Unit right vector.
    pub right: Vec3,
    /// Unit up vector.
    pub up: Vec3,
    /// Vertical field of view (radians), for perspective views.
    pub fov_y: f32,
    /// Width / height.
    pub aspect: f32,
    /// Half height of the view volume for orthographic views.
    pub ortho_half_height: Option<f32>,
}

impl CascadeCamera {
    /// From a renderer camera.
    pub fn from_camera(camera: &Camera, aspect: f32) -> Self {
        let (forward, right, up) = camera.basis();
        let ortho = match camera.projection {
            ProjectionMode::Perspective => None,
            _ => Some(camera.ortho_size.max(1e-3) * 0.5),
        };
        Self {
            eye: camera.eye(),
            forward,
            right,
            up,
            fov_y: camera.fov_y,
            aspect: aspect.max(1e-4),
            ortho_half_height: ortho,
        }
    }

    /// The 8 corners of the view volume between `near` and `far` (CodeWalker
    /// `CreateFrustumPointsFromCascadeInterval`).
    fn slice(&self, near: f32, far: f32) -> [Vec3; 8] {
        let mut out = [Vec3::ZERO; 8];
        let mut i = 0;
        for d in [near, far] {
            let (hw, hh) = match self.ortho_half_height {
                Some(h) => (h * self.aspect, h),
                None => {
                    let t = (self.fov_y * 0.5).tan();
                    (t * d * self.aspect, t * d)
                }
            };
            let c = self.eye + self.forward * d;
            for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
                out[i] = c + self.right * (hw * sx) + self.up * (hh * sy);
                i += 1;
            }
        }
        out
    }
}

/// Light view matrix looking along the light from `origin` (`LightView`).
pub fn light_view(origin: Vec3, light_dir: Vec3) -> Mat4 {
    let dir = -light_dir.normalize_or(Vec3::Z);
    let up = if dir.z.abs() < 0.99 { Vec3::Z } else { Vec3::Y };
    Mat4::look_to_rh(origin, dir, up)
}

/// The snapped scene origin of a camera position (CodeWalker `SceneOrigin`).
pub fn scene_origin(eye: Vec3) -> Vec3 {
    eye - Vec3::new(eye.x % SNAP_SIZE, eye.y % SNAP_SIZE, eye.z % SNAP_SIZE)
}

/// Compute the cascade projections (CodeWalker `Shadowmap.BeginUpdate`). `bounds` are the world
/// bounds of the potential casters (used for the near / far planes), `light_dir` points towards
/// the light.
pub fn compute_cascades(
    cam: &CascadeCamera,
    light_dir: Vec3,
    bounds: &crate::aabb::Aabb,
    count: usize,
    texture_size: u32,
) -> Vec<Cascade> {
    let origin = scene_origin(cam.eye);
    let view = light_view(origin, light_dir);
    let scene_pts: Vec<Vec3> = if bounds.is_valid() {
        bounds
            .corners()
            .iter()
            .map(|p| view.transform_point3(*p))
            .collect()
    } else {
        Vec::new()
    };
    let size = texture_size.max(1) as f32;
    let mut out = Vec::with_capacity(count);
    for &far in CASCADE_INTERVALS.iter().take(count.min(MAX_CASCADES)) {
        let pts = cam.slice(0.0, far);
        let mut mn = Vec3::splat(f32::MAX);
        let mut mx = Vec3::splat(f32::MIN);
        for p in &pts {
            let l = view.transform_point3(*p);
            mn = mn.min(l);
            mx = mx.max(l);
        }
        // pad to the slice diameter so the size does not change with the view direction
        // (CodeWalker uses the near-far diagonal, which is too small for wide views when the
        // slice starts at the camera)
        let mut bound: f32 = 1e-3;
        for a in &pts {
            for b in &pts {
                bound = bound.max(a.distance(*b));
            }
        }
        let border = (Vec3::splat(bound) - (mx - mn)) * 0.5;
        mn.x -= border.x;
        mn.y -= border.y;
        mx.x += border.x;
        mx.y += border.y;
        // snap to whole texels; the extent stays exactly `size` texels (one spare texel on each
        // side covers the snap), so a moving camera shifts the map by whole texels only
        let upt = bound / (size - 2.0).max(1.0);
        mn.x = (mn.x / upt).floor() * upt;
        mn.y = (mn.y / upt).floor() * upt;
        mx.x = mn.x + upt * size;
        mx.y = mn.y + upt * size;
        // near / far along the light from the caster bounds (and the slice itself); RH view space
        // looks down -z, so distances are -z
        let mut zmin = mn.z;
        let mut zmax = mx.z;
        for p in &scene_pts {
            zmin = zmin.min(p.z);
            zmax = zmax.max(p.z);
        }
        let pad = upt * 2.0 + 1.0;
        let near = -zmax - pad;
        let far_z = -zmin + pad;
        let ortho = Mat4::orthographic_rh(mn.x, mx.x, mn.y, mx.y, near, far_z);
        out.push(Cascade {
            view_proj: ortho * view,
            world_units_per_texel: upt,
            interval_far: far,
            z_range: (near, far_z),
        });
    }
    out
}

/// Clip space -> texture coordinates (y down) and depth.
fn texture_matrix() -> Mat4 {
    Mat4::from_cols(
        Vec4::new(0.5, 0.0, 0.0, 0.0),
        Vec4::new(0.0, -0.5, 0.0, 0.0),
        Vec4::new(0.0, 0.0, 1.0, 0.0),
        Vec4::new(0.5, 0.5, 0.0, 1.0),
    )
}

/// Pack the cascades into the uniform of the lit shaders.
pub(super) fn pack_uniform(cascades: &[Cascade], texture_size: u32) -> ShadowUniform {
    let size = texture_size.max(1) as f32;
    let mut u = ShadowUniform::zeroed();
    let t = texture_matrix();
    for (i, c) in cascades.iter().take(MAX_CASCADES).enumerate() {
        u.cascades[i] = (t * c.view_proj).to_cols_array_2d();
        let range = (c.z_range.1 - c.z_range.0).max(1e-3);
        // depth bias: about one and a half texels in world units, as depth
        let bias = c.world_units_per_texel * 1.5 / range;
        u.texel[i] = [c.world_units_per_texel, c.interval_far, bias, 0.0];
    }
    u.params = [
        cascades.len().min(MAX_CASCADES) as f32,
        1.0 / size,
        MAX_SHADOW_DISTANCE,
        BLEND_BAND,
    ];
    u.params2 = [0.0, 0.0, 1.0 / size, (size - 1.0) / size];
    u
}

/// Bind group layout entries of the renderer's bind group 0 (globals + shadow map). Every
/// pipeline drawing in the scene pass uses this layout for group 0.
pub(super) fn globals_layout_entries() -> [wgpu::BindGroupLayoutEntry; 4] {
    [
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
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 3,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
    ]
}

/// Shadow map resources of the renderer (field `shadows`).
pub(super) struct ShadowState {
    _texture: wgpu::Texture,
    /// All cascades (bound in group 0).
    pub(super) array_view: wgpu::TextureView,
    layer_views: Vec<wgpu::TextureView>,
    /// Comparison sampler (bound in group 0).
    pub(super) sampler: wgpu::Sampler,
    /// [`ShadowUniform`] (bound in group 0).
    pub(super) uniform_buf: wgpu::Buffer,
    cascade_buf: wgpu::Buffer,
    cascade_bg: wgpu::BindGroup,
    opaque_pipeline: wgpu::RenderPipeline,
    cutout_pipeline: wgpu::RenderPipeline,
    /// Opaque pipeline for the merged position-only geometry of a model (`ShadowMesh`).
    merged_pipeline: wgpu::RenderPipeline,
    instance_buf: DynBuffer,
    /// Per cascade: (model, first instance, count).
    batches: Vec<Vec<(ModelId, u32, u32)>>,
    /// Cascades of the last frame (empty when shadows are off).
    pub(super) cascades: Vec<Cascade>,
    /// Caster instances drawn last frame, summed over the cascades.
    pub(super) casters_drawn: u32,
}

impl ShadowState {
    /// Create the shadow map and pipelines. `material_layout` is the renderer's group 1 layout.
    pub(super) fn new(device: &wgpu::Device, material_layout: &wgpu::BindGroupLayout) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cw shadow map"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: MAX_CASCADES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let array_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("cw shadow map array"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layer_views = (0..MAX_CASCADES as u32)
            .map(|i| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("cw shadow cascade"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: i,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cw shadow sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::Less),
            ..Default::default()
        });
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw shadow uniform"),
            size: std::mem::size_of::<ShadowUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cascade_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw shadow cascades"),
            size: CASCADE_STRIDE * MAX_CASCADES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cascade_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw shadow cascade layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            }],
        });
        let cascade_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw shadow cascade bg"),
            layout: &cascade_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &cascade_buf,
                    offset: 0,
                    size: wgpu::BufferSize::new(64),
                }),
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw shadows"),
            source: wgpu::ShaderSource::Wgsl(crate::shader_src::get("shadows.wgsl", SHADER)),
        });
        let opaque_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw shadow opaque layout"),
            bind_group_layouts: &[Some(&cascade_layout)],
            immediate_size: 0,
        });
        let cutout_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw shadow cutout layout"),
            bind_group_layouts: &[Some(&cascade_layout), Some(material_layout)],
            immediate_size: 0,
        });
        const POS_ATTRS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
        let pos_layout = wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &POS_ATTRS,
        };
        let pipeline = |label: &str, layout: &wgpu::PipelineLayout, fs: Option<&str>| {
            let merged = label == "cw shadow merged";
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(if fs.is_some() {
                        "vs_cutout"
                    } else if merged {
                        "vs_pos"
                    } else {
                        "vs_main"
                    }),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(if merged {
                            pos_layout.clone()
                        } else {
                            mesh_vertex_layout()
                        }),
                        Some(instance_layout()),
                    ],
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 1.5,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: fs.map(|entry| wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let opaque_pipeline = pipeline("cw shadow opaque", &opaque_layout, None);
        let cutout_pipeline = pipeline("cw shadow cutout", &cutout_layout, Some("fs_cutout"));
        let merged_pipeline = pipeline("cw shadow merged", &opaque_layout, None);
        Self {
            merged_pipeline,
            _texture: texture,
            array_view,
            layer_views,
            sampler,
            uniform_buf,
            cascade_buf,
            cascade_bg,
            opaque_pipeline,
            cutout_pipeline,
            instance_buf: DynBuffer::new("cw shadow instances", wgpu::BufferUsages::VERTEX),
            batches: Vec::new(),
            cascades: Vec::new(),
            casters_drawn: 0,
        }
    }
}

impl ShadowState {
    /// Take the pipelines of `fresh` (built from the current WGSL sources, "Reload shaders").
    pub(super) fn swap_shaders(&mut self, fresh: &mut ShadowState) {
        std::mem::swap(&mut self.opaque_pipeline, &mut fresh.opaque_pipeline);
        std::mem::swap(&mut self.cutout_pipeline, &mut fresh.cutout_pipeline);
        std::mem::swap(&mut self.merged_pipeline, &mut fresh.merged_pipeline);
    }

    /// The renderer's group 0 bind group: `globals` plus the shadow map resources.
    pub(super) fn globals_bind_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        globals: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw globals bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.array_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.uniform_buf.as_entire_binding(),
                },
            ],
        })
    }
}

/// A potential caster: index into the scene and its world bounding sphere.
struct Caster {
    index: usize,
    model: ModelId,
    center: Vec3,
    radius: f32,
}

impl Renderer {
    /// Cascades used for the last rendered frame (empty when shadows were off).
    pub fn shadow_cascades(&self) -> &[Cascade] {
        &self.shadows.cascades
    }

    /// Caster instances drawn into the shadow map in the last frame (summed over cascades).
    pub fn shadow_casters_drawn(&self) -> u32 {
        self.shadows.casters_drawn
    }

    /// Whether the current environment asks for shadows in this view.
    fn shadows_wanted(&self, opts: &ViewOptions) -> Option<(Vec3, usize)> {
        let env = self.env.env.as_ref()?;
        if !env.shadows || !env.lighting || opts.shading != super::Shading::Lit {
            return None;
        }
        let count = (env.shadow_cascades as usize).clamp(1, MAX_CASCADES);
        let dir = env.light_dir.try_normalize()?;
        // the light is below the horizon: nothing to cast
        if dir.z <= 0.0 {
            return None;
        }
        Some((dir, count))
    }

    /// Fit the cascades, pick the casters of each cascade and upload everything. Writes a disabled
    /// uniform when shadows are off. Call before recording the frame.
    pub(super) fn shadows_prepare(
        &mut self,
        camera: &Camera,
        aspect: f32,
        scene: &Scene,
        opts: &ViewOptions,
    ) {
        self.shadows.casters_drawn = 0;
        let Some((light_dir, count)) = self.shadows_wanted(opts) else {
            self.shadows.cascades.clear();
            self.shadows.batches.clear();
            let u = pack_uniform(&[], SHADOW_MAP_SIZE);
            self.queue
                .write_buffer(&self.shadows.uniform_buf, 0, bytemuck::bytes_of(&u));
            return;
        };
        let cam = CascadeCamera::from_camera(camera, aspect);

        // potential casters within the shadow distance (`RenderShadowmap`)
        let mut casters = Vec::new();
        let mut bounds = crate::aabb::Aabb::EMPTY;
        for (index, inst) in scene.instances.iter().enumerate() {
            let Some(model) = self.models.get(&inst.model) else {
                continue;
            };
            // interior entities do not cast sun shadows (CodeWalker `CastShadow`)
            if !inst.cast_shadow || !model.has_opaque || !model.aabb.is_valid() {
                continue;
            }
            let world = model.aabb.transformed(&inst.transform);
            let center = world.center();
            let radius = world.radius();
            if center.distance(cam.eye) - radius > MAX_SHADOW_DISTANCE {
                continue;
            }
            bounds = bounds.union(&world);
            casters.push(Caster {
                index,
                model: inst.model,
                center,
                radius,
            });
        }

        let cascades = compute_cascades(&cam, light_dir, &bounds, count, SHADOW_MAP_SIZE);

        // casters of each cascade
        let mut raws: Vec<InstanceRaw> = Vec::new();
        let mut batches: Vec<Vec<(ModelId, u32, u32)>> = Vec::with_capacity(cascades.len());
        let mut list: Vec<(ModelId, usize)> = Vec::new();
        for c in &cascades {
            list.clear();
            let half_size = c.world_units_per_texel * SHADOW_MAP_SIZE as f32 * 0.5;
            let min_radius = c.world_units_per_texel * MIN_CASTER_TEXELS;
            for k in &casters {
                if k.radius <= min_radius {
                    continue;
                }
                let p = c.view_proj.project_point3(k.center);
                let r = k.radius / half_size;
                if p.x + r > -1.0 && p.x - r < 1.0 && p.y + r > -1.0 && p.y - r < 1.0 {
                    list.push((k.model, k.index));
                }
            }
            list.sort_unstable_by_key(|(m, _)| *m);
            let mut b: Vec<(ModelId, u32, u32)> = Vec::new();
            for &(m, index) in &list {
                match b.last_mut() {
                    Some((bm, _, n)) if *bm == m => *n += 1,
                    _ => b.push((m, raws.len() as u32, 1)),
                }
                let inst = &scene.instances[index];
                raws.push(InstanceRaw {
                    model: inst.transform.to_cols_array_2d(),
                    tint: inst.tint,
                    flags: [0.0; 4],
                });
            }
            self.shadows.casters_drawn += list.len() as u32;
            batches.push(b);
        }
        self.shadows
            .instance_buf
            .write(&self.device, &self.queue, bytemuck::cast_slice(&raws));
        let mut cbuf = vec![0u8; (CASCADE_STRIDE as usize) * MAX_CASCADES];
        for (i, c) in cascades.iter().enumerate() {
            let m = c.view_proj.to_cols_array();
            let off = i * CASCADE_STRIDE as usize;
            cbuf[off..off + 64].copy_from_slice(bytemuck::cast_slice(&m));
        }
        self.queue.write_buffer(&self.shadows.cascade_buf, 0, &cbuf);
        let u = pack_uniform(&cascades, SHADOW_MAP_SIZE);
        self.queue
            .write_buffer(&self.shadows.uniform_buf, 0, bytemuck::bytes_of(&u));
        self.shadows.batches = batches;
        self.shadows.cascades = cascades;
    }

    /// Record the depth passes of the cascades prepared by [`Renderer::shadows_prepare`].
    /// Where the cascades are split between the two shadow command buffers recorded in
    /// parallel: about half of the batches each.
    pub(super) fn shadows_split(&self) -> usize {
        let s = &self.shadows;
        let n = s.batches.len().min(s.layer_views.len());
        let total: usize = s.batches.iter().take(n).map(|b| b.len()).sum();
        let mut acc = 0;
        for (i, b) in s.batches.iter().take(n).enumerate() {
            acc += b.len();
            if acc * 2 >= total {
                return i + 1;
            }
        }
        n
    }

    /// Record the shadow cascades `cascades` (one depth pass each).
    pub(super) fn shadows_encode(
        &self,
        enc: &mut wgpu::CommandEncoder,
        cascades: std::ops::Range<usize>,
        stats: &mut super::FrameStats,
    ) {
        let s = &self.shadows;
        if s.cascades.is_empty() {
            return;
        }
        let ibuf = s.instance_buf.get();
        for (i, batches) in s
            .batches
            .iter()
            .enumerate()
            .skip(cascades.start)
            .take(cascades.len())
        {
            let Some(view) = s.layer_views.get(i) else {
                break;
            };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cw shadow cascade"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let Some(ibuf) = ibuf else {
                continue;
            };
            if batches.is_empty() {
                continue;
            }
            pass.set_bind_group(0, &s.cascade_bg, &[(i as u64 * CASCADE_STRIDE) as u32]);
            pass.set_vertex_buffer(1, ibuf.slice(..));
            stats.bind_group_sets += 1;
            stats.buffer_sets += 1;
            // the merged opaque geometry of every model: one draw per model
            let mut merged_bound = false;
            for &(mid, first, n) in batches {
                let Some(sm) = self.models.get(&mid).and_then(|m| m.shadow.as_ref()) else {
                    continue;
                };
                if !merged_bound {
                    pass.set_pipeline(&s.merged_pipeline);
                    stats.pipeline_sets += 1;
                    merged_bound = true;
                }
                pass.set_vertex_buffer(0, sm.vertex_buf.slice(..));
                pass.set_index_buffer(sm.index_buf.slice(..), sm.index_format);
                pass.draw_indexed(0..sm.index_count, 0, first..first + n);
                stats.buffer_sets += 2;
                stats.draw_calls += 1;
                stats.shadow_draw_calls += 1;
                stats.shadow_triangles += (sm.index_count / 3) as u64 * n as u64;
            }
            // cutout meshes and opaque meshes outside the merged geometry (skinned)
            let mut cutout_bound = None;
            let mut bound = super::BoundGeometry::default();
            for &(mid, first, n) in batches {
                let Some(model) = self.models.get(&mid) else {
                    continue;
                };
                for mesh in model.meshes.iter() {
                    if mesh.in_shadow_mesh {
                        continue;
                    }
                    let cutout = match mesh.alpha_mode {
                        AlphaMode::Blend => continue,
                        AlphaMode::Cutout => true,
                        AlphaMode::Opaque => mesh.shadow_cut,
                    };
                    if cutout_bound != Some(cutout) {
                        pass.set_pipeline(if cutout {
                            &s.cutout_pipeline
                        } else {
                            &s.opaque_pipeline
                        });
                        cutout_bound = Some(cutout);
                        stats.pipeline_sets += 1;
                    }
                    if cutout {
                        pass.set_bind_group(1, &mesh.material_bg, &[]);
                        stats.bind_group_sets += 1;
                    }
                    bound.draw(&mut pass, mesh, first..first + n, stats);
                    stats.draw_calls += 1;
                    stats.shadow_draw_calls += 1;
                    stats.shadow_triangles += (mesh.index_count / 3) as u64 * n as u64;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aabb::Aabb;

    fn cam() -> CascadeCamera {
        CascadeCamera {
            eye: Vec3::new(105.0, -33.0, 12.0),
            forward: Vec3::Y,
            right: Vec3::X,
            up: Vec3::Z,
            fov_y: 1.0,
            aspect: 1.5,
            ortho_half_height: None,
        }
    }

    #[test]
    fn uniform_layout_size() {
        assert_eq!(std::mem::size_of::<ShadowUniform>(), 64 * 8 + 16 * 8 + 32);
    }

    #[test]
    fn scene_origin_snaps_to_grid() {
        let o = scene_origin(Vec3::new(105.0, -33.0, 12.0));
        assert_eq!(o, Vec3::new(100.0, -20.0, 0.0));
    }

    #[test]
    fn cascades_cover_their_slice_and_grow() {
        let c = cam();
        let bounds = Aabb::new(
            Vec3::new(-500.0, -500.0, -20.0),
            Vec3::new(500.0, 500.0, 80.0),
        );
        let light = Vec3::new(0.3, -0.4, 0.8).normalize();
        let cs = compute_cascades(&c, light, &bounds, 6, SHADOW_MAP_SIZE);
        assert_eq!(cs.len(), 6);
        for w in cs.windows(2) {
            assert!(w[1].world_units_per_texel > w[0].world_units_per_texel);
        }
        for k in &cs {
            // every point of the slice projects inside the cascade
            for p in c.slice(0.0, k.interval_far) {
                let q = k.view_proj.project_point3(p);
                assert!(q.x.abs() <= 1.0001 && q.y.abs() <= 1.0001, "{q:?}");
                assert!((0.0..=1.0).contains(&q.z), "{q:?}");
            }
            // the casters' bounds lie inside the depth range
            for p in bounds.corners() {
                let q = k.view_proj.project_point3(p);
                assert!((0.0..=1.0).contains(&q.z), "{q:?}");
            }
        }
    }

    #[test]
    fn cascades_snap_to_texels() {
        let mut c = cam();
        let bounds = Aabb::new(Vec3::splat(-50.0), Vec3::splat(50.0));
        let light = Vec3::new(0.0, 0.0, 1.0);
        let a = compute_cascades(&c, light, &bounds, 2, SHADOW_MAP_SIZE);
        // a sub-texel camera move keeps the projection or moves it by whole texels
        c.eye.x += 0.0001;
        let b = compute_cascades(&c, light, &bounds, 2, SHADOW_MAP_SIZE);
        for (x, y) in a.iter().zip(&b) {
            let p = Vec3::new(1.0, 2.0, 0.0);
            let d = (x.view_proj.project_point3(p) - y.view_proj.project_point3(p)).truncate();
            let texels = d * SHADOW_MAP_SIZE as f32 * 0.5;
            assert!((texels.x - texels.x.round()).abs() < 1e-2, "{texels:?}");
            assert!((texels.y - texels.y.round()).abs() < 1e-2, "{texels:?}");
        }
    }

    #[test]
    fn disabled_uniform_has_no_cascades() {
        let u = pack_uniform(&[], SHADOW_MAP_SIZE);
        assert_eq!(u.params[0], 0.0);
    }
}
