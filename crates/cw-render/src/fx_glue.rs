//! Renderer hooks of the world effects. This file is compiled as a child module of
//! `renderer` (`#[path]`) so it can use the renderer's private GPU state.

use super::*;
use crate::fx::{VariantKey, WorldFx};
use crate::materials::{ExtTextures, ExtUniform, ExtraVertex, MaterialExt, VariantMesh};

/// Create the effects for a new renderer.
pub(super) fn new_fx(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    globals_layout: &wgpu::BindGroupLayout,
    material_layout: &wgpu::BindGroupLayout,
) -> WorldFx {
    WorldFx::new(
        device,
        queue,
        globals_layout,
        material_layout,
        mesh_vertex_layout(),
    )
}

/// Which effects [`Renderer::fx_draw`] draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FxPhase {
    /// Forward shading: everything, in one go (opaque variants, grass, blended variants, water,
    /// LOD / distant lights).
    All,
    /// Deferred shading, after the light passes and before the blended meshes: the drawable
    /// water meshes (the other opaque variants are in the G-buffer), grass and the water.
    DeferredOpaque,
    /// Deferred shading, after the blended meshes: blended variants and the LOD / distant lights.
    DeferredBlend,
}

impl Renderer {
    /// The world effects (water, grass, lights, material variants).
    pub fn fx(&self) -> &WorldFx {
        &self.fx
    }

    /// The world effects, mutable (options, data uploads).
    pub fn fx_mut(&mut self) -> &mut WorldFx {
        &mut self.fx
    }

    /// Upload a model for use as grass blade: same as [`Renderer::upload_model`].
    pub fn upload_grass_model(&mut self, input: &ModelInput) -> ModelId {
        self.upload_model(input)
    }

    /// Is this texture usable: it has pixel data or refers to a resident cached texture?
    fn tex_ready(&self, t: &Option<TextureInput>) -> bool {
        t.as_ref()
            .is_some_and(|t| !t.mips.is_empty() || t.key.is_some_and(|k| self.has_texture(k)))
    }

    fn ext_texture(
        &mut self,
        t: &Option<TextureInput>,
        srgb: bool,
        what: &str,
    ) -> Option<Arc<GpuTexture>> {
        let t = t.as_ref()?;
        self.resolve_texture(t, srgb, what)
    }

    /// Build the variant data of a mesh whose material has a [`MaterialExt`] that needs it.
    pub(super) fn fx_make_variant(&mut self, m: &MeshInput) -> Option<VariantMesh> {
        let ext: &MaterialExt = m.material.ext.as_deref()?;
        if !ext.needs_variant() {
            return None;
        }
        let spec = self.ext_texture(&ext.specular, false, "specular");
        let palette = self.ext_texture(&ext.tint_palette, true, "tint palette");
        let layers: Vec<Option<Arc<GpuTexture>>> = (0..4)
            .map(|i| self.ext_texture(&ext.layers[i], true, "terrain layer"))
            .collect();
        let lnorm: Vec<Option<Arc<GpuTexture>>> = (0..4)
            .map(|i| self.ext_texture(&ext.layer_normals[i], false, "terrain normal"))
            .collect();
        let lookup = self.ext_texture(&ext.lookup, false, "terrain lookup");
        let livery = self.ext_texture(&ext.livery, true, "livery");
        let water_mesh = ext.water.as_ref().map(|w| {
            let foam = self.ext_texture(&w.foam, true, "water foam");
            let flow = self.ext_texture(&w.flow, false, "water flow");
            let diffuse = self.tex_ready(&m.material.diffuse);
            let bump = self.tex_ready(&m.material.normal);
            self.fx
                .water
                .make_mesh(w, diffuse, bump, foam, flow, "cw water mesh bg")
        });
        let have = ExtTextures {
            palette_rows: palette.as_ref().map_or(0.0, |p| p.height as f32),
            layer_normals: lnorm.iter().any(|t| t.is_some()),
            lookup: lookup.is_some(),
            layers: [
                layers[0].is_some(),
                layers[1].is_some(),
                layers[2].is_some(),
                layers[3].is_some(),
            ],
            livery: livery.is_some(),
        };
        let uniform = ExtUniform::new(ext, &have);
        let ubuf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cw material ext"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let white = self.white.clone();
        let flat = self.flat_normal.clone();
        let pick = |t: &Option<Arc<GpuTexture>>, d: &Arc<GpuTexture>| {
            t.clone().unwrap_or_else(|| d.clone())
        };
        let views: Vec<Arc<GpuTexture>> = vec![
            pick(&spec, &white),
            pick(&palette, &white),
            pick(&layers[0], &white),
            pick(&layers[1], &white),
            pick(&layers[2], &white),
            pick(&layers[3], &white),
            pick(&lookup, &white),
            pick(&lnorm[0], &flat),
            pick(&lnorm[1], &flat),
            pick(&lnorm[2], &flat),
            pick(&lnorm[3], &flat),
            pick(&livery, &white),
        ];
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: self.fx.fxg_buf.as_entire_binding(),
            },
        ];
        for (i, v) in views.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: 2 + i as u32,
                resource: wgpu::BindingResource::TextureView(&v.view),
            });
        }
        let ext_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cw material ext bg"),
            layout: &self.fx.ext_layout,
            entries: &entries,
        });
        let terrain = ext.is_terrain();
        let extra_vb = terrain.then(|| {
            let n = m.positions.len();
            let v: Vec<ExtraVertex> = (0..n)
                .map(|i| ExtraVertex {
                    colour1: m.colours1.get(i).copied().unwrap_or([0, 0, 0, 255]),
                    uv1: m
                        .uvs1
                        .get(i)
                        .or_else(|| m.uvs.get(i))
                        .map_or([0.0; 2], |u| u.to_array()),
                })
                .collect();
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cw terrain extra vertices"),
                    contents: bytemuck::cast_slice(&v),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });
        let mut keep: Vec<Arc<GpuTexture>> = Vec::new();
        keep.extend(spec);
        keep.extend(palette);
        keep.extend(layers.into_iter().flatten());
        keep.extend(lnorm.into_iter().flatten());
        keep.extend(lookup);
        keep.extend(livery);
        self.fx.has_variants = true;
        self.fx.has_water_meshes |= water_mesh.is_some();
        Some(VariantMesh {
            ext_bg,
            terrain,
            decal: ext.decal,
            billboard: ext.billboard,
            water: water_mesh,
            extra_vb,
            _textures: keep,
        })
    }

    fn fx_variant_pipeline(&mut self, key: VariantKey) {
        if self.fx.variants.contains_key(&key) {
            return;
        }
        let mut buffers = vec![Some(mesh_vertex_layout()), Some(instance_layout())];
        if key.terrain {
            buffers.push(Some(crate::materials::extra_vertex_layout()));
        }
        let bias = if key.decal {
            wgpu::DepthBiasState {
                constant: 8,
                slope_scale: 2.0,
                clamp: 0.0,
            }
        } else {
            wgpu::DepthBiasState::default()
        };
        let mut depth = depth_state(!key.blend, wgpu::CompareFunction::Greater);
        depth.bias = bias;
        let colour = [Some(wgpu::ColorTargetState {
            format: COLOR_FORMAT,
            blend: if key.blend { Some(ALPHA_BLEND) } else { None },
            write_mask: wgpu::ColorWrites::COLOR,
        })];
        let gbuffer = deferred::gbuffer_targets();
        let p = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cw material variant"),
                layout: Some(&self.fx.variant_layout),
                vertex: wgpu::VertexState {
                    module: &self.fx.variant_shader,
                    entry_point: Some(if key.terrain {
                        "vs_terrain"
                    } else if key.billboard {
                        "vs_billboard"
                    } else {
                        "vs_main"
                    }),
                    compilation_options: Default::default(),
                    buffers: &buffers,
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
                depth_stencil: Some(depth),
                multisample: multisample(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.fx.variant_shader,
                    entry_point: Some(if key.gbuffer { "fs_gbuffer" } else { "fs_main" }),
                    compilation_options: Default::default(),
                    targets: if key.gbuffer { &gbuffer } else { &colour },
                }),
                multiview_mask: None,
                cache: None,
            });
        self.fx.variants.insert(key, p);
    }

    /// The pipeline of the drawable `water_*` meshes (`water_geom.wgsl`): alpha blended, no depth
    /// writes, foam / decal shaders with a depth bias over the surface.
    fn fx_water_pipeline(&mut self, overlay: bool, polygon_line: bool) {
        if self.fx.water.has_geom_pipeline(overlay, polygon_line) {
            return;
        }
        let mut depth = depth_state(false, wgpu::CompareFunction::Greater);
        if overlay {
            depth.bias = wgpu::DepthBiasState {
                constant: 8,
                slope_scale: 2.0,
                clamp: 0.0,
            };
        }
        let module = &self.fx.water.module;
        let p = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cw water geometry"),
                layout: Some(&self.fx.water.geom_layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_geom"),
                    compilation_options: Default::default(),
                    buffers: &[Some(mesh_vertex_layout()), Some(instance_layout())],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: if polygon_line {
                        wgpu::PolygonMode::Line
                    } else {
                        wgpu::PolygonMode::Fill
                    },
                    ..Default::default()
                },
                depth_stencil: Some(depth),
                multisample: multisample(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs_geom"),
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
        self.fx
            .water
            .geom_pipelines
            .insert((overlay, polygon_line), p);
    }

    /// Per frame work before the pass is recorded: fx uniforms, variant pipelines.
    /// `gbuffer`: the frame is drawn deferred (the G-buffer variant pipelines are needed).
    pub(super) fn fx_prepare(&mut self, cull: bool, polygon_line: bool, gbuffer: bool) {
        // the water is lit by the light ambient colour only (WaterPS passes no vertex colour)
        self.fx.options.light_ambient = self.env.env.as_ref().filter(|e| e.lighting).map(|e| {
            let c = e.light_amb_colour;
            [
                c.x.max(0.0).powf(2.2),
                c.y.max(0.0).powf(2.2),
                c.z.max(0.0).powf(2.2),
            ]
        });
        self.fx.write_globals();
        if self.fx.has_water_meshes && self.fx.has_variants && self.fx.options.material_variants {
            for overlay in [false, true] {
                self.fx_water_pipeline(overlay, polygon_line);
            }
        }
        if self.fx.has_variants && self.fx.options.material_variants {
            let key = |terrain, billboard, blend, decal, gbuffer| VariantKey {
                terrain,
                billboard,
                blend,
                decal,
                cull,
                polygon_line,
                gbuffer,
            };
            // opaque / cutout: forward, or into the G-buffer when deferred
            for (terrain, billboard) in [(false, false), (true, false), (false, true)] {
                self.fx_variant_pipeline(key(terrain, billboard, false, false, gbuffer));
            }
            for decal in [false, true] {
                self.fx_variant_pipeline(key(false, false, true, decal, false));
            }
        }
    }

    /// Build every variant and water pipeline now ("Reload shaders" does this inside an error
    /// scope so entry point / binding mistakes are reported before the new shaders are kept).
    pub(super) fn fx_validate_pipelines(&mut self) {
        let key = |terrain, billboard, blend, decal, gbuffer| VariantKey {
            terrain,
            billboard,
            blend,
            decal,
            cull: false,
            polygon_line: false,
            gbuffer,
        };
        for k in [
            key(false, false, false, false, false),
            key(true, false, false, false, false),
            key(false, true, false, false, false),
            key(false, false, true, false, false),
            key(false, false, true, true, false),
            key(false, false, false, false, true),
            key(true, false, false, false, true),
            key(false, true, false, false, true),
        ] {
            self.fx_variant_pipeline(k);
        }
        for overlay in [false, true] {
            self.fx_water_pipeline(overlay, false);
        }
    }

    /// Should the main loops skip this mesh because the effects draw it?
    pub(super) fn fx_owns(&self, mesh: &GpuMesh, line_list: bool) -> bool {
        mesh.variant.is_some() && !line_list && self.fx.options.material_variants
    }

    /// Draw the opaque / cutout material variants of `batches` into the G-buffer (deferred
    /// shading; group 0 is bound). Drawable water meshes are left to the forward pass. Returns
    /// the meshes drawn.
    pub(super) fn fx_draw_gbuffer(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[(ModelId, u32, u32)],
        ibuf: &wgpu::Buffer,
        cull: bool,
        stats: &mut FrameStats,
    ) -> u32 {
        if !(self.fx.has_variants && self.fx.options.material_variants) {
            return 0;
        }
        let mut drawn = 0;
        let mut last = None;
        for &(mid, first, count) in batches {
            let Some(model) = self.models.get(&mid) else {
                continue;
            };
            for mesh in model
                .meshes
                .iter()
                .filter(|m| m.alpha_mode != AlphaMode::Blend)
            {
                let Some(v) = &mesh.variant else { continue };
                if v.water.is_some() {
                    continue;
                }
                let key = VariantKey {
                    terrain: v.terrain,
                    billboard: v.billboard,
                    blend: false,
                    decal: false,
                    cull,
                    polygon_line: false,
                    gbuffer: true,
                };
                let Some(p) = self.fx.variants.get(&key) else {
                    continue;
                };
                if last != Some(key) {
                    pass.set_pipeline(p);
                    last = Some(key);
                    stats.pipeline_sets += 1;
                }
                pass.set_bind_group(1, &mesh.material_bg, &[]);
                pass.set_bind_group(2, &v.ext_bg, &[]);
                pass.set_vertex_buffer(0, mesh.vb());
                pass.set_vertex_buffer(1, ibuf.slice(..));
                if let Some(e) = &v.extra_vb {
                    pass.set_vertex_buffer(2, e.slice(..));
                    stats.buffer_sets += 1;
                }
                pass.set_index_buffer(mesh.ib(), mesh.index_format);
                pass.draw_indexed(0..mesh.index_count, 0, first..first + count);
                stats.bind_group_sets += 2;
                stats.buffer_sets += 3;
                stats.draw_calls += 1;
                stats.triangles += (mesh.index_count / 3) as u64 * count as u64;
                drawn += 1;
            }
        }
        drawn
    }

    /// Draw the effects inside the scene pass (group 0 is bound). `phase` picks what (see
    /// [`FxPhase`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn fx_draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[(ModelId, u32, u32)],
        blended: &[(f32, ModelId, InstanceRaw)],
        blend_start: u32,
        cull: bool,
        polygon_line: bool,
        line_list: bool,
        phase: FxPhase,
    ) -> crate::fx::FxStats {
        // (opaque variants, only their drawable water, grass, blended variants, water, lights)
        let (do_opaque, water_only, do_grass, do_blend, do_water, do_lights) = match phase {
            FxPhase::All => (true, false, true, true, true, true),
            FxPhase::DeferredOpaque => (true, true, true, false, true, false),
            FxPhase::DeferredBlend => (false, false, false, true, false, true),
        };
        let fx = &self.fx;
        let mut calls = 0u32;
        let mut variant_meshes = 0u32;
        let mut grass_instances = 0u64;
        let ibuf = self.instance_buf.get();
        let variants_on = fx.has_variants && fx.options.material_variants && !line_list;
        // (pipelines, bind groups, buffers) set by the variant draws
        let binds = std::cell::Cell::new((0u32, 0u32, 0u32));
        let count = |p: u32, b: u32, v: u32| {
            let (a, c, d) = binds.get();
            binds.set((a + p, c + b, d + v));
        };

        let draw_variant = |pass: &mut wgpu::RenderPass<'_>,
                            mesh: &GpuMesh,
                            ibuf: &wgpu::Buffer,
                            range: std::ops::Range<u32>,
                            blend: bool,
                            last: &mut Option<VariantKey>|
         -> bool {
            let Some(v) = &mesh.variant else { return false };
            if let Some(w) = &v.water {
                // drawable water: the water shader, group 1 is the water globals
                let Some(p) = fx.water.geom_pipelines.get(&(w.overlay, polygon_line)) else {
                    return false;
                };
                pass.set_pipeline(p);
                *last = None;
                pass.set_bind_group(1, fx.water.globals_bind_group(), &[]);
                pass.set_bind_group(2, &mesh.material_bg, &[]);
                pass.set_bind_group(3, &w.bg, &[]);
                pass.set_vertex_buffer(0, mesh.vb());
                pass.set_vertex_buffer(1, ibuf.slice(..));
                pass.set_index_buffer(mesh.ib(), mesh.index_format);
                pass.draw_indexed(0..mesh.index_count, 0, range);
                count(1, 3, 3);
                return true;
            }
            let key = VariantKey {
                terrain: v.terrain,
                billboard: v.billboard,
                blend,
                decal: v.decal && blend,
                cull,
                polygon_line,
                gbuffer: false,
            };
            let Some(p) = fx.variants.get(&key) else {
                return false;
            };
            if *last != Some(key) {
                pass.set_pipeline(p);
                *last = Some(key);
                count(1, 0, 0);
            }
            pass.set_bind_group(1, &mesh.material_bg, &[]);
            pass.set_bind_group(2, &v.ext_bg, &[]);
            pass.set_vertex_buffer(0, mesh.vb());
            pass.set_vertex_buffer(1, ibuf.slice(..));
            if let Some(e) = &v.extra_vb {
                pass.set_vertex_buffer(2, e.slice(..));
                count(0, 0, 1);
            }
            pass.set_index_buffer(mesh.ib(), mesh.index_format);
            pass.draw_indexed(0..mesh.index_count, 0, range);
            count(0, 2, 3);
            true
        };

        // opaque / cutout variants
        if let (true, true, Some(ibuf)) = (do_opaque, variants_on, ibuf) {
            let mut last = None;
            for &(mid, first, count) in batches {
                let Some(model) = self.models.get(&mid) else {
                    continue;
                };
                for mesh in model
                    .meshes
                    .iter()
                    .filter(|m| m.alpha_mode != AlphaMode::Blend)
                    .filter(|m| {
                        !water_only || m.variant.as_ref().is_some_and(|v| v.water.is_some())
                    })
                {
                    if draw_variant(pass, mesh, ibuf, first..first + count, false, &mut last) {
                        calls += 1;
                        variant_meshes += 1;
                    }
                }
            }
        }

        // grass
        if do_grass && fx.options.grass {
            let mut any = false;
            for (buf, count, model) in fx.grass.visible_batches() {
                let Some(model) = self.models.get(&model) else {
                    continue;
                };
                if !any {
                    pass.set_pipeline(fx.grass.pipeline());
                    pass.set_bind_group(2, &fx.fxg_bg, &[]);
                    any = true;
                }
                pass.set_vertex_buffer(1, buf.slice(..));
                for mesh in &model.meshes {
                    pass.set_bind_group(1, &mesh.material_bg, &[]);
                    pass.set_vertex_buffer(0, mesh.vb());
                    pass.set_index_buffer(mesh.ib(), mesh.index_format);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..count);
                    calls += 1;
                    grass_instances += count as u64;
                }
            }
        }

        // blended variants, back to front
        if let (true, true, Some(ibuf)) = (do_blend, variants_on, ibuf) {
            let mut last = None;
            for (n, (_, mid, _)) in blended.iter().enumerate() {
                let Some(model) = self.models.get(mid) else {
                    continue;
                };
                let i = blend_start + n as u32;
                for mesh in model
                    .meshes
                    .iter()
                    .filter(|m| m.alpha_mode == AlphaMode::Blend)
                {
                    if draw_variant(pass, mesh, ibuf, i..i + 1, true, &mut last) {
                        calls += 1;
                        variant_meshes += 1;
                    }
                }
            }
        }

        if do_water && fx.options.water {
            calls += fx.water.draw(pass);
        }
        let (lod, distant) = (fx.options.lod_lights, fx.options.distant_lights);
        if do_lights && (lod || distant) && fx.options.night_factor > 0.001 {
            calls += fx.lights.draw(pass, &fx.fxg_bg, lod, distant);
        }
        let (pipeline_sets, bind_group_sets, buffer_sets) = binds.get();
        crate::fx::FxStats {
            draw_calls: calls,
            grass_instances,
            variant_meshes,
            pipeline_sets,
            bind_group_sets,
            buffer_sets,
        }
    }
}
