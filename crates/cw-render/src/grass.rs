//! Instanced grass rendering.
//!
//! A ymap grass batch (`YmapGrassInstanceBatch`) is an AABB with thousands of compact instances.
//! Like CodeWalker's `RenderableInstanceBatch`, the instance data is uploaded once per batch to a
//! GPU buffer and the batch's archetype drawable (the grass blade model) is drawn once per
//! instance. The vertex shader places, scales and orients each blade, fades it out with
//! distance (`lodFadeStartDist`, `lodDist`) and sways it with the wind.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;

use crate::renderer::{COLOR_FORMAT, DEPTH_FORMAT, SAMPLES};
use crate::scene::ModelId;

/// One decoded grass instance (world space).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GrassInstance {
    /// World position.
    pub position: [f32; 3],
    /// Uniform scale.
    pub scale: f32,
    /// RGB tint and ambient occlusion in alpha.
    pub colour: [u8; 4],
    /// Terrain normal as snorm8 xyz.
    pub normal: [i8; 4],
    /// Distance fade start and end.
    pub fade: [f32; 2],
}

impl GrassInstance {
    /// Pack a unit normal into snorm8.
    pub fn pack_normal(n: [f32; 3]) -> [i8; 4] {
        let p = |v: f32| (v.clamp(-1.0, 1.0) * 127.0).round() as i8;
        [p(n[0]), p(n[1]), p(n[2]), 0]
    }
}

/// A batch to upload: all instances and the model to draw.
#[derive(Clone, Debug)]
pub struct GrassBatchInput {
    /// Model (grass blade drawable) drawn per instance.
    pub model: ModelId,
    /// The instances.
    pub instances: Vec<GrassInstance>,
}

struct GpuBatch {
    buf: wgpu::Buffer,
    count: u32,
    model: ModelId,
}

/// GPU state of the grass pass.
pub struct GrassRenderer {
    pipeline: wgpu::RenderPipeline,
    /// Deferred shading: the blades into the G-buffer (`fs_gbuffer`).
    pipeline_gbuffer: wgpu::RenderPipeline,
    /// The same with the render modes' extra vertex stream (a third vertex buffer, see
    /// `render_modes.rs`): used while a render mode shows.
    pipeline_rm: wgpu::RenderPipeline,
    pipeline_gbuffer_rm: wgpu::RenderPipeline,
    batches: HashMap<u64, GpuBatch>,
    visible: Vec<u64>,
    /// Instances drawn in the last frame.
    pub instances_drawn: u64,
}

impl GrassRenderer {
    pub(crate) fn new(
        device: &wgpu::Device,
        globals_layout: &wgpu::BindGroupLayout,
        material_layout: &wgpu::BindGroupLayout,
        fx_layout: &wgpu::BindGroupLayout,
        mesh_vertex: wgpu::VertexBufferLayout<'static>,
    ) -> Self {
        let src = format!(
            "{}\n{}\n{}",
            crate::shader_src!("common.wgsl"),
            crate::shader_src!("fx_common.wgsl"),
            crate::shader_src!("grass.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cw grass"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw grass layout"),
            bind_group_layouts: &[Some(globals_layout), Some(material_layout), Some(fx_layout)],
            immediate_size: 0,
        });
        const ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
            4 => Float32x3, 5 => Float32, 6 => Unorm8x4, 7 => Snorm8x4, 8 => Float32x2
        ];
        let colour = [Some(wgpu::ColorTargetState {
            format: COLOR_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::COLOR,
        })];
        let gbuffer = crate::renderer::deferred::gbuffer_coverage_targets();
        // the extra stream of the render modes (`ExtraRaw` of render_modes.rs)
        const EXTRA_ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            10 => Snorm8x4, 11 => Unorm8x4, 12 => Float16x2, 13 => Float16x2
        ];
        let make = |entry: &str, rm: bool, targets: &[Option<wgpu::ColorTargetState>]| {
            let mut buffers = vec![
                Some(mesh_vertex.clone()),
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GrassInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRS,
                }),
            ];
            if rm {
                buffers.push(Some(wgpu::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &EXTRA_ATTRS,
                }));
            }
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cw grass"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(if rm { "vs_rm" } else { "vs_main" }),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: SAMPLES,
                    mask: !0,
                    alpha_to_coverage_enabled: true,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = make("fs_main", false, &colour);
        let pipeline_gbuffer = make("fs_gbuffer", false, &gbuffer);
        let pipeline_rm = make("fs_main", true, &colour);
        let pipeline_gbuffer_rm = make("fs_gbuffer", true, &gbuffer);
        Self {
            pipeline,
            pipeline_gbuffer,
            pipeline_rm,
            pipeline_gbuffer_rm,
            batches: HashMap::new(),
            visible: Vec::new(),
            instances_drawn: 0,
        }
    }

    /// Is a batch with this key uploaded?
    pub fn contains(&self, key: u64) -> bool {
        self.batches.contains_key(&key)
    }

    /// Number of uploaded batches.
    pub fn batch_count(&self) -> usize {
        self.batches.len()
    }

    pub(crate) fn upload(&mut self, device: &wgpu::Device, key: u64, input: &GrassBatchInput) {
        if input.instances.is_empty() {
            self.batches.remove(&key);
            return;
        }
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cw grass instances"),
            contents: bytemuck::cast_slice(&input.instances),
            usage: wgpu::BufferUsages::VERTEX,
        });
        self.batches.insert(
            key,
            GpuBatch {
                buf,
                count: input.instances.len() as u32,
                model: input.model,
            },
        );
    }

    pub(crate) fn remove(&mut self, key: u64) {
        self.batches.remove(&key);
    }

    pub(crate) fn clear(&mut self) {
        self.batches.clear();
        self.visible.clear();
    }

    pub(crate) fn set_visible(&mut self, keys: &[u64]) {
        self.visible.clear();
        self.visible.extend_from_slice(keys);
    }

    /// Take the pipeline of `fresh` (built from the current WGSL sources, "Reload shaders").
    pub(crate) fn swap_shaders(&mut self, fresh: &mut GrassRenderer) {
        std::mem::swap(&mut self.pipeline, &mut fresh.pipeline);
        std::mem::swap(&mut self.pipeline_gbuffer, &mut fresh.pipeline_gbuffer);
        std::mem::swap(&mut self.pipeline_rm, &mut fresh.pipeline_rm);
        std::mem::swap(
            &mut self.pipeline_gbuffer_rm,
            &mut fresh.pipeline_gbuffer_rm,
        );
    }

    /// The forward pipeline; `rm`: the one that reads the render modes' extra stream.
    pub(crate) fn pipeline(&self, rm: bool) -> &wgpu::RenderPipeline {
        if rm {
            &self.pipeline_rm
        } else {
            &self.pipeline
        }
    }

    /// The G-buffer pipeline (deferred shading).
    pub(crate) fn pipeline_gbuffer(&self, rm: bool) -> &wgpu::RenderPipeline {
        if rm {
            &self.pipeline_gbuffer_rm
        } else {
            &self.pipeline_gbuffer
        }
    }

    /// `(instance buffer, count, model)` of the visible batches.
    pub(crate) fn visible_batches(&self) -> impl Iterator<Item = (&wgpu::Buffer, u32, ModelId)> {
        self.visible
            .iter()
            .filter_map(|k| self.batches.get(k))
            .map(|b| (&b.buf, b.count, b.model))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_layout_size() {
        assert_eq!(std::mem::size_of::<GrassInstance>(), 32);
        assert_eq!(GrassInstance::pack_normal([0.0, 0.0, 1.0]), [0, 0, 127, 0]);
    }
}
