//! Cloud hat layers (`CloudsShader` of CodeWalker).
//!
//! CodeWalker draws the layers of one cloud hat fragment (`clouds.xml`, e.g. "contrails") as
//! unit meshes scaled by the fragment scale times 0.05 and centred on the camera, right after the
//! sky dome, with depth testing off and the default alpha blend. The pixel shader outputs the sun
//! colour with the alpha `saturate((1 - density.g) * vertex colour alpha)`; the UVs are offset by
//! the animation overrides (`CloudAnimOverrides.UVOffset1`).
//!
//! The app converts the layer drawables (archetype of `CloudHatFragLayer.filename`) to
//! [`CloudLayerInput`]s, hands them over with `WorldFx::set_cloud_layers` and updates the colour
//! and UV offsets each frame with `WorldFx::set_clouds`.

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;
use glam::{Vec2, Vec3};

use crate::input::TextureInput;
use crate::renderer::{COLOR_FORMAT, DEPTH_FORMAT, SAMPLES};
use crate::texture::{self, GpuTexture};
use crate::water::ALPHA_BLEND;

/// One layer (drawable) of a cloud hat fragment.
#[derive(Clone, Debug, Default)]
pub struct CloudLayerInput {
    /// Vertex positions (unit space, scaled by the fragment scale on the GPU).
    pub positions: Vec<Vec3>,
    /// Texture coordinates 0 (empty = zeros).
    pub uvs: Vec<Vec2>,
    /// Vertex colour 0 (RGBA); the alpha channel scales the density (empty = opaque white).
    pub colours: Vec<[u8; 4]>,
    /// Triangle list indices.
    pub indices: Vec<u32>,
    /// `DensitySampler` of the layer's shader (the green channel is the inverse density).
    pub density: Option<TextureInput>,
    /// `mHeightTigger`: the layer shows only when the camera is higher than this.
    pub height_trigger: f32,
    /// `mUVVelocity` of the layer: UV scroll per second (applied when [`CloudParams::scroll`] > 0).
    pub uv_velocity: Vec2,
}

/// Per frame cloud parameters (`CloudsShaderCloudsLocals`).
#[derive(Clone, Copy, Debug)]
pub struct CloudParams {
    /// Draw the clouds.
    pub enabled: bool,
    /// Cloud colour (CodeWalker: the colour of the directional light), display space.
    pub colour: [f32; 3],
    /// Multiplier of the alpha (1 = as CodeWalker).
    pub opacity: f32,
    /// `gUVOffset1`.
    pub uv_offset: [f32; 2],
    /// Fragment scale (`mScale`); the layers are scaled by this times 0.05.
    pub scale: [f32; 3],
    /// Time in seconds for the layer UV velocities.
    pub time: f32,
    /// Multiplier of `uv_velocity * time` (0 = static clouds like CodeWalker).
    pub scroll: f32,
}

impl Default for CloudParams {
    fn default() -> Self {
        Self {
            enabled: true,
            colour: [1.0; 3],
            opacity: 1.0,
            uv_offset: [0.0; 2],
            scale: [1.0; 3],
            time: 0.0,
            scroll: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    colour: [u8; 4],
}

/// Uniform block `CloudGlobals` of `clouds.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudGlobalsRaw {
    /// rgb colour, a opacity
    colour: [f32; 4],
    /// xy uv offset, z scroll multiplier, w time
    uv: [f32; 4],
    /// xyz scale * 0.05
    scale: [f32; 4],
}

/// Uniform block `CloudLayer` of `clouds.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudLayerRaw {
    /// x height trigger, yz uv velocity
    params: [f32; 4],
}

struct GpuLayer {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    index_count: u32,
    bind_group: wgpu::BindGroup,
    _texture: GpuTexture,
    _params: wgpu::Buffer,
}

/// GPU state of the cloud pass.
pub struct CloudRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    supports_bc: bool,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    globals: wgpu::Buffer,
    layers: Vec<GpuLayer>,
    params: CloudParams,
}

impl CloudRenderer {
    /// Take the pipeline of `fresh` (built from the current WGSL sources, "Reload shaders").
    pub(crate) fn swap_shaders(&mut self, fresh: &mut CloudRenderer) {
        std::mem::swap(&mut self.pipeline, &mut fresh.pipeline);
    }

    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let src = format!(
            "{}\n{}",
            crate::shader_src!("common.wgsl"),
            crate::shader_src!("clouds.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw clouds"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let buf = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw clouds layout"),
            entries: &[
                buf(0),
                buf(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw clouds pl"),
            bind_group_layouts: &[Some(globals_layout), Some(&layout)],
            immediate_size: 0,
        });
        const ATTRS: [wgpu::VertexAttribute; 3] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Unorm8x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cw clouds"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<CloudVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &ATTRS,
                })],
            },
            // The dome is seen from inside and the winding of the layer meshes varies, so draw
            // both sides.
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: SAMPLES,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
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
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cw clouds sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw clouds globals"),
            size: std::mem::size_of::<CloudGlobalsRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let me = Self {
            device: device.clone(),
            queue: queue.clone(),
            supports_bc: device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            pipeline,
            layout,
            sampler,
            globals,
            layers: Vec::new(),
            params: CloudParams {
                enabled: false,
                ..Default::default()
            },
        };
        me.write_globals();
        me
    }

    fn write_globals(&self) {
        let p = &self.params;
        let g = CloudGlobalsRaw {
            colour: [p.colour[0], p.colour[1], p.colour[2], p.opacity],
            uv: [p.uv_offset[0], p.uv_offset[1], p.scroll, p.time],
            scale: [p.scale[0] * 0.05, p.scale[1] * 0.05, p.scale[2] * 0.05, 0.0],
        };
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&g));
    }

    /// Replace the cloud layers (uploads now; call only when the fragment changes).
    pub(crate) fn set_layers(&mut self, layers: &[CloudLayerInput]) {
        self.layers.clear();
        for l in layers {
            let n = l.positions.len();
            if n == 0 || l.indices.is_empty() {
                continue;
            }
            let verts: Vec<CloudVertex> = (0..n)
                .map(|i| CloudVertex {
                    pos: l.positions[i].to_array(),
                    uv: l.uvs.get(i).map_or([0.0; 2], |u| u.to_array()),
                    colour: l.colours.get(i).copied().unwrap_or([255; 4]),
                })
                .collect();
            let indices: Vec<u32> = l
                .indices
                .iter()
                .copied()
                .filter(|&i| (i as usize) < n)
                .collect();
            let indices = &indices[..indices.len() / 3 * 3];
            if indices.is_empty() {
                continue;
            }
            // no density texture: zero density, so the alpha is the vertex alpha
            let dens = l
                .density
                .as_ref()
                .and_then(|t| {
                    texture::upload(
                        &self.device,
                        &self.queue,
                        self.supports_bc,
                        t,
                        false,
                        "cw cloud density",
                    )
                    .map_err(|e| log::warn!("cloud density texture: {e}"))
                    .ok()
                })
                .or_else(|| {
                    texture::upload(
                        &self.device,
                        &self.queue,
                        false,
                        &TextureInput::rgba8(None, 1, 1, vec![0, 0, 0, 255]),
                        false,
                        "cw cloud density fallback",
                    )
                    .ok()
                });
            let Some(dens) = dens else { continue };
            let params = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cw cloud layer"),
                    contents: bytemuck::bytes_of(&CloudLayerRaw {
                        params: [l.height_trigger, l.uv_velocity.x, l.uv_velocity.y, 0.0],
                    }),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cw cloud layer bg"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.globals.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&dens.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.layers.push(GpuLayer {
                vbuf: self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("cw cloud vertices"),
                        contents: bytemuck::cast_slice(&verts),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
                ibuf: self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("cw cloud indices"),
                        contents: bytemuck::cast_slice(indices),
                        usage: wgpu::BufferUsages::INDEX,
                    }),
                index_count: indices.len() as u32,
                bind_group,
                _texture: dens,
                _params: params,
            });
        }
    }

    /// Update the per frame parameters.
    pub(crate) fn set_params(&mut self, params: CloudParams) {
        self.params = params;
        self.write_globals();
    }

    /// Current parameters.
    pub fn params(&self) -> &CloudParams {
        &self.params
    }

    /// Number of layers uploaded.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Record the draw: call right after the sky, with group 0 (globals) bound.
    /// Returns the number of draw calls.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) -> u32 {
        if !self.params.enabled || self.layers.is_empty() {
            return 0;
        }
        pass.set_pipeline(&self.pipeline);
        for l in &self.layers {
            pass.set_bind_group(1, &l.bind_group, &[]);
            pass.set_vertex_buffer(0, l.vbuf.slice(..));
            pass.set_index_buffer(l.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..l.index_count, 0, 0..1);
        }
        self.layers.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_sizes() {
        assert_eq!(std::mem::size_of::<CloudGlobalsRaw>(), 48);
        assert_eq!(std::mem::size_of::<CloudLayerRaw>(), 16);
        assert_eq!(std::mem::size_of::<CloudVertex>(), 24);
    }
}
