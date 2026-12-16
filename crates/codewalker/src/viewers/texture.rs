//! Texture dictionary viewer and editor (`YtdForm`): texture list with Add / Replace / Remove,
//! rename, the Texture tab (image, mip slider, zoom) and the Details tab, the File menu
//! (Save YTD, Save YTD As, Save Texture As, Save All Textures) and the status bar.

use std::path::PathBuf;
use std::sync::Arc;

use cw_render::egui;
use cw_resource::dds::{decode_rgba8, from_dds};
use cw_resource::texture::{Texture, TextureDictionary};
use egui_extras::{Column, TableBuilder};

use super::{AppAction, Pending, ViewCtx, Viewer};
use crate::export::{collect_textures, export_textures, safe_name, texture_dds};
use crate::filetype::{FileSource, LoadedFile, format_size};

struct Decoded {
    index: usize,
    mip: usize,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// A picked `.dds` file and the texture read from it.
type LoadedDds = (PathBuf, Result<Texture, String>);

/// What a file picker was opened for.
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Add,
    Replace,
}

/// What a running save job writes.
#[derive(Clone, Copy, PartialEq)]
enum SaveKind {
    Ytd,
    Other,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Texture,
    Details,
}

/// Texture dictionary viewer.
pub struct TextureViewer {
    name: String,
    /// Where the file came from (`None`: textures of another file, read only).
    source: Option<FileSource>,
    /// The dictionary of a `.ytd` (kept for its header when saving); `None` = read only.
    dict: Option<TextureDictionary>,
    /// Sorted by name like `YtdForm.LoadTexDict`.
    textures: Arc<Vec<Texture>>,
    selected: Option<usize>,
    mip: usize,
    /// 1.0 = 100%, 0.0 = fill (`CurrentZoom`).
    zoom: f32,
    tab: Tab,
    modified: bool,
    name_edit: String,
    /// Bumped on every edit so stale decodes and GPU images are dropped.
    revision: u64,
    decoding: Option<(u64, Pending<Decoded>)>,
    decoded: Option<Decoded>,
    handle: Option<(usize, usize, egui::TextureHandle)>,
    error: Option<String>,
    save: Option<(SaveKind, Pending<String>)>,
    pick: Option<(Pick, Pending<Vec<LoadedDds>>)>,
    saved_at: Option<String>,
}

fn sort_by_name(t: &mut [Texture]) {
    t.sort_by(|a, b| a.name.cmp(&b.name));
}

impl TextureViewer {
    /// Viewer for a YTD, a DDS, or the embedded textures of a model file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let mut v = if file.ext == "ytd" {
            let d = TextureDictionary::from_resource(file.resource()?)
                .map_err(|e| format!("{}: {e}", file.name))?;
            let mut v = Self::from_textures(file.name.clone(), d.textures.clone());
            v.dict = Some(d);
            v
        } else {
            Self::from_textures(file.name.clone(), collect_textures(file)?)
        };
        v.source = Some(file.source.clone());
        Ok(v)
    }

    /// Read only viewer for a list of textures.
    pub fn from_textures(name: String, mut textures: Vec<Texture>) -> Self {
        sort_by_name(&mut textures);
        let selected = (!textures.is_empty()).then_some(0);
        let name_edit = textures.first().map(|t| t.name.clone()).unwrap_or_default();
        Self {
            name,
            source: None,
            dict: None,
            textures: Arc::new(textures),
            selected,
            mip: 0,
            zoom: 0.0,
            tab: Tab::Texture,
            modified: false,
            name_edit,
            revision: 0,
            decoding: None,
            decoded: None,
            handle: None,
            error: None,
            save: None,
            pick: None,
            saved_at: None,
        }
    }

    fn current(&self) -> Option<&Texture> {
        self.selected.and_then(|i| self.textures.get(i))
    }

    fn select(&mut self, i: Option<usize>) {
        self.selected = i.filter(|&i| i < self.textures.len());
        self.mip = 0;
        self.name_edit = self.current().map(|t| t.name.clone()).unwrap_or_default();
        self.invalidate();
    }

    fn invalidate(&mut self) {
        self.revision += 1;
        self.decoded = None;
        self.decoding = None;
        self.handle = None;
        self.error = None;
    }

    /// The textures changed (`BuildFromTextureList` + `LoadTexDict`): sort, mark modified and
    /// select the texture called `select`.
    fn rebuilt(&mut self, mut textures: Vec<Texture>, select: Option<&str>) {
        sort_by_name(&mut textures);
        let sel = select.and_then(|n| textures.iter().position(|t| t.name == n));
        self.textures = Arc::new(textures);
        self.modified = true;
        self.select(sel);
    }

    /// `AddTextures`.
    fn add_textures(&mut self, new: Vec<Texture>, cx: &mut ViewCtx<'_>) {
        let mut textures = (*self.textures).clone();
        let mut dups = Vec::new();
        let mut last = None;
        for t in new {
            if t.name.is_empty() {
                continue;
            }
            if textures
                .iter()
                .any(|x| x.name.eq_ignore_ascii_case(&t.name))
            {
                dups.push(t.name.clone());
            } else {
                last = Some(t.name.clone());
                textures.push(t);
            }
        }
        if !dups.is_empty() {
            cx.toasts.error(format!(
                "The following texture(s) already exist in this YTD:\n{}\nAll textures must have unique names in a YTD.",
                dups.join("\n")
            ));
        }
        if let Some(last) = last {
            self.rebuilt(textures, Some(&last));
        }
    }

    /// `ReplaceTexture`: the new image keeps the name, hash, usage and `Unknown_32h`.
    fn replace_texture(&mut self, mut tex: Texture) {
        let Some(i) = self.selected else { return };
        let Some(cur) = self.textures.get(i) else {
            return;
        };
        tex.base.name = cur.name.clone();
        tex.base.name_hash = cur.name_hash;
        tex.base.usage_data = cur.usage_data;
        tex.base.unknown_32h = cur.unknown_32h;
        let name = tex.name.clone();
        let mut textures = (*self.textures).clone();
        textures[i] = tex;
        self.rebuilt(textures, Some(&name));
    }

    /// `RemoveTexture`.
    fn remove_texture(&mut self) {
        let Some(i) = self.selected else { return };
        let mut textures = (*self.textures).clone();
        if i < textures.len() {
            textures.remove(i);
            self.rebuilt(textures, None);
        }
    }

    /// `RenameTexture`: the list keeps its order until the dictionary is loaded again.
    fn rename_texture(&mut self, name: &str) {
        let Some(i) = self.selected else { return };
        if name.is_empty() || self.textures.get(i).is_none_or(|t| t.name == name) {
            return;
        }
        Arc::make_mut(&mut self.textures)[i].set_name_and_hash(name);
        self.modified = true;
    }

    fn pick_dds(&mut self, ctx: &egui::Context, kind: Pick) {
        if self.pick.is_some() {
            return;
        }
        let job = Pending::spawn_thread(ctx, "opening DDS files", move || {
            let dlg = rfd::FileDialog::new().add_filter("DDS files", &["dds"]);
            let files = if kind == Pick::Replace {
                dlg.pick_file().into_iter().collect()
            } else {
                dlg.pick_files().unwrap_or_default()
            };
            Ok(load_dds_files(files))
        });
        self.pick = Some((kind, job));
    }

    /// The `.ytd` bytes of the current textures (`YtdFile.Save`).
    fn ytd_bytes(&self) -> Result<Vec<u8>, String> {
        let mut d = self.dict.clone().ok_or("not a texture dictionary")?;
        let mut textures = (*self.textures).clone();
        textures.sort_by_key(|t| t.name_hash);
        d.hashes = textures.iter().map(|t| t.name_hash).collect();
        d.textures = textures;
        d.to_resource_bytes()
            .map_err(|e| format!("{}: {e}", self.name))
    }

    /// `SaveYTD`.
    fn save_ytd(&mut self, ctx: &egui::Context, cx: &mut ViewCtx<'_>, save_as: bool) {
        if self.save.is_some() {
            return;
        }
        let data = match self.ytd_bytes() {
            Ok(d) => d,
            Err(e) => {
                cx.toasts.error(e);
                return;
            }
        };
        let in_place = !save_as && cx.edit_mode;
        match (&self.source, in_place) {
            (Some(FileSource::Entry(e)), true) => {
                // the explorer writes the archive and reports the result
                cx.actions.push(AppAction::SaveEntry(e.clone(), data));
                self.modified = false;
                self.saved_at = Some("YTD file sent to the explorer for saving".to_string());
            }
            (Some(FileSource::Disk(p)), true) => match std::fs::write(p, data) {
                Ok(()) => self.saved(),
                Err(e) => cx.toasts.error(format!("{}: {e}", p.display())),
            },
            _ => {
                let name = self.name.clone();
                let job = Pending::spawn_thread(ctx, "saving", move || {
                    let Some(path) = rfd::FileDialog::new()
                        .set_file_name(&name)
                        .add_filter("YTD files", &["ytd"])
                        .add_filter("All files", &["*"])
                        .save_file()
                    else {
                        return Ok(String::new());
                    };
                    std::fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))?;
                    Ok(format!("saved {}", path.display()))
                });
                self.save = Some((SaveKind::Ytd, job));
            }
        }
    }

    fn saved(&mut self) {
        self.modified = false;
        self.saved_at = Some("YTD file saved successfully".to_string());
    }

    /// `SaveTextureAs`.
    fn save_texture_as(&mut self, ctx: &egui::Context) {
        let Some(t) = self.current().cloned() else {
            return;
        };
        if self.save.is_some() {
            return;
        }
        let stem = safe_name(&t.name, t.name_hash);
        let job = super::save_as_job(
            ctx,
            format!("{stem}.dds"),
            ("DDS files", &["dds"]),
            move || texture_dds(&t),
        );
        self.save = Some((SaveKind::Other, job));
    }

    /// `SaveAllTextures`.
    fn save_all_textures(&mut self, ctx: &egui::Context) {
        if self.save.is_some() {
            return;
        }
        let all = self.textures.clone();
        let job = Pending::spawn_thread(ctx, "exporting", move || {
            let Some(dir) = rfd::FileDialog::new().pick_folder() else {
                return Ok(String::new());
            };
            export_textures(&all, &dir, false)
        });
        self.save = Some((SaveKind::Other, job));
    }

    fn poll(&mut self, ctx: &egui::Context, cx: &mut ViewCtx<'_>) {
        if let Some((kind, j)) = &mut self.save
            && let Some(r) = j.poll()
        {
            let kind = *kind;
            self.save = None;
            match r {
                Ok(m) if m.is_empty() => {}
                Ok(m) => {
                    if kind == SaveKind::Ytd {
                        self.saved();
                    }
                    cx.toasts.info(m);
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        if let Some((kind, j)) = &mut self.pick
            && let Some(r) = j.poll()
        {
            let kind = *kind;
            self.pick = None;
            let mut ok = Vec::new();
            for (path, t) in r.unwrap_or_default() {
                match t {
                    Ok(t) => ok.push(t),
                    Err(_) => cx.toasts.error(format!(
                        "Unable to load {}.\nAre you sure it's a valid .dds file?",
                        path.display()
                    )),
                }
            }
            match kind {
                Pick::Add => self.add_textures(ok, cx),
                Pick::Replace => {
                    if let Some(t) = ok.into_iter().next() {
                        self.replace_texture(t);
                    }
                }
            }
        }
        if let Some((rev, p)) = &mut self.decoding
            && let Some(r) = p.poll()
        {
            let rev = *rev;
            self.decoding = None;
            if rev == self.revision {
                match r {
                    Ok(d) => self.decoded = Some(d),
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if let Some(i) = self.selected {
            let have = self.decoded.as_ref().map(|d| (d.index, d.mip));
            if have != Some((i, self.mip)) && self.decoding.is_none() && self.error.is_none() {
                let mip = self.mip;
                let textures = self.textures.clone();
                let job = Pending::spawn(ctx, "decoding texture", move || {
                    let t = textures.get(i).ok_or("no texture")?;
                    let (width, height, rgba) = decode_rgba8(t, mip)
                        .map_err(|e| format!("Error reading texture mip: {e}"))?;
                    Ok(Decoded {
                        index: i,
                        mip,
                        width,
                        height,
                        rgba,
                    })
                });
                self.decoding = Some((self.revision, job));
            }
        }
        if let Some(d) = &self.decoded {
            let fresh = self
                .handle
                .as_ref()
                .is_some_and(|(i, m, _)| (*i, *m) == (d.index, d.mip));
            if !fresh {
                let n = (d.width * d.height * 4) as usize;
                let mut px = d.rgba.clone();
                px.resize(n, 0);
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [d.width as usize, d.height as usize],
                    &px,
                );
                let h = ctx.load_texture(
                    format!("cw_tex_{}_{}", self.name, d.index),
                    img,
                    egui::TextureOptions::NEAREST,
                );
                self.handle = Some((d.index, d.mip, h));
            }
        }
    }

    fn count_str(&self) -> String {
        let n = self.textures.len();
        format!("{n} texture{}", if n != 1 { "s" } else { "" })
    }

    fn status(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        let mut s = self.count_str();
        if let Some(t) = self.current() {
            let mip = self.mip.min((t.levels.max(1) - 1) as usize);
            s = format!(
                "{s}. {}, mip {mip}, {} x {}",
                t.name,
                t.mip_width(mip),
                t.mip_height(mip)
            );
        }
        if let Some(m) = &self.saved_at
            && !self.modified
        {
            s = format!("{s}. {m}");
        }
        s
    }

    fn file_menu(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ctx = ui.ctx().clone();
        let is_ytd = self.dict.is_some();
        let (save, save_as) = if is_ytd {
            (
                format!("Save {}", self.name),
                format!("Save {} As...", self.name),
            )
        } else {
            ("Save YTD".to_string(), "Save YTD As...".to_string())
        };
        let can_save = is_ytd && cx.edit_mode && self.source.is_some();
        if ui
            .add_enabled(can_save, egui::Button::new(save))
            .on_disabled_hover_text("Enable Edit mode in the explorer to save in place")
            .clicked()
        {
            self.save_ytd(&ctx, cx, false);
            ui.close();
        }
        if ui.add_enabled(is_ytd, egui::Button::new(save_as)).clicked() {
            self.save_ytd(&ctx, cx, true);
            ui.close();
        }
        let tex_label = match self.current() {
            Some(t) => format!("Save {}.dds As...", t.name),
            None => "Save Texture As...".to_string(),
        };
        if ui
            .add_enabled(self.current().is_some(), egui::Button::new(tex_label))
            .clicked()
        {
            self.save_texture_as(&ctx);
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(
                !self.textures.is_empty(),
                egui::Button::new("Save All Textures..."),
            )
            .clicked()
        {
            self.save_all_textures(&ctx);
            ui.close();
        }
    }

    fn list_ui(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        TableBuilder::new(ui)
            .id_salt("tex_list")
            .striped(true)
            .sense(egui::Sense::click())
            .auto_shrink([false, false])
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::exact(80.0))
            .header(20.0, |mut h| {
                h.col(|ui| {
                    ui.strong("Name");
                });
                h.col(|ui| {
                    ui.strong("Size");
                });
            })
            .body(|body| {
                body.rows(18.0, self.textures.len(), |mut row| {
                    let i = row.index();
                    let t = &self.textures[i];
                    row.set_selected(Some(i) == self.selected);
                    row.col(|ui| {
                        ui.label(&t.name).on_hover_text(&t.name);
                    });
                    row.col(|ui| {
                        ui.label(format!("{} x {}", t.width, t.height));
                    });
                    if row.response().clicked() {
                        clicked = Some(i);
                    }
                });
            });
        if let Some(i) = clicked
            && Some(i) != self.selected
        {
            self.select(Some(i));
        }
    }

    fn texture_tab(&mut self, ui: &mut egui::Ui) {
        let levels = self.current().map_or(1, |t| t.levels.max(1) as usize);
        let dims = match self.current() {
            Some(t) => {
                let m = self.mip.min(levels - 1);
                format!("{} x {}", t.mip_width(m), t.mip_height(m))
            }
            None => "-".to_string(),
        };
        egui::Panel::bottom("tex_mip_row")
            .resizable(false)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Mip:");
                    ui.label(self.mip.to_string());
                    let mut m = self.mip;
                    ui.add_enabled(
                        levels > 1,
                        egui::Slider::new(&mut m, 0..=levels - 1).show_value(false),
                    );
                    if m != self.mip {
                        self.mip = m;
                        self.error = None;
                    }
                    ui.label(dims);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let text = if self.zoom <= 0.0 {
                            "Fill".to_string()
                        } else {
                            format!("{:.0}%", self.zoom * 100.0)
                        };
                        egui::ComboBox::from_id_salt("tex_zoom")
                            .selected_text(text)
                            .width(70.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.zoom, 0.0, "Fill");
                                ui.selectable_value(&mut self.zoom, 1.0, "100%");
                                ui.selectable_value(&mut self.zoom, 2.0, "200%");
                            });
                        ui.label("Zoom:");
                    });
                });
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_gray(169));
            let Some((_, _, h)) = &self.handle else {
                return;
            };
            let size = h.resolution_vec2();
            if self.zoom <= 0.0 {
                // stretch the image to the area keeping its aspect (`PictureBoxSizeMode.Zoom`)
                let k = (rect.width() / size.x).min(rect.height() / size.y);
                let r = egui::Rect::from_center_size(rect.center(), size * k);
                ui.put(r, egui::Image::new((h.id(), size * k)));
            } else {
                let zoom = self.zoom;
                egui::ScrollArea::both()
                    .id_salt("tex_zoom_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(egui::Image::new((h.id(), size * zoom)));
                    });
            }
        });
    }

    fn details_tab(&mut self, ui: &mut egui::Ui) {
        let Some(t) = self.current() else { return };
        let usage = match t.usage() {
            Some(u) => format!("{u:?}"),
            None => (t.usage_data & 0x1F).to_string(),
        };
        let rows: Vec<(&str, String)> = vec![
            ("Name", t.name.clone()),
            ("NameHash", t.name_hash.to_string()),
            ("Width", t.width.to_string()),
            ("Height", t.height.to_string()),
            ("Depth", t.depth.to_string()),
            ("Stride", t.stride.to_string()),
            ("Format", t.format.name()),
            ("Levels", t.levels.to_string()),
            ("Usage", usage),
            ("UsageFlags", t.usage_flags().to_string()),
            ("Unknown_30h", t.unknown_30h.to_string()),
            ("Unknown_32h", t.unknown_32h.to_string()),
            ("ExtraFlags", t.extra_flags.to_string()),
            ("MemoryUsage", format_size(t.data.len() as u64)),
        ];
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("tex_details")
                    .num_columns(2)
                    .striped(true)
                    .spacing([24.0, 4.0])
                    .show(ui, |ui| {
                        for (k, v) in rows {
                            ui.label(k);
                            ui.label(v);
                            ui.end_row();
                        }
                    });
            });
    }
}

/// `OpenDDSFiles`: every `.dds` file as a texture named after the file.
fn load_dds_files(files: Vec<PathBuf>) -> Vec<LoadedDds> {
    files
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dds")))
        .map(|p| {
            let r = std::fs::read(&p)
                .map_err(|e| e.to_string())
                .and_then(|b| from_dds(&b).map_err(|e| e.to_string()))
                .map(|mut t| {
                    let stem = p
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    t.set_name_and_hash(&stem);
                    t
                });
            (p, r)
        })
        .collect()
}

impl Viewer for TextureViewer {
    fn title(&self) -> String {
        format!("{}{}", self.name, if self.modified { "*" } else { "" })
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, cx);
        let editable = self.dict.is_some();

        egui::Panel::top("tex_menu")
            .resizable(false)
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button("File", |ui| self.file_menu(ui, cx));
                });
            });
        egui::Panel::bottom("tex_status")
            .resizable(false)
            .show(ui, |ui| {
                ui.label(self.status());
            });
        egui::Panel::left("tex_list_panel")
            .resizable(true)
            .default_size(257.0)
            .size_range(200.0..=800.0)
            .show(ui, |ui| {
                egui::Panel::bottom("tex_list_buttons")
                    .resizable(false)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let sel = editable && self.current().is_some();
                            if ui
                                .add_enabled(editable, egui::Button::new("Add..."))
                                .clicked()
                            {
                                self.pick_dds(&ctx, Pick::Add);
                            }
                            if ui.add_enabled(sel, egui::Button::new("Remove")).clicked() {
                                self.remove_texture();
                            }
                            if ui
                                .add_enabled(sel, egui::Button::new("Replace..."))
                                .clicked()
                            {
                                self.pick_dds(&ctx, Pick::Replace);
                            }
                        });
                    });
                egui::CentralPanel::no_frame().show(ui, |ui| self.list_ui(ui));
            });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name:");
                let r = ui.add_enabled(
                    editable && self.current().is_some(),
                    egui::TextEdit::singleline(&mut self.name_edit).desired_width(271.0),
                );
                if r.changed() {
                    let n = self.name_edit.clone();
                    self.rename_texture(&n);
                }
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Texture, "Texture");
                ui.selectable_value(&mut self.tab, Tab::Details, "Details");
            });
            ui.separator();
            match self.tab {
                Tab::Texture => self.texture_tab(ui),
                Tab::Details => self.details_tab(ui),
            }
        });
        if self.decoding.is_some() || self.save.is_some() || self.pick.is_some() {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_resource::texture::TextureFormat;

    fn tex(name: &str, w: u16, fill: u8) -> Texture {
        let mut t = Texture::default();
        t.base.width = w;
        t.base.height = w;
        t.base.depth = 1;
        t.base.levels = 1;
        t.base.format = TextureFormat::A8R8G8B8;
        t.base.stride = w * 4;
        t.base.data = vec![fill; w as usize * w as usize * 4];
        t.set_name_and_hash(name);
        t
    }

    /// Add, replace, rename and remove like `YtdForm`, then save and read the `.ytd` back.
    #[test]
    fn edits_survive_a_save() {
        let mut v =
            TextureViewer::from_textures("t.ytd".into(), vec![tex("b", 4, 1), tex("a", 8, 2)]);
        v.dict = Some(TextureDictionary::new_empty());
        assert_eq!(v.textures[0].name, "a", "sorted by name");
        // replace `a` with a DDS that went through the DDS writer and reader
        let dds = cw_resource::dds::to_dds(&tex("other", 16, 9)).unwrap();
        let mut new = from_dds(&dds).unwrap();
        new.set_name_and_hash("other");
        v.select(Some(0));
        v.textures = Arc::new({
            let mut t = (*v.textures).clone();
            t[0].base.usage_data = 0x21;
            t
        });
        v.replace_texture(new);
        let a = v.current().unwrap();
        assert_eq!((a.name.as_str(), a.width, a.usage_data), ("a", 16, 0x21));
        assert!(v.modified);
        v.rename_texture("renamed");
        v.select(Some(1));
        v.remove_texture();
        assert_eq!(v.textures.len(), 1);
        let bytes = v.ytd_bytes().unwrap();
        let raw = cw_resource::builder::parse_rsc7(&bytes).unwrap();
        let d = TextureDictionary::from_resource(&raw).unwrap();
        assert_eq!(d.textures.len(), 1);
        let t = &d.textures[0];
        assert_eq!((t.name.as_str(), t.width, t.height), ("renamed", 16, 16));
        assert_eq!(t.name_hash, cw_core::joaat_lower("renamed"));
        assert_eq!(t.data, vec![9u8; 16 * 16 * 4]);
    }
}
