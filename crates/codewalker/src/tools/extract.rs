//! Bulk extraction tools: raw files by extension, textures (DDS), scripts and shaders, plus an
//! RPF contents search (`BinarySearchForm`). All work runs on a worker thread with abort.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use cw_render::egui;
use cw_rpf::RpfManager;
use parking_lot::Mutex;

use crate::game::Pending;

/// What a job does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Extract raw files by extension.
    Raw,
    /// Extract textures from YTD files as DDS.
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

#[derive(Default)]
struct Shared {
    abort: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
    log: Mutex<Vec<String>>,
}

/// One tool window.
pub struct ExtractTool {
    kind: Kind,
    /// Window open.
    pub open: bool,
    folder: String,
    exts: String,
    query: String,
    hex: bool,
    case: bool,
    shared: Arc<Shared>,
    job: Option<Pending<String>>,
    status: String,
}

impl ExtractTool {
    /// New window of `kind`.
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            open: false,
            folder: String::new(),
            exts: match kind {
                Kind::Scripts => ".ysc".into(),
                Kind::Shaders => ".fxc".into(),
                Kind::Textures => ".ytd".into(),
                _ => ".ysc, .rel".into(),
            },
            query: String::new(),
            hex: false,
            case: false,
            shared: Arc::new(Shared::default()),
            job: None,
            status: String::new(),
        }
    }

    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context, manager: Option<&Arc<RpfManager>>) {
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
        egui::Window::new(self.kind.title())
            .open(&mut open)
            .default_width(520.0)
            .min_size([300.0, 200.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("extract_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if manager.is_none() {
                            ui.label("Game files are not loaded.");
                            return;
                        }
                        let kind = self.kind;
                        if kind != Kind::Search {
                            ui.horizontal(|ui| {
                                ui.label("Output folder:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.folder)
                                        .desired_width(320.0),
                                );
                                if ui.button("Browse...").clicked()
                                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                                {
                                    self.folder = p.to_string_lossy().into_owned();
                                }
                            });
                        }
                        if matches!(kind, Kind::Raw | Kind::Search) {
                            ui.horizontal(|ui| {
                                ui.label(if kind == Kind::Raw {
                                    "Extensions:"
                                } else {
                                    "Only:"
                                });
                                ui.text_edit_singleline(&mut self.exts);
                            });
                        }
                        if kind == Kind::Search {
                            ui.horizontal(|ui| {
                                ui.label("Search for:");
                                ui.text_edit_singleline(&mut self.query);
                            });
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut self.hex, false, "Text");
                                ui.radio_value(&mut self.hex, true, "Hex");
                                ui.checkbox(&mut self.case, "Case-sensitive");
                            });
                        }
                        let running = self.job.is_some();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !running,
                                    egui::Button::new(if kind == Kind::Search {
                                        "Search"
                                    } else {
                                        "Start"
                                    }),
                                )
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
                            ui.add(
                                egui::ProgressBar::new(d as f32 / t as f32)
                                    .text(format!("{d} / {t}")),
                            );
                            ctx.request_repaint_after(std::time::Duration::from_millis(100));
                        }
                        if !self.status.is_empty() {
                            ui.label(&self.status);
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("extract_log")
                            .max_height(260.0)
                            .show(ui, |ui| {
                                for l in self.shared.log.lock().iter() {
                                    ui.monospace(l);
                                }
                            });
                    });
            });
        self.open = open;
    }

    fn start(&mut self, ctx: &egui::Context, m: Arc<RpfManager>) {
        let sh = Arc::new(Shared::default());
        self.shared = sh.clone();
        self.status.clear();
        let kind = self.kind;
        let folder = PathBuf::from(self.folder.trim());
        if kind != Kind::Search && folder.as_os_str().is_empty() {
            self.status = "Choose an output folder first.".into();
            return;
        }
        let exts: Vec<String> = self
            .exts
            .split([',', ';', ' '])
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.starts_with('.') {
                    s
                } else {
                    format!(".{s}")
                }
            })
            .collect();
        let needle = parse_needle(&self.query, self.hex, self.case);
        let case = self.case;
        self.job = Some(Pending::spawn_thread(ctx, kind.title(), move || {
            run(kind, &m, &folder, &exts, needle, case, &sh)
        }));
    }
}

fn parse_needle(q: &str, hex: bool, case: bool) -> Vec<u8> {
    if hex {
        let s: String = q.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        (0..s.len() / 2)
            .filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
            .collect()
    } else if case {
        q.as_bytes().to_vec()
    } else {
        q.to_ascii_lowercase().into_bytes()
    }
}

fn find(hay: &[u8], needle: &[u8], case: bool) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| {
        if case {
            w == needle
        } else {
            w.iter()
                .zip(needle)
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        }
    })
}

fn run(
    kind: Kind,
    m: &RpfManager,
    folder: &std::path::Path,
    exts: &[String],
    needle: Vec<u8>,
    case: bool,
    sh: &Shared,
) -> Result<String, String> {
    let want: Vec<&str> = match kind {
        Kind::Textures => vec![".ytd"],
        Kind::Scripts => vec![".ysc"],
        Kind::Shaders => vec![".fxc"],
        _ => exts.iter().map(|s| s.as_str()).collect(),
    };
    let entries: Vec<_> = m
        .iter_entries()
        .filter(|e| {
            let en = e.entry();
            !en.is_directory()
                && (en.is_resource() || en.is_binary())
                && (want.is_empty() || want.iter().any(|x| en.name_lower.ends_with(x)))
        })
        .collect();
    sh.total.store(entries.len(), Ordering::Relaxed);
    if kind == Kind::Search && needle.is_empty() {
        return Err("empty search".into());
    }
    let (mut ok, mut fail, mut hits) = (0usize, 0usize, 0usize);
    for e in entries {
        if sh.abort.load(Ordering::Relaxed) {
            return Ok(format!(
                "Aborted. {ok} done, {fail} failed, {hits} matches."
            ));
        }
        sh.done.fetch_add(1, Ordering::Relaxed);
        let path = e.path().to_string();
        let name = e.name().to_string();
        let res: Result<(), String> = (|| match kind {
            Kind::Raw | Kind::Scripts | Kind::Shaders => {
                let data = e.extract_file().map_err(|x| x.to_string())?;
                let out = folder.join(&name);
                std::fs::create_dir_all(folder).map_err(|x| x.to_string())?;
                std::fs::write(out, data).map_err(|x| x.to_string())
            }
            Kind::Textures => {
                let raw = e.extract_resource().map_err(|x| x.to_string())?;
                let d = cw_resource::texture::TextureDictionary::from_resource(&raw)
                    .map_err(|x| x.to_string())?;
                let dir = folder.join(name.trim_end_matches(".ytd"));
                std::fs::create_dir_all(&dir).map_err(|x| x.to_string())?;
                for t in &d.textures {
                    let dds = cw_resource::dds::to_dds(t).map_err(|x| x.to_string())?;
                    std::fs::write(dir.join(format!("{}.dds", t.name)), dds)
                        .map_err(|x| x.to_string())?;
                }
                Ok(())
            }
            Kind::Search => {
                let data = e.extract_file().map_err(|x| x.to_string())?;
                let mut hay: &[u8] = &data;
                let mut base = 0;
                let rev: Vec<u8> = needle.iter().rev().copied().collect();
                while let Some(p) = find(hay, &needle, case).or_else(|| find(hay, &rev, case)) {
                    hits += 1;
                    if hits <= 5000 {
                        sh.log.lock().push(format!("{path}  @ 0x{:X}", base + p));
                    }
                    base += p + 1;
                    hay = &hay[p + 1..];
                    if hits > 5000 {
                        break;
                    }
                }
                Ok(())
            }
        })();
        match res {
            Ok(()) => ok += 1,
            Err(er) => {
                fail += 1;
                if fail <= 200 {
                    sh.log.lock().push(format!("FAILED {path}: {er}"));
                }
            }
        }
    }
    Ok(format!(
        "Finished. {ok} done, {fail} failed, {hits} matches."
    ))
}
