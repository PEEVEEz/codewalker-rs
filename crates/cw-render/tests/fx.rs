//! Renders water, instanced grass, terrain blending, tint palettes and light sprites without a
//! window. Set `CW_RENDER_DUMP` to a directory to get `fx_day.png` / `fx_night.png`. Skips when no
//! GPU adapter exists.

use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, GrassBatchInput, GrassInstance, Instance, LightSprite, MaterialExt,
    MaterialInput, MaterialKind, MeshInput, ModelInput, Renderer, Scene, TextureInput, TintSource,
    VertexColourMode, ViewOptions, WaterQuadInput,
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

fn tex(key: u64, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> TextureInput {
    let mut d = Vec::new();
    for y in 0..h {
        for x in 0..w {
            d.extend_from_slice(&f(x, y));
        }
    }
    TextureInput::rgba8(Some(key), w, h, d)
}

fn rnd(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    (*seed >> 8) as f32 / 16777216.0
}

fn save(r: &mut Renderer, dir: &str, name: &str, img: &[u8], w: u32, h: u32) {
    let _ = r;
    let file = std::fs::File::create(format!("{dir}/{name}")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(img).unwrap();
}

#[test]
fn renders_world_effects() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (960u32, 540u32);

    // ---- terrain: four layers blended by a lookup texture
    let layer = |key: u64, c: [u8; 3]| {
        tex(key, 16, 16, move |x, y| {
            let n = if (x / 2 + y / 2) % 2 == 0 { 0 } else { 18 };
            [
                c[0].saturating_add(n),
                c[1].saturating_add(n),
                c[2].saturating_add(n),
                255,
            ]
        })
    };
    let mut ext = MaterialExt {
        kind: MaterialKind::Terrain,
        vertex_colour: VertexColourMode::Ignore,
        ..Default::default()
    };
    ext.layers = [
        Some(layer(101, [70, 110, 40])),
        Some(layer(102, [150, 130, 90])),
        Some(layer(103, [110, 110, 105])),
        Some(layer(104, [60, 80, 35])),
    ];
    ext.lookup = Some(tex(105, 32, 32, |x, y| {
        [0, (x * 8).min(255) as u8, ((y * 8).min(255)) as u8, 255]
    }));
    let s = 120.0;
    let ground = MeshInput {
        positions: vec![
            Vec3::new(-s, -s, 0.0),
            Vec3::new(s, -s, 0.0),
            Vec3::new(s, s, 0.0),
            Vec3::new(-s, s, 0.0),
        ],
        normals: vec![Vec3::Z; 4],
        uvs: vec![
            Vec2::ZERO,
            Vec2::new(40.0, 0.0),
            Vec2::new(40.0, 40.0),
            Vec2::new(0.0, 40.0),
        ],
        uvs1: vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
        indices: vec![0, 1, 2, 0, 2, 3],
        material: MaterialInput {
            ext: Some(Box::new(ext)),
            ..Default::default()
        },
        ..Default::default()
    };
    let ground = r.upload_model(&ModelInput {
        meshes: vec![ground],
    });

    // ---- grass blade: two crossed quads with an alpha cut-out blade texture
    let blade_tex = tex(200, 32, 64, |x, y| {
        let t = y as f32 / 63.0; // 0 top .. 1 bottom
        let half = 14.0 * (0.12 + 0.88 * t);
        let inside = ((x as f32) - 15.5).abs() < half;
        if inside {
            [
                (40.0 + 50.0 * (1.0 - t)) as u8,
                (110.0 + 90.0 * (1.0 - t)) as u8,
                30,
                255,
            ]
        } else {
            [0, 0, 0, 0]
        }
    });
    let blade = |yaw: f32| {
        let (c, s) = (yaw.cos(), yaw.sin());
        let p = |x: f32, z: f32| Vec3::new(x * c, x * s, z);
        (
            vec![p(-0.12, 0.0), p(0.12, 0.0), p(0.04, 1.0), p(-0.04, 1.0)],
            vec![
                Vec2::new(0.0, 1.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(0.0, 0.0),
            ],
        )
    };
    let (mut pos, mut uvs, mut idx) = (Vec::new(), Vec::new(), Vec::new());
    for (i, yaw) in [
        0.0f32,
        std::f32::consts::FRAC_PI_3,
        2.0 * std::f32::consts::FRAC_PI_3,
    ]
    .iter()
    .enumerate()
    {
        let (p, u) = blade(*yaw);
        let b = (i * 4) as u32;
        pos.extend(p);
        uvs.extend(u);
        idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    let grass_model = r.upload_grass_model(&ModelInput {
        meshes: vec![MeshInput {
            normals: vec![Vec3::Z; pos.len()],
            positions: pos,
            uvs,
            indices: idx,
            material: MaterialInput {
                diffuse: Some(blade_tex),
                alpha_mode: AlphaMode::Cutout,
                ..Default::default()
            },
            ..Default::default()
        }],
    });
    let mut seed = 7u32;
    let mut inst = Vec::new();
    for _ in 0..60000 {
        let x = -20.0 + rnd(&mut seed) * 60.0;
        let y = 4.0 + rnd(&mut seed) * 50.0;
        inst.push(GrassInstance {
            position: [x, y, 0.0],
            scale: 0.6 + rnd(&mut seed) * 0.8,
            colour: [
                (200.0 + rnd(&mut seed) * 55.0) as u8,
                (200.0 + rnd(&mut seed) * 55.0) as u8,
                (170.0 + rnd(&mut seed) * 60.0) as u8,
                (180.0 + rnd(&mut seed) * 75.0) as u8,
            ],
            normal: GrassInstance::pack_normal([0.0, 0.0, 1.0]),
            fade: [40.0, 70.0],
        });
    }

    // ---- tinted tree-like billboards (palette rows = entity tint index)
    let palette = tex(300, 4, 4, |x, y| {
        let c = [[40, 120, 40], [170, 160, 40], [190, 70, 40], [60, 60, 160]][y as usize];
        let k = 0.6 + 0.4 * (x as f32 / 3.0);
        [
            (c[0] as f32 * k) as u8,
            (c[1] as f32 * k) as u8,
            (c[2] as f32 * k) as u8,
            255,
        ]
    });
    let tint_ext = MaterialExt {
        kind: MaterialKind::Tree,
        tint_palette: Some(palette),
        tint_source: TintSource::VertexColour,
        vertex_colour: VertexColourMode::AmbientOcclusion,
        ..Default::default()
    };
    let tree_tex = tex(301, 8, 8, |_, _| [255, 255, 255, 255]);
    let tree = r.upload_model(&ModelInput {
        meshes: vec![MeshInput {
            positions: vec![
                Vec3::new(-1.5, 0.0, 0.0),
                Vec3::new(1.5, 0.0, 0.0),
                Vec3::new(1.5, 0.0, 4.0),
                Vec3::new(-1.5, 0.0, 4.0),
            ],
            uvs: vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
            colours: vec![[255, 255, 200, 255]; 4], // blue channel 200 -> palette column
            indices: vec![0, 1, 2, 0, 2, 3],
            material: MaterialInput {
                diffuse: Some(tree_tex),
                ext: Some(Box::new(tint_ext)),
                ..Default::default()
            },
            ..Default::default()
        }],
    });

    // ---- water
    r.fx_mut().set_water_quads(&[
        WaterQuadInput {
            min: [-25.0, 8.0],
            max: [10.0, 30.0],
            z: 0.15,
            ty: 0,
            alpha: [26.0; 4],
            amplitude: 0.1,
            direction: [0.8, 0.6],
        },
        WaterQuadInput {
            min: [10.0, 8.0],
            max: [200.0, 300.0],
            z: 0.15,
            ty: 0,
            alpha: [26.0; 4],
            amplitude: 0.3,
            direction: [-0.6, 0.8],
        },
    ]);
    r.fx_mut().upload_grass_batch(
        1,
        &GrassBatchInput {
            model: grass_model,
            instances: inst,
        },
    );
    r.fx_mut().set_visible_grass(&[1]);
    assert!(r.fx().has_grass_batch(1));

    let mut scene = Scene::default();
    scene.instances.push(Instance::new(ground, Mat4::IDENTITY));
    for (i, row) in [0u32, 1, 2, 3].iter().enumerate() {
        let mut t = Instance::new(
            tree,
            Mat4::from_translation(Vec3::new(-14.0 + i as f32 * 4.0, 3.0, 0.0)),
        );
        t.tint_index = *row;
        scene.instances.push(t);
    }
    let cam = Camera::fly(Vec3::new(-6.0, -12.0, 3.5), 0.45, -0.10);
    let opts = ViewOptions {
        show_grid: false,
        sun_dir: Vec3::new(0.3, -0.4, 0.8).normalize(),
        ..Default::default()
    };
    r.fx_mut().options.time = Some(2.0);
    let target = r.create_target(w, h);
    r.render(&target, &cam, &scene, &opts);
    let img = r.read_pixels(&target);
    println!(
        "fx stats: {:?} frame draw calls {}",
        r.fx().stats,
        r.stats.draw_calls
    );
    assert!(r.fx().stats.grass_instances >= 60000);
    assert!(
        r.fx().stats.variant_meshes >= 2,
        "terrain + batched tinted trees: {:?}",
        r.fx().stats
    );
    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        save(&mut r, &dir, "fx_day.png", &img, w, h);
    }

    // ---- night: lights
    let mut lights = Vec::new();
    for i in 0..400 {
        let a = i as f32 * 0.37;
        lights.push(LightSprite::new(
            [
                20.0 + (a.cos()) * 30.0 + i as f32 * 0.1,
                60.0 + a.sin() * 8.0 + i as f32 * 0.4,
                6.0 + (i % 5) as f32,
            ],
            [1.0, 0.75 + 0.2 * (i % 3) as f32 / 3.0, 0.4],
            1.0,
            0.7,
            i % 2 == 0,
        ));
    }
    r.fx_mut().set_lod_lights(&lights);
    r.fx_mut().set_distant_lights(&lights[..100]);
    r.fx_mut().options.night_factor = 0.9;
    r.render(&target, &cam, &scene, &opts);
    let night = r.read_pixels(&target);
    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        save(&mut r, &dir, "fx_night.png", &night, w, h);
    }
    let bright = night
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 200 && p[1] > 150)
        .count();
    let bright_day = img
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 200 && p[1] > 150 && p[2] < 160)
        .count();
    assert!(
        bright > bright_day + 50,
        "light sprites should add bright warm pixels ({bright} vs {bright_day})"
    );

    // toggles
    r.fx_mut().options.water = false;
    r.fx_mut().options.grass = false;
    r.render(&target, &cam, &scene, &opts);
    assert_eq!(r.fx().stats.grass_instances, 0);
}
