//! Application state: settings, game loading, menus, the dock area with the explorer,
//! world view and viewer tabs, the welcome screen, drag and drop and tool windows.

use std::path::PathBuf;
use std::sync::Arc;

use cw_render::{Renderer, eframe, egui};
use egui_dock::{DockArea, DockState, Style, TabViewer};

use crate::explorer::Explorer;
use crate::filetype::{FileSource, ViewMode};
use crate::game::{Game, GameStatus, Pending};
use crate::settings::{GameFolderInfo, Settings, detect_game_folders, validate_game_folder};
use crate::toasts::Toasts;
use crate::tools::{HashGen, JenkInd, KeyStatus, SettingsResult, SettingsWindow, game_status_text};
use crate::viewers::{AppAction, LoadingTab, OpenCtx, ViewCtx, Viewer, build_viewer, spinner};
use crate::world::WorldView;

/// Content of a dock tab.
pub enum TabKind {
    /// The explorer (single instance, state in the app).
    Explorer,
    /// The world view (single instance, state in the app).
    World,
    /// The object browser (single instance, state in the app).
    Objects,
    /// A file viewer.
    Viewer(Box<dyn Viewer>),
    /// A viewer being built.
    Loading(LoadingTab),
    /// Building the viewer failed.
    Failed {
        /// Title.
        title: String,
        /// Error.
        error: String,
    },
}

/// A dock tab.
pub struct Tab {
    id: u64,
    /// Identity for "already open" checks (mode + path).
    key: Option<String>,
    kind: TabKind,
}

struct TabHost<'a> {
    explorer: &'a mut Explorer,
    world: &'a mut WorldView,
    objects: &'a mut crate::objects::ObjectBrowser,
    renderer: Option<&'a mut Renderer>,
    game: &'a Game,
    toasts: &'a mut Toasts,
    actions: &'a mut Vec<AppAction>,
    settings: &'a mut Settings,
    game_status: String,
}

impl TabViewer for TabHost<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::unique(("cw_tab", tab.id))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        match &tab.kind {
            TabKind::Explorer => "📂 Explorer".into(),
            TabKind::World => "🌍 World".into(),
            TabKind::Objects => "📦 Objects".into(),
            TabKind::Viewer(v) => v.title().into(),
            TabKind::Loading(l) => format!("⏳ {}", l.title).into(),
            TabKind::Failed { title, .. } => format!("⚠ {title}").into(),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        match &mut tab.kind {
            TabKind::Explorer => {
                self.explorer
                    .ui(ui, self.actions, self.toasts, &self.game_status);
            }
            TabKind::World => {
                self.world.ui(
                    ui,
                    self.renderer.as_deref_mut(),
                    self.game.manager.clone(),
                    self.game.generation,
                    self.settings,
                    self.toasts,
                );
            }
            TabKind::Objects => {
                // the browser uses the world's game file cache (loaded here if the World tab
                // has not loaded it yet)
                let cache = self.world.shared_cache(
                    ui.ctx(),
                    self.game.manager.clone(),
                    self.game.generation,
                    self.settings,
                );
                let status = self.world.load_status();
                self.objects.ui(
                    ui,
                    self.renderer.as_deref_mut(),
                    cache,
                    &status,
                    self.game.manager.clone(),
                    self.settings,
                    self.actions,
                    self.toasts,
                );
            }
            TabKind::Viewer(v) => {
                let mut cx = ViewCtx {
                    renderer: self.renderer.as_deref_mut(),
                    toasts: self.toasts,
                    actions: self.actions,
                    edit_mode: self.explorer.edit_mode(),
                };
                v.ui(ui, &mut cx);
            }
            TabKind::Loading(l) => spinner(ui, &format!("Loading {}...", l.title)),
            TabKind::Failed { title, error } => {
                ui.vertical_centered(|ui| {
                    ui.add_space(30.0);
                    ui.heading(format!("Could not open {title}"));
                    ui.colored_label(egui::Color32::LIGHT_RED, error.as_str());
                });
            }
        }
    }

    fn is_closeable(&self, tab: &Tab) -> bool {
        !matches!(tab.kind, TabKind::Explorer)
    }

    fn on_close(&mut self, tab: &mut Tab) -> egui_dock::tab_viewer::OnCloseResponse {
        match &mut tab.kind {
            TabKind::Viewer(v) => v.on_close(self.renderer.as_deref_mut()),
            TabKind::Objects => self.objects.close(self.renderer.as_deref_mut()),
            _ => {}
        }
        egui_dock::tab_viewer::OnCloseResponse::Close
    }

    fn scroll_bars(&self, _tab: &Tab) -> [bool; 2] {
        [false, false]
    }
}

/// System fonts with the symbols / emoji used for icons (the default egui fonts only carry a
/// small icon set). The first one found is added as the lowest priority fallback.
const SYMBOL_FONTS: &[&str] = &[
    "C:\\Windows\\Fonts\\seguisym.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/System/Library/Fonts/Apple Symbols.ttf",
];

fn add_symbol_font(ctx: &egui::Context) {
    for path in SYMBOL_FONTS {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        let families = [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
            .into_iter()
            .map(|family| egui::epaint::text::InsertFontFamily {
                family,
                priority: egui::epaint::text::FontPriority::Lowest,
            })
            .collect();
        ctx.add_font(egui::epaint::text::FontInsert::new(
            "system-symbols",
            egui::FontData::from_owned(data),
            families,
        ));
        log::info!("symbol font: {path}");
        return;
    }
    log::warn!("no system symbol font found; some icons may not render");
}

/// Turn finished loading tabs into viewers (also for tabs that are not visible).
fn finish_loading_tabs(dock: &mut DockState<Tab>, toasts: &mut Toasts) {
    for (_, tab) in dock.iter_all_tabs_mut() {
        if let TabKind::Loading(l) = &mut tab.kind
            && let Some(r) = l.pending.poll()
        {
            let title = l.title.clone();
            tab.kind = match r {
                Ok(v) => TabKind::Viewer(v),
                Err(error) => {
                    toasts.error(format!("{title}: {error}"));
                    TabKind::Failed { title, error }
                }
            };
        }
    }
}

/// First-run / invalid folder screen.
#[derive(Default)]
struct Welcome {
    open: bool,
    detected: Vec<(PathBuf, GameFolderInfo)>,
    folder: String,
    gen9: bool,
    pick: Option<Pending<Option<PathBuf>>>,
    detect: Option<Pending<Vec<(PathBuf, GameFolderInfo)>>>,
}

/// The application.
pub struct CodeWalkerApp {
    settings: Settings,
    game: Game,
    renderer: Option<Renderer>,
    dock: DockState<Tab>,
    next_tab: u64,
    explorer: Explorer,
    world: WorldView,
    objects: crate::objects::ObjectBrowser,
    toasts: Toasts,
    hashgen: HashGen,
    jenkind: JenkInd,
    tool_windows: crate::tools::ToolWindows,
    project: crate::project::ProjectWindow,
    keys: KeyStatus,
    settings_win: SettingsWindow,
    welcome: Welcome,
    open_pick: Option<Pending<Vec<PathBuf>>>,
    actions: Vec<AppAction>,
    explorer_generation: u64,
    about: bool,
}

impl CodeWalkerApp {
    /// Create the app (called by eframe once the window and wgpu device exist).
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, files: Vec<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        add_symbol_font(&cc.egui_ctx);
        crate::ui_icons::install(&cc.egui_ctx);
        let renderer = cc.wgpu_render_state.as_ref().map(Renderer::new);
        let mut toasts = Toasts::default();
        match &renderer {
            Some(r) => log::info!(
                "renderer ready: BC textures {}, wireframe {}",
                r.supports_bc(),
                r.supports_polygon_line()
            ),
            None => toasts.error("wgpu is not available: 3D views are disabled"),
        }
        // name tables for hash display (cheap, but keep startup snappy)
        std::thread::spawn(|| {
            let n = cw_meta::register_meta_names();
            cw_resource::shader::register_shader_param_names();
            crate::convert::register_shader_names();
            log::info!("registered {n} meta names");
        });

        let mut app = Self {
            settings,
            game: Game::default(),
            renderer,
            // Explorer and World side by side in the tab row, Explorer active
            dock: DockState::new(vec![
                Tab {
                    id: 0,
                    key: None,
                    kind: TabKind::Explorer,
                },
                Tab {
                    id: 1,
                    key: Some("world".into()),
                    kind: TabKind::World,
                },
            ]),
            next_tab: 2,
            explorer: Explorer::default(),
            world: WorldView::default(),
            objects: Default::default(),
            toasts,
            hashgen: HashGen::default(),
            jenkind: JenkInd::default(),
            tool_windows: Default::default(),
            project: Default::default(),
            keys: KeyStatus::default(),
            settings_win: SettingsWindow::default(),
            welcome: Welcome::default(),
            open_pick: None,
            actions: Vec::new(),
            explorer_generation: u64::MAX,
            about: false,
        };
        app.world.options.lod_mult = app.settings.lod_multiplier.clamp(0.1, 5.0);
        if let Some(p) = app.settings.world_camera {
            app.world.teleport(glam::Vec3::from_array(p));
        }

        // game folder: load it, or show the welcome screen
        let valid = app
            .settings
            .game_folder
            .as_ref()
            .map(|f| validate_game_folder(f));
        match valid {
            Some(Ok(_)) => app.game.start(&cc.egui_ctx, &app.settings),
            Some(Err(e)) => {
                app.toasts.error(format!("game folder: {e}"));
                app.open_welcome(&cc.egui_ctx);
            }
            None => app.open_welcome(&cc.egui_ctx),
        }
        if !files.is_empty() {
            app.actions.push(AppAction::OpenLoose(files));
        }
        app
    }

    fn open_welcome(&mut self, ctx: &egui::Context) {
        self.welcome.open = true;
        self.welcome.folder = self
            .settings
            .game_folder
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.welcome.detect = Some(Pending::spawn(ctx, "detecting", || {
            Ok(detect_game_folders())
        }));
    }

    fn add_tab(&mut self, key: Option<String>, kind: TabKind) {
        if let Some(k) = &key
            && let Some(path) = self.dock.find_tab_from(|t| t.key.as_deref() == Some(k))
        {
            let _ = self.dock.set_active_tab(path);
            return;
        }
        let id = self.next_tab;
        self.next_tab += 1;
        self.dock.push_to_focused_leaf(Tab { id, key, kind });
    }

    fn show_world(&mut self) {
        if let Some(path) = self
            .dock
            .find_tab_from(|t| matches!(t.kind, TabKind::World))
        {
            let _ = self.dock.set_active_tab(path);
        } else {
            self.add_tab(Some("world".into()), TabKind::World);
        }
    }

    fn show_objects(&mut self) {
        if let Some(path) = self
            .dock
            .find_tab_from(|t| matches!(t.kind, TabKind::Objects))
        {
            let _ = self.dock.set_active_tab(path);
        } else {
            self.add_tab(Some("objects".into()), TabKind::Objects);
        }
    }

    /// Open the Peds / Vehicles / Cutscene window (one tab each).
    fn show_game_viewer(&mut self, ctx: &egui::Context, which: &str) {
        let ocx = OpenCtx {
            manager: self.game.manager.clone(),
            supports_bc: self.renderer.as_ref().is_some_and(|r| r.supports_bc()),
        };
        let v: Box<dyn crate::viewers::Viewer> = match which {
            "peds" => Box::new(crate::viewers::peds::PedsViewer::new(ctx, &ocx)),
            "vehicles" => Box::new(crate::viewers::vehicles::VehiclesViewer::new(ctx, &ocx)),
            _ => Box::new(crate::viewers::cutscene::CutsceneViewer::new(ctx, &ocx)),
        };
        self.add_tab(Some(which.to_string()), TabKind::Viewer(v));
    }

    /// Open (or bring up) the Vehicles / Peds window and show `name` in it.
    fn show_game_item(&mut self, ctx: &egui::Context, which: &str, name: &str) {
        let mut found = false;
        for (_, tab) in self.dock.iter_all_tabs_mut() {
            if tab.key.as_deref() == Some(which)
                && let TabKind::Viewer(v) = &mut tab.kind
            {
                v.select(name);
                found = true;
            }
        }
        if found {
            if let Some(path) = self.dock.find_tab_from(|t| t.key.as_deref() == Some(which)) {
                let _ = self.dock.set_active_tab(path);
            }
        } else {
            self.show_game_viewer(ctx, which);
            for (_, tab) in self.dock.iter_all_tabs_mut() {
                if tab.key.as_deref() == Some(which)
                    && let TabKind::Viewer(v) = &mut tab.kind
                {
                    v.select(name);
                }
            }
        }
    }

    fn show_explorer(&mut self) {
        if let Some(path) = self
            .dock
            .find_tab_from(|t| matches!(t.kind, TabKind::Explorer))
        {
            let _ = self.dock.set_active_tab(path);
        } else {
            self.add_tab(None, TabKind::Explorer);
        }
    }

    fn open(&mut self, ctx: &egui::Context, source: FileSource, mode: ViewMode) {
        let key = format!("{mode:?}|{}", source.display_path());
        let title = source.name();
        let ocx = OpenCtx {
            manager: self.game.manager.clone(),
            supports_bc: self.renderer.as_ref().is_some_and(|r| r.supports_bc()),
        };
        let pending = Pending::spawn(ctx, format!("opening {title}"), move || {
            build_viewer(source, mode, ocx)
        });
        self.add_tab(Some(key), TabKind::Loading(LoadingTab { title, pending }));
    }

    fn apply_settings(&mut self, ctx: &egui::Context, s: Settings) {
        let reload = s.game_folder != self.settings.game_folder
            || s.gen9 != self.settings.gen9
            || s.enable_mods != self.settings.enable_mods
            || s.key_cache != self.settings.key_cache
            || s.dlc_level != self.settings.dlc_level
            || self.game.status != GameStatus::Ready;
        self.settings = s;
        if let Err(e) = self.settings.save() {
            self.toasts.error(format!("saving settings: {e}"));
        }
        if reload && !self.game.is_loading() {
            self.world.reset(self.renderer.as_mut());
            self.game.start(ctx, &self.settings);
        }
    }

    fn handle_actions(&mut self, ctx: &egui::Context) {
        for a in std::mem::take(&mut self.actions) {
            match a {
                AppAction::Open(src, mode) => self.open(ctx, src, mode),
                AppAction::OpenLoose(paths) => {
                    for p in paths {
                        if p.is_file() {
                            self.settings.add_recent(&p);
                            self.open(ctx, FileSource::Disk(p), ViewMode::Auto);
                        } else {
                            self.toasts.error(format!("{} is not a file", p.display()));
                        }
                    }
                }
                AppAction::SaveEntry(entry, data) => {
                    self.explorer
                        .save_entry(ctx, &entry, data, &mut self.toasts);
                }
                AppAction::ShowWorldAt(p) => {
                    self.world.teleport(p);
                    self.show_world();
                }
                AppAction::ShowVehicle(name) => self.show_game_item(ctx, "vehicles", &name),
                AppAction::ShowPed(name) => self.show_game_item(ctx, "peds", &name),
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open file(s)...  (Ctrl+O)").clicked() {
                    self.pick_files(&ctx);
                    ui.close();
                }
                ui.menu_button("Recent files", |ui| {
                    if self.settings.recent_files.is_empty() {
                        ui.label("(none)");
                    }
                    for p in self.settings.recent_files.clone() {
                        if ui.button(p.display().to_string()).clicked() {
                            self.actions.push(AppAction::OpenLoose(vec![p]));
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if ui.button("Choose game folder...").clicked() {
                    self.open_welcome(&ctx);
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.settings.game_folder.is_some() && !self.game.is_loading(),
                        egui::Button::new("Reload game"),
                    )
                    .clicked()
                {
                    self.world.reset(self.renderer.as_mut());
                    self.game.start(&ctx, &self.settings);
                    ui.close();
                }
                if ui.button("Settings...").clicked() {
                    self.settings_win.open_with(&self.settings);
                    ui.close();
                }
                ui.separator();
                if ui.button("Exit").clicked() {
                    ui.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button("Explorer").clicked() {
                    self.show_explorer();
                    ui.close();
                }
                if ui.button("World view").clicked() {
                    self.show_world();
                    ui.close();
                }
                if ui.button("Cutscene viewer").clicked() {
                    self.show_game_viewer(&ctx, "cutscene");
                    ui.close();
                }
                if ui
                    .button(format!("Error log ({})", self.toasts.errors.len()))
                    .clicked()
                {
                    self.toasts.show_log = true;
                    ui.close();
                }
            });
            ui.menu_button("Tools", |ui| {
                if ui.button("Project window").clicked() {
                    self.project.open = true;
                    ui.close();
                }
                if ui.button("Hash generator").clicked() {
                    self.hashgen.open = true;
                    ui.close();
                }
                if ui.button("JenkInd...").clicked() {
                    self.jenkind.open = true;
                    ui.close();
                }
                if ui.button("Object browser").clicked() {
                    self.show_objects();
                    ui.close();
                }
                if ui.button("World search").clicked() {
                    self.world.search.open = true;
                    ui.close();
                }
                if ui.button("Selection info").clicked() {
                    self.world.info.open = true;
                    ui.close();
                }
                if ui.button("Performance statistics").clicked() {
                    self.world.stats.open = true;
                    ui.close();
                }
                if ui.button("Peds").clicked() {
                    self.show_game_viewer(&ctx, "peds");
                    ui.close();
                }
                if ui.button("Vehicles").clicked() {
                    self.show_game_viewer(&ctx, "vehicles");
                    ui.close();
                }
                self.tool_windows.menu(ui);
                if ui.button("Keys...").clicked() {
                    self.keys.open = true;
                    ui.close();
                }
                if ui.button("Settings...").clicked() {
                    self.settings_win.open_with(&self.settings);
                    ui.close();
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("About").clicked() {
                    self.about = true;
                    ui.close();
                }
            });
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match &self.game.status {
                    GameStatus::Loading => {
                        ui.label(self.game.status_line.lock().clone());
                        ui.spinner();
                    }
                    GameStatus::Failed(_) => {
                        if ui
                            .button(
                                egui::RichText::new("⚠ game load failed")
                                    .color(egui::Color32::LIGHT_RED),
                            )
                            .clicked()
                        {
                            self.toasts.show_log = true;
                        }
                    }
                    GameStatus::Ready => {
                        ui.label(
                            egui::RichText::new("● game loaded").color(egui::Color32::LIGHT_GREEN),
                        );
                    }
                    GameStatus::Idle => {
                        ui.label("no game loaded");
                    }
                },
            );
        });
    }

    fn pick_files(&mut self, ctx: &egui::Context) {
        if self.open_pick.is_some() {
            return;
        }
        self.open_pick = Some(Pending::spawn_thread(ctx, "picking files", || {
            Ok(rfd::FileDialog::new()
                .add_filter(
                    "GTA V files",
                    &[
                        "ydr", "ydd", "yft", "ybn", "ytd", "ymap", "ytyp", "ymt", "ynd", "ynv",
                        "gxt2", "meta", "xml", "dat", "dds", "png", "pso", "rpf",
                    ],
                )
                .add_filter("All files", &["*"])
                .pick_files()
                .unwrap_or_default())
        }));
    }

    fn welcome_ui(&mut self, ctx: &egui::Context) {
        if let Some(d) = &mut self.welcome.detect
            && let Some(r) = d.poll()
        {
            self.welcome.detect = None;
            self.welcome.detected = r.unwrap_or_default();
            if self.welcome.folder.is_empty()
                && let Some((p, i)) = self.welcome.detected.first()
            {
                self.welcome.folder = p.display().to_string();
                self.welcome.gen9 = i.gen9;
            }
        }
        if let Some(p) = &mut self.welcome.pick
            && let Some(r) = p.poll()
        {
            self.welcome.pick = None;
            if let Ok(Some(p)) = r {
                self.welcome.folder = p.display().to_string();
                if let Ok(i) = validate_game_folder(&p) {
                    self.welcome.gen9 = i.gen9;
                }
            }
        }
        if !self.welcome.open {
            return;
        }
        let mut apply: Option<Settings> = None;
        let mut close = false;
        let screen = ctx.content_rect();
        egui::Modal::new(egui::Id::unique("welcome")).show(ctx, |ui| {
            ui.set_width((screen.width() - 60.0).clamp(240.0, 560.0));
            egui::ScrollArea::both()
                .id_salt("welcome_scroll")
                .max_height((screen.height() - 80.0).max(160.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.heading("Welcome to CodeWalker RS");
                    ui.label("Choose your GTA V installation folder (legacy or Enhanced edition).");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.welcome.folder)
                                .desired_width(400.0),
                        );
                        if ui
                            .add_enabled(
                                self.welcome.pick.is_none(),
                                egui::Button::new("Browse..."),
                            )
                            .clicked()
                        {
                            self.welcome.pick =
                                Some(Pending::spawn_thread(ctx, "picking folder", || {
                                    Ok(rfd::FileDialog::new().pick_folder())
                                }));
                        }
                    });
                    if self.welcome.detect.is_some() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Looking for installations...");
                        });
                    } else if !self.welcome.detected.is_empty() {
                        ui.label("Detected installations:");
                        for (p, i) in self.welcome.detected.clone() {
                            if ui
                                .selectable_label(
                                    self.welcome.folder == p.display().to_string(),
                                    format!(
                                        "{}{}",
                                        p.display(),
                                        if i.gen9 { "  (Enhanced)" } else { "" }
                                    ),
                                )
                                .clicked()
                            {
                                self.welcome.folder = p.display().to_string();
                                self.welcome.gen9 = i.gen9;
                            }
                        }
                    } else {
                        ui.label(
                            "No installation found in the usual Steam / Epic / Rockstar locations.",
                        );
                    }
                    let path = PathBuf::from(self.welcome.folder.trim());
                    let check = (!self.welcome.folder.trim().is_empty())
                        .then(|| validate_game_folder(&path));
                    match &check {
                        Some(Ok(i)) => {
                            ui.colored_label(
                                egui::Color32::LIGHT_GREEN,
                                format!(
                                    "Looks good: {} archives{}",
                                    i.root_rpfs,
                                    if i.gen9 { ", Enhanced edition" } else { "" }
                                ),
                            );
                        }
                        Some(Err(e)) => {
                            ui.colored_label(egui::Color32::LIGHT_RED, e);
                        }
                        None => {}
                    }
                    ui.checkbox(&mut self.welcome.gen9, "GTA V Enhanced (GTA5_Enhanced.exe)");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                matches!(check, Some(Ok(_))),
                                egui::Button::new("Use this folder"),
                            )
                            .clicked()
                        {
                            let mut s = self.settings.clone();
                            s.game_folder = Some(path.clone());
                            s.gen9 = self.welcome.gen9;
                            apply = Some(s);
                            close = true;
                        }
                        if ui
                            .button("Continue without game")
                            .on_hover_text(
                                "Loose files can still be opened (File → Open, or drag and drop)",
                            )
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
        });
        if close {
            self.welcome.open = false;
        }
        if let Some(s) = apply {
            self.apply_settings(ctx, s);
        }
    }
}

impl eframe::App for CodeWalkerApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // whole previous frame (all UI and egui painting) for the performance statistics
        self.world.prof.app_cpu_ms = frame.info().cpu_usage.map(|s| s * 1000.0);

        // background results
        if let Some(r) = self.game.poll() {
            match r {
                Ok(()) => {
                    let m = self.game.manager.as_ref().map(Arc::clone);
                    if let Some(m) = &m {
                        self.toasts.info(format!(
                            "game loaded: {} archives, {} entries",
                            m.all_rpfs.len(),
                            m.entry_count()
                        ));
                    }
                }
                Err(e) => self.toasts.error(format!("loading the game failed: {e}")),
            }
        }
        if self.game.is_loading() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if self.explorer_generation != self.game.generation {
            self.explorer_generation = self.game.generation;
            self.explorer
                .set_manager(self.game.manager.clone(), self.game.generation);
        }
        if let Some(p) = &mut self.open_pick
            && let Some(r) = p.poll()
        {
            self.open_pick = None;
            match r {
                Ok(files) if !files.is_empty() => self.actions.push(AppAction::OpenLoose(files)),
                Ok(_) => {}
                Err(e) => self.toasts.error(e),
            }
        }

        // drag and drop + shortcuts
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        let shift = ctx.input(|i| i.modifiers.shift);
        let dropped = if self.explorer.accept_drop(&dropped, shift) {
            Vec::new()
        } else {
            dropped
        };
        if !dropped.is_empty() {
            self.actions.push(AppAction::OpenLoose(dropped));
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
            self.pick_files(&ctx);
        }

        egui::Panel::top("menu").show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("app_menu_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| self.menu_bar(ui));
        });

        finish_loading_tabs(&mut self.dock, &mut self.toasts);
        let game_status = game_status_text(&self.game, &self.settings);
        self.world.panel.project = self.project.toolbar_state();
        {
            // the toolbar's Undo / Redo are the world view's own steps (`WorldForm.UndoSteps`),
            // so widget moves can be undone with or without a project
            let st = self.world.selection_state();
            let (undo, redo) = (st.undo_labels(), st.redo_labels());
            let ps = &mut self.world.panel.project;
            ps.undo = undo;
            ps.redo = redo.first().cloned();
            ps.redo_list = redo;
        }
        let mut host = TabHost {
            explorer: &mut self.explorer,
            world: &mut self.world,
            objects: &mut self.objects,
            renderer: self.renderer.as_mut(),
            game: &self.game,
            toasts: &mut self.toasts,
            actions: &mut self.actions,
            settings: &mut self.settings,
            game_status,
        };
        egui::CentralPanel::no_frame().show(ui, |ui| {
            DockArea::new(&mut self.dock)
                .style(Style::from_egui(ui.style().as_ref()))
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut host);
        });

        // windows
        self.hashgen.show(&ctx);
        self.jenkind.show(&ctx);
        self.tool_windows.show(&ctx, &self.game);
        // world toolbar / tools panel requests
        for c in std::mem::take(&mut self.world.panel.commands) {
            use crate::world::toolbar::ToolbarCommand as C;
            match c {
                C::Undo => {
                    self.world.selection_state().undo_redo(false);
                }
                C::Redo => {
                    self.world.selection_state().undo_redo(true);
                }
                C::UndoTo(n) => {
                    for _ in 0..=n {
                        self.world.selection_state().undo_redo(false);
                    }
                }
                c => self.project.toolbar_command(&ctx, c),
            }
        }
        if std::mem::take(&mut self.world.panel.reload_game) && !self.game.is_loading() {
            let s = self.settings.clone();
            self.world.reset(self.renderer.as_mut());
            self.game.start(&ctx, &s);
        }
        if std::mem::take(&mut self.world.panel.open_settings) {
            self.settings_win.open_with(&self.settings);
        }
        self.project.show(&ctx, &mut self.world, &mut self.toasts);
        self.keys
            .show(&ctx, &self.game, &self.settings, &mut self.toasts);
        if let SettingsResult::Apply(s) = self.settings_win.show(&ctx, self.world.dlc_names()) {
            self.apply_settings(&ctx, s);
        }
        self.welcome_ui(&ctx);
        if self.about {
            egui::Window::new("About CodeWalker RS")
                .open(&mut self.about)
                .collapsible(false)
                .resizable(true)
                .default_width(420.0)
                .min_size([200.0, 100.0])
                .constrain(true)
                .show(&ctx, |ui| {
                    ui.label("CodeWalker RS: a Rust port of CodeWalker by dexyfex (MIT).");
                    ui.label("RPF explorer, file viewers, model viewer and world view for GTA V.");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                });
        }
        self.toasts.show(&ctx);

        // file drop hint
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            egui::Area::new(egui::Id::unique("drop_hint"))
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.heading("Drop files to open them");
                    });
                });
        }

        self.handle_actions(&ctx);
    }

    fn on_exit(&mut self) {
        if let Err(e) = self.settings.save() {
            log::error!("saving settings: {e}");
        }
    }
}
