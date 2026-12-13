//! Headless checks of what goes through the deferred G-buffer like in CodeWalker: alpha blended
//! glass, the render modes and the vertex normals view are lit by the point / spot lights, unlit
//! shading draws no lights; and the `BasicPS` alpha test (0.33) and second diffuse layer.
//! Skips when no GPU adapter exists. Set `CW_TEST_PNG_DIR` to also save the images.

use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, DeferredLight, Environment, Instance, MaterialExt, MaterialInput, MeshInput,
    ModelInput, RenderMode, Renderer, Scene, Shading, TextureInput, ViewOptions,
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
        indices: vec![0, 1, 2, 0, 2, 3],
        material,
        ..Default::default()
    }
}

fn plain(alpha_mode: AlphaMode, tint: [f32; 4]) -> MaterialInput {
    MaterialInput {
        alpha_mode,
        tint,
        ..Default::default()
    }
}

/// 1x1 texture (sRGB).
fn pixel(rgba: [u8; 4]) -> TextureInput {
    TextureInput::rgba8(None, 1, 1, rgba.to_vec())
}

/// A dark night: little sun and ambient, so the point light dominates.
fn night(deferred: bool) -> Environment {
    let light_dir = Vec3::new(0.2, -0.3, 0.93).normalize();
    Environment {
        lighting: true,
        skydome: false,
        light_dir,
        sun_dir: light_dir,
        light_colour: Vec3::splat(0.05),
        light_amb_colour: Vec3::splat(0.0),
        natural_up: Vec3::splat(0.05),
        natural_down: Vec3::splat(0.05),
        hdr: false,
        shadows: false,
        deferred,
        ..Default::default()
    }
}

fn luma(img: &[u8], w: u32, p: Vec2) -> f32 {
    let (x, y) = (p.x as u32, p.y as u32);
    let mut s = 0.0;
    for dy in 0..3 {
        for dx in 0..3 {
            let i = (((y + dy - 1) * w + (x + dx - 1)) * 4) as usize;
            s += 0.299 * img[i] as f32 + 0.587 * img[i + 1] as f32 + 0.114 * img[i + 2] as f32;
        }
    }
    s / 9.0
}

fn rgb(img: &[u8], w: u32, p: Vec2) -> [u8; 3] {
    let i = ((p.y as u32 * w + p.x as u32) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

fn save(name: &str, img: &[u8], w: u32, h: u32) {
    let Ok(dir) = std::env::var("CW_TEST_PNG_DIR") else {
        return;
    };
    let Ok(file) = std::fs::File::create(std::path::Path::new(&dir).join(name)) else {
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

impl Setup {
    fn new(meshes: Vec<MeshInput>) -> Option<Setup> {
        let mut r = headless()?;
        let mut scene = Scene::default();
        for m in meshes {
            let id = r.upload_model(&ModelInput { meshes: vec![m] });
            scene.instances.push(Instance::new(id, Mat4::IDENTITY));
        }
        Some(Setup {
            r,
            scene,
            cam: Camera::fly(Vec3::new(0.0, -15.0, 13.0), 0.0, -0.75),
            opts: ViewOptions {
                show_grid: false,
                ..Default::default()
            },
            w: 480,
            h: 320,
        })
    }

    /// Render without wgpu validation errors.
    fn render(&mut self, env: Environment) -> Vec<u8> {
        let target = self.r.create_target(self.w, self.h);
        self.r.set_environment(Some(env));
        let scope = self
            .r
            .device()
            .push_error_scope(wgpu::ErrorFilter::Validation);
        self.r.render(&target, &self.cam, &self.scene, &self.opts);
        let px = self.r.read_pixels(&target);
        let err = pollster::block_on(scope.pop());
        assert!(err.is_none(), "validation error: {err:?}");
        px
    }

    fn screen(&self, p: Vec3) -> Vec2 {
        self.cam
            .world_to_screen(p, Vec2::new(self.w as f32, self.h as f32))
            .expect("point on screen")
    }

    fn light_at(&mut self, p: Vec3) {
        self.r.set_deferred_lights(vec![DeferredLight {
            position: p,
            colour: Vec3::new(1.0, 0.9, 0.7) * 2.0,
            falloff: 6.0,
            falloff_exponent: 2.0,
            ..Default::default()
        }]);
    }
}

const LIGHT: Vec3 = Vec3::new(-5.0, 4.0, 1.5);

/// Grey ground and, over it under the light, an alpha blended "glass" pane.
fn glass_scene() -> Option<Setup> {
    Setup::new(vec![
        square(
            Vec2::ZERO,
            0.0,
            30.0,
            plain(AlphaMode::Opaque, [0.8, 0.8, 0.8, 1.0]),
        ),
        square(
            Vec2::new(-5.0, 4.0),
            0.3,
            2.5,
            plain(AlphaMode::Blend, [0.9, 0.9, 0.9, 0.9]),
        ),
    ])
}

#[test]
fn deferred_point_light_lights_blended_glass() {
    // CodeWalker draws its alpha and glass batches into the G-buffer, so the point lights reach
    // them (before, they were drawn after the light passes with the sun only)
    let Some(mut s) = glass_scene() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let p = s.screen(Vec3::new(-5.0, 4.0, 0.3));
    s.r.set_deferred_lights(Vec::new());
    let dark = s.render(night(true));
    s.light_at(LIGHT);
    let lit = s.render(night(true));
    save("gbuffer_glass_dark.png", &dark, s.w, s.h);
    save("gbuffer_glass_lit.png", &lit, s.w, s.h);
    let (a, b) = (luma(&dark, s.w, p), luma(&lit, s.w, p));
    eprintln!("glass under the light: {a} -> {b}");
    // the pane covers 90 % of the ground: a lit ground alone would add a tenth of this
    assert!(b > a + 40.0, "the light reaches the glass: {a} -> {b}");
    // the blended mesh is in the G-buffer pass now
    assert!(s.r.stats.gbuffer_draw_calls >= 2);
}

#[test]
fn deferred_render_modes_and_normals_are_lit() {
    // CodeWalker's render modes (BasicPS_Deferred RenderMode != 0) are lit by every light
    let Some(mut s) = glass_scene() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let p = s.screen(Vec3::new(-7.0, 1.0, 0.0));
    for (name, mode, shading) in [
        ("vertex_colour", RenderMode::VertexColour(1), Shading::Lit),
        ("texcoord", RenderMode::TextureCoord(1), Shading::Lit),
        ("normals", RenderMode::Default, Shading::Normals),
    ] {
        s.opts.render_mode = mode;
        s.opts.shading = shading;
        s.r.set_deferred_lights(Vec::new());
        let dark = s.render(night(true));
        s.light_at(LIGHT);
        let lit = s.render(night(true));
        save(&format!("gbuffer_{name}_dark.png"), &dark, s.w, s.h);
        save(&format!("gbuffer_{name}_lit.png"), &lit, s.w, s.h);
        let (a, b) = (luma(&dark, s.w, p), luma(&lit, s.w, p));
        eprintln!("{name} near the light: {a} -> {b}");
        assert!(b > a + 20.0, "{name}: the light adds: {a} -> {b}");
        assert!(s.r.stats.gbuffer_draw_calls >= 2, "{name}: drawn deferred");
    }
}

#[test]
fn deferred_unlit_shows_the_albedo_without_lights() {
    let Some(mut s) = glass_scene() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    s.opts.shading = Shading::Unlit;
    let p = s.screen(Vec3::new(-7.0, 1.0, 0.0));
    s.light_at(LIGHT);
    let fwd = s.render(night(false));
    let def = s.render(night(true));
    save("gbuffer_unlit_fwd.png", &fwd, s.w, s.h);
    save("gbuffer_unlit_def.png", &def, s.w, s.h);
    let (a, b) = (luma(&fwd, s.w, p), luma(&def, s.w, p));
    eprintln!("unlit forward {a}, deferred {b}");
    assert!((a - b).abs() < 3.0, "no light in unlit shading: {a} vs {b}");
    assert!(s.r.stats.gbuffer_draw_calls >= 2, "drawn deferred");
}

#[test]
fn alpha_test_is_codewalkers() {
    // BasicPS: the opaque and cutout buckets discard texture alpha <= 0.33, the alpha blended
    // ones blend (and the vertex normals view, which samples no texture, never discards)
    let quad = |x: f32, mode: AlphaMode, a: u8| {
        square(
            Vec2::new(x, 0.0),
            0.5,
            1.2,
            MaterialInput {
                diffuse: Some(pixel([0, 0, 255, a])),
                alpha_mode: mode,
                tint: [1.0; 4],
                ..Default::default()
            },
        )
    };
    let Some(mut s) = Setup::new(vec![
        square(
            Vec2::ZERO,
            0.0,
            30.0,
            plain(AlphaMode::Opaque, [0.1, 0.9, 0.1, 1.0]),
        ),
        quad(-6.0, AlphaMode::Opaque, 102), // 0.4: kept
        quad(-3.0, AlphaMode::Opaque, 77),  // 0.3: discarded
        quad(0.0, AlphaMode::Cutout, 102),  // 0.4: kept (the old cutoff was 0.5)
        quad(3.0, AlphaMode::Cutout, 84),   // 0.33: discarded
        quad(6.0, AlphaMode::Blend, 77),    // blended
    ]) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let at = |s: &Setup, x: f32| s.screen(Vec3::new(x, 0.0, 0.5));
    let day = Environment {
        light_colour: Vec3::splat(1.0),
        natural_up: Vec3::splat(0.3),
        natural_down: Vec3::splat(0.3),
        ..night(false)
    };
    for deferred in [false, true] {
        let img = s.render(Environment {
            deferred,
            ..day.clone()
        });
        save(&format!("alpha_test_{deferred}.png"), &img, s.w, s.h);
        let c = |x| rgb(&img, s.w, at(&s, x));
        let blue = |c: [u8; 3]| c[2] > c[1];
        assert!(
            blue(c(-6.0)),
            "opaque 0.4 drawn ({deferred}): {:?}",
            c(-6.0)
        );
        assert!(
            !blue(c(-3.0)),
            "opaque 0.3 discarded ({deferred}): {:?}",
            c(-3.0)
        );
        assert!(blue(c(0.0)), "cutout 0.4 drawn ({deferred}): {:?}", c(0.0));
        assert!(
            !blue(c(3.0)),
            "cutout 0.33 discarded ({deferred}): {:?}",
            c(3.0)
        );
        let b = c(6.0);
        assert!(
            b[2] > 40 && b[1] > 40,
            "blended 0.3 mixes with the ground ({deferred}): {b:?}"
        );
    }
    // vertex normals view: no texture, no alpha test
    s.opts.shading = Shading::Normals;
    let img = s.render(day.clone());
    let n = rgb(&img, s.w, at(&s, -3.0));
    let g = rgb(&img, s.w, s.screen(Vec3::new(-3.0, 3.0, 0.0)));
    assert_eq!(n, g, "the discarded quad is drawn in the normals view");
}

#[test]
fn diffuse2_layer_over_the_diffuse() {
    // BasicPS: c = c2.a * c2 + (1 - c2.a) * c, c2 sampled with texture coordinates 1
    let layered = |x: f32, c2: [u8; 4]| {
        let mut m = square(
            Vec2::new(x, 0.0),
            0.5,
            1.5,
            MaterialInput {
                diffuse: Some(pixel([0, 255, 0, 255])),
                alpha_mode: AlphaMode::Opaque,
                tint: [1.0; 4],
                ext: Some(Box::new(MaterialExt {
                    diffuse2: Some(pixel(c2)),
                    ..Default::default()
                })),
                ..Default::default()
            },
        );
        m.uvs1 = m.uvs.clone();
        m
    };
    let Some(mut s) = Setup::new(vec![
        square(
            Vec2::ZERO,
            0.0,
            30.0,
            plain(AlphaMode::Opaque, [0.3, 0.3, 0.3, 1.0]),
        ),
        layered(-4.0, [255, 0, 0, 255]),
        layered(0.0, [255, 0, 0, 0]),
        layered(4.0, [255, 0, 0, 128]),
    ]) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let day = Environment {
        light_colour: Vec3::splat(1.0),
        natural_up: Vec3::splat(0.3),
        natural_down: Vec3::splat(0.3),
        ..night(false)
    };
    for deferred in [false, true] {
        let img = s.render(Environment {
            deferred,
            ..day.clone()
        });
        save(&format!("diffuse2_{deferred}.png"), &img, s.w, s.h);
        let c = |x| rgb(&img, s.w, s.screen(Vec3::new(x, 0.0, 0.5)));
        let (full, none, half) = (c(-4.0), c(0.0), c(4.0));
        eprintln!("diffuse2 ({deferred}): opaque {full:?}, transparent {none:?}, half {half:?}");
        assert!(full[0] > 100 && full[1] < 20, "layer covers: {full:?}");
        assert!(none[1] > 100 && none[0] < 20, "layer invisible: {none:?}");
        assert!(half[0] > 60 && half[1] > 60, "layer mixes: {half:?}");
    }
}
