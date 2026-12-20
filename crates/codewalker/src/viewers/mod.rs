//! File viewers shown as dock tabs (ports of CodeWalker's `Forms/*`).
//!
//! A viewer is built on a worker thread by [`build_viewer`] (file loading and parsing never run
//! on the UI thread) and then drawn every frame through the [`Viewer`] trait. Viewers that need
//! the GPU upload their data lazily on the first frame.

pub mod anim;
pub mod audio;
pub mod cutscene;
pub mod cutscene_audio;
pub mod distant_lights;
pub mod fxc;
pub mod gamedata;
pub mod gtxd;
pub mod gxt2;
pub mod hex;
pub mod image;
pub mod model;
pub mod mrf;
pub mod particles;
pub mod paths;
pub mod peds;
pub mod records;
pub mod rel;
pub mod text;
pub mod texture;
pub mod vehicles;
pub mod viewenv;
pub mod yld;
pub mod ymap;

use std::path::PathBuf;
use std::sync::Arc;

use cw_render::{Renderer, egui};
use cw_rpf::RpfManager;

use crate::filetype::{FileSource, LoadedFile, ViewMode, file_type};
use crate::game::Pending;
use crate::toasts::Toasts;

/// Requests from tabs to the application.
pub enum AppAction {
    /// Open a file in a new tab.
    Open(FileSource, ViewMode),
    /// Open loose files from disk.
    OpenLoose(Vec<PathBuf>),
    /// Show the world view tab and teleport.
    ShowWorldAt(glam::Vec3),
    /// Show the Vehicles window with this model.
    ShowVehicle(String),
    /// Show the Peds window with this ped.
    ShowPed(String),
    /// Save new contents of an archive entry (explorer edit mode).
    SaveEntry(cw_rpf::EntryRef, Vec<u8>),
}

/// What a viewer can use while drawing.
pub struct ViewCtx<'a> {
    /// The shared renderer (`None` if wgpu is unavailable).
    pub renderer: Option<&'a mut Renderer>,
    /// Notifications.
    pub toasts: &'a mut Toasts,
    /// Requests to the app.
    pub actions: &'a mut Vec<AppAction>,
    /// The explorer is in edit mode (files may be saved in place).
    pub edit_mode: bool,
}

/// Scroll a side panel in both directions. The content lays out at the panel width (stretching
/// widgets, wrapping text); fixed-width rows that do not fit scroll sideways instead of being
/// cut off at the panel edge.
pub fn panel_scroll<R>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    add: impl FnOnce(&mut egui::Ui) -> R,
) {
    let w = (ui.available_width() - ui.spacing().scroll.allocated_width()).max(100.0);
    egui::ScrollArea::both()
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(w);
            ui.set_max_width(w);
            add(ui)
        });
}

/// Scroll a toolbar row sideways when it is wider than the panel (the row keeps its height).
pub fn toolbar_scroll<R>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    add: impl FnOnce(&mut egui::Ui) -> R,
) {
    egui::ScrollArea::horizontal()
        .id_salt(id_salt)
        .auto_shrink([false, true])
        .show(ui, add);
}

/// A file viewer.
pub trait Viewer: Send {
    /// Tab title.
    fn title(&self) -> String;
    /// Draw the viewer.
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>);
    /// Release GPU resources when the tab closes.
    fn on_close(&mut self, _renderer: Option<&mut Renderer>) {}
    /// Show the item named `name` (the Vehicles / Peds windows; others ignore it).
    fn select(&mut self, _name: &str) {}
}

/// Context for building viewers on a worker thread.
#[derive(Clone)]
pub struct OpenCtx {
    /// Game archives (for texture lookups).
    pub manager: Option<Arc<RpfManager>>,
    /// Device supports BC textures.
    pub supports_bc: bool,
}

/// Load `source` and build the viewer for `mode` (blocking; runs in a job).
pub fn build_viewer(
    source: FileSource,
    mode: ViewMode,
    ocx: OpenCtx,
) -> Result<Box<dyn Viewer>, String> {
    let file = source.load()?;
    let mode = match mode {
        ViewMode::Auto => file_type(&file.name).view,
        m => m,
    };
    build_for_file(file, mode, &ocx)
}

/// Build a viewer for an already loaded file.
pub fn build_for_file(
    file: LoadedFile,
    mode: ViewMode,
    ocx: &OpenCtx,
) -> Result<Box<dyn Viewer>, String> {
    Ok(match mode {
        ViewMode::Auto | ViewMode::Hex => Box::new(hex::HexViewer::new(&file)),
        ViewMode::Text => Box::new(text::TextViewer::from_file(&file)),
        ViewMode::Xml => match text::TextViewer::xml(&file) {
            Ok(v) => Box::new(v),
            // CodeWalker opens these in its MetaForm; we cannot convert them to XML yet, so show the
            // bytes instead of an error.
            Err(_) if matches!(file.ext.as_str(), "yed" | "yfd" | "ypdb") => {
                Box::new(hex::HexViewer::new(&file))
            }
            Err(e) => return Err(e),
        },
        ViewMode::Texture => Box::new(texture::TextureViewer::new(&file)?),
        ViewMode::Model => Box::new(model::ModelViewer::new(&file, ocx)?),
        ViewMode::Gxt2 => Box::new(gxt2::Gxt2Viewer::new(&file)?),
        ViewMode::Ynd => Box::new(paths::PathsViewer::ynd(&file)?),
        ViewMode::Ynv => Box::new(paths::PathsViewer::ynv(&file)?),
        ViewMode::Ymap => Box::new(ymap::YmapViewer::new(&file)?),
        ViewMode::CacheDat => Box::new(image::CacheDatViewer::new(&file)?),
        ViewMode::Heightmap => Box::new(image::ImageViewer::heightmap(&file)?),
        ViewMode::Watermap => Box::new(image::ImageViewer::watermap(&file)?),
        ViewMode::Image => Box::new(image::ImageViewer::png(&file)?),
        ViewMode::Awc => Box::new(audio::AwcViewer::new(&file)?),
        ViewMode::Rel => Box::new(rel::RelViewer::new(&file)?),
        ViewMode::Fxc => Box::new(fxc::FxcViewer::new(&file)?),
        ViewMode::Yvr => Box::new(records::RecordsViewer::yvr(&file)?),
        ViewMode::Ywr => Box::new(records::RecordsViewer::ywr(&file)?),
        ViewMode::Ypt => Box::new(particles::ParticlesViewer::new(&file, ocx)?),
        ViewMode::Yld => Box::new(yld::YldViewer::new(&file)?),
        ViewMode::Mrf => Box::new(mrf::MrfViewer::new(&file)?),
        ViewMode::Gtxd => Box::new(gtxd::GtxdViewer::new(&file)?),
        ViewMode::DistantLights => Box::new(distant_lights::DistantLightsViewer::new(&file)?),
    })
}

/// A tab whose viewer is still being built.
pub struct LoadingTab {
    /// Title.
    pub title: String,
    /// The job.
    pub pending: Pending<Box<dyn Viewer>>,
}

/// Show a centred spinner with a label.
pub fn spinner(ui: &mut egui::Ui, label: &str) {
    ui.centered_and_justified(|ui| {
        ui.horizontal_centered(|ui| {
            ui.spinner();
            ui.label(label);
        });
    });
}

/// "Save as" with a native dialog on a worker thread; writes the bytes produced by `data`.
pub fn save_as_job(
    ctx: &egui::Context,
    default_name: String,
    filter: (&'static str, &'static [&'static str]),
    data: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
) -> Pending<String> {
    Pending::spawn_thread(ctx, "saving", move || {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter(filter.0, filter.1)
            .add_filter("All files", &["*"])
            .save_file()
        else {
            return Ok(String::new());
        };
        let bytes = data()?;
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(format!("saved {}", path.display()))
    })
}

/// Poll an optional save job and report the result.
pub fn poll_save(job: &mut Option<Pending<String>>, toasts: &mut Toasts) {
    if let Some(j) = job
        && let Some(r) = j.poll()
    {
        *job = None;
        match r {
            Ok(m) if m.is_empty() => {}
            r => toasts.result(r),
        }
    }
}
