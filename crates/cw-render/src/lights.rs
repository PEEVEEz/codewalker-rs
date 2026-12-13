//! LOD lights and distant lights.
//!
//! Distant lights (`DistantLODLights`) are drawn as CodeWalker's `DistantLightsShader` does:
//! additive camera facing quads textured with `distant_light` from `graphics.ytd`, size
//! `a * min(dist, 50) * 0.1` capped at 3 m, colour `(rgb, 0.25)`, night time only. Hand the
//! texture over with [`WorldFx::set_distant_light_texture`](crate::fx::WorldFx); without it a
//! procedural glow is used.
//!
//! LOD lights (`LODLights`) are point / spot / capsule lights that CodeWalker draws in its
//! deferred pass (`DeferredScene.RenderLights`, `LodLightsPS`). That pass lives in
//! `deferred.rs`: build [`DeferredLight`](crate::DeferredLight)s with [`lod_light_to_deferred`]
//! and give them to `Renderer::set_deferred_lights` (needs "Deferred shading" on in the
//! environment). When it is off, the same lights can be drawn as glow sprites here (a forward
//! fallback CodeWalker does not have), see [`LightSprite`].

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;

use crate::input::TextureInput;
use crate::renderer::COLOR_FORMAT;
use crate::renderer::deferred::{DeferredLight, DeferredLightKind};
use crate::texture::{self, GpuTexture};
use crate::water::{depth_no_write, msaa};

/// One light sprite.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct LightSprite {
    /// World position.
    pub position: [f32; 3],
    /// RGB colour and intensity in alpha (8 bit each).
    pub colour: [u8; 4],
    /// World radius of the sprite in metres.
    pub size: f32,
    /// 0 for LOD lights, 1 for distant lights.
    pub kind: f32,
}

impl LightSprite {
    /// A sprite from linear 0..1 colour and intensity.
    pub fn new(
        position: [f32; 3],
        rgb: [f32; 3],
        intensity: f32,
        size: f32,
        distant: bool,
    ) -> Self {
        let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        Self {
            position,
            colour: [b(rgb[0]), b(rgb[1]), b(rgb[2]), b(intensity)],
            size,
            kind: if distant { 1.0 } else { 0.0 },
        }
    }
}

struct Set {
    buf: Option<wgpu::Buffer>,
    count: u32,
}

/// GPU state of the light sprite pass.
pub struct LightsRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    supports_bc: bool,
    pipeline: wgpu::RenderPipeline,
    distant_pipeline: wgpu::RenderPipeline,
    distant_layout: wgpu::BindGroupLayout,
    distant_sampler: wgpu::Sampler,
    distant_tex: GpuTexture,
    distant_bg: wgpu::BindGroup,
    lod: Set,
    distant: Set,
}

impl LightsRenderer {
    /// Take the pipelines of `fresh` (built from the current WGSL sources, "Reload shaders").
    pub(crate) fn swap_shaders(&mut self, fresh: &mut LightsRenderer) {
        std::mem::swap(&mut self.pipeline, &mut fresh.pipeline);
        std::mem::swap(&mut self.distant_pipeline, &mut fresh.distant_pipeline);
    }

    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals_layout: &wgpu::BindGroupLayout,
        fx_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let src = format!(
            "{}\n{}\n{}",
            crate::shader_src!("common.wgsl"),
            crate::shader_src!("fx_common.wgsl"),
            crate::shader_src!("lights.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw lights"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw lights layout"),
            bind_group_layouts: &[Some(globals_layout), Some(fx_layout)],
            immediate_size: 0,
        });
        const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Unorm8x4, 2 => Float32, 3 => Float32
        ];
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cw lights"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<LightSprite>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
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
                    blend: Some(additive),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        // distant lights (CodeWalker DistantLightsShader)
        let dsrc = format!(
            "{}\n{}",
            crate::shader_src!("common.wgsl"),
            crate::shader_src!("distant_lights.wgsl")
        );
        let dmodule = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw distant lights"),
            source: wgpu::ShaderSource::Wgsl(dsrc.into()),
        });
        let distant_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw distant lights layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let dpl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw distant lights pl"),
            bind_group_layouts: &[Some(globals_layout), Some(&distant_layout)],
            immediate_size: 0,
        });
        const DATTRS: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4];
        let distant_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cw distant lights"),
            layout: Some(&dpl),
            vertex: wgpu::VertexState {
                module: &dmodule,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<LightSprite>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &DATTRS,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(depth_no_write()),
            multisample: msaa(),
            fragment: Some(wgpu::FragmentState {
                module: &dmodule,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(additive),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let distant_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cw distant lights sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let distant_tex = texture::upload(
            device,
            queue,
            false,
            &glow_texture(),
            false,
            "cw distant light fallback",
        )
        .expect("rgba8 glow texture");
        let distant_bg =
            distant_bind_group(device, &distant_layout, &distant_tex, &distant_sampler);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            supports_bc: device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            pipeline,
            distant_pipeline,
            distant_layout,
            distant_sampler,
            distant_tex,
            distant_bg,
            lod: Set {
                buf: None,
                count: 0,
            },
            distant: Set {
                buf: None,
                count: 0,
            },
        }
    }

    /// Set the `distant_light` texture (`None` restores the procedural glow).
    pub(crate) fn set_distant_texture(&mut self, t: Option<&TextureInput>) {
        let tex = t
            .and_then(|t| {
                texture::upload(
                    &self.device,
                    &self.queue,
                    self.supports_bc,
                    t,
                    false,
                    "cw distant_light",
                )
                .map_err(|e| log::warn!("distant_light texture: {e}"))
                .ok()
            })
            .or_else(|| {
                texture::upload(
                    &self.device,
                    &self.queue,
                    false,
                    &glow_texture(),
                    false,
                    "cw distant light fallback",
                )
                .ok()
            });
        if let Some(tex) = tex {
            self.distant_tex = tex;
            self.distant_bg = distant_bind_group(
                &self.device,
                &self.distant_layout,
                &self.distant_tex,
                &self.distant_sampler,
            );
        }
    }

    fn upload(device: &wgpu::Device, set: &mut Set, sprites: &[LightSprite]) {
        set.count = sprites.len() as u32;
        set.buf = if sprites.is_empty() {
            None
        } else {
            Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cw light sprites"),
                    contents: bytemuck::cast_slice(sprites),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            )
        };
    }

    pub(crate) fn set_lod_lights(&mut self, device: &wgpu::Device, s: &[LightSprite]) {
        Self::upload(device, &mut self.lod, s);
    }

    pub(crate) fn set_distant_lights(&mut self, device: &wgpu::Device, s: &[LightSprite]) {
        Self::upload(device, &mut self.distant, s);
    }

    /// Number of LOD light sprites.
    pub fn lod_count(&self) -> u32 {
        self.lod.count
    }

    /// Number of distant light sprites.
    pub fn distant_count(&self) -> u32 {
        self.distant.count
    }

    /// Record the draws (group 0 bound): LOD light sprites and distant lights.
    pub(crate) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        fx_bg: &wgpu::BindGroup,
        lod: bool,
        distant: bool,
    ) -> u32 {
        let mut calls = 0;
        if let (true, Some(buf)) = (lod, &self.lod.buf) {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(1, fx_bg, &[]);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..6, 0..self.lod.count);
            calls += 1;
        }
        if let (true, Some(buf)) = (distant, &self.distant.buf) {
            pass.set_pipeline(&self.distant_pipeline);
            pass.set_bind_group(1, &self.distant_bg, &[]);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..6, 0..self.distant.count);
            calls += 1;
        }
        calls
    }
}

fn distant_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    tex: &GpuTexture,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cw distant lights bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&tex.view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Soft round glow (64x64), the fallback of the `distant_light` texture.
fn glow_texture() -> TextureInput {
    let n = 64u32;
    let mut d = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let u = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r2 = u * u + v * v;
            let a = if r2 >= 1.0 {
                0.0
            } else {
                ((-r2 * 4.5).exp() + 0.35 * (-r2 * 30.0).exp()).min(1.0) * (1.0 - r2 * r2)
            };
            let b = (a * 255.0 + 0.5) as u8;
            d.extend_from_slice(&[b, b, b, b]);
        }
    }
    TextureInput::rgba8(None, n, n, d)
}

/// The deferred light of a LOD light (`RenderableLODLights` + `DeferredLODLight`): colour
/// `rgb * intensity * 96`, cone angles `byte * pi/255`, capsule extent `byte * 0.25` (half
/// length; the deferred pass takes the full length).
#[allow(clippy::too_many_arguments)] // mirrors the game light parameters
pub fn lod_light_to_deferred(
    kind: DeferredLightKind,
    position: [f32; 3],
    direction: [f32; 3],
    rgb: [f32; 3],
    intensity: f32,
    falloff: f32,
    falloff_exponent: f32,
    cone_inner: u8,
    cone_outer_or_cap_ext: u8,
) -> DeferredLight {
    const PI_255: f32 = 0.012_319_971;
    let k = intensity * 96.0;
    let (inner, outer, ext) = match kind {
        DeferredLightKind::Capsule => (0.0, 0.0, cone_outer_or_cap_ext as f32 * 0.25 * 2.0),
        _ => (
            cone_inner as f32 * PI_255,
            cone_outer_or_cap_ext as f32 * PI_255,
            0.0,
        ),
    };
    DeferredLight {
        kind,
        position: position.into(),
        direction: direction.into(),
        colour: glam::Vec3::new(rgb[0] * k, rgb[1] * k, rgb[2] * k),
        falloff,
        falloff_exponent,
        cone_inner: inner,
        cone_outer: outer,
        capsule_extent: ext,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lod_light_conversion() {
        let l = lod_light_to_deferred(
            DeferredLightKind::Spot,
            [1.0, 2.0, 3.0],
            [0.0, 0.0, -1.0],
            [1.0, 0.5, 0.0],
            0.5,
            20.0,
            4.0,
            51,
            102,
        );
        assert!((l.colour.x - 48.0).abs() < 1e-4 && (l.colour.y - 24.0).abs() < 1e-4);
        assert!((l.cone_inner - 51.0 * std::f32::consts::PI / 255.0).abs() < 1e-3);
        assert!((l.cone_outer - 102.0 * std::f32::consts::PI / 255.0).abs() < 1e-3);
        let c = lod_light_to_deferred(
            DeferredLightKind::Capsule,
            [0.0; 3],
            [1.0, 0.0, 0.0],
            [1.0; 3],
            1.0,
            5.0,
            1.0,
            0,
            40,
        );
        assert_eq!(c.capsule_extent, 20.0);
    }

    #[test]
    fn sprite_is_24_bytes() {
        assert_eq!(std::mem::size_of::<LightSprite>(), 24);
        let s = LightSprite::new([1.0, 2.0, 3.0], [1.0, 0.5, 0.0], 0.5, 2.0, true);
        assert_eq!(s.colour, [255, 128, 0, 128]);
        assert_eq!(s.kind, 1.0);
    }
}
