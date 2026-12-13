//! Real data frame time benchmark of the world view (`GTA_FOLDER` or the settings' game folder;
//! run with `cargo test --release -p codewalker perf_bench -- --ignored --nocapture`).
//!
//! Runs the app's own pipeline headless: a real [`WorldView`] with the user's settings
//! (`%APPDATA%/codewalker-rs/settings.json`, not written back) drawn through `WorldView::ui` inside
//! an egui frame, the renderer on a headless wgpu device with an egui `RenderState` (so the
//! viewport registers its image with egui like in the app), and egui's own tessellation and paint
//! pass into an offscreen window-sized texture. Every frame waits for the GPU at the end, so
//! "frame wall" is the time one frame really takes on this machine.
//!
//! Phases:
//! 1. **cold flight**: a downtown flight (Legion Square -> Pillbox Hill -> Alta St -> Vinewood Blvd)
//!    at a fixed speed per frame, streaming as it goes;
//! 2. **warm flight**: the same path again (models and files mostly resident);
//! 3. **photos**: fixed cameras, each settled until nothing is converting or loading, rendered
//!    with frozen time (and the eye adaptation fully converged) and written as PNG to
//!    `CW_BENCH_DIR` (default: no PNGs).
//!
//! For each flight it prints the median and 95th percentile of every CPU section of the world
//! view, of the renderer's CPU sections, of every GPU pass (timestamp queries), of egui and of the
//! whole frame, plus the draw counters. `CW_BENCH_TAG` names the summary file written to
//! `CW_BENCH_DIR`. `bench_compare_png` compares two PNG folders pixel by pixel.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cw_render::{Renderer, egui, egui_wgpu, wgpu};
use glam::Vec3;

use super::{State, WorldView};
use crate::settings::Settings;
use crate::toasts::Toasts;

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// One frame's numbers, by name.
type Rec = Vec<(String, f64)>;

struct Bench {
    ctx: egui::Context,
    rs: egui_wgpu::RenderState,
    renderer: Renderer,
    world: WorldView,
    settings: Settings,
    toasts: Toasts,
    mgr: Arc<cw_rpf::RpfManager>,
    time: f64,
    size: [u32; 2],
    egui_view: wgpu::TextureView,
}

impl Bench {
    fn new() -> Option<Self> {
        let settings = Settings::load();
        let folder = std::env::var("GTA_FOLDER")
            .ok()
            .map(std::path::PathBuf::from)
            .or_else(|| settings.game_folder.clone())?;
        // name tables, as the app registers them at start-up
        cw_meta::register_meta_names();
        cw_resource::shader::register_shader_param_names();
        crate::convert::register_shader_names();
        let keys =
            crate::game::load_keys(&folder, settings.gen9, &settings.key_cache_path()).ok()?;
        let opts = cw_rpf::manager::RpfManagerOptions {
            gen9: settings.gen9,
            enable_mods: settings.enable_mods,
            keys: Some(keys),
            build_jenk_index: true,
            extended_jenk_index: true,
            ..Default::default()
        };
        let t = Instant::now();
        let mgr = Arc::new(cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).ok()?);
        println!(
            "game: {} archives in {:.1}s",
            mgr.all_rpfs.len(),
            t.elapsed().as_secs_f32()
        );

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .ok()?;
        let info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: cw_render::optional_features() & adapter.features(),
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: 8192,
                ..Default::default()
            },
            ..Default::default()
        }))
        .ok()?;
        println!(
            "adapter: {} ({:?}), timestamps: {}",
            info.name,
            info.backend,
            device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
        );
        let size = std::env::var("CW_BENCH_SIZE")
            .ok()
            .and_then(|s| {
                let (w, h) = s.split_once('x')?;
                Some([w.parse().ok()?, h.parse().ok()?])
            })
            .unwrap_or([1400u32, 860u32]);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let er = egui_wgpu::Renderer::new(&device, format, Default::default());
        let rs = egui_wgpu::RenderState {
            adapter,
            available_adapters: Vec::new(),
            instance,
            device: device.clone(),
            queue,
            target_format: format,
            renderer: Arc::new(egui::mutex::RwLock::new(er)),
        };
        let renderer = Renderer::new(&rs);
        let egui_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bench window"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let egui_view = egui_tex.create_view(&Default::default());
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Dark);
        let mut world = WorldView::default();
        world.options.lod_mult = settings.lod_multiplier.clamp(0.1, 5.0);
        Some(Self {
            ctx,
            rs,
            renderer,
            world,
            settings,
            toasts: Toasts::default(),
            mgr,
            time: 0.0,
            size,
            egui_view,
        })
    }

    /// One app frame: the world view UI (which renders the scene), egui tessellation and paint,
    /// then wait for the GPU. `dt` = 0 freezes time.
    fn frame(&mut self, dt: f64) -> Rec {
        let t0 = Instant::now();
        self.time += dt;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.size[0] as f32, self.size[1] as f32),
            )),
            time: Some(self.time),
            predicted_dt: dt as f32,
            ..Default::default()
        };
        let Self {
            ctx,
            renderer,
            world,
            mgr,
            settings,
            toasts,
            ..
        } = self;
        let out = ctx.run_ui(input, |ui| {
            world.ui(
                ui,
                Some(&mut *renderer),
                Some(mgr.clone()),
                1,
                settings,
                toasts,
            )
        });
        let t_ui = t0.elapsed();
        let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let t_tess = t0.elapsed();
        {
            let dev = &self.rs.device;
            let queue = &self.rs.queue;
            let mut er = self.rs.renderer.write();
            for (id, deltas) in &out.textures_delta.set {
                for d in deltas {
                    er.update_texture(dev, queue, *id, d);
                }
            }
            let sd = egui_wgpu::ScreenDescriptor {
                size_in_pixels: self.size,
                pixels_per_point: out.pixels_per_point,
            };
            let mut enc = dev.create_command_encoder(&Default::default());
            let cmds = er.update_buffers(dev, queue, &mut enc, &prims, &sd);
            {
                let mut pass = enc
                    .begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("bench egui"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &self.egui_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    })
                    .forget_lifetime();
                er.render(&mut pass, &prims, &sd);
            }
            queue.submit(cmds.into_iter().chain(Some(enc.finish())));
            for id in &out.textures_delta.free {
                er.free_texture(id);
            }
        }
        let t_paint = t0.elapsed();
        let _ = self.rs.device.poll(wgpu::PollType::wait_indefinitely());
        let t_wall = t0.elapsed();

        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let mut r: Rec = Vec::with_capacity(64);
        let p = &self.world.prof;
        for (n, v) in &p.world {
            r.push((format!("world: {n}"), *v as f64));
        }
        r.push((
            "world: TOTAL".into(),
            p.world.iter().map(|x| x.1 as f64).sum(),
        ));
        let tm = &self.renderer.timings;
        for (n, v) in &tm.cpu {
            r.push((format!("render cpu: {n}"), *v as f64));
        }
        r.push(("render cpu: TOTAL".into(), tm.cpu_total as f64));
        for (n, v) in &tm.gpu {
            r.push((format!("gpu: {n}"), *v as f64));
        }
        if !tm.gpu.is_empty() {
            r.push(("gpu: TOTAL (scene)".into(), tm.gpu_total as f64));
        }
        r.push(("egui: ui pass (incl. world)".into(), ms(t_ui)));
        r.push(("egui: tessellate".into(), ms(t_tess - t_ui)));
        r.push(("egui: paint (cpu)".into(), ms(t_paint - t_tess)));
        r.push(("frame: cpu".into(), ms(t_paint)));
        r.push(("frame: wall (cpu + gpu wait)".into(), ms(t_wall)));
        let d = &self.renderer.stats;
        let u = &p.uploads;
        for (n, v) in [
            ("count: instances drawn", d.instances_drawn as f64),
            ("count: draw calls", d.draw_calls as f64),
            ("count: shadow draw calls", d.shadow_draw_calls as f64),
            ("count: gbuffer draw calls", d.gbuffer_draw_calls as f64),
            ("count: deferred lights", d.deferred_lights as f64),
            (
                "count: deferred lights (all)",
                self.renderer.deferred_lights().len() as f64,
            ),
            ("count: triangles (k)", d.triangles as f64 / 1000.0),
            (
                "count: shadow triangles (k)",
                d.shadow_triangles as f64 / 1000.0,
            ),
            ("count: pipeline sets", d.pipeline_sets as f64),
            ("count: bind group sets", d.bind_group_sets as f64),
            ("count: buffer sets", d.buffer_sets as f64),
            ("count: models uploaded", u.models as f64),
            ("count: textures uploaded", u.textures as f64),
            ("count: upload ms", u.ms as f64),
            ("count: converting", self.world.jobs.len() as f64),
        ] {
            r.push((n.into(), v));
        }
        r
    }

    fn busy(&self) -> bool {
        if !self.world.jobs.is_empty()
            || !self.world.ready.is_empty()
            || self.world.fx.lights_busy()
        {
            return true;
        }
        match &self.world.state {
            State::Ready { cache, world } => cache.stats().pending > 0 || world.is_building(),
            _ => true,
        }
    }

    /// Put the camera eye at `pos` looking along `yaw` / `pitch`, without smoothing.
    fn place(&mut self, pos: Vec3, yaw: f32, pitch: f32) {
        let c = &mut self.world.viewport.camera;
        c.distance = 1.0;
        c.target_distance = 1.0;
        c.yaw = yaw;
        c.target_yaw = yaw;
        c.pitch = pitch;
        c.target_pitch = pitch;
        c.snap();
        c.target = pos + cw_render::camera::direction(yaw, pitch) * c.distance;
        c.snap();
    }
}

/// Downtown flight: `(eye, yaw)` every `step` metres, looking along the path.
fn flight(step: f32) -> Vec<(Vec3, f32)> {
    let pts = [
        Vec3::new(195.0, -935.0, 55.0),
        Vec3::new(60.0, -750.0, 57.0),
        Vec3::new(240.0, -650.0, 55.0),
        Vec3::new(260.0, -300.0, 70.0),
        Vec3::new(300.0, 0.0, 95.0),
        Vec3::new(300.0, 180.0, 129.0),
    ];
    let mut out = Vec::new();
    for w in pts.windows(2) {
        let d = w[1] - w[0];
        // yaw 0 looks north (+y), positive yaw turns left (towards -x)
        let yaw = (-d.x).atan2(d.y);
        let n = (d.length() / step).ceil().max(1.0) as usize;
        for i in 0..n {
            out.push((w[0] + d * (i as f32 / n as f32), yaw));
        }
    }
    out
}

/// Photo cameras: `(label, eye, yaw, pitch)`.
fn photo_cams(user: Option<[f32; 3]>) -> Vec<(&'static str, Vec3, f32, f32)> {
    use std::f32::consts::FRAC_PI_2;
    let mut v = vec![
        (
            "legion_street",
            Vec3::new(200.0, -900.0, 36.0),
            FRAC_PI_2,
            -0.15,
        ),
        ("pillbox_facade", Vec3::new(30.0, -800.0, 70.0), 0.9, -0.1),
        (
            "downtown_high",
            Vec3::new(150.0, -1000.0, 160.0),
            0.3,
            -0.45,
        ),
        (
            "vinewood_street",
            Vec3::new(300.0, 180.0, 112.0),
            2.8,
            -0.15,
        ),
        ("legion_top", Vec3::new(195.0, -935.0, 110.0), 0.0, -1.45),
    ];
    if let Some(p) = user {
        v.push(("user_camera", Vec3::from_array(p), 0.0, -0.35));
    }
    v
}

/// `(median, p95, p99, max)` of a list.
fn stats_of(v: &mut [f64]) -> (f64, f64, f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0, 0.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.95), at(0.99), v[v.len() - 1])
}

/// Print and return the summary table of a phase.
fn summarize(name: &str, recs: &[Rec]) -> String {
    let mut order: Vec<String> = Vec::new();
    let mut vals: HashMap<String, Vec<f64>> = HashMap::new();
    for r in recs {
        for (k, v) in r {
            if !vals.contains_key(k) {
                order.push(k.clone());
            }
            vals.entry(k.clone()).or_default().push(*v);
        }
    }
    let mut s = format!(
        "\n== {name}: {} frames\n{:<44} {:>9} {:>9} {:>9} {:>9}\n",
        recs.len(),
        "section",
        "median",
        "p95",
        "p99",
        "max"
    );
    for k in &order {
        let v = vals.get_mut(k).expect("key");
        // sections that do not run every frame count as 0 in the frames without them
        v.resize(recs.len(), 0.0);
        let (m, p, p99, mx) = stats_of(v);
        s.push_str(&format!("{k:<44} {m:>9.2} {p:>9.2} {p99:>9.2} {mx:>9.2}\n"));
    }
    let mut wall: Vec<f64> = recs
        .iter()
        .filter_map(|r| {
            r.iter()
                .find(|(k, _)| k == "frame: wall (cpu + gpu wait)")
                .map(|x| x.1)
        })
        .collect();
    let (m, p, p99, mx) = stats_of(&mut wall);
    let mean = wall.iter().sum::<f64>() / wall.len().max(1) as f64;
    // hitches: frames over twice the median
    let hitches = wall.iter().filter(|&&w| w > 2.0 * m).count();
    s.push_str(&format!(
        "fps (serial cpu + gpu): median {:.1}, p95 frame {:.1} ms, mean {:.1} fps\n\
         hitches: p99 frame {:.1} ms, worst frame {:.1} ms, {} frames over 2x the median\n",
        1000.0 / m.max(1e-3),
        p,
        1000.0 / mean.max(1e-3),
        p99,
        mx,
        hitches
    ));
    print!("{s}");
    s
}

#[test]
#[ignore = "needs GTA_FOLDER (or the settings' game folder) and a GPU"]
fn perf_bench() {
    let Some(mut b) = Bench::new() else {
        println!("no game folder / GPU: skipped");
        return;
    };
    let dir = std::env::var("CW_BENCH_DIR").ok();
    let tag = std::env::var("CW_BENCH_TAG").unwrap_or_else(|_| "run".into());
    println!(
        "settings: shadows {} hdr {} deferred {} anisotropic {} lod mult {} wait for children {} hd textures {} size {:?}",
        b.settings.world_panel.shadows,
        b.settings.world_panel.hdr,
        b.settings.world_panel.deferred,
        b.settings.world_panel.anisotropic,
        b.settings.lod_multiplier,
        b.settings.world_panel.wait_for_children,
        b.settings.world_panel.hd_textures,
        b.size
    );
    // load the world and the environment
    let t = Instant::now();
    loop {
        b.frame(0.0);
        if matches!(b.world.state, State::Ready { .. }) && b.renderer.environment().is_some() {
            break;
        }
        assert!(
            !matches!(b.world.state, State::Failed(_)),
            "world failed to load"
        );
        assert!(t.elapsed().as_secs() < 600, "world did not load");
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("world ready in {:.1}s", t.elapsed().as_secs_f32());
    // freeze the effect animation time so the photos are reproducible
    b.renderer.fx_mut().options.time = Some(10.0);
    // CW_BENCH_HOUR: game hour (default the app's 12:00); CW_BENCH_DEFERRED=0 / 1: override the
    // "Deferred shading" setting (in memory only)
    if let Some(h) = std::env::var("CW_BENCH_HOUR")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
    {
        b.world.options.hour = h;
    }
    if let Ok(v) = std::env::var("CW_BENCH_DEFERRED") {
        b.world.env.options.deferred = v != "0";
    }
    // CW_BENCH_RENDER_MODE: index of the "Render mode" combo (2 = vertex normals, 4 = vertex
    // colour 1 ...; in memory only)
    if let Some(m) = std::env::var("CW_BENCH_RENDER_MODE")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        b.world.panel.opts.render_mode = m;
    }
    // CW_BENCH_GPU_UNLIMITED=1: no GPU memory limits (no evictions, renders compare with runs
    // from before the limits existed)
    if std::env::var("CW_BENCH_GPU_UNLIMITED").is_ok_and(|v| v != "0") {
        b.world.gpu.unlimited = true;
    }
    println!(
        "hour {} deferred {}",
        b.world.options.hour, b.world.env.options.deferred
    );
    let step: f32 = std::env::var("CW_BENCH_STEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.5);
    let path = flight(step);
    let pitch = -0.2;
    let mut report = String::new();
    // settle at the start so both flights begin from the same state
    b.place(path[0].0, path[0].1, pitch);
    for _ in 0..2000 {
        b.frame(0.0);
        if !b.busy() {
            break;
        }
    }
    // CW_BENCH_SETTINGS: cost of the expensive settings on a static view (in memory only, the
    // settings file is not changed)
    if std::env::var_os("CW_BENCH_SETTINGS").is_some() {
        settings_cost(&mut b);
        return;
    }
    // CW_BENCH_PHOTOS_ONLY: just the photos (image comparisons)
    let phases: &[&str] = if std::env::var_os("CW_BENCH_PHOTOS_ONLY").is_some() {
        &[]
    } else {
        &["cold flight", "warm flight"]
    };
    for &phase in phases {
        let mut recs = Vec::with_capacity(path.len());
        let t = Instant::now();
        for &(p, yaw) in &path {
            b.place(p, yaw, pitch);
            recs.push(b.frame(1.0 / 60.0));
        }
        println!(
            "{phase}: {} frames in {:.1}s",
            recs.len(),
            t.elapsed().as_secs_f32()
        );
        report.push_str(&summarize(phase, &recs));
    }
    // photos with frozen time
    let user = b.settings.world_camera;
    // CW_BENCH_PHOTO=label: only that photo
    let only = std::env::var("CW_BENCH_PHOTO").ok();
    for (label, pos, yaw, pitch) in photo_cams(user) {
        if only.as_deref().is_some_and(|o| o != label) {
            continue;
        }
        b.place(pos, yaw, pitch);
        let mut quiet = 0;
        let mut n = 0;
        while n < 3000 && quiet < 8 {
            b.frame(0.0);
            n += 1;
            if b.busy() {
                quiet = 0;
            } else {
                quiet += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        // eye adaptation: one frame after a pause of more than 1 / LUM_BLEND_SPEED seconds
        // takes the luminance of the frame unchanged
        b.frame(0.0);
        std::thread::sleep(Duration::from_millis(700));
        let rec = b.frame(0.0);
        let get = |k: &str| rec.iter().find(|x| x.0 == k).map_or(0.0, |x| x.1);
        let line = format!(
            "photo {label}: {n} frames to settle, {} instances, {} draws ({} shadow), wall {:.1} ms, gpu {:.1} ms",
            get("count: instances drawn"),
            get("count: draw calls"),
            get("count: shadow draw calls"),
            get("frame: wall (cpu + gpu wait)"),
            get("gpu: TOTAL (scene)")
        );
        println!("{line}");
        report.push_str(&line);
        report.push('\n');
        // CW_BENCH_PHOTO_FRAMES=n: median of every gpu / render cpu / count line over n more
        // frames at the settled view (per pass costs at a fixed camera)
        let extra: usize = std::env::var("CW_BENCH_PHOTO_FRAMES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if extra > 0 {
            let mut keys: Vec<(String, Vec<f64>)> = Vec::new();
            for _ in 0..extra {
                for (k, v) in b.frame(0.0) {
                    match keys.iter_mut().find(|x| x.0 == k) {
                        Some(e) => e.1.push(v),
                        None => keys.push((k, vec![v])),
                    }
                }
            }
            for (k, mut v) in keys {
                if !(k.starts_with("gpu:")
                    || k.starts_with("render cpu:")
                    || k.starts_with("count:"))
                {
                    continue;
                }
                v.sort_by(f64::total_cmp);
                let l = format!("  {label} {k:<40} {:9.2}", v[v.len() / 2]);
                println!("{l}");
                report.push_str(&l);
                report.push('\n');
            }
        }
        if let (Some(d), Some(t)) = (&dir, b.world.viewport.target()) {
            let px = b.renderer.read_pixels(t);
            let p = format!("{d}/{label}.png");
            image::save_buffer(&p, &px, t.width, t.height, image::ColorType::Rgba8).expect("png");
        }
    }
    if let Some(d) = &dir {
        let p = format!("{d}/summary_{tag}.txt");
        std::fs::write(&p, &report).expect("summary");
        println!("wrote {p}");
    }
}

/// Frame cost with single settings switched off, on the `pillbox_facade` view: blocks of frames
/// per variant, interleaved over several rounds so slow clock changes affect all alike.
fn settings_cost(b: &mut Bench) {
    let (_, pos, yaw, pitch) = photo_cams(None)
        .into_iter()
        .find(|c| c.0 == "pillbox_facade")
        .expect("cam");
    b.place(pos, yaw, pitch);
    for _ in 0..3000 {
        b.frame(0.0);
        if !b.busy() {
            break;
        }
    }
    type Set = fn(&mut WorldView, bool);
    let variants: [(&str, Set); 5] = [
        ("all on (user settings)", |_, _| {}),
        ("shadows off", |w, on| w.env.options.shadows = on),
        ("deferred off", |w, on| w.env.options.deferred = on),
        ("hdr off", |w, on| w.env.options.hdr = on),
        ("anisotropic off", |w, on| w.panel.opts.anisotropic = on),
    ];
    let keys = [
        "frame: cpu",
        "render cpu: finish",
        "gpu: TOTAL (scene)",
        "frame: wall (cpu + gpu wait)",
        "count: draw calls",
    ];
    let mut res: Vec<Vec<Vec<f64>>> = vec![vec![Vec::new(); keys.len()]; variants.len()];
    for _round in 0..4 {
        for (vi, (_, set)) in variants.iter().enumerate() {
            set(&mut b.world, false);
            for f in 0..30 {
                let rec = b.frame(0.0);
                if f >= 6 {
                    for (ki, k) in keys.iter().enumerate() {
                        let v = rec.iter().find(|x| x.0 == *k).map_or(0.0, |x| x.1);
                        res[vi][ki].push(v);
                    }
                }
            }
            set(&mut b.world, true);
        }
    }
    println!(
        "{:<26}{:>10}{:>10}{:>10}{:>10}{:>10}",
        "variant", "cpu", "finish", "gpu", "wall", "draws"
    );
    for (vi, (name, _)) in variants.iter().enumerate() {
        let med = |v: &mut Vec<f64>| {
            v.sort_by(|a, b| a.total_cmp(b));
            v[v.len() / 2]
        };
        let m: Vec<f64> = res[vi].iter_mut().map(med).collect();
        println!(
            "{:<26}{:>10.2}{:>10.2}{:>10.2}{:>10.2}{:>10.0}",
            name, m[0], m[1], m[2], m[3], m[4]
        );
    }
}

/// Pixel comparison of the PNGs of two benchmark runs (`CW_PNG_A`, `CW_PNG_B`; diff images go
/// to `CW_PNG_B/diff_<name>.png`, differences scaled by 8).
#[test]
#[ignore = "compares two perf_bench PNG folders"]
fn bench_compare_png() {
    let (Ok(a), Ok(b)) = (std::env::var("CW_PNG_A"), std::env::var("CW_PNG_B")) else {
        return;
    };
    let mut names: Vec<_> = std::fs::read_dir(&a)
        .expect("dir a")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".png") && !n.starts_with("diff_"))
        .collect();
    names.sort();
    for n in names {
        let (Ok(ia), Ok(ib)) = (
            image::open(format!("{a}/{n}")),
            image::open(format!("{b}/{n}")),
        ) else {
            println!("{n}: missing in one folder");
            continue;
        };
        let (ia, ib) = (ia.to_rgba8(), ib.to_rgba8());
        if ia.dimensions() != ib.dimensions() {
            println!("{n}: sizes differ");
            continue;
        }
        let (mut diff, mut over8, mut max, mut sum) = (0usize, 0usize, 0u8, 0u64);
        let mut img = image::RgbaImage::new(ia.width(), ia.height());
        for (x, y, pa) in ia.enumerate_pixels() {
            let pb = ib.get_pixel(x, y);
            let d = (0..3).map(|c| pa[c].abs_diff(pb[c])).max().unwrap_or(0);
            if d > 0 {
                diff += 1;
            }
            if d > 8 {
                over8 += 1;
            }
            max = max.max(d);
            sum += d as u64;
            let v = d.saturating_mul(8);
            img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
        }
        let total = (ia.width() * ia.height()) as f64;
        println!(
            "{n}: {diff} pixels differ ({:.3}%), {over8} by more than 8 ({:.3}%), max {max}, mean {:.4}",
            diff as f64 * 100.0 / total,
            over8 as f64 * 100.0 / total,
            sum as f64 / total
        );
        img.save(format!("{b}/diff_{n}")).expect("diff png");
    }
}

/// Long flight over the whole map (downtown -> Vinewood hills -> Sandy Shores -> Paleto Bay and
/// back) that logs the GPU memory the renderer counted, to check the GPU cache limits
/// (`gpu_budget.rs`): run with
/// `cargo test --release -p codewalker gpu_memory_flight -- --ignored --nocapture`.
/// `CW_GPU_LEGACY=1` turns the limits off (the behaviour before they existed: models only evicted
/// by count, textures never freed), `CW_MEM_STEP` is the metres per frame (default 3),
/// `CW_MEM_GEO_MB` / `CW_MEM_TEX_MB` override the limits (in memory only).
#[test]
#[ignore = "needs GTA_FOLDER (or the settings' game folder) and a GPU, runs for minutes"]
fn gpu_memory_flight() {
    let Some(mut b) = Bench::new() else {
        println!("no game folder / GPU: skipped");
        return;
    };
    let legacy = std::env::var("CW_GPU_LEGACY").is_ok_and(|v| v != "0");
    b.world.gpu.unlimited = legacy;
    for (var, set) in [
        (
            "CW_MEM_GEO_MB",
            (|s: &mut Settings, v| s.gpu_geometry_cache_mb = v) as fn(&mut Settings, u32),
        ),
        ("CW_MEM_TEX_MB", |s, v| s.gpu_texture_cache_mb = v),
    ] {
        if let Some(v) = std::env::var(var).ok().and_then(|v| v.parse().ok()) {
            set(&mut b.settings, v);
        }
    }
    let t = Instant::now();
    loop {
        b.frame(0.0);
        if matches!(b.world.state, State::Ready { .. }) && b.renderer.environment().is_some() {
            break;
        }
        assert!(
            !matches!(b.world.state, State::Failed(_)),
            "world failed to load"
        );
        assert!(t.elapsed().as_secs() < 600, "world did not load");
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("world ready in {:.1}s", t.elapsed().as_secs_f32());
    let step: f32 = std::env::var("CW_MEM_STEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3.0);
    let way = [
        Vec3::new(195.0, -935.0, 60.0),
        Vec3::new(500.0, 800.0, 260.0),
        Vec3::new(1850.0, 3700.0, 110.0),
        Vec3::new(-150.0, 6300.0, 110.0),
    ];
    let mut pts: Vec<Vec3> = way.to_vec();
    pts.extend(way.iter().rev().skip(1));
    let mut path: Vec<(Vec3, f32)> = Vec::new();
    for w in pts.windows(2) {
        let d = w[1] - w[0];
        let yaw = (-d.x).atan2(d.y);
        let n = (d.length() / step).ceil().max(1.0) as usize;
        for i in 0..n {
            path.push((w[0] + d * (i as f32 / n as f32), yaw));
        }
    }
    println!(
        "{} frames, {} m per frame, limits {}",
        path.len(),
        step,
        if legacy {
            "OFF (legacy)".to_string()
        } else {
            format!(
                "geometry {} MB, texture {} MB",
                b.settings.gpu_geometry_cache_mb, b.settings.gpu_texture_cache_mb
            )
        }
    );
    println!(
        "{:>6} {:>8} {:>8} {:>6} {:>6} {:>9} {:>6} {:>9} {:>6} {:>6} {:>8} {:>8} {:>5}",
        "frame",
        "x",
        "y",
        "slots",
        "models",
        "geomMB",
        "texs",
        "texMB",
        "idle",
        "drawn",
        "evicted",
        "texevict",
        "oom"
    );
    let mb = |v: u64| v as f64 / 1048576.0;
    let (mut peak_geo, mut peak_tex, mut peak_total, mut peak_models, mut peak_texs) =
        (0u64, 0u64, 0u64, 0usize, 0usize);
    let mut peak_at = 0usize;
    let mut series: Vec<(usize, u64)> = Vec::new();
    let t = Instant::now();
    for (i, &(p, yaw)) in path.iter().enumerate() {
        b.place(p, yaw, -0.2);
        let rec = b.frame(1.0 / 60.0);
        let m = b.renderer.gpu_memory();
        peak_geo = peak_geo.max(m.model_bytes);
        peak_tex = peak_tex.max(m.texture_bytes);
        peak_models = peak_models.max(m.models);
        peak_texs = peak_texs.max(m.textures);
        if m.total() > peak_total {
            peak_total = m.total();
            peak_at = i;
        }
        if i % 100 == 0 || i + 1 == path.len() {
            series.push((i, m.total()));
            let drawn = rec
                .iter()
                .find(|x| x.0 == "count: instances drawn")
                .map_or(0.0, |x| x.1);
            println!(
                "{:>6} {:>8.0} {:>8.0} {:>6} {:>6} {:>9.1} {:>6} {:>9.1} {:>6} {:>6.0} {:>8} {:>8} {:>5}",
                i,
                p.x,
                p.y,
                b.world.slots.len(),
                m.models,
                mb(m.model_bytes),
                m.textures,
                mb(m.texture_bytes),
                m.idle_textures,
                drawn,
                b.world.gpu.models_evicted,
                m.textures_evicted,
                m.oom_events
            );
        }
    }
    let m = b.renderer.gpu_memory();
    println!(
        "flight: {} frames in {:.0}s",
        path.len(),
        t.elapsed().as_secs_f32()
    );
    println!(
        "PEAK geometry {:.0} MB, textures {:.0} MB, total {:.0} MB (frame {peak_at}), models {peak_models}, textures {peak_texs}",
        mb(peak_geo),
        mb(peak_tex),
        mb(peak_total)
    );
    println!(
        "END  geometry {:.0} MB, textures {:.0} MB, models {}, textures {}, evicted {} models ({:.0} MB), {} textures ({:.0} MB), oom {}",
        mb(m.model_bytes),
        mb(m.texture_bytes),
        m.models,
        m.textures,
        b.world.gpu.models_evicted,
        mb(b.world.gpu.model_bytes_evicted),
        m.textures_evicted,
        mb(m.texture_bytes_evicted),
        m.oom_events
    );
    // growth: the total at the end of the first and the last third of the flight
    let third = series.len() / 3;
    let avg = |s: &[(usize, u64)]| s.iter().map(|x| x.1).sum::<u64>() / s.len().max(1) as u64;
    println!(
        "mean total: first third {:.0} MB, middle {:.0} MB, last third {:.0} MB",
        mb(avg(&series[..third])),
        mb(avg(&series[third..2 * third])),
        mb(avg(&series[2 * third..]))
    );
    assert_eq!(m.oom_events, 0, "uploads ran out of GPU memory");
    if !legacy {
        // in use models may go over a limit for a moment, never by much
        let geo = b.world.gpu.geometry_limit();
        let tex = b.world.gpu.texture_limit();
        assert!(peak_geo < geo + geo / 4, "geometry {peak_geo} over {geo}");
        assert!(peak_tex < tex + tex / 4, "textures {peak_tex} over {tex}");
    }
}
