//! The world view toolbar's entry points into the project window (`WorldForm.New`, `Open`,
//! `Save`, `SaveAll`, `AddItem`, `DeleteItem`, `CopyItem`, `PasteItem`, `Undo`, `Redo`), and the
//! state the toolbar shows (enabled buttons, undo list). Lives in its own file so the project
//! window itself stays untouched.

use cw_render::egui;

use super::ProjectWindow;
use super::cwproj::ProjectFileKind;
use super::items::ItemKind;
use crate::world::selection::SelectionMode;
use crate::world::toolbar::{ProjectToolbarState, ToolbarCommand};

impl ProjectWindow {
    /// The state of the project the world toolbar needs.
    pub fn toolbar_state(&self) -> ProjectToolbarState {
        let has_item = self.selected_item().is_some();
        ProjectToolbarState {
            window_open: self.open,
            has_project: self.has_project(),
            has_file: self.selected_file().is_some(),
            has_item,
            can_paste: self.has_project() && self.clipboard.is_some(),
            undo: self
                .undo
                .steps()
                .iter()
                .rev()
                .map(|s| s.label.clone())
                .collect(),
            redo: self.undo.redo_label().map(str::to_string),
            redo_list: self.undo.redo_labels(),
        }
    }

    /// Run a toolbar command (like `WorldForm` calling into `ProjectForm`).
    pub fn toolbar_command(&mut self, ctx: &egui::Context, cmd: ToolbarCommand) {
        use ToolbarCommand as C;
        // New / Open / Add show the project window first (`ShowProjectForm`)
        if matches!(
            cmd,
            C::New
                | C::NewProject
                | C::NewFile(_)
                | C::Open
                | C::OpenProject
                | C::OpenFiles
                | C::OpenFolder
                | C::AddItem(_)
                | C::ShowProject
        ) {
            self.open = true;
        }
        match cmd {
            C::New => {
                if self.has_project() {
                    self.new_file(ProjectFileKind::Ymap);
                } else {
                    self.new_project();
                }
            }
            C::NewProject => self.new_project(),
            C::NewFile(k) => self.new_file(k),
            C::Open => {
                if self.has_project() {
                    self.open_files_dialog(ctx, false);
                } else {
                    self.open_project_dialog(ctx);
                }
            }
            C::OpenProject => self.open_project_dialog(ctx),
            C::OpenFiles => self.open_files_dialog(ctx, false),
            C::OpenFolder => self.open_files_dialog(ctx, true),
            C::Save => self.save_item(ctx, false),
            C::SaveAll => self.save_project(ctx, false),
            C::Undo => self.undo_redo(false),
            C::Redo => self.undo_redo(true),
            C::UndoTo(n) => {
                for _ in 0..=n {
                    self.undo_redo(false);
                }
            }
            C::AddItem(mode) => {
                // WorldForm.AddItem, extended to every type the project window can create;
                // the selected item picks the variant where a mode covers several types
                let sel = self.selected_item().map(|r| r.kind);
                let kind = match mode {
                    SelectionMode::Entity => Some(ItemKind::Entity),
                    SelectionMode::CarGenerator => Some(ItemKind::CarGen),
                    SelectionMode::Path => Some(ItemKind::YndNode),
                    SelectionMode::TrainTrack => Some(ItemKind::TrainNode),
                    SelectionMode::LodLights => Some(ItemKind::LodLight),
                    SelectionMode::Grass => Some(ItemKind::GrassBatch),
                    SelectionMode::TimeCycleModifier => Some(ItemKind::TimeCycleModifier),
                    SelectionMode::Occlusion => Some(match sel {
                        Some(ItemKind::OccludeModel) => ItemKind::OccludeModel,
                        _ => ItemKind::BoxOccluder,
                    }),
                    SelectionMode::NavMesh => Some(match sel {
                        Some(ItemKind::YnvPoint) => ItemKind::YnvPoint,
                        Some(ItemKind::YnvPortal) => ItemKind::YnvPortal,
                        _ => ItemKind::YnvPoly,
                    }),
                    SelectionMode::Scenario => Some(match sel {
                        Some(ItemKind::ScenarioNode) => ItemKind::ScenarioNode,
                        Some(ItemKind::ScenarioCluster) => ItemKind::ScenarioCluster,
                        Some(ItemKind::ScenarioEntity) => ItemKind::ScenarioEntity,
                        _ => ItemKind::ScenarioPoint,
                    }),
                    SelectionMode::Audio => Some(ItemKind::AudioItem),
                    SelectionMode::Collision => Some(match sel {
                        Some(ItemKind::Bounds) => ItemKind::Bounds,
                        _ => ItemKind::BoundPoly { bounds: 0 },
                    }),
                    SelectionMode::MloInstance => Some(match sel {
                        Some(
                            k @ (ItemKind::MloEntity { .. }
                            | ItemKind::MloRoom { .. }
                            | ItemKind::MloPortal { .. }),
                        ) => k,
                        _ => ItemKind::Entity,
                    }),
                    _ => None,
                };
                if let Some(k) = kind {
                    self.new_item(k);
                }
            }
            C::DeleteItem => {
                if let Some(r) = self.selected_item() {
                    self.delete_item(r);
                }
            }
            C::CopyItem => {
                self.copy_item();
            }
            C::PasteItem => self.paste_item(),
            C::ShowProject => {}
        }
    }
}
