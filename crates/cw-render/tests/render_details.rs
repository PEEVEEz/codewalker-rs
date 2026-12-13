//! Headless checks of CodeWalker rendering details: the selection of blended surfaces in the
//! deferred renderer, the decal modes 3 / 4, the vertex colour alpha of blended meshes, the cable
//! without an alpha test, and the shadow alpha test of opaque casters.
//! Skips when no GPU adapter exists. Set `CW_TEST_PNG_DIR` to also save the images.

use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, Environment, GrassBatchInput, GrassInstance, Instance, MaterialExt,
    MaterialInput, MeshInput, ModelInput, RenderMode, Renderer, Scene, TextureInput, ViewOptions,
    WaterQuadInput,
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

/// A bright day.
fn night(deferred: bool) -> Environment {
    let light_dir = Vec3::new(0.2, -0.3, 0.93).normalize();
    Environment {
        lighting: true,
        skydome: false,
        light_dir,
        sun_dir: light_dir,
        light_colour: Vec3::splat(0.8),
        light_amb_colour: Vec3::splat(0.0),
        natural_up: Vec3::splat(0.3),
        natural_down: Vec3::splat(0.2),
        hdr: false,
        shadows: false,
        deferred,
        ..Default::default()
    }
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
}

fn px(img: &[u8], w: u32, p: Vec2) -> [f32; 3] {
    let c = rgb(img, w, p);
    [c[0] as f32, c[1] as f32, c[2] as f32]
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).sum()
}

fn grey_ground() -> MeshInput {
    square(
        Vec2::ZERO,
        0.0,
        30.0,
        plain(AlphaMode::Opaque, [0.5, 0.5, 0.5, 1.0]),
    )
}

/// Centre pixel of a pane at z = 0.3 under the night environment.
fn pane(mut s: Setup, deferred: bool, name: &str) -> [f32; 3] {
    let img = s.render(night(deferred));
    save(name, &img, s.w, s.h);
    px(&img, s.w, s.screen(Vec3::new(0.0, 0.0, 0.3)))
}

#[test]
fn selected_blended_surface_shows_in_deferred() {
    for deferred in [false, true] {
        let mut shot = [[0.0; 3]; 2];
        for (k, selected) in [false, true].into_iter().enumerate() {
            let Some(mut s) = Setup::new(vec![
                grey_ground(),
                square(
                    Vec2::ZERO,
                    0.3,
                    3.0,
                    plain(AlphaMode::Blend, [0.4, 0.4, 0.4, 0.8]),
                ),
            ]) else {
                eprintln!("no wgpu adapter; skipping");
                return;
            };
            s.scene.instances[1].selected = selected;
            shot[k] = pane(
                s,
                deferred,
                &format!("sel{}_def{}.png", selected as u8, deferred as u8),
            );
        }
        assert!(
            dist(shot[0], shot[1]) > 20.0,
            "deferred {deferred}: selected {:?} vs plain {:?}",
            shot[1],
            shot[0]
        );
    }
}

#[test]
fn blended_mesh_alpha_is_multiplied_by_the_vertex_alpha() {
    // CodeWalker draws blended meshes with DecalMode: alpha * Colour0.a
    for deferred in [false, true] {
        let mut shot = [[0.0; 3]; 2];
        for (k, va) in [255u8, 0].into_iter().enumerate() {
            let mut m = square(
                Vec2::ZERO,
                0.3,
                3.0,
                plain(AlphaMode::Blend, [1.0, 0.1, 0.1, 1.0]),
            );
            m.colours = vec![[255, 255, 255, va]; 4];
            let Some(s) = Setup::new(vec![grey_ground(), m]) else {
                eprintln!("no wgpu adapter; skipping");
                return;
            };
            shot[k] = pane(
                s,
                deferred,
                &format!("vcalpha{va}_def{}.png", deferred as u8),
            );
        }
        // vertex alpha 255: the red pane; 0: the ground shows through
        assert!(shot[0][0] > shot[0][1] + 15.0, "{:?}", shot[0]);
        assert!(
            (shot[1][0] - shot[1][1]).abs() < 10.0,
            "deferred {deferred}: transparent vertex alpha still draws {:?}",
            shot[1]
        );
    }
}

#[test]
fn decal_modes_3_and_4_draw_only_their_channels_in_deferred() {
    let base = |mode: u8| {
        let mut m = square(
            Vec2::ZERO,
            0.05,
            3.0,
            plain(AlphaMode::Blend, [1.0, 0.1, 0.1, 1.0]),
        );
        m.material.ext = Some(Box::new(MaterialExt {
            decal: true,
            decal_mode: mode,
            ..Default::default()
        }));
        m
    };
    let mut shot = Vec::new();
    for mode in [0u8, 3, 4] {
        let Some(s) = Setup::new(vec![grey_ground(), base(mode)]) else {
            eprintln!("no wgpu adapter; skipping");
            return;
        };
        shot.push(pane(s, true, &format!("decal_mode{mode}.png")));
    }
    // a plain decal paints red; modes 3 / 4 leave the grey ground colour alone
    assert!(shot[0][0] > shot[0][1] + 15.0, "{:?}", shot[0]);
    for (mode, c) in [(3, shot[1]), (4, shot[2])] {
        assert!(
            (c[0] - c[1]).abs() < 10.0,
            "mode {mode} painted colour {c:?}"
        );
    }
}

#[test]
fn decal_modes_3_and_4_draw_as_decals_in_forward() {
    let Some(mut s) = Setup::new(vec![grey_ground(), {
        let mut m = square(
            Vec2::ZERO,
            0.05,
            3.0,
            plain(AlphaMode::Blend, [1.0, 0.1, 0.1, 1.0]),
        );
        m.material.ext = Some(Box::new(MaterialExt {
            decal: true,
            decal_mode: 3,
            ..Default::default()
        }));
        m
    }]) else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let img = s.render(night(false));
    save("decal_mode3_fwd.png", &img, s.w, s.h);
    let c = px(&img, s.w, s.screen(Vec3::new(0.0, 0.0, 0.05)));
    assert!(c[0] > c[1] + 15.0, "forward draws the decal: {c:?}");
}

#[test]
fn cable_without_alpha_test_draws_transparent_texels() {
    // a texture that is fully transparent: cutout discards it, no_alpha_test keeps it
    let clear = TextureInput::rgba8(None, 1, 1, vec![255, 0, 0, 0]);
    let mut shot = [[0.0; 3]; 2];
    for (k, no_test) in [false, true].into_iter().enumerate() {
        let mat = MaterialInput {
            diffuse: Some(clear.clone()),
            alpha_mode: AlphaMode::Opaque,
            no_alpha_test: no_test,
            ..Default::default()
        };
        let Some(s) = Setup::new(vec![grey_ground(), square(Vec2::ZERO, 0.3, 3.0, mat)]) else {
            eprintln!("no wgpu adapter; skipping");
            return;
        };
        shot[k] = pane(s, false, &format!("cable_notest{}.png", no_test as u8));
    }
    assert!(dist(shot[0], shot[1]) > 20.0, "{:?} {:?}", shot[0], shot[1]);
    assert!(shot[1][0] > shot[1][1] + 15.0, "{:?}", shot[1]);
}

#[test]
fn opaque_caster_with_cut_texels_is_alpha_tested_in_shadows() {
    // a pane over the ground; its opaque material has a diffuse with a transparent texel
    // (BC-free RGBA8): CodeWalker's ShadowPS discards it, so the ground is lit through it.
    let tex = |a: u8| TextureInput::rgba8(None, 1, 1, vec![200, 200, 200, a]);
    let mut imgs: Vec<Vec<u8>> = Vec::new();
    for a in [255u8, 0] {
        let mat = MaterialInput {
            diffuse: Some(tex(a)),
            alpha_mode: AlphaMode::Opaque,
            ..Default::default()
        };
        let Some(mut s) = Setup::new(vec![
            grey_ground(),
            square(Vec2::new(0.0, 6.0), 6.0, 3.0, mat),
        ]) else {
            eprintln!("no wgpu adapter; skipping");
            return;
        };
        let mut env = night(false);
        env.shadows = true;
        let img = s.render(env);
        save(&format!("shadow_a{a}.png"), &img, s.w, s.h);
        imgs.push(img);
    }
    let diff: u64 = imgs[0]
        .iter()
        .zip(&imgs[1])
        .map(|(a, b)| a.abs_diff(*b) as u64)
        .sum();
    assert!(
        diff > 20000,
        "a cut texel must not cast a shadow: image difference {diff}"
    );
}

/// Grass blades and a water quad under a render mode: the grass shows its vertex colour (a
/// pure red) and the water its vertex value grey, in the forward and the deferred renderer.
#[test]
fn grass_and_water_quads_follow_the_render_modes() {
    for deferred in [false, true] {
        let Some(mut s) = Setup::new(vec![grey_ground()]) else {
            eprintln!("no wgpu adapter; skipping");
            return;
        };
        let blade = MeshInput {
            positions: vec![
                Vec3::new(-0.5, 0.0, 0.0),
                Vec3::new(0.5, 0.0, 0.0),
                Vec3::new(0.5, 0.0, 1.5),
                Vec3::new(-0.5, 0.0, 1.5),
            ],
            normals: vec![Vec3::Y; 4],
            uvs: vec![Vec2::ZERO; 4],
            colours: vec![[255, 0, 0, 255]; 4],
            indices: vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2],
            material: plain(AlphaMode::Cutout, [1.0; 4]),
            ..Default::default()
        };
        let gm = s.r.upload_grass_model(&ModelInput {
            meshes: vec![blade],
        });
        let inst = (0..400)
            .map(|i| GrassInstance {
                position: [
                    -3.0 + (i % 20) as f32 * 0.3,
                    -3.0 + (i / 20) as f32 * 0.3,
                    0.0,
                ],
                scale: 1.0,
                colour: [255; 4],
                normal: GrassInstance::pack_normal([0.0, 0.0, 1.0]),
                fade: [100.0, 200.0],
            })
            .collect();
        s.r.fx_mut().upload_grass_batch(
            1,
            &GrassBatchInput {
                model: gm,
                instances: inst,
            },
        );
        s.r.fx_mut().set_visible_grass(&[1]);
        s.r.fx_mut().set_water_quads(&[WaterQuadInput {
            min: [8.0, -3.0],
            max: [14.0, 3.0],
            z: 0.1,
            ty: 0,
            alpha: [26.0; 4],
            amplitude: 0.1,
            direction: [1.0, 0.0],
        }]);
        let lit = ViewOptions {
            show_grid: false,
            ..Default::default()
        };
        let mut modes = lit.clone();
        modes.render_mode = RenderMode::VertexColour(1);
        s.opts = lit.clone();
        let a = s.render(night(deferred));
        s.opts = modes;
        let b = s.render(night(deferred));
        save(
            &format!("rm_grass_def{}_lit.png", deferred as u8),
            &a,
            s.w,
            s.h,
        );
        save(
            &format!("rm_grass_def{}_vc.png", deferred as u8),
            &b,
            s.w,
            s.h,
        );
        let diff: u64 = a.iter().zip(&b).map(|(x, y)| x.abs_diff(*y) as u64).sum();
        assert!(
            diff > 20000,
            "deferred {deferred}: the render mode changes grass / water ({diff})"
        );
    }
}
