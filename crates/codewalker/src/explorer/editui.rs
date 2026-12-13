//! Explorer menus, edit mode, mods folder workflow and the dialogs around `edit.rs`
//! (ports of the menu / toolbar handlers of `ExploreForm`).

use std::path::PathBuf;
use std::sync::Arc;

use cw_render::egui;
use cw_rpf::{EntryRef, RpfFile};

use super::actions::MenuAction;
use super::config::{ExplorerConfig, ExplorerTheme, ViewKind};
use super::dialogs::{Answer, Dialog};
use super::edit::{self, EditTarget, Op};
use super::{Explorer, ListItem, Location, Target};
use crate::filetype::format_size;
use crate::game::Pending;
use crate::toasts::Toasts;
use crate::viewers::AppAction;

/// A target archive for an edit: the explorer target plus the opened top level archive.
#[derive(Clone)]
pub struct Tgt {
    /// Where to write.
    pub target: EditTarget,
    /// The opened top level archive (for encryption checks).
    pub top: Arc<RpfFile>,
}

/// What a pending dialog is about.
pub enum Ask {
    /// "Entering edit mode".
    EnterEditMode,
    /// New folder name.
    NewFolder(Tgt),
    /// New archive name.
    NewRpf(Tgt),
    /// New YTD name.
    NewYtd(Tgt),
    /// Rename the entry at this inner path.
    Rename(Tgt, String),
    /// Delete these inner paths.
    Delete(Tgt, Vec<String>),
    /// The file exists in the mods folder: replace it?
    ReplaceMods(Tgt),
    /// Convert the archive to OPEN encryption before running the operation.
    Convert(Tgt, Op),
    /// Information only.
    #[allow(dead_code)] // kept for parity/state; not read yet
    Info,
}

/// Which file picker is running.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    /// Import raw files.
    ImportRaw,
    /// Import XML files.
    ImportXml,
    /// Replace the selected file.
    Replace,
    /// Open a folder.
    Folder,
}

/// A command from the menus / keyboard.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    /// An action shared with the context menu (view, extract, export).
    Legacy(MenuAction),
    /// Toggle edit mode.
    ToggleEdit,
    /// Import raw files.
    ImportRaw,
    /// Import XML files.
    ImportXml,
    /// Import FBX (not available).
    ImportFbx,
    /// Copy selected files.
    Copy,
    /// Copy file paths.
    CopyPath,
    /// Copy a file list.
    CopyFileList,
    /// Paste files.
    Paste,
    /// Rename.
    Rename,
    /// Delete.
    Delete,
    /// Replace file contents.
    Replace,
    /// Select all.
    SelectAll,
    /// New folder.
    NewFolder,
    /// New RPF archive.
    NewRpf,
    /// New YTD file.
    NewYtd,
    /// Open File Location.
    OpenLocation,
    /// Defragment archive dialog.
    Defragment,
    /// Open Folder...
    OpenFolder,
}

/// Defragment dialog state.
pub struct DefragWin {
    tgt: Tgt,
    current: u64,
    after: Option<Pending<u64>>,
    new_size: Option<u64>,
}

/// Edit related explorer state.
#[derive(Default)]
pub struct EditState {
    /// Edit mode (off by default).
    pub edit_mode: bool,
    /// Saved options.
    pub cfg: ExplorerConfig,
    /// Dialog + what it is for.
    pub dialog: Option<(Dialog, Ask)>,
    /// Copied entries.
    pub clipboard: Vec<EntryRef>,
    /// A running edit job and the directory to show afterwards.
    #[allow(clippy::type_complexity)] // job + target directory
    pub job: Option<(Pending<(String, Arc<RpfFile>)>, String)>,
    /// File picker.
    pub pick: Option<(Pending<Vec<PathBuf>>, PickKind)>,
    /// Defragment dialog.
    pub defrag: Option<DefragWin>,
    /// Filter the current folder instead of global search.
    pub filter: bool,
    /// Files dropped onto the window.
    pub drops: Vec<(PathBuf, bool)>,
    started: bool,
}

/// `SearchMatch`: all `*` separated terms must occur in order.
pub fn search_match(test: &str, terms: &[String]) -> bool {
    let mut start = 0;
    for t in terms {
        if start >= test.len() {
            return false;
        }
        match test[start..].find(t.as_str()) {
            Some(i) => start += i + t.len(),
            None => return false,
        }
    }
    true
}

/// Split a search text into lowercase terms.
pub fn search_terms(q: &str) -> Vec<String> {
    q.to_lowercase()
        .split('*')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn item_path(it: &ListItem) -> Option<String> {
    match &it.target {
        Target::File(e) | Target::Dir(e) => Some(e.path().to_string()),
        Target::Rpf(rf) => Some(rf.path.clone()),
        _ => None,
    }
}

/// Draw the edit-related part of the list context menu.
pub fn context_extra(
    ui: &mut egui::Ui,
    st: &EditState,
    items: &[ListItem],
    sel: &[usize],
    in_search: bool,
) -> Option<Cmd> {
    let mut out = None;
    let single = sel.len() == 1;
    let any_file = sel.iter().any(|&i| {
        items
            .get(i)
            .is_some_and(|it| matches!(it.target, Target::File(_)))
    });
    ui.separator();
    ui.menu_button("New", |ui| {
        let en = st.edit_mode && !in_search;
        if ui.add_enabled(en, egui::Button::new("Folder...")).clicked() {
            out = Some(Cmd::NewFolder);
            ui.close();
        }
        if ui
            .add_enabled(en, egui::Button::new("RPF Archive..."))
            .clicked()
        {
            out = Some(Cmd::NewRpf);
            ui.close();
        }
        if ui
            .add_enabled(en, egui::Button::new("YTD File..."))
            .clicked()
        {
            out = Some(Cmd::NewYtd);
            ui.close();
        }
    });
    if st.edit_mode && !in_search {
        if ui.button("Import FBX...").clicked() {
            out = Some(Cmd::ImportFbx);
            ui.close();
        }
        if ui.button("Import XML...").clicked() {
            out = Some(Cmd::ImportXml);
            ui.close();
        }
        if ui.button("Import Raw...").clicked() {
            out = Some(Cmd::ImportRaw);
            ui.close();
        }
        if ui
            .add_enabled(single && any_file, egui::Button::new("Replace..."))
            .clicked()
        {
            out = Some(Cmd::Replace);
            ui.close();
        }
    }
    ui.separator();
    if ui
        .add_enabled(any_file, egui::Button::new("Copy"))
        .clicked()
    {
        out = Some(Cmd::Copy);
        ui.close();
    }
    if ui.button("Copy Path").clicked() {
        out = Some(Cmd::CopyPath);
        ui.close();
    }
    if ui.button("Copy File List").clicked() {
        out = Some(Cmd::CopyFileList);
        ui.close();
    }
    if st.edit_mode
        && ui
            .add_enabled(!st.clipboard.is_empty(), egui::Button::new("Paste"))
            .clicked()
    {
        out = Some(Cmd::Paste);
        ui.close();
    }
    ui.separator();
    if ui.button("Open File Location").clicked() {
        out = Some(Cmd::OpenLocation);
        ui.close();
    }
    if st.edit_mode && !in_search {
        if ui
            .add_enabled(single, egui::Button::new("Rename"))
            .clicked()
        {
            out = Some(Cmd::Rename);
            ui.close();
        }
        if ui.button("Delete").clicked() {
            out = Some(Cmd::Delete);
            ui.close();
        }
        if ui.button("Defragment Archive...").clicked() {
            out = Some(Cmd::Defragment);
            ui.close();
        }
    }
    ui.separator();
    if ui.button("Select All").clicked() {
        out = Some(Cmd::SelectAll);
        ui.close();
    }
    out
}

impl Explorer {
    /// First frame: load the saved options.
    pub(super) fn edit_init(&mut self, ctx: &egui::Context) {
        if self.edit.started {
            return;
        }
        self.edit.started = true;
        self.edit.cfg = ExplorerConfig::load();
        self.edit.edit_mode = self.edit.cfg.start_in_edit_mode;
        self.apply_theme(ctx);
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        match self.edit.cfg.theme {
            ExplorerTheme::Light => ctx.set_theme(egui::Theme::Light),
            _ => ctx.set_theme(egui::Theme::Dark),
        }
    }

    /// The archive and directory of the current location.
    pub(super) fn current_tgt(&self) -> Option<Tgt> {
        let Location::Dir(e) = &self.location else {
            return None;
        };
        self.tgt_for(e.path(), &e.file)
    }

    fn tgt_for(&self, path: &str, rf: &Arc<RpfFile>) -> Option<Tgt> {
        let mut top = rf.clone();
        let mut guard = 0;
        while let Some(pp) = top.parent_path.clone() {
            guard += 1;
            if guard > 16 {
                return None;
            }
            let m = self.manager.as_ref()?;
            top = m
                .find_rpf_file_ex(&pp, true)
                .or_else(|| m.find_rpf_file(&pp))?;
        }
        let physical = top.physical_path()?.to_path_buf();
        let p = path.replace('/', "\\");
        let inner = edit::split_top(&p).map(|(_, i)| i).unwrap_or_default();
        Some(Tgt {
            target: EditTarget {
                top_rel: top.path.clone(),
                physical,
                inner,
            },
            top,
        })
    }

    fn editable_here(&self) -> bool {
        self.edit.edit_mode && matches!(self.location, Location::Dir(_))
    }

    fn in_game_folder(&self, t: &Tgt) -> bool {
        match &self.manager {
            Some(m) => t.target.physical.starts_with(&m.folder),
            None => false,
        }
    }

    /// Warning panel under the toolbar (`EnsureEditModeWarning`).
    pub(super) fn edit_warning_ui(&mut self, ui: &mut egui::Ui) {
        if !self.edit.edit_mode {
            return;
        }
        let Some(t) = self.current_tgt() else {
            return;
        };
        if t.target.top_rel.starts_with("mods\\") || !self.in_game_folder(&t) {
            return;
        }
        let ctx = ui.ctx().clone();
        let mut copy = false;
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(110, 40, 40))
            .inner_margin(4.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(
                        egui::Color32::WHITE,
                        "Warning: You are directly editing base game files",
                    );
                    if ui.button("Copy to mods folder").clicked() {
                        copy = true;
                    }
                });
            });
        if copy {
            self.copy_to_mods(&ctx, t);
        }
    }

    /// `CopyToModsFolder`.
    fn copy_to_mods(&mut self, ctx: &egui::Context, t: Tgt) {
        let Some(m) = self.manager.clone() else {
            return;
        };
        let dst = m
            .folder
            .join("mods")
            .join(t.target.top_rel.replace('\\', "/"));
        if dst.exists() {
            self.edit.dialog = Some((
                Dialog::confirm(
                    "File already exists",
                    format!(
                        "File {} already exists in the mods folder!\nDo you want to replace it?",
                        t.target.top_rel
                    ),
                ),
                Ask::ReplaceMods(t),
            ));
        } else {
            self.run_copy_mods(ctx, t, true);
        }
    }

    fn run_copy_mods(&mut self, ctx: &egui::Context, t: Tgt, copy: bool) {
        let Some(m) = self.manager.clone() else {
            return;
        };
        let rel = t.target.top_rel.clone();
        let dst = m.folder.join("mods").join(rel.replace('\\', "/"));
        let src = t.target.physical.clone();
        let inner = t.target.inner.clone();
        let new_rel = format!("mods\\{rel}");
        let job = Pending::spawn_thread(ctx, "copying to mods folder", move || {
            if copy {
                if let Some(d) = dst.parent() {
                    std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
                }
                std::fs::copy(&src, &dst)
                    .map_err(|e| format!("copying {} failed: {e}", src.display()))?;
            }
            let rf = RpfFile::open(&dst, &new_rel).map_err(|e| format!("{new_rel}: {e}"))?;
            Ok((format!("Copied {new_rel}."), Arc::new(rf)))
        });
        self.edit.job = Some((job, inner));
    }

    /// Start an operation (asks about encryption first, like `EnsureRpfValidEncryption`).
    pub(super) fn start_op(&mut self, ctx: &egui::Context, t: Tgt, op: Op) {
        if !self.edit.cfg.keep_encryption && !edit::is_valid_encryption(&t.top, &t.target.inner) {
            let chain = edit::encryption_chain(&t.top, &t.target.inner);
            let (name, enc) = chain
                .iter()
                .find(|(_, e)| {
                    !matches!(e, cw_rpf::RpfEncryption::Open | cw_rpf::RpfEncryption::None)
                })
                .cloned()
                .unwrap_or_default_enc();
            self.edit.dialog = Some((
                Dialog::confirm(
                    "Change RPF encryption type",
                    format!(
                        "Archive {name} is currently set to {enc:?} encryption.\nAre you sure you want to change this archive to OPEN encryption?\nLoading by the game will require a mod loader such as OpenRPF.asi or OpenIV.asi."
                    ),
                ),
                Ask::Convert(t, op),
            ));
            return;
        }
        self.spawn_op(ctx, t, op, false);
    }

    fn spawn_op(&mut self, ctx: &egui::Context, t: Tgt, op: Op, convert: bool) {
        if self.edit.job.is_some() {
            return;
        }
        let target = t.target.clone();
        let inner = target.inner.clone();
        let keys = cw_crypto::keys::global();
        let job = Pending::spawn_thread(ctx, "editing archive", move || {
            let msg = edit::apply(&target, op, convert, keys)?;
            let rf = RpfFile::open(&target.physical, &target.top_rel)
                .map_err(|e| format!("reopening {}: {e}", target.top_rel))?;
            Ok((msg, Arc::new(rf)))
        });
        self.edit.job = Some((job, inner));
    }

    fn answer(&mut self, ctx: &egui::Context, ask: Ask, ans: Answer, toasts: &mut Toasts) {
        match (ask, ans) {
            (Ask::ReplaceMods(t), Answer::No) => self.run_copy_mods(ctx, t, false),
            (_, Answer::No) => {}
            (Ask::EnterEditMode, Answer::Yes(_)) => self.edit.edit_mode = true,
            (Ask::Info, _) => {}
            (Ask::ReplaceMods(t), Answer::Yes(_)) => self.run_copy_mods(ctx, t, true),
            (Ask::Convert(t, op), Answer::Yes(_)) => self.spawn_op(ctx, t, op, true),
            (Ask::NewFolder(t), Answer::Yes(n)) => self.start_op(ctx, t, Op::NewFolder(n)),
            (Ask::NewRpf(t), Answer::Yes(n)) => {
                if edit::is_filename_ok(&n) {
                    self.start_op(ctx, t, Op::NewRpf(n));
                } else {
                    toasts.error("Unable to create archive: invalid name");
                }
            }
            (Ask::NewYtd(t), Answer::Yes(n)) => {
                if edit::is_filename_ok(&n) {
                    self.start_op(ctx, t, Op::NewYtd(n));
                } else {
                    toasts.error("Unable to create YTD: invalid name");
                }
            }
            (Ask::Rename(t, inner), Answer::Yes(n)) => {
                if edit::is_filename_ok(&n) {
                    self.start_op(ctx, t, Op::Rename { inner, new_name: n });
                } else {
                    toasts.error("Unable to rename item");
                }
            }
            (Ask::Delete(t, paths), Answer::Yes(_)) => self.start_op(ctx, t, Op::Delete(paths)),
        }
    }

    /// Poll jobs and dialogs; called every frame.
    pub(super) fn edit_poll(&mut self, ctx: &egui::Context, toasts: &mut Toasts) {
        // dialog
        let ans = match &mut self.edit.dialog {
            Some((d, _)) => d.show(ctx),
            None => None,
        };
        if let Some(a) = ans
            && let Some((_, ask)) = self.edit.dialog.take()
        {
            self.answer(ctx, ask, a, toasts);
        }
        // edit job
        if let Some((j, inner)) = &mut self.edit.job
            && let Some(r) = j.poll()
        {
            let inner = inner.clone();
            self.edit.job = None;
            match r {
                Ok((msg, top)) => {
                    toasts.info(msg);
                    let loc = edit::find_dir_in(&top, &inner)
                        .or_else(|| edit::find_dir_in(&top, ""))
                        .map(Location::Dir);
                    if let Some(l) = loc {
                        self.location = l;
                    }
                    self.refresh();
                }
                Err(e) => {
                    toasts.error(e);
                    self.refresh();
                }
            }
        }
        // picker
        if let Some((p, kind)) = &mut self.edit.pick
            && let Some(r) = p.poll()
        {
            let kind = *kind;
            self.edit.pick = None;
            match r {
                Ok(files) if !files.is_empty() => self.picked(ctx, kind, files, toasts),
                Ok(_) => {}
                Err(e) => toasts.error(e),
            }
        }
        // dropped files
        if !self.edit.drops.is_empty() {
            let drops = std::mem::take(&mut self.edit.drops);
            if let Some(t) = self.current_tgt() {
                let raw = drops.iter().any(|d| d.1);
                let paths: Vec<PathBuf> = drops.into_iter().map(|d| d.0).collect();
                self.start_op(ctx, t, Op::Import { paths, raw });
            }
        }
        // defragment window
        self.defrag_ui(ctx, toasts);
    }

    /// Offer dropped files to the explorer (edit mode only). Returns true if taken.
    pub fn accept_drop(&mut self, paths: &[PathBuf], shift: bool) -> bool {
        if !self.editable_here() || paths.is_empty() {
            return false;
        }
        for p in paths {
            self.edit.drops.push((p.clone(), shift));
        }
        true
    }

    fn picked(
        &mut self,
        ctx: &egui::Context,
        kind: PickKind,
        files: Vec<PathBuf>,
        toasts: &mut Toasts,
    ) {
        match kind {
            PickKind::Folder => {
                let f = files[0].to_string_lossy().into_owned();
                self.edit.cfg.add_folder(&f);
                self.edit.cfg.save();
                self.open_extra_folder(&files[0], toasts);
            }
            PickKind::ImportRaw | PickKind::ImportXml => {
                if let Some(t) = self.current_tgt() {
                    let raw = kind == PickKind::ImportRaw;
                    self.start_op(ctx, t, Op::Import { paths: files, raw });
                }
            }
            PickKind::Replace => {
                let sel = self.sel_items();
                if let (Some(t), Some(it)) = (self.current_tgt(), sel.first())
                    && let Some(inner) =
                        item_path(it).and_then(|p| edit::split_top(&p)).map(|x| x.1)
                {
                    self.start_op(
                        ctx,
                        t,
                        Op::Replace {
                            inner,
                            file: files[0].clone(),
                        },
                    );
                }
            }
        }
    }

    /// Show the archives of a folder chosen with Open Folder.
    fn open_extra_folder(&mut self, folder: &std::path::Path, toasts: &mut Toasts) {
        let mut items = Vec::new();
        let mut rd: Vec<_> = match std::fs::read_dir(folder) {
            Ok(r) => r.flatten().map(|e| e.path()).collect(),
            Err(e) => {
                toasts.error(format!("{}: {e}", folder.display()));
                return;
            }
        };
        rd.sort();
        for p in rd {
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("rpf")) {
                let name = p
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                match RpfFile::open(&p, &name.to_lowercase()) {
                    Ok(rf) => items.push(super::rpf_item(&Arc::new(rf))),
                    Err(e) => toasts.error(format!("{name}: {e}")),
                }
            }
        }
        self.items = items;
        self.selected.clear();
        self.path_text = folder.display().to_string();
        toasts.info(format!(
            "{}: {} archive(s)",
            folder.display(),
            self.items.len()
        ));
    }

    fn sel_items(&self) -> Vec<ListItem> {
        self.selected
            .iter()
            .filter_map(|&i| self.items.get(i).cloned())
            .collect()
    }

    fn pick_files(&mut self, ctx: &egui::Context, kind: PickKind) {
        if self.edit.pick.is_some() {
            return;
        }
        let last = self.edit.cfg.last_folder.clone();
        let p = Pending::spawn_thread(ctx, "choosing files", move || {
            let mut d = rfd::FileDialog::new();
            if !last.is_empty() {
                d = d.set_directory(&last);
            }
            Ok(match kind {
                PickKind::ImportXml => d.add_filter("XML Files", &["xml"]).pick_files(),
                PickKind::ImportRaw => d.pick_files(),
                PickKind::Replace => d.pick_file().map(|f| vec![f]),
                PickKind::Folder => d.pick_folder().map(|f| vec![f]),
            }
            .unwrap_or_default())
        });
        self.edit.pick = Some((p, kind));
    }

    /// Execute a menu / keyboard command.
    pub(super) fn run_cmd(
        &mut self,
        ctx: &egui::Context,
        cmd: Cmd,
        actions: &mut Vec<AppAction>,
        toasts: &mut Toasts,
    ) {
        let sel = self.sel_items();
        let editable = self.editable_here();
        let in_search = matches!(self.location, Location::Search(_));
        match cmd {
            Cmd::Legacy(a) => {
                let idx: Vec<usize> = self.selected.iter().copied().collect();
                self.run_menu(a, idx, ctx, actions, toasts);
            }
            Cmd::ToggleEdit => {
                if self.edit.edit_mode {
                    self.edit.edit_mode = false;
                } else {
                    self.edit.dialog = Some((
                        Dialog::confirm(
                            "Warning - Entering edit mode",
                            "While in edit mode, all changes are automatically saved.\nDo you want to continue?",
                        ),
                        Ask::EnterEditMode,
                    ));
                }
            }
            Cmd::SelectAll => {
                self.selected = (0..self.items.len()).collect();
            }
            Cmd::OpenFolder => self.pick_files(ctx, PickKind::Folder),
            Cmd::Copy => {
                self.edit.clipboard = sel
                    .iter()
                    .filter_map(|it| match &it.target {
                        Target::File(e) => Some(e.clone()),
                        _ => None,
                    })
                    .collect();
                toasts.info(format!("copied {} file(s)", self.edit.clipboard.len()));
            }
            Cmd::CopyPath => {
                let t: Vec<String> = sel.iter().filter_map(item_path).collect();
                ctx.copy_text(t.join("\n"));
            }
            Cmd::CopyFileList => {
                let t: Vec<String> = sel
                    .iter()
                    .map(|it| format!("{}\t{}", it.name, format_size(it.size)))
                    .collect();
                ctx.copy_text(t.join("\n"));
            }
            Cmd::OpenLocation => {
                let phys = sel
                    .first()
                    .and_then(|it| match &it.target {
                        Target::Rpf(rf) => rf.physical_path().map(|p| p.to_path_buf()),
                        Target::File(e) | Target::Dir(e) => {
                            e.file.physical_path().map(|p| p.to_path_buf())
                        }
                        _ => None,
                    })
                    .or_else(|| match &self.location {
                        Location::Dir(e) => e.file.physical_path().map(|p| p.to_path_buf()),
                        _ => self.manager.as_ref().map(|m| m.folder.clone()),
                    });
                match phys {
                    Some(p) => reveal(&p),
                    None => toasts.error("no file location"),
                }
            }
            Cmd::ImportFbx => toasts.info("Import FBX is not available yet"),
            _ if !editable => {
                toasts.info("Enable Edit mode and open a folder inside an archive first")
            }
            _ if in_search => toasts.info("Not available in search results"),
            Cmd::NewFolder | Cmd::NewRpf | Cmd::NewYtd => {
                let Some(t) = self.current_tgt() else { return };
                let (d, a) = match cmd {
                    Cmd::NewFolder => (
                        Dialog::prompt(
                            "Create folder",
                            "Enter a name for the new folder:",
                            "folder",
                        ),
                        Ask::NewFolder(t),
                    ),
                    Cmd::NewRpf => (
                        Dialog::prompt(
                            "Create RPF7 archive",
                            "Enter a name for the new archive:",
                            "new",
                        ),
                        Ask::NewRpf(t),
                    ),
                    _ => (
                        Dialog::prompt(
                            "Create YTD (Texture Dictionary)",
                            "Enter a name for the new YTD file:",
                            "new",
                        ),
                        Ask::NewYtd(t),
                    ),
                };
                self.edit.dialog = Some((d, a));
            }
            Cmd::ImportRaw => self.pick_files(ctx, PickKind::ImportRaw),
            Cmd::ImportXml => self.pick_files(ctx, PickKind::ImportXml),
            Cmd::Replace => {
                if sel.len() == 1 && matches!(sel[0].target, Target::File(_)) {
                    self.pick_files(ctx, PickKind::Replace);
                }
            }
            Cmd::Paste => {
                if let Some(t) = self.current_tgt()
                    && !self.edit.clipboard.is_empty()
                {
                    let c = self.edit.clipboard.clone();
                    self.start_op(ctx, t, Op::Paste(c));
                }
            }
            Cmd::Rename => {
                if let (Some(t), Some(it)) = (self.current_tgt(), sel.first())
                    && let Some(p) = item_path(it)
                    && let Some((_, inner)) = edit::split_top(&p)
                    && !inner.is_empty()
                {
                    self.edit.dialog = Some((
                        Dialog::prompt(
                            "Rename item",
                            "Enter the new name for this item:",
                            &it.name,
                        ),
                        Ask::Rename(t, inner),
                    ));
                }
            }
            Cmd::Delete => {
                let Some(t) = self.current_tgt() else { return };
                let mut paths = Vec::new();
                let mut msg = None;
                for it in &sel {
                    let Some(p) = item_path(it) else { continue };
                    let Some((_, inner)) = edit::split_top(&p) else {
                        continue;
                    };
                    if inner.is_empty() {
                        continue;
                    }
                    match &it.target {
                        Target::Rpf(_) => {
                            msg = Some(format!(
                                "Are you sure you want to delete this archive?\n{p}"
                            ))
                        }
                        Target::Dir(e) if !e.children().is_empty() => {
                            msg = Some(format!(
                                "Are you sure you want to delete this folder and all its contents?\n{p}"
                            ))
                        }
                        _ => {}
                    }
                    paths.push(inner);
                }
                if paths.is_empty() {
                    return;
                }
                match msg {
                    Some(m) => {
                        self.edit.dialog =
                            Some((Dialog::confirm("Delete item", m), Ask::Delete(t, paths)))
                    }
                    None => self.start_op(ctx, t, Op::Delete(paths)),
                }
            }
            Cmd::Defragment => {
                if let Some(t) = self.current_tgt() {
                    let current = std::fs::metadata(&t.target.physical)
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let phys = t.target.physical.clone();
                    let after = Pending::spawn_thread(ctx, "measuring", move || {
                        let w = cw_rpf::RpfWriter::open(&phys).map_err(|e| e.to_string())?;
                        w.defragmented_size().map_err(|e| e.to_string())
                    });
                    self.edit.defrag = Some(DefragWin {
                        tgt: t,
                        current,
                        after: Some(after),
                        new_size: None,
                    });
                }
            }
        }
    }

    fn defrag_ui(&mut self, ctx: &egui::Context, toasts: &mut Toasts) {
        let Some(d) = &mut self.edit.defrag else {
            return;
        };
        if let Some(j) = &mut d.after
            && let Some(r) = j.poll()
        {
            d.after = None;
            match r {
                Ok(n) => d.new_size = Some(n),
                Err(e) => toasts.error(e),
            }
        }
        let mut close = false;
        let mut begin = false;
        egui::Window::new("Defragment RPF Archive - CodeWalker by dexyfex")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(520.0);
                ui.label(format!("Archive: {}", d.tgt.target.top_rel));
                ui.label(format!("Archive current size: {}", format_size(d.current)));
                match d.new_size {
                    Some(n) => {
                        ui.label(format!("Defragmented size: {}", format_size(n)));
                        ui.label(format!(
                            "Size reduction: {}",
                            format_size(d.current.saturating_sub(n))
                        ));
                        if n >= d.current {
                            ui.label("Defragmentation not required.");
                        } else {
                            ui.label("Ready to defragment.");
                        }
                    }
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Calculating...");
                        });
                    }
                }
                ui.label("Nested archives are always processed recursively.");
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(d.new_size.is_some(), egui::Button::new("Begin Defragment"))
                        .clicked()
                    {
                        begin = true;
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
        if begin || close {
            let d = self.edit.defrag.take();
            if begin && let Some(d) = d {
                self.start_op(ctx, d.tgt, Op::Defragment);
            }
        }
    }

    /// Keyboard shortcuts of the list (`MainListView_KeyDown`).
    pub(super) fn handle_keys(
        &mut self,
        ctx: &egui::Context,
        actions: &mut Vec<AppAction>,
        toasts: &mut Toasts,
    ) {
        use egui::{Key, Modifiers};
        let (copy_ev, paste_ev) = ctx.input(|i| {
            (
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))),
            )
        });
        let c = Modifiers::COMMAND;
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let mut cmd = None;
        ctx.input_mut(|i| {
            if i.consume_key(cs, Key::C) {
                cmd = Some(Cmd::CopyPath);
            } else if i.consume_key(cs, Key::E) {
                cmd = Some(Cmd::Legacy(MenuAction::ExtractRaw));
            } else if i.consume_key(c, Key::P) {
                cmd = Some(Cmd::Legacy(MenuAction::View));
            } else if i.consume_key(c, Key::H) {
                cmd = Some(Cmd::Legacy(MenuAction::ViewHex));
            } else if i.consume_key(c, Key::S) {
                cmd = Some(Cmd::Legacy(MenuAction::ExportXml));
            } else if i.consume_key(c, Key::E) {
                cmd = Some(Cmd::Legacy(MenuAction::ExtractRaw));
            } else if i.consume_key(c, Key::A) {
                cmd = Some(Cmd::SelectAll);
            } else if i.consume_key(Modifiers::SHIFT, Key::Insert) {
                cmd = Some(Cmd::ImportXml);
            } else if i.consume_key(Modifiers::NONE, Key::Insert) {
                cmd = Some(Cmd::ImportRaw);
            } else if i.consume_key(Modifiers::NONE, Key::F2) {
                cmd = Some(Cmd::Rename);
            } else if i.consume_key(Modifiers::NONE, Key::Delete)
                || i.consume_key(Modifiers::SHIFT, Key::Delete)
            {
                cmd = Some(Cmd::Delete);
            }
        });
        if cmd.is_none() {
            if copy_ev {
                cmd = Some(Cmd::Copy);
            } else if paste_ev {
                cmd = Some(Cmd::Paste);
            }
        }
        if let Some(c) = cmd {
            self.run_cmd(ctx, c, actions, toasts);
        }
    }

    /// The menu bar (File / Edit / View / Tools / Options).
    pub(super) fn menu_bar_ui(
        &mut self,
        ui: &mut egui::Ui,
        actions: &mut Vec<AppAction>,
        toasts: &mut Toasts,
    ) {
        let ctx = ui.ctx().clone();
        let mut cmd: Option<Cmd> = None;
        let sel = self.sel_items();
        let isfile = sel.iter().any(|it| matches!(it.target, Target::File(_)));
        let isitem = !sel.is_empty();
        let em = self.edit.edit_mode;
        let search = matches!(self.location, Location::Search(_));
        let canedit = em && !search && isitem;
        let canimport = em && !search;
        let recent = self.edit.cfg.extra_folders.clone();
        let mut open_recent: Option<String> = None;
        let mut cfg_changed = false;
        let mut theme_changed = false;
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open Folder...").clicked() {
                    cmd = Some(Cmd::OpenFolder);
                    ui.close();
                }
                ui.menu_button("Recent folders", |ui| {
                    if recent.is_empty() {
                        ui.label("(none)");
                    }
                    for f in &recent {
                        if ui.button(f).clicked() {
                            open_recent = Some(f.clone());
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if ui.button("Exit").clicked() {
                    ui.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                let mut b = |ui: &mut egui::Ui, en: bool, label: &str, c: Cmd| {
                    if ui.add_enabled(en, egui::Button::new(label)).clicked() {
                        cmd = Some(c);
                        ui.close();
                    }
                };
                b(ui, isfile, "View...", Cmd::Legacy(MenuAction::View));
                b(ui, isfile, "View Hex...", Cmd::Legacy(MenuAction::ViewHex));
                ui.separator();
                b(
                    ui,
                    isfile,
                    "Export XML...",
                    Cmd::Legacy(MenuAction::ExportXml),
                );
                b(
                    ui,
                    isitem,
                    "Extract Raw...",
                    Cmd::Legacy(MenuAction::ExtractRaw),
                );
                b(
                    ui,
                    isitem,
                    "Extract All...",
                    Cmd::Legacy(MenuAction::ExtractRaw),
                );
                if canimport {
                    ui.separator();
                    b(ui, true, "Import FBX...", Cmd::ImportFbx);
                    b(ui, true, "Import XML...", Cmd::ImportXml);
                    b(ui, true, "Import Raw...", Cmd::ImportRaw);
                }
                ui.separator();
                b(ui, isfile, "Copy", Cmd::Copy);
                b(ui, isitem, "Copy Path", Cmd::CopyPath);
                b(ui, isitem, "Copy File List", Cmd::CopyFileList);
                if em {
                    b(ui, !self.edit.clipboard.is_empty(), "Paste", Cmd::Paste);
                }
                if canedit {
                    ui.separator();
                    b(ui, sel.len() == 1, "Rename...", Cmd::Rename);
                    b(ui, true, "Delete", Cmd::Delete);
                    b(ui, sel.len() == 1 && isfile, "Replace...", Cmd::Replace);
                }
                ui.separator();
                b(ui, true, "Select All", Cmd::SelectAll);
                ui.separator();
                let label = if em {
                    "Exit Edit mode"
                } else {
                    "Enter Edit mode"
                };
                b(ui, true, label, Cmd::ToggleEdit);
            });
            ui.menu_button("View", |ui| {
                for (k, l) in [
                    (ViewKind::LargeIcons, "Large Icons"),
                    (ViewKind::SmallIcons, "Small Icons"),
                    (ViewKind::List, "List"),
                    (ViewKind::Details, "Details"),
                ] {
                    if ui.selectable_label(self.edit.cfg.view == k, l).clicked() {
                        self.edit.cfg.view = k;
                        cfg_changed = true;
                        ui.close();
                    }
                }
                ui.separator();
                ui.menu_button("Theme", |ui| {
                    for (k, l) in [
                        (ExplorerTheme::Windows, "Windows"),
                        (ExplorerTheme::Blue, "Blue"),
                        (ExplorerTheme::Light, "Light"),
                        (ExplorerTheme::Dark, "Dark"),
                    ] {
                        if ui.selectable_label(self.edit.cfg.theme == k, l).clicked() {
                            self.edit.cfg.theme = k;
                            cfg_changed = true;
                            theme_changed = true;
                            ui.close();
                        }
                    }
                });
            });
            ui.menu_button("Tools", |ui| {
                for l in [
                    "Binary Search...",
                    "Audio Explorer",
                    "Old RPF Browser",
                    "JenkGen",
                    "JenkInd",
                    "Asset Converter",
                ] {
                    if ui.button(l).clicked() {
                        let m = match l {
                            "JenkGen" => "JenkGen: use the main Tools → Hash generator".to_string(),
                            _ => format!("{l}: not available yet"),
                        };
                        toasts.info(m);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Options", |ui| {
                if ui
                    .checkbox(&mut self.edit.cfg.start_in_edit_mode, "Start in Edit mode")
                    .changed()
                {
                    cfg_changed = true;
                }
                if ui
                    .checkbox(
                        &mut self.edit.cfg.keep_encryption,
                        "Keep archive encryption when editing (don't ask)",
                    )
                    .changed()
                {
                    cfg_changed = true;
                }
                ui.menu_button("Start in Folder", |ui| {
                    if ui.button("(Default)").clicked() {
                        self.edit.cfg.start_folder.clear();
                        cfg_changed = true;
                        ui.close();
                    }
                    if ui.button("Set to Default").clicked() {
                        self.edit.cfg.start_folder.clear();
                        cfg_changed = true;
                        ui.close();
                    }
                    if ui.button("Set to Current Folder").clicked() {
                        self.edit.cfg.start_folder = self.location.path();
                        cfg_changed = true;
                        ui.close();
                    }
                    if !self.edit.cfg.start_folder.is_empty() {
                        ui.label(format!("Current: {}", self.edit.cfg.start_folder));
                    }
                });
            });
        });
        if cfg_changed {
            self.edit.cfg.save();
        }
        if theme_changed {
            self.apply_theme(&ctx);
        }
        if let Some(f) = open_recent {
            self.open_extra_folder(&PathBuf::from(&f), toasts);
        }
        if let Some(c) = cmd {
            self.run_cmd(&ctx, c, actions, toasts);
        }
    }
}

trait UnwrapEnc {
    fn unwrap_or_default_enc(self) -> (String, cw_rpf::RpfEncryption);
}

impl UnwrapEnc for Option<(String, cw_rpf::RpfEncryption)> {
    fn unwrap_or_default_enc(self) -> (String, cw_rpf::RpfEncryption) {
        self.unwrap_or_else(|| (String::new(), cw_rpf::RpfEncryption::Open))
    }
}

/// Show a file in the OS file manager.
fn reveal(p: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe")
            .arg(format!("/select,{}", p.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let dir = p.parent().unwrap_or(p);
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_terms_match_in_order() {
        let t = search_terms("a*c");
        assert!(search_match("abc", &t));
        assert!(!search_match("cba", &t));
        assert!(search_match("anything", &search_terms("")));
    }
}
