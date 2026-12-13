//! Small notification popups (bottom right) plus an error log window.

use std::time::{Duration, Instant};

use cw_render::egui;

/// Severity of a toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Informational.
    Info,
    /// Something went wrong.
    Error,
}

struct Toast {
    level: Level,
    text: String,
    until: Instant,
}

/// Notification queue and error history.
#[derive(Default)]
pub struct Toasts {
    items: Vec<Toast>,
    /// All errors of this session (newest last).
    pub errors: Vec<String>,
    /// Show the error log window.
    pub show_log: bool,
}

impl Toasts {
    /// Show an info message.
    pub fn info(&mut self, text: impl Into<String>) {
        let text = text.into();
        log::info!("{text}");
        self.items.push(Toast {
            level: Level::Info,
            text,
            until: Instant::now() + Duration::from_secs(4),
        });
    }

    /// Show an error message (also logged and kept in the error log).
    pub fn error(&mut self, text: impl Into<String>) {
        let text = text.into();
        log::error!("{text}");
        self.errors.push(text.clone());
        self.items.push(Toast {
            level: Level::Error,
            text,
            until: Instant::now() + Duration::from_secs(8),
        });
    }

    /// Show an info or error toast from a result.
    pub fn result(&mut self, r: Result<String, String>) {
        match r {
            Ok(m) => self.info(m),
            Err(e) => self.error(e),
        }
    }

    /// Draw the toasts and the error log window.
    pub fn show(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.items.retain(|t| t.until > now);
        if self.items.len() > 6 {
            let n = self.items.len() - 6;
            self.items.drain(..n);
        }
        if !self.items.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
            egui::Area::new(egui::Id::unique("cw_toasts"))
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-12.0, -32.0))
                .order(egui::Order::Foreground)
                .interactable(true)
                .show(ctx, |ui| {
                    ui.set_max_width(460.0);
                    let mut remove = None;
                    for (i, t) in self.items.iter().enumerate() {
                        let (fill, stroke) = match t.level {
                            Level::Info => (
                                egui::Color32::from_rgb(30, 45, 60),
                                egui::Color32::from_rgb(70, 130, 180),
                            ),
                            Level::Error => (
                                egui::Color32::from_rgb(70, 25, 25),
                                egui::Color32::from_rgb(200, 70, 70),
                            ),
                        };
                        let r = egui::Frame::new()
                            .fill(fill)
                            .stroke(egui::Stroke::new(1.0, stroke))
                            .corner_radius(4.0)
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(&t.text).color(egui::Color32::WHITE));
                            })
                            .response;
                        if r.interact(egui::Sense::click()).clicked() {
                            remove = Some(i);
                        }
                        ui.add_space(4.0);
                    }
                    if let Some(i) = remove {
                        self.items.remove(i);
                    }
                });
        }

        if self.show_log {
            let mut open = true;
            egui::Window::new("Errors")
                .open(&mut open)
                .default_size([600.0, 300.0])
                .min_size([240.0, 120.0])
                .resizable(true)
                .constrain(true)
                .show(ctx, |ui| {
                    if ui.button("Clear").clicked() {
                        self.errors.clear();
                    }
                    egui::ScrollArea::both()
                        .id_salt("errors_log")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for e in self.errors.iter().rev() {
                                ui.label(egui::RichText::new(e).monospace());
                                ui.separator();
                            }
                        });
                });
            self.show_log = open;
        }
    }
}
