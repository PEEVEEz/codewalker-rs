//! The tools panel of the world view (port of `WorldForm`'s `ToolsPanel`): the tabs View,
//! Markers, Selection and Options (General / Render / Helpers / Lighting) with CodeWalker's
//! controls in CodeWalker's order, and the Error console / Status bar / Save settings /
//! Reload shaders / Quit controls below them.
//!
//! Controls whose feature does not exist in this port yet are drawn disabled with the hover text
//! [`NOT_IMPLEMENTED`]. The persistent values live in [`PanelSettings`] (saved in the settings
//! file); runtime state (current tab, queued toolbar commands) in [`PanelState`].

use cw_render::egui::{self, Ui};
use cw_render::{ProjectionMode, ViewportOutput};
use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::WorldView;
use super::camera::vec3_string;
use super::selection::{SelectedItem, Transform};
use super::toolbar::{COMBO_MODES, ProjectToolbarState, ToolbarCommand};
use crate::settings::Settings;
use crate::toasts::Toasts;

/// Hover text of the controls that are drawn but not wired to anything yet.
pub const NOT_IMPLEMENTED: &str = "not implemented yet";

/// Top level tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    /// View.
    View,
    /// Markers.
    Markers,
    /// Selection.
    Selection,
    /// Options.
    Options,
}

impl Tab {
    const ALL: [(Tab, &'static str); 4] = [
        (Tab::View, "View"),
        (Tab::Markers, "Markers"),
        (Tab::Selection, "Selection"),
        (Tab::Options, "Options"),
    ];
}

/// Sub tabs of the View tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewTab {
    /// World.
    World,
    /// Ymaps.
    Ymaps,
    /// Model.
    Model,
}

/// Sub tabs of the Options tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionsTab {
    /// General.
    General,
    /// Render.
    Render,
    /// Helpers.
    Helpers,
    /// Lighting.
    Lighting,
}

/// `ViewModeComboBox`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// World view.
    World,
    /// Ymap view.
    Ymap,
    /// Model view.
    Model,
}

const MAX_LODS: [&str; 7] = ["ORPHANHD", "HD", "LOD", "SLOD1", "SLOD2", "SLOD3", "SLOD4"];
const RENDER_MODES: [&str; 9] = [
    "Default",
    "Single texture",
    "Vertex normals",
    "Vertex tangents",
    "Vertex colour 1",
    "Vertex colour 2",
    "Texture coord 1",
    "Texture coord 2",
    "Texture coord 3",
];
/// The texture coordinate sets of the "Tex coords" combo.
const TEX_COORDS: [&str; 3] = ["Texture coord 1", "Texture coord 2", "Texture coord 3"];

/// The renderer render mode of a render mode combo index (`None` = vertex normals, which is a
/// shading mode of the renderer).
pub fn render_mode_of(index: usize) -> Option<cw_render::RenderMode> {
    use cw_render::RenderMode as M;
    Some(match index {
        1 => M::SingleTexture,
        3 => M::VertexTangents,
        4 => M::VertexColour(1),
        5 => M::VertexColour(2),
        6 => M::TextureCoord(1),
        7 => M::TextureCoord(2),
        8 => M::TextureCoord(3),
        2 => return None,
        _ => M::Default,
    })
}
const BOUNDS_STYLES: [&str; 3] = ["None", "Boxes", "Spheres"];
/// `YmapsTextBox.Text` of CodeWalker's designer (one ymap name per line).
const DEFAULT_YMAPS: &str = "dt1_lod\nhw1_lod\ncs1_lod\ncs1_lod2\ncs1_lod3\ncs2_lod\ncs2_lod2\ncs3_lod\ncs4_lod\ncs5_lod\ncs6_lod\nch1_lod\nch2_lod\nch2_lod2\nch2_lod3\nch2_lod4\nch3_lod\nss1_lod\nsc1_lod\nsp1_lod\nsm_lod\nid1_lod\nid2_lod\nbh1_lod\nvb_lod\npo1_lod\nap1_lod\nkt1_lod\nufo_lod\nufo_eye\nufo\n";
/// `ModelComboBox.Items` of CodeWalker's designer.
const MODEL_NAMES: [&str; 34] = [
    "dt1_lod_slod3",
    "dt1_tc_dufo_core",
    "dt1_tc_ufocore",
    "ex_office_citymodel_01",
    "id1_30_build3_dtl2",
    "imp_prop_ship_01a",
    "prop_alien_egg_01",
    "prop_fruit_stand_02",
    "prop_fruit_stand_03",
    "dune",
    "dune2",
    "dune2_hi",
    "adder",
    "adder_hi",
    "kuruma2",
    "kuruma2_hi",
    "infernus",
    "infernus_hi",
    "buzzard",
    "buzzard_hi",
    "rhino",
    "rhino_hi",
    "lazer",
    "lazer_hi",
    "duster",
    "duster_hi",
    "marquis",
    "marquis_hi",
    "submersible",
    "submersible_hi",
    "cargobob",
    "cargobob_hi",
    "sanchez",
    "sanchez_hi",
];

/// Persistent values of the tools panel (CodeWalker `Settings.Default` entries).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelSettings {
    /// Max LOD combo index.
    pub max_lod: usize,
    /// Show scripted ymaps.
    pub show_scripted_ymaps: bool,
    /// Enable DLC.
    pub enable_dlc: bool,
    /// Full screen (borderless window).
    pub fullscreen: bool,
    /// Show entities.
    pub show_entities: bool,
    /// Show timed entities.
    pub show_timed_entities: bool,
    /// Show timed entities always.
    pub timed_always: bool,
    /// Collision / nav mesh range (1..=15).
    pub collision_range: u32,
    /// Collision mesh layers 0, 1, 2, Drawable.
    pub collision_layers: [bool; 4],
    /// Render mode combo index.
    pub render_mode: usize,
    /// Anisotropic filtering.
    pub anisotropic: bool,
    /// Tex sampler combo index (`cw_render::TEXTURE_SAMPLERS`), Single texture render mode.
    pub tex_sampler: usize,
    /// Tex coords combo index (0..=2), Single texture render mode.
    pub tex_coords: usize,
    /// Wait for children to load.
    pub wait_for_children: bool,
    /// Show proxies.
    pub show_proxies: bool,
    /// HD textures.
    pub hd_textures: bool,
    /// Marker style index.
    pub marker_style: usize,
    /// Locator style index.
    pub locator_style: usize,
    /// Bounds style index (None / Boxes / Spheres).
    pub bounds_style: usize,
    /// Bounds depth clip.
    pub bounds_depth_clip: bool,
    /// Bounds range (1..=100).
    pub bounds_range: u32,
    /// Snap grid size.
    pub snap_grid_size: f32,
    /// Snap angle (degrees).
    pub snap_angle: f32,
    /// Path bounds.
    pub path_bounds: bool,
    /// Show skeletons.
    pub show_skeletons: bool,
    /// Paths depth clip.
    pub paths_depth_clip: bool,
    /// HD lights.
    pub hd_lights: bool,
    /// Control time of day (right-drag).
    pub control_time_of_day: bool,
    /// Time speed track bar value (40..=100).
    pub time_speed: u32,
    /// Status bar visible.
    pub status_bar: bool,
    /// Shadows.
    pub shadows: bool,
    /// HDR rendering.
    pub hdr: bool,
    /// Deferred shading.
    pub deferred: bool,
}

impl Default for PanelSettings {
    fn default() -> Self {
        Self {
            max_lod: 0,
            show_scripted_ymaps: true,
            enable_dlc: true,
            fullscreen: false,
            show_entities: true,
            show_timed_entities: true,
            timed_always: false,
            collision_range: 4,
            collision_layers: [true; 4],
            render_mode: 0,
            anisotropic: true,
            tex_sampler: 0,
            tex_coords: 0,
            wait_for_children: true,
            show_proxies: false,
            hd_textures: true,
            marker_style: 1,
            locator_style: 2,
            bounds_style: 0,
            bounds_depth_clip: true,
            bounds_range: 100,
            snap_grid_size: 10.0,
            snap_angle: 5.0,
            path_bounds: true,
            show_skeletons: false,
            paths_depth_clip: true,
            hd_lights: true,
            control_time_of_day: true,
            time_speed: 50,
            status_bar: true,
            shadows: true,
            hdr: true,
            deferred: true,
        }
    }
}

/// Runtime state of the tools panel.
pub struct PanelState {
    /// Persistent values.
    pub opts: PanelSettings,
    /// The panel is shown (Ctrl+U / the ">>" button hide it).
    pub visible: bool,
    /// Current tab.
    pub tab: Tab,
    /// Current View sub tab.
    pub view_tab: ViewTab,
    /// Current Options sub tab.
    pub options_tab: OptionsTab,
    /// Current Selection sub tab (0 Entity, 1 Archetype, 2 Drawable).
    pub sel_tab: usize,
    /// View mode combo.
    pub view_mode: ViewMode,
    /// Toolbar commands for the project window (drained by the app).
    pub commands: Vec<ToolbarCommand>,
    /// State of the project window for the toolbar (set by the app every frame).
    pub project: ProjectToolbarState,
    /// The game folder has to be reloaded (mods enabled / disabled); the app handles it.
    pub reload_game: bool,
    /// Open the settings window ("Advanced...").
    pub open_settings: bool,
    /// "Reload shaders" was pressed (handled with the renderer, see `panel_apply_renderer`).
    pub reload_shaders: bool,
    /// Rebuild the world (DLC level changed).
    pub(super) restart_world: bool,
    pub(super) loaded: bool,
    dlc_choice: String,
    cloud_param: usize,
    view_name: String,
    ymap_children: bool,
    dynamic_lod: bool,
    ymaps_text: String,
    model_name: String,
    confirm_reset: bool,
    last_fullscreen: bool,
    ymap_time_filter: bool,
    ymap_weather_filter: bool,
    detail_track: u32,
    last_view_mode: ViewMode,
    saved_world_pos: Option<Vec3>,
    pub(super) model_framed: Option<u32>,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            opts: PanelSettings::default(),
            visible: false,
            tab: Tab::View,
            view_tab: ViewTab::World,
            options_tab: OptionsTab::General,
            sel_tab: 0,
            view_mode: ViewMode::World,
            commands: Vec::new(),
            project: ProjectToolbarState::default(),
            reload_game: false,
            open_settings: false,
            reload_shaders: false,
            restart_world: false,
            loaded: false,
            dlc_choice: String::new(),
            cloud_param: 0,
            view_name: String::new(),
            ymap_children: false,
            dynamic_lod: true,
            ymaps_text: DEFAULT_YMAPS.into(),
            model_name: "dt1_tc_dufo_core".into(),
            last_fullscreen: false,
            confirm_reset: false,
            ymap_time_filter: true,
            ymap_weather_filter: true,
            detail_track: 5,
            last_view_mode: ViewMode::World,
            saved_world_pos: None,
            model_framed: None,
        }
    }
}

// ------------------------------------------------------------------------------ helpers

/// `Renderer.renderworldMaxLOD` for the "Max LOD" combo index (ORPHANHD = no limit).
pub fn max_lod_level(idx: usize) -> Option<cw_world::LodLevel> {
    use cw_world::LodLevel as L;
    match idx {
        1 => Some(L::Hd),
        2 => Some(L::Lod),
        3 => Some(L::Slod1),
        4 => Some(L::Slod2),
        5 => Some(L::Slod3),
        6 => Some(L::Slod4),
        _ => None,
    }
}

/// C# `ToString("0.0#")`.
fn fmt_0_0_hash(v: f32) -> String {
    let s = format!("{v:.2}");
    if s.ends_with('0') {
        s[..s.len() - 1].to_string()
    } else {
        s
    }
}

/// C# `ToString("0.###")`.
fn fmt_0_hashes(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() { "0".into() } else { s.into() }
}

/// `Renderer.lodthreshold` for the Ymaps tab's detail track bar (`50 / (0.1 + value)`).
pub fn lod_threshold(track: u32) -> f32 {
    50.0 / (0.1 + track as f32)
}

/// Name hashes of the lines of the "Ymaps to load" box (`JenkHash.GenHash` of each non empty line).
pub fn ymap_list_hashes(text: &str) -> Vec<u32> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(cw_core::joaat_lower)
        .collect()
}

/// Hash of the model view's name: a number is taken as the hash itself (`uint.TryParse`), else
/// the name is hashed.
pub fn model_hash(name: &str) -> u32 {
    // file names are accepted too ("adder.yft", "prop_x.ydr")
    let n = super::model_view::strip_model_name(name);
    n.parse::<u32>().unwrap_or_else(|_| cw_core::joaat_lower(n))
}

/// "HH:MM" of a minute of the day (`UpdateTimeOfDayLabel`).
pub fn time_label(minutes: i32) -> String {
    let h = (minutes / 60) % 24;
    format!("{:02}:{:02}", h, minutes % 60)
}

/// Time speed in game minutes per real second for the track bar value
/// (`128 * (v / 100)^8`).
pub fn time_speed_min_per_sec(track: u32) -> f32 {
    let tv = track as f32 * 0.01;
    128.0 * tv.powi(8)
}

fn ni(r: egui::Response) {
    r.on_disabled_hover_text(NOT_IMPLEMENTED);
}

#[allow(dead_code)]
fn ni_check(ui: &mut Ui, mut v: bool, label: &str) {
    ni(ui.add_enabled(false, egui::Checkbox::new(&mut v, label)));
}

#[allow(dead_code)]
fn ni_combo(ui: &mut Ui, id: &str, text: &str) {
    let r = ui
        .add_enabled_ui(false, |ui| {
            egui::ComboBox::from_id_salt(id)
                .selected_text(text)
                .width(130.0)
                .show_ui(ui, |_| {})
                .response
        })
        .inner;
    ni(r);
}

fn combo_str(ui: &mut Ui, id: &str, current: &str, items: &[&str]) -> Option<usize> {
    let mut pick = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(current)
        .width(130.0)
        .show_ui(ui, |ui| {
            for (i, n) in items.iter().enumerate() {
                if ui.selectable_label(*n == current, *n).clicked() {
                    pick = Some(i);
                }
            }
        });
    pick
}

fn tab_strip<T: Copy + PartialEq>(ui: &mut Ui, cur: &mut T, items: &[(T, &str)]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (t, name) in items {
            if ui.selectable_label(*cur == *t, *name).clicked() {
                *cur = *t;
            }
        }
    });
    ui.separator();
}

fn drag3(ui: &mut Ui, label: &str, v: &mut Vec3, speed: f64) -> (bool, bool) {
    let (mut changed, mut dragging) = (false, false);
    ui.horizontal(|ui| {
        ui.label(label);
        for c in [&mut v.x, &mut v.y, &mut v.z] {
            let r = ui.add(egui::DragValue::new(c).speed(speed).max_decimals(4));
            changed |= r.changed();
            dragging |= r.dragged();
        }
    });
    (changed, dragging)
}

fn property_grid(ui: &mut Ui, id: &str, rows: &[(String, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(k);
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            }
        });
}

// ------------------------------------------------------------------------------ the panel

impl WorldView {
    /// Settings that act on other modules every frame (called before the scene is built).
    pub(super) fn panel_apply(&mut self, ctx: &egui::Context, settings: &Settings) {
        if !self.panel.loaded {
            self.panel.loaded = true;
            self.panel.opts = settings.world_panel.clone();
            self.panel.dlc_choice = settings.dlc_level.clone();
            self.panel.last_fullscreen = false;
            let e = &mut self.env.options;
            let o = &self.panel.opts;
            (e.shadows, e.hdr, e.deferred) = (o.shadows, o.hdr, o.deferred);
        }
        {
            let e = &self.env.options;
            let o = &mut self.panel.opts;
            (o.shadows, o.hdr, o.deferred) = (e.shadows, e.hdr, e.deferred);
        }
        let o = &self.panel.opts;
        // collision range, bounds style, render mode, HD textures, time speed
        self.overlays.opts.collision_radius = o.collision_range as f32 * 20.0;
        self.overlays.opts.entity_bounds = o.bounds_style == 1;
        self.overlays.opts.entity_spheres = o.bounds_style == 2;
        self.overlays.opts.bounds_range = o.bounds_range as f32;
        self.overlays.opts.path_bounds = o.path_bounds;
        self.overlays.opts.collision_drawable = o.collision_layers[3];
        let l = o.collision_layers;
        self.overlays.set_collision_layers([l[0], l[1], l[2]]);
        self.input.markers.marker_style = o.marker_style;
        self.input.markers.locator_style = o.locator_style;
        self.sel.snap.grid_size = o.snap_grid_size;
        let vo = &mut self.viewport.options;
        // vertex normals are a shading mode, the other modes have their own render pipelines
        vo.render_mode = render_mode_of(o.render_mode).unwrap_or_default();
        vo.texture_sampler = o.tex_sampler.min(cw_render::TEXTURE_SAMPLERS.len() - 1);
        vo.texture_coord = o.tex_coords.min(2) as u32 + 1;
        vo.shading = if o.render_mode == 2 {
            cw_render::Shading::Normals
        } else {
            cw_render::Shading::Lit
        };
        vo.textured = true;
        vo.vertex_colours = true;
        self.view_mode_changed();
        let o = &self.panel.opts;
        if super::materials::hd_textures() != o.hd_textures {
            super::materials::set_hd_textures(o.hd_textures);
        }
        self.env.options.time_speed = time_speed_min_per_sec(o.time_speed) / 60.0;
        if o.fullscreen != self.panel.last_fullscreen {
            self.panel.last_fullscreen = o.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(o.fullscreen));
        }
    }

    /// The panel settings that need the renderer (anisotropic filtering, Reload shaders).
    pub(super) fn panel_apply_renderer(
        &mut self,
        renderer: &mut cw_render::Renderer,
        toasts: &mut Toasts,
    ) {
        renderer.set_anisotropic(self.panel.opts.anisotropic);
        if std::mem::take(&mut self.panel.reload_shaders) {
            let report = renderer.reload_shaders();
            if report.error.is_some() {
                toasts.error(report.summary());
            } else {
                toasts.info(report.summary());
            }
        }
    }

    /// The ymap / model view the panel asks the world to show (`None` = world view).
    pub(super) fn view_override(&self) -> Option<cw_world::ViewOverride> {
        let p = &self.panel;
        match p.view_mode {
            ViewMode::World => None,
            ViewMode::Ymap => Some(cw_world::ViewOverride::Ymaps(cw_world::YmapViewSpec {
                names: ymap_list_hashes(&p.ymaps_text),
                dynamic_lod: p.dynamic_lod,
                show_children: p.ymap_children,
                lod_threshold: lod_threshold(p.detail_track),
            })),
            ViewMode::Model => Some(cw_world::ViewOverride::Model(model_hash(&p.model_name))),
        }
    }

    /// `(time filter, weather hash)` for the visibility options: the hour mask applies when
    /// "Filter ymaps by time of day" is on, the weather list (hash of the current weather) when
    /// "Filter ymaps by weather" is on (0 = off).
    pub(super) fn ymap_filters(&self, weather: &str) -> (bool, u32) {
        let w = if self.panel.ymap_weather_filter {
            cw_core::joaat_lower(weather)
        } else {
            0
        };
        (self.panel.ymap_time_filter, w)
    }

    /// Moves the camera when the view mode changes (`ViewModeComboBox_SelectedIndexChanged`):
    /// model view saves the world position and shows the model at the origin, the other modes
    /// bring the saved position back.
    fn view_mode_changed(&mut self) {
        let p = &mut self.panel;
        if p.view_mode == p.last_view_mode {
            return;
        }
        let prev_model = p.last_view_mode == ViewMode::Model;
        p.last_view_mode = p.view_mode;
        if p.view_mode == ViewMode::Model {
            p.saved_world_pos = Some(self.viewport.camera.eye());
            p.model_framed = None;
        } else if prev_model && let Some(pos) = p.saved_world_pos.take() {
            self.viewport.camera.go_to(pos);
        }
    }

    /// Right-drag in the view: light direction or time of day (`WorldForm_MouseMove`).
    pub(super) fn panel_right_drag(&mut self, ctx: &egui::Context, out: &ViewportOutput) {
        if !out.right_down {
            return;
        }
        let d = ctx.input(|i| i.pointer.delta());
        if d == egui::Vec2::ZERO {
            return;
        }
        if self.env.options.control_light_dir {
            let o = &mut self.env.options;
            o.light_dir_x = (o.light_dir_x + d.x * 0.25 + 180.0).rem_euclid(360.0) - 180.0;
            o.light_dir_y = (o.light_dir_y - d.y * 0.25).clamp(-90.0, 90.0);
        } else if self.panel.opts.control_time_of_day {
            self.options.hour = (self.options.hour + (d.x - d.y) / 30.0).rem_euclid(24.0);
        }
    }

    /// The small button that brings the panel back (`ToolsPanelShowButton`).
    pub(super) fn panel_show_button(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        egui::Area::new(egui::Id::unique("cw_tools_show_button"))
            .fixed_pos(egui::pos2(rect.max.x - 34.0, rect.min.y + 6.0))
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                if ui
                    .button("<<")
                    .on_hover_text("Show the tools panel (Ctrl+U)")
                    .clicked()
                {
                    self.panel.visible = true;
                }
            });
    }

    /// Draw the tools panel.
    pub(super) fn tool_panel(
        &mut self,
        ui: &mut Ui,
        renderer: Option<&cw_render::Renderer>,
        settings: &mut Settings,
        toasts: &mut Toasts,
    ) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (t, name) in Tab::ALL {
                if ui.selectable_label(self.panel.tab == t, name).clicked() {
                    self.panel.tab = t;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button(">>")
                    .on_hover_text("Hide the tools panel (Ctrl+U)")
                    .clicked()
                {
                    self.panel.visible = false;
                }
            });
        });
        ui.separator();

        egui::Panel::bottom("cw_tools_bottom")
            .show_separator_line(true)
            .show(ui, |ui| self.bottom_controls(ui, toasts));

        // Both directions: rows wider than the panel scroll sideways. Content still lays out
        // at the panel width (stretching widgets and wrapping text), only fixed-width rows
        // that do not fit overflow into the horizontal scrollbar.
        let w = (ui.available_width() - ui.spacing().scroll.allocated_width()).max(120.0);
        egui::ScrollArea::both()
            .id_salt("cw_tool_panel_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(w);
                ui.set_max_width(w);
                match self.panel.tab {
                    Tab::View => self.view_tab(ui, settings, toasts),
                    Tab::Markers => self.markers_tab(ui, settings),
                    Tab::Selection => self.selection_tab(ui),
                    Tab::Options => self.options_tab(ui, renderer, settings, toasts),
                }
            });
    }

    // ------------------------------------------------------------------ below the tabs

    fn bottom_controls(&mut self, ui: &mut Ui, toasts: &mut Toasts) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.panel.opts.status_bar, "Status bar");
            ui.checkbox(&mut toasts.show_log, "Error console");
        });
        let kb = super::keybindings::key_to_winforms(
            self.input
                .bindings()
                .get(super::keybindings::Binding::ToggleToolbar),
        );
        ui.checkbox(&mut self.input.show_toolbar, format!("Show Toolbar ({kb})"));
        ui.horizontal(|ui| {
            if ui
                .button("Reload shaders")
                .on_hover_text("Rebuild the pipelines from the WGSL files")
                .clicked()
            {
                self.panel.reload_shaders = true;
            }
            if ui.button("Quit").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }

    // ------------------------------------------------------------------ View

    fn view_tab(&mut self, ui: &mut Ui, settings: &mut Settings, toasts: &mut Toasts) {
        ui.horizontal(|ui| {
            ui.label("Mode:");
            let cur = match self.panel.view_mode {
                ViewMode::World => "World view",
                ViewMode::Ymap => "Ymap view",
                ViewMode::Model => "Model view",
            };
            egui::ComboBox::from_id_salt("cw_view_mode")
                .selected_text(cur)
                .width(110.0)
                .show_ui(ui, |ui| {
                    for (m, n, t) in [
                        (ViewMode::World, "World view", ViewTab::World),
                        (ViewMode::Ymap, "Ymap view", ViewTab::Ymaps),
                        (ViewMode::Model, "Model view", ViewTab::Model),
                    ] {
                        if ui.selectable_label(self.panel.view_mode == m, n).clicked() {
                            self.panel.view_mode = m;
                            self.panel.view_tab = t;
                        }
                    }
                });
        });
        tab_strip(
            ui,
            &mut self.panel.view_tab,
            &[
                (ViewTab::World, "World"),
                (ViewTab::Ymaps, "Ymaps"),
                (ViewTab::Model, "Model"),
            ],
        );
        match self.panel.view_tab {
            ViewTab::World => self.view_world(ui, settings, toasts),
            ViewTab::Ymaps => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.panel.dynamic_lod, "Dynamic LOD");
                    ui.add_enabled(
                        !self.panel.dynamic_lod,
                        egui::Checkbox::new(&mut self.panel.ymap_children, "Show children"),
                    );
                });
                // `DetailTrackBar`: 0..=20, `lodthreshold = 50 / (0.1 + value)`
                ui.spacing_mut().slider_width = ui.available_width().min(190.0);
                ui.add(egui::Slider::new(&mut self.panel.detail_track, 0..=20).show_value(false));
                ui.label("Ymaps to load:");
                egui::ScrollArea::both()
                    .id_salt("cw_ymaps_text")
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.panel.ymaps_text)
                                .desired_rows(14)
                                .desired_width(f32::INFINITY),
                        );
                    });
            }
            ViewTab::Model => {
                ui.horizontal(|ui| {
                    ui.label("Model:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.panel.model_name).desired_width(130.0),
                    );
                    ui.menu_button("v", |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("tool_panel_scroll_1")
                            .max_height(300.0)
                            .show(ui, |ui| {
                                for n in MODEL_NAMES {
                                    if ui.selectable_label(self.panel.model_name == n, n).clicked()
                                    {
                                        self.panel.model_name = n.to_string();
                                        ui.close();
                                    }
                                }
                            });
                    });
                });
            }
        }
    }

    fn view_world(&mut self, ui: &mut Ui, settings: &mut Settings, toasts: &mut Toasts) {
        ui.horizontal(|ui| {
            ui.label("Max LOD:");
            let cur = MAX_LODS[self.panel.opts.max_lod.min(6)];
            if let Some(i) = combo_str(ui, "cw_max_lod", cur, &MAX_LODS) {
                self.panel.opts.max_lod = i;
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Detail distance:");
            ui.label(fmt_0_0_hash(self.options.lod_mult));
        });
        ui.spacing_mut().slider_width = ui.available_width().min(220.0);
        ui.add(
            egui::Slider::new(&mut self.options.lod_mult, 0.0..=5.0)
                .step_by(0.1)
                .show_value(false),
        );
        settings.lod_multiplier = self.options.lod_mult;
        ui.add_space(8.0);
        ui.checkbox(
            &mut self.panel.opts.show_scripted_ymaps,
            "Show scripted ymaps",
        );
        ui.checkbox(
            &mut self.panel.ymap_time_filter,
            "Filter ymaps by time of day",
        );
        ui.checkbox(
            &mut self.panel.ymap_weather_filter,
            "Filter ymaps by weather",
        );
        ui.add_space(8.0);
        let mut mods = settings.enable_mods;
        if ui.checkbox(&mut mods, "Enable Mods").changed() {
            if self.panel.project.has_project || self.panel.project.window_open {
                toasts.info("Please close the Project Window before changing mods or DLC.");
            } else {
                settings.enable_mods = mods;
                self.panel.reload_game = true;
            }
        }
        let mut dlc = self.panel.opts.enable_dlc;
        let mut dlc_changed = ui.checkbox(&mut dlc, "Enable DLC").changed();
        ui.horizontal(|ui| {
            ui.label("DLC Level:");
            let names = self.dlc_names.clone();
            let cur = if self.panel.dlc_choice.is_empty() {
                names.last().cloned().unwrap_or_default()
            } else {
                self.panel.dlc_choice.clone()
            };
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            if let Some(i) = combo_str(ui, "cw_dlc_level", &cur, &refs) {
                self.panel.dlc_choice = names[i].clone();
                dlc_changed = true;
            }
        });
        if dlc_changed {
            if self.panel.project.has_project || self.panel.project.window_open {
                toasts.info("Please close the Project Window before changing mods or DLC.");
            } else {
                self.panel.opts.enable_dlc = dlc;
                settings.world_panel.enable_dlc = dlc;
                settings.dlc_level = self.panel.dlc_choice.clone();
                self.panel.restart_world = true;
            }
        }
    }

    // ------------------------------------------------------------------ Markers

    fn markers_tab(&mut self, ui: &mut Ui, settings: &mut Settings) {
        let eye = self.viewport.camera.eye();
        let sel = self
            .sel
            .selection()
            .primary()
            .map(|s| (s.sphere.0, s.name.clone()));
        let m = &mut self.input.markers;
        ui.horizontal(|ui| {
            ui.label("Locate: X, Y, Z");
            ui.checkbox(&mut m.show_locator, "Show marker");
        });
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 60.0).max(80.0);
            ui.add(egui::TextEdit::singleline(&mut m.locate).desired_width(w));
            if ui.button("Go to").clicked() {
                self.viewport.camera.go_to(m.locator().pos);
            }
        });
        ui.label("Current camera position:");
        let mut pos = vec3_string(eye);
        ui.add(
            egui::TextEdit::singleline(&mut pos)
                .interactive(true)
                .desired_width(f32::INFINITY),
        );
        ui.add_space(6.0);
        ui.label("Multi-find: X, Y, Z, Name");
        let h = (ui.available_height() - 150.0).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("cw_multifind")
            .max_height(h)
            .show(ui, |ui| {
                let rows = (h / ui.text_style_height(&egui::TextStyle::Monospace)) as usize;
                ui.add(
                    egui::TextEdit::multiline(&mut m.multi_find)
                        .code_editor()
                        .desired_rows(rows.max(4))
                        .desired_width(f32::INFINITY),
                );
            });
        egui::Grid::new("cw_marker_buttons")
            .num_columns(2)
            .show(ui, |ui| {
                if ui.button("Add markers").clicked() {
                    m.add_from_text();
                }
                if ui.button("Clear markers").clicked() {
                    m.clear();
                }
                ui.end_row();
                if ui.button("Add current pos").clicked() {
                    m.add(eye, "Marker", true);
                }
                if ui.button("Default markers").clicked() {
                    m.reset_defaults();
                }
                ui.end_row();
                if ui
                    .add_enabled(sel.is_some(), egui::Button::new("Add selection"))
                    .clicked()
                    && let Some((p, name)) = &sel
                {
                    let i = m.add(*p, name, true);
                    m.selected = Some(super::markers::MarkerRef::Index(i));
                }
                ui.end_row();
            });
        // camera bookmarks (an addition of this port)
        ui.separator();
        egui::CollapsingHeader::new("Saved views")
            .id_salt("cw_saved_views")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.panel.view_name)
                            .hint_text("name")
                            .desired_width(110.0),
                    );
                    if ui.button("Save view").clicked() {
                        let name = if self.panel.view_name.trim().is_empty() {
                            format!("View {}", settings.controls.saved_views.len() + 1)
                        } else {
                            self.panel.view_name.trim().to_string()
                        };
                        settings
                            .controls
                            .saved_views
                            .push(super::markers::save_view(&self.viewport.camera, name));
                        self.panel.view_name.clear();
                    }
                });
                let mut remove = None;
                for (i, v) in settings.controls.saved_views.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.small_button("Restore").clicked() {
                            super::markers::restore_view(&mut self.viewport.camera, v);
                        }
                        if ui.small_button("x").on_hover_text("Delete").clicked() {
                            remove = Some(i);
                        }
                        ui.label(&v.name);
                    });
                }
                if let Some(i) = remove {
                    settings.controls.saved_views.remove(i);
                }
            });
    }

    // ------------------------------------------------------------------ Selection

    fn selection_tab(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.input.mouse_select, "Mouse select (right click)");
        ui.horizontal(|ui| {
            ui.label("Mode:");
            let cur = COMBO_MODES
                .iter()
                .find(|(_, m)| *m == self.sel.mode)
                .map(|(n, _)| *n)
                .unwrap_or_else(|| self.sel.mode.name());
            egui::ComboBox::from_id_salt("cw_sel_mode")
                .selected_text(cur)
                .width(120.0)
                .show_ui(ui, |ui| {
                    for (n, m) in COMBO_MODES {
                        ui.selectable_value(&mut self.sel.mode, m, n);
                    }
                });
        });
        let n = self.sel.selection().items.len();
        let mut name = match n {
            0 => "Nothing selected".to_string(),
            1 => self.sel.selection().items[0].name.clone(),
            n => format!("{} items: {}", n, self.sel.selection().items[0].name),
        };
        ui.add(
            egui::TextEdit::singleline(&mut name)
                .interactive(false)
                .desired_width(f32::INFINITY),
        );
        tab_strip(
            ui,
            &mut self.panel.sel_tab,
            &[(0usize, "Entity"), (1, "Archetype"), (2, "Drawable")],
        );
        let Some(item) = self.sel.selection().primary().cloned() else {
            return;
        };
        if self.panel.sel_tab == 0 {
            transform_editor(ui, &mut self.sel, &item);
        }
        let want = ["Entity", "Archetype", "Drawable"][self.panel.sel_tab];
        let mut shown = false;
        for (i, s) in item.sections.iter().enumerate() {
            let is_named = ["Entity", "Archetype", "Drawable"].contains(&s.title.as_str());
            let belongs = if is_named {
                s.title == want
            } else {
                self.panel.sel_tab == 0
            };
            if !belongs {
                continue;
            }
            if !is_named || item.sections.len() > 3 {
                ui.label(egui::RichText::new(&s.title).strong());
            }
            property_grid(ui, &format!("cw_sel_grid_{i}"), &s.rows);
            shown = true;
        }
        if !shown {
            ui.weak("(nothing to show)");
        }
        if self.panel.sel_tab == 0 && ui.button("Copy details").clicked() {
            let mut text = String::new();
            for s in &item.sections {
                text.push_str(&format!("[{}]\n", s.title));
                for (k, v) in &s.rows {
                    text.push_str(&format!("{k}: {v}\n"));
                }
            }
            ui.ctx().copy_text(text);
        }
    }

    // ------------------------------------------------------------------ Options

    fn options_tab(
        &mut self,
        ui: &mut Ui,
        renderer: Option<&cw_render::Renderer>,
        settings: &mut Settings,
        toasts: &mut Toasts,
    ) {
        tab_strip(
            ui,
            &mut self.panel.options_tab,
            &[
                (OptionsTab::General, "General"),
                (OptionsTab::Render, "Render"),
                (OptionsTab::Helpers, "Helpers"),
                (OptionsTab::Lighting, "Lighting"),
            ],
        );
        match self.panel.options_tab {
            OptionsTab::General => self.options_general(ui, settings, toasts),
            OptionsTab::Render => self.options_render(ui, renderer, settings),
            OptionsTab::Helpers => self.options_helpers(ui),
            OptionsTab::Lighting => self.options_lighting(ui),
        }
    }

    fn options_general(&mut self, ui: &mut Ui, settings: &mut Settings, toasts: &mut Toasts) {
        let o = &mut self.panel.opts;
        ui.checkbox(&mut o.fullscreen, "Full screen (borderless window)");
        ui.checkbox(&mut o.show_entities, "Show entities");
        ui.checkbox(&mut self.fx.toggles.grass, "Show grass");
        ui.checkbox(
            &mut self.overlays.opts.car_generators,
            "Show car generators",
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.show_timed_entities, "Show timed entities");
            ui.checkbox(&mut o.timed_always, "always");
        });
        ui.checkbox(&mut self.options.show_interiors, "Show interiors");
        ui.checkbox(&mut self.fx.toggles.water, "Show water quads");
        ui.add_space(10.0);
        ui.checkbox(&mut self.overlays.opts.collision, "Show collision meshes");
        ui.label("Collision/nav mesh range:");
        let mut range = o.collision_range;
        ui.add(egui::Slider::new(&mut range, 1..=15).show_value(false));
        o.collision_range = range;
        ui.label("Collision mesh layers:");
        ui.horizontal(|ui| {
            for (i, l) in ["0", "1", "2", "Drawable"].iter().enumerate() {
                ui.checkbox(&mut o.collision_layers[i], *l);
            }
        });
        ui.add_space(10.0);
        let c = &mut settings.controls;
        ui.horizontal(|ui| {
            ui.label("Camera mode:");
            let mut mode = ProjectionMode::from_name(&c.camera_mode).unwrap_or_default();
            egui::ComboBox::from_id_salt("cw_camera_mode")
                .selected_text(mode.name())
                .width(110.0)
                .show_ui(ui, |ui| {
                    for m in ProjectionMode::ALL {
                        ui.selectable_value(&mut mode, m, m.name());
                    }
                });
            if mode.name() != c.camera_mode {
                c.camera_mode = mode.name().to_string();
                self.viewport.camera.set_projection(mode);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Field of view:");
            ui.label(fmt_0_0_hash(c.camera_field_of_view));
        });
        ui.add(
            egui::Slider::new(&mut c.camera_field_of_view, 0.1..=2.0)
                .step_by(0.01)
                .show_value(false),
        );
        let map_mode = ProjectionMode::from_name(&c.camera_mode) == Some(ProjectionMode::MapView);
        ui.add_enabled_ui(map_mode, |ui| {
            ui.horizontal(|ui| {
                ui.label("Map view detail:");
                ui.label(fmt_0_0_hash(c.map_view_detail));
            });
            ui.add(
                egui::Slider::new(&mut c.map_view_detail, 0.2..=3.0)
                    .step_by(0.1)
                    .show_value(false),
            );
        });
        ui.add_space(10.0);
        ui.checkbox(&mut c.save_position, "Save position on exit");
        ui.checkbox(&mut c.save_time_of_day, "Save time of day on exit");
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Controls...").clicked() {
                self.input.controls_window.open = true;
            }
            if ui
                .button("Advanced...")
                .on_hover_text("Opens the settings window")
                .clicked()
            {
                self.panel.open_settings = true;
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Reset settings").clicked() {
                self.panel.confirm_reset = true;
            }
            if ui.button("Save settings").clicked() {
                settings.world_panel = self.panel.opts.clone();
                match settings.save() {
                    Ok(()) => toasts.info("settings saved"),
                    Err(e) => toasts.error(format!("saving settings: {e}")),
                }
            }
        });
        if self.panel.confirm_reset {
            let mut answer = None;
            egui::Window::new("Reset settings")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ui.ctx(), |ui| {
                    ui.label(
                        "Are you sure you want to reset all settings to their default values?",
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Yes").clicked() {
                            answer = Some(true);
                        }
                        if ui.button("No").clicked() {
                            answer = Some(false);
                        }
                    });
                });
            if let Some(yes) = answer {
                self.panel.confirm_reset = false;
                if yes {
                    self.panel.opts = PanelSettings::default();
                    settings.controls = super::keybindings::ControlSettings::default();
                    self.viewport
                        .camera
                        .set_projection(ProjectionMode::default());
                    toasts.info("settings reset");
                }
            }
        }
    }

    fn options_render(
        &mut self,
        ui: &mut Ui,
        renderer: Option<&cw_render::Renderer>,
        settings: &mut Settings,
    ) {
        let o = &mut self.panel.opts;
        ui.horizontal(|ui| {
            ui.label("Render mode:");
            let cur = RENDER_MODES[o.render_mode.min(8)];
            egui::ComboBox::from_id_salt("cw_render_mode")
                .selected_text(cur)
                .width(130.0)
                .show_ui(ui, |ui| {
                    for (i, n) in RENDER_MODES.iter().enumerate() {
                        let r = ui.add(egui::Button::selectable(o.render_mode == i, *n));
                        if r.clicked() {
                            o.render_mode = i;
                            ui.close();
                        }
                    }
                });
        });
        // like CodeWalker, the two combos are only enabled by the Single texture mode
        let single = o.render_mode == 1;
        ui.horizontal(|ui| {
            ui.label("Tex sampler:");
            ui.add_enabled_ui(single, |ui| {
                let cur = cw_render::TEXTURE_SAMPLERS[o.tex_sampler.min(21)];
                egui::ComboBox::from_id_salt("cw_tex_sampler")
                    .selected_text(cur)
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for (i, n) in cw_render::TEXTURE_SAMPLERS.iter().enumerate() {
                            let r = ui.selectable_label(o.tex_sampler == i, *n);
                            let r = if cw_render::texture_sampler_supported(i) {
                                r
                            } else {
                                r.on_hover_text(
                                    "the renderer does not keep this texture: shown grey",
                                )
                            };
                            if r.clicked() {
                                o.tex_sampler = i;
                            }
                        }
                    });
            });
        });
        ui.horizontal(|ui| {
            ui.label("Tex coords:");
            ui.add_enabled_ui(single, |ui| {
                if let Some(i) = combo_str(
                    ui,
                    "cw_tex_coords",
                    TEX_COORDS[o.tex_coords.min(2)],
                    &TEX_COORDS,
                ) {
                    o.tex_coords = i;
                }
            });
        });
        ui.add_space(8.0);
        let line = renderer.is_some_and(|r| r.supports_polygon_line());
        ui.add_enabled(
            line,
            egui::Checkbox::new(&mut self.viewport.options.wireframe, "Wireframe"),
        )
        .on_disabled_hover_text("this GPU does not support wireframe rendering");
        ui.checkbox(&mut o.anisotropic, "Anisotropic filtering");
        ui.checkbox(&mut o.wait_for_children, "Wait for children to load");
        ui.add_space(8.0);
        ui.checkbox(&mut o.show_proxies, "Show proxies");
        ui.checkbox(&mut o.hd_textures, "HD textures");
        ui.add_space(20.0);
        let c = &mut settings.controls;
        egui::Grid::new("cw_clip").num_columns(2).show(ui, |ui| {
            ui.label("Near Clip:");
            ui.add(
                egui::DragValue::new(&mut c.near_clip)
                    .speed(0.001)
                    .range(0.001..=10.0)
                    .fixed_decimals(3),
            );
            ui.end_row();
            ui.label("Far Clip:");
            ui.add(
                egui::DragValue::new(&mut c.far_clip)
                    .speed(100.0)
                    .range(100.0..=100_000.0)
                    .fixed_decimals(0),
            );
            ui.end_row();
        });
    }

    fn options_helpers(&mut self, ui: &mut Ui) {
        let o = &mut self.panel.opts;
        egui::Grid::new("cw_styles").num_columns(2).show(ui, |ui| {
            ui.label("Marker style:");
            let names = super::marker_icons::names();
            if let Some(i) = combo_str(ui, "cw_marker_style", names[o.marker_style.min(2)], &names)
            {
                o.marker_style = i;
            }
            ui.end_row();
            ui.label("Locator style:");
            let names = super::marker_icons::names();
            if let Some(i) = combo_str(
                ui,
                "cw_locator_style",
                names[o.locator_style.min(2)],
                &names,
            ) {
                o.locator_style = i;
            }
            ui.end_row();
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Bounds style:");
            if let Some(i) = combo_str(
                ui,
                "cw_bounds_style",
                BOUNDS_STYLES[o.bounds_style.min(2)],
                &BOUNDS_STYLES,
            ) {
                o.bounds_style = i;
            }
        });
        ui.checkbox(&mut o.bounds_depth_clip, "Bounds depth clip");
        ui.label("Bounds range:");
        ui.add(egui::Slider::new(&mut o.bounds_range, 1..=100).show_value(false));
        ui.add_space(8.0);
        ui.checkbox(
            &mut self.overlays.opts.selection_bounds,
            "Show selection bounds",
        );
        ui.add_space(8.0);
        ui.checkbox(&mut self.sel.widget.visible, "Show widget");
        egui::Grid::new("cw_snap").num_columns(2).show(ui, |ui| {
            ui.label("Snap grid size:");
            ui.add(
                egui::DragValue::new(&mut o.snap_grid_size)
                    .range(0.01..=1000.0)
                    .fixed_decimals(2),
            );
            ui.end_row();
            ui.label("Snap angle (deg):");
            let r = ui.add(
                egui::DragValue::new(&mut o.snap_angle)
                    .range(0.0..=180.0)
                    .speed(0.1)
                    .fixed_decimals(1),
            );
            if r.changed() {
                self.sel.widget.set_snap_angle_degrees(o.snap_angle);
            }
            ui.end_row();
        });
        ui.add_space(8.0);
        let op = &mut self.overlays.opts;
        ui.horizontal(|ui| {
            ui.checkbox(&mut op.paths, "Show paths");
            ui.checkbox(&mut o.path_bounds, "Path bounds");
        });
        ui.checkbox(&mut op.train_tracks, "Show train paths");
        ui.checkbox(&mut op.nav_meshes, "Show nav meshes");
        ui.checkbox(&mut op.pop_zones, "Show population zones");
        ui.checkbox(&mut o.show_skeletons, "Show skeletons");
        ui.checkbox(&mut o.paths_depth_clip, "Paths depth clip");
        ui.checkbox(&mut op.audio_outer, "Show audio outer bounds");
    }

    fn options_lighting(&mut self, ui: &mut Ui) {
        let e = &mut self.env.options;
        ui.checkbox(&mut e.deferred, "Deferred shading");
        ui.checkbox(&mut e.hdr, "HDR rendering");
        ui.checkbox(&mut e.shadows, "Shadows");
        ui.checkbox(&mut e.skydome, "Skydome");
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.panel.opts.hd_lights, "HD lights")
                .on_hover_text("Lights of the drawables (needs Deferred shading)");
            let mut lod = self.fx.toggles.lod_lights;
            if ui.checkbox(&mut lod, "LOD lights").changed() {
                self.fx.toggles.lod_lights = lod;
                self.fx.toggles.distant_lights = lod;
            }
        });
        ui.checkbox(&mut e.natural_ambient, "Natural ambient light");
        ui.checkbox(&mut e.artificial_ambient, "Artificial ambient light");
        if ui
            .checkbox(
                &mut e.control_light_dir,
                "Control light direction (right-drag)",
            )
            .changed()
            && e.control_light_dir
        {
            self.panel.opts.control_time_of_day = false;
        }
        if ui
            .checkbox(
                &mut self.panel.opts.control_time_of_day,
                "Control time of day (right-drag)",
            )
            .changed()
            && self.panel.opts.control_time_of_day
        {
            e.control_light_dir = false;
        }
        ui.add_space(6.0);
        // time of day
        let mut mins = (self.options.hour * 60.0).round().clamp(0.0, 1440.0);
        ui.horizontal(|ui| {
            ui.label("Time of day:");
            ui.label(time_label(mins as i32));
        });
        ui.spacing_mut().slider_width = ui.available_width().min(220.0);
        if ui
            .add(
                egui::Slider::new(&mut mins, 0.0..=1440.0)
                    .step_by(1.0)
                    .show_value(false),
            )
            .changed()
        {
            self.options.hour = mins / 60.0;
        }
        ui.horizontal(|ui| {
            ui.label("Time speed:");
            ui.label(format!(
                "{} min/sec",
                fmt_0_hashes(time_speed_min_per_sec(self.panel.opts.time_speed))
            ));
        });
        ui.horizontal(|ui| {
            let running = !e.pause_time;
            if ui.button(if running { "Stop" } else { "Start" }).clicked() {
                e.pause_time = running;
            }
            ui.spacing_mut().slider_width = (ui.available_width() - 8.0).max(60.0);
            let mut v = self.panel.opts.time_speed;
            ui.add(egui::Slider::new(&mut v, 40..=100).show_value(false));
            self.panel.opts.time_speed = v;
        });
        ui.add_space(6.0);
        // weather, region, clouds
        let weathers = self.env.weather_names();
        let regions = self.env.region_names();
        ui.horizontal(|ui| {
            ui.label("Weather:");
            let cur = self.env.options.weather.clone();
            let refs: Vec<&str> = weathers.iter().map(String::as_str).collect();
            if let Some(i) = combo_str(ui, "cw_weather", &cur, &refs) {
                self.env.set_weather(&weathers[i]);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Region:");
            let cur = self.env.options.region.clone();
            let refs: Vec<&str> = regions.iter().map(String::as_str).collect();
            if let Some(i) = combo_str(ui, "cw_region", &cur, &refs) {
                self.env.set_region(&regions[i]);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Clouds:");
            let mut names: Vec<String> = vec!["None".into()];
            names.extend(self.env.cloud_names().iter().cloned());
            let cur = self.env.options.clouds.clone();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            if let Some(i) = combo_str(ui, "cw_clouds", &cur, &refs) {
                self.env.options.clouds = names[i].clone();
            }
        });
        let sel_idx = self.panel.cloud_param;
        let settings = self.env.cloud_anim_settings_mut();
        let labels: Vec<String> = settings.iter().map(|s| s.display_name.clone()).collect();
        let idx = sel_idx.min(labels.len().saturating_sub(1));
        let mut new_idx = idx;
        ui.horizontal(|ui| {
            ui.label("Cloud param:");
            let cur = labels.get(idx).cloned().unwrap_or_default();
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            if let Some(i) = combo_str(ui, "cw_cloud_param", &cur, &refs) {
                new_idx = i;
            }
        });
        if let Some(s) = settings.get_mut(new_idx) {
            let rng = (s.max_value - s.min_value).max(1e-6);
            let mut v = (((s.current_value - s.min_value) / rng) * 200.0).clamp(0.0, 200.0);
            ui.spacing_mut().slider_width = ui.available_width().min(220.0);
            if ui
                .add(
                    egui::Slider::new(&mut v, 0.0..=200.0)
                        .step_by(1.0)
                        .show_value(false),
                )
                .changed()
            {
                s.current_value = v / 200.0 * rng + s.min_value;
            }
        } else {
            ui.add_enabled(
                false,
                egui::Slider::new(&mut 0.0f32, 0.0..=200.0).show_value(false),
            );
        }
        self.panel.cloud_param = new_idx;
    }
}

fn transform_editor(ui: &mut Ui, sel: &mut super::selection::SelectionState, item: &SelectedItem) {
    use glam::{EulerRot, Quat};
    let mut t: Transform = item.transform;
    let (mut changed, mut dragging) = (false, false);
    if item.caps.translate {
        let (c, d) = drag3(ui, "Position", &mut t.position, 0.05);
        changed |= c;
        dragging |= d;
    }
    if item.caps.rotate {
        let (rx, ry, rz) = t.rotation.to_euler(EulerRot::XYZ);
        let mut e = Vec3::new(rx.to_degrees(), ry.to_degrees(), rz.to_degrees());
        let (c, d) = drag3(ui, "Rotation", &mut e, 0.5);
        if c {
            t.rotation = Quat::from_euler(
                EulerRot::XYZ,
                e.x.to_radians(),
                e.y.to_radians(),
                e.z.to_radians(),
            );
        }
        changed |= c;
        dragging |= d;
    }
    if item.caps.scale {
        let (c, d) = drag3(ui, "Scale", &mut t.scale, 0.01);
        changed |= c;
        dragging |= d;
    }
    if changed {
        sel.set_transform(&item.item, t, !dragging);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_render::egui::epaint::Shape;

    fn collect(shapes: &[egui::epaint::ClippedShape]) -> String {
        fn walk(s: &Shape, out: &mut String) {
            match s {
                Shape::Text(t) => {
                    out.push_str(t.galley.text());
                    out.push('\n');
                }
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = String::new();
        for c in shapes {
            walk(&c.shape, &mut out);
        }
        out
    }

    fn frame(ui_fn: impl FnMut(&mut Ui)) -> String {
        let ctx = egui::Context::default();
        crate::ui_icons::install(&ctx);
        let mut f = ui_fn;
        let mut text = String::new();
        for _ in 0..2 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 1000.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, &mut f);
            // No renderer here: drop the font atlas upload (egui asserts unhandled deltas).
            out.textures_delta.clear();
            text = collect(&out.shapes);
        }
        text
    }

    fn panel_text(view: &mut WorldView, settings: &mut Settings) -> String {
        let mut toasts = Toasts::default();
        frame(|ui| {
            egui::Panel::right("p").default_size(320.0).show(ui, |ui| {
                view.tool_panel(ui, None, settings, &mut toasts);
            });
        })
    }

    /// Every label has to be there, in the given order.
    fn assert_in_order(text: &str, labels: &[&str]) {
        let mut at = 0;
        for l in labels {
            match text[at..].find(l) {
                Some(i) => at += i + l.len(),
                None => panic!("`{l}` missing or out of order after byte {at} in:\n{text}"),
            }
        }
    }

    #[test]
    fn view_tab_has_codewalker_controls() {
        let mut v = WorldView::default();
        let mut s = Settings::default();
        let t = panel_text(&mut v, &mut s);
        assert_in_order(&t, &["View", "Markers", "Selection", "Options"]);
        assert_in_order(
            &t,
            &[
                "Mode:",
                "World view",
                "World",
                "Ymaps",
                "Model",
                "Max LOD:",
                "ORPHANHD",
                "Detail distance:",
                "1.0",
                "Show scripted ymaps",
                "Filter ymaps by time of day",
                "Filter ymaps by weather",
                "Enable Mods",
                "Enable DLC",
                "DLC Level:",
            ],
        );
        assert_in_order(
            &t,
            &["Status bar", "Error console", "Reload shaders", "Quit"],
        );
        v.panel.view_tab = ViewTab::Ymaps;
        let t = panel_text(&mut v, &mut s);
        assert_in_order(&t, &["Dynamic LOD", "Show children", "Ymaps to load:"]);
        v.panel.view_tab = ViewTab::Model;
        assert_in_order(&panel_text(&mut v, &mut s), &["Model:"]);
    }

    #[test]
    fn markers_and_selection_tabs() {
        let mut v = WorldView::default();
        let mut s = Settings::default();
        v.panel.tab = Tab::Markers;
        let t = panel_text(&mut v, &mut s);
        assert_in_order(
            &t,
            &[
                "Locate: X, Y, Z",
                "Show marker",
                "Go to",
                "Current camera position:",
                "Multi-find: X, Y, Z, Name",
                "Add markers",
                "Clear markers",
                "Add current pos",
                "Default markers",
                "Add selection",
            ],
        );
        v.panel.tab = Tab::Selection;
        let t = panel_text(&mut v, &mut s);
        assert_in_order(
            &t,
            &[
                "Mouse select (right click)",
                "Mode:",
                "Entity",
                "Nothing selected",
                "Entity",
                "Archetype",
                "Drawable",
            ],
        );
    }

    #[test]
    fn options_tabs_have_codewalker_controls() {
        let mut v = WorldView::default();
        let mut s = Settings::default();
        v.panel.tab = Tab::Options;
        let t = panel_text(&mut v, &mut s);
        assert_in_order(
            &t,
            &[
                "General",
                "Render",
                "Helpers",
                "Lighting",
                "Full screen (borderless window)",
                "Show entities",
                "Show grass",
                "Show car generators",
                "Show timed entities",
                "always",
                "Show interiors",
                "Show water quads",
                "Show collision meshes",
                "Collision/nav mesh range:",
                "Collision mesh layers:",
                "Drawable",
                "Camera mode:",
                "Perspective",
                "Field of view:",
                "Map view detail:",
                "Save position on exit",
                "Save time of day on exit",
                "Controls...",
                "Advanced...",
                "Reset settings",
                "Save settings",
            ],
        );
        v.panel.options_tab = OptionsTab::Render;
        let t = panel_text(&mut v, &mut s);
        assert_in_order(
            &t,
            &[
                "Render mode:",
                "Default",
                "Tex sampler:",
                "Tex coords:",
                "Wireframe",
                "Anisotropic filtering",
                "Wait for children to load",
                "Show proxies",
                "HD textures",
                "Near Clip:",
                "Far Clip:",
            ],
        );
        v.panel.options_tab = OptionsTab::Helpers;
        let t = panel_text(&mut v, &mut s);
        assert_in_order(
            &t,
            &[
                "Marker style:",
                "Locator style:",
                "Bounds style:",
                "Bounds depth clip",
                "Bounds range:",
                "Show selection bounds",
                "Show widget",
                "Snap grid size:",
                "Snap angle (deg):",
                "Show paths",
                "Path bounds",
                "Show train paths",
                "Show nav meshes",
                "Show population zones",
                "Show skeletons",
                "Paths depth clip",
                "Show audio outer bounds",
            ],
        );
        v.panel.options_tab = OptionsTab::Lighting;
        let t = panel_text(&mut v, &mut s);
        assert_in_order(
            &t,
            &[
                "Deferred shading",
                "HDR rendering",
                "Shadows",
                "Skydome",
                "HD lights",
                "LOD lights",
                "Natural ambient light",
                "Artificial ambient light",
                "Control light direction (right-drag)",
                "Control time of day (right-drag)",
                "Time of day:",
                "12:00",
                "Time speed:",
                "0.5 min/sec",
                "Start",
                "Weather:",
                "Region:",
                "Clouds:",
                "Cloud param:",
            ],
        );
    }

    #[test]
    fn toolbar_has_codewalker_buttons_in_order() {
        use crate::ui_icons::ph;
        let mut v = WorldView::default();
        let mut s = Settings::default();
        let t = frame(|ui| {
            let rect = ui.max_rect();
            v.toolbar_ui(ui, rect, &mut s);
        });
        // The buttons show icons; their order is CodeWalker's (New, Open, Save, Save All, Select,
        // Move, Rotate, Scale, Object space, Snap to Ground, Undo, Redo, Info, Project, Add,
        // Delete, Copy, Paste, Camera). The drop-down carets between them are skipped.
        assert_in_order(
            &t,
            &[
                ph::FILE_PLUS,
                ph::FOLDER_OPEN,
                ph::FLOPPY_DISK,
                ph::FLOPPY_DISK_BACK,
                ph::CUBE, // selection mode: Entity
                ph::ARROWS_OUT_CARDINAL,
                ph::ARROW_CLOCKWISE,
                ph::ARROWS_OUT,
                ph::CUBE, // transform space: Object
                ph::ARROW_LINE_DOWN,
                ph::ARROW_U_UP_LEFT,
                ph::ARROW_U_UP_RIGHT,
                ph::INFO,
                ph::FOLDERS,
                ph::PLUS_CIRCLE,
                ph::TRASH,
                ph::COPY,
                ph::CLIPBOARD,
                ph::VIDEO_CAMERA,
            ],
        );
    }

    #[test]
    fn time_and_speed_follow_codewalker() {
        assert_eq!(time_label(720), "12:00");
        assert_eq!(time_label(1440), "00:00");
        assert_eq!(time_label(61), "01:01");
        assert!((time_speed_min_per_sec(50) - 0.5).abs() < 1e-6);
        assert!((time_speed_min_per_sec(100) - 128.0).abs() < 1e-3);
        assert_eq!(fmt_0_hashes(0.5), "0.5");
        assert_eq!(fmt_0_hashes(2.0), "2");
        assert_eq!(fmt_0_0_hash(1.0), "1.0");
        assert_eq!(fmt_0_0_hash(0.25), "0.25");
    }

    #[test]
    fn panel_settings_roundtrip_and_defaults() {
        let d = PanelSettings::default();
        assert!(d.show_entities && d.hd_textures && d.status_bar && d.wait_for_children);
        assert_eq!(
            (d.collision_range, d.bounds_range, d.time_speed),
            (4, 100, 50)
        );
        assert_eq!((d.snap_grid_size, d.snap_angle), (10.0, 5.0));
        let mut s = Settings::default();
        s.world_panel.show_proxies = true;
        let back = Settings::from_json(&s.to_json()).unwrap();
        assert!(back.world_panel.show_proxies);
        let partial = Settings::from_json(r#"{"world_panel": {"max_lod": 3}}"#).unwrap();
        assert_eq!(partial.world_panel.max_lod, 3);
        assert!(partial.world_panel.show_entities);
        assert_eq!(max_lod_level(0), None);
        assert_eq!(max_lod_level(3), Some(cw_world::LodLevel::Slod1));
    }
    #[test]
    fn ymap_and_model_view_inputs() {
        let h = ymap_list_hashes("dt1_lod\r\n\nCS1_LOD\n  ufo \n");
        assert_eq!(
            h,
            vec![
                cw_core::joaat_lower("dt1_lod"),
                cw_core::joaat_lower("cs1_lod"),
                cw_core::joaat_lower("ufo")
            ]
        );
        assert!(ymap_list_hashes("\n\n").is_empty());
        // the default list is CodeWalker's 31 names
        assert_eq!(ymap_list_hashes(DEFAULT_YMAPS).len(), 31);
        assert_eq!(model_hash("3735928559"), 0xDEAD_BEEF);
        assert_eq!(model_hash(" ADDER "), cw_core::joaat_lower("adder"));
        assert_eq!(MODEL_NAMES.len(), 34);
        // DetailTrackBar default 5 gives 50 / 5.1
        assert!((lod_threshold(5) - 9.803_922).abs() < 1e-4);
    }

    #[test]
    fn view_override_follows_the_mode() {
        let mut w = WorldView::default();
        assert!(w.view_override().is_none());
        w.panel.view_mode = ViewMode::Model;
        w.panel.model_name = "prop_alien_egg_01".into();
        assert_eq!(
            w.view_override(),
            Some(cw_world::ViewOverride::Model(cw_core::joaat_lower(
                "prop_alien_egg_01"
            )))
        );
        w.panel.view_mode = ViewMode::Ymap;
        w.panel.dynamic_lod = false;
        w.panel.ymaps_text = "ufo\nufo_lod".into();
        let Some(cw_world::ViewOverride::Ymaps(spec)) = w.view_override() else {
            panic!("ymap view expected")
        };
        assert_eq!(spec.names.len(), 2);
        assert!(!spec.dynamic_lod);
    }

    #[test]
    fn ymap_filters_hash_the_weather_only_when_enabled() {
        let mut w = WorldView::default();
        assert_eq!(
            w.ymap_filters("EXTRASUNNY"),
            (true, cw_core::joaat_lower("extrasunny"))
        );
        w.panel.ymap_weather_filter = false;
        w.panel.ymap_time_filter = false;
        assert_eq!(w.ymap_filters("EXTRASUNNY"), (false, 0));
    }
}
