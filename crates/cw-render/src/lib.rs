//! wgpu renderer for GTA V drawables and world, embeddable in an egui (eframe) panel.
//!
//! Typical use in the app:
//!
//! ```ignore
//! // startup: ask eframe for a device with BC textures / line polygon mode
//! let options = eframe::NativeOptions {
//!     renderer: eframe::Renderer::Wgpu,
//!     wgpu_options: cw_render::wgpu_configuration(),
//!     ..Default::default()
//! };
//! // in the creation callback
//! let mut renderer = cw_render::Renderer::new(cc.wgpu_render_state.as_ref().unwrap());
//! let model = renderer.upload_model(&model_input);
//! // each frame
//! scene.instances.push(cw_render::Instance::new(model, glam::Mat4::IDENTITY));
//! let out = viewport.show(ui, &mut renderer, &scene);
//! if let Some(ray) = out.clicked_ray { let hit = renderer.pick(&scene, &ray); }
//! ```
//!
//! Coordinates are GTA's: right handed, Z up. Depth is reverse-Z (Depth32Float, infinite far plane).

pub mod aabb;
pub mod camera;
pub mod clouds;
pub mod fx;
pub mod gpu_cache;
pub mod grass;
pub mod input;
pub mod lights;
pub mod materials;
pub mod renderer;
pub mod scene;
pub mod shader_src;
pub mod texture;
pub mod trees;
pub mod viewport;
pub mod water;

pub use aabb::{Aabb, Frustum, Ray};
pub use camera::{Camera, CameraMode, ProjectionMode};
pub use clouds::{CloudLayerInput, CloudParams};
pub use eframe;
pub use eframe::{egui, egui_wgpu, wgpu};
pub use fx::{FxOptions, FxStats, WorldFx};
pub use gpu_cache::{GpuMemory, TexCacheStats};
pub use grass::{GrassBatchInput, GrassInstance};
pub use input::{
    AlphaMode, MaterialInput, MeshExtras, MeshInput, ModelInput, TexFormat, TextureInput,
};
pub use lights::LightSprite;
pub use materials::{MaterialExt, MaterialKind, TintSource, VertexColourMode};
pub use renderer::RenderMode;
pub use renderer::deferred::{DeferredLight, DeferredLightKind};
pub use renderer::gpu_timer::RenderTimings;
pub use renderer::lighting::Environment;
pub use renderer::reload::{ReloadReport, shader_source_dir};
pub use renderer::render_modes::{TEXTURE_SAMPLERS, texture_sampler_supported};
pub use renderer::shadows::Cascade as ShadowCascade;
pub use renderer::{
    FrameStats, ModelInfo, PreparedModel, RenderTarget, Renderer, Shading, Uploader, ViewOptions,
    generate_normals, optional_features,
};
pub use scene::{Instance, LineVertex, ModelId, Scene, WidgetOverlay, WidgetVertex};
pub use viewport::{InputSettings, KeyState, MoveKeys, Viewport3d, ViewportOutput};
pub use water::{WaterQuadInput, WaterTextures};

use std::sync::Arc;

/// An eframe wgpu configuration that requests the optional device features this renderer uses
/// (`TEXTURE_COMPRESSION_BC`, `POLYGON_MODE_LINE`) when the adapter has them.
/// Pass it as `NativeOptions::wgpu_options`.
pub fn wgpu_configuration() -> egui_wgpu::WgpuConfiguration {
    let setup = egui_wgpu::WgpuSetupCreateNew {
        device_descriptor: Arc::new(|adapter: &wgpu::Adapter| {
            let base_limits = if adapter.get_info().backend == wgpu::Backend::Gl {
                wgpu::Limits::downlevel_webgl2_defaults()
            } else {
                wgpu::Limits::default()
            };
            wgpu::DeviceDescriptor {
                label: Some("cw-render device"),
                required_features: optional_features() & adapter.features(),
                required_limits: wgpu::Limits {
                    max_texture_dimension_2d: 8192,
                    ..base_limits
                },
                ..Default::default()
            }
        }),
        ..egui_wgpu::WgpuSetupCreateNew::without_display_handle()
    };
    egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

/// The GPU adapter for headless rendering tests, or `None` to skip them.
///
/// Software adapters (WARP, llvmpipe, as on CI machines without a GPU) are skipped: the
/// renderer's output on them differs from real GPUs, so pixel checks would fail. Set
/// `CW_TEST_SOFTWARE_GPU=1` to run the tests on a software adapter anyway.
#[doc(hidden)]
pub fn test_adapter(instance: &wgpu::Instance) -> Option<wgpu::Adapter> {
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .ok()?;
    let software = adapter.get_info().device_type == wgpu::DeviceType::Cpu;
    if software && std::env::var_os("CW_TEST_SOFTWARE_GPU").is_none() {
        eprintln!("software GPU adapter; skipping (set CW_TEST_SOFTWARE_GPU=1 to run)");
        return None;
    }
    Some(adapter)
}
