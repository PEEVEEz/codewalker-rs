//! The toolbar of the world view (port of `WorldForm`'s `Toolbar` tool strip), in CodeWalker's
//! order: New, Open, Save, Save All | Select objects (modes) | Move, Rotate, Scale, Transform
//! space, Snap | Undo, Redo | Selection info window, Project window | Add entity, Delete entity |
//! Copy, Paste | Camera mode.
//!
//! The project related buttons only queue a [`ToolbarCommand`]; the app hands the queue to the
//! project window (`ProjectWindow::toolbar_command`, see `project/toolbar_glue.rs`) and gives the
//! world view the project's state back (`WorldView::panel.project`) for the enabled states and
//! the undo / redo lists.

use cw_render::egui;
use cw_render::{ProjectionMode, Viewport3d};

use super::WorldView;
use super::keybindings::key_to_winforms;
use super::selection::SelectionMode;
use super::snap::SnapMode;
use super::tool_panel::{OptionsTab, Tab};
use super::widget::WidgetMode;
use crate::project::cwproj::ProjectFileKind;

/// What the project window should do for a toolbar button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarCommand {
    /// New (button): a new ymap when a project is open, a new project otherwise.
    New,
    /// New project.
    NewProject,
    /// New file of a kind (ymap, ytyp, ybn, ynd, trains, scenario).
    NewFile(ProjectFileKind),
    /// Open (button): open files when a project is open, open a project otherwise.
    Open,
    /// Open a project.
    OpenProject,
    /// Open files.
    OpenFiles,
    /// Open a folder.
    OpenFolder,
    /// Save the current file.
    Save,
    /// Save the project and all changed files.
    SaveAll,
    /// Undo one step.
    Undo,
    /// Redo one step.
    Redo,
    /// Undo `n + 1` steps (the undo list, newest first).
    UndoTo(usize),
    /// Add an item for a selection mode ("Add entity").
    AddItem(SelectionMode),
    /// Delete the selected item.
    DeleteItem,
    /// Copy the selected item.
    CopyItem,
    /// Paste the copied item.
    PasteItem,
    /// Show the project window.
    ShowProject,
}

/// What the toolbar needs to know about the project window (filled by the app every frame).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectToolbarState {
    /// The project window is open (it handles Ctrl+Z / Y / C / V itself then).
    pub window_open: bool,
    /// A project exists.
    pub has_project: bool,
    /// A file is selected (Save).
    pub has_file: bool,
    /// An item is selected in the project (Delete, Copy).
    pub has_item: bool,
    /// An item was copied.
    pub can_paste: bool,
    /// Undo list, newest first.
    pub undo: Vec<String>,
    /// The next redo step.
    pub redo: Option<String>,
    /// The whole redo stack, next step first.
    pub redo_list: Vec<String>,
}

const SELECT_MODES: [(&str, SelectionMode); 18] = [
    ("Entity", SelectionMode::Entity),
    ("Entity Extension", SelectionMode::EntityExtension),
    ("Archetype Extension", SelectionMode::ArchetypeExtension),
    ("Time Cycle Modifier", SelectionMode::TimeCycleModifier),
    ("Car Generator", SelectionMode::CarGenerator),
    ("Grass", SelectionMode::Grass),
    ("Water Quad", SelectionMode::WaterQuad),
    ("Water Calming Quad", SelectionMode::CalmingQuad),
    ("Water Wave Quad", SelectionMode::WaveQuad),
    ("Collision", SelectionMode::Collision),
    ("Nav Mesh", SelectionMode::NavMesh),
    ("Traffic Path", SelectionMode::Path),
    ("Train Track", SelectionMode::TrainTrack),
    ("Lod Lights", SelectionMode::LodLights),
    ("Interior Instance", SelectionMode::MloInstance),
    ("Scenario", SelectionMode::Scenario),
    ("Audio", SelectionMode::Audio),
    ("Occlusion", SelectionMode::Occlusion),
];

/// The selection mode names of the Selection tab combo box (`SelectionModeComboBox`) with the
/// mode each one selects.
pub const COMBO_MODES: [(&str, SelectionMode); 18] = [
    ("Entity", SelectionMode::Entity),
    ("Entity Extension", SelectionMode::EntityExtension),
    ("Archetype Extension", SelectionMode::ArchetypeExtension),
    ("Time Cycle Modifier", SelectionMode::TimeCycleModifier),
    ("Car Generator", SelectionMode::CarGenerator),
    ("Grass", SelectionMode::Grass),
    ("Water Quad", SelectionMode::WaterQuad),
    ("Water Calming Quad", SelectionMode::CalmingQuad),
    ("Water Wave Quad", SelectionMode::WaveQuad),
    ("Collision", SelectionMode::Collision),
    ("Nav Mesh", SelectionMode::NavMesh),
    ("Path", SelectionMode::Path),
    ("Train Track", SelectionMode::TrainTrack),
    ("Lod Lights", SelectionMode::LodLights),
    ("Mlo Instance", SelectionMode::MloInstance),
    ("Scenario", SelectionMode::Scenario),
    ("Audio", SelectionMode::Audio),
    ("Occlusion", SelectionMode::Occlusion),
];

fn small_split(ui: &mut egui::Ui, add_menu: impl FnOnce(&mut egui::Ui)) {
    // the drop-down half of a split button
    ui.menu_button("v", add_menu);
}

fn tip(r: egui::Response, text: &str) -> egui::Response {
    r.on_hover_text(text).on_disabled_hover_text(text)
}

impl WorldView {
    /// Draw the toolbar over the top-left corner of the view (`rect`).
    pub(super) fn toolbar_ui(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        settings: &mut crate::settings::Settings,
    ) {
        let ctx = ui.ctx().clone();
        egui::Area::new(egui::Id::unique("cw_world_toolbar_2"))
            .fixed_pos(rect.min + egui::vec2(6.0, 6.0))
            .order(egui::Order::Middle)
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(3))
                    .show(ui, |ui| {
                        ui.set_max_width((rect.width() - 24.0).max(200.0));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            self.toolbar_items(ui, settings);
                        });
                    });
            });
    }

    fn toolbar_items(&mut self, ui: &mut egui::Ui, settings: &mut crate::settings::Settings) {
        let ready = matches!(self.state, super::State::Ready { .. });
        let kb = self.input.bindings().clone();
        let key = |b: super::keybindings::Binding| key_to_winforms(kb.get(b));
        let ps = self.panel.project.clone();

        // ---- New, Open, Save, Save All
        tip(
            ui.add_enabled(ready, egui::Button::new("New")),
            "New... (Ctrl+N)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::New));
        ui.add_enabled_ui(ready, |ui| {
            small_split(ui, |ui| {
                let items = [
                    ("New Project", ToolbarCommand::NewProject),
                    (
                        "New Ymap File",
                        ToolbarCommand::NewFile(ProjectFileKind::Ymap),
                    ),
                    (
                        "New Ytyp File",
                        ToolbarCommand::NewFile(ProjectFileKind::Ytyp),
                    ),
                    (
                        "New Ybn File",
                        ToolbarCommand::NewFile(ProjectFileKind::Ybn),
                    ),
                    (
                        "New Ynd File",
                        ToolbarCommand::NewFile(ProjectFileKind::Ynd),
                    ),
                    (
                        "New Trains File",
                        ToolbarCommand::NewFile(ProjectFileKind::Trains),
                    ),
                    (
                        "New Scenario File",
                        ToolbarCommand::NewFile(ProjectFileKind::Scenario),
                    ),
                ];
                for (l, c) in items {
                    if ui.button(l).clicked() {
                        self.panel.commands.push(c);
                        ui.close();
                    }
                }
            });
        });
        tip(
            ui.add_enabled(ready, egui::Button::new("Open")),
            "Open... (Ctrl+O)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::Open));
        ui.add_enabled_ui(ready, |ui| {
            small_split(ui, |ui| {
                for (l, c) in [
                    ("Open Project...", ToolbarCommand::OpenProject),
                    ("Open Files...", ToolbarCommand::OpenFiles),
                    ("Open Folder...", ToolbarCommand::OpenFolder),
                ] {
                    if ui.button(l).clicked() {
                        self.panel.commands.push(c);
                        ui.close();
                    }
                }
            });
        });
        tip(
            ui.add_enabled(ps.has_file, egui::Button::new("Save")),
            "Save (Ctrl+S)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::Save));
        tip(
            ui.add_enabled(ps.has_project, egui::Button::new("Save All")),
            "Save All (Ctrl+Shift+S)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::SaveAll));
        ui.separator();

        // ---- Select objects / Exit edit mode, with the selection modes
        let select_tip = format!(
            "Select objects / Exit edit mode ({}, {})",
            key(super::keybindings::Binding::ToggleMouseSelect),
            key(super::keybindings::Binding::ExitEditMode)
        );
        let on = self.input.mouse_select;
        if tip(ui.add(egui::Button::selectable(on, "Select")), &select_tip).clicked() {
            self.input.mouse_select = !on;
            self.sel.widget.mode = WidgetMode::Default;
        }
        small_split(ui, |ui| {
            for (l, m) in SELECT_MODES {
                if ui.selectable_label(self.sel.mode == m, l).clicked() {
                    self.sel.mode = m;
                    self.input.mouse_select = true;
                    ui.close();
                }
            }
        });
        ui.separator();

        // ---- Move, Rotate, Scale, Transform space, Snap
        for (label, mode, b) in [
            (
                "Move",
                WidgetMode::Position,
                super::keybindings::Binding::EditPosition,
            ),
            (
                "Rotate",
                WidgetMode::Rotation,
                super::keybindings::Binding::EditRotation,
            ),
            (
                "Scale",
                WidgetMode::Scale,
                super::keybindings::Binding::EditScale,
            ),
        ] {
            let on = self.sel.widget.mode == mode;
            if tip(
                ui.add(egui::Button::selectable(on, label)),
                &format!("{label} ({})", key(b)),
            )
            .clicked()
            {
                self.sel.widget.mode = if on { WidgetMode::Default } else { mode };
            }
        }
        let os = self.sel.widget.object_space;
        if tip(
            ui.button(if os { "Object" } else { "World" }),
            "Toggle transform space",
        )
        .clicked()
        {
            self.sel.widget.object_space = !os;
        }
        small_split(ui, |ui| {
            if ui.selectable_label(os, "Object space").clicked() {
                self.sel.widget.object_space = true;
                ui.close();
            }
            if ui.selectable_label(!os, "World space").clicked() {
                self.sel.widget.object_space = false;
                ui.close();
            }
        });
        // `ToolbarSnapButton`: toggles snapping, shows the last chosen mode
        let snap = self.sel.snap.mode;
        let snap_label = if snap == SnapMode::None {
            self.sel.snap.prev
        } else {
            snap
        };
        let snap_text = match snap_label {
            SnapMode::Ground | SnapMode::None => "Snap to Ground",
            m => m.label(),
        };
        if tip(
            ui.add(egui::Button::selectable(snap != SnapMode::None, snap_text)),
            snap_text,
        )
        .clicked()
        {
            self.sel.snap.toggle();
        }
        small_split(ui, |ui| {
            for m in [SnapMode::Ground, SnapMode::Grid, SnapMode::Hybrid] {
                if ui.selectable_label(snap == m, m.label()).clicked() {
                    self.sel.snap.set_mode(m);
                    ui.close();
                }
            }
            if ui.button("Grid Size...").clicked() {
                self.panel.show_snap_settings();
                ui.close();
            }
            ui.menu_button("Rotation Snapping", |ui| {
                let cur = self.sel.widget.snap_angle_degrees();
                for (l, v) in [
                    ("Off", 0.0f32),
                    ("1 Degree", 1.0),
                    ("2 Degrees", 2.0),
                    ("5 Degrees", 5.0),
                    ("10 Degrees", 10.0),
                    ("45 Degrees", 45.0),
                    ("90 Degrees", 90.0),
                ] {
                    if ui.selectable_label((cur - v).abs() < 1e-4, l).clicked() {
                        self.sel.widget.set_snap_angle_degrees(v);
                        self.panel.opts.snap_angle = v;
                        ui.close();
                    }
                }
                if ui.button("Custom...").clicked() {
                    self.panel.show_snap_settings();
                    ui.close();
                }
            });
        });
        ui.separator();

        // ---- Undo, Redo
        tip(
            ui.add_enabled(!ps.undo.is_empty(), egui::Button::new("Undo")),
            "Undo (Ctrl+Z)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::Undo));
        ui.add_enabled_ui(!ps.undo.is_empty(), |ui| {
            small_split(ui, |ui| {
                for (i, l) in ps.undo.iter().take(30).enumerate() {
                    if ui.button(l).clicked() {
                        self.panel.commands.push(ToolbarCommand::UndoTo(i));
                        ui.close();
                    }
                }
            });
        });
        tip(
            ui.add_enabled(ps.redo.is_some(), egui::Button::new("Redo")),
            "Redo (Ctrl+Y)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::Redo));
        ui.add_enabled_ui(ps.redo.is_some(), |ui| {
            small_split(ui, |ui| {
                // the whole redo stack, next step first; step `i` redoes `i + 1` steps
                let labels: Vec<&String> = if ps.redo_list.is_empty() {
                    ps.redo.iter().collect()
                } else {
                    ps.redo_list.iter().collect()
                };
                for (i, l) in labels.into_iter().take(30).enumerate() {
                    if ui.button(l).clicked() {
                        for _ in 0..=i {
                            self.panel.commands.push(ToolbarCommand::Redo);
                        }
                        ui.close();
                    }
                }
            });
        });
        ui.separator();

        // ---- Selection info window, Project window
        if tip(ui.button("Info"), "Selection info window").clicked() {
            self.info.open = true;
        }
        if tip(ui.button("Project"), "Project window").clicked() {
            self.panel.commands.push(ToolbarCommand::ShowProject);
        }
        ui.separator();

        // ---- Add entity, Delete entity
        let mode = self.sel.mode;
        let can_add = matches!(
            mode,
            SelectionMode::Entity
                | SelectionMode::CarGenerator
                | SelectionMode::Path
                | SelectionMode::TrainTrack
        );
        let add = ui.add_enabled(can_add, egui::Button::new("Add"));
        if can_add {
            tip(add, "Add entity").clicked().then(|| {
                self.panel.commands.push(ToolbarCommand::AddItem(mode));
            });
        } else {
            add.on_disabled_hover_text(format!(
                "Add entity: not implemented yet for the {} selection mode",
                mode.name()
            ));
        }
        tip(
            ui.add_enabled(ps.has_item, egui::Button::new("Delete")),
            "Delete entity",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::DeleteItem));
        ui.separator();

        // ---- Copy, Paste
        tip(
            ui.add_enabled(ps.has_item, egui::Button::new("Copy")),
            "Copy (Ctrl+C)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::CopyItem));
        tip(
            ui.add_enabled(ps.can_paste, egui::Button::new("Paste")),
            "Paste (Ctrl+V)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::PasteItem));
        ui.separator();

        // ---- Camera mode
        let cur = ProjectionMode::from_name(&settings.controls.camera_mode).unwrap_or_default();
        let name = |m: ProjectionMode| match m {
            ProjectionMode::Perspective => "Perspective",
            ProjectionMode::MapView => "Map View",
            ProjectionMode::Orthographic => "Orthographic",
        };
        if tip(
            ui.button(format!("Camera: {}", name(cur))),
            "Camera Mode (toggle perspective / 2D map)",
        )
        .clicked()
        {
            super::camera::toggle_map_view(&mut settings.controls);
            set_projection(&mut self.viewport, settings);
        }
        small_split(ui, |ui| {
            for m in [
                ProjectionMode::Perspective,
                ProjectionMode::MapView,
                ProjectionMode::Orthographic,
            ] {
                if ui.selectable_label(cur == m, name(m)).clicked() {
                    settings.controls.camera_mode = m.name().to_string();
                    set_projection(&mut self.viewport, settings);
                    ui.close();
                }
            }
        });
    }
}

fn set_projection(vp: &mut Viewport3d, settings: &crate::settings::Settings) {
    if let Some(m) = ProjectionMode::from_name(&settings.controls.camera_mode) {
        vp.camera.set_projection(m);
    }
}

impl WorldView {
    /// Key actions that belong to the toolbar / tools panel (`WorldForm_KeyDown`). Ctrl+Z / Y /
    /// C / V are left to the project window while it is open (it handles them itself).
    pub(super) fn panel_actions(&mut self, actions: &[super::input::WorldAction]) {
        use super::input::WorldAction as A;
        let win = self.panel.project.window_open;
        for a in actions {
            let c = match a {
                A::ToggleToolsPanel => {
                    self.panel.visible = !self.panel.visible;
                    None
                }
                A::New => Some(ToolbarCommand::New),
                A::Save => Some(ToolbarCommand::Save),
                A::SaveAll => Some(ToolbarCommand::SaveAll),
                A::Delete => Some(ToolbarCommand::DeleteItem),
                A::Undo if !win => Some(ToolbarCommand::Undo),
                A::Redo if !win => Some(ToolbarCommand::Redo),
                A::Copy if !win => Some(ToolbarCommand::CopyItem),
                A::Paste if !win => Some(ToolbarCommand::PasteItem),
                _ => None,
            };
            self.panel.commands.extend(c);
        }
    }
}

impl super::tool_panel::PanelState {
    /// Jump to Options > Helpers (the snap angle and grid size boxes).
    pub fn show_snap_settings(&mut self) {
        self.visible = true;
        self.tab = Tab::Options;
        self.options_tab = OptionsTab::Helpers;
    }
}
