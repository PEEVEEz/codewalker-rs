//! GPU skinning (linear blend skinning) as a compute pre-pass. This file is compiled as a child
//! module of `renderer` (`#[path]`) so it can reach the private GPU state.
//!
//! A mesh with [`MeshInput::blend_weights`] and [`MeshInput::blend_indices`] uploaded through
//! [`Renderer::upload_model`] keeps its bind pose in a storage buffer. Calling
//! [`Renderer::set_skin_pose`] with a matrix palette (`pose.skin()` of
//! `cw_resource::pose::SkeletonPose`) skins every vertex on the GPU straight into the vertex
//! buffer the normal mesh pipelines draw, so skinned models work with all materials and need no
//! special instance data. The pose belongs to the model, so a model shown in several poses is
//! uploaded once per pose (upload one model per animated character).

use super::*;

/// Vertex of the bind pose buffer (64 bytes; matches `Src` in `skinning.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SrcVertex {
    pos: [f32; 4],
    normal: [f32; 4],
    weights: [f32; 4],
    indices: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SkinParams {
    count: u32,
    pad: [u32; 3],
}

/// Skinning data of one mesh.
pub(super) struct MeshSkin {
    src: wgpu::Buffer,
    params: wgpu::Buffer,
    count: u32,
    /// CPU copy for the bounds of the posed mesh.
    positions: Vec<Vec3>,
    weights: Vec<[f32; 4]>,
    indices: Vec<[u32; 4]>,
}

impl MeshSkin {
    /// GPU bytes of the skin buffers (bind pose + parameters).
    pub(super) fn gpu_bytes(&self) -> u64 {
        self.src.size() + self.params.size()
    }
}

/// Compute pipeline and per-model bone matrix buffers.
pub(super) struct SkinPipe {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    bone_bufs: HashMap<ModelId, (wgpu::Buffer, usize)>,
}

impl SkinPipe {
    /// Take the compute pipeline of `fresh` (built from the current WGSL source, "Reload shaders").
    pub(super) fn swap_shaders(&mut self, fresh: &mut SkinPipe) {
        std::mem::swap(&mut self.pipeline, &mut fresh.pipeline);
    }
}

/// Extra usage flags of the vertex buffer of a mesh (skinned meshes are written by a shader).
pub(super) fn vertex_usage(m: &MeshInput) -> wgpu::BufferUsages {
    if is_skinned(m) {
        wgpu::BufferUsages::STORAGE
    } else {
        wgpu::BufferUsages::empty()
    }
}

/// Whether the mesh input carries valid skinning data.
fn is_skinned(m: &MeshInput) -> bool {
    let n = m.positions.len();
    n > 0 && m.blend_weights.len() == n && m.blend_indices.len() == n
}

/// Palette index of local blend index `k` (through the geometry bone id table when present).
fn remap(m: &MeshInput, k: u8) -> u32 {
    if m.bone_ids.is_empty() {
        k as u32
    } else {
        m.bone_ids.get(k as usize).copied().unwrap_or(0) as u32
    }
}

/// Build the skinning data of a mesh when it has blend weights and indices.
pub(super) fn prepare(device: &wgpu::Device, m: &MeshInput, normals: &[Vec3]) -> Option<MeshSkin> {
    if !is_skinned(m) {
        return None;
    }
    let indices: Vec<[u32; 4]> = m
        .blend_indices
        .iter()
        .map(|i| {
            [
                remap(m, i[0]),
                remap(m, i[1]),
                remap(m, i[2]),
                remap(m, i[3]),
            ]
        })
        .collect();
    let src: Vec<SrcVertex> = (0..m.positions.len())
        .map(|i| {
            let p = m.positions[i];
            let n = normals.get(i).copied().unwrap_or(Vec3::Z);
            SrcVertex {
                pos: [p.x, p.y, p.z, 1.0],
                normal: [n.x, n.y, n.z, 0.0],
                weights: m.blend_weights[i],
                indices: indices[i],
            }
        })
        .collect();
    let src_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cw skin source"),
        contents: bytemuck::cast_slice(&src),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cw skin params"),
        contents: bytemuck::bytes_of(&SkinParams {
            count: src.len() as u32,
            pad: [0; 3],
        }),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    Some(MeshSkin {
        src: src_buf,
        params,
        count: src.len() as u32,
        positions: m.positions.clone(),
        weights: m.blend_weights.clone(),
        indices,
    })
}

pub(super) fn make_pipe(device: &wgpu::Device) -> SkinPipe {
    let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("cw skin layout"),
        entries: &[
            storage(0, true),
            storage(1, true),
            storage(2, false),
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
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
        label: Some("cw skin pipeline layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cw skinning"),
        source: wgpu::ShaderSource::Wgsl(crate::shader_src!("skinning.wgsl")),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("cw skin pipeline"),
        layout: Some(&pl),
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    SkinPipe {
        pipeline,
        layout,
        bone_bufs: HashMap::new(),
    }
}

/// CPU reference of the skinning shader: the skinned position of every vertex. `palette[i]` is the
/// skin matrix of palette entry `i` (indices as stored in [`MeshInput::blend_indices`] after
/// the geometry bone id remap).
pub fn skin_positions(
    positions: &[Vec3],
    weights: &[[f32; 4]],
    indices: &[[u32; 4]],
    palette: &[Mat4],
) -> Vec<Vec3> {
    positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (Some(w), Some(idx)) = (weights.get(i), indices.get(i)) else {
                return *p;
            };
            let (mut acc, mut wsum) = (Vec3::ZERO, 0.0f32);
            for k in 0..4 {
                if w[k] > 0.0
                    && let Some(m) = palette.get(idx[k] as usize)
                {
                    acc += w[k] * m.transform_point3(*p);
                    wsum += w[k];
                }
            }
            if wsum > 0.0 { acc / wsum } else { *p }
        })
        .collect()
}

impl Renderer {
    /// Whether the model has at least one skinned mesh.
    pub fn is_skinned_model(&self, id: ModelId) -> bool {
        self.models
            .get(&id)
            .is_some_and(|m| m.meshes.iter().any(|g| g.skin.is_some()))
    }

    /// Pose a skinned model: skin every skinned mesh with the matrix `palette` (`abs * inverse_bind`
    /// per skeleton bone, see `cw_resource::pose::SkeletonPose::skin`) on the GPU. Updates the
    /// model bounds to the posed bounds and returns them. `None` when the model is unknown or has
    /// no skinned mesh.
    pub fn set_skin_pose(&mut self, id: ModelId, palette: &[Mat4]) -> Option<Aabb> {
        if !self.is_skinned_model(id) {
            return None;
        }
        if self.skin_pipe.is_none() {
            self.skin_pipe = Some(make_pipe(&self.device));
        }
        let pipe = self.skin_pipe.as_mut()?;
        let model = self.models.get_mut(&id)?;
        // bone matrices
        let bytes: Vec<[[f32; 4]; 4]> = if palette.is_empty() {
            vec![Mat4::IDENTITY.to_cols_array_2d()]
        } else {
            palette.iter().map(|m| m.to_cols_array_2d()).collect()
        };
        let need = bytes.len();
        let recreate = pipe.bone_bufs.get(&id).is_none_or(|(_, n)| *n < need);
        if recreate {
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cw skin bones"),
                size: (need * 64) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            pipe.bone_bufs.insert(id, (buf, need));
        }
        let (bone_buf, _) = pipe.bone_bufs.get(&id)?;
        self.queue
            .write_buffer(bone_buf, 0, bytemuck::cast_slice(&bytes));

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("cw skinning"),
            });
        let mut aabb = Aabb::EMPTY;
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("cw skin pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipe.pipeline);
            for mesh in &model.meshes {
                let Some(skin) = &mesh.skin else {
                    // unskinned meshes keep their (bind pose) bounds
                    continue;
                };
                let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("cw skin bind group"),
                    layout: &pipe.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: skin.src.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: bone_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: mesh.vertex_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: skin.params.as_entire_binding(),
                        },
                    ],
                });
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups(skin.count.div_ceil(64), 1, 1);
                let posed = skin_positions(&skin.positions, &skin.weights, &skin.indices, palette);
                aabb = aabb.union(&Aabb::from_points(posed));
            }
        }
        self.queue.submit(Some(enc.finish()));
        if aabb.is_valid() {
            model.aabb = aabb;
            model.info.aabb = aabb;
            Some(aabb)
        } else {
            None
        }
    }
}
