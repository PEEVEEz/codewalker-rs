//! Water inside drawables (`water_*` shader meshes), the `vehicle_paint3` livery layer, the tree
//! LOD billboard up axis and "Reload shaders" for every pipeline, rendered without a window.
//! Skips when no GPU adapter exists. Set `CW_RENDER_DUMP` to a directory to get PNGs.

use cw_render::materials::{WaterExt, set_livery_layer};
use cw_render::wgpu;
use cw_render::{
    AlphaMode, Camera, Instance, MaterialExt, MaterialInput, MaterialKind, MeshInput, ModelInput,
    Renderer, Scene, TextureInput, ViewOptions, WaterTextures,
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

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

fn save(name: &str, img: &[u8], w: u32, h: u32) {
    let Ok(dir) = std::env::var("CW_RENDER_DUMP") else {
        return;
    };
    let file = std::fs::File::create(format!("{dir}/{name}")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(img).unwrap();
}

/// A horizontal quad at height z (Z up), vertex colour white.
fn floor(z: f32, half: f32, material: MaterialInput) -> MeshInput {
    MeshInput {
        positions: vec![
            Vec3::new(-half, -half, z),
            Vec3::new(half, -half, z),
            Vec3::new(half, half, z),
            Vec3::new(-half, half, z),
        ],
        normals: vec![Vec3::Z; 4],
        uvs: vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
        indices: vec![0, 1, 2, 0, 2, 3],
        material,
        ..Default::default()
    }
}

fn water_material(ext: WaterExt) -> MaterialInput {
    MaterialInput {
        alpha_mode: AlphaMode::Blend,
        ext: Some(Box::new(MaterialExt {
            kind: MaterialKind::Water,
            water: Some(ext),
            ..Default::default()
        })),
        ..Default::default()
    }
}

fn view() -> (Camera, ViewOptions) {
    (
        Camera::fly(Vec3::new(0.0, -14.0, 9.0), 0.0, -0.55),
        ViewOptions {
            show_grid: false,
            show_sky: false,
            clear_color: [0.0, 0.0, 0.0],
            sun_dir: Vec3::new(0.2, 0.3, 0.9).normalize(),
            ..Default::default()
        },
    )
}

fn render(r: &mut Renderer, scene: &Scene, w: u32, h: u32) -> Vec<u8> {
    let (cam, opts) = view();
    let target = r.create_target(w, h);
    r.render(&target, &cam, scene, &opts);
    r.read_pixels(&target)
}

/// Mean colour of a block around (x, y).
fn mean(img: &[u8], w: u32, x: u32, y: u32, r: u32) -> [f32; 3] {
    let mut acc = [0.0; 3];
    let mut n = 0.0;
    for yy in y - r..=y + r {
        for xx in x - r..=x + r {
            let p = px(img, w, xx, yy);
            for c in 0..3 {
                acc[c] += p[c] as f32;
            }
            n += 1.0;
        }
    }
    [acc[0] / n, acc[1] / n, acc[2] / n]
}

#[test]
fn water_mesh_is_drawn_by_the_water_shader() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (320u32, 240u32);
    // the waterfog / waterbump textures of graphics.ytd: a teal fog map
    r.fx_mut().options.water_specular = false;
    r.fx_mut().set_water_textures(&WaterTextures {
        bump: None,
        bump2: None,
        fog: Some(TextureInput::rgba8(
            Some(77),
            4,
            4,
            [20u8, 140, 160, 255].repeat(16),
        )),
    });
    let model = r.upload_model(&ModelInput {
        meshes: vec![floor(0.0, 8.0, water_material(WaterExt::default()))],
    });
    let mut scene = Scene::default();
    scene.instances.push(Instance::new(model, Mat4::IDENTITY));
    let img = render(&mut r, &scene, w, h);
    save("drawable_water.png", &img, w, h);
    assert!(
        r.fx().stats.variant_meshes >= 1,
        "water mesh not drawn by fx"
    );
    let c = mean(&img, w, w / 2, h / 2, 3);
    // fog colour (teal) mixed with the black clear colour: green and blue dominate red
    assert!(
        c[1] > c[0] * 1.5 && c[2] > c[0] * 1.5 && c[1] > 20.0,
        "water mesh colour {c:?}"
    );

    // the same mesh without the water extension is the regular grey material
    let plain = r.upload_model(&ModelInput {
        meshes: vec![floor(
            0.0,
            8.0,
            MaterialInput {
                alpha_mode: AlphaMode::Blend,
                tint: [0.5, 0.5, 0.5, 1.0],
                ..Default::default()
            },
        )],
    });
    let mut scene2 = Scene::default();
    scene2.instances.push(Instance::new(plain, Mat4::IDENTITY));
    let img2 = render(&mut r, &scene2, w, h);
    let c2 = mean(&img2, w, w / 2, h / 2, 3);
    // grey-ish (lit sky blue at most), not the teal of the water
    assert!(c2[0] > c2[1] * 0.9, "plain mesh should not be teal: {c2:?}");
}

#[test]
fn foam_modes_scale_the_alpha() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (320u32, 240u32);
    let foam = TextureInput::rgba8(Some(5), 2, 2, [255u8, 255, 255, 255].repeat(4));
    let mk = |mode, key_foam: Option<TextureInput>, r: &mut Renderer| {
        r.upload_model(&ModelInput {
            meshes: vec![floor(
                0.0,
                8.0,
                water_material(WaterExt {
                    mode,
                    foam: key_foam,
                    ..Default::default()
                }),
            )],
        })
    };
    // terrain foam (mode 2) with a white foam map and white vertex colour is opaque white-ish;
    // river foam (mode 1) the same with vertex green 1. Both must draw something bright.
    for mode in [1u32, 2] {
        let m = mk(mode, Some(foam.clone()), &mut r);
        let mut scene = Scene::default();
        scene.instances.push(Instance::new(m, Mat4::IDENTITY));
        let img = render(&mut r, &scene, w, h);
        let c = mean(&img, w, w / 2, h / 2, 3);
        assert!(c[0] > 60.0 && c[1] > 60.0, "foam mode {mode}: {c:?}");
    }
}

#[test]
fn livery_is_layered_over_the_paint() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (320u32, 240u32);
    // livery: left half opaque blue, right half transparent
    let mut data = Vec::new();
    for _y in 0..2 {
        data.extend_from_slice(&[0u8, 0, 255, 255, 0, 0, 0, 0]);
    }
    let livery = TextureInput::rgba8(Some(31), 2, 2, data);
    let mut material = MaterialInput {
        tint: [1.0, 0.0, 0.0, 1.0], // red paint (the body colour)
        ..Default::default()
    };
    set_livery_layer(&mut material, livery);
    assert!(material.diffuse.is_none());
    let model = r.upload_model(&ModelInput {
        meshes: vec![floor(0.0, 6.0, material)],
    });
    let mut scene = Scene::default();
    scene.instances.push(Instance::new(model, Mat4::IDENTITY));
    let img = render(&mut r, &scene, w, h);
    save("livery_layer.png", &img, w, h);
    let left = mean(&img, w, w / 2 - 40, h / 2 + 10, 3);
    let right = mean(&img, w, w / 2 + 40, h / 2 + 10, 3);
    assert!(
        left[2] > left[0] * 2.0,
        "livery side should be blue: {left:?}"
    );
    assert!(
        right[0] > right[2] * 2.0,
        "paint side should be red: {right:?}"
    );
}

/// Billboard with a given up axis, drawn from the side: the quad must extend along that axis.
fn billboard_extent(r: &mut Renderer, up: Option<[f32; 3]>) -> (u32, u32) {
    let (w, h) = (200u32, 200u32);
    let ext = MaterialExt {
        kind: MaterialKind::Tree,
        billboard: true,
        billboard_params: [4.0, 4.0],
        billboard_up: up.unwrap_or([0.0, 0.0, 1.0]),
        ..Default::default()
    };
    // one base point, four corners; the normal holds the baked (side, up) metres
    // 2 m along the side axis, 6 m along the up axis
    let corners = [(-1.0, -3.0), (1.0, -3.0), (1.0, 3.0), (-1.0, 3.0)];
    let mesh = MeshInput {
        positions: vec![Vec3::ZERO; 4],
        normals: corners.iter().map(|c| Vec3::new(c.0, c.1, 0.0)).collect(),
        uvs: vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
        indices: vec![0, 1, 2, 0, 2, 3],
        material: MaterialInput {
            tint: [1.0, 1.0, 1.0, 1.0],
            ext: Some(Box::new(ext)),
            ..Default::default()
        },
        ..Default::default()
    };
    let model = r.upload_model(&ModelInput { meshes: vec![mesh] });
    let mut scene = Scene::default();
    scene.instances.push(Instance::new(model, Mat4::IDENTITY));
    // camera on -Y looking at the origin along +Y
    let cam = Camera::fly(Vec3::new(0.0, -20.0, 0.0), 0.0, 0.0);
    let opts = ViewOptions {
        show_grid: false,
        show_sky: false,
        clear_color: [0.0, 0.0, 0.0],
        ..Default::default()
    };
    let target = r.create_target(w, h);
    r.render(&target, &cam, &scene, &opts);
    let img = r.read_pixels(&target);
    let (mut minx, mut maxx, mut miny, mut maxy) = (w, 0, h, 0);
    for y in 0..h {
        for x in 0..w {
            let p = px(&img, w, x, y);
            if p[0] as u32 + p[1] as u32 + p[2] as u32 > 30 {
                minx = minx.min(x);
                maxx = maxx.max(x);
                miny = miny.min(y);
                maxy = maxy.max(y);
            }
        }
    }
    assert!(maxx > minx && maxy > miny, "billboard not visible");
    (maxx - minx, maxy - miny)
}

#[test]
fn billboard_up_axis_follows_the_parameter() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    // up = Z (no treeLod2Normal): the 6 m up extent is vertical on screen, the 2 m side extent
    // (cross(view, up) = X) is horizontal: a tall quad
    let (zw, zh) = billboard_extent(&mut r, None);
    assert!(zh > zw * 2, "tall expected: {zw}x{zh}");
    // up = X: the up extent runs horizontally, the side axis cross(Y, X) = -Z vertically: wide
    let (xw, xh) = billboard_extent(&mut r, Some([1.0, 0.0, 0.0]));
    assert!(xw > xh * 2, "wide expected: {xw}x{xh}");
}

#[test]
fn reload_shaders_rebuilds_every_pipeline() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    // an environment so the sky dome pass exists, skinned data is not needed
    let model = r.upload_model(&ModelInput {
        meshes: vec![floor(0.0, 8.0, water_material(WaterExt::default()))],
    });
    let mut scene = Scene::default();
    scene.instances.push(Instance::new(model, Mat4::IDENTITY));
    let before = render(&mut r, &scene, 160, 120);
    let report = r.reload_shaders();
    assert!(report.error.is_none(), "{}", report.summary());
    for what in [
        "water",
        "grass",
        "lights",
        "clouds",
        "shadows",
        "post processing",
        "deferred shading",
        "environment sky",
        "skinning",
        "material variants",
    ] {
        assert!(
            report.reloaded.contains(&what),
            "{what} missing: {}",
            report.summary()
        );
    }
    // the reloaded renderer draws the same picture
    let after = render(&mut r, &scene, 160, 120);
    assert_eq!(before, after);
    assert!(r.fx().stats.variant_meshes >= 1);
}
