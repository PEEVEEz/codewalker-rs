//! `codewalker --render <json>`: draw the world view or the model viewer into a PNG without a
//! window, with the app's own renderer and settings (used by the MCP `render` tool).
//!
//! The request is one JSON object:
//!
//! ```json
//! {"mode": "world", "target": [x, y, z], "distance": 15, "heading": 0, "pitch": -20,
//!  "hour": 13, "width": 1280, "height": 720, "out": "C:\\shot.png", "max_seconds": 120}
//! {"mode": "model", "file": "x64e.rpf\\levels\\gta5\\vehicles.rpf\\adder.yft",
//!  "heading": 135, "pitch": -15, "zoom": 1.0, "out": "C:\\adder.png"}
//! {"mode": "vehicle", "name": "adder", "out": "C:\\adder.png"}
//! {"mode": "ped", "name": "a_m_y_hipster_01", "out": "C:\\ped.png"}
//! {"mode": "thumbs", "kind": "vehicles", "names": ["adder", "zentorno"], "force": false}
//! ```
//!
//! `vehicle` / `ped` draw like the Vehicles / Peds windows (paint, assembled components);
//! `thumbs` makes the object browser's pictures that are missing, where the browser keeps them.
//! `game` overrides the game folder of the settings. One JSON line is printed on success, the
//! error on stderr (exit code 1) otherwise.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use cw_render::{Renderer, wgpu};
use cw_rpf::{RpfManager, RpfManagerOptions};
use serde::Deserialize;
use serde_json::json;

use crate::filetype::FileSource;
use crate::settings::{Settings, validate_game_folder};
use crate::viewers::OpenCtx;
use crate::viewers::model::ModelViewer;

/// Camera of a render: heading (GTA heading in degrees: 0 north, 90 west), pitch in degrees
/// (negative looks down), distance to the target (world) or zoom of the framing (model).
#[derive(Clone, Debug)]
pub struct ShotView {
    /// Heading in degrees.
    pub heading: Option<f32>,
    /// Pitch in degrees.
    pub pitch: Option<f32>,
    /// World: metres from the target.
    pub distance: f32,
    /// Model: multiplier of the distance the viewer frames the model at.
    pub zoom: f32,
    /// Time of day in hours.
    pub hour: Option<f32>,
}

#[derive(Deserialize)]
struct Request {
    mode: String,
    out: Option<PathBuf>,
    /// `vehicle` / `ped`: the spawn name.
    name: Option<String>,
    /// `thumbs`: objects, vehicles or peds.
    kind: Option<String>,
    /// `thumbs`: the names.
    #[serde(default)]
    names: Vec<String>,
    /// `thumbs`: redraw the saved pictures too.
    #[serde(default)]
    force: bool,
    game: Option<PathBuf>,
    target: Option<[f32; 3]>,
    file: Option<String>,
    heading: Option<f32>,
    pitch: Option<f32>,
    distance: Option<f32>,
    zoom: Option<f32>,
    hour: Option<f32>,
    width: Option<u32>,
    height: Option<u32>,
    max_seconds: Option<f32>,
}

/// Run a `--render` request; the process exit code.
pub fn run(arg: &str) -> i32 {
    match render(arg) {
        Ok(v) => {
            println!("{v}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn renderer() -> Result<Renderer, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .map_err(|e| format!("no GPU adapter: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("cw headless"),
        required_features: cw_render::optional_features() & adapter.features(),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .map_err(|e| format!("GPU device: {e}"))?;
    Ok(Renderer::from_device(device, queue))
}

fn open_game(settings: &Settings) -> Result<Arc<RpfManager>, String> {
    let folder = settings
        .game_folder
        .clone()
        .ok_or("no game folder (set it in the app or pass \"game\")")?;
    validate_game_folder(&folder)?;
    let gen9 = settings.gen9;
    cw_resource::gen9::set_output_gen9(gen9);
    let cache = settings.key_cache_path();
    let keys = crate::game::load_keys(&folder, gen9, &cache)?;
    let opts = RpfManagerOptions {
        gen9,
        enable_mods: settings.enable_mods,
        keys: Some(keys),
        key_cache: Some(cache),
        build_jenk_index: true,
        extended_jenk_index: true,
        ..Default::default()
    };
    let mgr = RpfManager::init_with_progress(&folder, &opts, &|_| {})
        .map_err(|e| format!("scanning {}: {e}", folder.display()))?;
    Ok(Arc::new(mgr))
}

fn render(arg: &str) -> Result<serde_json::Value, String> {
    let t0 = Instant::now();
    let req: Request = serde_json::from_str(arg).map_err(|e| format!("bad request: {e}"))?;
    let w = req.width.unwrap_or(1280).clamp(64, 3840);
    let h = req.height.unwrap_or(720).clamp(64, 2160);
    let mut settings = Settings::load();
    if let Some(g) = req.game.clone() {
        settings.game_folder = Some(g);
    }
    cw_meta::register_meta_names();
    cw_resource::shader::register_shader_param_names();
    crate::convert::register_shader_names();
    let mgr = open_game(&settings)?;
    let mut r = renderer()?;
    let view = ShotView {
        heading: req.heading,
        pitch: req.pitch,
        distance: req.distance.unwrap_or(15.0),
        zoom: req.zoom.unwrap_or(1.0),
        hour: req.hour,
    };
    if req.mode == "thumbs" {
        let kind = req
            .kind
            .as_deref()
            .and_then(crate::objects::headless::kind_of)
            .ok_or("thumbs needs \"kind\": objects, vehicles or peds")?;
        let pictures = crate::objects::headless::make_pictures(
            &mut r, &mgr, &settings, kind, &req.names, req.force,
        );
        return Ok(json!({
            "pictures": pictures,
            "seconds": (t0.elapsed().as_secs_f32() * 10.0).round() / 10.0,
        }));
    }
    let out_path = req.out.clone().ok_or("a picture needs \"out\"")?;
    let (pixels, info) = match req.mode.as_str() {
        "world" => {
            let t = req
                .target
                .ok_or("world renders need \"target\": [x, y, z]")?;
            let s = crate::world::headless::render_world(
                &mut r,
                mgr,
                &mut settings,
                glam::Vec3::from_array(t),
                &view,
                (w, h),
                req.max_seconds.unwrap_or(120.0).clamp(5.0, 600.0),
            )?;
            let info = json!({"drawn": s.drawn, "frames": s.frames, "settled": s.settled});
            (s.pixels, info)
        }
        "model" => {
            let spec = req.file.as_deref().ok_or("model renders need \"file\"")?;
            let p = std::path::Path::new(spec);
            let source = if p.is_file() {
                FileSource::Disk(p.to_path_buf())
            } else {
                FileSource::Entry(
                    mgr.find_entry(spec)
                        .ok_or_else(|| format!("{spec}: not found in the game archives"))?,
                )
            };
            let file = source.load()?;
            let ocx = OpenCtx {
                manager: Some(mgr.clone()),
                supports_bc: r.supports_bc(),
            };
            let mut v = ModelViewer::new(&file, &ocx)?;
            let (px, drawn) = v.render_headless(&mut r, &mgr, &view, (w, h));
            (px, json!({"drawn": drawn}))
        }
        "vehicle" | "ped" => {
            let name = req
                .name
                .as_deref()
                .ok_or("vehicle / ped renders need \"name\"")?;
            let kind = crate::objects::headless::kind_of(&req.mode).ok_or("bad mode")?;
            let px = crate::objects::headless::render_one(
                &mut r,
                &mgr,
                &settings,
                kind,
                name,
                &view,
                (w, h),
            )?;
            (px, json!({"name": name}))
        }
        m => {
            return Err(format!(
                "unknown mode {m} (world, model, vehicle, ped or thumbs)"
            ));
        }
    };
    let img = image::RgbaImage::from_raw(w, h, pixels).ok_or("read back failed")?;
    // the target has no meaningful alpha: save it opaque
    let img = image::DynamicImage::ImageRgba8(img).to_rgb8();
    if let Some(d) = out_path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    img.save(&out_path)
        .map_err(|e| format!("{}: {e}", out_path.display()))?;
    let mut out = json!({
        "out": out_path.display().to_string(),
        "width": w,
        "height": h,
        "seconds": (t0.elapsed().as_secs_f32() * 10.0).round() / 10.0,
    });
    if let (Some(o), Some(i)) = (out.as_object_mut(), info.as_object()) {
        o.extend(i.clone());
    }
    Ok(out)
}
