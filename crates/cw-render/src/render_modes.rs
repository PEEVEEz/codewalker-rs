//! World render modes, anisotropic filtering and HD (drawable) lights.
//!
//! CodeWalker's "Render mode" combo (`WorldForm.RenderModeComboBox`) switches `BasicShader` between
//! the default shading and a few debug views: normals, tangents, vertex colours, texture
//! coordinates and a single texture sampler of the material (`TextureSamplerComboBox`, with
//! `TextureCoordsComboBox` choosing the texture coordinate set). Vertex normals are handled by
//! [`Shading::Normals`](crate::Shading); the other modes draw through the pipelines of this file
//! (`shaders/render_modes.wgsl`), which need the extra vertex streams of [`MeshInput`]
//! (tangents, second colour set, texture coordinate sets 1 and 2). The pipelines are only used
//! while a mode other than [`RenderMode::Default`] is selected.
//!
//! This file is compiled as a child module of `renderer` (`#[path]`) so it can use the renderer's
//! private GPU state.

use super::deferred::DeferredLight;
use super::*;
use crate::input::MeshExtras;

/// Names of the texture samplers of the "Tex sampler" combo, in CodeWalker's order
/// (`RenderableGeometry.GetTextureSamplerList`).
pub const TEXTURE_SAMPLERS: [&str; 22] = [
    "DiffuseSampler",
    "SpecSampler",
    "BumpSampler",
    "TintPaletteSampler",
    "DetailSampler",
    "FlowSampler",
    "FogSampler",
    "TextureSampler_layer0",
    "BumpSampler_layer0",
    "heightMapSamplerLayer0",
    "TextureSampler_layer1",
    "BumpSampler_layer1",
    "heightMapSamplerLayer1",
    "TextureSampler_layer2",
    "BumpSampler_layer2",
    "heightMapSamplerLayer2",
    "TextureSampler_layer3",
    "BumpSampler_layer3",
    "heightMapSamplerLayer3",
    "lookupSampler",
    "heightSampler",
    "FoamSampler",
];

/// Does the renderer keep the textures of this sampler (index into [`TEXTURE_SAMPLERS`])? Samplers
/// it does not have show grey, like a CodeWalker geometry without that sampler. The specular,
/// tint palette and terrain textures only exist on meshes with a material variant.
pub fn texture_sampler_supported(index: usize) -> bool {
    matches!(index, 0..=3 | 7 | 8 | 10 | 11 | 13 | 14 | 16 | 17 | 19)
}

/// The world render mode (`WorldRenderMode` plus the colour / texture coordinate index).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderMode {
    /// Regular shading.
    #[default]
    Default,
    /// Show the texture of [`ViewOptions::texture_sampler`] (coordinate set
    /// [`ViewOptions::texture_coord`]).
    SingleTexture,
    /// Vertex tangents as colour.
    VertexTangents,
    /// Vertex colour set 1 or 2.
    VertexColour(u8),
    /// Texture coordinate set 1, 2 or 3 as colour.
    TextureCoord(u8),
}

impl RenderMode {
    /// `(kind, index)` as the shader expects.
    fn shader_params(self) -> (f32, f32) {
        match self {
            RenderMode::Default | RenderMode::SingleTexture => (0.0, 1.0),
            RenderMode::VertexTangents => (1.0, 1.0),
            RenderMode::VertexColour(i) => (2.0, i.clamp(1, 2) as f32),
            RenderMode::TextureCoord(i) => (3.0, i.clamp(1, 3) as f32),
        }
    }
}

const SHADER: &str = include_str!("shaders/render_modes.wgsl");

/// Per vertex data the render modes need besides the regular vertex (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ExtraRaw {
    tangent: [i8; 4],
    colour1: [u8; 4],
    uv1: [u16; 2],
    uv2: [u16; 2],
}

const EXTRA_STRIDE: u64 = std::mem::size_of::<ExtraRaw>() as u64;

fn extra_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        10 => Snorm8x4, 11 => Unorm8x4, 12 => Float16x2, 13 => Float16x2
    ];
    wgpu::VertexBufferLayout {
        array_stride: EXTRA_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

/// `f32` -> IEEE half bits (round to nearest, saturating).
pub(crate) fn f32_to_f16(v: f32) -> u16 {
    if v.is_nan() {
        return 0;
    }
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let man = bits & 0x007f_ffff;
    if exp >= 31 {
        return sign | 0x7bff; // saturate to the largest finite half
    }
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (man | 0x0080_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    let h = sign | ((exp as u16) << 10) | (man >> 13) as u16;
    // round to nearest (carry into the exponent is correct)
    if man & 0x1000 != 0 { h + 1 } else { h }
}

/// Upload the extra vertex streams of a mesh (None if the mesh has none of them).
pub(super) fn make_extra(
    device: &wgpu::Device,
    m: &MeshInput,
    x: Option<&MeshExtras>,
) -> Option<wgpu::Buffer> {
    let n = m.positions.len();
    let empty = MeshExtras::default();
    let x = x.unwrap_or(&empty);
    // terrain meshes carry their second sets in the mesh itself
    let colours1 = if x.colours1.is_empty() {
        &m.colours1
    } else {
        &x.colours1
    };
    let uvs1 = if x.uvs1.is_empty() { &m.uvs1 } else { &x.uvs1 };
    let tan = x.tangents.len() == n;
    let c1 = colours1.len() == n;
    let u1 = uvs1.len() == n;
    let u2 = x.uvs2.len() == n;
    if !(tan || c1 || u1 || u2) {
        return None;
    }
    let snorm = |v: f32| (v.clamp(-1.0, 1.0) * 127.0).round() as i8;
    let raw: Vec<ExtraRaw> = (0..n)
        .map(|i| ExtraRaw {
            tangent: if tan {
                let t = x.tangents[i];
                [snorm(t.x), snorm(t.y), snorm(t.z), snorm(t.w)]
            } else {
                [0; 4]
            },
            colour1: if c1 { colours1[i] } else { [0, 0, 0, 255] },
            uv1: if u1 {
                [f32_to_f16(uvs1[i].x), f32_to_f16(uvs1[i].y)]
            } else {
                [0; 2]
            },
            uv2: if u2 {
                [f32_to_f16(x.uvs2[i].x), f32_to_f16(x.uvs2[i].y)]
            } else {
                [0; 2]
            },
        })
        .collect();
    Some(
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cw mesh extra vertices"),
            contents: bytemuck::cast_slice(&raw),
            usage: wgpu::BufferUsages::VERTEX,
        }),
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RmKey {
    blend: bool,
    cull: bool,
    polygon_line: bool,
    /// Deferred shading: into the G-buffer (`fs_gbuffer` / `fs_gbuffer_blend`).
    gbuffer: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ModeRaw {
    v: [f32; 4],
}

/// Renderer state of the render modes (field `rm` of the renderer).
pub(super) struct RmState {
    pub(super) shader: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    pipelines: HashMap<RmKey, wgpu::RenderPipeline>,
    param_buf: wgpu::Buffer,
    param_bg: wgpu::BindGroup,
    /// Bind group of the material extension textures for meshes without a variant (all grey).
    dummy_ext: wgpu::BindGroup,
    /// Zeros, used as extra vertex stream of meshes without one.
    zero_buf: wgpu::Buffer,
    zero_verts: u64,
    /// Drawable lights of the entities (see [`Renderer::set_hd_lights`]).
    pub(super) hd_lights: Vec<DeferredLight>,
    pub(super) anisotropic: bool,
    /// Extra streams of the model being uploaded (see `upload_model_with_extras`).
    pub(super) upload_extras: Vec<MeshExtras>,
}

/// What [`Renderer::rm_begin`] changed for one frame; hand it to [`Renderer::rm_end`].
pub(super) struct RmFrame {
    /// The render mode pipelines draw this frame.
    pub(super) on: bool,
    saved_variants: bool,
    base_lights: Option<Vec<DeferredLight>>,
}

impl RmState {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals_layout: &wgpu::BindGroupLayout,
        material_layout: &wgpu::BindGroupLayout,
        ext_layout: &wgpu::BindGroupLayout,
        fx_globals: &wgpu::Buffer,
    ) -> Self {
        let param_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cw render mode layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cw render mode pipeline layout"),
            bind_group_layouts: &[
                Some(globals_layout),
                Some(material_layout),
                Some(ext_layout),
                Some(&param_layout),
            ],
            immediate_size: 0,
        });
        let param_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw render mode params"),
            size: std::mem::size_of::<ModeRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let param_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw render mode bg"),
            layout: &param_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: param_buf.as_entire_binding(),
            }],
        });
        let grey = single_texture(device, queue, [128, 128, 128, 255], false, "cw grey");
        let zero_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw render mode dummy ext"),
            size: std::mem::size_of::<crate::materials::ExtUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: zero_uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: fx_globals.as_entire_binding(),
            },
        ];
        for b in 2..=crate::materials::EXT_LAST_BINDING {
            entries.push(wgpu::BindGroupEntry {
                binding: b,
                resource: wgpu::BindingResource::TextureView(&grey.view),
            });
        }
        let dummy_ext = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw render mode dummy ext bg"),
            layout: ext_layout,
            entries: &entries,
        });
        let zero_verts = 4096;
        Self {
            shader: shader(device, "cw render modes", SHADER),
            layout,
            pipelines: HashMap::new(),
            param_buf,
            param_bg,
            dummy_ext,
            zero_buf: zero_buffer(device, zero_verts),
            zero_verts,
            hd_lights: Vec::new(),
            anisotropic: true,
            upload_extras: Vec::new(),
        }
    }

    /// The extra vertex stream of a mesh for the render mode pipelines: its own or zeros.
    pub(super) fn extra_of<'a>(&'a self, mesh: &'a GpuMesh) -> &'a wgpu::Buffer {
        mesh.extra_vb.as_ref().unwrap_or(&self.zero_buf)
    }

    /// Drop the pipelines (after the shader was replaced).
    pub(super) fn clear_pipelines(&mut self) {
        self.pipelines.clear();
    }
}

fn zero_buffer(device: &wgpu::Device, verts: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("cw zero extra vertices"),
        size: verts * EXTRA_STRIDE,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    })
}

impl Renderer {
    /// Switch anisotropic filtering of the material samplers on or off (CodeWalker's
    /// "Anisotropic filtering"). Rebuilds the material bind groups of every uploaded mesh when
    /// the value changes.
    pub fn set_anisotropic(&mut self, on: bool) {
        if self.rm.anisotropic == on {
            return;
        }
        self.rm.anisotropic = on;
        self.sampler = make_sampler(&self.device, on);
        let (device, layout, sampler) = (
            self.device.clone(),
            self.material_layout.clone(),
            self.sampler.clone(),
        );
        for model in self.models.values_mut() {
            for mesh in &mut model.meshes {
                let [d, n] = &mesh._textures[..] else {
                    continue;
                };
                mesh.material_bg =
                    material_bind_group(&device, &layout, &mesh.material_buf, d, n, &sampler);
            }
        }
    }

    /// [`Renderer::upload_model`] with extra vertex streams for the render modes: `extras[i]`
    /// belongs to `input.meshes[i]` (missing entries mean no extra data).
    pub fn upload_model_with_extras(
        &mut self,
        input: &ModelInput,
        extras: Vec<MeshExtras>,
    ) -> ModelId {
        self.rm.upload_extras = extras;
        let id = self.upload_model(input);
        self.rm.upload_extras = Vec::new();
        id
    }

    /// Is anisotropic filtering on?
    pub fn anisotropic(&self) -> bool {
        self.rm.anisotropic
    }

    /// Set the drawable (entity) lights of the world ("HD lights"). They are added to the
    /// lights of [`Renderer::set_deferred_lights`] while the deferred light pass runs; pass an
    /// empty list to turn them off.
    pub fn set_hd_lights(&mut self, lights: Vec<DeferredLight>) {
        self.rm.hd_lights = lights;
    }

    /// The current HD lights.
    pub fn hd_lights(&self) -> &[DeferredLight] {
        &self.rm.hd_lights
    }

    /// Per frame work before recording: decide whether the render mode pipelines draw, prepare
    /// their resources and temporarily adjust the other passes (no material variants while a
    /// debug mode is shown; HD lights added to the deferred lights). `gbuffer`: the frame is
    /// drawn deferred (the render modes go into the G-buffer and are lit there, like
    /// CodeWalker's `BasicPS_Deferred`).
    pub(super) fn rm_begin(
        &mut self,
        opts: &ViewOptions,
        batches: &[(ModelId, u32, u32)],
        blended: &[(f32, ModelId, InstanceRaw)],
        line_list: bool,
        polygon_line: bool,
        gbuffer: bool,
    ) -> RmFrame {
        let on = opts.render_mode != RenderMode::Default && !line_list;
        let mut frame = RmFrame {
            on,
            saved_variants: self.fx.options.material_variants,
            base_lights: None,
        };
        if !self.rm.hd_lights.is_empty() {
            let base = self.deferred_lights().to_vec();
            let mut all = base.clone();
            all.extend_from_slice(&self.rm.hd_lights);
            self.set_deferred_lights(all);
            frame.base_lights = Some(base);
        }
        self.fx.rm_mode = [0.0; 4];
        if !on {
            return frame;
        }
        // the debug views replace every material
        self.fx.options.material_variants = false;
        let (kind, index) = opts.render_mode.shader_params();
        // the grass and the water quads read the mode from their own globals (1 + kind)
        self.fx.rm_mode = [
            kind + 1.0,
            index,
            opts.texture_sampler.min(TEXTURE_SAMPLERS.len() - 1) as f32,
            opts.texture_coord.clamp(1, 3) as f32,
        ];
        let raw = ModeRaw {
            v: [
                kind,
                index,
                opts.texture_sampler.min(TEXTURE_SAMPLERS.len() - 1) as f32,
                opts.texture_coord.clamp(1, 3) as f32,
            ],
        };
        self.queue
            .write_buffer(&self.rm.param_buf, 0, bytemuck::bytes_of(&raw));
        // zero stream long enough for the meshes drawn without extra data
        let mut need = 0u64;
        // (the grass blades read the stream too)
        let grass: Vec<ModelId> = self.fx.grass.visible_batches().map(|b| b.2).collect();
        let ids = batches
            .iter()
            .map(|b| b.0)
            .chain(blended.iter().map(|b| b.1))
            .chain(grass);
        for id in ids {
            if let Some(m) = self.models.get(&id) {
                for mesh in &m.meshes {
                    if mesh.extra_vb.is_none() {
                        need = need.max(mesh.vertex_count as u64);
                    }
                }
            }
        }
        if need > self.rm.zero_verts {
            self.rm.zero_verts = need.next_power_of_two();
            self.rm.zero_buf = zero_buffer(&self.device, self.rm.zero_verts);
        }
        let polygon_line = polygon_line && !gbuffer;
        if !batches.is_empty() {
            self.rm_pipeline(RmKey {
                blend: false,
                cull: opts.backface_cull,
                polygon_line,
                gbuffer,
            });
        }
        if !blended.is_empty() {
            self.rm_pipeline(RmKey {
                blend: true,
                cull: opts.backface_cull,
                polygon_line,
                gbuffer,
            });
        }
        frame
    }

    /// Undo what [`Renderer::rm_begin`] changed.
    pub(super) fn rm_end(&mut self, frame: RmFrame) {
        self.fx.options.material_variants = frame.saved_variants;
        if let Some(base) = frame.base_lights {
            self.set_deferred_lights(base);
        }
    }

    /// Build the render mode pipelines now (forward and G-buffer, opaque and blended; "Reload
    /// shaders" calls this inside its error scope).
    pub(super) fn rm_validate_pipelines(&mut self) {
        for blend in [false, true] {
            for gbuffer in [false, true] {
                self.rm_pipeline(RmKey {
                    blend,
                    cull: false,
                    polygon_line: false,
                    gbuffer,
                });
            }
        }
    }

    fn rm_pipeline(&mut self, key: RmKey) {
        if self.rm.pipelines.contains_key(&key) {
            return;
        }
        let colour = [Some(wgpu::ColorTargetState {
            format: COLOR_FORMAT,
            blend: if key.blend { Some(ALPHA_BLEND) } else { None },
            write_mask: wgpu::ColorWrites::COLOR,
        })];
        let gbuffer = super::deferred::gbuffer_targets_for(key.blend);
        let p = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cw render mode pipeline"),
                layout: Some(&self.rm.layout),
                vertex: wgpu::VertexState {
                    module: &self.rm.shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(mesh_vertex_layout()),
                        Some(instance_layout()),
                        Some(extra_layout()),
                    ],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: if key.cull && !key.polygon_line {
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
                    module: &self.rm.shader,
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
        self.rm.pipelines.insert(key, p);
    }

    /// Draw the opaque / cutout meshes (`blend_pass` false, `batches`) or the blended meshes
    /// (`blend_pass` true, `blended` starting at instance `blend_start`) with the render mode
    /// pipelines, into the colour target or (`gbuffer`) the deferred G-buffer. Returns the draw
    /// calls (also counted in `stats`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn rm_draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[(ModelId, u32, u32)],
        blended: &[(f32, ModelId, InstanceRaw)],
        blend_start: u32,
        opts: &ViewOptions,
        polygon_line: bool,
        blend_pass: bool,
        gbuffer: bool,
        stats: &mut FrameStats,
    ) -> u32 {
        let Some(ibuf) = self.instance_buf.get() else {
            return 0;
        };
        let key = RmKey {
            blend: blend_pass,
            cull: opts.backface_cull,
            polygon_line: polygon_line && !gbuffer,
            gbuffer,
        };
        let Some(pipeline) = self.rm.pipelines.get(&key) else {
            return 0;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(3, &self.rm.param_bg, &[]);
        pass.set_vertex_buffer(1, ibuf.slice(..));
        let mut calls = 0;
        let mut draw =
            |pass: &mut wgpu::RenderPass<'_>, mesh: &GpuMesh, range: std::ops::Range<u32>| {
                pass.set_bind_group(1, &mesh.material_bg, &[]);
                let ext = mesh
                    .variant
                    .as_ref()
                    .map_or(&self.rm.dummy_ext, |v| &v.ext_bg);
                pass.set_bind_group(2, ext, &[]);
                pass.set_vertex_buffer(0, mesh.vb());
                let extra = mesh.extra_vb.as_ref().unwrap_or(&self.rm.zero_buf);
                pass.set_vertex_buffer(2, extra.slice(..));
                pass.set_index_buffer(mesh.ib(), mesh.index_format);
                pass.draw_indexed(0..mesh.index_count, 0, range.clone());
                stats.triangles += (mesh.index_count / 3) as u64 * (range.end - range.start) as u64;
                calls += 1;
            };
        if blend_pass {
            for (n, (_, mid, _)) in blended.iter().enumerate() {
                let Some(model) = self.models.get(mid) else {
                    continue;
                };
                let i = blend_start + n as u32;
                // (CodeWalker's deferred decal modes 3 / 4 write no colour)
                for mesh in model.meshes.iter().filter(|m| {
                    m.alpha_mode == AlphaMode::Blend
                        && !(gbuffer && m.variant.as_ref().is_some_and(|v| v.decal_mode >= 3))
                }) {
                    draw(pass, mesh, i..i + 1);
                }
            }
        } else {
            for &(mid, first, count) in batches {
                let Some(model) = self.models.get(&mid) else {
                    continue;
                };
                for mesh in model
                    .meshes
                    .iter()
                    .filter(|m| m.alpha_mode != AlphaMode::Blend)
                {
                    draw(pass, mesh, first..first + count);
                }
            }
        }
        stats.draw_calls += calls;
        calls
    }
}

/// The material sampler (anisotropic or plain trilinear).
pub(super) fn make_sampler(device: &wgpu::Device, anisotropic: bool) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("cw sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: if anisotropic { 8 } else { 1 },
        ..Default::default()
    })
}

/// The group 1 bind group of a mesh material.
pub(super) fn material_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ubuf: &wgpu::Buffer,
    diffuse: &GpuTexture,
    normal: &GpuTexture,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cw material bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&diffuse.view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&normal.view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_conversion() {
        assert_eq!(f32_to_f16(0.0), 0);
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f32_to_f16(-2.0), 0xc000);
        assert_eq!(f32_to_f16(0.5), 0x3800);
        assert_eq!(f32_to_f16(1e9), 0x7bff);
        assert_eq!(f32_to_f16(65504.0), 0x7bff);
        // subnormal range
        assert_eq!(f32_to_f16(6.103_515_6e-5), 0x0400);
        assert_eq!(f32_to_f16(1e-9), 0);
    }

    #[test]
    fn sampler_list() {
        assert_eq!(TEXTURE_SAMPLERS.len(), 22);
        assert!(texture_sampler_supported(0));
        assert!(!texture_sampler_supported(5));
        assert_eq!(RenderMode::VertexColour(2).shader_params(), (2.0, 2.0));
    }
}
