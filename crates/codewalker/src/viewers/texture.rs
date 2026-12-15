//! Texture viewer (`YtdForm`): texture list, zoom/pan preview with mip selector,
//! checkerboard background and alpha toggle; Save DDS / PNG / all.

use std::sync::Arc;

use cw_render::egui;
use cw_resource::dds::decode_rgba8;
use cw_resource::texture::Texture;
use egui_extras::{Column, TableBuilder};

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::export::{collect_textures, export_textures, safe_name, texture_dds, texture_png};
use crate::filetype::{LoadedFile, format_size};

struct Decoded {
    index: usize,
    mip: usize,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Texture dictionary viewer.
pub struct TextureViewer {
    name: String,
    textures: Arc<Vec<Texture>>,
    selected: usize,
    mip: usize,
    zoom: f32,
    pan: egui::Vec2,
    alpha: bool,
    checker: bool,
    decoding: Option<Pending<Decoded>>,
    decoded: Option<Decoded>,
    handle: Option<(usize, usize, bool, egui::TextureHandle)>,
    error: Option<String>,
    save: Option<Pending<String>>,
}

impl TextureViewer {
    /// Viewer for a YTD, a DDS, or the embedded textures of a model file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let textures = collect_textures(file)?;
        Ok(Self::from_textures(file.name.clone(), textures))
    }

    /// Viewer for a list of textures.
    pub fn from_textures(name: String, textures: Vec<Texture>) -> Self {
        Self {
            name,
            textures: Arc::new(textures),
            selected: 0,
            mip: 0,
            zoom: 0.0,
            pan: egui::Vec2::ZERO,
            alpha: true,
            checker: true,
            decoding: None,
            decoded: None,
            handle: None,
            error: None,
            save: None,
        }
    }

    fn request_decode(&mut self, ctx: &egui::Context) {
        let (index, mip) = (self.selected, self.mip);
        let textures = self.textures.clone();
        self.error = None;
        self.decoding = Some(Pending::spawn(ctx, "decoding texture", move || {
            let t = textures.get(index).ok_or("no texture")?;
            let (width, height, rgba) =
                decode_rgba8(t, mip).map_err(|e| format!("{}: {e}", t.name))?;
            Ok(Decoded {
                index,
                mip,
                width,
                height,
                rgba,
            })
        }));
    }

    fn update_handle(&mut self, ctx: &egui::Context) {
        let Some(d) = &self.decoded else { return };
        let fresh = self
            .handle
            .as_ref()
            .is_some_and(|(i, m, a, _)| (*i, *m, *a) == (d.index, d.mip, self.alpha));
        if fresh {
            return;
        }
        let mut px = d.rgba.clone();
        if !self.alpha {
            for p in px.as_chunks_mut::<4>().0.iter_mut() {
                p[3] = 255;
            }
        }
        let n = (d.width * d.height * 4) as usize;
        if px.len() < n {
            px.resize(n, 0);
        }
        let img = egui::ColorImage::from_rgba_unmultiplied(
            [d.width as usize, d.height as usize],
            &px[..n],
        );
        let h = ctx.load_texture(
            format!("cw_tex_{}_{}", self.name, d.index),
            img,
            egui::TextureOptions::NEAREST,
        );
        self.handle = Some((d.index, d.mip, self.alpha, h));
    }

    fn list_ui(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        TableBuilder::new(ui)
            .id_salt("tex_list")
            .striped(true)
            .sense(egui::Sense::click())
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::auto().at_least(50.0))
            .column(Column::auto().at_least(70.0))
            .column(Column::auto().at_least(30.0))
            .header(20.0, |mut h| {
                h.col(|ui| {
                    ui.strong("Name");
                });
                h.col(|ui| {
                    ui.strong("Format");
                });
                h.col(|ui| {
                    ui.strong("Size");
                });
                h.col(|ui| {
                    ui.strong("Mips");
                });
            })
            .body(|body| {
                body.rows(18.0, self.textures.len(), |mut row| {
                    let i = row.index();
                    let t = &self.textures[i];
                    row.set_selected(i == self.selected);
                    row.col(|ui| {
                        ui.label(&t.name);
                    });
                    row.col(|ui| {
                        ui.label(t.format.name());
                    });
                    row.col(|ui| {
                        ui.label(format!("{}x{}", t.width, t.height));
                    });
                    row.col(|ui| {
                        ui.label(t.levels.to_string());
                    });
                    if row.response().clicked() {
                        clicked = Some(i);
                    }
                });
            });
        if let Some(i) = clicked
            && i != self.selected
        {
            self.selected = i;
            self.mip = 0;
            self.zoom = 0.0;
            self.pan = egui::Vec2::ZERO;
            self.decoded = None;
        }
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(24));
        let Some((_, _, _, h)) = &self.handle else {
            if let Some(e) = &self.error {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    e,
                    egui::FontId::proportional(14.0),
                    egui::Color32::LIGHT_RED,
                );
            }
            return;
        };
        let size = h.resolution_vec2();
        if self.zoom <= 0.0 {
            // fit
            let fit = (rect.width() / size.x).min(rect.height() / size.y).min(1.0);
            self.zoom = fit.max(0.01);
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let old = self.zoom;
                self.zoom = (self.zoom * (1.0 + scroll * 0.002)).clamp(0.02, 64.0);
                if let Some(p) = resp.hover_pos() {
                    let c = rect.center() + self.pan;
                    self.pan += (p - c) * (1.0 - self.zoom / old);
                }
            }
        }
        if resp.dragged() {
            self.pan += resp.drag_delta();
        }
        if resp.double_clicked() {
            self.zoom = 0.0;
            self.pan = egui::Vec2::ZERO;
        }
        let img_rect = egui::Rect::from_center_size(rect.center() + self.pan, size * self.zoom);
        if self.checker && self.alpha {
            let cell = 12.0;
            let clip = img_rect.intersect(rect);
            if clip.is_positive() {
                painter.rect_filled(clip, 0.0, egui::Color32::from_gray(200));
                let x0 = ((clip.min.x - img_rect.min.x) / cell).floor() as i32;
                let y0 = ((clip.min.y - img_rect.min.y) / cell).floor() as i32;
                let x1 = ((clip.max.x - img_rect.min.x) / cell).ceil() as i32;
                let y1 = ((clip.max.y - img_rect.min.y) / cell).ceil() as i32;
                if (x1 - x0) as i64 * (y1 - y0) as i64 <= 40_000 {
                    for y in y0..y1 {
                        for x in x0..x1 {
                            if (x + y) % 2 == 0 {
                                let r = egui::Rect::from_min_size(
                                    img_rect.min + egui::vec2(x as f32 * cell, y as f32 * cell),
                                    egui::vec2(cell, cell),
                                )
                                .intersect(clip);
                                painter.rect_filled(r, 0.0, egui::Color32::from_gray(150));
                            }
                        }
                    }
                }
            }
        }
        painter.image(
            h.id(),
            img_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
}

impl Viewer for TextureViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        let ctx = ui.ctx().clone();
        if self.textures.is_empty() {
            ui.label("This file contains no textures.");
            return;
        }
        if let Some(p) = &mut self.decoding
            && let Some(r) = p.poll()
        {
            self.decoding = None;
            match r {
                Ok(d) => self.decoded = Some(d),
                Err(e) => {
                    self.error = Some(e);
                    self.handle = None;
                }
            }
        }
        let want = (self.selected, self.mip);
        let have = self.decoded.as_ref().map(|d| (d.index, d.mip));
        if have != Some(want) && self.decoding.is_none() && self.error.is_none() {
            self.request_decode(&ctx);
        }
        self.update_handle(&ctx);

        let sel = self.textures[self.selected.min(self.textures.len() - 1)].clone();
        super::toolbar_scroll(ui, "texture_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{} textures", self.textures.len()));
                ui.separator();
                ui.label("Mip:");
                let old = self.mip;
                egui::ComboBox::from_id_salt("mip")
                    .selected_text(format!(
                        "{} ({}x{})",
                        self.mip,
                        sel.mip_width(self.mip),
                        sel.mip_height(self.mip)
                    ))
                    .show_ui(ui, |ui| {
                        for m in 0..(sel.levels.max(1) as usize) {
                            ui.selectable_value(
                                &mut self.mip,
                                m,
                                format!("{m} ({}x{})", sel.mip_width(m), sel.mip_height(m)),
                            );
                        }
                    });
                if old != self.mip {
                    self.error = None;
                }
                ui.checkbox(&mut self.alpha, "Alpha");
                ui.checkbox(&mut self.checker, "Checkerboard");
                if ui.button("Fit").clicked() {
                    self.zoom = 0.0;
                    self.pan = egui::Vec2::ZERO;
                }
                if ui.button("1:1").clicked() {
                    self.zoom = 1.0;
                    self.pan = egui::Vec2::ZERO;
                }
                ui.label(format!("{:.0}%", self.zoom * 100.0));
                ui.separator();
                let stem = safe_name(&sel.name, sel.name_hash);
                if ui.button("Save DDS...").clicked() && self.save.is_none() {
                    let t = sel.clone();
                    self.save = Some(save_as_job(
                        &ctx,
                        format!("{stem}.dds"),
                        ("DDS", &["dds"]),
                        move || texture_dds(&t),
                    ));
                }
                if ui.button("Save PNG...").clicked() && self.save.is_none() {
                    let t = sel.clone();
                    self.save = Some(save_as_job(
                        &ctx,
                        format!("{stem}.png"),
                        ("PNG", &["png"]),
                        move || texture_png(&t),
                    ));
                }
                ui.menu_button("Save all", |ui| {
                    for (label, png) in [("as DDS...", false), ("as PNG...", true)] {
                        if ui.button(label).clicked() && self.save.is_none() {
                            let all = self.textures.clone();
                            self.save = Some(Pending::spawn_thread(&ctx, "exporting", move || {
                                let Some(dir) = rfd::FileDialog::new().pick_folder() else {
                                    return Ok(String::new());
                                };
                                export_textures(&all, &dir, png)
                            }));
                            ui.close();
                        }
                    }
                });
            })
        });
        ui.label(format!(
            "{}  |  {}  |  {}x{}  |  {} mips  |  {}  |  usage {:?}",
            sel.name,
            sel.format.name(),
            sel.width,
            sel.height,
            sel.levels,
            format_size(sel.data.len() as u64),
            sel.usage()
        ));
        ui.separator();
        egui::Panel::left("tex_list_panel")
            .resizable(true)
            .default_size(320.0)
            .size_range(120.0..=800.0)
            .show(ui, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("tex_list_hscroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.list_ui(ui));
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.preview_ui(ui);
            if self.decoding.is_some() {
                ui.ctx().request_repaint();
            }
        });
    }
}
