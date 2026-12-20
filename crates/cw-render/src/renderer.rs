//! The wgpu renderer: GPU resources, pipelines and the frame render.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use eframe::egui_wgpu;
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;
use glam::{Mat4, Vec3};

use crate::aabb::{Aabb, Frustum, Ray};
use crate::camera::Camera;
use crate::input::{
    AlphaMode, MaterialInput, MeshExtras, MeshInput, ModelInput, TexFormat, TextureInput,
};
use crate::scene::{LineVertex, ModelId, Scene};
use crate::texture::{self, GpuTexture};

/// Colour format of the scene pass (floating point so HDR values survive; post.rs writes the
/// displayed [`OUTPUT_FORMAT`] colour from it).
pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Colour format of the offscreen result (what egui can display).
pub const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Depth format (reverse-Z, cleared to 0).
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// MSAA sample count of the offscreen target.
pub const SAMPLES: u32 = 4;

const COMMON: &str = include_str!("shaders/common.wgsl");
const MESH: &str = include_str!("shaders/mesh.wgsl");
const LINES: &str = include_str!("shaders/lines.wgsl");
const SKY: &str = include_str!("shaders/sky.wgsl");

// World effects hooks (water, grass, lights, material variants); needs this module's private state.
#[path = "fx_glue.rs"]
mod fx_glue;
#[path = "skinning.rs"]
mod skinning;

// Environment: time of day lighting and sky dome (lighting.rs, sky.rs).
#[path = "lighting.rs"]
pub mod lighting;
// Cascaded shadow maps, HDR post processing, deferred lights (shadows.rs, post.rs, deferred.rs).
#[path = "deferred.rs"]
pub mod deferred;
#[path = "post.rs"]
pub mod post;
// Transform widget overlay on the displayed image (widget_overlay.rs).
#[path = "shadows.rs"]
pub mod shadows;
#[path = "widget_overlay.rs"]
mod widget_overlay;
// Render modes (single texture, tangents, colour 2, texcoords), anisotropic filtering, HD lights
// (render_modes.rs) and "Reload shaders" (shader_reload.rs).
#[path = "shader_reload.rs"]
pub mod reload;
#[path = "render_modes.rs"]
pub mod render_modes;
// GPU memory accounting, texture cache budget and out of memory handling (gpu_mem.rs).
#[path = "gpu_mem.rs"]
mod gpu_mem;
// Per-frame CPU / GPU timing (gpu_timer.rs).
#[path = "gpu_timer.rs"]
pub mod gpu_timer;
pub use render_modes::RenderMode;

/// Features the renderer can use if the adapter has them. Request the intersection with the
/// adapter's features when creating the device (see [`crate::wgpu_configuration`]).
pub fn optional_features() -> wgpu::Features {
    wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::POLYGON_MODE_LINE
        // per-pass GPU timings in the performance statistics (gpu_timer.rs)
        | wgpu::Features::TIMESTAMP_QUERY
        | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
}

/// How lighting is computed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shading {
    /// Sun + hemisphere ambient.
    #[default]
    Lit,
    /// Flat albedo only (deferred shading too: the G-buffer albedo, no light passes).
    Unlit,
    /// World space vertex normals as colour, lit like the other surfaces (CodeWalker's "Vertex
    /// normals" render mode: vertex normal, no normal map, no specular, no alpha test).
    Normals,
}

/// Per-view display options.
#[derive(Clone, Debug)]
pub struct ViewOptions {
    /// Draw meshes as wireframe.
    pub wireframe: bool,
    /// Draw the ground grid.
    pub show_grid: bool,
    /// Height of the grid plane.
    pub grid_z: f32,
    /// Draw the sky gradient (otherwise `clear_color`).
    pub show_sky: bool,
    /// Use diffuse/normal textures (otherwise flat grey).
    pub textured: bool,
    /// Use vertex colour 0 as baked ambient occlusion (red: natural, green: artificial ambient,
    /// CodeWalker `GlobalLighting`); off treats it as white. It never tints the albedo.
    pub vertex_colours: bool,
    /// Cull back faces (off by default: GTA data is often double sided).
    pub backface_cull: bool,
    /// Shading mode.
    pub shading: Shading,
    /// Direction *towards* the sun.
    pub sun_dir: Vec3,
    /// Draw a box around selected instances.
    pub show_selection_boxes: bool,
    /// Background when the sky is disabled (sRGB).
    pub clear_color: [f32; 3],
    /// World render mode (CodeWalker "Render mode"; vertex normals are [`Shading::Normals`]).
    pub render_mode: RenderMode,
    /// Texture sampler shown by [`RenderMode::SingleTexture`] (index of
    /// [`render_modes::TEXTURE_SAMPLERS`]).
    pub texture_sampler: usize,
    /// Texture coordinate set (1..=3) used by [`RenderMode::SingleTexture`].
    pub texture_coord: u32,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            wireframe: false,
            show_grid: true,
            grid_z: 0.0,
            show_sky: true,
            textured: true,
            vertex_colours: true,
            backface_cull: false,
            shading: Shading::Lit,
            sun_dir: Vec3::new(0.4, -0.5, 0.75).normalize(),
            show_selection_boxes: true,
            clear_color: [0.12, 0.13, 0.15],
            render_mode: RenderMode::Default,
            texture_sampler: 0,
            texture_coord: 1,
        }
    }
}

/// Statistics of the last rendered frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    /// Instances drawn after culling.
    pub instances_drawn: u32,
    /// Deferred lights drawn (inside the view frustum).
    pub deferred_lights: u32,
    /// Instances rejected by frustum culling or with an unknown model.
    pub instances_culled: u32,
    /// Draw calls issued.
    pub draw_calls: u32,
    /// Triangles submitted (instance count x mesh triangles).
    pub triangles: u64,
    /// Draw calls of the shadow cascades (included in `draw_calls`).
    pub shadow_draw_calls: u32,
    /// Triangles drawn into the shadow cascades (not included in `triangles`).
    pub shadow_triangles: u64,
    /// Draw calls of the deferred G-buffer pass (included in `draw_calls`).
    pub gbuffer_draw_calls: u32,
    /// `set_pipeline` calls of the world passes.
    pub pipeline_sets: u32,
    /// `set_bind_group` calls of the world passes.
    pub bind_group_sets: u32,
    /// `set_vertex_buffer` / `set_index_buffer` calls of the world passes.
    pub buffer_sets: u32,
}

impl FrameStats {
    /// Add the counters of a part of the frame recorded separately (`instances_*` and
    /// `deferred_lights` are counted once per frame and not added).
    fn add(&mut self, o: &FrameStats) {
        self.draw_calls += o.draw_calls;
        self.triangles += o.triangles;
        self.shadow_draw_calls += o.shadow_draw_calls;
        self.shadow_triangles += o.shadow_triangles;
        self.gbuffer_draw_calls += o.gbuffer_draw_calls;
        self.pipeline_sets += o.pipeline_sets;
        self.bind_group_sets += o.bind_group_sets;
        self.buffer_sets += o.buffer_sets;
    }
}

/// Summary of an uploaded model.
#[derive(Clone, Copy, Debug)]
pub struct ModelInfo {
    /// Local space bounds.
    pub aabb: Aabb,
    /// Number of meshes.
    pub meshes: usize,
    /// Total vertices.
    pub vertices: usize,
    /// Total triangles.
    pub triangles: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    colour: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
    tint: [f32; 4],
    flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    sky_zenith: [f32; 4],
    sky_horizon: [f32; 4],
    ground: [f32; 4],
    params: [f32; 4],
    grid: [f32; 4],
    /// Ambient light like CodeWalker's `GlobalLighting` (linear): natural up / down (scaled by
    /// vertex colour red), artificial up / down (scaled by green), the directional light's own
    /// ambient (not scaled).
    amb_nat_up: [f32; 4],
    amb_nat_down: [f32; 4],
    amb_art_up: [f32; 4],
    amb_art_down: [f32; 4],
    amb_dir: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    tint: [f32; 4],
    params: [f32; 4],
}

struct GpuMesh {
    /// Vertex buffer, shared by the unskinned meshes of a model (the mesh starts at
    /// `base_vertex`); skinned meshes have their own (written by the skinning pass).
    vertex_buf: wgpu::Buffer,
    /// Index buffer, shared like `vertex_buf` (the mesh starts at `first_index`; the indices
    /// are relative to the mesh's first vertex).
    index_buf: wgpu::Buffer,
    index_format: wgpu::IndexFormat,
    index_count: u32,
    base_vertex: u32,
    first_index: u32,
    /// Line list of the unique edges, only built when POLYGON_MODE_LINE is missing.
    edges: Option<(wgpu::Buffer, u32)>,
    material_bg: wgpu::BindGroup,
    /// Uniform buffer of the material (bind group rebuilds, see `set_anisotropic`).
    material_buf: wgpu::Buffer,
    alpha_mode: AlphaMode,
    /// Diffuse and normal texture of the material (placeholders included), kept alive.
    _textures: Vec<Arc<GpuTexture>>,
    /// Tangents, second colour set and texture coordinate sets 1 / 2 for the render modes.
    extra_vb: Option<wgpu::Buffer>,
    vertex_count: u32,
    /// Material variant data (terrain, tint palette, emissive, decal), drawn by the effects.
    variant: Option<crate::materials::VariantMesh>,
    /// Skinning data (bind pose + weights) of skinned meshes (skinning.rs).
    skin: Option<skinning::MeshSkin>,
    /// Drawn by the model's merged [`ShadowMesh`] in the shadow passes.
    in_shadow_mesh: bool,
    /// An opaque mesh whose diffuse texture has texels the alpha test (`ShadowPS`) discards:
    /// its shadow pass draw tests the texture like the cutout meshes.
    shadow_cut: bool,
}

impl GpuMesh {
    /// The mesh's own vertices (for draws with base vertex 0 and extra per vertex buffers).
    fn vb(&self) -> wgpu::BufferSlice<'_> {
        let s = std::mem::size_of::<Vertex>() as u64;
        let a = self.base_vertex as u64 * s;
        self.vertex_buf.slice(a..a + self.vertex_count as u64 * s)
    }

    /// The mesh's own indices.
    fn ib(&self) -> wgpu::BufferSlice<'_> {
        let s = match self.index_format {
            wgpu::IndexFormat::Uint16 => 2,
            wgpu::IndexFormat::Uint32 => 4,
        };
        let a = self.first_index as u64 * s;
        self.index_buf.slice(a..a + self.index_count as u64 * s)
    }
}

/// The geometry buffers bound in a render pass, so meshes sharing them skip the rebinding.
#[derive(Default)]
struct BoundGeometry {
    vertex: Option<wgpu::Buffer>,
    index: Option<wgpu::Buffer>,
}

impl BoundGeometry {
    /// Bind the mesh's (shared) buffers unless they are bound already and draw it with its
    /// base vertex and index range.
    fn draw(
        &mut self,
        pass: &mut wgpu::RenderPass<'_>,
        mesh: &GpuMesh,
        instances: std::ops::Range<u32>,
        stats: &mut FrameStats,
    ) {
        if self.vertex.as_ref() != Some(&mesh.vertex_buf) {
            pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
            self.vertex = Some(mesh.vertex_buf.clone());
            stats.buffer_sets += 1;
        }
        if self.index.as_ref() != Some(&mesh.index_buf) {
            pass.set_index_buffer(mesh.index_buf.slice(..), mesh.index_format);
            self.index = Some(mesh.index_buf.clone());
            stats.buffer_sets += 1;
        }
        pass.draw_indexed(
            mesh.first_index..mesh.first_index + mesh.index_count,
            mesh.base_vertex as i32,
            instances,
        );
    }
}

/// CPU side of a mesh before the upload.
struct MeshCpu<'a> {
    indices: Vec<u32>,
    verts: Vec<Vertex>,
    normals: Cow<'a, [Vec3]>,
}

/// Positions of all opaque, unskinned meshes of a model in one buffer: the shadow cascades draw
/// them with one call per model (depth only, so the result is the same as per mesh).
#[derive(Clone)]
struct ShadowMesh {
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_format: wgpu::IndexFormat,
    index_count: u32,
}

struct GpuModel {
    meshes: Vec<GpuMesh>,
    /// Merged opaque geometry for the shadow passes (see [`ShadowMesh`]); meshes with
    /// `in_shadow_mesh` are part of it.
    shadow: Option<ShadowMesh>,
    aabb: Aabb,
    has_blend: bool,
    has_opaque: bool,
    info: ModelInfo,
    /// GPU bytes of the model (buffers, uniforms, private textures).
    bytes: u64,
}

/// Offscreen colour + depth target a view is rendered into.
pub struct RenderTarget {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    msaa_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    /// Resolved HDR scene colour, eye adaptation and bloom textures (post.rs).
    post: post::PostTarget,
    /// G-buffer of the deferred lights, created on first use (deferred.rs).
    deferred: deferred::DeferredTarget,
    /// Depth buffer of the transform widget pass (widget_overlay.rs).
    widget: widget_overlay::WidgetTarget,
}

impl RenderTarget {
    /// The single-sample `Rgba8Unorm` result view (register this with egui).
    pub fn color_view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    /// The result texture.
    pub fn color_texture(&self) -> &wgpu::Texture {
        &self.color
    }

    /// Make the next frame expose for its own scene instead of adapting from the last one
    /// (for unrelated pictures drawn into one target, such as thumbnails).
    pub fn reset_eye_adaptation(&self) {
        self.post.reset_adaptation();
    }
}

struct DynBuffer {
    buf: Option<wgpu::Buffer>,
    capacity: u64,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

impl DynBuffer {
    fn new(label: &'static str, usage: wgpu::BufferUsages) -> Self {
        Self {
            buf: None,
            capacity: 0,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            label,
        }
    }

    /// Upload bytes (grows when needed). Returns false if empty.
    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) -> bool {
        if data.is_empty() {
            return false;
        }
        let need = data.len() as u64;
        if self.buf.is_none() || need > self.capacity {
            let cap = need.next_power_of_two().max(1024);
            self.buf = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: cap,
                usage: self.usage,
                mapped_at_creation: false,
            }));
            self.capacity = cap;
        }
        if let Some(b) = &self.buf {
            queue.write_buffer(b, 0, data);
        }
        true
    }

    fn get(&self) -> Option<&wgpu::Buffer> {
        self.buf.as_ref()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MeshKey {
    blend: bool,
    cull: bool,
    /// Draw triangles as lines via POLYGON_MODE_LINE.
    polygon_line: bool,
    /// Draw an index list of line segments (wireframe fallback).
    line_list: bool,
    /// Deferred shading: write the G-buffer (`fs_gbuffer`, deferred.rs) instead of the colour.
    gbuffer: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DebugKind {
    Lines,
    OverlayLines,
    Triangles,
}

/// GPU renderer. Create one per device and share it between all [`Viewport3d`](crate::Viewport3d)s;
/// models and textures uploaded to it are visible to every view.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    render_state: Option<egui_wgpu::RenderState>,
    supports_bc: bool,
    supports_polygon_line: bool,

    globals_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    material_layout: wgpu::BindGroupLayout,
    mesh_layout: wgpu::PipelineLayout,
    lines_layout: wgpu::PipelineLayout,
    mesh_shader: wgpu::ShaderModule,
    lines_shader: wgpu::ShaderModule,
    mesh_pipelines: HashMap<MeshKey, wgpu::RenderPipeline>,
    debug_pipelines: HashMap<DebugKind, wgpu::RenderPipeline>,
    sky_pipeline: wgpu::RenderPipeline,
    grid_pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    white: Arc<GpuTexture>,
    flat_normal: Arc<GpuTexture>,

    models: HashMap<ModelId, GpuModel>,
    next_model: u32,
    /// Shared textures (LRU, byte budget; see gpu_cache.rs).
    textures: crate::gpu_cache::TexCache<GpuTexture>,
    /// Textures a worker uploaded for the model being uploaded ([`PreparedModel`]), cached
    /// when a mesh resolves them.
    pending_textures: Vec<((u64, bool), Arc<GpuTexture>)>,
    /// Material uniform buffers by content: most materials share a handful of values.
    material_bufs: HashMap<[u32; 8], wgpu::Buffer>,
    /// Record big passes (the G-buffer, the forward scene) in two command buffers on two
    /// threads ([`Self::set_split_passes`]).
    split_passes: bool,
    /// Byte accounting and out of memory bookkeeping.
    gpu: crate::gpu_cache::Acct,

    instance_buf: DynBuffer,
    line_buf: DynBuffer,
    tri_buf: DynBuffer,

    /// World effects: water, grass, LOD lights, material variants (see [`Renderer::fx_mut`]).
    fx: crate::fx::WorldFx,

    /// GPU skinning pipeline and bone buffers, created on first use (skinning.rs).
    skin_pipe: Option<skinning::SkinPipe>,

    /// Environment (time of day lights, sky dome), see [`lighting::Environment`].
    env: lighting::EnvState,

    /// Cascaded shadow map (shadows.rs).
    shadows: shadows::ShadowState,
    /// HDR post processing pipelines (post.rs).
    post: post::PostGpu,
    /// Transform widget overlay pipelines (widget_overlay.rs).
    widget: widget_overlay::WidgetGpu,
    /// Deferred light pipelines and lights (deferred.rs).
    deferred: deferred::DeferredGpu,
    /// Render modes, anisotropic filtering state and HD lights (render_modes.rs).
    rm: render_modes::RmState,

    /// Statistics of the most recent [`Renderer::render`].
    pub stats: FrameStats,
    /// CPU / GPU timings of the most recent [`Renderer::render`] (GPU numbers lag a few frames).
    pub timings: gpu_timer::RenderTimings,
    /// Timestamp queries between the passes, when the device supports them.
    gpu_timer: Option<gpu_timer::GpuTimer>,
}

fn mesh_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Unorm8x4];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

fn instance_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
        4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4
    ];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<InstanceRaw>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &ATTRS,
    }
}

fn line_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<LineVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

const ALPHA_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};

fn depth_state(write: bool, compare: wgpu::CompareFunction) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

fn multisample() -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: SAMPLES,
        mask: !0,
        alpha_to_coverage_enabled: false,
    }
}

fn shader(device: &wgpu::Device, label: &str, body: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(Cow::Owned(format!("{COMMON}\n{body}"))),
    })
}

fn single_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    rgba: [u8; 4],
    srgb: bool,
    label: &str,
) -> Arc<GpuTexture> {
    let input = TextureInput::rgba8(None, 1, 1, rgba.to_vec());
    // A 1x1 RGBA8 upload cannot fail.
    let tex =
        texture::upload(device, queue, false, &input, srgb, label).expect("1x1 texture upload");
    Arc::new(tex)
}

impl Renderer {
    /// Create from the eframe/egui wgpu state (also enables egui integration for [`Viewport3d`](crate::Viewport3d)).
    pub fn new(render_state: &egui_wgpu::RenderState) -> Self {
        let mut r = Self::from_device(render_state.device.clone(), render_state.queue.clone());
        r.render_state = Some(render_state.clone());
        r
    }

    /// Create from a bare device and queue (headless use, tests, screenshots).
    pub fn from_device(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        gpu_mem::install_error_handler(&device);
        let features = device.features();
        let supports_bc = features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let supports_polygon_line = features.contains(wgpu::Features::POLYGON_MODE_LINE);

        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw globals layout"),
            // globals + cascaded shadow map (shadows.rs)
            entries: &shadows::globals_layout_entries(),
        });
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw material layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex_entry(1),
                tex_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shadows = shadows::ShadowState::new(&device, &material_layout);
        let globals_bg = shadows.globals_bind_group(&device, &globals_layout, &globals_buf);
        let post = post::PostGpu::new(&device);
        let widget = widget_overlay::WidgetGpu::new(&device);
        let deferred = deferred::DeferredGpu::new(&device, &globals_layout);
        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw mesh layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let lines_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw lines layout"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let mesh_shader = shader(&device, "cw mesh", MESH);
        let lines_shader = shader(&device, "cw lines", LINES);
        let sky_shader = shader(&device, "cw sky", SKY);

        let sampler = render_modes::make_sampler(&device, true);

        let fullscreen = |label: &str,
                          entry: &str,
                          depth: wgpu::DepthStencilState,
                          blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&lines_layout),
                vertex: wgpu::VertexState {
                    module: &sky_shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(depth),
                multisample: multisample(),
                fragment: Some(wgpu::FragmentState {
                    module: &sky_shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let sky_pipeline = fullscreen(
            "cw sky",
            "fs_sky",
            depth_state(false, wgpu::CompareFunction::Always),
            None,
        );
        let grid_pipeline = fullscreen(
            "cw grid",
            "fs_grid",
            depth_state(false, wgpu::CompareFunction::Greater),
            Some(ALPHA_BLEND),
        );

        let white = single_texture(&device, &queue, [255; 4], true, "cw white");
        let flat_normal = single_texture(
            &device,
            &queue,
            [128, 128, 255, 255],
            false,
            "cw flat normal",
        );
        let fx = fx_glue::new_fx(&device, &queue, &globals_layout, &material_layout);
        let rm = render_modes::RmState::new(
            &device,
            &queue,
            &globals_layout,
            &material_layout,
            &fx.ext_layout,
            &fx.fxg_buf,
        );

        Self {
            rm,
            supports_bc,
            supports_polygon_line,
            fx,
            skin_pipe: None,
            env: Default::default(),
            shadows,
            post,
            widget,
            deferred,
            render_state: None,
            globals_buf,
            globals_bg,
            material_layout,
            mesh_layout,
            lines_layout,
            mesh_shader,
            lines_shader,
            mesh_pipelines: HashMap::new(),
            debug_pipelines: HashMap::new(),
            sky_pipeline,
            grid_pipeline,
            sampler,
            white,
            flat_normal,
            models: HashMap::new(),
            next_model: 1,
            textures: Default::default(),
            pending_textures: Vec::new(),
            material_bufs: HashMap::new(),
            split_passes: true,
            gpu: Default::default(),
            instance_buf: DynBuffer::new("cw instances", wgpu::BufferUsages::VERTEX),
            line_buf: DynBuffer::new("cw lines", wgpu::BufferUsages::VERTEX),
            tri_buf: DynBuffer::new("cw triangles", wgpu::BufferUsages::VERTEX),
            stats: FrameStats::default(),
            timings: Default::default(),
            gpu_timer: gpu_timer::GpuTimer::new(&device, &queue),
            device,
            queue,
        }
    }

    /// The wgpu device.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The wgpu queue.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// The egui render state, when created with [`Renderer::new`].
    pub fn render_state(&self) -> Option<&egui_wgpu::RenderState> {
        self.render_state.as_ref()
    }

    /// True if the device supports BC1-BC7 uploads. If false, supply [`TexFormat::Rgba8`] textures.
    pub fn supports_bc(&self) -> bool {
        self.supports_bc
    }

    /// True if wireframe uses `POLYGON_MODE_LINE` (otherwise an edge line list is generated per mesh).
    pub fn supports_polygon_line(&self) -> bool {
        self.supports_polygon_line
    }

    // ------------------------------------------------------------------ textures

    /// True if a texture with this key has been uploaded (as diffuse or normal).
    pub fn has_texture(&self, key: u64) -> bool {
        self.textures.has_key(key)
    }

    /// Number of cached textures.
    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }

    /// Drop a cached texture (models already using it keep their reference).
    pub fn remove_texture(&mut self, key: u64) {
        self.textures.remove_key(key);
    }

    /// Drop every cached texture.
    pub fn clear_texture_cache(&mut self) {
        self.textures.clear();
    }

    /// Upload (or find in the cache) a texture as a diffuse (sRGB) texture. Returns false if it
    /// could not be uploaded (see the log); models then fall back to a white texture.
    pub fn upload_texture(&mut self, input: &TextureInput) -> bool {
        self.resolve_texture(input, true, "texture").is_some()
    }

    fn resolve_texture(
        &mut self,
        input: &TextureInput,
        srgb: bool,
        what: &str,
    ) -> Option<Arc<GpuTexture>> {
        if let Some(key) = input.key {
            if let Some(t) = self.textures.get((key, srgb)) {
                return Some(t);
            }
            if let Some(i) = self
                .pending_textures
                .iter()
                .position(|(k, _)| *k == (key, srgb))
            {
                let (_, t) = self.pending_textures.swap_remove(i);
                self.textures.insert((key, srgb), t.clone(), t.bytes);
                return Some(t);
            }
            if input.mips.is_empty() {
                // a reference to a texture that is not cached (any more): the caller has to
                // convert the model again with the pixel data (see `take_missing_textures`)
                if !self.textures.has_key(key) && !self.gpu.missing.contains(&key) {
                    self.gpu.missing.push(key);
                }
                return None;
            }
        }
        let label = format!("cw {what} {:?}", input.key);
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let uploaded = texture::upload(
            &self.device,
            &self.queue,
            self.supports_bc,
            input,
            srgb,
            &label,
        );
        if let Some(e) = crate::gpu_cache::pop_scope(scope) {
            log::warn!("cw-render: {what} upload ran out of GPU memory: {e}");
            self.gpu.oom_flag = true;
            return None;
        }
        match uploaded {
            Ok(t) => {
                let bytes = t.bytes;
                let t = Arc::new(t);
                if let Some(key) = input.key {
                    self.textures.insert((key, srgb), t.clone(), bytes);
                }
                Some(t)
            }
            Err(e) => {
                log::warn!("cw-render: {what} upload failed: {e}");
                None
            }
        }
    }

    // ------------------------------------------------------------------ models

    /// A handle for the uploads that can run on any thread (see [`Uploader::prepare`]).
    pub fn uploader(&self) -> Uploader {
        Uploader {
            device: self.device.clone(),
            queue: self.queue.clone(),
            supports_bc: self.supports_bc,
            supports_polygon_line: self.supports_polygon_line,
        }
    }

    /// One attempt of [`Renderer::upload_model`] (gpu_mem.rs) with the model's geometry already
    /// on the GPU: allocations that run out of memory leave a broken model behind, the caller
    /// checks and removes it.
    fn upload_model_inner(&mut self, input: &ModelInput, prepared: &PreparedGeometry) -> ModelId {
        let mut meshes = Vec::with_capacity(input.meshes.len());
        let mut aabb = Aabb::EMPTY;
        let (mut vertices, mut triangles) = (0usize, 0usize);
        let (mut has_blend, mut has_opaque) = (false, false);
        for (m, p) in input.meshes.iter().zip(&prepared.meshes) {
            let Some(p) = p else {
                continue;
            };
            let (geo, skin) = match p.slot {
                Some(slot) => {
                    let Some((vb, ib, fmt, offsets)) = &prepared.shared else {
                        continue;
                    };
                    let (bv, fi) = offsets[slot];
                    ((vb.clone(), ib.clone(), *fmt, bv, fi), None)
                }
                // skinned: own buffers the skinning pass writes
                None => {
                    let Some(c) = prep_mesh(m) else {
                        continue;
                    };
                    let Some((vb, ib, fmt, _)) =
                        make_geometry(&self.device, &[&c], skinning::vertex_usage(m))
                    else {
                        continue;
                    };
                    let skin = skinning::prepare(&self.device, m, &c.normals);
                    ((vb, ib, fmt, 0, 0), skin)
                }
            };
            let mut gm = self.upload_mesh(m, p, geo, skin);
            gm.in_shadow_mesh = p.in_shadow;
            gm.shadow_cut = !p.in_shadow
                && gm.alpha_mode == AlphaMode::Opaque
                && shadow_alpha_policy(&m.material)
                && gm._textures.first().is_some_and(|t| t.can_cut);
            gm.variant = self.fx_make_variant(m);
            aabb = aabb.union(&p.aabb);
            vertices += p.vertex_count as usize;
            triangles += p.index_count as usize / 3;
            if gm.alpha_mode == AlphaMode::Blend {
                has_blend = true;
            } else {
                has_opaque = true;
            }
            meshes.push(gm);
        }
        let shadow = prepared.shadow.clone();
        let id = ModelId(self.next_model);
        self.next_model += 1;
        let bytes = self.measure_model(&meshes, shadow.as_ref());
        self.gpu.model_bytes += bytes;
        let info = ModelInfo {
            aabb,
            meshes: meshes.len(),
            vertices,
            triangles,
        };
        self.models.insert(
            id,
            GpuModel {
                meshes,
                shadow,
                aabb,
                has_blend,
                has_opaque,
                info,
                bytes,
            },
        );
        id
    }

    /// Remove a model. Instances referring to it are skipped. Its textures are freed when no
    /// other model uses them (shared textures stay cached until evicted, see gpu_mem.rs).
    pub fn remove_model(&mut self, id: ModelId) {
        if let Some(mut m) = self.models.remove(&id) {
            self.gpu.model_bytes = self.gpu.model_bytes.saturating_sub(m.bytes);
            // the shared textures are released now (the cache sees them idle right away), the
            // buffers, bind groups and private textures are destroyed on a background thread
            let mut private: Vec<Arc<GpuTexture>> = Vec::new();
            for mesh in &mut m.meshes {
                let mut tex = std::mem::take(&mut mesh._textures);
                if let Some(v) = &mut mesh.variant {
                    tex.append(&mut v._textures);
                }
                private.extend(tex.into_iter().filter(|t| Arc::strong_count(t) == 1));
            }
            gpu_mem::retire((m, private));
        }
    }

    /// Whether the model exists.
    pub fn has_model(&self, id: ModelId) -> bool {
        self.models.contains_key(&id)
    }

    /// Number of uploaded models.
    pub fn model_count(&self) -> usize {
        self.models.len()
    }

    /// Local space bounds of a model.
    pub fn model_aabb(&self, id: ModelId) -> Option<Aabb> {
        self.models.get(&id).map(|m| m.aabb)
    }

    /// Summary information of a model.
    pub fn model_info(&self, id: ModelId) -> Option<ModelInfo> {
        self.models.get(&id).map(|m| m.info)
    }

    /// Upload one mesh whose geometry is in `geo` (vertex buffer, index buffer, index format,
    /// base vertex, first index): its material and the GPU mesh.
    fn upload_mesh(
        &mut self,
        m: &MeshInput,
        p: &PreparedMesh,
        geo: (wgpu::Buffer, wgpu::Buffer, wgpu::IndexFormat, u32, u32),
        skin: Option<skinning::MeshSkin>,
    ) -> GpuMesh {
        let (vertex_buf, index_buf, index_format, base_vertex, first_index) = geo;
        let (material_bg, textures, material_buf) = self.make_material(&m.material);
        GpuMesh {
            vertex_buf,
            index_buf,
            index_format,
            index_count: p.index_count,
            base_vertex,
            first_index,
            edges: p.edges.clone(),
            material_bg,
            material_buf,
            alpha_mode: m.material.alpha_mode,
            _textures: textures,
            extra_vb: p.extra_vb.clone(),
            vertex_count: p.vertex_count,
            variant: None,
            skin,
            in_shadow_mesh: false,
            shadow_cut: false,
        }
    }

    fn make_material(
        &mut self,
        mat: &MaterialInput,
    ) -> (wgpu::BindGroup, Vec<Arc<GpuTexture>>, wgpu::Buffer) {
        let diffuse = mat
            .diffuse
            .as_ref()
            .and_then(|t| self.resolve_texture(t, true, "diffuse"));
        let normal = mat
            .normal
            .as_ref()
            .and_then(|t| self.resolve_texture(t, false, "normal"));
        let normal_mode = match &normal {
            None => 0.0,
            Some(t) if t.format == TexFormat::Bc5 => 2.0,
            Some(_) => 1.0,
        };
        let cutoff = if mat.no_alpha_test {
            -1.0
        } else {
            alpha_test(mat.alpha_mode)
        };
        // z: an alpha blended mesh (CodeWalker draws those with `DecalMode`: the alpha is
        // multiplied by the vertex colour alpha)
        let blended = if mat.alpha_mode == AlphaMode::Blend {
            1.0
        } else {
            0.0
        };
        let uniform = MaterialUniform {
            tint: mat.tint,
            params: [cutoff, normal_mode, blended, 0.0],
        };
        let ukey: [u32; 8] = bytemuck::cast(uniform);
        let ubuf = match self.material_bufs.get(&ukey) {
            Some(b) => b.clone(),
            None => {
                let b = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("cw material"),
                        contents: bytemuck::bytes_of(&uniform),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                if self.material_bufs.len() < MATERIAL_BUFS_MAX {
                    self.material_bufs.insert(ukey, b.clone());
                }
                b
            }
        };
        let d = diffuse.clone().unwrap_or_else(|| self.white.clone());
        let n = normal.clone().unwrap_or_else(|| self.flat_normal.clone());
        let bg = render_modes::material_bind_group(
            &self.device,
            &self.material_layout,
            &ubuf,
            &d,
            &n,
            &self.sampler,
        );
        (bg, vec![d, n], ubuf)
    }

    // ------------------------------------------------------------------ picking

    /// Find the closest instance hit by `ray` using each model's bounding box (tested as an
    /// oriented box in instance space). Returns the instance index in `scene.instances` and the
    /// distance in units of `ray.dir`.
    pub fn pick(&self, scene: &Scene, ray: &Ray) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (i, inst) in scene.instances.iter().enumerate() {
            let Some(model) = self.models.get(&inst.model) else {
                continue;
            };
            if !model.aabb.is_valid() {
                continue;
            }
            if let Some(t) = model.aabb.ray_intersect_transformed(&inst.transform, ray)
                && best.is_none_or(|(_, bt)| t < bt)
            {
                best = Some((i, t));
            }
        }
        best
    }

    // ------------------------------------------------------------------ targets

    /// Create an offscreen target. Sizes are clamped to 1..=device limit.
    pub fn create_target(&self, width: u32, height: u32) -> RenderTarget {
        let max = self.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, max), height.clamp(1, max));
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let color = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cw color"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OUTPUT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let msaa = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cw color msaa"),
            size,
            mip_level_count: 1,
            sample_count: SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cw depth"),
            size,
            mip_level_count: 1,
            sample_count: SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            // deferred shading reads it in the light passes
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        RenderTarget {
            width,
            height,
            color_view: color.create_view(&Default::default()),
            msaa_view: msaa.create_view(&Default::default()),
            depth_view: depth.create_view(&Default::default()),
            color,
            post: post::PostTarget::new(&self.device, width, height),
            deferred: Default::default(),
            widget: widget_overlay::WidgetTarget::new(&self.device, width, height),
        }
    }

    /// Read the target back as tightly packed RGBA8 (blocking; for screenshots and tests).
    pub fn read_pixels(&self, target: &RenderTarget) -> Vec<u8> {
        let (w, h) = (target.width, target.height);
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw readback"),
            size: row as u64 * h as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(enc.finish()));
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        if rx.recv().is_ok_and(|r| r.is_ok())
            && let Ok(data) = slice.get_mapped_range()
        {
            for y in 0..h as usize {
                out.extend_from_slice(&data[y * row as usize..y * row as usize + w as usize * 4]);
            }
        }
        out
    }

    // ------------------------------------------------------------------ pipelines

    fn mesh_pipeline(&mut self, key: MeshKey) {
        if self.mesh_pipelines.contains_key(&key) {
            return;
        }
        let topology = if key.line_list {
            wgpu::PrimitiveTopology::LineList
        } else {
            wgpu::PrimitiveTopology::TriangleList
        };
        let colour = [Some(wgpu::ColorTargetState {
            format: COLOR_FORMAT,
            blend: if key.blend { Some(ALPHA_BLEND) } else { None },
            write_mask: wgpu::ColorWrites::COLOR,
        })];
        let gbuffer = deferred::gbuffer_targets_for(key.blend);
        let p = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cw mesh pipeline"),
                layout: Some(&self.mesh_layout),
                vertex: wgpu::VertexState {
                    module: &self.mesh_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(mesh_vertex_layout()), Some(instance_layout())],
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: if key.cull && !key.polygon_line && !key.line_list {
                        Some(wgpu::Face::Back)
                    } else {
                        None
                    },
                    polygon_mode: if key.polygon_line {
                        wgpu::PolygonMode::Line
                    } else {
                        wgpu::PolygonMode::Fill
                    },
                    ..Default::default()
                },
                depth_stencil: Some(depth_state(!key.blend, wgpu::CompareFunction::Greater)),
                multisample: multisample(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.mesh_shader,
                    entry_point: Some(match (key.gbuffer, key.blend) {
                        (false, _) => "fs_main",
                        (true, false) => "fs_gbuffer",
                        (true, true) => "fs_gbuffer_blend",
                    }),
                    compilation_options: Default::default(),
                    targets: if key.gbuffer { &gbuffer } else { &colour },
                }),
                multiview_mask: None,
                cache: None,
            });
        self.mesh_pipelines.insert(key, p);
    }

    fn debug_pipeline(&mut self, kind: DebugKind) {
        if self.debug_pipelines.contains_key(&kind) {
            return;
        }
        let (topology, entry, depth) = match kind {
            DebugKind::Lines => (
                wgpu::PrimitiveTopology::LineList,
                "fs_line",
                depth_state(false, wgpu::CompareFunction::Greater),
            ),
            DebugKind::OverlayLines => (
                wgpu::PrimitiveTopology::LineList,
                "fs_line",
                depth_state(false, wgpu::CompareFunction::Always),
            ),
            DebugKind::Triangles => (
                wgpu::PrimitiveTopology::TriangleList,
                "fs_tri",
                depth_state(false, wgpu::CompareFunction::Greater),
            ),
        };
        let p = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cw debug pipeline"),
                layout: Some(&self.lines_layout),
                vertex: wgpu::VertexState {
                    module: &self.lines_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(line_layout())],
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: Some(depth),
                multisample: multisample(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.lines_shader,
                    entry_point: Some(entry),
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
        self.debug_pipelines.insert(kind, p);
    }

    // ------------------------------------------------------------------ render

    /// Render `scene` as seen by `camera` into `target` and submit the work.
    pub fn render(
        &mut self,
        target: &RenderTarget,
        camera: &Camera,
        scene: &Scene,
        opts: &ViewOptions,
    ) {
        let mut laps = gpu_timer::CpuLaps::start();
        if let Some(t) = &mut self.gpu_timer {
            t.begin();
        }
        let aspect = target.width as f32 / target.height.max(1) as f32;
        let view_proj = camera.view_proj(aspect);
        let eye = camera.eye();
        self.write_globals(&view_proj, eye, opts);

        // ---- gather instances
        let frustum = Frustum::from_view_proj(&view_proj);
        let mut opaque: Vec<(ModelId, InstanceRaw)> = Vec::new();
        let mut blended: Vec<(f32, ModelId, InstanceRaw)> = Vec::new();
        let mut selection_lines: Vec<LineVertex> = Vec::new();
        let mut stats = FrameStats::default();
        for inst in &scene.instances {
            let Some(model) = self.models.get(&inst.model) else {
                stats.instances_culled += 1;
                continue;
            };
            let world = model.aabb.transformed(&inst.transform);
            if !frustum.intersects_aabb(&world) {
                stats.instances_culled += 1;
                continue;
            }
            stats.instances_drawn += 1;
            let raw = InstanceRaw {
                model: inst.transform.to_cols_array_2d(),
                tint: inst.tint,
                flags: [
                    if inst.selected { 1.0 } else { 0.0 },
                    inst.tint_index as f32,
                    0.0,
                    0.0,
                ],
            };
            if model.has_opaque {
                opaque.push((inst.model, raw));
            }
            if model.has_blend {
                let d = world.center().distance_squared(eye);
                blended.push((d, inst.model, raw));
            }
            if inst.selected && opts.show_selection_boxes && model.aabb.is_valid() {
                add_box(
                    &mut selection_lines,
                    &model.aabb,
                    &inst.transform,
                    [255, 170, 30, 255],
                );
            }
        }
        opaque.sort_by_key(|(m, _)| *m);
        blended.sort_by(|a, b| b.0.total_cmp(&a.0));

        let mut raws: Vec<InstanceRaw> = Vec::with_capacity(opaque.len() + blended.len());
        // batches: (model, first, count)
        let mut batches: Vec<(ModelId, u32, u32)> = Vec::new();
        for (m, raw) in &opaque {
            match batches.last_mut() {
                Some((bm, _, c)) if bm == m => *c += 1,
                _ => batches.push((*m, raws.len() as u32, 1)),
            }
            raws.push(*raw);
        }
        let blend_start = raws.len() as u32;
        for (_, _, raw) in &blended {
            raws.push(*raw);
        }
        self.instance_buf
            .write(&self.device, &self.queue, bytemuck::cast_slice(&raws));
        laps.lap("gather instances");

        // ---- debug geometry
        let mut line_data: Vec<LineVertex> =
            Vec::with_capacity(scene.lines.len() + scene.overlay_lines.len());
        line_data.extend_from_slice(&scene.lines);
        let depth_end = (line_data.len() - line_data.len() % 2) as u32;
        // keep pairs aligned: drop an odd trailing vertex of the depth tested lines
        line_data.truncate(depth_end as usize);
        line_data.extend_from_slice(&scene.overlay_lines);
        if line_data.len() % 2 == 1 {
            line_data.pop();
        }
        line_data.extend_from_slice(&selection_lines);
        let line_total = line_data.len() as u32;
        let have_lines =
            self.line_buf
                .write(&self.device, &self.queue, bytemuck::cast_slice(&line_data));
        let tri_count = (scene.triangles.len() - scene.triangles.len() % 3) as u32;
        let have_tris = self.tri_buf.write(
            &self.device,
            &self.queue,
            bytemuck::cast_slice(&scene.triangles[..tri_count as usize]),
        );

        // ---- pipelines needed this frame
        let polygon_line = opts.wireframe && self.supports_polygon_line;
        let line_list = opts.wireframe && !self.supports_polygon_line;
        let key = |blend| MeshKey {
            blend,
            cull: opts.backface_cull,
            polygon_line,
            line_list,
            gbuffer: false,
        };
        self.debug_pipeline(DebugKind::Lines);
        self.debug_pipeline(DebugKind::OverlayLines);
        self.debug_pipeline(DebugKind::Triangles);
        // deferred shading (deferred.rs): the meshes go into the G-buffer instead
        let deferred_on = self.deferred_wanted(opts);
        // render modes (render_modes.rs): may switch off variants for the frame
        let rm = self.rm_begin(
            opts,
            &batches,
            &blended,
            line_list,
            polygon_line,
            deferred_on,
        );
        let rm_on = rm.on;
        self.deferred_prepare(opts, deferred_on, &frustum, &view_proj, eye, &mut stats);
        if !batches.is_empty() {
            self.mesh_pipeline(MeshKey {
                gbuffer: deferred_on,
                ..key(false)
            });
        }
        if !blended.is_empty() {
            self.mesh_pipeline(MeshKey {
                gbuffer: deferred_on,
                ..key(true)
            });
        }
        self.fx_prepare(opts.backface_cull, polygon_line, deferred_on);
        self.env_prepare();
        laps.lap("prepare passes");
        // shadows / post processing (shadows.rs, post.rs)
        self.shadows_prepare(camera, aspect, scene, opts);
        laps.lap("shadow casters");
        self.post_prepare(target);

        // ---- record. wgpu's validation and encoding (mostly in `CommandEncoder::finish`) is
        // most of the frame's CPU time, so the shadow cascades and the G-buffer are recorded and
        // finished in their own command buffers on worker threads while this thread records the
        // rest. They are submitted in pass order: the GPU does the same work as with one encoder.
        let mut timer = self.gpu_timer.take();
        let new_encoder = |label| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) })
        };
        let mut shadow_enc = new_encoder("cw shadows");
        let shadow_enc2 = new_encoder("cw shadows 2");
        let shadow_split = self.shadows_split();
        // big passes are recorded in two parts on two threads: the G-buffer (deferred.rs), or
        // in forward the first opaque meshes of the scene pass
        let pre_parts: Vec<PrePart> = if deferred_on {
            match (!rm_on && self.split_passes)
                .then(|| self.gbuffer_split(&batches, &blended))
                .flatten()
            {
                Some(k) => deferred::GbufferPart::split(k, batches.len())
                    .into_iter()
                    .map(PrePart::Gbuffer)
                    .collect(),
                None => vec![PrePart::Gbuffer(deferred::GbufferPart::whole())],
            }
        } else {
            (!rm_on && self.split_passes)
                .then(|| self.forward_split(&batches, &blended))
                .flatten()
                .map(PrePart::Opaque)
                .into_iter()
                .collect()
        };
        let opaque_from = pre_parts
            .iter()
            .find_map(|p| match p {
                PrePart::Opaque(k) => Some(*k),
                PrePart::Gbuffer(_) => None,
            })
            .unwrap_or(0);
        let mut pre_encs: Vec<wgpu::CommandEncoder> = pre_parts
            .iter()
            .map(|p| {
                new_encoder(match p {
                    PrePart::Gbuffer(_) => "cw gbuffer",
                    PrePart::Opaque(_) => "cw scene 1",
                })
            })
            .collect();
        let mut enc = new_encoder("cw frame");
        if deferred_on {
            // before the threads: the lighting pass (this thread) binds it
            self.gbuffer_of(target);
        }
        if let Some(t) = &mut timer {
            // a timestamp at the start of a command buffer follows the work submitted before it
            t.mark(&mut shadow_enc, "start");
            t.mark(pre_encs.first_mut().unwrap_or(&mut enc), "shadows");
            if !pre_encs.is_empty() {
                t.mark(&mut enc, if deferred_on { "gbuffer" } else { "scene 1" });
            }
        }
        let this = &*self;
        let (batches_ref, blended_ref) = (&batches, &blended);
        let ms = |a: std::time::Instant, b: std::time::Instant| {
            b.duration_since(a).as_secs_f32() * 1000.0
        };
        let (shadow_part, gbuffer_part, main_cmd, mut fx_stats, main_ms) =
            std::thread::scope(|s| {
                // the cascades in two halves (each cascade is its own pass)
                let shadow_job = move |mut e: wgpu::CommandEncoder, r: std::ops::Range<usize>| {
                    move || {
                        let t0 = std::time::Instant::now();
                        let mut st = FrameStats::default();
                        this.shadows_encode(&mut e, r, &mut st);
                        let t1 = std::time::Instant::now();
                        let cmd = e.finish();
                        (cmd, st, ms(t0, t1), ms(t1, std::time::Instant::now()))
                    }
                };
                let shadows = s.spawn(shadow_job(shadow_enc, 0..shadow_split));
                let shadows2 = s.spawn(shadow_job(shadow_enc2, shadow_split..usize::MAX));
                let pre: Vec<_> = pre_encs
                    .into_iter()
                    .zip(&pre_parts)
                    .map(|(mut e, part)| {
                        s.spawn(move || {
                            let t0 = std::time::Instant::now();
                            let mut st = FrameStats::default();
                            let fx = match part {
                                PrePart::Gbuffer(part) => this.deferred_encode_gbuffer(
                                    &mut e,
                                    target,
                                    batches_ref,
                                    blended_ref,
                                    blend_start,
                                    opts,
                                    rm_on,
                                    part,
                                    &mut st,
                                ),
                                PrePart::Opaque(k) => {
                                    this.forward_encode_opaque(
                                        &mut e,
                                        target,
                                        opts,
                                        &batches_ref[..*k],
                                        polygon_line,
                                        line_list,
                                        &mut st,
                                    );
                                    crate::fx::FxStats::default()
                                }
                            };
                            let t1 = std::time::Instant::now();
                            let cmd = e.finish();
                            (cmd, st, fx, ms(t0, t1), ms(t1, std::time::Instant::now()))
                        })
                    })
                    .collect();
                let t0 = std::time::Instant::now();
                let fx_stats = this.record_main(
                    &mut enc,
                    &mut timer,
                    target,
                    opts,
                    deferred_on,
                    rm_on,
                    (batches_ref, opaque_from),
                    blended_ref,
                    blend_start,
                    polygon_line,
                    line_list,
                    (have_tris, tri_count),
                    (have_lines, depth_end, line_total),
                    &mut stats,
                );
                let t1 = std::time::Instant::now();
                let cmd = enc.finish();
                let main_ms = (ms(t0, t1), ms(t1, std::time::Instant::now()));
                fn join<T>(h: std::thread::ScopedJoinHandle<'_, T>) -> T {
                    h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
                }
                (
                    (join(shadows), join(shadows2)),
                    pre.into_iter().map(join).collect::<Vec<_>>(),
                    cmd,
                    fx_stats,
                    main_ms,
                )
            });
        laps.lap("record + finish (parallel)");
        let mut cmds = Vec::with_capacity(5);
        for (i, (cmd, st, rec, fin)) in [shadow_part.0, shadow_part.1].into_iter().enumerate() {
            stats.add(&st);
            let names = [
                ("  shadows 1: record", "  shadows 1: finish"),
                ("  shadows 2: record", "  shadows 2: finish"),
            ];
            laps.parallel(names[i].0, rec);
            laps.parallel(names[i].1, fin);
            cmds.push(cmd);
        }
        for (i, (cmd, st, gfx, rec, fin)) in gbuffer_part.into_iter().enumerate() {
            stats.add(&st);
            // the effects drawn into the G-buffer
            fx_stats.add(&gfx);
            let names = if deferred_on {
                [
                    ("  gbuffer 1: record", "  gbuffer 1: finish"),
                    ("  gbuffer 2: record", "  gbuffer 2: finish"),
                ]
            } else {
                [("  scene 1: record", "  scene 1: finish"); 2]
            };
            laps.parallel(names[i.min(1)].0, rec);
            laps.parallel(names[i.min(1)].1, fin);
            cmds.push(cmd);
        }
        laps.parallel("  scene + post: record", main_ms.0);
        laps.parallel("  scene + post: finish", main_ms.1);
        cmds.push(main_cmd);
        // the widget goes over the tone mapped image (CodeWalker draws it after the final pass)
        let mut tail = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("cw widget"),
            });
        stats.draw_calls += self.widget_encode(&mut tail, target, &view_proj, &scene.widget);
        if let Some(t) = &mut timer {
            t.mark(&mut tail, "widget");
            t.resolve(&mut tail);
        }
        cmds.push(tail.finish());
        laps.lap("record widget");
        self.queue.submit(cmds);
        if let Some(t) = &mut timer {
            t.after_submit(&self.device);
        }
        self.gpu_timer = timer;
        laps.lap("submit");
        self.rm_end(rm);
        self.stats = stats;
        self.fx.stats = fx_stats;
        let (cpu, cpu_total) = laps.finish();
        self.timings.cpu = cpu;
        self.timings.cpu_total = cpu_total;
        if let Some(t) = &self.gpu_timer {
            self.timings.gpu.clone_from(&t.last);
            self.timings.gpu_total = t.last_total;
        }
    }

    /// Record the passes after the G-buffer into `enc`: the deferred lighting, the scene pass
    /// (forward: the whole scene; deferred: the light sprites and overlays over the lit G-buffer)
    /// and the post processing. Returns the effect statistics of the scene pass.
    #[allow(clippy::too_many_arguments)]
    fn record_main(
        &self,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut Option<gpu_timer::GpuTimer>,
        target: &RenderTarget,
        opts: &ViewOptions,
        deferred_on: bool,
        rm_on: bool,
        (batches, opaque_from): (&[(ModelId, u32, u32)], usize),
        blended: &[(f32, ModelId, InstanceRaw)],
        blend_start: u32,
        polygon_line: bool,
        line_list: bool,
        (have_tris, tri_count): (bool, u32),
        (have_lines, depth_end, line_total): (bool, u32, u32),
        stats: &mut FrameStats,
    ) -> crate::fx::FxStats {
        let key = |blend| MeshKey {
            blend,
            cull: opts.backface_cull,
            polygon_line,
            line_list,
            gbuffer: false,
        };
        if deferred_on {
            self.deferred_encode_lighting(enc, target, opts, stats);
            if let Some(t) = timer {
                t.mark(enc, "deferred lighting");
            }
        }
        let fx_stats;
        {
            // (in forward the first opaque meshes may have been drawn by `forward_encode_opaque`)
            let (colour_load, depth_load) = if deferred_on || opaque_from > 0 {
                (wgpu::LoadOp::Load, wgpu::LoadOp::Load)
            } else {
                (
                    wgpu::LoadOp::Clear(clear_colour(opts)),
                    wgpu::LoadOp::Clear(0.0),
                )
            };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cw scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.msaa_view,
                    depth_slice: None,
                    resolve_target: Some(&target.post.hdr_view),
                    ops: wgpu::Operations {
                        load: colour_load,
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: depth_load,
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_bg, &[]);

            stats.bind_group_sets += 1;
            if !deferred_on && opaque_from == 0 {
                self.draw_sky(&mut pass, opts, stats);
            }

            let instance_buf = self.instance_buf.get();
            if rm_on && !deferred_on {
                self.rm_draw(
                    &mut pass,
                    batches,
                    blended,
                    blend_start,
                    opts,
                    polygon_line,
                    false,
                    false,
                    stats,
                );
            }
            // opaque + cutout
            let rest = &batches[opaque_from.min(batches.len())..];
            if let (Some(ibuf), false) = (instance_buf, rest.is_empty() || rm_on || deferred_on) {
                self.draw_opaque(&mut pass, ibuf, rest, key(false), line_list, stats);
            }
            if opts.show_grid {
                pass.set_pipeline(&self.grid_pipeline);
                pass.draw(0..3, 0..1);
            }

            if rm_on && !deferred_on {
                self.rm_draw(
                    &mut pass,
                    batches,
                    blended,
                    blend_start,
                    opts,
                    polygon_line,
                    true,
                    false,
                    stats,
                );
            }
            // blended meshes, back to front
            if let (Some(ibuf), false) = (instance_buf, blended.is_empty() || rm_on || deferred_on)
            {
                pass.set_pipeline(&self.mesh_pipelines[&key(true)]);
                pass.set_vertex_buffer(1, ibuf.slice(..));
                stats.pipeline_sets += 1;
                stats.buffer_sets += 1;
                let mut bound = BoundGeometry::default();
                for (n, (_, mid, _)) in blended.iter().enumerate() {
                    let Some(model) = self.models.get(mid) else {
                        continue;
                    };
                    let i = blend_start + n as u32;
                    for mesh in model
                        .meshes
                        .iter()
                        .filter(|m| m.alpha_mode == AlphaMode::Blend && !self.fx_owns(m, line_list))
                    {
                        draw_mesh(&mut pass, &mut bound, mesh, i..i + 1, line_list, stats);
                    }
                }
            }

            // world effects: material variants, grass, water, lights (fx_glue.rs); deferred: only
            // the light sprites, the rest is in the G-buffer
            fx_stats = self.fx_draw(
                &mut pass,
                batches,
                blended,
                blend_start,
                opts.backface_cull,
                polygon_line,
                line_list,
                if deferred_on {
                    fx_glue::FxPhase::DeferredLights
                } else {
                    fx_glue::FxPhase::All
                },
            );
            stats.draw_calls += fx_stats.draw_calls;
            stats.pipeline_sets += fx_stats.pipeline_sets;
            stats.bind_group_sets += fx_stats.bind_group_sets;
            stats.buffer_sets += fx_stats.buffer_sets;

            if have_tris && let Some(buf) = self.tri_buf.get() {
                pass.set_pipeline(&self.debug_pipelines[&DebugKind::Triangles]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..tri_count, 0..1);
                stats.draw_calls += 1;
            }

            if have_lines && let Some(buf) = self.line_buf.get() {
                pass.set_vertex_buffer(0, buf.slice(..));
                if depth_end > 0 {
                    pass.set_pipeline(&self.debug_pipelines[&DebugKind::Lines]);
                    pass.draw(0..depth_end, 0..1);
                    stats.draw_calls += 1;
                }
                if line_total > depth_end {
                    pass.set_pipeline(&self.debug_pipelines[&DebugKind::OverlayLines]);
                    pass.draw(depth_end..line_total, 0..1);
                    stats.draw_calls += 1;
                }
            }
        }
        if let Some(t) = timer {
            t.mark(enc, "scene");
        }
        self.post_encode(enc, target);
        if let Some(t) = timer {
            t.mark(enc, "post");
        }
        fx_stats
    }

    /// Whether big passes (the G-buffer, the forward scene) are recorded in two command buffers
    /// on two threads (the default; the image is the same either way).
    pub fn set_split_passes(&mut self, on: bool) {
        self.split_passes = on;
    }

    /// The plain opaque / cutout meshes of `batches` (group 0 is bound).
    fn draw_opaque(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        ibuf: &wgpu::Buffer,
        batches: &[(ModelId, u32, u32)],
        key: MeshKey,
        line_list: bool,
        stats: &mut FrameStats,
    ) {
        pass.set_pipeline(&self.mesh_pipelines[&key]);
        pass.set_vertex_buffer(1, ibuf.slice(..));
        stats.pipeline_sets += 1;
        stats.buffer_sets += 1;
        let mut bound = BoundGeometry::default();
        for &(mid, first, count) in batches {
            let Some(model) = self.models.get(&mid) else {
                continue;
            };
            for mesh in model
                .meshes
                .iter()
                .filter(|m| m.alpha_mode != AlphaMode::Blend && !self.fx_owns(m, line_list))
            {
                draw_mesh(
                    pass,
                    &mut bound,
                    mesh,
                    first..first + count,
                    line_list,
                    stats,
                );
            }
        }
    }

    /// Where the forward scene pass is split between two command buffers recorded in parallel:
    /// the number of instance batches whose plain opaque meshes go first, with the sky
    /// ([`Self::forward_encode_opaque`]), about half of the pass's recording work. `None` when
    /// the pass is small enough for one.
    fn forward_split(
        &self,
        batches: &[(ModelId, u32, u32)],
        blended: &[(f32, ModelId, InstanceRaw)],
    ) -> Option<usize> {
        let (plain, variants, rest) = self.draw_costs(batches, blended);
        let total = plain.iter().sum::<usize>() + variants.iter().sum::<usize>() + rest;
        if total < deferred::PASS_SPLIT_MIN {
            return None;
        }
        Some(deferred::split_at_half(&plain, total)).filter(|&k| k > 0)
    }

    /// The first part of the forward scene pass, recorded in its own command buffer: clear,
    /// the sky and the plain opaque meshes of `batches`, stored for the rest of the pass
    /// ([`Self::record_main`]). The draws and their order are those of a whole pass.
    #[allow(clippy::too_many_arguments)]
    fn forward_encode_opaque(
        &self,
        enc: &mut wgpu::CommandEncoder,
        target: &RenderTarget,
        opts: &ViewOptions,
        batches: &[(ModelId, u32, u32)],
        polygon_line: bool,
        line_list: bool,
        stats: &mut FrameStats,
    ) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cw scene 1"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.msaa_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_colour(opts)),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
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
        self.draw_sky(&mut pass, opts, stats);
        if let Some(ibuf) = self.instance_buf.get() {
            let key = MeshKey {
                blend: false,
                cull: opts.backface_cull,
                polygon_line,
                line_list,
                gbuffer: false,
            };
            self.draw_opaque(&mut pass, ibuf, batches, key, line_list, stats);
        }
    }

    /// The sky (environment sky dome or the gradient) and the cloud layers (group 0 is bound).
    fn draw_sky(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        opts: &ViewOptions,
        stats: &mut FrameStats,
    ) {
        if opts.show_sky && !self.env_draw_sky(pass) {
            pass.set_pipeline(&self.sky_pipeline);
            pass.draw(0..3, 0..1);
        }
        // cloud hat layers (clouds.rs) right after the sky
        if opts.show_sky {
            stats.draw_calls += self.fx.clouds.draw(pass);
        }
    }

    fn write_globals(&self, view_proj: &Mat4, eye: Vec3, opts: &ViewOptions) {
        let sun = opts.sun_dir.try_normalize().unwrap_or(Vec3::Z);
        let shading = match opts.shading {
            Shading::Lit => 0.0,
            Shading::Unlit => 1.0,
            Shading::Normals => 2.0,
        };
        let mut g = Globals {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: view_proj.inverse().to_cols_array_2d(),
            camera_pos: [eye.x, eye.y, eye.z, 1.0],
            sun_dir: [sun.x, sun.y, sun.z, 0.0],
            sun_color: [1.0, 0.93, 0.78, 0.0],
            sky_zenith: [0.06, 0.17, 0.50, 1.0],
            sky_horizon: [0.45, 0.58, 0.75, 1.0],
            ground: [0.10, 0.10, 0.09, 1.0],
            params: [
                shading,
                if opts.vertex_colours { 1.0 } else { 0.0 },
                if opts.textured { 1.0 } else { 0.0 },
                0.85,
            ],
            grid: [opts.grid_z, 1.0, 0.0, 0.0],
            // without an environment the natural ambient is the sky / ground gradient
            amb_nat_up: [0.06, 0.17, 0.50, 1.0],
            amb_nat_down: [0.10, 0.10, 0.09, 1.0],
            amb_art_up: [0.0; 4],
            amb_art_down: [0.0; 4],
            amb_dir: [0.0; 4],
        };
        self.env_override_globals(&mut g);
        self.queue
            .write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&g));
    }
}

/// CodeWalker's `BasicPS` alpha test: the meshes of its opaque and cutout buckets
/// (`IsDecal == 0`) discard the pixels whose diffuse texture alpha is at or below 0.33; the alpha
/// blended / glass / decal buckets (`IsDecal == 1`) are blended instead. `< 0` = no test.
pub(crate) fn alpha_test(mode: AlphaMode) -> f32 {
    match mode {
        AlphaMode::Opaque | AlphaMode::Cutout => ALPHA_TEST,
        AlphaMode::Blend => -1.0,
    }
}

/// The alpha test threshold of [`alpha_test`].
pub(crate) const ALPHA_TEST: f32 = 0.33;

/// Most distinct material uniforms kept for sharing (tints are a handful of values).
const MATERIAL_BUFS_MAX: usize = 4096;

/// The background colour of the scene target.
fn clear_colour(opts: &ViewOptions) -> wgpu::Color {
    let c = opts.clear_color;
    wgpu::Color {
        r: c[0] as f64,
        g: c[1] as f64,
        b: c[2] as f64,
        a: 1.0,
    }
}

/// The uploads of a model that can run on any thread: a cheap handle (device, queue and the
/// adapter's features) from [`Renderer::uploader`]. Conversion workers call
/// [`Uploader::prepare`] so the UI thread only builds the materials
/// ([`Renderer::upload_prepared`]).
#[derive(Clone)]
pub struct Uploader {
    device: wgpu::Device,
    queue: wgpu::Queue,
    supports_bc: bool,
    supports_polygon_line: bool,
}

/// A model's geometry buffers and the textures it brings with their pixels, created by
/// [`Uploader::prepare`]; give it to [`Renderer::upload_prepared`] with the same input.
pub struct PreparedModel {
    geo: PreparedGeometry,
    /// Uploaded textures by `(key, srgb)`, cached when a mesh resolves them.
    textures: Vec<((u64, bool), Arc<GpuTexture>)>,
    /// An allocation failed: the UI thread uploads the model itself.
    failed: bool,
}

impl std::fmt::Debug for PreparedModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedModel")
            .field("meshes", &self.geo.meshes.len())
            .field("textures", &self.textures.len())
            .field("failed", &self.failed)
            .finish()
    }
}

/// The buffers the unskinned meshes of a model share: vertex buffer, index buffer, index format
/// and each mesh's base vertex / first index.
type SharedGeometry = (
    wgpu::Buffer,
    wgpu::Buffer,
    wgpu::IndexFormat,
    Vec<(u32, u32)>,
);

/// The GPU geometry of a model: one vertex / index buffer for the unskinned meshes, the merged
/// shadow mesh and each mesh's own buffers.
#[derive(Clone)]
struct PreparedGeometry {
    /// Vertex buffer, index buffer, format and each unskinned mesh's base vertex / first index.
    shared: Option<SharedGeometry>,
    /// Per input mesh; `None` for meshes without triangles (not drawn).
    meshes: Vec<Option<PreparedMesh>>,
    shadow: Option<ShadowMesh>,
}

/// The GPU geometry of one mesh.
#[derive(Clone)]
struct PreparedMesh {
    /// Index into the shared offsets; `None` for a skinned mesh (its buffers are made with the
    /// skin by the UI thread).
    slot: Option<usize>,
    index_count: u32,
    vertex_count: u32,
    /// Line list of the unique edges, only built when POLYGON_MODE_LINE is missing.
    edges: Option<(wgpu::Buffer, u32)>,
    /// Render mode streams (tangents, colour 2, texture coordinates 2 / 3).
    extra_vb: Option<wgpu::Buffer>,
    aabb: Aabb,
    /// Drawn by the merged shadow mesh.
    in_shadow: bool,
}

impl Uploader {
    /// Create the geometry buffers of `input` and upload the textures it carries with pixels
    /// (the slots a mesh resolves, with their colour spaces); `extras` are the render mode
    /// streams (see [`Renderer::upload_model_with_extras`]). Runs on any thread; the result
    /// is the same as uploading on the UI thread.
    pub fn prepare(&self, input: &ModelInput, extras: &[MeshExtras]) -> PreparedModel {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let geo = self.geometry(input, extras);
        let mut textures: Vec<((u64, bool), Arc<GpuTexture>)> = Vec::new();
        let mut failed = false;
        for m in &input.meshes {
            for (t, srgb) in texture_slots(m) {
                let Some(key) = t.key else {
                    continue;
                };
                if t.mips.is_empty() || textures.iter().any(|(k, _)| *k == (key, srgb)) {
                    continue;
                }
                match texture::upload(
                    &self.device,
                    &self.queue,
                    self.supports_bc,
                    t,
                    srgb,
                    "cw texture",
                ) {
                    Ok(tex) => textures.push(((key, srgb), Arc::new(tex))),
                    // the UI thread tries again (and logs the error)
                    Err(_) => failed = true,
                }
            }
        }
        if crate::gpu_cache::pop_scope(scope).is_some() {
            failed = true;
        }
        PreparedModel {
            geo,
            textures,
            failed,
        }
    }

    /// The geometry buffers of a model (see [`PreparedGeometry`]).
    fn geometry(&self, input: &ModelInput, extras: &[MeshExtras]) -> PreparedGeometry {
        let cpu: Vec<Option<MeshCpu>> = input.meshes.iter().map(prep_mesh).collect();
        // one vertex and index buffer for the unskinned meshes
        let unskinned = |m: &MeshInput| skinning::vertex_usage(m).is_empty();
        let shared_parts: Vec<&MeshCpu> = input
            .meshes
            .iter()
            .zip(&cpu)
            .filter_map(|(m, c)| c.as_ref().filter(|_| unskinned(m)))
            .collect();
        let shared = make_geometry(&self.device, &shared_parts, wgpu::BufferUsages::empty());
        let mut shared_next = 0;
        let mut shadow_pos: Vec<[f32; 3]> = Vec::new();
        let mut shadow_idx: Vec<u32> = Vec::new();
        let mut meshes = Vec::with_capacity(input.meshes.len());
        for (mi, (m, c)) in input.meshes.iter().zip(&cpu).enumerate() {
            let Some(c) = c else {
                meshes.push(None);
                continue;
            };
            let slot = if unskinned(m) {
                if shared.is_none() {
                    meshes.push(None);
                    continue;
                }
                shared_next += 1;
                Some(shared_next - 1)
            } else {
                None
            };
            // CodeWalker's `ShadowPS` alpha tests every caster; the meshes whose texture cannot
            // fail the test (most of them) stay in the merged geometry
            let in_shadow = m.material.alpha_mode == AlphaMode::Opaque
                && slot.is_some()
                && !shadow_tests_alpha(&m.material);
            if in_shadow {
                let base = shadow_pos.len() as u32;
                shadow_pos.extend(m.positions.iter().map(|p| p.to_array()));
                shadow_idx.extend(c.indices.iter().map(|i| i + base));
            }
            let edges = (!self.supports_polygon_line).then(|| make_edges(&self.device, &c.indices));
            meshes.push(Some(PreparedMesh {
                slot,
                index_count: c.indices.len() as u32,
                vertex_count: c.verts.len() as u32,
                edges,
                extra_vb: render_modes::make_extra(&self.device, m, extras.get(mi)),
                aabb: m.aabb(),
                in_shadow,
            }));
        }
        PreparedGeometry {
            shared,
            meshes,
            shadow: make_shadow_mesh(&self.device, &shadow_pos, &shadow_idx),
        }
    }
}

/// Does the shadow pass test the diffuse alpha of an opaque material (the texture has texels at
/// or below the cutoff)? Textures that are not known yet count as such. Tint palettes read from
/// the diffuse alpha (`EnableTint == 2`) are not tested (`ShadowPS` sets the alpha to 1).
fn shadow_tests_alpha(m: &MaterialInput) -> bool {
    shadow_alpha_policy(m) && m.diffuse.as_ref().is_some_and(texture::input_can_cut)
}

/// Is the diffuse alpha of the material a coverage (not blended, not a palette column)?
fn shadow_alpha_policy(m: &MaterialInput) -> bool {
    m.alpha_mode != AlphaMode::Blend
        && !m
            .ext
            .as_deref()
            .is_some_and(|e| e.tint_source == crate::materials::TintSource::DiffuseAlpha)
}

/// The textures a mesh's material resolves when it is uploaded, with their colour spaces (the
/// order and choice of [`Renderer::upload_mesh`] and `fx_make_variant`).
fn texture_slots(m: &MeshInput) -> Vec<(&TextureInput, bool)> {
    let mat = &m.material;
    let mut v: Vec<(&TextureInput, bool)> = Vec::new();
    v.extend(mat.diffuse.as_ref().map(|t| (t, true)));
    v.extend(mat.normal.as_ref().map(|t| (t, false)));
    if let Some(ext) = mat.ext.as_deref()
        && ext.needs_variant()
    {
        v.extend(ext.specular.as_ref().map(|t| (t, false)));
        v.extend(ext.tint_palette.as_ref().map(|t| (t, true)));
        v.extend(ext.layers.iter().flatten().map(|t| (t, true)));
        v.extend(ext.layer_normals.iter().flatten().map(|t| (t, false)));
        v.extend(ext.lookup.as_ref().map(|t| (t, false)));
        v.extend(ext.livery.as_ref().map(|t| (t, true)));
        v.extend(ext.diffuse2.as_ref().map(|t| (t, true)));
        if let Some(w) = &ext.water {
            v.extend(w.foam.as_ref().map(|t| (t, true)));
            v.extend(w.flow.as_ref().map(|t| (t, false)));
        }
    }
    v
}

/// Index buffer of the unique edges of a triangle list (wireframe without POLYGON_MODE_LINE).
fn make_edges(device: &wgpu::Device, indices: &[u32]) -> (wgpu::Buffer, u32) {
    let mut seen = HashSet::new();
    let mut lines: Vec<u32> = Vec::new();
    for t in indices.as_chunks::<3>().0 {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if seen.insert((a.min(b), a.max(b))) {
                lines.extend_from_slice(&[a, b]);
            }
        }
    }
    let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cw mesh edges"),
        contents: bytemuck::cast_slice(&lines),
        usage: wgpu::BufferUsages::INDEX,
    });
    (buf, lines.len() as u32)
}

/// The merged shadow geometry of a model (`None` when it has no opaque mesh).
fn make_shadow_mesh(device: &wgpu::Device, pos: &[[f32; 3]], idx: &[u32]) -> Option<ShadowMesh> {
    if idx.is_empty() {
        return None;
    }
    let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cw shadow vertices"),
        contents: bytemuck::cast_slice(pos),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let (index_buf, index_format) = if pos.len() <= u16::MAX as usize + 1 {
        let i16s: Vec<u16> = idx.iter().map(|&i| i as u16).collect();
        (
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cw shadow indices"),
                contents: bytemuck::cast_slice(&i16s),
                usage: wgpu::BufferUsages::INDEX,
            }),
            wgpu::IndexFormat::Uint16,
        )
    } else {
        (
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cw shadow indices"),
                contents: bytemuck::cast_slice(idx),
                usage: wgpu::BufferUsages::INDEX,
            }),
            wgpu::IndexFormat::Uint32,
        )
    };
    Some(ShadowMesh {
        vertex_buf,
        index_buf,
        index_format,
        index_count: idx.len() as u32,
    })
}

/// Vertex and index buffers holding the meshes one after the other; also returns the base
/// vertex and first index of every mesh. 16 bit indices when every mesh fits.
#[allow(clippy::type_complexity)]
fn make_geometry(
    device: &wgpu::Device,
    parts: &[&MeshCpu],
    usage: wgpu::BufferUsages,
) -> Option<(
    wgpu::Buffer,
    wgpu::Buffer,
    wgpu::IndexFormat,
    Vec<(u32, u32)>,
)> {
    if parts.is_empty() {
        return None;
    }
    let small = parts.iter().all(|p| p.verts.len() <= u16::MAX as usize + 1);
    let mut verts: Vec<Vertex> = Vec::new();
    let (mut i16s, mut i32s): (Vec<u16>, Vec<u32>) = (Vec::new(), Vec::new());
    let mut offsets = Vec::with_capacity(parts.len());
    for p in parts {
        let first = if small { i16s.len() } else { i32s.len() };
        offsets.push((verts.len() as u32, first as u32));
        verts.extend_from_slice(&p.verts);
        if small {
            i16s.extend(p.indices.iter().map(|&i| i as u16));
        } else {
            i32s.extend_from_slice(&p.indices);
        }
    }
    // keep the index data a multiple of 4 bytes
    if small && i16s.len() % 2 == 1 {
        i16s.push(0);
    }
    let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cw mesh vertices"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX | usage,
    });
    let (contents, format): (&[u8], _) = if small {
        (bytemuck::cast_slice(&i16s), wgpu::IndexFormat::Uint16)
    } else {
        (bytemuck::cast_slice(&i32s), wgpu::IndexFormat::Uint32)
    };
    let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cw mesh indices"),
        contents,
        usage: wgpu::BufferUsages::INDEX,
    });
    Some((vertex_buf, index_buf, format, offsets))
}

/// Valid triangles, normals (generated when missing) and vertices of a mesh; `None` without
/// triangles.
fn prep_mesh(m: &MeshInput) -> Option<MeshCpu<'_>> {
    let nv = m.positions.len();
    if nv == 0 || nv > u32::MAX as usize {
        return None;
    }
    let mut indices: Vec<u32> = if m.indices.is_empty() {
        (0..(nv - nv % 3) as u32).collect()
    } else {
        let mut v = Vec::with_capacity(m.indices.len());
        for t in m.indices.as_chunks::<3>().0 {
            if t.iter().all(|&i| (i as usize) < nv) {
                v.extend_from_slice(t);
            }
        }
        v
    };
    indices.truncate(indices.len() - indices.len() % 3);
    if indices.is_empty() {
        return None;
    }
    let normals = if m.normals.len() == nv && m.normals.iter().all(|n| n.is_finite()) {
        Cow::Borrowed(&m.normals[..])
    } else {
        Cow::Owned(generate_normals(&m.positions, &indices))
    };
    let verts: Vec<Vertex> = (0..nv)
        .map(|i| Vertex {
            pos: m.positions[i].to_array(),
            normal: normals[i].to_array(),
            uv: m.uvs.get(i).map_or([0.0; 2], |u| u.to_array()),
            colour: m.colours.get(i).copied().unwrap_or([255; 4]),
        })
        .collect();
    Some(MeshCpu {
        indices,
        verts,
        normals,
    })
}

/// A part of a frame recorded in its own command buffer before the main one (`render`).
enum PrePart {
    /// (a part of) the G-buffer pass
    Gbuffer(deferred::GbufferPart),
    /// forward: the sky and the plain opaque meshes of the first batches of the scene pass
    Opaque(usize),
}

fn draw_mesh(
    pass: &mut wgpu::RenderPass<'_>,
    bound: &mut BoundGeometry,
    mesh: &GpuMesh,
    instances: std::ops::Range<u32>,
    line_list: bool,
    stats: &mut FrameStats,
) {
    pass.set_bind_group(1, &mesh.material_bg, &[]);
    stats.bind_group_sets += 1;
    let n = instances.end - instances.start;
    if line_list {
        let Some((buf, count)) = &mesh.edges else {
            return;
        };
        pass.set_vertex_buffer(0, mesh.vb());
        pass.set_index_buffer(buf.slice(..), wgpu::IndexFormat::Uint32);
        *bound = BoundGeometry::default();
        stats.buffer_sets += 2;
        pass.draw_indexed(0..*count, 0, instances);
    } else {
        bound.draw(pass, mesh, instances, stats);
        stats.triangles += (mesh.index_count / 3) as u64 * n as u64;
    }
    stats.draw_calls += 1;
}

fn add_box(out: &mut Vec<LineVertex>, b: &Aabb, m: &Mat4, color: [u8; 4]) {
    for (a, c) in b.edges() {
        out.push(LineVertex::new(m.transform_point3(a), color));
        out.push(LineVertex::new(m.transform_point3(c), color));
    }
}

/// Smooth vertex normals from area weighted face normals.
pub fn generate_normals(positions: &[Vec3], indices: &[u32]) -> Vec<Vec3> {
    let mut n = vec![Vec3::ZERO; positions.len()];
    for t in indices.as_chunks::<3>().0 {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        if a >= positions.len() || b >= positions.len() || c >= positions.len() {
            continue;
        }
        let f = (positions[b] - positions[a]).cross(positions[c] - positions[a]);
        n[a] += f;
        n[b] += f;
        n[c] += f;
    }
    n.into_iter()
        .map(|v| v.try_normalize().unwrap_or(Vec3::Z))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normals_of_flat_quad_point_up() {
        let pos = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ];
        let n = generate_normals(&pos, &[0, 1, 2, 0, 2, 3]);
        for v in n {
            assert!((v - Vec3::Z).length() < 1e-5);
        }
    }

    #[test]
    fn normals_ignore_out_of_range_and_degenerate() {
        let pos = [Vec3::ZERO, Vec3::ZERO, Vec3::ZERO];
        let n = generate_normals(&pos, &[0, 1, 2, 0, 1, 99]);
        assert_eq!(n.len(), 3);
        assert!(n.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn struct_sizes_match_shader_layouts() {
        assert_eq!(std::mem::size_of::<Vertex>(), 36);
        assert_eq!(std::mem::size_of::<InstanceRaw>(), 96);
        assert_eq!(std::mem::size_of::<Globals>(), 64 * 2 + 16 * 13);
        assert_eq!(std::mem::size_of::<MaterialUniform>(), 32);
        assert_eq!(std::mem::size_of::<LineVertex>(), 16);
    }
}
