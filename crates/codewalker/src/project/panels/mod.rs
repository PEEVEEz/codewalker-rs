//! The project window panels (`CodeWalker/Project/Panels`): one edit panel per item kind and
//! per file kind, the project explorer tree and the tool panels.

pub mod explorer;
pub mod other;
pub mod paths;
pub mod scenario_audio;
pub mod widgets;
pub mod ymap;
pub mod ytyp;

use cw_render::egui;
use glam::Vec3;

use super::items::{ItemRef, ItemValue};
use super::model::{FileId, ProjectEntry};

/// Something a panel asks the window to do.
#[derive(Clone, Debug)]
pub enum Action {
    /// Delete an item (the panel's "Delete ..." button).
    Delete(ItemRef),
    /// Move the world camera to a position ("Go to").
    GoTo(Vec3),
    /// Show the archetype of an entity ("Edit Archetype...").
    EditArchetype(u32),
    /// Add a new entity to an MLO archetype (`NewMloEntity`), optionally in a room / entity set.
    NewMloEntity {
        /// Ytyp file.
        file: FileId,
        /// Archetype index.
        archetype: usize,
    },
    /// Recalculate the current ymap's flags.
    CalcYmapFlags(FileId),
    /// Recalculate the current ymap's extents.
    CalcYmapExtents(FileId),
    /// Replace the geometry of an occlude model (`YmapOccludeModel.BuildData`): the triangle
    /// editor of the occlude model panel sends the rebuilt vertices and byte indices.
    OccludeGeometry {
        /// The occlude model.
        item: ItemRef,
        /// New vertices.
        verts: Vec<Vec3>,
        /// New indices (3 per triangle).
        inds: Vec<u8>,
    },
    /// Status line message.
    Status(String),
}

/// Context for item panels.
pub struct PanelCtx<'a> {
    /// The item being edited.
    pub item: ItemRef,
    /// Requested actions.
    pub actions: &'a mut Vec<Action>,
    /// Decoded geometry when the item is an occlude model.
    pub occlude: Option<cw_meta::ymap::OccludeModelData>,
}

/// Show the edit panel of an item; returns true when the value changed.
pub fn item_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, v: &mut ItemValue) -> bool {
    match v {
        ItemValue::Entity(e) => ymap::entity_panel(ui, cx, e),
        ItemValue::CarGen(c) => ymap::cargen_panel(ui, cx, c),
        ItemValue::LodLight(l) => ymap::lod_light_panel(ui, cx, l),
        ItemValue::BoxOccluder(b) => ymap::box_occluder_panel(ui, cx, b),
        ItemValue::OccludeModel(m) => ymap::occlude_model_panel(ui, cx, m),
        ItemValue::GrassBatch(g) => ymap::grass_panel(ui, cx, g),
        ItemValue::TimeCycleModifier(t) => ymap::tcmod_panel(ui, cx, t),
        ItemValue::Archetype(a) => ytyp::archetype_panel(ui, cx, a),
        ItemValue::MloEntity(e) => ytyp::mlo_entity_panel(ui, cx, e),
        ItemValue::MloRoom(r) => ytyp::mlo_room_panel(ui, cx, r),
        ItemValue::MloPortal(p) => ytyp::mlo_portal_panel(ui, cx, p),
        ItemValue::MloEntitySet(s) => ytyp::mlo_entity_set_panel(ui, cx, s),
        ItemValue::YndNode(n) => paths::ynd_node_panel(ui, cx, n),
        ItemValue::YnvPoly(p) => paths::ynv_poly_panel(ui, cx, p),
        ItemValue::YnvPoint(p) => paths::ynv_point_panel(ui, cx, p),
        ItemValue::YnvPortal(p) => paths::ynv_portal_panel(ui, cx, p),
        ItemValue::TrainNode(n) => paths::train_node_panel(ui, cx, n),
        ItemValue::Bounds(b) => other::bounds_panel(ui, cx, b),
        ItemValue::BoundVertex(v) => other::bound_vertex_panel(ui, cx, v),
        ItemValue::BoundPoly(p) => other::bound_poly_panel(ui, cx, p),
        ItemValue::ScenarioPoint(p) => scenario_audio::scenario_point_panel(ui, cx, p),
        ItemValue::ScenarioNode(n) => scenario_audio::scenario_node_panel(ui, cx, n),
        ItemValue::ScenarioEdge(e) => scenario_audio::scenario_edge_panel(ui, cx, e),
        ItemValue::ScenarioCluster(c) => scenario_audio::scenario_cluster_panel(ui, cx, c),
        ItemValue::ScenarioEntity(e) => scenario_audio::scenario_entity_panel(ui, cx, e),
        ItemValue::AudioItem(d) => scenario_audio::audio_item_panel(ui, cx, d),
    }
}

/// Context for file panels.
pub struct FileCtx<'a> {
    /// Project relative path of the file.
    pub project_path: String,
    /// Requested actions.
    pub actions: &'a mut Vec<Action>,
}

/// Show the edit panel of a file; returns true when it changed.
pub fn file_panel(ui: &mut egui::Ui, cx: &mut FileCtx<'_>, e: &mut ProjectEntry) -> bool {
    use super::model::FileData;
    let id = e.id;
    let path = e.path.display().to_string();
    let name = e.name.clone();
    match &mut e.data {
        FileData::Ymap(y) => ymap::ymap_panel(ui, cx, id, &name, &path, y),
        FileData::Ytyp(y) => ytyp::ytyp_panel(ui, cx, &name, &path, y),
        FileData::Ynd(y) => paths::ynd_panel(ui, cx, &path, y),
        FileData::Ynv(y) => paths::ynv_panel(ui, cx, &path, y),
        FileData::Trains(t) => paths::train_track_panel(ui, cx, &path, t),
        FileData::Ybn(b) => other::ybn_panel(ui, cx, &path, b),
        FileData::Scenario(s) => scenario_audio::scenario_file_panel(ui, cx, &path, s),
        FileData::AudioRel(r) => scenario_audio::rel_file_panel(ui, cx, &path, r),
        FileData::Raw(bytes) => {
            other::raw_file_panel(ui, cx, e.kind, &name, &path, bytes);
            false
        }
        FileData::Unloaded => {
            ui.colored_label(
                egui::Color32::LIGHT_RED,
                e.error.clone().unwrap_or_else(|| "File not loaded".into()),
            );
            ui.label(format!("File location: {path}"));
            false
        }
    }
}

/// Standard button row with Delete / Add to Project / Go to.
pub fn item_buttons(
    ui: &mut egui::Ui,
    cx: &mut PanelCtx<'_>,
    delete_label: &str,
    goto: Option<Vec3>,
) {
    ui.horizontal(|ui| {
        if let Some(p) = goto
            && ui.button("Go to").clicked()
        {
            cx.actions.push(Action::GoTo(p));
        }
        if ui.button(delete_label).clicked() {
            cx.actions.push(Action::Delete(cx.item));
        }
        ui.add_enabled(false, egui::Button::new("Add to Project"))
            .on_disabled_hover_text("Already in the project");
    });
}
