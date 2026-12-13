//! World search (port of `CodeWalker/World/WorldSearchForm.cs`): archetypes by name over the
//! game's ytyp files, and entities by archetype name over the ymap files (all of them, or only
//! the ones loaded in the world). Results can be exported to CSV, set as markers and visited.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cw_core::JenkIndex;
use cw_meta::YmapFile;
use cw_render::egui;
use cw_world::GameFileCache;
use glam::{Vec3, Vec4};
use parking_lot::Mutex;
use rayon::prelude::*;

/// An archetype hit.
#[derive(Clone, Debug)]
pub struct ArchetypeResult {
    /// Archetype name.
    pub name: String,
    /// Asset name.
    pub asset_name: String,
    /// Lookup hash.
    pub hash: u32,
    /// Path of the ytyp holding it.
    pub ytyp: String,
}

/// An entity hit.
#[derive(Clone, Debug)]
pub struct EntityResult {
    /// Archetype name.
    pub name: String,
    /// Archetype hash.
    pub archetype: u32,
    /// Position.
    pub position: Vec3,
    /// Rotation quaternion (as stored).
    pub rotation: Vec4,
    /// Ymap path (or name for loaded ymaps).
    pub ymap: String,
    /// Index in the ymap.
    pub index: usize,
}

struct Job<T> {
    status: String,
    results: Vec<T>,
    running: bool,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Self {
            status: String::new(),
            results: Vec::new(),
            running: false,
        }
    }
}

type Shared<T> = Arc<Mutex<Job<T>>>;

/// What the window asks the world view to do.
#[derive(Debug)]
pub enum SearchEvent {
    /// Go to an entity: position and radius (0 when unknown).
    GoTo(Vec3, f32),
    /// Place markers (position, name); `to_text` is false when there are too many.
    Markers(Vec<(Vec3, String)>, bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Archetypes,
    Entities,
}

/// The "World Search" window.
#[derive(Default)]
pub struct SearchWindow {
    /// Window open.
    pub open: bool,
    tab: Tab,
    arch_text: String,
    ent_text: String,
    loaded_only: bool,
    arch: Shared<ArchetypeResult>,
    ent: Shared<EntityResult>,
    abort: Arc<AtomicBool>,
    arch_sel: Option<usize>,
    ent_sel: Option<usize>,
    message: String,
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// CSV of the archetype results (`Name, AssetName, YtypFile`).
pub fn archetypes_csv(r: &[ArchetypeResult]) -> String {
    let mut s = String::from("Name, AssetName, YtypFile\n");
    for a in r {
        s.push_str(&format!(
            "{}, {}, {}\n",
            csv_escape(&a.name),
            csv_escape(&a.asset_name),
            csv_escape(&a.ytyp)
        ));
    }
    s
}

/// CSV of the entity results.
pub fn entities_csv(r: &[EntityResult]) -> String {
    let mut s = String::from(
        "ArchetypeName, PositionX, PositionY, PositionZ, RotationX, RotationY, RotationZ, RotationW, YmapFile\n",
    );
    for e in r {
        s.push_str(&format!(
            "{}, {}, {}, {}, {}, {}, {}, {}, {}\n",
            csv_escape(&e.name),
            e.position.x,
            e.position.y,
            e.position.z,
            e.rotation.x,
            e.rotation.y,
            e.rotation.z,
            e.rotation.w,
            csv_escape(&e.ymap)
        ));
    }
    s
}

fn name_of(h: u32) -> String {
    JenkIndex::global().name_or_hex(h)
}

/// Archetypes whose name or asset name contains `needle` (lower case), sorted by name.
pub fn search_archetypes(cache: &GameFileCache, needle: &str) -> Vec<ArchetypeResult> {
    let index = cache.index();
    let mut out = Vec::new();
    for a in index.archetypes.values() {
        let name = name_of(a.def.base.name);
        let asset = name_of(a.def.base.asset_name);
        if name.to_lowercase().contains(needle) || asset.to_lowercase().contains(needle) {
            let ytyp = index
                .ytyps
                .get(&a.ytyp_hash)
                .map(|y| y.path.clone())
                .unwrap_or_default();
            out.push(ArchetypeResult {
                name,
                asset_name: asset,
                hash: a.hash,
                ytyp,
            });
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Entities of one ymap whose archetype name contains `needle`.
pub fn search_ymap(y: &YmapFile, ymap: &str, needle: &str, out: &mut Vec<EntityResult>) {
    for (i, e) in y.all_entities.iter().enumerate() {
        let name = name_of(e.def.archetype_name);
        if name.to_lowercase().contains(needle) {
            out.push(EntityResult {
                name,
                archetype: e.def.archetype_name,
                position: e.def.position,
                rotation: e.def.rotation,
                ymap: ymap.to_string(),
                index: i,
            });
        }
    }
}

impl SearchWindow {
    fn start_archetypes(&mut self, cache: &Arc<GameFileCache>) {
        let needle = self.arch_text.trim().to_lowercase();
        if !self.check(&needle) {
            return;
        }
        let job = self.arch.clone();
        {
            let mut j = job.lock();
            j.results.clear();
            j.running = true;
            j.status = "Searching...".into();
        }
        self.arch_sel = None;
        let cache = cache.clone();
        rayon::spawn(move || {
            let r = search_archetypes(&cache, &needle);
            let mut j = job.lock();
            j.status = format!("Search complete. {} archetypes found.", r.len());
            j.results = r;
            j.running = false;
        });
    }

    fn check(&mut self, needle: &str) -> bool {
        self.message.clear();
        if needle.is_empty() {
            self.message = "Please enter a search term.".into();
            return false;
        }
        if needle.len() < 2 {
            self.message = "You don't really want to search for that do you?".into();
            return false;
        }
        true
    }

    fn start_entities(&mut self, cache: &Arc<GameFileCache>, loaded: Vec<(u32, Arc<YmapFile>)>) {
        let needle = self.ent_text.trim().to_lowercase();
        if !self.check(&needle) {
            return;
        }
        let job = self.ent.clone();
        {
            let mut j = job.lock();
            j.results.clear();
            j.running = true;
            j.status = "Searching...".into();
        }
        self.ent_sel = None;
        self.abort.store(false, Ordering::Relaxed);
        let abort = self.abort.clone();
        let loaded_only = self.loaded_only;
        let rpf = cache.rpf().clone();
        rayon::spawn(move || {
            if loaded_only {
                let mut out = Vec::new();
                for (h, y) in &loaded {
                    search_ymap(y, &format!("{}.ymap", name_of(*h)), &needle, &mut out);
                }
                finish(&job, out, false);
                return;
            }
            let entries: Vec<_> = rpf
                .iter_entries()
                .filter(|e| e.name().to_ascii_lowercase().ends_with(".ymap"))
                .collect();
            let found: Mutex<Vec<EntityResult>> = Mutex::new(Vec::new());
            entries.par_iter().for_each(|e| {
                if abort.load(Ordering::Relaxed) {
                    return;
                }
                job.lock().status = e.path().to_string();
                let Ok(data) = e.extract_file() else { return };
                let Ok(y) = YmapFile::from_bytes(&data) else {
                    return;
                };
                let mut part = Vec::new();
                search_ymap(&y, e.path(), &needle, &mut part);
                if !part.is_empty() {
                    found.lock().extend(part);
                }
            });
            finish(&job, found.into_inner(), abort.load(Ordering::Relaxed));
        });
    }

    /// Draw the window. `loaded` is the world's ymaps (for "loaded only").
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        cache: Option<&Arc<GameFileCache>>,
        loaded: impl FnOnce() -> Vec<(u32, Arc<YmapFile>)>,
    ) -> Option<SearchEvent> {
        if !self.open {
            return None;
        }
        let mut open = self.open;
        let mut event = None;
        let mut loaded = Some(loaded);
        egui::Window::new("World Search")
            .open(&mut open)
            .default_size([520.0, 480.0])
            .min_size([300.0, 220.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, Tab::Archetypes, "Archetype Search");
                    ui.selectable_value(&mut self.tab, Tab::Entities, "Entity Search");
                });
                ui.separator();
                let Some(cache) = cache else {
                    ui.label("Please wait for CodeWalker to initialise.");
                    return;
                };
                // The result lists below are height-bounded virtual lists; this outer area
                // lets the form and wide rows scroll when the window is small.
                egui::ScrollArea::both()
                    .id_salt("search_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.tab {
                            Tab::Archetypes => self.archetype_tab(ui, cache),
                            Tab::Entities => {
                                let l = loaded.take();
                                event = self.entity_tab(ui, cache, l);
                            }
                        }
                        if !self.message.is_empty() {
                            ui.colored_label(egui::Color32::LIGHT_YELLOW, &self.message);
                        }
                    });
            });
        self.open = open;
        event
    }

    fn archetype_tab(&mut self, ui: &mut egui::Ui, cache: &Arc<GameFileCache>) {
        let running = self.arch.lock().running;
        let mut go = false;
        ui.horizontal(|ui| {
            ui.label("Archetype name:");
            let r = ui.add_enabled(
                !running,
                egui::TextEdit::singleline(&mut self.arch_text).desired_width(200.0),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if ui
                .add_enabled(!running, egui::Button::new("Search"))
                .clicked()
            {
                go = true;
            }
        });
        if go {
            self.start_archetypes(cache);
        }
        let (status, results) = {
            let j = self.arch.lock();
            (j.status.clone(), j.results.clone())
        };
        ui.label(status);
        let mut export = false;
        ui.horizontal(|ui| {
            export = ui
                .add_enabled(
                    !running && !results.is_empty(),
                    egui::Button::new("Export results..."),
                )
                .clicked();
        });
        if export {
            self.export(
                "Archetypes",
                &self.arch_text.clone(),
                archetypes_csv(&results),
            );
        }
        let row_h = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        egui::ScrollArea::vertical()
            .id_salt("arch_results")
            .max_height(260.0)
            .show_rows(ui, row_h, results.len(), |ui, range| {
                for i in range {
                    let a = &results[i];
                    let r = ui.selectable_label(
                        self.arch_sel == Some(i),
                        format!("{}   {}", a.name, a.ytyp),
                    );
                    if r.clicked() {
                        self.arch_sel = Some(i);
                    }
                    if r.double_clicked() {
                        self.tab = Tab::Entities;
                        self.ent_text = a.name.clone();
                        self.start_entities(cache, Vec::new());
                    }
                }
            });
        if let Some(a) = self.arch_sel.and_then(|i| results.get(i)) {
            ui.separator();
            ui.label(format!("Name: {}", a.name));
            ui.label(format!("Asset name: {}", a.asset_name));
            ui.label(format!("Hash: {:#010x}", a.hash));
            ui.label(format!("Ytyp: {}", a.ytyp));
            if ui.button("Find entities").clicked() {
                self.tab = Tab::Entities;
                self.ent_text = a.name.clone();
                self.start_entities(cache, Vec::new());
            }
        }
    }

    fn entity_tab(
        &mut self,
        ui: &mut egui::Ui,
        cache: &Arc<GameFileCache>,
        loaded: Option<impl FnOnce() -> Vec<(u32, Arc<YmapFile>)>>,
    ) -> Option<SearchEvent> {
        let running = self.ent.lock().running;
        let mut go = false;
        ui.horizontal(|ui| {
            ui.label("Entity archetype name:");
            let r = ui.add_enabled(
                !running,
                egui::TextEdit::singleline(&mut self.ent_text).desired_width(200.0),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            ui.add_enabled(
                !running,
                egui::Checkbox::new(&mut self.loaded_only, "Loaded only"),
            );
            if ui
                .add_enabled(!running, egui::Button::new("Search"))
                .clicked()
            {
                go = true;
            }
            if ui
                .add_enabled(running, egui::Button::new("Abort"))
                .clicked()
            {
                self.abort.store(true, Ordering::Relaxed);
            }
        });
        if go {
            let l = if self.loaded_only {
                loaded.map(|f| f()).unwrap_or_default()
            } else {
                Vec::new()
            };
            self.start_entities(cache, l);
        }
        let (status, results) = {
            let j = self.ent.lock();
            (j.status.clone(), j.results.clone())
        };
        ui.label(status);
        let mut event = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !running && !results.is_empty(),
                    egui::Button::new("Export results..."),
                )
                .clicked()
            {
                self.export("Entities", &self.ent_text.clone(), entities_csv(&results));
            }
            if ui
                .add_enabled(
                    !running && !results.is_empty(),
                    egui::Button::new("Set markers"),
                )
                .clicked()
            {
                let m = results
                    .iter()
                    .map(|e| (e.position, e.name.clone()))
                    .collect();
                event = Some(SearchEvent::Markers(m, results.len() < 250));
            }
        });
        let row_h = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        egui::ScrollArea::vertical()
            .id_salt("ent_results")
            .max_height(260.0)
            .show_rows(ui, row_h, results.len(), |ui, range| {
                for i in range {
                    let e = &results[i];
                    let r = ui.selectable_label(
                        self.ent_sel == Some(i),
                        format!("{}   {}", e.name, e.ymap),
                    );
                    if r.clicked() {
                        self.ent_sel = Some(i);
                    }
                    if r.double_clicked() {
                        event = Some(goto_event(cache, e));
                    }
                }
            });
        if let Some(e) = self.ent_sel.and_then(|i| results.get(i)) {
            ui.separator();
            ui.label(format!("Name: {}", e.name));
            ui.label(format!("Ymap: {}", e.ymap));
            ui.label(format!(
                "Position: {:.3}, {:.3}, {:.3}",
                e.position.x, e.position.y, e.position.z
            ));
            ui.label(format!(
                "Rotation: {:.4}, {:.4}, {:.4}, {:.4}",
                e.rotation.x, e.rotation.y, e.rotation.z, e.rotation.w
            ));
            ui.label(format!("Entity index: {}", e.index));
            if ui.button("Go to").clicked() {
                event = Some(goto_event(cache, e));
            }
        }
        event
    }

    fn export(&mut self, prefix: &str, text: &str, csv: String) {
        let name = format!("{prefix}_{text}.csv");
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&name)
            .add_filter("CSV", &["csv"])
            .save_file()
        else {
            return;
        };
        self.message = match std::fs::write(&path, csv) {
            Ok(()) => format!("Exported to {}", path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }
}

fn goto_event(cache: &GameFileCache, e: &EntityResult) -> SearchEvent {
    let r = cache
        .archetype(e.archetype)
        .map(|a| a.bs_radius())
        .unwrap_or(0.0);
    SearchEvent::GoTo(e.position, r)
}

fn finish(job: &Shared<EntityResult>, mut r: Vec<EntityResult>, aborted: bool) {
    r.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.ymap.cmp(&b.ymap))
            .then(a.index.cmp(&b.index))
    });
    let mut j = job.lock();
    j.status = if aborted {
        "Search aborted!".into()
    } else {
        format!("Search complete. {} entities found.", r.len())
    };
    j.results = r;
    j.running = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_commas() {
        let r = vec![ArchetypeResult {
            name: "a,b".into(),
            asset_name: "c".into(),
            hash: 1,
            ytyp: "x.rpf\\y.ytyp".into(),
        }];
        let s = archetypes_csv(&r);
        assert!(s.starts_with("Name, AssetName, YtypFile\n"));
        assert!(s.contains("\"a,b\", c, x.rpf\\y.ytyp"));
    }

    #[test]
    fn entity_csv_has_all_columns() {
        let r = vec![EntityResult {
            name: "prop_a".into(),
            archetype: 5,
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: Vec4::new(0.0, 0.0, 0.0, 1.0),
            ymap: "m.ymap".into(),
            index: 0,
        }];
        let s = entities_csv(&r);
        let line = s.lines().nth(1).unwrap();
        assert_eq!(line.split(", ").count(), 9);
        assert!(line.starts_with("prop_a, 1, 2, 3, 0, 0, 0, 1, m.ymap"));
    }

    #[test]
    fn short_terms_are_refused() {
        let mut w = SearchWindow::default();
        assert!(!w.check(""));
        assert!(!w.check("a"));
        assert!(w.check("ab"));
    }
}
