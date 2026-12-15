//! Renders a scene without a window and checks the pixels. Skips when no GPU adapter exists.

use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, Instance, MaterialInput, MeshInput, ModelInput, Renderer, Scene,
    TextureInput, ViewOptions,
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

fn quad(z: f32, size: f32, alpha_mode: AlphaMode, tint: [f32; 4]) -> MeshInput {
    MeshInput {
        positions: vec![
            Vec3::new(-size, 0.0, z - size),
            Vec3::new(size, 0.0, z - size),
            Vec3::new(size, 0.0, z + size),
            Vec3::new(-size, 0.0, z + size),
        ],
        uvs: vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
        indices: vec![0, 1, 2, 0, 2, 3],
        material: MaterialInput {
            alpha_mode,
            tint,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

#[test]
fn renders_sky_model_lines_and_picks() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (320u32, 240u32);
    let model = r.upload_model(&ModelInput {
        meshes: vec![quad(0.0, 2.0, AlphaMode::Opaque, [1.0, 0.1, 0.1, 1.0])],
    });
    let glass = r.upload_model(&ModelInput {
        meshes: vec![quad(0.0, 1.0, AlphaMode::Blend, [0.0, 0.0, 1.0, 0.5])],
    });
    let mut scene = Scene::default();
    scene.instances.push(Instance::new(model, Mat4::IDENTITY));
    // glass in front of the opaque quad
    scene.instances.push(Instance::new(
        glass,
        Mat4::from_translation(Vec3::new(0.0, -1.0, 0.0)),
    ));
    scene.add_line(
        Vec3::new(-8.0, 0.0, 4.0),
        Vec3::new(8.0, 0.0, 4.0),
        [0, 255, 0, 255],
    );

    let cam = Camera::fly(Vec3::new(0.0, -10.0, 0.0), 0.0, 0.0);
    let opts = ViewOptions {
        show_grid: false,
        ..Default::default()
    };
    let target = r.create_target(w, h);
    r.render(&target, &cam, &scene, &opts);
    let img = r.read_pixels(&target);
    assert_eq!(img.len(), (w * h * 4) as usize);

    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        let file = std::fs::File::create(format!("{dir}/headless.png")).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&img).unwrap();
    }

    // everything is opaque
    assert!(img.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    // centre of the red quad (not covered by glass? glass is 2x2 in the middle, so check outside it)
    let red = px(&img, w, w / 2 + 25, h / 2);
    assert!(
        red[0] > 150 && red[0] > red[1] * 2 && red[0] > red[2] * 2,
        "red quad pixel: {red:?}"
    );
    // centre is red mixed with blue glass
    let mixed = px(&img, w, w / 2, h / 2);
    assert!(
        mixed[2] > red[2] + 30,
        "glass should add blue: {mixed:?} vs {red:?}"
    );
    // sky differs between top and bottom rows
    let top = px(&img, w, 2, 2);
    let bottom = px(&img, w, 2, h - 3);
    assert_ne!(top, bottom);
    assert!(top[2] > top[0], "sky should be bluish: {top:?}");
    // the green overlay line is somewhere on screen
    assert!(
        img.as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[1] > 200 && p[0] < 80 && p[2] < 80)
    );
    assert!(r.stats.instances_drawn == 2 && r.stats.draw_calls >= 2);

    // picking
    let ray = cam.screen_ray(
        Vec2::new(w as f32 / 2.0, h as f32 / 2.0),
        Vec2::new(w as f32, h as f32),
    );
    let (i, t) = r.pick(&scene, &ray).unwrap();
    assert_eq!(i, 1, "glass quad is in front");
    assert!((t - 9.0).abs() < 0.1, "t = {t}");
    let miss = cam.screen_ray(Vec2::new(5.0, 5.0), Vec2::new(w as f32, h as f32));
    assert!(r.pick(&scene, &miss).is_none());
}

#[test]
fn wireframe_grid_and_textures_do_not_crash() {
    let Some(mut r) = headless() else { return };
    let tex = TextureInput::rgba8(Some(7), 4, 4, vec![200; 64]);
    let mut m = quad(0.0, 1.0, AlphaMode::Cutout, [1.0; 4]);
    m.material.diffuse = Some(tex);
    let model = r.upload_model(&ModelInput { meshes: vec![m] });
    assert!(r.has_texture(7));
    let mut scene = Scene::default();
    let mut inst = Instance::new(model, Mat4::IDENTITY);
    inst.selected = true;
    scene.instances.push(inst);
    scene.add_triangle(Vec3::ZERO, Vec3::X, Vec3::Z, [255, 0, 0, 128]);
    let cam = Camera::orbit(Vec3::ZERO, 5.0);
    let target = r.create_target(64, 64);
    for wireframe in [false, true] {
        let opts = ViewOptions {
            wireframe,
            ..Default::default()
        };
        r.render(&target, &cam, &scene, &opts);
    }
    let img = r.read_pixels(&target);
    assert_eq!(img.len(), 64 * 64 * 4);
    // a larger view with the grid, for visual inspection (CW_RENDER_DUMP=dir)
    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        let mut cam = Camera::fly(Vec3::new(6.0, -14.0, 5.0), 0.4, -0.3);
        cam.near = 0.1;
        let t = r.create_target(480, 320);
        let mut s = scene.clone();
        s.add_line(Vec3::ZERO, Vec3::new(0.0, 0.0, 3.0), [255, 255, 0, 255]);
        r.render(&t, &cam, &s, &ViewOptions::default());
        let px = r.read_pixels(&t);
        let file = std::fs::File::create(format!("{dir}/grid.png")).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 480, 320);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&px).unwrap();
    }
    r.remove_model(model);
    assert!(!r.has_model(model));
}
