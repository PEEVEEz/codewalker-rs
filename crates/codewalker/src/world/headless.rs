//! The world view drawn without a window (`codewalker --render`, the MCP `render` tool): the
//! real [`WorldView`] runs frame by frame inside an egui context with no display until the
//! streaming around the camera settles, then the final scene is drawn into an offscreen target.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cw_render::{Renderer, egui};
use cw_rpf::RpfManager;
use glam::Vec3;

use super::{State, WorldView};
use crate::headless::ShotView;
use crate::settings::Settings;
use crate::toasts::Toasts;

/// What a world render did.
pub struct WorldShot {
    /// RGBA pixels.
    pub pixels: Vec<u8>,
    /// Instances drawn.
    pub drawn: usize,
    /// Frames run until the view settled.
    pub frames: u64,
    /// The streaming settled before the time limit.
    pub settled: bool,
}

/// Look at `target` from `view.distance` metres, facing `view.heading` (GTA heading: 0 north,
/// 90 west) and `view.pitch` degrees (negative looks down).
pub fn render_world(
    r: &mut Renderer,
    mgr: Arc<RpfManager>,
    settings: &mut Settings,
    target: Vec3,
    view: &ShotView,
    (w, h): (u32, u32),
    max_secs: f32,
) -> Result<WorldShot, String> {
    let mut wv = WorldView::default();
    // a full-size view: no side panel, toolbar or status bar
    wv.panel.visible = false;
    wv.panel.opts.status_bar = false;
    wv.input.show_toolbar = false;
    wv.hour_restored = true;
    wv.options.lod_mult = settings.lod_multiplier.clamp(0.1, 5.0);
    if let Some(hour) = view.hour {
        wv.options.hour = hour.rem_euclid(24.0);
    }
    let cam = &mut wv.viewport.camera;
    cam.go_to(target);
    cam.target_yaw = view.heading.unwrap_or(0.0).to_radians();
    cam.target_pitch = view.pitch.unwrap_or(-20.0).to_radians();
    cam.target_distance = view.distance.max(0.1);
    cam.snap();
    let camera = wv.viewport.camera.clone();

    let ctx = egui::Context::default();
    let mut toasts = Toasts::default();
    let generation = wv.generation;
    let start = Instant::now();
    let mut quiet = 0;
    let mut last_drawn = usize::MAX;
    let mut frames = 0u64;
    let mut settled = false;
    while start.elapsed().as_secs_f32() < max_secs {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w as f32, h as f32),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            wv.ui(
                ui,
                Some(&mut *r),
                Some(mgr.clone()),
                generation,
                settings,
                &mut toasts,
            );
        });
        frames += 1;
        if let State::Failed(e) = &wv.state {
            return Err(format!("world: {e}"));
        }
        // keep the camera where it was asked to be (the input code may nudge it)
        wv.viewport.camera = camera.clone();
        let busy = match &wv.state {
            State::Ready { cache, .. } => {
                !wv.jobs.is_empty() || !wv.ready.is_empty() || cache.stats().pending > 0
            }
            _ => true,
        };
        let drawn = wv.scene.instances.len();
        if !busy && drawn == last_drawn {
            quiet += 1;
            if quiet >= 20 {
                settled = true;
                break;
            }
        } else {
            quiet = 0;
        }
        last_drawn = drawn;
        std::thread::sleep(Duration::from_millis(15));
    }
    if !matches!(wv.state, State::Ready { .. }) {
        return Err(format!(
            "the world did not finish loading in {max_secs:.0} s ({})",
            wv.status.lock()
        ));
    }
    let t = r.create_target(w, h);
    r.render(&t, &wv.viewport.camera, &wv.scene, &wv.viewport.options);
    Ok(WorldShot {
        pixels: r.read_pixels(&t),
        drawn: wv.scene.instances.len(),
        frames,
        settled,
    })
}
