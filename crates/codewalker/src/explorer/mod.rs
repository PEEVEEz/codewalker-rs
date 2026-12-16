//! RPF explorer (port of `ExploreForm`): folder tree, sortable file list, back / forward / up
//! navigation, path bar, search over all entries of the game, context menu actions and
//! multi-select extraction.

mod actions;
mod config;
mod dialogs;
mod dragout;
mod edit;
mod editui;
mod icons;
mod tree;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use cw_render::egui;
use cw_rpf::{EntryRef, RpfFile, RpfManager};
use egui_extras::{Column, TableBuilder};
use rayon::prelude::*;

use crate::filetype::{FileSource, ViewMode, bytes_readable, file_type};
use crate::game::Pending;
use crate::toasts::Toasts;
use crate::viewers::AppAction;

/// Maximum number of search results.
const MAX_RESULTS: usize = 100_000;

/// A place in the explorer.
#[derive(Clone)]
pub enum Location {
    /// A folder of the game installation ("" = the game folder).
    Disk(String),
    /// A directory inside an archive (index 0 = the archive root).
    Dir(EntryRef),
    /// Search results.
    Search(String),
}

impl Location {
    /// Path shown in the path bar.
    pub fn path(&self) -> String {
        match self {
            Location::Disk(f) => f.clone(),
            Location::Dir(e) => e.path().to_string(),
            Location::Search(q) => format!("search: {q}"),
        }
    }

    fn same(&self, o: &Location) -> bool {
        match (self, o) {
            (Location::Disk(a), Location::Disk(b)) => a == b,
            (Location::Dir(a), Location::Dir(b)) => {
                Arc::ptr_eq(&a.file, &b.file) && a.index == b.index
            }
            (Location::Search(a), Location::Search(b)) => a == b,
            _ => false,
        }
    }
}

/// What a list row refers to.
#[derive(Clone)]
pub enum Target {
    /// Folder on disk (relative path, lowercase).
    DiskFolder(String),
    /// An archive (top level or nested).
    Rpf(Arc<RpfFile>),
    /// A directory in an archive.
    Dir(EntryRef),
    /// A file in an archive.
    File(EntryRef),
}

/// One row of the file list.
#[derive(Clone)]
pub struct ListItem {
    /// Name.
    pub name: String,
    /// Type description.
    pub type_name: std::borrow::Cow<'static, str>,
    /// Icon glyph.
    pub icon: &'static str,
    /// Size in bytes (0 for folders).
    pub size: u64,
    /// Attributes text.
    pub attributes: String,
    /// Full path (tooltip / search results).
    pub path: String,
    /// Target.
    pub target: Target,
}

impl ListItem {
    fn is_folder(&self) -> bool {
        matches!(
            self.target,
            Target::DiskFolder(_) | Target::Dir(_) | Target::Rpf(_)
        )
    }

    /// The file source for files.
    pub fn source(&self) -> Option<FileSource> {
        match &self.target {
            Target::File(e) => Some(FileSource::Entry(e.clone())),
            _ => None,
        }
    }
}

/// Sort column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortCol {
    Name,
    Type,
    Size,
    Attributes,
    Path,
}

/// Disk folders of the game installation that contain archives.
#[derive(Default)]
pub struct DiskTree {
    /// folder → (sub folders, archives).
    pub folders: BTreeMap<String, (BTreeSet<String>, Vec<Arc<RpfFile>>)>,
}

impl DiskTree {
    fn build(mgr: &RpfManager) -> Self {
        let mut t = DiskTree::default();
        t.folders.entry(String::new()).or_default();
        for rf in mgr.root_rpfs() {
            let p = rf.path.replace('/', "\\").to_lowercase();
            let folder = p
                .rsplit_once('\\')
                .map(|(f, _)| f.to_string())
                .unwrap_or_default();
            // register ancestors
            let mut cur = folder.clone();
            loop {
                let parent = cur
                    .rsplit_once('\\')
                    .map(|(f, _)| f.to_string())
                    .unwrap_or_default();
                let exists = t.folders.contains_key(&cur);
                t.folders.entry(cur.clone()).or_default();
                if cur.is_empty() {
                    break;
                }
                t.folders
                    .entry(parent.clone())
                    .or_default()
                    .0
                    .insert(cur.clone());
                if exists {
                    break;
                }
                cur = parent;
            }
            t.folders.entry(folder).or_default().1.push(rf.clone());
        }
        for (_, rpfs) in t.folders.values_mut() {
            rpfs.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
        }
        t
    }
}

/// Explorer state.
pub struct Explorer {
    manager: Option<Arc<RpfManager>>,
    generation: u64,
    disk: DiskTree,
    location: Location,
    back: Vec<Location>,
    forward: Vec<Location>,
    items: Vec<ListItem>,
    sort: (SortCol, bool),
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    path_text: String,
    search_text: String,
    search_job: Option<Pending<Vec<EntryRef>>>,
    search_results: HashMap<String, Arc<Vec<EntryRef>>>,
    tree_cache: tree::TreeCache,
    jobs: Vec<Pending<String>>,
    scroll_to_top: bool,
    edit: editui::EditState,
}

impl Default for Explorer {
    fn default() -> Self {
        Self {
            manager: None,
            generation: 0,
            disk: DiskTree::default(),
            location: Location::Disk(String::new()),
            back: Vec::new(),
            forward: Vec::new(),
            items: Vec::new(),
            sort: (SortCol::Name, true),
            selected: BTreeSet::new(),
            anchor: None,
            path_text: String::new(),
            search_text: String::new(),
            search_job: None,
            search_results: HashMap::new(),
            tree_cache: Default::default(),
            jobs: Vec::new(),
            scroll_to_top: false,
            edit: Default::default(),
        }
    }
}

fn entry_item(e: EntryRef) -> ListItem {
    let ent = e.entry();
    let path = e.path().to_string();
    if ent.is_directory() {
        return ListItem {
            name: ent.name.clone(),
            type_name: "Directory".into(),
            icon: "📁",
            size: 0,
            attributes: String::new(),
            path,
            target: Target::Dir(e),
        };
    }
    if let Some(n) = e.nested_rpf() {
        return rpf_item(&n);
    }
    let ft = file_type(&ent.name);
    let mut attributes = String::new();
    if let Some(r) = ent.as_resource() {
        attributes = format!("Resource [V.{}]", r.version());
        if r.is_encrypted {
            attributes.push_str(", Encrypted");
        }
    } else if let Some(b) = ent.as_binary() {
        if b.file_size > 0 && b.file_uncompressed_size != b.file_size {
            attributes.push_str("Compressed");
        }
        if b.is_encrypted {
            if !attributes.is_empty() {
                attributes.push_str(", ");
            }
            attributes.push_str("Encrypted");
        }
    }
    ListItem {
        name: ent.name.clone(),
        type_name: ft.description.clone(),
        icon: ft.icon,
        size: ent
            .uncompressed_size()
            .unwrap_or_else(|| ent.get_file_size()),
        attributes,
        path,
        target: Target::File(e),
    }
}

fn rpf_item(rf: &Arc<RpfFile>) -> ListItem {
    ListItem {
        name: rf.name.clone(),
        type_name: "Rage Package File".into(),
        icon: "📦",
        size: rf.file_size,
        attributes: format!("{:?} encryption", rf.encryption),
        path: rf.path.clone(),
        target: Target::Rpf(rf.clone()),
    }
}

impl Explorer {
    /// Install a (new) game manager.
    pub fn set_manager(&mut self, mgr: Option<Arc<RpfManager>>, generation: u64) {
        if self.generation == generation && self.manager.is_some() == mgr.is_some() {
            return;
        }
        self.generation = generation;
        self.disk = mgr.as_deref().map(DiskTree::build).unwrap_or_default();
        self.manager = mgr;
        self.back.clear();
        self.forward.clear();
        self.search_results.clear();
        self.tree_cache = Default::default();
        self.location = Location::Disk(String::new());
        self.refresh();
    }

    fn refresh(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.path_text = self.location.path();
        self.scroll_to_top = true;
        self.items = match &self.location {
            Location::Disk(f) => {
                let mut v = Vec::new();
                if let Some((subs, rpfs)) = self.disk.folders.get(f) {
                    for s in subs {
                        v.push(ListItem {
                            name: s.rsplit('\\').next().unwrap_or(s).to_string(),
                            type_name: "Folder".into(),
                            icon: "📁",
                            size: 0,
                            attributes: String::new(),
                            path: s.clone(),
                            target: Target::DiskFolder(s.clone()),
                        });
                    }
                    for rf in rpfs {
                        v.push(rpf_item(rf));
                    }
                }
                v
            }
            Location::Dir(e) => e.children().into_iter().map(entry_item).collect(),
            Location::Search(q) => self
                .search_results
                .get(q)
                .map(|r| r.iter().cloned().map(entry_item).collect())
                .unwrap_or_default(),
        };
        if self.edit.filter && !self.search_text.trim().is_empty() {
            let terms = editui::search_terms(&self.search_text);
            self.items
                .retain(|i| editui::search_match(&i.name.to_lowercase(), &terms));
        }
        self.sort_items();
    }

    fn sort_items(&mut self) {
        let (col, asc) = self.sort;
        self.items.sort_by(|a, b| {
            let fo = b.is_folder().cmp(&a.is_folder());
            if fo != std::cmp::Ordering::Equal {
                return fo;
            }
            let o = match col {
                SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortCol::Type => a.type_name.cmp(&b.type_name).then(a.name.cmp(&b.name)),
                SortCol::Size => a.size.cmp(&b.size),
                SortCol::Attributes => a.attributes.cmp(&b.attributes),
                SortCol::Path => a.path.to_lowercase().cmp(&b.path.to_lowercase()),
            };
            if asc { o } else { o.reverse() }
        });
        self.selected.clear();
        self.anchor = None;
    }

    /// Navigate to a location (pushes history).
    pub fn navigate(&mut self, loc: Location) {
        if loc.same(&self.location) {
            return;
        }
        let old = std::mem::replace(&mut self.location, loc);
        self.back.push(old);
        self.forward.clear();
        self.refresh();
    }

    fn go_back(&mut self) {
        if let Some(l) = self.back.pop() {
            let cur = std::mem::replace(&mut self.location, l);
            self.forward.push(cur);
            self.refresh();
        }
    }

    fn go_forward(&mut self) {
        if let Some(l) = self.forward.pop() {
            let cur = std::mem::replace(&mut self.location, l);
            self.back.push(cur);
            self.refresh();
        }
    }

    fn parent_location(&self) -> Option<Location> {
        self.parent_of_loc(&self.location)
    }

    fn parent_of_loc(&self, loc: &Location) -> Option<Location> {
        match loc {
            Location::Disk(f) if f.is_empty() => None,
            Location::Disk(f) => Some(Location::Disk(
                f.rsplit_once('\\')
                    .map(|(p, _)| p.to_string())
                    .unwrap_or_default(),
            )),
            Location::Dir(e) => {
                if let Some(p) = e.parent() {
                    return Some(Location::Dir(p));
                }
                // archive root: go to the containing directory
                let rf = &e.file;
                if let (Some(pp), Some(pe)) = (&rf.parent_path, rf.parent_entry)
                    && let Some(m) = &self.manager
                    && let Some(prf) = m.find_rpf_file_ex(pp, true).or_else(|| m.find_rpf_file(pp))
                {
                    let ent = EntryRef {
                        file: prf,
                        index: pe,
                    };
                    return Some(
                        ent.parent()
                            .map(Location::Dir)
                            .unwrap_or(Location::Dir(ent)),
                    );
                }
                let p = rf.path.replace('/', "\\").to_lowercase();
                Some(Location::Disk(
                    p.rsplit_once('\\')
                        .map(|(f, _)| f.to_string())
                        .unwrap_or_default(),
                ))
            }
            Location::Search(_) => self.back.last().cloned(),
        }
    }

    fn go_up(&mut self) {
        if let Some(l) = self.parent_location() {
            self.navigate(l);
        }
    }

    fn go_to_path(&mut self, text: &str, actions: &mut Vec<AppAction>, toasts: &mut Toasts) {
        let t = text.trim().trim_matches('\\').replace('/', "\\");
        let tl = t.to_lowercase();
        if self.disk.folders.contains_key(&tl) {
            self.navigate(Location::Disk(tl));
            return;
        }
        let Some(m) = self.manager.clone() else {
            toasts.error("no game loaded");
            return;
        };
        if let Some(e) = m.find_entry(&t) {
            if e.entry().is_directory() {
                self.navigate(Location::Dir(e));
            } else if let Some(n) = e.nested_rpf() {
                self.navigate(Location::Dir(EntryRef::root(&n)));
            } else {
                actions.push(AppAction::Open(FileSource::Entry(e), ViewMode::Auto));
            }
            return;
        }
        if let Some(rf) = m.find_rpf_file(&tl) {
            self.navigate(Location::Dir(EntryRef::root(&rf)));
            return;
        }
        toasts.error(format!("path not found: {t}"));
    }

    /// "N items shown, M selected, size" (`ExploreForm.UpdateSelectionUI`).
    fn status_text(&self) -> String {
        let n = self.items.len();
        let mut s = format!("{n} item{} shown", if n != 1 { "s" } else { "" });
        let sc = self.selected.len();
        if sc != 0 {
            let bc: u64 = self
                .selected
                .iter()
                .filter_map(|&i| self.items.get(i))
                .filter(|it| matches!(it.target, Target::File(_) | Target::Rpf(_)))
                .map(|it| it.size)
                .sum();
            s.push_str(&format!(", {sc} selected"));
            if bc > 0 {
                s.push_str(&format!(", {}", bytes_readable(bc as i64)));
            }
        }
        s
    }

    fn start_search(&mut self, ctx: &egui::Context) {
        let q = self.search_text.trim().to_lowercase();
        if q.is_empty() {
            return;
        }
        let Some(m) = self.manager.clone() else {
            return;
        };
        let terms = editui::search_terms(&q);
        self.search_job = Some(Pending::spawn(ctx, format!("searching '{q}'"), move || {
            let mut res: Vec<EntryRef> = m
                .all_rpfs
                .par_iter()
                .flat_map_iter(|f| {
                    let terms = terms.clone();
                    f.entries
                        .iter()
                        .enumerate()
                        .filter(move |(_, e)| editui::search_match(&e.name_lower, &terms))
                        .map(move |(i, _)| EntryRef {
                            file: f.clone(),
                            index: i as u32,
                        })
                })
                .collect();
            // archive roots are listed as files too
            res.retain(|e| e.index != 0);
            res.truncate(MAX_RESULTS);
            Ok(res)
        }));
    }

    /// Open a list item (navigate into folders, open files).
    fn activate(&mut self, i: usize, actions: &mut Vec<AppAction>) {
        let Some(it) = self.items.get(i).cloned() else {
            return;
        };
        match it.target {
            Target::DiskFolder(f) => self.navigate(Location::Disk(f)),
            Target::Rpf(rf) => self.navigate(Location::Dir(EntryRef::root(&rf))),
            Target::Dir(e) => self.navigate(Location::Dir(e)),
            Target::File(e) => actions.push(AppAction::Open(FileSource::Entry(e), ViewMode::Auto)),
        }
    }

    fn poll_jobs(&mut self, toasts: &mut Toasts) {
        self.jobs.retain_mut(|j| match j.poll() {
            Some(r) => {
                match r {
                    Ok(m) if m.is_empty() => {}
                    r => toasts.result(r),
                }
                false
            }
            None => true,
        });
        if let Some(j) = &mut self.search_job
            && let Some(r) = j.poll()
        {
            self.search_job = None;
            match r {
                Ok(res) => {
                    let q = self.search_text.trim().to_lowercase();
                    let n = res.len();
                    self.search_results.insert(q.clone(), Arc::new(res));
                    if matches!(&self.location, Location::Search(cur) if *cur == q) {
                        self.refresh();
                    } else {
                        self.navigate(Location::Search(q));
                    }
                    if n >= MAX_RESULTS {
                        toasts.info(format!("search stopped at {MAX_RESULTS} results"));
                    }
                }
                Err(e) => toasts.error(e),
            }
        }
    }

    /// Draw the explorer.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        actions: &mut Vec<AppAction>,
        toasts: &mut Toasts,
        game_status: &str,
    ) {
        let ctx = ui.ctx().clone();
        self.edit_init(&ctx);
        self.poll_jobs(toasts);
        self.edit_poll(&ctx, toasts);
        self.menu_bar_ui(ui, actions, toasts);

        // toolbar: navigation, path bar, search
        let mut hist_nav: Option<Location> = None;
        let mut go_clicked = false;
        let mut toggle_edit = false;
        let mut refresh_all = false;
        let bar_w = ui.available_width();
        crate::viewers::toolbar_scroll(ui, "explorer_toolbar_scroll", |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.back.is_empty(), egui::Button::new("⬅"))
                    .on_hover_text("Back")
                    .clicked()
                {
                    self.go_back();
                }
                ui.add_enabled_ui(!self.back.is_empty(), |ui| {
                    ui.menu_button("▾", |ui| {
                        for (k, l) in self.back.iter().rev().take(10).enumerate() {
                            if ui.button(l.path()).clicked() {
                                for _ in 0..=k {
                                    self.go_back();
                                }
                                ui.close();
                                break;
                            }
                        }
                    });
                });
                if ui
                    .add_enabled(!self.forward.is_empty(), egui::Button::new("➡"))
                    .on_hover_text("Forward")
                    .clicked()
                {
                    self.go_forward();
                }
                ui.add_enabled_ui(!self.forward.is_empty(), |ui| {
                    ui.menu_button("▾", |ui| {
                        for (k, l) in self.forward.iter().rev().take(10).enumerate() {
                            if ui.button(l.path()).clicked() {
                                for _ in 0..=k {
                                    self.go_forward();
                                }
                                ui.close();
                                break;
                            }
                        }
                    });
                });
                if ui
                    .add_enabled(self.parent_location().is_some(), egui::Button::new("⬆"))
                    .on_hover_text("Up")
                    .clicked()
                {
                    self.go_up();
                }
                ui.add_enabled_ui(self.parent_location().is_some(), |ui| {
                    ui.menu_button("▾", |ui| {
                        let mut cur = self.parent_location();
                        for _ in 0..10 {
                            let Some(l) = cur else { break };
                            if ui.button(l.path()).clicked() {
                                hist_nav = Some(l);
                                ui.close();
                                break;
                            }
                            cur = self.parent_of_loc(&l);
                        }
                    });
                });
                let search_w = 320.0;
                let path_w = (bar_w - search_w - 230.0).max(100.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.path_text)
                        .desired_width(path_w)
                        .hint_text("path inside the game, e.g. x64a.rpf\\levels\\gta5"),
                );
                if r.gained_focus() {
                    select_all_text(ui.ctx(), r.id, &self.path_text);
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let t = self.path_text.clone();
                    self.go_to_path(&t, actions, toasts);
                }
                if ui.button("Go").clicked() {
                    go_clicked = true;
                }
                if ui.button("Refresh All").clicked() {
                    refresh_all = true;
                }
                if ui
                    .selectable_label(self.edit.edit_mode, "Edit mode")
                    .on_hover_text("Allow modifying archives")
                    .clicked()
                {
                    toggle_edit = true;
                }
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.search_text)
                        .desired_width(search_w)
                        .hint_text("🔍 search all files"),
                );
                if r.gained_focus() {
                    select_all_text(ui.ctx(), r.id, &self.search_text);
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if r.changed() && self.edit.filter {
                    self.refresh();
                }
                if ui
                    .selectable_label(self.edit.filter, "Filter")
                    .on_hover_text("Filter the current folder while typing")
                    .clicked()
                {
                    self.edit.filter = !self.edit.filter;
                    self.refresh();
                }
                // Enter always runs the global search, also with Filter selected.
                if (!self.edit.filter
                    && ui
                        .add_enabled(
                            self.manager.is_some() && self.search_job.is_none(),
                            egui::Button::new("Global Search"),
                        )
                        .clicked())
                    || (enter && self.search_job.is_none())
                {
                    self.start_search(&ctx);
                }
                if self.search_job.is_some() {
                    ui.spinner();
                }
            })
        });
        if let Some(l) = hist_nav {
            self.navigate(l);
        }
        if go_clicked {
            let t = self.path_text.clone();
            self.go_to_path(&t, actions, toasts);
        }
        if refresh_all {
            self.search_results.clear();
            self.refresh();
        }
        if toggle_edit {
            self.run_cmd(&ctx, editui::Cmd::ToggleEdit, actions, toasts);
        }
        self.edit_warning_ui(ui);
        ui.separator();

        // status bar
        egui::Panel::bottom("explorer_status").show(ui, |ui| {
            crate::viewers::toolbar_scroll(ui, "explorer_status_scroll", |ui| {
                ui.horizontal(|ui| {
                    ui.label(self.status_text());
                    if self.edit.edit_mode {
                        ui.colored_label(egui::Color32::LIGHT_RED, "EDIT MODE");
                        ui.separator();
                    }
                    if self.edit.job.is_some() {
                        ui.spinner();
                        ui.label("saving changes...");
                        ui.separator();
                    }
                    if !self.jobs.is_empty() {
                        ui.separator();
                        ui.spinner();
                        ui.label(format!("{} job(s) running", self.jobs.len()));
                    }
                    ui.separator();
                    ui.label(game_status);
                })
            });
        });

        // folder tree
        egui::Panel::left("explorer_tree")
            .resizable(true)
            .default_size(260.0)
            .size_range(80.0..=900.0)
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("mod_scroll_1")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(nav) =
                            tree::tree_ui(ui, &self.disk, &self.location, &mut self.tree_cache)
                        {
                            self.navigate(nav);
                        }
                    });
            });

        // file list
        egui::CentralPanel::default().show(ui, |ui| {
            if self.manager.is_none() {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.heading("No game loaded");
                    ui.label("Set the GTA V folder in File → Settings, or open loose files with File → Open.");
                    ui.label("Files dropped onto the window are opened as well.");
                });
                return;
            }
            self.list_ui(ui, actions, toasts);
        });
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>, toasts: &mut Toasts) {
        let ctx = ui.ctx().clone();
        // keyboard
        if !ctx.egui_wants_keyboard_input() && ui.ui_contains_pointer() {
            if ui.input(|i| i.key_pressed(egui::Key::Backspace)) {
                self.go_up();
            }
            if ui.input(|i| i.key_pressed(egui::Key::Enter))
                && let Some(&i) = self.selected.iter().next()
            {
                self.activate(i, actions);
            }
            self.handle_keys(&ctx, actions, toasts);
        }

        let mut clicked: Option<(usize, egui::Modifiers)> = None;
        let mut activated: Option<usize> = None;
        let mut menu_action: Option<(actions::MenuAction, Vec<usize>)> = None;
        let mut edit_cmd: Option<(editui::Cmd, Vec<usize>)> = None;
        let mut resort: Option<SortCol> = None;
        let sort = self.sort;
        let scroll_top = std::mem::take(&mut self.scroll_to_top);
        let mut drag_out = false;
        let in_search = matches!(self.location, Location::Search(_));
        if self.edit.cfg.view != config::ViewKind::Details {
            let mut ev = icons::IconEvents::default();
            icons::icons_ui(
                ui,
                self.edit.cfg.view,
                &self.items,
                &self.selected,
                &mut ev,
                |ui, i| {
                    let sel: Vec<usize> = if self.selected.contains(&i) {
                        self.selected.iter().copied().collect()
                    } else {
                        vec![i]
                    };
                    let mut out = (None, None);
                    let in_search = matches!(self.location, Location::Search(_));
                    if let Some(c) =
                        editui::context_menu(ui, &self.edit, &self.items, &sel, in_search)
                    {
                        out.1 = Some((c, sel));
                    }
                    out
                },
            );
            clicked = ev.clicked;
            activated = ev.activated;
            drag_out = ev.drag_out;
            if ev.menu.0.is_some() {
                menu_action = ev.menu.0;
            }
            if ev.menu.1.is_some() {
                edit_cmd = ev.menu.1;
            }
        } else {
            let mut tb = TableBuilder::new(ui)
                .id_salt("explorer_list")
                .striped(true)
                .sense(egui::Sense::click_and_drag())
                .column(
                    Column::initial(219.0)
                        .at_least(60.0)
                        .resizable(true)
                        .clip(true),
                )
                .column(Column::initial(120.0).resizable(true).clip(true))
                .column(Column::initial(70.0).resizable(true).clip(true))
                .column(Column::initial(118.0).resizable(true).clip(true));
            if in_search {
                tb = tb.column(Column::initial(225.0).resizable(true).clip(true));
            }
            tb = tb.column(Column::remainder().clip(true));
            if scroll_top {
                tb = tb.vertical_scroll_offset(0.0);
            }
            let mut cols = vec![
                (SortCol::Name, "Name"),
                (SortCol::Type, "Type"),
                (SortCol::Size, "Size"),
                (SortCol::Attributes, "Attributes"),
            ];
            if in_search {
                cols.push((SortCol::Path, "Path"));
            }
            tb.header(22.0, |mut h| {
                for (col, label) in cols {
                    h.col(|ui| {
                        let arrow = if sort.0 == col {
                            if sort.1 { " ⏶" } else { " ⏷" }
                        } else {
                            ""
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(format!("{label}{arrow}")).strong(),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            resort = Some(col);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(20.0, self.items.len(), |mut row| {
                    let i = row.index();
                    let it = &self.items[i];
                    row.set_selected(self.selected.contains(&i));
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(format!("{} {}", it.icon, it.name))
                                .selectable(false)
                                .truncate(),
                        )
                        .on_hover_text(&it.path);
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(it.type_name.as_ref()).selectable(false));
                    });
                    row.col(|ui| {
                        if it.size > 0 {
                            ui.add(
                                egui::Label::new(bytes_readable(it.size as i64)).selectable(false),
                            );
                        }
                    });
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(it.attributes.as_str())
                                .selectable(false)
                                .truncate(),
                        );
                    });
                    if in_search {
                        row.col(|ui| {
                            ui.add(
                                egui::Label::new(it.path.as_str())
                                    .selectable(false)
                                    .truncate(),
                            );
                        });
                    }
                    let resp = row.response();
                    if dragout::poll(&resp.ctx, &resp) {
                        drag_out = true;
                    }
                    if resp.double_clicked() {
                        activated = Some(i);
                    } else if resp.clicked() {
                        clicked = Some((i, ui_modifiers(&resp)));
                    } else if resp.secondary_clicked() && !self.selected.contains(&i) {
                        clicked = Some((i, egui::Modifiers::NONE));
                    }
                    resp.context_menu(|ui| {
                        let sel: Vec<usize> = if self.selected.contains(&i) {
                            self.selected.iter().copied().collect()
                        } else {
                            vec![i]
                        };
                        let in_search = matches!(self.location, Location::Search(_));
                        if let Some(c) =
                            editui::context_menu(ui, &self.edit, &self.items, &sel, in_search)
                        {
                            edit_cmd = Some((c, sel));
                        }
                    });
                });
            });
        }
        if drag_out && !self.selected.is_empty() {
            // real drag-out to Windows Explorer / the desktop; "Extract..." when that fails
            let sel: Vec<usize> = self.selected.iter().copied().collect();
            let items: Vec<ListItem> = sel
                .iter()
                .filter_map(|&i| self.items.get(i).cloned())
                .collect();
            match dragout::stage(&items).and_then(|paths| dragout::start(&paths)) {
                Ok(true) => toasts.info("dropped"),
                Ok(false) => {}
                Err(e) => {
                    toasts.error(format!("drag-out failed ({e}); choose where to extract"));
                    menu_action = Some((actions::MenuAction::ExtractRaw, sel));
                }
            }
        }

        if let Some(col) = resort {
            if self.sort.0 == col {
                self.sort.1 = !self.sort.1;
            } else {
                self.sort = (col, true);
            }
            self.sort_items();
        }
        if let Some((i, m)) = clicked {
            if m.shift
                && let Some(a) = self.anchor
            {
                let (lo, hi) = (a.min(i), a.max(i));
                if !m.ctrl && !m.command {
                    self.selected.clear();
                }
                self.selected.extend(lo..=hi);
            } else if m.ctrl || m.command {
                if !self.selected.remove(&i) {
                    self.selected.insert(i);
                }
                self.anchor = Some(i);
            } else {
                self.selected.clear();
                self.selected.insert(i);
                self.anchor = Some(i);
            }
        }
        if let Some(i) = activated {
            self.activate(i, actions);
        }
        if let Some((c, sel)) = edit_cmd {
            self.selected = sel.into_iter().collect();
            self.run_cmd(&ctx, c, actions, toasts);
        }
        if let Some((a, sel)) = menu_action {
            self.run_menu(a, sel, &ctx, actions, toasts);
        }
    }

    fn run_menu(
        &mut self,
        a: actions::MenuAction,
        sel: Vec<usize>,
        ctx: &egui::Context,
        actions: &mut Vec<AppAction>,
        toasts: &mut Toasts,
    ) {
        let items: Vec<ListItem> = if a == actions::MenuAction::ExtractAll {
            // every file of the current folder, whatever is selected
            self.items.clone()
        } else {
            sel.iter()
                .filter_map(|&i| self.items.get(i).cloned())
                .collect()
        };
        match a {
            actions::MenuAction::Open => {
                if let Some(&i) = sel.first() {
                    self.activate(i, actions);
                }
            }
            actions::MenuAction::GoToFolder => {
                if let Some(Target::File(e) | Target::Dir(e)) =
                    items.first().map(|i| i.target.clone())
                    && let Some(p) = e.parent()
                {
                    self.navigate(Location::Dir(p));
                }
            }
            other => {
                if let Some(job) = actions::run(other, &items, ctx, actions, toasts) {
                    self.jobs.push(job);
                }
            }
        }
    }
}

/// Select the whole text of a text box that just got focus.
fn select_all_text(ctx: &egui::Context, id: egui::Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    if let Some(mut st) = egui::TextEdit::load_state(ctx, id) {
        st.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(text.chars().count()),
        )));
        st.store(ctx, id);
    }
}

fn ui_modifiers(r: &egui::Response) -> egui::Modifiers {
    r.ctx.input(|i| i.modifiers)
}
