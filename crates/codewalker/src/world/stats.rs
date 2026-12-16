//! "Performance Statistics" window (port of `CodeWalker/World/StatisticsForm.cs`): the queue
//! length, item count and memory use of the game file cache and of the renderable cache. In
//! CodeWalker it opens with a double click on the statistics label of the status bar.
//!
//! Below CodeWalker's numbers the window shows where the time of a frame goes: the CPU sections
//! of the world view update ([`FrameProfile`]), the CPU sections and per-pass GPU times of the
//! renderer (`Renderer::timings`, GPU times need timestamp queries), the draw counters and the
//! uploads of the frame, each as the last value and the average / maximum of the last
//! [`HISTORY`] frames.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use cw_render::egui;

/// Frames kept for the averages of the profile.
pub const HISTORY: usize = 120;

/// CPU laps of one world view frame.
pub struct Laps {
    last: Instant,
    /// `(section, ms)` in order.
    pub out: Vec<(&'static str, f32)>,
}

impl Default for Laps {
    fn default() -> Self {
        Self {
            last: Instant::now(),
            out: Vec::with_capacity(16),
        }
    }
}

impl Laps {
    /// End the section `name`: the time since the previous lap.
    pub fn lap(&mut self, name: &'static str) {
        let now = Instant::now();
        self.out
            .push((name, now.duration_since(self.last).as_secs_f32() * 1000.0));
        self.last = now;
    }
}

/// GPU uploads of finished conversions in one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UploadStats {
    /// Models uploaded.
    pub models: u32,
    /// Meshes (vertex + index buffer, material) created.
    pub meshes: u32,
    /// Textures created.
    pub textures: u32,
    /// Time spent uploading (ms).
    pub ms: f32,
    /// Converted models still waiting for upload after the frame.
    pub waiting: u32,
}

/// Where the time of the last frames went.
#[derive(Default)]
pub struct FrameProfile {
    /// World view CPU sections of the last frame.
    pub world: Vec<(&'static str, f32)>,
    /// Renderer CPU sections of the last frame.
    pub render_cpu: Vec<(&'static str, f32)>,
    /// Renderer GPU passes of a recent frame.
    pub render_gpu: Vec<(&'static str, f32)>,
    /// Draw counters of the last frame.
    pub draws: cw_render::FrameStats,
    /// Uploads of the last frame.
    pub uploads: UploadStats,
    /// CPU time of the whole previous app frame (eframe: UI of every panel and egui painting,
    /// without the vsync wait).
    pub app_cpu_ms: Option<f32>,
    history: HashMap<String, VecDeque<f32>>,
}

impl FrameProfile {
    /// Record a value in the history under `key`.
    pub fn push(&mut self, key: &str, v: f32) {
        let h = match self.history.get_mut(key) {
            Some(h) => h,
            None => self.history.entry(key.to_string()).or_default(),
        };
        if h.len() >= HISTORY {
            h.pop_front();
        }
        h.push_back(v);
    }

    /// `(average, maximum)` of the history of `key`.
    pub fn summary(&self, key: &str) -> (f32, f32) {
        match self.history.get(key) {
            Some(h) if !h.is_empty() => (
                h.iter().sum::<f32>() / h.len() as f32,
                h.iter().copied().fold(0.0, f32::max),
            ),
            _ => (0.0, 0.0),
        }
    }

    /// Store the numbers of a finished frame and add them to the history.
    pub fn record(
        &mut self,
        world: Vec<(&'static str, f32)>,
        timings: &cw_render::RenderTimings,
        draws: cw_render::FrameStats,
    ) {
        for (n, v) in &world {
            self.push(&format!("cpu {n}"), *v);
        }
        self.push("cpu world total", world.iter().map(|x| x.1).sum());
        for (n, v) in &timings.cpu {
            self.push(&format!("render {n}"), *v);
        }
        self.push("render total", timings.cpu_total);
        for (n, v) in &timings.gpu {
            self.push(&format!("gpu {n}"), *v);
        }
        if !timings.gpu.is_empty() {
            self.push("gpu total", timings.gpu_total);
        }
        if let Some(a) = self.app_cpu_ms {
            self.push("app", a);
        }
        self.push("draws", draws.draw_calls as f32);
        self.push("upload ms", self.uploads.ms);
        self.world = world;
        self.render_cpu.clone_from(&timings.cpu);
        self.render_gpu.clone_from(&timings.gpu);
        self.draws = draws;
    }
}

/// The numbers the window shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatsInfo {
    /// Camera position.
    pub cam: [f32; 3],
    /// Entities visible after culling.
    pub visible: usize,
    /// Instances drawn.
    pub drawn: usize,
    /// Models being converted.
    pub converting: usize,
    /// Converted models waiting for upload.
    pub queued_upload: usize,
    /// CPU time of the last world view update.
    pub frame_ms: f32,
    /// Frames per second.
    pub fps: f32,
    /// Game file cache: requests waiting or in flight.
    pub cache_queue: usize,
    /// Game file cache: parsed files held.
    pub cache_items: usize,
    /// Game file cache: estimated bytes used.
    pub cache_bytes: usize,
    /// Game file cache: budget in bytes.
    pub cache_budget: usize,
    /// Renderable cache: drawables waiting for conversion or upload.
    pub render_queue: usize,
    /// Renderable cache: drawables resident on the GPU.
    pub render_items: usize,
    /// Textures resident on the GPU.
    pub textures: usize,
    /// GPU memory counted by the renderer.
    pub gpu: cw_render::GpuMemory,
    /// Geometry limit in bytes (after the out of memory shrinking).
    pub geometry_limit: u64,
    /// Texture limit in bytes.
    pub texture_limit: u64,
    /// Models unloaded because of the limits.
    pub models_evicted: u64,
    /// Bytes of the models unloaded because of the limits.
    pub model_bytes_evicted: u64,
}

/// `StatisticsForm` text for a byte count.
pub fn format_bytes(b: usize) -> String {
    const KB: f64 = 1024.0;
    let b = b as f64;
    if b >= KB * KB * KB {
        format!("{:.2} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{b:.0} B")
    }
}

/// The statistics window.
#[derive(Default)]
pub struct StatsWindow {
    /// Window open.
    pub open: bool,
}

impl StatsWindow {
    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context, s: &StatsInfo, prof: &FrameProfile) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Performance Statistics")
            .open(&mut open)
            .resizable(true)
            .min_size([180.0, 100.0])
            .constrain(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("stats_scroll")
                    .auto_shrink([true, true])
                    .show(ui, |ui| {
                        ui.group(|ui| {
                            ui.strong("RenderableCache");
                            egui::Grid::new("stats_rc").num_columns(2).show(ui, |ui| {
                                ui.label("Queue length:");
                                ui.label(s.render_queue.to_string());
                                ui.end_row();
                                ui.label("Item count:");
                                ui.label(s.render_items.to_string());
                                ui.end_row();
                                ui.label("VRAM usage:");
                                ui.label(format_bytes(s.gpu.total() as usize));
                                ui.end_row();
                                ui.label("Textures");
                                ui.label(s.textures.to_string());
                                ui.end_row();
                                ui.label("Geometry memory");
                                ui.label(format!(
                                    "{} of {}",
                                    format_bytes(s.gpu.model_bytes as usize),
                                    format_bytes(s.geometry_limit as usize)
                                ));
                                ui.end_row();
                                ui.label("Texture memory");
                                ui.label(format!(
                                    "{} of {} ({} unused)",
                                    format_bytes(s.gpu.texture_bytes as usize),
                                    format_bytes(s.texture_limit as usize),
                                    format_bytes(s.gpu.idle_texture_bytes as usize)
                                ));
                                ui.end_row();
                                ui.label("Unloaded");
                                ui.label(format!(
                                    "{} models ({}), {} textures ({})",
                                    s.models_evicted,
                                    format_bytes(s.model_bytes_evicted as usize),
                                    s.gpu.textures_evicted,
                                    format_bytes(s.gpu.texture_bytes_evicted as usize)
                                ));
                                ui.end_row();
                                if s.gpu.oom_events > 0 {
                                    ui.label("Out of memory");
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        format!("{} uploads failed", s.gpu.oom_events),
                                    );
                                    ui.end_row();
                                }
                            });
                        });
                        ui.group(|ui| {
                            ui.strong("GameFileCache");
                            egui::Grid::new("stats_gfc").num_columns(2).show(ui, |ui| {
                                ui.label("Queue length:");
                                ui.label(s.cache_queue.to_string());
                                ui.end_row();
                                ui.label("Item count:");
                                ui.label(s.cache_items.to_string());
                                ui.end_row();
                                ui.label("Memory usage:");
                                ui.label(format!(
                                    "{} of {}",
                                    format_bytes(s.cache_bytes),
                                    format_bytes(s.cache_budget)
                                ));
                                ui.end_row();
                            });
                        });
                        ui.group(|ui| {
                            ui.strong("World view");
                            egui::Grid::new("stats_wv").num_columns(2).show(ui, |ui| {
                                ui.label("Camera:");
                                ui.label(format!(
                                    "{:.1}, {:.1}, {:.1}",
                                    s.cam[0], s.cam[1], s.cam[2]
                                ));
                                ui.end_row();
                                ui.label("Entities visible:");
                                ui.label(s.visible.to_string());
                                ui.end_row();
                                ui.label("Instances drawn:");
                                ui.label(s.drawn.to_string());
                                ui.end_row();
                                ui.label("Converting:");
                                ui.label(s.converting.to_string());
                                ui.end_row();
                                ui.label("Queued for upload:");
                                ui.label(s.queued_upload.to_string());
                                ui.end_row();
                                ui.label("Fps:");
                                ui.label(format!("{:.0}", s.fps));
                                ui.end_row();
                                ui.label("Update time:");
                                ui.label(format!("{:.1} ms", s.frame_ms));
                                ui.end_row();
                            });
                        });
                        profile_ui(ui, prof);
                    });
            });
        self.open = open;
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

/// One "section | last | avg | max" row.
fn time_row(ui: &mut egui::Ui, prof: &FrameProfile, label: &str, key: &str, last: f32) {
    let (avg, max) = prof.summary(key);
    ui.label(label);
    ui.monospace(format!("{last:6.2}"));
    ui.monospace(format!("{avg:6.2}"));
    ui.monospace(format!("{max:6.2}"));
    ui.end_row();
}

/// The frame time breakdown.
fn profile_ui(ui: &mut egui::Ui, prof: &FrameProfile) {
    let header = |ui: &mut egui::Ui| {
        ui.label("");
        ui.strong("last ms");
        ui.strong("avg");
        ui.strong("max");
        ui.end_row();
    };
    ui.group(|ui| {
        ui.strong("World view CPU");
        egui::Grid::new("stats_world_cpu")
            .num_columns(4)
            .show(ui, |ui| {
                header(ui);
                for (n, v) in &prof.world {
                    time_row(ui, prof, n, &format!("cpu {n}"), *v);
                }
                let total: f32 = prof.world.iter().map(|x| x.1).sum();
                time_row(ui, prof, "total", "cpu world total", total);
                if let Some(a) = prof.app_cpu_ms {
                    time_row(ui, prof, "whole app frame (prev.)", "app", a);
                }
            });
    });
    ui.group(|ui| {
        ui.strong("Renderer CPU (inside \"viewport\")");
        egui::Grid::new("stats_render_cpu")
            .num_columns(4)
            .show(ui, |ui| {
                header(ui);
                for (n, v) in &prof.render_cpu {
                    time_row(ui, prof, n, &format!("render {n}"), *v);
                }
                // the indented sections ran on worker threads inside "record + finish"
                let total: f32 = prof
                    .render_cpu
                    .iter()
                    .filter(|x| !x.0.starts_with(' '))
                    .map(|x| x.1)
                    .sum();
                time_row(ui, prof, "total", "render total", total);
            });
    });
    ui.group(|ui| {
        ui.strong("GPU passes");
        if prof.render_gpu.is_empty() {
            ui.label("not available (the device has no timestamp queries)");
        } else {
            egui::Grid::new("stats_gpu").num_columns(4).show(ui, |ui| {
                header(ui);
                for (n, v) in &prof.render_gpu {
                    time_row(ui, prof, n, &format!("gpu {n}"), *v);
                }
                let total: f32 = prof.render_gpu.iter().map(|x| x.1).sum();
                time_row(ui, prof, "total", "gpu total", total);
            });
        }
    });
    ui.group(|ui| {
        ui.strong("Draws and uploads (last frame)");
        let d = &prof.draws;
        let u = &prof.uploads;
        egui::Grid::new("stats_draws")
            .num_columns(2)
            .show(ui, |ui| {
                let mut row = |a: &str, b: String| {
                    ui.label(a);
                    ui.monospace(b);
                    ui.end_row();
                };
                let (avg, _) = prof.summary("draws");
                row("Draw calls", format!("{} (avg {avg:.0})", d.draw_calls));
                row(
                    "  shadow / G-buffer",
                    format!("{} / {}", d.shadow_draw_calls, d.gbuffer_draw_calls),
                );
                row(
                    "Triangles (scene / shadows)",
                    format!("{} / {}", d.triangles, d.shadow_triangles),
                );
                row(
                    "Pipeline / bind group / buffer binds",
                    format!(
                        "{} / {} / {}",
                        d.pipeline_sets, d.bind_group_sets, d.buffer_sets
                    ),
                );
                row("Deferred lights in view", d.deferred_lights.to_string());
                row(
                    "Instances drawn / culled",
                    format!("{} / {}", d.instances_drawn, d.instances_culled),
                );
                let (uavg, umax) = prof.summary("upload ms");
                row(
                    "Uploads: models / meshes / textures",
                    format!("{} / {} / {}", u.models, u.meshes, u.textures),
                );
                row(
                    "  upload ms (last / avg / max)",
                    format!("{:.2} / {uavg:.2} / {umax:.2}", u.ms),
                );
                row("  waiting for upload", u.waiting.to_string());
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_format() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn profile_history_is_bounded() {
        let mut p = FrameProfile::default();
        for i in 0..(HISTORY + 10) {
            p.push("x", i as f32);
        }
        let (avg, max) = p.summary("x");
        assert_eq!(max, (HISTORY + 9) as f32);
        assert!((avg - (10.0 + (HISTORY - 1) as f32 / 2.0)).abs() < 1e-3);
        assert_eq!(p.summary("none"), (0.0, 0.0));
    }
}
