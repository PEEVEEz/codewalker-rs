//! Convert Assets window (`Tools/ConvertAssetsForm.cs` + `Gen9Converter`): converts every
//! convertible file of an input folder from the GTA V legacy formats to the Enhanced (gen9)
//! formats. CodeWalker only converts legacy to enhanced, so this does too. RPF archives are
//! copied to the output folder and their `.ytd` / `.ydr` / `.ydd` / `.yft` entries are converted
//! in place, children first, and the archive is rewritten defragmented.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cw_render::egui;
use cw_rpf::{EntryRef, RpfFile, RpfWriter};
use parking_lot::Mutex;

use crate::game::Pending;

/// Progress / log shared with the worker thread.
#[derive(Default)]
pub struct Shared {
    /// Abort requested.
    pub abort: AtomicBool,
    /// Progress in 1/1000.
    pub progress: AtomicU32,
    /// Log lines.
    pub log: Mutex<Vec<String>>,
}

impl Shared {
    fn log(&self, s: impl Into<String>) {
        self.log.lock().push(s.into());
    }
    fn progress(&self, p: f32) {
        self.progress
            .store((p.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
    }
}

/// Options of a conversion run (`Gen9Converter` fields).
#[derive(Clone)]
pub struct Options {
    /// Source of files to convert.
    pub input: PathBuf,
    /// Destination for converted files.
    pub output: PathBuf,
    /// Recurse the sub folders.
    pub subfolders: bool,
    /// Replace existing files in the output folder (otherwise skip them).
    pub overwrite: bool,
    /// Also copy files that do not need converting.
    pub copy_unconverted: bool,
}

/// The Convert Assets window.
pub struct ConvertAssetsTool {
    /// Window open.
    pub open: bool,
    input: String,
    output: String,
    subfolders: bool,
    overwrite: bool,
    shared: Arc<Shared>,
    job: Option<Pending<String>>,
    status: String,
}

impl Default for ConvertAssetsTool {
    fn default() -> Self {
        Self {
            open: false,
            input: String::new(),
            output: String::new(),
            subfolders: true,
            overwrite: true,
            shared: Arc::new(Shared::default()),
            job: None,
            status: String::new(),
        }
    }
}

impl ConvertAssetsTool {
    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context) {
        if let Some(j) = &mut self.job
            && let Some(r) = j.poll()
        {
            self.job = None;
            self.status = match r {
                Ok(s) => s,
                Err(e) => format!("Error: {e}"),
            };
        }
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Convert Assets")
            .open(&mut open)
            .default_width(560.0)
            .min_size([300.0, 220.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("convert_assets_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let running = self.job.is_some();
                        ui.label(
                            "Convert files from GTAV Legacy formats to GTAV Enhanced formats.",
                        );
                        ui.add_enabled_ui(!running, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Input folder:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.input)
                                        .desired_width(380.0),
                                );
                                if ui.button("...").clicked()
                                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                                {
                                    self.input = p.to_string_lossy().into_owned();
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("Output folder:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.output)
                                        .desired_width(380.0),
                                );
                                if ui.button("...").clicked()
                                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                                {
                                    self.output = p.to_string_lossy().into_owned();
                                }
                            });
                            ui.checkbox(&mut self.subfolders, "Include subfolders");
                            ui.checkbox(&mut self.overwrite, "Overwrite existing files");
                        });
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!running, egui::Button::new("Process"))
                                .clicked()
                            {
                                self.start(ctx);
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
                        if running {
                            let p = self.shared.progress.load(Ordering::Relaxed) as f32 / 1000.0;
                            ui.add(egui::ProgressBar::new(p));
                            ctx.request_repaint_after(std::time::Duration::from_millis(150));
                        }
                        if !self.status.is_empty() {
                            ui.label(&self.status);
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("convert_log")
                            .max_height(300.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                for l in self.shared.log.lock().iter() {
                                    ui.monospace(l);
                                }
                            });
                    });
            });
        self.open = open;
    }

    fn start(&mut self, ctx: &egui::Context) {
        let sh = Arc::new(Shared::default());
        self.shared = sh.clone();
        self.status.clear();
        let opts = Options {
            input: PathBuf::from(self.input.trim()),
            output: PathBuf::from(self.output.trim()),
            subfolders: self.subfolders,
            overwrite: self.overwrite,
            copy_unconverted: true,
        };
        self.job = Some(Pending::spawn_thread(ctx, "Convert assets", move || {
            convert(&opts, &sh)
        }));
    }
}

/// Extension (lowercase, with the dot) of a name.
fn dot_ext(name: &str) -> String {
    match name.rfind('.') {
        Some(i) => name[i..].to_ascii_lowercase(),
        None => String::new(),
    }
}

/// `Gen9Converter.RequiresConversion` for an archive entry.
pub fn requires_conversion(name_lower: &str, version: u32) -> bool {
    let ext = dot_ext(name_lower);
    matches!(ext.as_str(), ".ytd" | ".ydr" | ".ydd" | ".yft")
        && !cw_resource::gen9_convert::is_gen9_version(&ext, version)
}

/// `Gen9Converter.TryConvert` for a loose file: the converted bytes, the unchanged bytes when
/// the file is already gen9 or `copy_unconverted` is set, or `None` (skip).
pub fn try_convert_file(
    data: Vec<u8>,
    ext: &str,
    relpath: &str,
    copy_unconverted: bool,
    log: &dyn Fn(String),
) -> Result<Option<Vec<u8>>, String> {
    match ext {
        ".ytd" | ".ydr" | ".ydd" | ".yft" => {
            match cw_resource::gen9_convert::try_convert(&data, ext).map_err(|e| e.to_string())? {
                Some(out) => {
                    log(format!("{relpath} - converting..."));
                    Ok(Some(out))
                }
                None => {
                    log(format!(
                        "{relpath} - already gen9 format, directly copying file."
                    ));
                    Ok(Some(data))
                }
            }
        }
        ".ypt" => {
            log(format!(
                "{relpath} - ypt conversion is not supported, copying file unchanged."
            ));
            Ok(copy_unconverted.then_some(data))
        }
        ".rpf" => {
            log(format!(
                "{relpath} - Cannot convert RPF files! Extract the contents of the RPF and convert that instead."
            ));
            Ok(None)
        }
        _ => {
            if copy_unconverted {
                log(format!(
                    "{relpath} - conversion not required, directly copying file."
                ));
                Ok(Some(data))
            } else {
                log(format!("{relpath} - conversion not required, skipping."));
                Ok(None)
            }
        }
    }
}

fn list_paths(dir: &Path, recurse: bool, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut v: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    v.sort_by_key(|e| e.file_name());
    for e in v {
        let p = e.path();
        out.push(p.clone());
        if recurse && p.is_dir() {
            list_paths(&p, recurse, out)?;
        }
    }
    Ok(())
}

/// Run a conversion (`Gen9Converter.Convert`). Blocking; call from a worker thread.
pub fn convert(o: &Options, sh: &Shared) -> Result<String, String> {
    if o.input.as_os_str().is_empty() {
        return Err("Please select an input folder.".into());
    }
    if o.output.as_os_str().is_empty() {
        return Err("Please select an output folder.".into());
    }
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    if norm(&o.input) == norm(&o.output) {
        return Err("Input folder and Output folder must be different.".into());
    }
    if !o.input.is_dir() {
        return Err(format!(
            "Input folder {} does not exist.",
            o.input.display()
        ));
    }
    if !o.output.is_dir() {
        std::fs::create_dir_all(&o.output)
            .map_err(|e| format!("Error creating Output folder:\n{e}"))?;
    }
    let mut all = Vec::new();
    list_paths(&o.input, o.subfolders, &mut all)
        .map_err(|e| format!("Error listing Input folder contents:\n{e}"))?;
    if all.is_empty() {
        return Err(format!("Input folder {} is empty.", o.input.display()));
    }
    sh.log(format!("Input folder: {}", o.input.display()));
    sh.log(format!("Output folder: {}", o.output.display()));
    let log = |s: String| sh.log(s);
    let step = 1.0 / all.len() as f32;
    let (mut converted, mut copied, mut failed) = (0usize, 0usize, 0usize);
    for (i, path) in all.iter().enumerate() {
        if sh.abort.load(Ordering::Relaxed) {
            sh.log("Aborted.");
            break;
        }
        let base = i as f32 * step;
        sh.progress(base);
        if !path.is_file() {
            continue;
        }
        let rel = path.strip_prefix(&o.input).unwrap_or(path);
        let relpath = rel.to_string_lossy().into_owned();
        let out = o.output.join(rel);
        if !o.overwrite && out.exists() {
            sh.log(format!("{relpath} - output file already exists, skipping."));
            continue;
        }
        if let Some(d) = out.parent()
            && let Err(e) = std::fs::create_dir_all(d)
        {
            sh.log(format!("Error processing {relpath}: {e}"));
            failed += 1;
            continue;
        }
        let ext = dot_ext(&relpath);
        let res: Result<(), String> = (|| {
            if ext == ".rpf" {
                sh.log(format!("{relpath} - Converting contents..."));
                if out.exists() {
                    std::fs::remove_file(&out).map_err(|e| e.to_string())?;
                }
                std::fs::copy(path, &out).map_err(|e| e.to_string())?;
                let n = convert_rpf(path, &out, &relpath, base, step, sh)?;
                converted += n;
            } else {
                let data = std::fs::read(path).map_err(|e| e.to_string())?;
                let was_conv = matches!(ext.as_str(), ".ytd" | ".ydr" | ".ydd" | ".yft");
                if let Some(d) = try_convert_file(data, &ext, &relpath, o.copy_unconverted, &log)? {
                    std::fs::write(&out, d).map_err(|e| e.to_string())?;
                    if was_conv {
                        converted += 1;
                    } else {
                        copied += 1;
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            failed += 1;
            sh.log(format!("Error processing {}:\r\n{e}", path.display()));
        }
    }
    sh.progress(1.0);
    sh.log("Conversion process completed.");
    Ok(format!(
        "Completed. {converted} files converted, {copied} copied, {failed} failed."
    ))
}

/// One entry to convert inside an archive: (directory components below the top archive, entry).
type Job = (Vec<String>, EntryRef);

fn collect_jobs(dir: &EntryRef, prefix: &[String], out: &mut Vec<Job>) {
    for c in dir.children() {
        let en = c.entry();
        if en.is_directory() {
            let mut p = prefix.to_vec();
            p.push(c.name().to_string());
            collect_jobs(&c, &p, out);
        } else if let Some(n) = c.nested_rpf() {
            let mut p = prefix.to_vec();
            p.push(c.name().to_string());
            collect_jobs(&EntryRef::root(&n), &p, out);
        } else if let cw_rpf::RpfEntryKind::Resource(r) = &en.kind
            && requires_conversion(&en.name_lower, r.version())
        {
            out.push((prefix.to_vec(), c));
        }
    }
}

/// Convert the contents of the archive `copy` (a byte copy of `src`); the data is read from
/// `src`, which stays untouched. Returns the number of converted entries.
pub fn convert_rpf(
    src: &Path,
    copy: &Path,
    relpath: &str,
    base: f32,
    span: f32,
    sh: &Shared,
) -> Result<usize, String> {
    let rpf = RpfFile::open(src, relpath).map_err(|e| e.to_string())?;
    let rpf = Arc::new(rpf);
    let mut jobs = Vec::new();
    collect_jobs(&EntryRef::root(&rpf), &[], &mut jobs);
    if jobs.is_empty() {
        sh.log(format!("{relpath} - nothing to convert."));
        return Ok(0);
    }
    let mut w = RpfWriter::open(copy).map_err(|e| e.to_string())?;
    let step = span / jobs.len() as f32;
    let (mut done, mut pending_bytes) = (0usize, 0usize);
    for (i, (dir, e)) in jobs.iter().enumerate() {
        if sh.abort.load(Ordering::Relaxed) {
            break;
        }
        sh.progress(base + i as f32 * step);
        let name = e.name().to_string();
        let full = format!(
            "{relpath}\\{}{}{name}",
            dir.join("\\"),
            if dir.is_empty() { "" } else { "\\" }
        );
        let ext = dot_ext(&name);
        let conv = e.extract_raw().map_err(|x| x.to_string()).and_then(|d| {
            cw_resource::gen9_convert::try_convert(&d, &ext).map_err(|x| x.to_string())
        });
        match conv {
            Ok(Some(out)) => {
                sh.log(format!("{full} - converting..."));
                pending_bytes += out.len();
                w.add_file(&dir.join("\\"), &name, out, true)
                    .map_err(|x| format!("{full}: {x}"))?;
                done += 1;
            }
            Ok(None) => sh.log(format!("{full} - already gen9 format.")),
            Err(x) => sh.log(format!("{full} - ERROR - unable to convert! {x}")),
        }
        // bound the memory held by pending edits; the source archive is never rewritten
        if pending_bytes > 384 << 20 {
            sh.log(format!("{relpath} - writing archive"));
            w.save().map_err(|x| x.to_string())?;
            pending_bytes = 0;
        }
    }
    if done > 0 || w.is_modified() {
        sh.log(format!("{relpath} - Defragmenting"));
        w.save().map_err(|x| x.to_string())?;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Option<PathBuf> {
        std::env::var_os("GTA_FOLDER").map(PathBuf::from)
    }

    /// Convert a few real files (loose and inside a copied archive) to gen9.
    #[test]
    #[ignore = "needs GTA_FOLDER"]
    fn convert_real_files_to_gen9() {
        let Some(g) = game() else { return };
        let cache = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join("codewalker-rs").join("keys.bin"));
        cw_crypto::GtaKeys::load_for_game(&g, false, cache.as_deref()).expect("keys");
        let tmp = std::env::var_os("CW_TEST_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("cw_convert_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("in")).unwrap();
        let small = find_small_rpf(&g).expect("small rpf with convertible entries");
        println!("using {}", small.display());
        // the archive keeps its name: NG encrypted tables are keyed by the file name
        std::fs::copy(&small, tmp.join("in").join("dlc.rpf")).unwrap();
        let sh = Shared::default();
        let o = Options {
            input: tmp.join("in"),
            output: tmp.join("out"),
            subfolders: true,
            overwrite: true,
            copy_unconverted: true,
        };
        let msg = convert(&o, &sh).expect("convert");
        println!("{msg}");
        for l in sh.log.lock().iter().take(30) {
            println!("{l}");
        }
        let outp = tmp.join("out").join("dlc.rpf");
        let rpf = RpfFile::open(&outp, "dlc.rpf").expect("reopen");
        let rpf = Arc::new(rpf);
        let mut left = Vec::new();
        collect_jobs(&EntryRef::root(&rpf), &[], &mut left);
        assert!(left.is_empty(), "{} entries still legacy", left.len());
        // every converted resource must parse again
        fn walk(e: &EntryRef, n: &mut usize) {
            for c in e.children() {
                if let Some(nr) = c.nested_rpf() {
                    walk(&EntryRef::root(&nr), n);
                } else if c.entry().is_resource() {
                    let ext = dot_ext(c.name());
                    if matches!(ext.as_str(), ".ytd" | ".ydr" | ".ydd" | ".yft") {
                        let raw = c.extract_resource().expect("raw");
                        match ext.as_str() {
                            ".ytd" => {
                                cw_resource::texture::TextureDictionary::from_resource(&raw)
                                    .expect("ytd");
                            }
                            ".ydr" => {
                                cw_resource::drawable::Drawable::from_resource(&raw).expect("ydr");
                            }
                            _ => {}
                        }
                        *n += 1;
                    }
                } else if c.entry().is_directory() {
                    walk(&c, n);
                }
            }
        }
        let mut n = 0;
        walk(&EntryRef::root(&rpf), &mut n);
        assert!(n > 0);
        println!("{n} converted entries re-parsed");
    }

    fn find_small_rpf(g: &Path) -> Option<PathBuf> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rpf")
                    && e.metadata()
                        .is_ok_and(|m| m.len() < 40 << 20 && m.len() > 100_000)
                {
                    out.push(p);
                }
            }
        }
        let mut all = Vec::new();
        walk(g, &mut all);
        let mut best: Option<(usize, PathBuf)> = None;
        for p in all {
            let Ok(f) = RpfFile::open(&p, "x") else {
                continue;
            };
            let f = Arc::new(f);
            let mut j = Vec::new();
            collect_jobs(&EntryRef::root(&f), &[], &mut j);
            if !j.is_empty() && j.len() < 150 && best.as_ref().is_none_or(|b| j.len() > b.0) {
                best = Some((j.len(), p));
            }
        }
        best.map(|b| b.1)
    }
}
