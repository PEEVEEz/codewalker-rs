//! GPU skinning: a quad strip bent by a bone, checked on the rendered pixels. Skips when no GPU
//! adapter exists.

use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, Instance, MaterialInput, MeshInput, ModelInput, Renderer, Scene, Shading,
    ViewOptions,
};
use glam::{Mat4, Vec3};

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

/// 2 wide, 4 tall quad strip in three rows: bottom bound to bone 0, top to bone 1, middle blended.
fn skinned_strip() -> MeshInput {
    let mut positions = Vec::new();
    let mut weights = Vec::new();
    for (z, w, idx) in [
        (-2.0, [1.0, 0.0, 0.0, 0.0], [0u8, 1, 0, 0]),
        (0.0, [0.5, 0.5, 0.0, 0.0], [0, 1, 0, 0]),
        (2.0, [0.0, 1.0, 0.0, 0.0], [0, 1, 0, 0]),
    ] {
        for x in [-1.0, 1.0] {
            positions.push(Vec3::new(x, 0.0, z));
            weights.push((w, idx));
        }
    }
    let tris: Vec<u32> = vec![0, 1, 3, 0, 3, 2, 2, 3, 5, 2, 5, 4];
    MeshInput {
        positions,
        indices: tris,
        material: MaterialInput {
            alpha_mode: AlphaMode::Opaque,
            tint: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
        blend_weights: weights.iter().map(|w| w.0).collect(),
        blend_indices: weights.iter().map(|w| w.1).collect(),
        ..Default::default()
    }
}

/// Bounding box (x0, y0, x1, y1) of the red pixels.
fn red_bounds(img: &[u8], w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let mut b: Option<(u32, u32, u32, u32)> = None;
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if img[i] > 150 && img[i + 1] < 70 && img[i + 2] < 70 {
                b = Some(match b {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    b
}

#[test]
fn bone_bends_the_strip_on_the_gpu() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (320u32, 240u32);
    let model = r.upload_model(&ModelInput {
        meshes: vec![skinned_strip()],
    });
    assert!(r.is_skinned_model(model));
    let mut scene = Scene::default();
    scene.instances.push(Instance::new(model, Mat4::IDENTITY));
    let cam = Camera::fly(Vec3::new(2.0, -14.0, 0.0), 0.0, 0.0);
    let opts = ViewOptions {
        show_grid: false,
        show_sky: false,
        shading: Shading::Unlit,
        clear_color: [0.0, 0.0, 0.0],
        ..Default::default()
    };
    let target = r.create_target(w, h);

    // identity palette: nothing moves
    let aabb = r
        .set_skin_pose(model, &[Mat4::IDENTITY, Mat4::IDENTITY])
        .expect("skinned");
    assert!((aabb.max.x - 1.0).abs() < 1e-4 && (aabb.max.z - 2.0).abs() < 1e-4);
    r.render(&target, &cam, &scene, &opts);
    let rest = red_bounds(&r.read_pixels(&target), w, h).expect("quad visible at rest");

    // bone 1 moves 4 units right: the top row moves by 4, the middle row by 2
    let bent = [
        Mat4::IDENTITY,
        Mat4::from_translation(Vec3::new(4.0, 0.0, 0.0)),
    ];
    let aabb = r.set_skin_pose(model, &bent).expect("skinned");
    assert!(
        (aabb.max.x - 5.0).abs() < 1e-4,
        "bounds follow the pose: {aabb:?}"
    );
    assert!(
        (aabb.min.x + 1.0).abs() < 1e-4,
        "bottom row stays: {aabb:?}"
    );
    r.render(&target, &cam, &scene, &opts);
    let img = r.read_pixels(&target);
    let posed = red_bounds(&img, w, h).expect("quad visible when bent");

    assert!(
        posed.2 > rest.2 + 20,
        "right edge moved right: {rest:?} -> {posed:?}"
    );
    assert!(
        posed.0 <= rest.0 + 2,
        "left edge (bottom row) stays: {rest:?} -> {posed:?}"
    );
    // the top rows are on the right, the bottom rows on the left: sample a row near the top and
    // one near the bottom of the red area
    let row_extent = |y: u32| {
        let xs: Vec<u32> = (0..w)
            .filter(|&x| {
                let i = ((y * w + x) * 4) as usize;
                img[i] > 150 && img[i + 1] < 70
            })
            .collect();
        (xs.first().copied(), xs.last().copied())
    };
    let top = row_extent(posed.1 + 3);
    let bottom = row_extent(posed.3 - 3);
    assert!(
        top.0.unwrap() > bottom.1.unwrap(),
        "top row is right of the bottom row: top {top:?} bottom {bottom:?}"
    );

    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        let file = std::fs::File::create(format!("{dir}/skinned.png")).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&img).unwrap();
    }
}

#[test]
fn unskinned_models_are_not_skinned() {
    let Some(mut r) = headless() else {
        return;
    };
    let mut m = skinned_strip();
    m.blend_weights.clear();
    let id = r.upload_model(&ModelInput { meshes: vec![m] });
    assert!(!r.is_skinned_model(id));
    assert!(r.set_skin_pose(id, &[Mat4::IDENTITY]).is_none());
}
