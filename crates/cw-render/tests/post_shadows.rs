//! Headless checks of the cascaded shadow maps, HDR tone mapping, bloom and deferred lights.
//! Skips when no GPU adapter exists. Set `CW_TEST_PNG_DIR` to also save the images.

use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, DeferredLight, Environment, Instance, MaterialInput, MeshInput, ModelInput,
    Renderer, Scene, ViewOptions,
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

fn mesh(positions: Vec<Vec3>, normals: Vec<Vec3>, indices: Vec<u32>, tint: [f32; 4]) -> MeshInput {
    let n = positions.len();
    MeshInput {
        positions,
        normals,
        uvs: vec![Vec2::ZERO; n],
        indices,
        material: MaterialInput {
            alpha_mode: AlphaMode::Opaque,
            tint,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Horizontal square at z = 0, normal up.
fn ground(size: f32, tint: [f32; 4]) -> MeshInput {
    mesh(
        vec![
            Vec3::new(-size, -size, 0.0),
            Vec3::new(size, -size, 0.0),
            Vec3::new(size, size, 0.0),
            Vec3::new(-size, size, 0.0),
        ],
        vec![Vec3::Z; 4],
        vec![0, 1, 2, 0, 2, 3],
        tint,
    )
}

/// Axis aligned cube with flat faces.
fn cube(half: f32, tint: [f32; 4]) -> MeshInput {
    let mut p = Vec::new();
    let mut n = Vec::new();
    let mut idx = Vec::new();
    for axis in 0..3 {
        for sign in [-1.0f32, 1.0] {
            let mut normal = Vec3::ZERO;
            normal[axis] = sign;
            let u = Vec3::new(normal.y.abs() + normal.z.abs(), normal.x.abs(), 0.0)
                .normalize()
                .cross(normal)
                .normalize();
            let v = normal.cross(u);
            let base = p.len() as u32;
            for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                p.push((normal + u * a + v * b) * half);
                n.push(normal);
            }
            idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    mesh(p, n, idx, tint)
}

fn env(light_dir: Vec3, light: f32) -> Environment {
    Environment {
        lighting: true,
        skydome: false,
        light_dir,
        sun_dir: light_dir,
        light_colour: Vec3::splat(light),
        light_amb_colour: Vec3::splat(0.0),
        natural_up: Vec3::splat(0.25),
        natural_down: Vec3::splat(0.15),
        hdr: false,
        shadows: false,
        deferred: false,
        ..Default::default()
    }
}

fn luma(img: &[u8], w: u32, p: Vec2) -> f32 {
    let (x, y) = (p.x as u32, p.y as u32);
    let mut s = 0.0;
    // 3x3 average
    for dy in 0..3 {
        for dx in 0..3 {
            let i = (((y + dy - 1) * w + (x + dx - 1)) * 4) as usize;
            s += 0.299 * img[i] as f32 + 0.587 * img[i + 1] as f32 + 0.114 * img[i + 2] as f32;
        }
    }
    s / 9.0
}

fn save(name: &str, img: &[u8], w: u32, h: u32) {
    let Ok(dir) = std::env::var("CW_TEST_PNG_DIR") else {
        return;
    };
    let path = std::path::Path::new(&dir).join(name);
    let Ok(file) = std::fs::File::create(&path) else {
        return;
    };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut wr) = enc.write_header() {
        let _ = wr.write_image_data(img);
    }
}

struct Setup {
    r: Renderer,
    scene: Scene,
    cam: Camera,
    opts: ViewOptions,
    w: u32,
    h: u32,
}

fn setup() -> Option<Setup> {
    let mut r = headless()?;
    let g = r.upload_model(&ModelInput {
        meshes: vec![ground(30.0, [0.8, 0.8, 0.8, 1.0])],
    });
    let c = r.upload_model(&ModelInput {
        meshes: vec![cube(1.0, [0.9, 0.3, 0.2, 1.0])],
    });
    let mut scene = Scene::default();
    scene.instances.push(Instance::new(g, Mat4::IDENTITY));
    scene.instances.push(Instance::new(
        c,
        Mat4::from_translation(Vec3::new(0.0, 0.0, 3.0)),
    ));
    let cam = Camera::fly(Vec3::new(0.0, -15.0, 13.0), 0.0, -0.75);
    let opts = ViewOptions {
        show_grid: false,
        ..Default::default()
    };
    Some(Setup {
        r,
        scene,
        cam,
        opts,
        w: 480,
        h: 320,
    })
}

impl Setup {
    fn render(&mut self, env: Environment) -> Vec<u8> {
        let target = self.r.create_target(self.w, self.h);
        self.r.set_environment(Some(env));
        self.r.render(&target, &self.cam, &self.scene, &self.opts);
        self.r.read_pixels(&target)
    }

    fn screen(&self, p: Vec3) -> Vec2 {
        self.cam
            .world_to_screen(p, Vec2::new(self.w as f32, self.h as f32))
            .expect("point on screen")
    }
}

#[test]
fn cascaded_shadows_darken_the_ground_under_a_box() {
    let Some(mut s) = setup() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let light = Vec3::new(0.35, -0.25, 0.9).normalize();
    // where the cube's centre projects onto the ground along the light
    let c = Vec3::new(0.0, 0.0, 3.0);
    let shadow_pt = c - light * (c.z / light.z);
    let lit_pt = Vec3::new(-6.0, 5.0, 0.0);

    let off = s.render(env(light, 1.0));
    let on = s.render(Environment {
        shadows: true,
        ..env(light, 1.0)
    });
    save("shadows_off.png", &off, s.w, s.h);
    save("shadows_on.png", &on, s.w, s.h);
    assert_eq!(s.r.shadow_cascades().len(), 6);
    assert!(s.r.shadow_casters_drawn() > 0);

    let sp = s.screen(shadow_pt);
    let lp = s.screen(lit_pt);
    let (off_s, on_s) = (luma(&off, s.w, sp), luma(&on, s.w, sp));
    let (off_l, on_l) = (luma(&off, s.w, lp), luma(&on, s.w, lp));
    eprintln!("shadow point {off_s} -> {on_s}, lit point {off_l} -> {on_l}");
    assert!(
        on_s < off_s * 0.75,
        "shadowed ground is darker: {off_s} -> {on_s}"
    );
    assert!(
        (on_l - off_l).abs() < 4.0,
        "lit ground unchanged: {off_l} -> {on_l}"
    );

    // a light below the horizon casts nothing
    let _ = s.render(Environment {
        shadows: true,
        ..env(Vec3::new(0.3, 0.0, -0.9).normalize(), 1.0)
    });
    assert!(s.r.shadow_cascades().is_empty());
}

#[test]
fn hdr_tone_maps_and_adapts_to_the_scene() {
    let Some(mut s) = setup() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let light = Vec3::new(0.2, -0.3, 0.93).normalize();
    let p = s.screen(Vec3::new(-6.0, 5.0, 0.0));

    // LDR: a light of 6 saturates the ground
    let ldr = s.render(env(light, 6.0));
    let ldr_l = luma(&ldr, s.w, p);
    // HDR: tone mapped, not saturated
    let bright = s.render(Environment {
        hdr: true,
        ..env(light, 6.0)
    });
    let bright_l = luma(&bright, s.w, p);
    // eye adaptation: a 4x dimmer light gives a similar picture (new targets snap the adaptation)
    let dim = s.render(Environment {
        hdr: true,
        ..env(light, 1.5)
    });
    let dim_l = luma(&dim, s.w, p);
    save("hdr_off.png", &ldr, s.w, s.h);
    save("hdr_on.png", &bright, s.w, s.h);
    save("hdr_on_dim.png", &dim, s.w, s.h);
    eprintln!("ldr {ldr_l}, hdr bright {bright_l}, hdr dim {dim_l}");
    assert!(ldr_l > 250.0, "LDR saturates: {ldr_l}");
    assert!(
        bright_l < 240.0 && bright_l > 40.0,
        "HDR tone mapped: {bright_l}"
    );
    assert!(
        (bright_l - dim_l).abs() < 40.0,
        "adapted: {bright_l} vs {dim_l}"
    );
    assert!(s.r.hdr_active());
}

#[test]
fn hdr_bloom_spreads_very_bright_pixels() {
    let Some(mut s) = setup() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    // a tiny extremely bright patch (far above CodeWalker's bloom threshold of 50)
    let hot = s.r.upload_model(&ModelInput {
        meshes: vec![ground(1.0, [3.0e5, 3.0e5, 3.0e5, 1.0])],
    });
    s.scene.instances.push(Instance::new(
        hot,
        Mat4::from_translation(Vec3::new(5.0, -5.0, 0.01)),
    ));
    let light = Vec3::new(0.2, -0.3, 0.93).normalize();
    let near = s.screen(Vec3::new(5.0, -5.0, 0.0)) + Vec2::new(32.0, 0.0);
    let with = s.render(Environment {
        hdr: true,
        ..env(light, 1.0)
    });
    let without = s.render(Environment {
        hdr: true,
        bloom: false,
        ..env(light, 1.0)
    });
    save("bloom_on.png", &with, s.w, s.h);
    save("bloom_off.png", &without, s.w, s.h);
    let (a, b) = (luma(&with, s.w, near), luma(&without, s.w, near));
    eprintln!("next to the hot patch: bloom {a}, no bloom {b}");
    assert!(a > b + 10.0, "bloom brightens the surroundings: {a} vs {b}");
}

#[test]
fn deferred_point_light_lights_the_ground() {
    let Some(mut s) = setup() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let light = Vec3::new(0.2, -0.3, 0.93).normalize();
    let dark = |e: Environment| Environment {
        light_colour: Vec3::splat(0.05),
        natural_up: Vec3::splat(0.05),
        natural_down: Vec3::splat(0.05),
        ..e
    };
    s.r.set_deferred_lights(vec![DeferredLight {
        position: Vec3::new(-5.0, 4.0, 1.5),
        colour: Vec3::new(1.0, 0.8, 0.5) * 2.0,
        falloff: 6.0,
        falloff_exponent: 2.0,
        ..Default::default()
    }]);
    let p = s.screen(Vec3::new(-5.0, 4.0, 0.0));
    let far = s.screen(Vec3::new(8.0, -8.0, 0.0));
    // near the edge of the light's reach (5.5 m from it): still lit (the light shader's early
    // rejection must not drop reachable pixels)
    let rim = s.screen(Vec3::new(-5.0 - 5.29, 4.0, 0.0));
    let scope = s.r.device().push_error_scope(wgpu::ErrorFilter::Validation);
    let off = s.render(dark(env(light, 1.0)));
    let on = s.render(dark(Environment {
        deferred: true,
        ..env(light, 1.0)
    }));
    let err = pollster::block_on(scope.pop());
    assert!(err.is_none(), "validation error: {err:?}");
    save("deferred_off.png", &off, s.w, s.h);
    save("deferred_on.png", &on, s.w, s.h);
    let (a, b) = (luma(&off, s.w, p), luma(&on, s.w, p));
    eprintln!("under the light: {a} -> {b}");
    assert!(b > a + 40.0, "light adds: {a} -> {b}");
    let (ra, rb) = (luma(&off, s.w, rim), luma(&on, s.w, rim));
    eprintln!("rim of the light: {ra} -> {rb}");
    assert!(rb > ra + 1.5, "rim lit: {ra} -> {rb}");
    assert!((luma(&off, s.w, far) - luma(&on, s.w, far)).abs() < 3.0);
}

#[test]
fn deferred_shading_matches_forward_without_lights() {
    // the G-buffer + directional light pass light the surfaces like the forward shaders (sun,
    // ambient, shadows, sky, antialiased edges), without any wgpu validation error
    let Some(mut s) = setup() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let light = Vec3::new(0.35, -0.25, 0.9).normalize();
    let e = Environment {
        shadows: true,
        skydome: true,
        ..env(light, 1.0)
    };
    s.r.set_deferred_lights(Vec::new());
    let scope = s.r.device().push_error_scope(wgpu::ErrorFilter::Validation);
    let fwd = s.render(e.clone());
    let def = s.render(Environment {
        deferred: true,
        ..e
    });
    let err = pollster::block_on(scope.pop());
    assert!(err.is_none(), "validation error: {err:?}");
    assert_eq!(s.r.stats.gbuffer_draw_calls, 2);
    save("deferred_vs_forward_fwd.png", &fwd, s.w, s.h);
    save("deferred_vs_forward_def.png", &def, s.w, s.h);
    let mut max = 0i32;
    let mut big = 0usize;
    for (a, b) in fwd.iter().zip(&def) {
        let d = (*a as i32 - *b as i32).abs();
        max = max.max(d);
        if d > 3 {
            big += 1;
        }
    }
    eprintln!("forward vs deferred: max channel difference {max}, {big} values above 3");
    assert!(big < 100, "{big} differing values (max {max})");
}
