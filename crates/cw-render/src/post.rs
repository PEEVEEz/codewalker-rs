//! HDR scene target, eye adaptation and bloom (CodeWalker `Rendering/Shaders/PostProcessor.cs`).
//!
//! The scene is always drawn into a floating point target ([`COLOR_FORMAT`]); this pass writes
//! the displayed `Rgba8Unorm` colour. Without HDR it is a plain copy. With HDR (the environment's
//! `hdr` flag, "HDR rendering" in the world view) the lit shaders keep values above 1 and this
//! pass does what CodeWalker's post processor does:
//!
//! 1. luminance of an 81 x 81 grid of scene samples, reduced 3 x 3 at a time to one average,
//! 2. eye adaptation: the adapted luminance moves towards the average at `LumBlendSpeed` (2/s),
//! 3. bloom: bright pass (above 50) of an 1/8 size grid, 15 tap gaussian blur both ways,
//! 4. final pass: `c *= 0.72 / lum; c *= 1 + c / 1.5; c /= 1 + c; c += 0.6 * bloom`.
//!
//! This file is compiled as a child module of `renderer` (`#[path]`).

use std::sync::Mutex;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;

use super::{COLOR_FORMAT, OUTPUT_FORMAT, RenderTarget, Renderer};

/// Speed of the eye adaptation (CodeWalker `hdrLumBlendSpeed`).
pub const LUM_BLEND_SPEED: f32 = 2.0;
/// Sizes of the luminance reduction chain (81 = CodeWalker `ToneMappingTexSize`).
const LUM_SIZES: [u32; 5] = [81, 27, 9, 3, 1];
const LUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const SHADER: &str = include_str!("shaders/post.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PostUniform {
    params: [f32; 4],
}

/// Frame to frame state of a target's eye adaptation.
#[derive(Clone, Copy, Default)]
struct AdaptState {
    /// Adapted luminance texture written last (0 or 1).
    current: usize,
    /// Time of the last HDR frame; `None` makes the next frame snap to the scene luminance.
    last: Option<Instant>,
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let v = t.create_view(&Default::default());
    (t, v)
}

/// Post processing textures of one render target.
pub(super) struct PostTarget {
    _hdr: wgpu::Texture,
    /// Resolved single sample scene colour ([`COLOR_FORMAT`]).
    pub(super) hdr_view: wgpu::TextureView,
    lum: Vec<(wgpu::Texture, wgpu::TextureView)>,
    adapted: [(wgpu::Texture, wgpu::TextureView); 2],
    bloom_a: (wgpu::Texture, wgpu::TextureView),
    bloom_b: (wgpu::Texture, wgpu::TextureView),
    state: Mutex<AdaptState>,
}

impl PostTarget {
    /// Forget the eye adaptation: the next frame snaps to its own scene luminance.
    pub(super) fn reset_adaptation(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).last = None;
    }

    /// Create the textures for a `width` x `height` target.
    pub(super) fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let (hdr, hdr_view) = texture(device, "cw hdr scene", width, height, COLOR_FORMAT);
        let lum = LUM_SIZES
            .iter()
            .map(|&s| texture(device, "cw luminance", s, s, LUM_FORMAT))
            .collect();
        let adapted = [
            texture(device, "cw adapted luminance", 1, 1, LUM_FORMAT),
            texture(device, "cw adapted luminance", 1, 1, LUM_FORMAT),
        ];
        let (bw, bh) = ((width / 8).max(1), (height / 8).max(1));
        Self {
            _hdr: hdr,
            hdr_view,
            lum,
            adapted,
            bloom_a: texture(device, "cw bloom", bw, bh, COLOR_FORMAT),
            bloom_b: texture(device, "cw bloom", bw, bh, COLOR_FORMAT),
            state: Mutex::new(AdaptState::default()),
        }
    }
}

/// Pipelines of the post passes (field `post` of the renderer).
pub(super) struct PostGpu {
    layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    dummy: (wgpu::Texture, wgpu::TextureView),
    lum_sample: wgpu::RenderPipeline,
    lum_reduce: wgpu::RenderPipeline,
    lum_adapt: wgpu::RenderPipeline,
    bloom_h: wgpu::RenderPipeline,
    bloom_v: wgpu::RenderPipeline,
    final_pass: wgpu::RenderPipeline,
}

impl PostGpu {
    /// Create the pipelines.
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let tex = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw post layout"),
            entries: &[
                tex(0, false),
                tex(1, false),
                tex(2, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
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
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw post pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw post"),
            source: wgpu::ShaderSource::Wgsl(crate::shader_src::get("post.wgsl", SHADER)),
        });
        let pipeline = |entry: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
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
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw post uniform"),
            size: std::mem::size_of::<PostUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cw post sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            lum_sample: pipeline("fs_lum_sample", LUM_FORMAT),
            lum_reduce: pipeline("fs_lum_reduce", LUM_FORMAT),
            lum_adapt: pipeline("fs_lum_adapt", LUM_FORMAT),
            bloom_h: pipeline("fs_bloom_h", COLOR_FORMAT),
            bloom_v: pipeline("fs_bloom_v", COLOR_FORMAT),
            final_pass: pipeline("fs_final", OUTPUT_FORMAT),
            dummy: texture(device, "cw post dummy", 1, 1, LUM_FORMAT),
            layout,
            uniform,
            sampler,
        }
    }

    /// Take the pipelines of `fresh` (built from the current WGSL sources, "Reload shaders").
    pub(super) fn swap_shaders(&mut self, fresh: &mut PostGpu) {
        std::mem::swap(&mut self.lum_sample, &mut fresh.lum_sample);
        std::mem::swap(&mut self.lum_reduce, &mut fresh.lum_reduce);
        std::mem::swap(&mut self.lum_adapt, &mut fresh.lum_adapt);
        std::mem::swap(&mut self.bloom_h, &mut fresh.bloom_h);
        std::mem::swap(&mut self.bloom_v, &mut fresh.bloom_v);
        std::mem::swap(&mut self.final_pass, &mut fresh.final_pass);
    }

    fn bind_group(
        &self,
        device: &wgpu::Device,
        a: &wgpu::TextureView,
        b: Option<&wgpu::TextureView>,
        c: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw post bg"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(a),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(b.unwrap_or(&self.dummy.1)),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(c),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.uniform.as_entire_binding(),
                },
            ],
        })
    }
}

fn run(
    enc: &mut wgpu::CommandEncoder,
    label: &str,
    pipeline: &wgpu::RenderPipeline,
    bg: &wgpu::BindGroup,
    target: &wgpu::TextureView,
) {
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bg, &[]);
    pass.draw(0..3, 0..1);
}

impl Renderer {
    /// Whether the next frames are tone mapped (the environment asks for HDR).
    pub fn hdr_active(&self) -> bool {
        self.env.env.as_ref().is_some_and(|e| e.hdr)
    }

    /// Write the post uniform for `target` (eye adaptation blend factor). Call before recording.
    pub(super) fn post_prepare(&self, target: &RenderTarget) {
        let hdr = self.hdr_active();
        let mut st = *target.post.state.lock().unwrap_or_else(|e| e.into_inner());
        let blend = if hdr {
            let now = Instant::now();
            let b = match st.last {
                Some(t) => (now.duration_since(t).as_secs_f32() * LUM_BLEND_SPEED).min(1.0),
                None => 1.0,
            };
            st.last = Some(now);
            b
        } else {
            st.last = None;
            1.0
        };
        *target.post.state.lock().unwrap_or_else(|e| e.into_inner()) = st;
        let bloom = self.env.env.as_ref().is_none_or(|e| e.bloom);
        let u = PostUniform {
            params: [
                blend,
                if hdr { 1.0 } else { 0.0 },
                if bloom { 1.0 } else { 0.0 },
                0.0,
            ],
        };
        self.queue
            .write_buffer(&self.post.uniform, 0, bytemuck::bytes_of(&u));
    }

    /// Record the post passes: resolved scene colour -> displayed colour of `target`.
    pub(super) fn post_encode(&self, enc: &mut wgpu::CommandEncoder, target: &RenderTarget) {
        let p = &self.post;
        let t = &target.post;
        let dev = &self.device;
        if !self.hdr_active() {
            let bg = p.bind_group(dev, &t.hdr_view, None, &t.bloom_b.1);
            run(enc, "cw post copy", &p.final_pass, &bg, &target.color_view);
            return;
        }
        let mut st = *t.state.lock().unwrap_or_else(|e| e.into_inner());
        let prev = st.current;
        let cur = 1 - prev;
        st.current = cur;
        *t.state.lock().unwrap_or_else(|e| e.into_inner()) = st;

        // 1. luminance grid + reduction
        let bg = p.bind_group(dev, &t.hdr_view, None, &t.bloom_b.1);
        run(enc, "cw lum sample", &p.lum_sample, &bg, &t.lum[0].1);
        for i in 1..t.lum.len() {
            let bg = p.bind_group(dev, &t.lum[i - 1].1, None, &t.bloom_b.1);
            run(enc, "cw lum reduce", &p.lum_reduce, &bg, &t.lum[i].1);
        }
        // 2. eye adaptation
        let last = &t.lum[t.lum.len() - 1].1;
        let bg = p.bind_group(dev, last, Some(&t.adapted[prev].1), &t.bloom_b.1);
        run(enc, "cw lum adapt", &p.lum_adapt, &bg, &t.adapted[cur].1);
        let adapted = &t.adapted[cur].1;
        // 3. bloom
        let bloom = self.env.env.as_ref().is_none_or(|e| e.bloom);
        if bloom {
            let bg = p.bind_group(dev, &t.hdr_view, Some(adapted), &t.bloom_b.1);
            run(enc, "cw bloom h", &p.bloom_h, &bg, &t.bloom_a.1);
            let bg = p.bind_group(dev, &t.bloom_a.1, Some(adapted), &t.bloom_a.1);
            run(enc, "cw bloom v", &p.bloom_v, &bg, &t.bloom_b.1);
        }
        // 4. tone mapping
        let bg = p.bind_group(dev, &t.hdr_view, Some(adapted), &t.bloom_b.1);
        run(enc, "cw post final", &p.final_pass, &bg, &target.color_view);
    }
}

#[cfg(test)]
mod tests {
    /// CodeWalker's tone mapping curve (PPFinalPassPS), for reference values.
    fn tone_map(c: f32, lum: f32) -> f32 {
        let mut v = c * (0.72 / (lum.clamp(0.2, 10.0) + 0.001));
        v *= 1.0 + v / 1.5;
        v / (1.0 + v)
    }

    #[test]
    fn tone_map_maps_average_to_mid_grey() {
        // a pixel at the average luminance ends up around 0.52
        let v = tone_map(1.0, 1.0);
        assert!((v - 0.516).abs() < 0.01, "{v}");
        // brighter scenes are exposed down
        assert!(tone_map(4.0, 4.0) < tone_map(4.0, 1.0));
        // the curve never reaches 1
        assert!(tone_map(1000.0, 0.2) < 1.0);
    }
}
