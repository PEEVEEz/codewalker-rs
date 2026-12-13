//! Headless checks of the world render modes, anisotropic filtering, HD lights and the shader
//! reload. Skips when no GPU adapter exists. Set `CW_TEST_PNG_DIR` to also save the images.

use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, DeferredLight, Environment, Instance, MaterialInput, MeshExtras, MeshInput,
    ModelInput, RenderMode, Renderer, Scene, TextureInput, ViewOptions,
};
use glam::{Mat4, Vec2, Vec3, Vec4};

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

/// A quad facing the camera (at y = -10 looking along +Y), filled with test vertex streams.
fn quad(diffuse: Option<TextureInput>) -> MeshInput {
    let n = 4;
    MeshInput {
        positions: vec![
            Vec3::new(-3.0, 0.0, -3.0),
            Vec3::new(3.0, 0.0, -3.0),
            Vec3::new(3.0, 0.0, 3.0),
            Vec3::new(-3.0, 0.0, 3.0),
        ],
        normals: vec![-Vec3::Y; n],
        uvs: vec![Vec2::new(0.0, 1.0); n],
        colours: vec![[255, 0, 0, 255]; n],
        indices: vec![0, 1, 2, 0, 2, 3],
        material: MaterialInput {
            diffuse,
            alpha_mode: AlphaMode::Opaque,
            ..Default::default()
        },
        ..Default::default()
    }
}

struct Setup {
    r: Renderer,
    scene: Scene,
    cam: Camera,
    w: u32,
    h: u32,
}

fn setup(diffuse: Option<TextureInput>) -> Option<Setup> {
    let mut r = headless()?;
    let n = 4;
    let extras = MeshExtras {
        colours1: vec![[0, 255, 0, 255]; n],
        uvs1: vec![Vec2::new(1.0, 0.0); n],
        uvs2: vec![Vec2::new(0.0, 0.0); n],
        tangents: vec![Vec4::new(1.0, 0.0, 0.0, 1.0); n],
    };
    let m = r.upload_model_with_extras(
        &ModelInput {
            meshes: vec![quad(diffuse)],
        },
        vec![extras],
    );
    let mut scene = Scene::default();
    scene.instances.push(Instance::new(m, Mat4::IDENTITY));
    let cam = Camera::fly(Vec3::new(0.0, -10.0, 0.0), 0.0, 0.0);
    Some(Setup {
        r,
        scene,
        cam,
        w: 160,
        h: 120,
    })
}

impl Setup {
    fn render(&mut self, opts: &ViewOptions) -> Vec<u8> {
        let target = self.r.create_target(self.w, self.h);
        self.r.render(&target, &self.cam, &self.scene, opts);
        self.r.read_pixels(&target)
    }

    fn centre(&mut self, opts: &ViewOptions) -> [u8; 4] {
        let img = self.render(opts);
        save("render_mode.png", &img, self.w, self.h);
        let i = (((self.h / 2) * self.w + self.w / 2) * 4) as usize;
        [img[i], img[i + 1], img[i + 2], img[i + 3]]
    }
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

fn opts(mode: RenderMode) -> ViewOptions {
    ViewOptions {
        show_grid: false,
        show_sky: false,
        render_mode: mode,
        ..Default::default()
    }
}

#[test]
fn vertex_colour_modes_pick_the_colour_set() {
    let Some(mut s) = setup(None) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let c1 = s.centre(&opts(RenderMode::VertexColour(1)));
    let c2 = s.centre(&opts(RenderMode::VertexColour(2)));
    eprintln!("colour 1 {c1:?}, colour 2 {c2:?}");
    assert!(c1[0] > 40 && c1[1] < 10, "colour 1 is red: {c1:?}");
    assert!(c2[1] > 40 && c2[0] < 10, "colour 2 is green: {c2:?}");
}

#[test]
fn tangent_and_texture_coordinate_modes() {
    let Some(mut s) = setup(None) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    // tangent (1, 0, 0) -> (1, 0.5, 0.5)
    let t = s.centre(&opts(RenderMode::VertexTangents));
    assert!(
        t[0] > t[1] + 40 && t[1].abs_diff(t[2]) < 14,
        "tangent {t:?}"
    );
    // set 1: (0, 1) green, set 2: (1, 0) red, set 3: (0, 0) black
    let u1 = s.centre(&opts(RenderMode::TextureCoord(1)));
    let u2 = s.centre(&opts(RenderMode::TextureCoord(2)));
    let u3 = s.centre(&opts(RenderMode::TextureCoord(3)));
    eprintln!("uv sets {u1:?} {u2:?} {u3:?}");
    assert!(u1[1] > 40 && u1[0] < 10, "texcoord 1 {u1:?}");
    assert!(u2[0] > 40 && u2[1] < 10, "texcoord 2 {u2:?}");
    assert!(u3[0] < 10 && u3[1] < 10 && u3[2] < 10, "texcoord 3 {u3:?}");
}

#[test]
fn single_texture_shows_the_chosen_sampler() {
    let green = TextureInput::rgba8(None, 1, 1, vec![0, 255, 0, 255]);
    let Some(mut s) = setup(Some(green)) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let mut o = opts(RenderMode::SingleTexture);
    // DiffuseSampler
    let d = s.centre(&o);
    assert!(d[1] > 40 && d[0] < 10 && d[2] < 10, "diffuse {d:?}");
    // BumpSampler: the flat normal placeholder (128, 128, 255)
    o.texture_sampler = 2;
    let b = s.centre(&o);
    assert!(b[2] > b[0] + 20, "bump {b:?}");
    // a sampler the mesh does not have shows grey
    o.texture_sampler = 5;
    let g = s.centre(&o);
    assert!(
        g[0].abs_diff(g[1]) < 14 && g[1].abs_diff(g[2]) < 14 && g[0] > 20,
        "grey {g:?}"
    );
    // the render mode pipelines do not disturb the default mode afterwards
    let mut d = opts(RenderMode::Default);
    d.vertex_colours = false;
    let def = s.centre(&d);
    assert!(def[1] > 40, "default textured {def:?}");
}

#[test]
fn anisotropic_toggle_keeps_rendering() {
    let tex = TextureInput::rgba8(None, 2, 2, vec![255; 16]);
    let Some(mut s) = setup(Some(tex)) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    assert!(s.r.anisotropic());
    let on = s.centre(&opts(RenderMode::Default));
    s.r.set_anisotropic(false);
    assert!(!s.r.anisotropic());
    let off = s.centre(&opts(RenderMode::Default));
    s.r.set_anisotropic(true);
    let on2 = s.centre(&opts(RenderMode::Default));
    assert_eq!(on, off);
    assert_eq!(on, on2);
    assert!(on[0] > 30, "textured quad drawn {on:?}");
}

#[test]
fn reload_shaders_rebuilds_the_pipelines() {
    let Some(mut s) = setup(None) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let before = s.centre(&opts(RenderMode::VertexColour(2)));
    let rep = s.r.reload_shaders();
    eprintln!("{}", rep.summary());
    assert!(rep.error.is_none(), "{:?}", rep.error);
    assert!(!rep.reloaded.is_empty());
    // the crate source exists while running the tests
    assert!(rep.source_dir.is_some());
    let after = s.centre(&opts(RenderMode::VertexColour(2)));
    assert_eq!(before, after);
    let default = s.centre(&opts(RenderMode::Default));
    assert!(default[0] > 20, "{default:?}");
}

#[test]
fn hd_lights_light_the_surface_through_the_deferred_pass() {
    let Some(mut s) = setup(None) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let env = Environment {
        lighting: true,
        skydome: false,
        light_dir: Vec3::new(0.0, 0.0, 1.0),
        sun_dir: Vec3::new(0.0, 0.0, 1.0),
        light_colour: Vec3::splat(0.02),
        light_amb_colour: Vec3::splat(0.0),
        natural_up: Vec3::splat(0.02),
        natural_down: Vec3::splat(0.02),
        hdr: false,
        shadows: false,
        deferred: true,
        ..Default::default()
    };
    s.r.set_environment(Some(env));
    let o = opts(RenderMode::Default);
    let off = s.centre(&o);
    s.r.set_hd_lights(vec![DeferredLight {
        position: Vec3::new(0.0, -3.0, 0.0),
        colour: Vec3::new(1.0, 1.0, 1.0) * 3.0,
        falloff: 12.0,
        falloff_exponent: 2.0,
        ..Default::default()
    }]);
    let on = s.centre(&o);
    eprintln!("hd lights: {off:?} -> {on:?}");
    assert!(
        on[0] as i32 > off[0] as i32 + 30,
        "light adds: {off:?} -> {on:?}"
    );
    // the regular deferred lights are not touched by the HD lights
    assert!(s.r.deferred_lights().is_empty());
    // a debug render mode does not use the deferred lights
    let dbg = s.centre(&opts(RenderMode::VertexColour(1)));
    assert!(dbg[0] > 0);
    s.r.set_hd_lights(Vec::new());
    let back = s.centre(&o);
    assert_eq!(back, off);
}
