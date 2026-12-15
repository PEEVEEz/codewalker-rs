//! Simple image viewers (heightmap, watermap, PNG) and the cache file (`gta5_cache_y.dat`)
//! viewer (map data store nodes, interior proxies and bounds store as tables).

use cw_core::JenkIndex;
use cw_formats::{CacheDatFile, HeightmapFile, WatermapFile};
use cw_render::egui;
use egui_extras::{Column, TableBuilder};

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::export::encode_png;
use crate::filetype::LoadedFile;

/// An RGBA image with zoom.
pub struct ImageViewer {
    name: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    info: Vec<String>,
    handle: Option<egui::TextureHandle>,
    zoom: f32,
    save: Option<Pending<String>>,
}

fn gray_to_rgba(g: &[u8], n: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(n * 4);
    for i in 0..n {
        let x = g.get(i).copied().unwrap_or(0);
        v.extend_from_slice(&[x, x, x, 255]);
    }
    v
}

impl ImageViewer {
    fn new(
        name: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        info: Vec<String>,
    ) -> Result<Self, String> {
        if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
            return Err(format!("{name}: empty image"));
        }
        Ok(Self {
            name,
            width,
            height,
            rgba,
            info,
            handle: None,
            zoom: 0.0,
            save: None,
        })
    }

    /// Heightmap (max heights, north up).
    pub fn heightmap(file: &LoadedFile) -> Result<Self, String> {
        let h =
            HeightmapFile::from_bytes(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
        let (w, ht) = (h.width as u32, h.height as u32);
        let rgba = gray_to_rgba(&h.to_grayscale(), (w * ht) as usize);
        let info = vec![
            format!("{w} x {ht} cells"),
            format!("Bounds: {:.0?} - {:.0?}", h.bb_min, h.bb_max),
            format!("Compressed: {}", h.compressed != 0),
        ];
        Self::new(file.name.clone(), w, ht, rgba, info)
    }

    /// Water map mask.
    pub fn watermap(file: &LoadedFile) -> Result<Self, String> {
        let m = WatermapFile::from_bytes(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
        let (w, h) = (m.width as u32, m.height as u32);
        let rgba = gray_to_rgba(&m.to_grayscale(), (w * h) as usize)
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                if p[0] > 0 {
                    [40, 120, 220, 255]
                } else {
                    [20, 20, 20, 255]
                }
            })
            .collect();
        let info = vec![
            format!("{w} x {h} tiles of {} x {}", m.tile_x, m.tile_y),
            format!("Corner: {}, {}", m.corner_x, m.corner_y),
            format!(
                "{} rivers, {} lakes, {} pools",
                m.rivers.len(),
                m.lakes.len(),
                m.pools.len()
            ),
        ];
        Self::new(file.name.clone(), w, h, rgba, info)
    }

    /// PNG image.
    pub fn png(file: &LoadedFile) -> Result<Self, String> {
        let img = image::load_from_memory_with_format(&file.bytes, image::ImageFormat::Png)
            .map_err(|e| format!("{}: {e}", file.name))?
            .to_rgba8();
        let (w, h) = img.dimensions();
        Self::new(
            file.name.clone(),
            w,
            h,
            img.into_raw(),
            vec![format!("{w} x {h}")],
        )
    }
}

impl Viewer for ImageViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        let h = self.handle.get_or_insert_with(|| {
            ui.ctx().load_texture(
                format!("cw_img_{}", self.name),
                egui::ColorImage::from_rgba_unmultiplied(
                    [self.width as usize, self.height as usize],
                    &self.rgba[..(self.width * self.height * 4) as usize],
                ),
                egui::TextureOptions::NEAREST,
            )
        });
        super::toolbar_scroll(ui, "image_toolbar", |ui| {
            ui.horizontal(|ui| {
                for l in &self.info {
                    ui.label(l);
                    ui.separator();
                }
                ui.add(egui::Slider::new(&mut self.zoom, 0.0..=16.0).text("zoom (0 = fit)"));
                if ui.button("Save PNG...").clicked() && self.save.is_none() {
                    let (w, ht, px) = (self.width, self.height, self.rgba.clone());
                    self.save = Some(save_as_job(
                        ui.ctx(),
                        format!("{}.png", crate::filetype::stem(&self.name)),
                        ("PNG", &["png"]),
                        move || encode_png(w, ht, &px),
                    ));
                }
            })
        });
        ui.separator();
        let size = h.resolution_vec2();
        let avail = ui.available_size();
        let z = if self.zoom <= 0.0 {
            (avail.x / size.x).min(avail.y / size.y).max(0.01)
        } else {
            self.zoom
        };
        let id = h.id();
        egui::ScrollArea::both()
            .id_salt("image_scroll_1")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.image((id, size * z));
            });
    }
}

/// `gta5_cache_y.dat` viewer.
pub struct CacheDatViewer {
    name: String,
    file: CacheDatFile,
    tab: usize,
}

impl CacheDatViewer {
    /// Parse a cache file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let f = CacheDatFile::from_bytes(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
        Ok(Self {
            name: file.name.clone(),
            file: f,
            tab: 0,
        })
    }
}

fn header(h: &mut egui_extras::TableRow<'_, '_>, cols: &[&str]) {
    for c in cols {
        h.col(|ui| {
            ui.strong(*c);
        });
    }
}

impl Viewer for CacheDatViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _cx: &mut ViewCtx<'_>) {
        let f = &self.file;
        super::toolbar_scroll(ui, "cache_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Version: {}", f.version));
                ui.separator();
                ui.selectable_value(
                    &mut self.tab,
                    0,
                    format!("Map data ({})", f.all_map_nodes.len()),
                );
                ui.selectable_value(
                    &mut self.tab,
                    1,
                    format!("Interior proxies ({})", f.all_interior_proxies.len()),
                );
                ui.selectable_value(
                    &mut self.tab,
                    2,
                    format!("Bounds store ({})", f.all_bounds_store_items.len()),
                );
                ui.selectable_value(
                    &mut self.tab,
                    3,
                    format!("File dates ({})", f.file_dates.len()),
                );
            })
        });
        ui.separator();
        let idx = JenkIndex::global();
        egui::ScrollArea::horizontal()
            .id_salt("cache_table_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let tb = TableBuilder::new(ui)
                    .id_salt(("cache_tab", self.tab))
                    .striped(true)
                    .column(Column::initial(220.0).resizable(true).clip(true))
                    .column(Column::initial(220.0).resizable(true).clip(true))
                    .column(Column::initial(220.0).resizable(true).clip(true))
                    .column(Column::remainder().clip(true));
                match self.tab {
                    0 => tb
                        .header(20.0, |mut h| {
                            header(
                                &mut h,
                                &["Name", "Parent", "Streaming extents", "Flags / children"],
                            )
                        })
                        .body(|b| {
                            b.rows(18.0, f.all_map_nodes.len(), |mut row| {
                                let n = &f.all_map_nodes[row.index()];
                                row.col(|ui| {
                                    ui.label(idx.name_or_hex(n.name.0));
                                });
                                row.col(|ui| {
                                    ui.label(if n.parent_name.0 == 0 {
                                        String::new()
                                    } else {
                                        idx.name_or_hex(n.parent_name.0)
                                    });
                                });
                                row.col(|ui| {
                                    ui.label(format!(
                                        "{:.0?} - {:.0?}",
                                        n.streaming_extents_min, n.streaming_extents_max
                                    ));
                                });
                                row.col(|ui| {
                                    ui.label(format!(
                                        "{:#x} / {}",
                                        n.content_flags,
                                        n.children.len()
                                    ));
                                });
                            });
                        }),
                    1 => tb
                        .header(20.0, |mut h| {
                            header(&mut h, &["Name", "Parent", "Position", "Bounds"])
                        })
                        .body(|b| {
                            b.rows(18.0, f.all_interior_proxies.len(), |mut row| {
                                let p = &f.all_interior_proxies[row.index()];
                                row.col(|ui| {
                                    ui.label(idx.name_or_hex(p.name.0));
                                });
                                row.col(|ui| {
                                    ui.label(idx.name_or_hex(p.parent.0));
                                });
                                row.col(|ui| {
                                    ui.label(format!("{:.1?}", p.position));
                                });
                                row.col(|ui| {
                                    ui.label(format!("{:.0?} - {:.0?}", p.bb_min, p.bb_max));
                                });
                            });
                        }),
                    2 => tb
                        .header(20.0, |mut h| {
                            header(&mut h, &["Name", "Min", "Max", "Layer"])
                        })
                        .body(|b| {
                            b.rows(18.0, f.all_bounds_store_items.len(), |mut row| {
                                let it = &f.all_bounds_store_items[row.index()];
                                row.col(|ui| {
                                    ui.label(idx.name_or_hex(it.name.0));
                                });
                                row.col(|ui| {
                                    ui.label(format!("{:.0?}", it.min));
                                });
                                row.col(|ui| {
                                    ui.label(format!("{:.0?}", it.max));
                                });
                                row.col(|ui| {
                                    ui.label(it.layer.to_string());
                                });
                            });
                        }),
                    _ => tb
                        .header(20.0, |mut h| {
                            header(&mut h, &["File", "Time stamp", "File id", ""])
                        })
                        .body(|b| {
                            b.rows(18.0, f.file_dates.len(), |mut row| {
                                let d = &f.file_dates[row.index()];
                                row.col(|ui| {
                                    ui.label(idx.name_or_hex(d.file_name.0));
                                });
                                row.col(|ui| {
                                    ui.label(d.time_stamp.to_string());
                                });
                                row.col(|ui| {
                                    ui.label(d.file_id.to_string());
                                });
                                row.col(|_| {});
                            });
                        }),
                };
            });
    }
}
