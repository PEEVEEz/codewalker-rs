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
use crate::ui_icons::{icon, ph};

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

/// Size of a toolbar icon.
const ICON: f32 = 16.0;
/// Size of a toolbar button.
const BUTTON: egui::Vec2 = egui::vec2(26.0, 24.0);
/// Width of the drop-down half of a split button.
const CARET_W: f32 = 13.0;

/// The icon CodeWalker's Select button shows for each selection mode.
fn mode_icon(m: SelectionMode) -> &'static str {
    match m {
        SelectionMode::Entity => ph::CUBE,
        SelectionMode::EntityExtension => ph::PUZZLE_PIECE,
        SelectionMode::ArchetypeExtension => ph::BLUEPRINT,
        SelectionMode::TimeCycleModifier => ph::CLOUD_SUN,
        SelectionMode::CarGenerator => ph::CAR,
        SelectionMode::Grass => ph::PLANT,
        SelectionMode::WaterQuad => ph::WAVES,
        SelectionMode::CalmingQuad => ph::DROP,
        SelectionMode::WaveQuad => ph::WAVE_SINE,
        SelectionMode::Collision => ph::CUBE_TRANSPARENT,
        SelectionMode::NavMesh => ph::POLYGON,
        SelectionMode::Path => ph::PATH,
        SelectionMode::TrainTrack => ph::TRAIN,
        SelectionMode::LodLights => ph::LIGHTBULB,
        SelectionMode::MloInstance => ph::HOUSE,
        SelectionMode::Scenario => ph::PERSON,
        SelectionMode::Audio => ph::SPEAKER_HIGH,
        SelectionMode::Occlusion => ph::EYE_SLASH,
        SelectionMode::PopZone => ph::USERS_THREE,
        SelectionMode::Heightmap => ph::MOUNTAINS,
        SelectionMode::Watermap => ph::DROP_HALF,
    }
}

fn snap_icon(m: SnapMode) -> &'static str {
    match m {
        SnapMode::Grid => ph::GRID_FOUR,
        SnapMode::Hybrid => ph::MAGNET,
        SnapMode::Ground | SnapMode::None => ph::ARROW_LINE_DOWN,
    }
}

fn camera_icon(m: ProjectionMode) -> &'static str {
    match m {
        ProjectionMode::Perspective => ph::VIDEO_CAMERA,
        ProjectionMode::MapView => ph::MAP_TRIFOLD,
        ProjectionMode::Orthographic => ph::CUBE_FOCUS,
    }
}

/// A toolbar button: an icon, flat until hovered, framed while `selected` (checked).
fn tool_button(glyph: &str, selected: bool) -> egui::Button<'static> {
    egui::Button::selectable(selected, icon(glyph, ICON)).min_size(BUTTON)
}

/// An entry of a drop-down menu: icon and label.
fn menu_item(ui: &mut egui::Ui, glyph: &str, label: &str, selected: bool) -> bool {
    ui.add(egui::Button::selectable(
        selected,
        (icon(glyph, 14.0), egui::RichText::new(label)),
    ))
    .clicked()
}

/// A menu entry without an icon.
fn menu_text(ui: &mut egui::Ui, label: &str, selected: bool) -> bool {
    ui.add(egui::Button::selectable(selected, label)).clicked()
}

fn tip(r: egui::Response, text: &str) -> egui::Response {
    r.on_hover_text(text).on_disabled_hover_text(text)
}

/// A CodeWalker split button: the icon button and its drop-down arrow, side by side. Returns the
/// icon button's response.
fn split_button(
    ui: &mut egui::Ui,
    enabled: bool,
    button: egui::Button<'static>,
    hover: &str,
    menu: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let r = tip(ui.add(button), hover);
        let caret = egui::Button::new(icon(ph::CARET_DOWN, 10.0))
            .frame_when_inactive(false)
            .min_size(egui::vec2(CARET_W, BUTTON.y));
        egui::containers::menu::MenuButton::from_button(caret).ui(ui, menu);
        r
    })
    .inner
}

fn separator(ui: &mut egui::Ui) {
    ui.add(egui::Separator::default().vertical().spacing(8.0));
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
                    .inner_margin(egui::Margin::symmetric(4, 3))
                    .show(ui, |ui| {
                        ui.set_max_width((rect.width() - 24.0).max(200.0));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(1.0, 2.0);
                            ui.spacing_mut().button_padding = egui::vec2(4.0, 2.0);
                            self.toolbar_items(ui, settings);
                        });
                    });
            });
    }

    fn toolbar_items(&mut self, ui: &mut egui::Ui, settings: &mut crate::settings::Settings) {
        use super::keybindings::Binding;
        let ready = matches!(self.state, super::State::Ready { .. });
        let kb = self.input.bindings().clone();
        let key = |b: Binding| key_to_winforms(kb.get(b));
        let ps = self.panel.project.clone();

        // ---- New, Open, Save, Save All
        if split_button(
            ui,
            ready,
            tool_button(ph::FILE_PLUS, false),
            "New... (Ctrl+N)",
            |ui| {
                let items = [
                    (
                        ph::FOLDER_SIMPLE_PLUS,
                        "New Project",
                        ToolbarCommand::NewProject,
                    ),
                    (
                        ph::MAP_TRIFOLD,
                        "New Ymap File",
                        ToolbarCommand::NewFile(ProjectFileKind::Ymap),
                    ),
                    (
                        ph::BLUEPRINT,
                        "New Ytyp File",
                        ToolbarCommand::NewFile(ProjectFileKind::Ytyp),
                    ),
                    (
                        ph::CUBE_TRANSPARENT,
                        "New Ybn File",
                        ToolbarCommand::NewFile(ProjectFileKind::Ybn),
                    ),
                    (
                        ph::PATH,
                        "New Ynd File",
                        ToolbarCommand::NewFile(ProjectFileKind::Ynd),
                    ),
                    (
                        ph::TRAIN,
                        "New Trains File",
                        ToolbarCommand::NewFile(ProjectFileKind::Trains),
                    ),
                    (
                        ph::PERSON,
                        "New Scenario File",
                        ToolbarCommand::NewFile(ProjectFileKind::Scenario),
                    ),
                ];
                for (i, l, c) in items {
                    if menu_item(ui, i, l, false) {
                        self.panel.commands.push(c);
                        ui.close();
                    }
                }
            },
        )
        .clicked()
        {
            self.panel.commands.push(ToolbarCommand::New);
        }
        if split_button(
            ui,
            ready,
            tool_button(ph::FOLDER_OPEN, false),
            "Open... (Ctrl+O)",
            |ui| {
                for (i, l, c) in [
                    (ph::FOLDERS, "Open Project...", ToolbarCommand::OpenProject),
                    (ph::FILE, "Open Files...", ToolbarCommand::OpenFiles),
                    (
                        ph::FOLDER_OPEN,
                        "Open Folder...",
                        ToolbarCommand::OpenFolder,
                    ),
                ] {
                    if menu_item(ui, i, l, false) {
                        self.panel.commands.push(c);
                        ui.close();
                    }
                }
            },
        )
        .clicked()
        {
            self.panel.commands.push(ToolbarCommand::Open);
        }
        tip(
            ui.add_enabled(ps.has_file, tool_button(ph::FLOPPY_DISK, false)),
            "Save (Ctrl+S)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::Save));
        tip(
            ui.add_enabled(ps.has_project, tool_button(ph::FLOPPY_DISK_BACK, false)),
            "Save All (Ctrl+Shift+S)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::SaveAll));
        separator(ui);

        // ---- Select objects / Exit edit mode, with the selection modes; the button shows the
        // current mode's icon like CodeWalker's
        let select_tip = format!(
            "Select objects / Exit edit mode ({}, {})",
            key(Binding::ToggleMouseSelect),
            key(Binding::ExitEditMode)
        );
        let on = self.input.mouse_select;
        if split_button(
            ui,
            true,
            tool_button(mode_icon(self.sel.mode), on),
            &select_tip,
            |ui| {
                for (l, m) in SELECT_MODES {
                    if menu_item(ui, mode_icon(m), l, self.sel.mode == m) {
                        self.sel.mode = m;
                        self.input.mouse_select = true;
                        ui.close();
                    }
                }
            },
        )
        .clicked()
        {
            self.input.mouse_select = !on;
            self.sel.widget.mode = WidgetMode::Default;
        }
        separator(ui);

        // ---- Move, Rotate, Scale, Transform space, Snap
        for (glyph, label, mode, b) in [
            (
                ph::ARROWS_OUT_CARDINAL,
                "Move",
                WidgetMode::Position,
                Binding::EditPosition,
            ),
            (
                ph::ARROW_CLOCKWISE,
                "Rotate",
                WidgetMode::Rotation,
                Binding::EditRotation,
            ),
            (
                ph::ARROWS_OUT,
                "Scale",
                WidgetMode::Scale,
                Binding::EditScale,
            ),
        ] {
            let on = self.sel.widget.mode == mode;
            if tip(
                ui.add(tool_button(glyph, on)),
                &format!("{label} ({})", key(b)),
            )
            .clicked()
            {
                self.sel.widget.mode = if on { WidgetMode::Default } else { mode };
            }
        }
        let os = self.sel.widget.object_space;
        let (space_icon, space_tip) = if os {
            (ph::CUBE, "Toggle transform space")
        } else {
            (ph::GLOBE, "Toggle transform space")
        };
        if split_button(ui, true, tool_button(space_icon, false), space_tip, |ui| {
            if menu_item(ui, ph::CUBE, "Object space", os) {
                self.sel.widget.object_space = true;
                ui.close();
            }
            if menu_item(ui, ph::GLOBE, "World space", !os) {
                self.sel.widget.object_space = false;
                ui.close();
            }
        })
        .clicked()
        {
            self.sel.widget.object_space = !os;
        }
        // `ToolbarSnapButton`: toggles snapping, shows the last chosen mode
        let snap = self.sel.snap.mode;
        let snap_shown = if snap == SnapMode::None {
            self.sel.snap.prev
        } else {
            snap
        };
        let snap_text = match snap_shown {
            SnapMode::Ground | SnapMode::None => "Snap to Ground",
            m => m.label(),
        };
        let snap_tip = snap_text.to_string();
        if split_button(
            ui,
            true,
            tool_button(snap_icon(snap_shown), snap != SnapMode::None),
            &snap_tip,
            |ui| {
                for m in [SnapMode::Ground, SnapMode::Grid, SnapMode::Hybrid] {
                    if menu_item(ui, snap_icon(m), m.label(), snap == m) {
                        self.sel.snap.set_mode(m);
                        ui.close();
                    }
                }
                ui.separator();
                if menu_item(ui, ph::RULER, "Grid Size...", false) {
                    self.panel.show_snap_settings();
                    ui.close();
                }
                ui.menu_button(
                    (icon(ph::ARROW_CLOCKWISE, 14.0), "Rotation Snapping"),
                    |ui| {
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
                            if menu_text(ui, l, (cur - v).abs() < 1e-4) {
                                self.sel.widget.set_snap_angle_degrees(v);
                                self.panel.opts.snap_angle = v;
                                ui.close();
                            }
                        }
                        if menu_text(ui, "Custom...", false) {
                            self.panel.show_snap_settings();
                            ui.close();
                        }
                    },
                );
            },
        )
        .clicked()
        {
            self.sel.snap.toggle();
        }
        separator(ui);

        // ---- Undo, Redo
        let undo_tip = match ps.undo.first() {
            Some(l) => format!("Undo {l} (Ctrl+Z)"),
            None => "Undo (Ctrl+Z)".to_string(),
        };
        if split_button(
            ui,
            !ps.undo.is_empty(),
            tool_button(ph::ARROW_U_UP_LEFT, false),
            &undo_tip,
            |ui| {
                for (i, l) in ps.undo.iter().take(30).enumerate() {
                    if menu_text(ui, l, false) {
                        self.panel.commands.push(ToolbarCommand::UndoTo(i));
                        ui.close();
                    }
                }
            },
        )
        .clicked()
        {
            self.panel.commands.push(ToolbarCommand::Undo);
        }
        let redo_tip = match &ps.redo {
            Some(l) => format!("Redo {l} (Ctrl+Y)"),
            None => "Redo (Ctrl+Y)".to_string(),
        };
        if split_button(
            ui,
            ps.redo.is_some(),
            tool_button(ph::ARROW_U_UP_RIGHT, false),
            &redo_tip,
            |ui| {
                // the whole redo stack, next step first; step `i` redoes `i + 1` steps
                let labels: Vec<&String> = if ps.redo_list.is_empty() {
                    ps.redo.iter().collect()
                } else {
                    ps.redo_list.iter().collect()
                };
                for (i, l) in labels.into_iter().take(30).enumerate() {
                    if menu_text(ui, l, false) {
                        for _ in 0..=i {
                            self.panel.commands.push(ToolbarCommand::Redo);
                        }
                        ui.close();
                    }
                }
            },
        )
        .clicked()
        {
            self.panel.commands.push(ToolbarCommand::Redo);
        }
        separator(ui);

        // ---- Selection info window, Project window
        if tip(
            ui.add(tool_button(ph::INFO, self.info.open)),
            "Selection info window",
        )
        .clicked()
        {
            self.info.open = true;
        }
        if tip(
            ui.add(tool_button(ph::FOLDERS, ps.window_open)),
            "Project window",
        )
        .clicked()
        {
            self.panel.commands.push(ToolbarCommand::ShowProject);
        }
        separator(ui);

        // ---- Add entity, Delete entity
        let mode = self.sel.mode;
        let can_add = matches!(
            mode,
            SelectionMode::Entity
                | SelectionMode::CarGenerator
                | SelectionMode::Path
                | SelectionMode::TrainTrack
        );
        let add = ui.add_enabled(can_add, tool_button(ph::PLUS_CIRCLE, false));
        if can_add {
            tip(add, &format!("Add {}", mode.name().to_lowercase()))
                .clicked()
                .then(|| {
                    self.panel.commands.push(ToolbarCommand::AddItem(mode));
                });
        } else {
            add.on_disabled_hover_text("Add");
        }
        let delete_text = delete_tooltip(&self.sel);
        tip(
            ui.add_enabled(ps.has_item, tool_button(ph::TRASH, false)),
            &delete_text,
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::DeleteItem));
        separator(ui);

        // ---- Copy, Paste
        tip(
            ui.add_enabled(ps.has_item, tool_button(ph::COPY, false)),
            "Copy (Ctrl+C)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::CopyItem));
        tip(
            ui.add_enabled(ps.can_paste, tool_button(ph::CLIPBOARD, false)),
            "Paste (Ctrl+V)",
        )
        .clicked()
        .then(|| self.panel.commands.push(ToolbarCommand::PasteItem));
        separator(ui);

        // ---- Camera mode
        let cur = ProjectionMode::from_name(&settings.controls.camera_mode).unwrap_or_default();
        let name = |m: ProjectionMode| match m {
            ProjectionMode::Perspective => "Perspective",
            ProjectionMode::MapView => "Map View",
            ProjectionMode::Orthographic => "Orthographic",
        };
        let cam_tip = "Camera Mode";
        if split_button(
            ui,
            true,
            tool_button(camera_icon(cur), false),
            cam_tip,
            |ui| {
                for m in [
                    ProjectionMode::Perspective,
                    ProjectionMode::MapView,
                    ProjectionMode::Orthographic,
                ] {
                    if menu_item(ui, camera_icon(m), name(m), cur == m) {
                        settings.controls.camera_mode = m.name().to_string();
                        set_projection(&mut self.viewport, settings);
                        ui.close();
                    }
                }
            },
        )
        .clicked()
        {
            super::camera::toggle_map_view(&mut settings.controls);
            set_projection(&mut self.viewport, settings);
        }
    }
}

/// Text of the Delete button for the selected items (`WorldForm.UpdateSelectionUI`).
fn delete_tooltip(sel: &super::selection::SelectionState) -> String {
    use super::selection::ItemRef;
    let s = sel.selection();
    if s.items.len() > 1 {
        return "Delete multiple items".into();
    }
    match s.primary().map(|i| &i.item) {
        Some(ItemRef::Entity { .. } | ItemRef::MloInstance { .. }) => "Delete entity",
        Some(ItemRef::CarGen { .. }) => "Delete car generator",
        Some(ItemRef::BoxOccluder { .. }) => "Delete Box Occluder",
        Some(ItemRef::PathNode { .. }) => "Delete path node",
        Some(ItemRef::TrainNode { .. }) => "Delete train track node",
        Some(ItemRef::ScenarioPoint { .. } | ItemRef::ScenarioEntityPoint { .. }) => {
            "Delete scenario point"
        }
        Some(ItemRef::CollisionVertex { .. }) => "Delete collision vertex",
        Some(ItemRef::CollisionPoly { .. }) => "Delete collision poly",
        Some(ItemRef::CollisionBounds { .. }) => "Delete collision bounds",
        _ => "Delete",
    }
    .into()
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
