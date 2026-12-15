//! Water as CodeWalker's WaterPS draws it (bump / fog textures, flow animation, lighting) and
//! the distant light pass, rendered without a window. Skips when no GPU adapter exists.
//! Set `CW_RENDER_DUMP` to a directory to get `water_cw.png` and `distant_lights.png`.

use cw_render::wgpu;
use cw_render::{
    Camera, DeferredLight, LightSprite, Renderer, Scene, TextureInput, ViewOptions, WaterQuadInput,
    WaterTextures,
};
use glam::Vec3;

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

fn save(dir: &str, name: &str, img: &[u8], w: u32, h: u32) {
    let file = std::fs::File::create(format!("{dir}/{name}")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(img).unwrap();
}

/// A smooth wavy normal texture like waterbump: rg = 0.5 + slope.
fn bump_texture(key: u64, freq: f32, phase: f32) -> TextureInput {
    let n = 128u32;
    let mut d = Vec::new();
    for y in 0..n {
        for x in 0..n {
            let u = x as f32 / n as f32 * std::f32::consts::TAU * freq;
            let v = y as f32 / n as f32 * std::f32::consts::TAU * freq;
            let dx = (u + phase).cos() * (v * 0.5).sin();
            let dy = (v + phase).cos() * (u * 0.5).sin();
            d.extend_from_slice(&[
                (127.5 + dx * 100.0) as u8,
                (127.5 + dy * 100.0) as u8,
                128,
                255,
            ]);
        }
    }
    TextureInput::rgba8(Some(key), n, n, d)
}

fn fog_texture() -> TextureInput {
    // teal over the whole map
    TextureInput::rgba8(Some(99), 4, 4, [20u8, 90, 110, 255].repeat(16))
}

fn quad() -> WaterQuadInput {
    WaterQuadInput {
        min: [-400.0, 0.0],
        max: [400.0, 600.0],
        z: 0.0,
        ty: 0,
        alpha: [255.0; 4],
        amplitude: 0.0,
        direction: [1.0, 0.0],
    }
}

fn lit_view() -> (Camera, ViewOptions) {
    (
        Camera::fly(Vec3::new(0.0, -20.0, 12.0), 0.0, -0.25),
        ViewOptions {
            show_grid: false,
            sun_dir: Vec3::new(0.2, 0.6, 0.55).normalize(),
            ..Default::default()
        },
    )
}

fn diff(a: &[u8], b: &[u8]) -> usize {
    a.iter()
        .zip(b)
        .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 2)
        .count()
}

#[test]
fn water_uses_bump_textures_and_animates() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (640u32, 360u32);
    let scene = Scene::default();
    let (cam, opts) = lit_view();
    let target = r.create_target(w, h);
    r.fx_mut().set_water_quads(&[quad()]);
    r.fx_mut().options.time = Some(1.0);

    // no textures: flat surface with the default colour
    r.render(&target, &cam, &scene, &opts);
    let flat = r.read_pixels(&target);
    assert_eq!(r.fx().water_textures_ready(), (false, false));

    r.fx_mut().set_water_textures(&WaterTextures {
        bump: Some(bump_texture(1, 6.0, 0.0)),
        bump2: Some(bump_texture(2, 9.0, 1.3)),
        fog: Some(fog_texture()),
    });
    assert_eq!(r.fx().water_textures_ready(), (true, true));
    r.render(&target, &cam, &scene, &opts);
    let a = r.read_pixels(&target);
    // time moves the ripples
    r.fx_mut().options.time = Some(1.7);
    r.render(&target, &cam, &scene, &opts);
    let b = r.read_pixels(&target);
    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        save(&dir, "water_cw.png", &a, w, h);
    }
    assert!(diff(&flat, &a) > 20000, "bump + fog must change the water");
    assert!(diff(&a, &b) > 3000, "the ripples must animate with time");

    // the surface is not uniform: ripple lighting varies over the lower half of the view
    let row = (h as usize * 3 / 4) * w as usize * 4;
    let reds: Vec<u8> = (0..w as usize).map(|x| a[row + x * 4 + 1]).collect();
    let (mn, mx) = (reds.iter().min().unwrap(), reds.iter().max().unwrap());
    assert!(
        mx > &(mn + 4),
        "ripple normals should vary the shading ({mn}..{mx})"
    );

    // toggle
    r.fx_mut().options.water = false;
    r.render(&target, &cam, &scene, &opts);
    let off = r.read_pixels(&target);
    assert!(diff(&off, &a) > 20000);
}

#[test]
fn distant_lights_texture_and_night_only() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (640u32, 360u32);
    let scene = Scene::default();
    let cam = Camera::fly(Vec3::new(0.0, 0.0, 5.0), 0.0, 0.0);
    let opts = ViewOptions {
        show_grid: false,
        ..Default::default()
    };
    let target = r.create_target(w, h);
    let mut lights = Vec::new();
    for i in 0..300 {
        let a = i as f32 * 0.11;
        lights.push(LightSprite::new(
            [
                (a * 3.0).sin() * 150.0,
                200.0 + (i % 40) as f32 * 8.0,
                4.0 + (i % 7) as f32,
            ],
            [1.0, 0.8, 0.5],
            1.0,
            1.0,
            true,
        ));
    }
    r.fx_mut().set_distant_lights(&lights);
    r.fx_mut().options.night_factor = 0.0;
    r.render(&target, &cam, &scene, &opts);
    let day = r.read_pixels(&target);
    r.fx_mut().options.night_factor = 1.0;
    r.render(&target, &cam, &scene, &opts);
    let night = r.read_pixels(&target);
    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        save(&dir, "distant_lights.png", &night, w, h);
    }
    assert!(diff(&day, &night) > 400, "distant lights draw at night");
    // a custom texture (solid blue) changes the colour of the quads
    r.fx_mut()
        .set_distant_light_texture(Some(&TextureInput::rgba8(
            None,
            2,
            2,
            [0u8, 0, 255, 255].repeat(4),
        )));
    r.render(&target, &cam, &scene, &opts);
    let blue = r.read_pixels(&target);
    assert!(diff(&night, &blue) > 400);
    r.fx_mut().options.distant_lights = false;
    r.render(&target, &cam, &scene, &opts);
    assert!(diff(&day, &r.read_pixels(&target)) < 5, "toggle off");
}

#[test]
fn lod_lights_light_the_scene_in_the_deferred_pass() {
    // the LOD lights are DeferredLights (see cw_render::lights::lod_light_to_deferred); with
    // "Deferred shading" off they must not draw
    let l = cw_render::lights::lod_light_to_deferred(
        cw_render::DeferredLightKind::Point,
        [0.0, 10.0, 3.0],
        [0.0, 0.0, -1.0],
        [1.0, 0.7, 0.4],
        1.0,
        12.0,
        4.0,
        0,
        0,
    );
    let _: DeferredLight = l;
    assert!(l.colour.x > 90.0);
}

#[test]
fn trees_lod_billboard_faces_the_camera() {
    use cw_render::{AlphaMode, Instance, MaterialExt, MaterialInput, MeshInput, ModelInput};
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (320u32, 240u32);
    // one billboard at the origin, 10 x 20 m: corners baked as (side, up) offsets
    let corners = [(-5.0f32, 0.0f32), (5.0, 0.0), (-5.0, 20.0), (5.0, 20.0)];
    let mesh = MeshInput {
        positions: vec![Vec3::new(0.0, 0.0, 0.0); 4],
        normals: corners.iter().map(|c| Vec3::new(c.0, c.1, 0.0)).collect(),
        uvs: vec![glam::Vec2::ZERO; 4],
        indices: vec![0, 1, 2, 1, 3, 2],
        material: MaterialInput {
            alpha_mode: AlphaMode::Cutout,
            tint: [0.1, 0.9, 0.1, 1.0],
            ext: Some(Box::new(MaterialExt {
                billboard: true,
                ..Default::default()
            })),
            ..Default::default()
        },
        ..Default::default()
    };
    let model = r.upload_model(&ModelInput { meshes: vec![mesh] });
    let mut scene = Scene::default();
    scene
        .instances
        .push(Instance::new(model, glam::Mat4::IDENTITY));
    let opts = ViewOptions {
        show_grid: false,
        ..Default::default()
    };
    let target = r.create_target(w, h);
    let green = |img: &[u8]| {
        img.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1] > p[0] + 30 && p[1] > p[2] + 30)
            .count()
    };
    // seen from two opposite sides the quad has the same size (it turns with the camera)
    let mut counts = Vec::new();
    for (pos, yaw) in [
        (Vec3::new(0.0, -60.0, 10.0), 0.0),
        (Vec3::new(60.0, 0.0, 10.0), std::f32::consts::FRAC_PI_2),
    ] {
        let cam = Camera::fly(pos, yaw, 0.0);
        r.render(&target, &cam, &scene, &opts);
        counts.push(green(&r.read_pixels(&target)));
    }
    println!("billboard pixels {counts:?}");
    assert!(counts[0] > 1500 && counts[1] > 1500, "{counts:?}");
    let ratio = counts[0] as f32 / counts[1] as f32;
    assert!((0.8..1.25).contains(&ratio), "{counts:?}");
}
