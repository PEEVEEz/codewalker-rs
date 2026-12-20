//! The transform widget overlay (CodeWalker `Rendering/Shaders/WidgetShader.cs`, `WidgetVS.hlsl`,
//! `WidgetPS.hlsl`).
//!
//! CodeWalker draws the widget after the final pass (tone mapping), on top of the displayed
//! image, with the depth buffer cleared first: unlit, not touched by HDR, fog, shadows or render
//! modes. This does the same: one extra pass on the displayed colour of the [`RenderTarget`]
//! after [`Renderer::post_encode`], with straight alpha blending (`SrcAlpha`, `1 - SrcAlpha`) and
//! a private depth buffer (the position and scale widgets test against themselves, the rotation
//! widget uses no depth test, as `DepthStencilMode.DisableAll` in `RenderTransformWidget`).
//!
//! The geometry comes from [`WidgetOverlay`] in the scene: a line list and a triangle list.
//!
//! This file is compiled as a child module of `renderer` (`#[path]`).

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use glam::Mat4;

use super::{DEPTH_FORMAT, DynBuffer, OUTPUT_FORMAT, RenderTarget, Renderer};
use crate::scene::{WidgetOverlay, WidgetVertex};

const SHADER: &str = include_str!("shaders/widget.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WidgetUniform {
    view_proj: [[f32; 4]; 4],
}

/// Pipelines and buffers of the widget overlay (field `widget` of the renderer).
pub(super) struct WidgetGpu {
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Indexed by `triangles as usize * 2 + depth_test as usize`.
    pipelines: [wgpu::RenderPipeline; 4],
    lines: DynBuffer,
    triangles: DynBuffer,
}

/// Depth buffer of a render target for the widget pass.
pub(super) struct WidgetTarget {
    depth_view: wgpu::TextureView,
}

impl WidgetTarget {
    pub(super) fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cw widget depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        Self {
            depth_view: depth.create_view(&Default::default()),
        }
    }
}

/// The `Blend` of CodeWalker's default blend state: colour by source alpha, destination alpha kept.
const WIDGET_BLEND: wgpu::BlendState = wgpu::BlendState {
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

impl WidgetGpu {
    /// Create the pipelines from the current WGSL source.
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw widget layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw widget pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw widget"),
            source: wgpu::ShaderSource::Wgsl(crate::shader_src::get("widget.wgsl", SHADER)),
        });
        const ATTRS: [wgpu::VertexAttribute; 3] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x4];
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<WidgetVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRS,
        };
        let make = |topology: wgpu::PrimitiveTopology, depth: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cw widget pipeline"),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: std::slice::from_ref(&Some(vertex_layout.clone())),
                },
                // double sided, as `RasterizerMode.SolidDblSided`
                primitive: wgpu::PrimitiveState {
                    topology,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth),
                    // reverse-Z: nearer is greater
                    depth_compare: Some(if depth {
                        wgpu::CompareFunction::GreaterEqual
                    } else {
                        wgpu::CompareFunction::Always
                    }),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: OUTPUT_FORMAT,
                        blend: Some(WIDGET_BLEND),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let line = wgpu::PrimitiveTopology::LineList;
        let tri = wgpu::PrimitiveTopology::TriangleList;
        let pipelines = [
            make(line, false),
            make(line, true),
            make(tri, false),
            make(tri, true),
        ];
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw widget uniform"),
            size: std::mem::size_of::<WidgetUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw widget bg"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            uniform,
            bind_group,
            pipelines,
            lines: DynBuffer::new("cw widget lines", wgpu::BufferUsages::VERTEX),
            triangles: DynBuffer::new("cw widget triangles", wgpu::BufferUsages::VERTEX),
        }
    }

    /// Take the pipelines of `fresh` (built from the current WGSL sources, "Reload shaders").
    pub(super) fn swap_shaders(&mut self, fresh: &mut WidgetGpu) {
        std::mem::swap(&mut self.pipelines, &mut fresh.pipelines);
        std::mem::swap(&mut self.bind_group, &mut fresh.bind_group);
        std::mem::swap(&mut self.uniform, &mut fresh.uniform);
    }
}

impl Renderer {
    /// Draw the widget geometry of `overlay` over the displayed colour of `target`. Call after
    /// [`Renderer::post_encode`]. Returns the number of draw calls.
    pub(super) fn widget_encode(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        target: &RenderTarget,
        view_proj: &Mat4,
        overlay: &WidgetOverlay,
    ) -> u32 {
        let nl = overlay.lines.len() - overlay.lines.len() % 2;
        // ribbons (thick lines, plane handles) go in front of the triangles: drawn after the
        // lines, under the arrow heads
        let nr = overlay.ribbons.len() - overlay.ribbons.len() % 3;
        let tris: Vec<WidgetVertex>;
        let triangles: &[WidgetVertex] = if nr == 0 {
            &overlay.triangles
        } else {
            tris = overlay.ribbons[..nr]
                .iter()
                .chain(overlay.triangles.iter())
                .copied()
                .collect();
            &tris
        };
        let nt = triangles.len() - triangles.len() % 3;
        if nl == 0 && nt == 0 {
            return 0;
        }
        let w = &mut self.widget;
        self.queue.write_buffer(
            &w.uniform,
            0,
            bytemuck::bytes_of(&WidgetUniform {
                view_proj: view_proj.to_cols_array_2d(),
            }),
        );
        let have_l = w.lines.write(
            &self.device,
            &self.queue,
            bytemuck::cast_slice(&overlay.lines[..nl]),
        );
        let have_t = w.triangles.write(
            &self.device,
            &self.queue,
            bytemuck::cast_slice(&triangles[..nt]),
        );
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cw widget"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            // the depth buffer is cleared first (`ClearDepth` in `RenderTransformWidget`)
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.widget.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &w.bind_group, &[]);
        let depth = overlay.depth_test as usize;
        let mut calls = 0;
        // lines first, then the triangles over them
        if have_l && let Some(buf) = w.lines.get() {
            pass.set_pipeline(&w.pipelines[depth]);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..nl as u32, 0..1);
            calls += 1;
        }
        if have_t && let Some(buf) = w.triangles.get() {
            pass.set_pipeline(&w.pipelines[2 + depth]);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..nt as u32, 0..1);
            calls += 1;
        }
        calls
    }
}
