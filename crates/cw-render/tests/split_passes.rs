//! Big passes (the deferred G-buffer, the forward scene) are recorded in two command buffers on
//! two threads. The draws and their order must stay those of one pass: overlapping coplanar
//! squares (the first drawn wins the depth test), plain, material variant and alpha blended
//! meshes give the same image with and without the split. Skips when no GPU adapter exists.

use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, Environment, Instance, MaterialExt, MaterialInput, MeshInput, ModelInput,
    Renderer, Scene, TextureInput, ViewOptions,
};
use glam::{Mat4, Vec2, Vec3};

fn headless() -> Option<Renderer> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: cw_render::optional_features() & adapter.features(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some(Renderer::from_device(device, queue))
}

/// Horizontal square of half size `size` at height `z` around `c`, normal up.
fn square(c: Vec2, z: f32, size: f32, material: MaterialInput) -> MeshInput {
    let p = |x: f32, y: f32| Vec3::new(c.x + x * size, c.y + y * size, z);
    MeshInput {
        positions: vec![p(-1.0, -1.0), p(1.0, -1.0), p(1.0, 1.0), p(-1.0, 1.0)],
        normals: vec![Vec3::Z; 4],
        uvs: vec![
            Vec2::new(0.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(0.0, 0.0),
        ],
        uvs1: vec![Vec2::ZERO; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        material,
        ..Default::default()
    }
}

fn pixel(rgba: [u8; 4]) -> TextureInput {
    TextureInput::rgba8(None, 1, 1, rgba.to_vec())
}

/// A colour that differs between neighbouring squares.
fn colour(i: usize) -> [f32; 4] {
    let f = |k: usize| ((i * k) % 7) as f32 / 7.0;
    [f(3), f(5), f(11), 1.0]
}

/// A grid of 32 x 32 cells: in each, two coplanar squares of different colours (the one
/// drawn first wins), every third one a material variant (second diffuse layer), and every
/// fifth cell an alpha blended square above.
fn scene(r: &mut Renderer) -> Scene {
    let mut scene = Scene::default();
    let n = 32;
    for y in 0..n {
        for x in 0..n {
            let i = y * n + x;
            let c = Vec2::new(x as f32 - n as f32 / 2.0, y as f32 - n as f32 / 2.0) * 1.0;
            let mut meshes = Vec::new();
            for k in 0..2 {
                let mut m = MaterialInput {
                    alpha_mode: AlphaMode::Opaque,
                    tint: colour(i * 2 + k),
                    ..Default::default()
                };
                if (i + k) % 3 == 0 {
                    m.ext = Some(Box::new(MaterialExt {
                        diffuse2: Some(pixel([40, 200, 90, 128])),
                        ..Default::default()
                    }));
                }
                meshes.push(square(c, 0.0, 0.5, m));
            }
            let id = r.upload_model(&ModelInput { meshes });
            scene.instances.push(Instance::new(id, Mat4::IDENTITY));
            if i % 5 == 0 {
                let glass = MaterialInput {
                    alpha_mode: AlphaMode::Blend,
                    tint: [0.9, 0.3, 0.2, 0.5],
                    ..Default::default()
                };
                let id = r.upload_model(&ModelInput {
                    meshes: vec![square(c, 0.4, 0.35, glass)],
                });
                scene.instances.push(Instance::new(id, Mat4::IDENTITY));
            }
        }
    }
    scene
}

fn env(deferred: bool) -> Environment {
    let light_dir = Vec3::new(0.2, -0.3, 0.93).normalize();
    Environment {
        lighting: true,
        skydome: false,
        light_dir,
        sun_dir: light_dir,
        hdr: false,
        shadows: true,
        deferred,
        ..Default::default()
    }
}

#[test]
fn split_passes_draw_the_same_image() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let scene = scene(&mut r);
    let cam = Camera::fly(Vec3::new(0.0, -26.0, 22.0), 0.0, -0.75);
    let opts = ViewOptions {
        show_grid: false,
        ..Default::default()
    };
    let target = r.create_target(480, 320);
    for deferred in [false, true] {
        let mut images = Vec::new();
        for split in [false, true] {
            r.set_split_passes(split);
            r.set_environment(Some(env(deferred)));
            let scope = r.device().push_error_scope(wgpu::ErrorFilter::Validation);
            r.render(&target, &cam, &scene, &opts);
            let px = r.read_pixels(&target);
            let err = pollster::block_on(scope.pop());
            assert!(err.is_none(), "validation error: {err:?}");
            let laps: Vec<_> = r.timings.cpu.iter().map(|l| l.0).collect();
            let part = if deferred {
                "  gbuffer 2: record"
            } else {
                "  scene 1: record"
            };
            assert_eq!(
                laps.contains(&part),
                split,
                "deferred {deferred}: split {split}: {laps:?}"
            );
            images.push(px);
        }
        let differ = images[0]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(images[1].as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(differ, 0, "deferred {deferred}: pixels differ");
        // not an empty image
        let distinct: std::collections::HashSet<_> = images[0].as_chunks::<4>().0.iter().collect();
        assert!(
            distinct.len() > 20,
            "deferred {deferred}: {}",
            distinct.len()
        );
    }
}
