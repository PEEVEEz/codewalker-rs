//! Cloud hat layers rendered without a window. Skips when no GPU adapter exists.
//! Set `CW_RENDER_DUMP` to a directory to get `clouds.png`.

use cw_render::wgpu;
use cw_render::{Camera, CloudLayerInput, CloudParams, Renderer, Scene, TextureInput, ViewOptions};
use glam::{Vec2, Vec3};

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

/// A hemispherical dome of radius 1 with the uv spanning 0..4 around and 0..2 up.
fn dome() -> CloudLayerInput {
    let (seg, ring) = (48u32, 12u32);
    let mut l = CloudLayerInput::default();
    for r in 0..=ring {
        let el = r as f32 / ring as f32 * std::f32::consts::FRAC_PI_2;
        for s in 0..=seg {
            let az = s as f32 / seg as f32 * std::f32::consts::TAU;
            l.positions.push(Vec3::new(
                el.cos() * az.cos(),
                el.cos() * az.sin(),
                el.sin(),
            ));
            l.uvs.push(Vec2::new(
                s as f32 / seg as f32 * 4.0,
                r as f32 / ring as f32 * 2.0,
            ));
            // fade out towards the horizon like the real layers
            let a = (el / 0.5).clamp(0.0, 1.0);
            l.colours.push([255, 255, 255, (a * 255.0) as u8]);
        }
    }
    for r in 0..ring {
        for s in 0..seg {
            let i = r * (seg + 1) + s;
            let j = i + seg + 1;
            l.indices.extend_from_slice(&[i, j, i + 1, i + 1, j, j + 1]);
        }
    }
    // density texture: checker blobs, the green channel is the inverse density
    let mut d = Vec::new();
    for y in 0..64u32 {
        for x in 0..64u32 {
            let v = ((x as f32 * 0.4).sin() * (y as f32 * 0.4).cos() * 0.5 + 0.5).clamp(0.0, 1.0);
            d.extend_from_slice(&[0, (255.0 * (1.0 - v)) as u8, 0, 255]);
        }
    }
    l.density = Some(TextureInput::rgba8(Some(7), 64, 64, d));
    l
}

#[test]
fn renders_cloud_layers() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (640u32, 360u32);
    let scene = Scene::default();
    // looking up at the sky
    let cam = Camera::fly(Vec3::new(0.0, 0.0, 30.0), 0.0, 0.9);
    let opts = ViewOptions {
        show_grid: false,
        ..Default::default()
    };
    let target = r.create_target(w, h);
    r.render(&target, &cam, &scene, &opts);
    let base = r.read_pixels(&target);

    r.fx_mut().set_cloud_layers(&[dome()]);
    assert_eq!(r.fx().cloud_layer_count(), 1);
    r.fx_mut().set_clouds(CloudParams {
        enabled: true,
        colour: [1.0, 0.2, 0.1],
        scale: [2000.0, 2000.0, 1500.0],
        ..Default::default()
    });
    r.render(&target, &cam, &scene, &opts);
    let img = r.read_pixels(&target);
    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        let file = std::fs::File::create(format!("{dir}/clouds.png")).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&img).unwrap();
    }
    // the cloud colour is strongly red: count pixels that became redder than the sky
    let reddened = base
        .as_chunks::<4>()
        .0
        .iter()
        .zip(img.as_chunks::<4>().0.iter())
        .filter(|(a, b)| b[0] as i32 - a[0] as i32 > 25 && (b[0] as i32 - b[2] as i32) > 40)
        .count();
    assert!(
        reddened > 2000,
        "clouds should tint a large part of the sky ({reddened})"
    );
    // below the height trigger the layer disappears
    let mut layer = dome();
    layer.height_trigger = 5000.0;
    r.fx_mut().set_cloud_layers(&[layer]);
    r.render(&target, &cam, &scene, &opts);
    let hidden = r.read_pixels(&target);
    assert_eq!(hidden, base, "layer above the camera height must not draw");
    // disabled
    r.fx_mut().set_cloud_layers(&[dome()]);
    r.fx_mut().set_clouds(CloudParams {
        enabled: false,
        ..Default::default()
    });
    r.render(&target, &cam, &scene, &opts);
    assert_eq!(r.read_pixels(&target), base);
}
