//! Bulk extraction tools (`ExtractRawForm`, `ExtractTexForm`, scripts, shaders) and the RPF
//! contents search (`BinarySearchForm`). All work runs on a worker thread with abort.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use cw_render::egui;
use cw_rpf::RpfManager;
use egui_extras::{Column, TableBuilder};
use parking_lot::Mutex;

use crate::convert::ModelFile;
use crate::game::Pending;

/// What a job does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Extract raw files by name match.
    Raw,
    /// Extract textures as DDS.
    Textures,
    /// Extract .ysc scripts.
    Scripts,
    /// Extract .fxc shaders.
    Shaders,
    /// Search RPF contents.
    Search,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Raw => "Extract raw files",
            Kind::Textures => "Extract textures",
            Kind::Scripts => "Extract scripts",
            Kind::Shaders => "Extract shaders",
            Kind::Search => "Binary search",
        }
    }
}

/// Stored results are capped so a very common needle cannot exhaust memory (the count goes on).
const MAX_RESULTS: usize = 2_000_000;

/// One search hit.
struct SearchResult {
    path: String,
    offset: i64,
}

#[derive(Default)]
struct Shared {
    abort: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
    status: Mutex<String>,
    results: Mutex<Vec<SearchResult>>,
}

impl Shared {
    fn set_status(&self, s: impl Into<String>) {
        *self.status.lock() = s.into();
    }
}

/// What the worker should do (copied from the UI state when the job starts).
struct Params {
    kind: Kind,
    folder: PathBuf,
    // raw
    matchstr: String,
    ends_with: bool,
    compress: bool,
    // textures
    from: [bool; 4],
    // search
    needle: Vec<u8>,
    rev: Vec<u8>,
    casesen: bool,
    both: bool,
    ignore: Option<Vec<String>>,
    only: Option<Vec<String>>,
}

/// One tool window.
pub struct ExtractTool {
    kind: Kind,
    /// Window open.
    pub open: bool,
    folder: String,
    match_text: String,
    ends_with: bool,
    compress: bool,
    /// ytd, ydr, ydd, yft
    tex_from: [bool; 4],
    query: String,
    hex: bool,
    case: bool,
    both: bool,
    ignore_on: bool,
    ignore_text: String,
    only_on: bool,
    only_text: String,
    shared: Arc<Shared>,
    job: Option<Pending<()>>,
}

/// Modal-style message box (blocks the UI like `MessageBox.Show`).
fn message(title: &str, text: &str) {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(text)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

fn dir_has_ysc(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if dir_has_ysc(&p) {
                return true;
            }
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ysc")) {
            return true;
        }
    }
    false
}

impl ExtractTool {
    /// New window of `kind`.
    pub fn new(kind: Kind) -> Self {
        let shared = Shared::default();
        shared.set_status(if kind == Kind::Search {
            "Ready"
        } else {
            "Ready to extract."
        });
        Self {
            kind,
            open: false,
            folder: String::new(),
            match_text: ".ymt".into(),
            ends_with: true,
            compress: false,
            tex_from: [false, true, true, true],
            query: String::new(),
            hex: false,
            case: false,
            both: true,
            ignore_on: true,
            ignore_text: ".ydr, .ydd, .ytd, .yft, .ybn, .ycd, .awc, .bik".into(),
            only_on: false,
            only_text: ".ysc, .rel".into(),
            shared: Arc::new(shared),
            job: None,
        }
    }

    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context, manager: Option<&Arc<RpfManager>>) {
        if let Some(j) = &mut self.job
            && let Some(r) = j.poll()
        {
            self.job = None;
            if let Err(e) = r {
                self.shared.set_status(format!("Error: {e}"));
            }
        }
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new(self.kind.title())
            .open(&mut open)
            .default_width(520.0)
            .min_size([300.0, 200.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                if manager.is_none() {
                    ui.label("Game files are not loaded.");
                    return;
                }
                if self.kind == Kind::Search {
                    self.search_ui(ctx, ui, manager);
                } else {
                    self.extract_ui(ctx, ui, manager);
                }
            });
        self.open = open;
    }

    fn extract_ui(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        manager: Option<&Arc<RpfManager>>,
    ) {
        let kind = self.kind;
        let running = self.job.is_some();
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.label("Output folder:");
                ui.add(egui::TextEdit::singleline(&mut self.folder).desired_width(320.0));
                if ui.button("...").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    self.folder = p.to_string_lossy().into_owned();
                }
            });
            if kind == Kind::Raw {
                ui.horizontal(|ui| {
                    ui.label("File match:");
                    ui.add(egui::TextEdit::singleline(&mut self.match_text).desired_width(160.0));
                    ui.radio_value(&mut self.ends_with, true, "Ends with");
                    ui.radio_value(&mut self.ends_with, false, "Contains");
                });
                ui.checkbox(&mut self.compress, "Compress files");
            }
            if kind == Kind::Textures {
                ui.horizontal(|ui| {
                    ui.label("From files:");
                    for (i, n) in ["ytd", "ydr", "ydd", "yft"].into_iter().enumerate() {
                        ui.checkbox(&mut self.tex_from[i], n);
                    }
                });
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!running, egui::Button::new("Extract"))
                .clicked()
                && let Some(m) = manager
            {
                self.start(ctx, m.clone());
            }
            if ui
                .add_enabled(running, egui::Button::new("Abort"))
                .clicked()
            {
                self.shared.abort.store(true, Ordering::Relaxed);
            }
            if running {
                ui.spinner();
            }
        });
        let (d, t) = (
            self.shared.done.load(Ordering::Relaxed),
            self.shared.total.load(Ordering::Relaxed),
        );
        if running && t > 0 {
            ui.add(egui::ProgressBar::new(d as f32 / t as f32).text(format!("{d} / {t}")));
        }
        if running {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        ui.label(self.shared.status.lock().clone());
    }

    fn search_ui(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        manager: Option<&Arc<RpfManager>>,
    ) {
        let running = self.job.is_some();
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Search in files for:");
                ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(220.0));
                ui.radio_value(&mut self.hex, false, "Text");
                ui.radio_value(&mut self.hex, true, "Hex");
                if self.hex {
                    // hex searches are always case-sensitive
                    let mut forced = true;
                    ui.add_enabled(false, egui::Checkbox::new(&mut forced, "Case-sensitive"));
                } else {
                    ui.checkbox(&mut self.case, "Case-sensitive");
                }
                ui.checkbox(&mut self.both, "Both directions");
            });
            ui.horizontal(|ui| {
                if ui.checkbox(&mut self.ignore_on, "Ignore:").changed() && self.ignore_on {
                    self.only_on = false;
                }
                ui.add_enabled(
                    self.ignore_on,
                    egui::TextEdit::singleline(&mut self.ignore_text).desired_width(250.0),
                );
            });
            ui.horizontal(|ui| {
                if ui.checkbox(&mut self.only_on, "Only:").changed() && self.only_on {
                    self.ignore_on = false;
                }
                ui.add_enabled(
                    self.only_on,
                    egui::TextEdit::singleline(&mut self.only_text).desired_width(250.0),
                );
            });
        });
        let nres = self.shared.results.lock().len();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!running, egui::Button::new("Search"))
                .clicked()
                && let Some(m) = manager
            {
                self.start(ctx, m.clone());
            }
            if ui
                .add_enabled(running, egui::Button::new("Abort"))
                .clicked()
            {
                self.shared.abort.store(true, Ordering::Relaxed);
            }
            if ui
                .add_enabled(!running && nres > 0, egui::Button::new("Save results..."))
                .clicked()
            {
                self.save_results();
            }
            if running {
                ui.spinner();
            }
        });
        if running {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let h = 320.0;
        {
            let res = self.shared.results.lock();
            ui.set_min_width(480.0);
            TableBuilder::new(ui)
                .id_salt("search_results")
                .striped(true)
                .max_scroll_height(h)
                .column(
                    Column::initial(360.0)
                        .at_least(240.0)
                        .resizable(true)
                        .clip(true),
                )
                .column(Column::initial(90.0).clip(true))
                .header(18.0, |mut hd| {
                    hd.col(|ui| {
                        ui.strong("File");
                    });
                    hd.col(|ui| {
                        ui.strong("Offset");
                    });
                })
                .body(|body| {
                    body.rows(18.0, res.len(), |mut row| {
                        let r = &res[row.index()];
                        row.col(|ui| {
                            ui.label(&r.path).on_hover_text(&r.path);
                        });
                        row.col(|ui| {
                            ui.label(r.offset.to_string());
                        });
                    });
                });
        }
        ui.label(self.shared.status.lock().clone());
    }

    /// `RpfSearchSaveResultsButton_Click`.
    fn save_results(&self) {
        let Some(p) = rfd::FileDialog::new()
            .set_file_name("SearchResults.txt")
            .add_filter("Text files", &["txt"])
            .add_filter("All files", &["*"])
            .save_file()
        else {
            return;
        };
        let mut sb = format!(
            "CodeWalker Search Results for \"{}\"\r\n[File path], [Byte offset]\r\n",
            self.query
        );
        for r in self.shared.results.lock().iter() {
            sb.push_str(&format!("{}, {}\r\n", r.path, r.offset));
        }
        if let Err(e) = std::fs::write(&p, sb) {
            message("Save results", &format!("Could not save the results: {e}"));
        }
    }

    /// Validate the inputs like the CodeWalker forms and start the worker.
    fn start(&mut self, ctx: &egui::Context, m: Arc<RpfManager>) {
        let kind = self.kind;
        let mut p = Params {
            kind,
            folder: PathBuf::from(self.folder.trim()),
            matchstr: self.match_text.clone(),
            ends_with: self.ends_with,
            compress: self.compress,
            from: self.tex_from,
            needle: Vec::new(),
            rev: Vec::new(),
            casesen: false,
            both: self.both,
            ignore: None,
            only: None,
        };
        if kind == Kind::Search {
            if self.query.is_empty() {
                message("Binary search", "Please enter a search term.");
                return;
            }
            let hex = self.hex;
            p.casesen = self.case || hex;
            let mut txt = self.query.clone();
            if !p.casesen {
                txt = txt.to_lowercase();
            }
            if hex {
                if txt.chars().count() < 2 {
                    message(
                        "Binary search",
                        "Please enter at least one byte of hex (2 characters).",
                    );
                    return;
                }
                let cs: Vec<char> = txt.chars().collect();
                let mut bytes = Vec::new();
                for pair in cs.as_chunks::<2>().0 {
                    if !pair.iter().all(|c| c.is_ascii_hexdigit()) {
                        message("Binary search", "Please enter a valid hex string.");
                        return;
                    }
                    let s: String = pair.iter().collect();
                    bytes.push(u8::from_str_radix(&s, 16).unwrap_or(0));
                }
                p.needle = bytes;
            } else {
                p.needle = txt.chars().map(|c| c as u32 as u8).collect();
            }
            p.rev = p.needle.iter().rev().copied().collect();
            let exts = |on: bool, t: &str| {
                on.then(|| {
                    t.split(',')
                        .map(|s| s.trim().to_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
            };
            p.ignore = exts(self.ignore_on, &self.ignore_text);
            p.only = exts(self.only_on, &self.only_text);
        } else {
            if !p.folder.is_dir() {
                message(
                    kind.title(),
                    &format!("Folder doesn't exist: {}", self.folder),
                );
                return;
            }
            if kind == Kind::Raw && p.matchstr.chars().count() < 3 {
                message(kind.title(), "Please enter at least 3 characters to match.");
                return;
            }
            if kind == Kind::Scripts
                && dir_has_ysc(&p.folder)
                && rfd::MessageDialog::new()
                    .set_title("Output folder already contains .ysc files")
                    .set_description(
                        "Output folder already contains .ysc files. Are you sure you want to continue?",
                    )
                    .set_buttons(rfd::MessageButtons::OkCancel)
                    .show()
                    != rfd::MessageDialogResult::Ok
            {
                return;
            }
        }
        let sh = Arc::new(Shared::default());
        self.shared = sh.clone();
        self.job = Some(Pending::spawn_thread(ctx, kind.title(), move || {
            run(&m, &p, &sh)
        }));
    }
}

/// `LowerCaseByte`.
fn lower(b: u8) -> u8 {
    if b.is_ascii_uppercase() { b + 32 } else { b }
}

/// `hh:mm:ss` of an elapsed duration.
fn hms(t: Instant) -> String {
    let s = t.elapsed().as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn run(m: &RpfManager, p: &Params, sh: &Shared) -> Result<(), String> {
    match p.kind {
        Kind::Search => search(m, p, sh),
        Kind::Textures => extract_textures(m, p, sh),
        Kind::Raw => extract_raw(m, p, sh),
        Kind::Scripts | Kind::Shaders => extract_simple(m, p, sh),
    }
}

/// `RpfSearch`: scan every file entry of every archive.
fn search(m: &RpfManager, p: &Params, sh: &Shared) -> Result<(), String> {
    let start = Instant::now();
    let total = m
        .iter_entries()
        .filter(|e| !e.entry().is_directory())
        .count();
    sh.total.store(total, Ordering::Relaxed);
    let bytelen = p.needle.len();
    let mut cur = 0usize;
    let mut count = 0usize;
    for e in m.iter_entries() {
        if sh.abort.load(Ordering::Relaxed) {
            sh.set_status(format!("{} - Search aborted.", hms(start)));
            return Ok(());
        }
        let en = e.entry();
        if en.is_directory() {
            continue;
        }
        cur += 1;
        sh.done.store(cur, Ordering::Relaxed);
        let nl = &en.name_lower;
        if nl.ends_with(".rpf") {
            continue;
        }
        if let Some(only) = &p.only
            && !only.iter().any(|x| nl.ends_with(x.as_str()))
        {
            continue;
        }
        if let Some(ign) = &p.ignore
            && ign.iter().any(|x| nl.ends_with(x.as_str()))
        {
            continue;
        }
        sh.set_status(format!(
            "{} - Searching {}/{} : {}",
            hms(start),
            cur,
            total,
            e.path()
        ));
        let Ok(data) = e.extract_file() else { continue };
        let (mut h1, mut h2) = (0usize, 0usize);
        for (i, &raw) in data.iter().enumerate() {
            let b = if p.casesen { raw } else { lower(raw) };
            if b == p.needle[h1] {
                h1 += 1;
            } else {
                h1 = 0;
            }
            let mut hit = false;
            if h1 == bytelen {
                hit = true;
                h1 = 0;
            }
            if hit {
                push_result(sh, &e, i as i64 - bytelen as i64);
                count += 1;
                hit = false;
            }
            if p.both {
                if b == p.rev[h2] {
                    h2 += 1;
                } else {
                    h2 = 0;
                }
                if h2 == bytelen {
                    hit = true;
                    h2 = 0;
                }
                if hit {
                    push_result(sh, &e, i as i64 - bytelen as i64);
                    count += 1;
                }
            }
        }
    }
    sh.set_status(format!(
        "{} - Search complete. {} results found.",
        hms(start),
        count
    ));
    Ok(())
}

fn push_result(sh: &Shared, e: &cw_rpf::EntryRef, offset: i64) {
    let mut r = sh.results.lock();
    if r.len() < MAX_RESULTS {
        r.push(SearchResult {
            path: e.path().to_string(),
            offset,
        });
    }
}

/// Write the `_errors.txt` of an extraction run.
fn finish(p: &Params, sh: &Shared, errors: &str) {
    let _ = std::fs::write(p.folder.join("_errors.txt"), errors);
    sh.set_status("Complete.");
}

fn record_error(sh: &Shared, errors: &mut String, name: &str, err: &str) {
    let line = format!("{name}: {err}");
    sh.set_status(line.clone());
    errors.push_str(&line);
    errors.push_str("\r\n");
}

/// `ExtractRawForm`.
fn extract_raw(m: &RpfManager, p: &Params, sh: &Shared) -> Result<(), String> {
    sh.set_status("Beginning file extraction...");
    sh.total.store(m.entry_count(), Ordering::Relaxed);
    let mut errors = String::new();
    for e in m.iter_entries() {
        sh.done.fetch_add(1, Ordering::Relaxed);
        if sh.abort.load(Ordering::Relaxed) {
            sh.set_status("Operation aborted");
            return Ok(());
        }
        let en = e.entry();
        if en.is_directory() {
            continue;
        }
        let hit = if p.ends_with {
            en.name_lower.ends_with(&p.matchstr)
        } else {
            en.name_lower.contains(&p.matchstr)
        };
        if !hit {
            continue;
        }
        sh.set_status(e.path().to_string());
        let res: Result<(), String> = (|| {
            let mut data = e.extract_file().map_err(|x| x.to_string())?;
            if p.compress {
                data = cw_rpf::write::compress_bytes(&data).map_err(|x| x.to_string())?;
            }
            if let Some(res) = en.as_resource() {
                // add the resource header like ResourceBuilder.AddResourceHeader
                let mut out = cw_rpf::rsc7::rsc7_header(
                    res.version(),
                    res.system_flags.0,
                    res.graphics_flags.0,
                )
                .to_vec();
                out.extend_from_slice(&data);
                data = out;
            }
            let name = e.name();
            let (stem, ext) = match name.rfind('.') {
                Some(i) => name.split_at(i),
                None => (name, ""),
            };
            let mut path = p.folder.join(format!("{stem}{ext}"));
            let mut c = 1;
            while path.exists() {
                path = p.folder.join(format!("{stem}_{c}{ext}"));
                c += 1;
            }
            std::fs::write(path, data).map_err(|x| x.to_string())
        })();
        if let Err(er) = res {
            record_error(sh, &mut errors, e.name(), &er);
        }
    }
    finish(p, sh, &errors);
    Ok(())
}

/// `ExtractTexForm`.
fn extract_textures(m: &RpfManager, p: &Params, sh: &Shared) -> Result<(), String> {
    use cw_resource::texture::TextureDictionary;
    sh.set_status("Beginning texture extraction...");
    sh.total.store(m.entry_count(), Ordering::Relaxed);
    let mut errors = String::new();
    let [by_ytd, by_ydr, by_ydd, by_yft] = p.from;
    for e in m.iter_entries() {
        sh.done.fetch_add(1, Ordering::Relaxed);
        if sh.abort.load(Ordering::Relaxed) {
            sh.set_status("Operation aborted");
            return Ok(());
        }
        let en = e.entry();
        let nl = &en.name_lower;
        let ext = if by_ytd && nl.ends_with(".ytd") {
            "ytd"
        } else if by_ydr && nl.ends_with(".ydr") {
            "ydr"
        } else if by_ydd && nl.ends_with(".ydd") {
            "ydd"
        } else if by_yft && nl.ends_with(".yft") {
            "yft"
        } else {
            continue;
        };
        if en.is_directory() {
            continue;
        }
        sh.set_status(e.path().to_string());
        let res: Result<(), String> = (|| {
            let raw = e.extract_resource().map_err(|_| "Couldn't load file.")?;
            if ext == "ytd" {
                let d = TextureDictionary::from_resource(&raw)
                    .map_err(|_| "Couldn't load texture dictionary.")?;
                if d.textures.is_empty() {
                    return Err("Texture dictionary had no entries...".into());
                }
                for t in &d.textures {
                    save_texture(t, e.name(), &p.folder)?;
                }
                return Ok(());
            }
            let model = ModelFile::parse(ext, &raw).map_err(|_| "Couldn't load file.")?;
            let sources = model.sources("", false);
            if ext == "ydd" && sources.is_empty() {
                return Err("Drawable dictionary had no items...".into());
            }
            let mut seen: Vec<*const TextureDictionary> = Vec::new();
            for s in sources {
                if let Some(td) = s.group.and_then(|g| g.texture_dictionary.as_ref()) {
                    let ptr = td as *const TextureDictionary;
                    if seen.contains(&ptr) {
                        continue;
                    }
                    seen.push(ptr);
                    for t in &td.textures {
                        save_texture(t, e.name(), &p.folder)?;
                    }
                }
            }
            Ok(())
        })();
        if let Err(er) = res {
            record_error(sh, &mut errors, e.name(), &er);
        }
    }
    finish(p, sh, &errors);
    Ok(())
}

/// `SaveTexture`: `<folder>\<entry name>_<texture name>.dds`, `_CopyN` on clashes.
fn save_texture(
    tex: &cw_resource::texture::Texture,
    entry_name: &str,
    folder: &Path,
) -> Result<(), String> {
    let dds = cw_resource::dds::to_dds(tex).map_err(|x| x.to_string())?;
    let base = format!("{entry_name}_{}", tex.name);
    let mut path = folder.join(format!("{base}.dds"));
    let mut c = 1;
    while path.exists() {
        path = folder.join(format!("{base}_Copy{c}.dds"));
        c += 1;
    }
    std::fs::write(path, dds).map_err(|x| x.to_string())
}

/// Scripts and shaders: write every matching file flat into the output folder.
fn extract_simple(m: &RpfManager, p: &Params, sh: &Shared) -> Result<(), String> {
    let want = if p.kind == Kind::Scripts {
        ".ysc"
    } else {
        ".fxc"
    };
    sh.set_status(if p.kind == Kind::Scripts {
        "Beginning script extraction..."
    } else {
        "Beginning shader extraction..."
    });
    sh.total.store(m.entry_count(), Ordering::Relaxed);
    let mut errors = String::new();
    for e in m.iter_entries() {
        sh.done.fetch_add(1, Ordering::Relaxed);
        if sh.abort.load(Ordering::Relaxed) {
            sh.set_status("Operation aborted");
            return Ok(());
        }
        let en = e.entry();
        if en.is_directory() || !en.name_lower.ends_with(want) {
            continue;
        }
        sh.set_status(e.path().to_string());
        let res: Result<(), String> = (|| {
            let data = e.extract_file().map_err(|x| x.to_string())?;
            std::fs::write(p.folder.join(e.name()), data).map_err(|x| x.to_string())
        })();
        if let Err(er) = res {
            record_error(sh, &mut errors, e.name(), &er);
        }
    }
    finish(p, sh, &errors);
    Ok(())
}
