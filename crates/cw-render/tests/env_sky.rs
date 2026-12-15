//! Renders the environment sky headless (noon and night) and checks the pixels.
//! Set `CW_RENDER_DUMP` to a directory to also write PNGs. Skips when no GPU adapter exists.

use cw_render::wgpu;
use cw_render::{Camera, Environment, Renderer, Scene, ViewOptions};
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

fn dump(name: &str, img: &[u8], w: u32, h: u32) {
    if let Ok(dir) = std::env::var("CW_RENDER_DUMP") {
        let file = std::fs::File::create(format!("{dir}/{name}.png")).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(img).unwrap();
    }
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

/// Camera yaw / pitch that look along `dir` (searches the camera's own convention).
fn look_at_dir(dir: Vec3) -> (f32, f32) {
    let pitch = dir.z.clamp(-1.0, 1.0).asin();
    let mut best = (0.0f32, -2.0f32);
    for i in 0..720 {
        let yaw = i as f32 * std::f32::consts::TAU / 720.0;
        let d = cw_render::camera::direction(yaw, pitch).dot(dir);
        if d > best.1 {
            best = (yaw, d);
        }
    }
    (best.0, pitch)
}

fn noon() -> Environment {
    Environment {
        sun_dir: Vec3::new(0.5, -0.7, 0.5).normalize(),
        light_dir: Vec3::new(0.5, -0.7, 0.5).normalize(),
        azimuth_east: Vec3::new(0.30, 0.46, 0.68),
        azimuth_west: Vec3::new(0.34, 0.5, 0.72),
        azimuth_transition: Vec3::new(0.40, 0.58, 0.80),
        azimuth_transition_pos: 0.5,
        zenith: Vec3::new(0.08, 0.24, 0.52),
        zenith_transition: Vec3::new(0.18, 0.36, 0.64),
        zenith_consts: [0.1, 0.4, 0.4, 0.6],
        sky_hdr: 1.0,
        sun_glow_colour: Vec3::new(1.0, 0.85, 0.6),
        sun_disc_colour: Vec3::new(1.0, 0.95, 0.8) * 4.0,
        sun_disc_size: 12.0,
        mie: [0.8, 0.9, 1.0],
        sun_influence_radius: 40.0,
        clouds: true,
        ..Default::default()
    }
}

#[test]
fn sky_dome_renders_day_and_night() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let (w, h) = (480u32, 320u32);
    let target = r.create_target(w, h);
    let scene = Scene::default();
    let opts = ViewOptions {
        show_grid: false,
        ..Default::default()
    };
    // looking north-east, slightly up, so the sun (towards +x -y) is near the view edge
    let mut cam = Camera::fly(Vec3::new(0.0, 0.0, 10.0), 0.6, 0.35);
    cam.fov_y = 1.5;

    r.set_environment(Some(noon()));
    r.render(&target, &cam, &scene, &opts);
    let day = r.read_pixels(&target);
    dump("env_day", &day, w, h);
    assert!(day.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    let top = px(&day, w, w / 2, 3);
    let bottom = px(&day, w, w / 2, h - 3);
    assert!(top[2] > top[0], "day sky is blue: {top:?}");
    assert_ne!(top, bottom, "gradient");

    // looking straight at the sun: the disc and glow are bright
    let (yaw, pitch) = look_at_dir(noon().sun_dir);
    let mut sun_cam = Camera::fly(Vec3::new(0.0, 0.0, 10.0), yaw, pitch);
    sun_cam.fov_y = 1.2;
    r.render(&target, &sun_cam, &scene, &opts);
    let sun = r.read_pixels(&target);
    dump("env_sun", &sun, w, h);
    let c = px(&sun, w, w / 2, h / 2);
    assert!(
        c[0] > 240 && c[1] > 220,
        "sun disc at the view centre: {c:?}"
    );

    // night: dark sky, moon above the horizon
    let mut night = noon();
    night.sun_dir = -Vec3::Z;
    night.light_dir = Vec3::new(0.0, 0.3, 0.9).normalize();
    night.moon_dir = Vec3::new(0.5, 0.7, 0.5).normalize();
    night.azimuth_east = Vec3::new(0.02, 0.03, 0.06);
    night.azimuth_west = night.azimuth_east;
    night.azimuth_transition = night.azimuth_east;
    night.zenith = Vec3::new(0.01, 0.02, 0.04);
    night.zenith_transition = night.zenith;
    night.sun_glow_colour = Vec3::ZERO;
    night.sun_disc_colour = Vec3::ZERO;
    night.clouds = false;
    r.set_environment(Some(night));
    r.render(&target, &cam, &scene, &opts);
    let dark = r.read_pixels(&target);
    dump("env_night", &dark, w, h);
    let (yaw, pitch) = look_at_dir(Vec3::new(0.5, 0.7, 0.5).normalize());
    let moon_cam = Camera::fly(Vec3::new(0.0, 0.0, 10.0), yaw, pitch);
    r.render(&target, &moon_cam, &scene, &opts);
    let moon = r.read_pixels(&target);
    dump("env_moon", &moon, w, h);
    let c = px(&moon, w, w / 2, h / 2);
    assert!(c[0] > 100, "moon disc at the view centre: {c:?}");
    let lum = |p: [u8; 4]| p[0] as u32 + p[1] as u32 + p[2] as u32;
    assert!(lum(px(&dark, w, w / 2, 3)) < lum(px(&day, w, w / 2, 3)) / 2);

    // removing the environment restores the default sky
    r.set_environment(None);
    r.render(&target, &cam, &scene, &opts);
    let def = r.read_pixels(&target);
    assert_ne!(def, day);
}
