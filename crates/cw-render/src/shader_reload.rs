//! "Reload shaders": rebuild the pipelines from the WGSL sources.
//!
//! CodeWalker's `Renderer.ReloadShaders` recompiles the HLSL files. Here the WGSL files are read
//! from the crate source directory (`crates/cw-render/src/shaders`, baked in at compile time)
//! when it exists on this machine, and the copies embedded in the binary are used otherwise. The
//! new modules are checked through a validation error scope first; if anything fails to compile
//! the old pipelines stay in use and the error is reported.
//!
//! Reloaded: the mesh, debug line / triangle, sky and grid pipelines, the material variants
//! (`materials.wgsl`), the render mode pipelines, and the effect pipelines that are built inside
//! their own modules: water (quads and drawable water meshes), grass, LOD / distant lights,
//! clouds, cascaded shadows, post processing, deferred shading (G-buffer, directional light and
//! light passes), the environment sky dome and GPU
//! skinning. Those modules read their sources through [`crate::shader_src`], which this reload
//! points at the source directory; each builds a fresh instance and the renderer takes its
//! shader modules / pipelines when everything compiled.
//!
//! This file is compiled as a child module of `renderer` (`#[path]`).

use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use super::*;

const RENDER_MODES: &str = include_str!("shaders/render_modes.wgsl");

/// The outcome of [`Renderer::reload_shaders`].
#[derive(Clone, Debug, Default)]
pub struct ReloadReport {
    /// The WGSL files were read from this directory (otherwise the embedded copies were used).
    pub source_dir: Option<PathBuf>,
    /// What was rebuilt.
    pub reloaded: Vec<&'static str>,
    /// Compile / validation error; the previous shaders are still in use then.
    pub error: Option<String>,
}

impl ReloadReport {
    /// One line for a status message or toast.
    pub fn summary(&self) -> String {
        let src = match &self.source_dir {
            Some(d) => format!("from {}", d.display()),
            None => "from the embedded copies".to_string(),
        };
        match &self.error {
            Some(e) => format!("shader reload failed ({src}): {e}"),
            None => format!("reloaded shaders {src}: {}", self.reloaded.join(", ")),
        }
    }
}

/// The crate's shader directory if it exists on this machine.
pub fn shader_source_dir() -> Option<PathBuf> {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("shaders");
    d.is_dir().then_some(d)
}

/// Wait for a wgpu future without an executor (error scopes resolve right after a poll).
fn block_on<F: Future>(device: &wgpu::Device, f: F) -> Option<F::Output> {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..2000 {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return Some(v);
        }
        let _ = device.poll(wgpu::PollType::Poll);
        std::thread::yield_now();
    }
    None
}

impl Renderer {
    /// Rebuild the pipelines from the WGSL sources (see the module documentation). Returns what
    /// was done; on a compile error nothing changes.
    pub fn reload_shaders(&mut self) -> ReloadReport {
        let dir = shader_source_dir();
        let mut report = ReloadReport {
            source_dir: dir.clone(),
            ..Default::default()
        };
        // every module below reads its WGSL through `shader_src` while this guard lives
        let _src = crate::shader_src::use_dir(dir);
        let get = crate::shader_src::get;
        let common = get("common.wgsl", COMMON);
        let module = |device: &wgpu::Device, label: &str, body: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Owned(format!("{common}\n{body}"))),
            })
        };
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mesh = module(&self.device, "cw mesh", &get("mesh.wgsl", MESH));
        let lines = module(&self.device, "cw lines", &get("lines.wgsl", LINES));
        let sky = module(&self.device, "cw sky", &get("sky.wgsl", SKY));
        let modes = module(
            &self.device,
            "cw render modes",
            &get("render_modes.wgsl", RENDER_MODES),
        );
        // the effect modules build fresh instances from the current sources
        let globals_layout =
            self.device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("cw globals layout"),
                    entries: &shadows::globals_layout_entries(),
                });
        let mut fx_new = fx_glue::new_fx(
            &self.device,
            &self.queue,
            &globals_layout,
            &self.material_layout,
        );
        let mut shadows_new = shadows::ShadowState::new(&self.device, &self.material_layout);
        let mut post_new = post::PostGpu::new(&self.device);
        let mut widget_new = super::widget_overlay::WidgetGpu::new(&self.device);
        let mut deferred_new = deferred::DeferredGpu::new(&self.device, &globals_layout);
        let mut skin_new = self
            .skin_pipe
            .is_some()
            .then(|| skinning::make_pipe(&self.device));
        let sky_dome_new = self.env_rebuild_sky_pipeline();
        // swap the modules in and rebuild the default pipelines inside the scope so that
        // pipeline creation errors (entry points, bindings) are caught too
        let old_mesh = std::mem::replace(&mut self.mesh_shader, mesh);
        let old_lines = std::mem::replace(&mut self.lines_shader, lines);
        let old_modes = std::mem::replace(&mut self.rm.shader, modes);
        let old_mesh_pipes = std::mem::take(&mut self.mesh_pipelines);
        let old_debug_pipes = std::mem::take(&mut self.debug_pipelines);
        // water, grass, lights, clouds and the material variants (`fx_new` now holds the old ones)
        self.fx.swap_shaders(&mut fx_new);
        self.rm.clear_pipelines();
        for (blend, gbuffer) in [(false, false), (true, false), (false, true), (true, true)] {
            self.mesh_pipeline(MeshKey {
                blend,
                cull: false,
                polygon_line: false,
                line_list: false,
                gbuffer,
            });
        }
        self.debug_pipeline(DebugKind::Lines);
        self.debug_pipeline(DebugKind::OverlayLines);
        self.debug_pipeline(DebugKind::Triangles);
        self.fx_validate_pipelines();
        self.rm_validate_pipelines();
        let sky_pipeline = self.fullscreen_pipeline(&sky, "fs_sky", "cw sky", false);
        let grid_pipeline = self.fullscreen_pipeline(&sky, "fs_grid", "cw grid", true);
        let err = block_on(&self.device, scope.pop()).flatten();
        match err {
            None => {
                self.sky_pipeline = sky_pipeline;
                self.grid_pipeline = grid_pipeline;
                self.shadows.swap_shaders(&mut shadows_new);
                self.post.swap_shaders(&mut post_new);
                self.widget.swap_shaders(&mut widget_new);
                self.deferred.swap_shaders(&mut deferred_new);
                if let (Some(old), Some(new)) = (self.skin_pipe.as_mut(), skin_new.as_mut()) {
                    old.swap_shaders(new);
                }
                if let Some(p) = sky_dome_new {
                    self.env_install_sky_pipeline(p);
                }
                report.reloaded = vec![
                    "mesh",
                    "debug lines",
                    "sky",
                    "grid",
                    "material variants",
                    "render modes",
                    "water",
                    "grass",
                    "lights",
                    "clouds",
                    "shadows",
                    "post processing",
                    "widget",
                    "deferred shading",
                    "environment sky",
                    "skinning",
                ];
            }
            Some(e) => {
                self.mesh_shader = old_mesh;
                self.lines_shader = old_lines;
                self.rm.shader = old_modes;
                self.mesh_pipelines = old_mesh_pipes;
                self.debug_pipelines = old_debug_pipes;
                // give the old modules back (this also forgets the pipelines built from the new ones)
                self.fx.swap_shaders(&mut fx_new);
                self.rm.clear_pipelines();
                report.error = Some(e.to_string());
            }
        }
        report
    }

    /// The sky (`blend` false) or grid (`blend` true) full screen pipeline.
    fn fullscreen_pipeline(
        &self,
        module: &wgpu::ShaderModule,
        entry: &str,
        label: &str,
        grid: bool,
    ) -> wgpu::RenderPipeline {
        let (depth, blend) = if grid {
            (
                depth_state(false, wgpu::CompareFunction::Greater),
                Some(ALPHA_BLEND),
            )
        } else {
            (depth_state(false, wgpu::CompareFunction::Always), None)
        };
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.lines_layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(depth),
                multisample: multisample(),
                fragment: Some(wgpu::FragmentState {
                    module,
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
    }
}
