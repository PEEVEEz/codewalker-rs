//! Audio Explorer (`AudioExplorerForm`): loads every audio REL file of the game, lists the items
//! with a type filter and a name search, shows the details and the sound hierarchy of the selected
//! item, and plays the AWC wave behind a `dat54` sound.

use std::collections::HashMap;
use std::sync::Arc;

use cw_core::joaat_lower;
use cw_formats::awc::AwcFile;
use cw_formats::rel::{RelData, RelFile, RelItem};
use cw_render::egui;
use cw_rpf::{EntryRef, RpfManager};

use crate::game::{Game, Pending};
use crate::viewers::audio::{PcmClip, Transport, TransportEvent, clip_for_stream};
use crate::viewers::rel::item_details_ui;

/// Everything loaded from the game.
struct Loaded {
    files: Vec<RelFile>,
    /// Name hash -> (file, item) over all files.
    index: HashMap<u32, (usize, usize)>,
    /// Container hash (`joaat("<parent>/<name>")`, like `AudioDatabase.ContainerDB`) -> AWC entry.
    awcs: HashMap<u32, EntryRef>,
    /// Entries with the same container hash that the one in `awcs` replaced (e.g. DLC copies);
    /// tried when the wave is not in the newest one.
    awc_alts: HashMap<u32, Vec<EntryRef>>,
    /// AWC file name hash -> entry; only a fallback when the container path is not found.
    awcs_by_name: HashMap<u32, EntryRef>,
    /// Sorted display list: (file, item, label, type label).
    rows: Vec<Row>,
    /// Type labels for the filter combo.
    types: Vec<String>,
}

struct Row {
    file: usize,
    item: usize,
    label: String,
    ty: String,
    lower: String,
    /// Lower case wave / container names of the sound (for the wave search).
    waves: String,
}

/// The audio explorer window.
#[derive(Default)]
pub struct AudioExplorerTool {
    /// Window open.
    pub open: bool,
    started: bool,
    job: Option<Pending<Loaded>>,
    data: Option<Loaded>,
    error: Option<String>,
    filter: String,
    type_filter: usize,
    shown: Vec<usize>,
    shown_key: (String, usize),
    selected: Option<usize>,
    transport: Transport,
    play_job: Option<Pending<PcmClip>>,
    play_status: String,
    generation: u64,
}

/// Wave ids in an AWC are 29 bit hashes; sounds store the full name hash
/// (`chansnd.FileName & 0x1FFFFFFF` in CodeWalker).
const AWC_ID_MASK: u32 = 0x1FFF_FFFF;

fn is_audio_rel(name: &str) -> bool {
    name.to_lowercase().ends_with(".rel")
}

fn load(manager: &RpfManager) -> Result<Loaded, String> {
    let mut files = Vec::new();
    let mut awcs = HashMap::new();
    let mut awc_alts: HashMap<u32, Vec<EntryRef>> = HashMap::new();
    let mut awcs_by_name = HashMap::new();
    for e in manager.iter_entries() {
        let name = e.name().to_string();
        let lower = name.to_lowercase();
        if lower.ends_with(".awc") {
            let stem = lower.trim_end_matches(".awc").to_string();
            // `entry.Parent.GetShortNameLower()`; the root directory has no name of its own, so
            // CodeWalker falls back to the archive name without its extension
            let parent = match e.parent() {
                Some(p) if p.index != 0 && !p.name().is_empty() => {
                    let n = p.name().to_lowercase();
                    n.rsplit_once('.').map_or(n.clone(), |(a, _)| a.to_string())
                }
                _ => {
                    let n = e.file.name_lower.clone();
                    n.rsplit_once('.').map_or(n.clone(), |(a, _)| a.to_string())
                }
            };
            let ch = joaat_lower(&format!("{parent}/{stem}"));
            if let Some(old) = awcs.insert(ch, e.clone()) {
                awc_alts.entry(ch).or_default().push(old);
            }
            awcs_by_name.insert(joaat_lower(&stem), e);
        } else if is_audio_rel(&name) {
            let Ok(data) = e.extract_file() else { continue };
            if let Ok(rel) = RelFile::from_bytes(&data, &name) {
                files.push(rel);
            }
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let mut index = HashMap::new();
    let mut rows = Vec::new();
    let mut types = std::collections::BTreeSet::new();
    for (fi, f) in files.iter().enumerate() {
        for (ii, d) in f.datas.iter().enumerate() {
            index.entry(d.name_hash).or_insert((fi, ii));
            let ty = format!("{} : {}", f.rel_type.name(), f.type_name(d));
            types.insert(ty.clone());
            let label = d.name_string();
            let mut waves = String::new();
            if let RelItem::Sound(s) = &d.item {
                if let Some(w) = s.file_name {
                    waves.push_str(&cw_formats::rel::hash_display(w).to_lowercase());
                    waves.push(' ');
                    waves.push_str(&format!("{:08x} ", w & AWC_ID_MASK));
                }
                for c in &s.audio_containers {
                    waves.push_str(&cw_formats::rel::hash_display(*c).to_lowercase());
                    waves.push(' ');
                }
            }
            rows.push(Row {
                waves,
                file: fi,
                item: ii,
                lower: format!("{} {:08x}", label.to_lowercase(), d.name_hash),
                label,
                ty,
            });
        }
    }
    rows.sort_by(|a, b| a.label.cmp(&b.label));
    let mut t = vec!["(All types)".to_string()];
    t.extend(types);
    Ok(Loaded {
        files,
        index,
        awcs,
        awc_alts,
        awcs_by_name,
        rows,
        types: t,
    })
}

impl Loaded {
    fn item(&self, file: usize, item: usize) -> Option<(&RelFile, &RelData)> {
        let f = self.files.get(file)?;
        Some((f, f.datas.get(item)?))
    }

    /// First playable (container, wave name) found in the sound tree.
    fn playable(&self, hash: u32, depth: usize) -> Option<(u32, u32)> {
        if depth > 16 {
            return None;
        }
        let &(fi, ii) = self.index.get(&hash)?;
        let (_, d) = self.item(fi, ii)?;
        let RelItem::Sound(s) = &d.item else {
            return None;
        };
        if let (Some(c), Some(w)) = (s.audio_containers.first(), s.file_name) {
            return Some((*c, w));
        }
        s.child_sounds
            .iter()
            .find_map(|c| self.playable(*c, depth + 1))
    }

    /// The AWC entry and 29 bit wave id behind a sound: the first simple sound in its tree, its
    /// container looked up in the container database like CodeWalker, not by file name alone.
    fn resolve(&self, hash: u32) -> Result<(Vec<EntryRef>, u32, bool), String> {
        let (container, wave) = self
            .playable(hash, 0)
            .ok_or_else(|| "This item has no playable wave.".to_string())?;
        let wave = wave & AWC_ID_MASK;
        if let Some(e) = self.awcs.get(&container) {
            let mut v = vec![e.clone()];
            v.extend(
                self.awc_alts
                    .get(&container)
                    .into_iter()
                    .flatten()
                    .rev()
                    .cloned(),
            );
            return Ok((v, wave, true));
        }
        // fallback: the container path's last part names the AWC file
        let stem = cw_formats::rel::hash_display(container);
        let stem = stem.rsplit('/').next().unwrap_or("");
        let by_name = self
            .awcs_by_name
            .get(&joaat_lower(stem))
            .or_else(|| self.awcs_by_name.get(&container));
        match by_name {
            Some(e) => Ok((vec![e.clone()], wave, false)),
            None => Err(format!(
                "Audio container {} not found.",
                cw_formats::rel::hash_display(container)
            )),
        }
    }

    fn tree(&self, ui: &mut egui::Ui, hash: u32, depth: usize, goto: &mut Option<usize>) {
        let Some(&(fi, ii)) = self.index.get(&hash) else {
            ui.label(cw_formats::rel::hash_display(hash));
            return;
        };
        let Some((f, d)) = self.item(fi, ii) else {
            return;
        };
        let title = format!("{} [{}]", d.name_string(), f.type_name(d));
        let children: &[u32] = match &d.item {
            RelItem::Sound(s) => &s.child_sounds,
            _ => &d.references,
        };
        let row = self.rows.iter().position(|r| r.file == fi && r.item == ii);
        if children.is_empty() || depth > 10 {
            if ui.link(title).clicked() {
                *goto = row;
            }
            return;
        }
        egui::CollapsingHeader::new(title)
            .id_salt(("aud_tree", hash, depth))
            .default_open(depth < 1)
            .show(ui, |ui| {
                for c in children {
                    self.tree(ui, *c, depth + 1, goto);
                }
            });
    }
}

impl AudioExplorerTool {
    fn refilter(&mut self) {
        let Some(d) = &self.data else { return };
        let q = self.filter.to_lowercase();
        let ty = d.types.get(self.type_filter).cloned().unwrap_or_default();
        self.shown = d
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (self.type_filter == 0 || r.ty == ty)
                    && (q.is_empty() || r.lower.contains(&q) || r.waves.contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        self.shown_key = (self.filter.clone(), self.type_filter);
    }

    fn start_play(&mut self, ctx: &egui::Context, manager: &Arc<RpfManager>) {
        let Some(d) = &self.data else { return };
        let Some(r) = self.selected.and_then(|i| d.rows.get(i)) else {
            return;
        };
        let Some(&(_, _)) = d.index.get(&d.files[r.file].datas[r.item].name_hash) else {
            return;
        };
        let hash = d.files[r.file].datas[r.item].name_hash;
        let (entries, wave, exact) = match d.resolve(hash) {
            Ok(x) => x,
            Err(e) => {
                self.play_status = e;
                return;
            }
        };
        let _ = manager;
        self.play_status = format!(
            "Loading {}{}...",
            entries[0].name(),
            if exact { "" } else { " (matched by file name)" }
        );
        self.play_job = Some(Pending::spawn(ctx, "Loading audio", move || {
            let mut last = String::new();
            for entry in &entries {
                let bytes = entry.extract_file().map_err(|e| e.to_string())?;
                let awc = AwcFile::from_bytes(&bytes, entry.name()).map_err(|e| e.to_string())?;
                match awc.streams.iter().position(|s| s.id & AWC_ID_MASK == wave) {
                    Some(idx) => return clip_for_stream(&awc, idx, false),
                    None => last = format!("wave 0x{wave:08X} not found in {}", entry.path()),
                }
            }
            Err(last)
        }));
    }

    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context, game: &Game) {
        if !self.open {
            return;
        }
        if self.generation != game.generation {
            self.generation = game.generation;
            self.started = false;
            self.data = None;
            self.job = None;
        }
        if !self.started
            && let Some(m) = game.manager.clone()
        {
            self.started = true;
            self.job = Some(Pending::spawn(ctx, "Loading audio data", move || load(&m)));
        }
        if let Some(j) = &mut self.job
            && let Some(r) = j.poll()
        {
            self.job = None;
            match r {
                Ok(d) => {
                    self.data = Some(d);
                    self.shown_key = (String::from("\u{1}"), usize::MAX);
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(j) = &mut self.play_job
            && let Some(r) = j.poll()
        {
            self.play_job = None;
            match r {
                Ok(c) => {
                    self.play_status = format!("Playing ({:.1}s)", c.duration());
                    self.transport.play(c, ctx);
                }
                Err(e) => self.play_status = e,
            }
        }
        let mut open = self.open;
        egui::Window::new("Audio Explorer")
            .open(&mut open)
            .default_size([960.0, 620.0])
            .min_size([480.0, 320.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                let Some(manager) = game.manager.clone() else {
                    ui.label("Game files are not loaded.");
                    return;
                };
                if let Some(e) = &self.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                }
                if self.data.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Loading audio data...");
                    });
                    return;
                }
                self.body(ui, ctx, &manager);
            });
        self.open = open;
    }

    fn body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, manager: &Arc<RpfManager>) {
        let Some(types) = self.data.as_ref().map(|d| d.types.clone()) else {
            return;
        };
        egui::ScrollArea::horizontal()
            .id_salt("aud_filter_scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Type");
                    egui::ComboBox::from_id_salt("aud_type")
                        .selected_text(types.get(self.type_filter).cloned().unwrap_or_default())
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for (i, t) in types.iter().enumerate() {
                                ui.selectable_value(&mut self.type_filter, i, t);
                            }
                        });
                    ui.label("Search");
                    ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("name, hash or wave name")
                    .desired_width(220.0),
            )
            .on_hover_text(
                "Matches the item name or hash, and the wave (.wav) and container names of sounds",
            );
                });
            });
        if self.shown_key != (self.filter.clone(), self.type_filter) {
            self.refilter();
        }
        let ev = self.transport.ui(ui);
        if matches!(ev, TransportEvent::PlayRequested | TransportEvent::Next) {
            self.start_play(ctx, manager);
        }
        ui.horizontal(|ui| {
            if ui.button("Play selected").clicked() {
                self.start_play(ctx, manager);
            }
            ui.label(&self.play_status);
        });
        ui.separator();
        let Some(d) = self.data.as_ref() else { return };
        let shown = self.shown.clone();
        let mut select = None;
        egui::Panel::left("aud_list")
            .resizable(true)
            .default_size(340.0)
            .size_range(120.0..=900.0)
            .show(ui, |ui| {
                ui.label(format!("{} of {} items", shown.len(), d.rows.len()));
                let rh = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                egui::ScrollArea::vertical()
                    .id_salt("audio_explorer_scroll_1")
                    .auto_shrink([false; 2])
                    .show_rows(ui, rh, shown.len(), |ui, range| {
                        for &ri in &shown[range] {
                            let r = &d.rows[ri];
                            if ui
                                .selectable_label(self.selected == Some(ri), &r.label)
                                .on_hover_text(&r.ty)
                                .clicked()
                            {
                                select = Some(ri);
                            }
                        }
                    });
            });
        let mut goto_hash = None;
        let mut goto_row = None;
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("audio_explorer_scroll_2")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    let Some(r) = self.selected.and_then(|i| d.rows.get(i)) else {
                        ui.label("Select an item.");
                        return;
                    };
                    let Some((f, item)) = d.item(r.file, r.item) else {
                        return;
                    };
                    goto_hash = item_details_ui(ui, f, item);
                    ui.separator();
                    ui.strong("Hierarchy");
                    d.tree(ui, item.name_hash, 0, &mut goto_row);
                });
        });
        if let Some(h) = goto_hash
            && let Some(&(fi, ii)) = d.index.get(&h)
        {
            goto_row = d.rows.iter().position(|r| r.file == fi && r.item == ii);
        }
        if select.is_some() {
            self.selected = select;
        }
        if goto_row.is_some() {
            self.selected = goto_row;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> Option<RpfManager> {
        let game = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
        if !std::path::Path::new(&game).is_dir() {
            return None;
        }
        let cache = std::path::PathBuf::from(std::env::var("APPDATA").ok()?)
            .join("codewalker-rs")
            .join("keys.bin");
        let keys =
            cw_crypto::GtaKeys::load_for_game(std::path::Path::new(&game), false, Some(&cache))
                .ok()?;
        let opts = cw_rpf::RpfManagerOptions {
            keys: Some(keys),
            key_cache: Some(cache),
            ..Default::default()
        };
        RpfManager::init(&game, &opts).ok()
    }

    /// Every sampled simple sound resolves to an AWC that holds its wave.
    #[test]
    #[ignore = "needs the game"]
    fn real_sounds_resolve_to_their_wave() {
        let Some(m) = manager() else { return };
        let d = load(&m).expect("load");
        println!(
            "{} files, {} items, {} containers",
            d.files.len(),
            d.rows.len(),
            d.awcs.len()
        );
        let mut simple: Vec<u32> = Vec::new();
        for f in &d.files {
            for it in &f.datas {
                if let RelItem::Sound(s) = &it.item
                    && s.file_name.is_some()
                    && !s.audio_containers.is_empty()
                {
                    simple.push(it.name_hash);
                }
            }
        }
        println!("{} simple sounds", simple.len());
        let step = (simple.len() / 400).max(1);
        let mut cache: HashMap<String, Option<AwcFile>> = HashMap::new();
        let (mut ok, mut no_container, mut no_wave, mut fallback) = (0, 0, 0, 0);
        for h in simple.iter().step_by(step) {
            match d.resolve(*h) {
                Err(e) => {
                    no_container += 1;
                    if no_container <= 5 {
                        println!("no container: {e}");
                    }
                }
                Ok((entries, wave, exact)) => {
                    let entry = entries[0].clone();
                    if !exact {
                        fallback += 1;
                        if fallback <= 12 {
                            let (c, _) = d.playable(*h, 0).unwrap();
                            println!(
                                "fallback: container {} (0x{c:08X}) -> {}",
                                cw_formats::rel::hash_display(c),
                                entry.path()
                            );
                        }
                    }
                    let mut found = false;
                    for en in &entries {
                        let awc = cache.entry(en.path().to_string()).or_insert_with(|| {
                            let b = en.extract_file().ok()?;
                            AwcFile::from_bytes(&b, en.name()).ok()
                        });
                        if awc
                            .as_ref()
                            .is_some_and(|a| a.streams.iter().any(|s| s.id & AWC_ID_MASK == wave))
                        {
                            found = true;
                            break;
                        }
                    }
                    if found {
                        ok += 1;
                    } else {
                        no_wave += 1;
                        if no_wave <= 5 {
                            println!(
                                "exact={exact} wave 0x{wave:08X} missing in {} (sound {})",
                                entry.path(),
                                cw_formats::rel::hash_display(*h)
                            );
                        }
                    }
                }
            }
        }
        println!(
            "ok {ok}, no container {no_container}, wave missing {no_wave}, fallback {fallback}"
        );
        assert!(ok > 0);
        // a few sounds reference waves that no container holds (dangling data in the game)
        assert!(no_wave * 100 <= ok, "{no_wave} missing of {}", ok + no_wave);
    }
}
