//! "Info" window (port of `CodeWalker/World/WorldInfoForm.cs`, opened from the Tools
//! menu): selection mode, mouse select, the name of the selection and the property tabs of the
//! selected item, in a window of its own.

use cw_render::egui;

use super::selection::{SelectionMode, SelectionState};

/// The selection info window.
#[derive(Default)]
pub struct WorldInfoWindow {
    /// Window open.
    pub open: bool,
}

impl WorldInfoWindow {
    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context, sel: &mut SelectionState, mouse_select: &mut bool) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Info")
            .open(&mut open)
            .default_size([360.0, 420.0])
            .min_size([220.0, 160.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Mode:");
                    egui::ComboBox::from_id_salt("info_mode")
                        .selected_text(sel.mode.name())
                        .show_ui(ui, |ui| {
                            for m in SelectionMode::ALL {
                                ui.selectable_value(&mut sel.mode, m, m.name());
                            }
                        });
                });
                egui::Panel::bottom("info_bottom").show(ui, |ui| {
                    ui.checkbox(mouse_select, "Mouse select (right click)");
                });
                let n = sel.selection().items.len();
                let name = match n {
                    0 => "Nothing selected".to_string(),
                    1 => sel.selection().items[0].name.clone(),
                    n => format!("{} items: {}", n, sel.selection().items[0].name),
                };
                ui.horizontal(|ui| {
                    ui.label("Name:");
                    ui.add(
                        egui::TextEdit::singleline(&mut name.as_str())
                            .interactive(false)
                            .desired_width(f32::INFINITY),
                    );
                });
                ui.separator();
                let Some(item) = sel.selection().primary().cloned() else {
                    ui.label("Click an object in the world to select it.");
                    return;
                };
                let tab = sel.info_tab.min(item.sections.len().saturating_sub(1));
                ui.horizontal_wrapped(|ui| {
                    for (i, s) in item.sections.iter().enumerate() {
                        if ui.selectable_label(tab == i, &s.title).clicked() {
                            sel.info_tab = i;
                        }
                    }
                });
                if let Some(s) = item.sections.get(tab) {
                    egui::ScrollArea::both()
                        .id_salt("info_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Grid::new("info_rows")
                                .num_columns(2)
                                .striped(true)
                                .show(ui, |ui| {
                                    for (k, v) in &s.rows {
                                        ui.label(k);
                                        ui.add(egui::Label::new(v).wrap());
                                        ui.end_row();
                                    }
                                });
                        });
                }
            });
        self.open = open;
    }
}
