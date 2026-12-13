//! Edits made in the world view that the project handles without an [`ItemKind`] of its own, and
//! the game files that must join the project first (`ProjectForm.OnWorldAudioPlacementModified`,
//! `OnWorldLodLightModified`, ...):
//!
//! * audio zones, rules and emitters: the game's `.dat151.rel` joins the project, the item then
//!   moves through the normal item path (`ItemKind::AudioItem`);
//! * scenario points and chaining nodes: the game's region `.ymt` joins the project;
//! * LOD lights: the lights ymap and its distant lights parent join the project, the position
//!   is stored in the parent (`YmapLODLight.SetPosition`), recorded as a file step for undo;
//! * entity extensions: the offset position inside the extension's meta block of the project
//!   ymap, recorded as a file step for undo;
//! * water quads, calming quads and wave quads have no project file (CodeWalker has none
//!   either): the move only lives in the world view.

use cw_formats::rel::RelFile;
use cw_world::scenarios::ScenarioYmt;
use glam::Vec3;

use super::cwproj::ProjectFileKind;
use super::items::{ItemKind, ItemRef, ItemValue};
use super::model::FileData;
use super::undo;
use super::{ProjectWindow, Sel, overlay, wsel};
use crate::world::project_items::{
    audio_file_hash, game_audio_file, game_region_def, game_region_xml, manifest,
};

type W = wsel::ItemRef;

/// Offset of `offsetPosition` inside the data of an extension structure.
const EXT_OFFSET_POSITION: usize = 16;

/// Name of the project file for a game scenario region (`alta.ymt`).
fn region_file_name(def_name: &str) -> String {
    let last = def_name.rsplit('/').next().unwrap_or(def_name);
    format!("{}.ymt", last.to_ascii_lowercase())
}

/// Write `offsetPosition` of the extension `ext` of the entity `index` (raw meta data of the
/// ymap). Returns false when the extension cannot be found.
pub fn set_entity_extension_offset(
    y: &mut cw_meta::YmapFile,
    index: usize,
    ext: usize,
    offset: Vec3,
) -> bool {
    let Some(ent) = y.all_entities.get(index) else {
        return false;
    };
    let Some(r) = ent.extensions.get(ext) else {
        return false;
    };
    let (block, base) = (r.pointer.block_id() as usize, r.pointer.offset() as usize);
    let Some(b) = block
        .checked_sub(1)
        .and_then(|i| y.meta.data_blocks.get_mut(i))
    else {
        return false;
    };
    let at = base + EXT_OFFSET_POSITION;
    let Some(dst) = b.data.get_mut(at..at + 12) else {
        return false;
    };
    for (i, v) in offset.to_array().iter().enumerate() {
        dst[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    true
}

impl ProjectWindow {
    /// Add the game file a world item belongs to, when the project does not have it yet.
    pub(super) fn ensure_world_item_file(&mut self, item: &W) {
        match item {
            W::Audio { file, .. } => self.add_game_audio(*file),
            W::TrainNode { track, .. } => self.add_game_train(*track),
            W::NavPoint { cell, .. } | W::NavPoly { cell, .. } | W::NavPortal { cell, .. } => {
                self.add_game_navmesh(*cell)
            }
            W::CollisionPoly { ybn, .. }
            | W::CollisionVertex { ybn, .. }
            | W::CollisionBounds { ybn, .. } => self.add_game_ybn(*ybn),
            W::ScenarioPoint { region, .. }
            | W::ScenarioEntityPoint { region, .. }
            | W::ScenarioNode { region, .. } => self.add_game_scenario(*region),
            _ => {}
        }
    }

    /// The game's train track `track` joins the project as its node file (`trainsN.dat`).
    fn add_game_train(&mut self, track: usize) {
        let Some(name) = super::game_train_file(track) else {
            return;
        };
        let present = self.project.as_ref().is_some_and(|p| {
            p.files
                .iter()
                .any(|e| e.kind == ProjectFileKind::Trains && e.name.eq_ignore_ascii_case(&name))
        });
        if present {
            return;
        }
        let Some(game) = crate::world::project_items::game_trains() else {
            return;
        };
        let Some(t) = game.tracks.get(track) else {
            return;
        };
        let data = super::trains::TrainTrack {
            filename: name.clone(),
            train_config_name: t.train_config_name.clone(),
            is_ping_pong_track: t.is_ping_pong_track,
            stops_at_stations: t.stops_at_stations,
            mp_stops_at_stations: t.mp_stops_at_stations,
            speed: t.speed,
            braking_dist: t.braking_dist,
            nodes: t
                .nodes
                .iter()
                .map(|n| super::trains::TrainNode {
                    position: n.position,
                    node_type: n.node_type,
                })
                .collect(),
        };
        let p = self.ensure_project();
        let path = p.file.full_path(&name);
        if let Some(id) = p.add_entry(
            ProjectFileKind::Trains,
            name.clone(),
            path,
            FileData::Trains(Box::new(data)),
        ) {
            p.set_changed(id);
            self.current.insert(ProjectFileKind::Trains, id);
            self.status = format!("Added {name} to the project");
        }
        self.dirty = true;
    }

    /// The game's navmesh of a grid cell joins the project (`navmesh[x][y].ynv`).
    fn add_game_navmesh(&mut self, cell: (i32, i32)) {
        let present = self
            .project
            .as_ref()
            .is_some_and(|p| p.files.iter().any(|e| super::ynv_cell(e) == Some(cell)));
        if present {
            return;
        }
        let Some(f) = crate::world::project_items::game_ynv(cell) else {
            return;
        };
        let name = format!("navmesh[{}][{}].ynv", cell.0, cell.1);
        let p = self.ensure_project();
        let path = p.file.full_path(&name);
        if let Some(id) = p.add_entry(
            ProjectFileKind::Ynv,
            name.clone(),
            path,
            FileData::Ynv(Box::new((*f).clone())),
        ) {
            p.set_changed(id);
            self.current.insert(ProjectFileKind::Ynv, id);
            self.status = format!("Added {name} to the project");
        }
        self.dirty = true;
    }

    fn add_game_audio(&mut self, hash: u32) {
        let present = self.project.as_ref().is_some_and(|p| {
            p.files
                .iter()
                .any(|e| e.kind == ProjectFileKind::AudioRel && audio_file_hash(&e.name) == hash)
        });
        if present {
            return;
        }
        let Some(cache) = overlay::cache() else {
            return;
        };
        let Some((name, data)) = game_audio_file(cache.rpf(), hash, cache.options().enable_dlc)
        else {
            self.status = "Could not find the audio file".into();
            return;
        };
        let rel = match RelFile::from_bytes(&data, &name) {
            Ok(r) => r,
            Err(e) => {
                self.status = format!("Could not load {name}: {e}");
                return;
            }
        };
        let p = self.ensure_project();
        let path = p.file.full_path(&name);
        if let Some(id) = p.add_entry(
            ProjectFileKind::AudioRel,
            name.clone(),
            path,
            FileData::AudioRel(Box::new(rel)),
        ) {
            p.set_changed(id);
            self.current.insert(ProjectFileKind::AudioRel, id);
            self.status = format!("Added {name} to the project");
        }
        self.dirty = true;
    }

    fn add_game_scenario(&mut self, hash: u32) {
        let Some(cache) = overlay::cache() else {
            return;
        };
        manifest(cache.rpf());
        let Some(def) = game_region_def(hash) else {
            return;
        };
        let name = region_file_name(&def.name);
        let present = self
            .project
            .as_ref()
            .is_some_and(|p| p.files.iter().any(|e| e.name.eq_ignore_ascii_case(&name)));
        if present {
            return;
        }
        let Some(xml) = game_region_xml(cache.rpf(), &def, cache.options().enable_dlc) else {
            self.status = "Could not load the scenario file".into();
            return;
        };
        let y = match ScenarioYmt::from_xml(&xml) {
            Ok(y) => y,
            Err(e) => {
                self.status = format!("Could not read {name}: {e}");
                return;
            }
        };
        let p = self.ensure_project();
        let path = p.file.full_path(&name);
        if let Some(id) = p.add_entry(
            ProjectFileKind::Scenario,
            name.clone(),
            path,
            FileData::Scenario(Box::new(y)),
        ) {
            p.set_changed(id);
            self.current.insert(ProjectFileKind::Scenario, id);
            self.status = format!("Added {name} to the project");
        }
        self.dirty = true;
    }

    /// A finished world edit of an item without an [`ItemKind`]. Returns true when the edit was
    /// handled (also when it is only kept in the world view).
    pub(super) fn apply_extra_world_edit(&mut self, ed: &wsel::TransformEdit) -> bool {
        match &ed.item {
            W::LodLight { ymap, index } => {
                self.move_lod_light(*ymap, *index, ed.after.position);
                true
            }
            W::EntityExt { ymap, index, ext } => {
                self.move_entity_extension(*ymap, *index, *ext, ed.after.position);
                true
            }
            W::WaterQuad { .. } | W::CalmingQuad { .. } | W::WaveQuad { .. } => true,
            W::ScenarioPoint { .. } | W::ScenarioEntityPoint { .. } => {
                self.move_scenario_extra(&ed.item, &ed.after)
            }
            _ => false,
        }
    }

    /// The project's scenario file for the world region `region`.
    fn scenario_file(&self, region: u32) -> Option<super::model::FileId> {
        self.project.as_ref()?.files.iter().find_map(|e| {
            (e.kind == ProjectFileKind::Scenario
                && crate::world::project_items::region_hash_for_stem(&e.stem()) == region)
                .then_some(e.id)
        })
    }

    /// Move a scenario point that is not one of the plain points: a point of a cluster
    /// (`ScenarioNode.ClusterMyPoint`) or of an entity override (`ScenarioNode.EntityPoint`,
    /// whose position is the entity position plus the offset). The scenario file joins the
    /// project first; undo records the whole cluster / override. Returns false for a plain
    /// point, which the normal item path moves.
    fn move_scenario_extra(&mut self, item: &W, after: &wsel::Transform) -> bool {
        let region = match item {
            W::ScenarioPoint { region, .. } | W::ScenarioEntityPoint { region, .. } => *region,
            _ => return false,
        };
        self.ensure_world_item_file(item);
        let Some(file) = self.scenario_file(region) else {
            // no file to edit: only plain points could be handled elsewhere
            return matches!(item, W::ScenarioEntityPoint { .. });
        };
        let Some(p) = &mut self.project else {
            return true;
        };
        let Some(y) = p.entry(file).and_then(|e| e.data.scenario()) else {
            return true;
        };
        let (r, value, label) = match *item {
            W::ScenarioPoint { point, .. } => {
                let Some((ci, pi)) = y.cluster_point_index(point) else {
                    return false;
                };
                let mut c = y.clusters[ci].clone();
                c.points[pi].position = after.position;
                c.points[pi].direction = after.rotation.to_euler(glam::EulerRot::ZYX).0;
                (
                    ItemRef {
                        file,
                        kind: ItemKind::ScenarioCluster,
                        index: ci,
                    },
                    ItemValue::ScenarioCluster(Box::new(c)),
                    "Move ScenarioPoint",
                )
            }
            W::ScenarioEntityPoint { entity, point, .. } => {
                let Some(e) = y.entity_overrides.get(entity) else {
                    return true;
                };
                if point >= e.points.len() {
                    return true;
                }
                let mut e = e.clone();
                let q = after.rotation;
                e.points[point].offset_position = after.position - e.position;
                e.points[point].offset_rotation = glam::Vec4::new(q.x, q.y, q.z, q.w);
                (
                    ItemRef {
                        file,
                        kind: ItemKind::ScenarioEntity,
                        index: entity,
                    },
                    ItemValue::ScenarioEntity(Box::new(e)),
                    "Move ScenarioEntityPoint",
                )
            }
            _ => return false,
        };
        if undo::do_set(p, &mut self.undo, label, r, value, 0.0, false) {
            self.dirty = true;
            self.select(Sel::Item(r));
            // the world drove this change: do not send it back
            self.last_proj_sel = self.sel;
            self.status = label.into();
        }
        true
    }

    pub(super) fn ymap_missing(&self, hash: u32) -> bool {
        hash != 0
            && self
                .project
                .as_ref()
                .is_some_and(|p| p.ymap_by_name_hash(hash).is_none())
    }

    /// The lights ymap and its distant lights parent join the project (`AddLodLightToProject`).
    pub(super) fn ensure_lod_light_files(&mut self, child: u32) {
        if self.ymap_missing(child) {
            self.add_game_ymap(child);
        }
        let parent = self
            .project
            .as_ref()
            .and_then(|p| p.ymap_by_name_hash(child))
            .and_then(|e| e.data.ymap())
            .map_or(0, |y| y.cmap_data.parent);
        if self.ymap_missing(parent) {
            self.add_game_ymap(parent);
        }
    }

    /// `YmapLODLight.SetPosition`: the position lives in the distant lights ymap (the parent of
    /// the lights ymap). Both ymaps join the project like in `OnWorldLodLightModified`.
    fn move_lod_light(&mut self, child: u32, index: usize, pos: Vec3) {
        if self.ymap_missing(child) {
            self.add_game_ymap(child);
        }
        let Some(child_entry) = self
            .project
            .as_ref()
            .and_then(|p| p.ymap_by_name_hash(child))
        else {
            return;
        };
        let child_id = child_entry.id;
        let parent = child_entry.data.ymap().map_or(0, |y| y.cmap_data.parent);
        if self.ymap_missing(parent) {
            self.add_game_ymap(parent);
        }
        let Some(p) = &mut self.project else { return };
        let Some(parent_id) = p.ymap_by_name_hash(parent).map(|e| e.id) else {
            self.status = "The LOD light has no distant lights ymap".into();
            return;
        };
        let done = undo::do_file_op(p, &mut self.undo, "Move LodLight", parent_id, |d| {
            let Some(y) = d.ymap_mut() else { return false };
            match y.distant_lod_light_positions.get_mut(index) {
                Some(v) if *v != pos => {
                    *v = pos;
                    true
                }
                _ => false,
            }
        });
        if done {
            self.select(Sel::Item(ItemRef {
                file: child_id,
                kind: ItemKind::LodLight,
                index,
            }));
            // the world drove this change: do not send it back
            self.last_proj_sel = self.sel;
            self.status = "Move LodLight".into();
        }
    }

    /// Move an entity extension: the offset position is rewritten in the meta block of the
    /// project ymap (the ymap writer copies the extension blocks from there).
    fn move_entity_extension(&mut self, ymap: u32, index: usize, ext: usize, pos: Vec3) {
        if self.ymap_missing(ymap) {
            self.add_game_ymap(ymap);
        }
        let Some(p) = &mut self.project else { return };
        let Some(entry) = p.ymap_by_name_hash(ymap) else {
            return;
        };
        let id = entry.id;
        let Some(ent) = entry.data.ymap().and_then(|y| y.all_entities.get(index)) else {
            return;
        };
        let offset = super::tools::entity_matrix(ent)
            .inverse()
            .transform_point3(pos);
        let done = undo::do_file_op(p, &mut self.undo, "Move Entity Extension", id, |d| {
            d.ymap_mut()
                .is_some_and(|y| set_entity_extension_offset(y, index, ext, offset))
        });
        if done {
            self.select(Sel::Item(ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index,
            }));
            // keep the extension selected in the world
            self.last_proj_sel = self.sel;
            self.status = "Move Entity Extension".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_meta::meta::{ExtensionRef, MetaDataBlock};

    const SCENARIO: &str = r#"<?xml version="1.0"?><CScenarioPointRegion>
 <Points><MyPoints itemType="CScenarioPoint"><Item>
   <iType value="0"/><vPositionAndDirection x="1" y="2" z="3" w="0.5"/></Item></MyPoints></Points>
 <Clusters itemType="CScenarioPointCluster"><Item><Points><MyPoints><Item>
   <iType value="0"/><vPositionAndDirection x="10" y="10" z="10" w="1"/></Item><Item>
   <iType value="0"/><vPositionAndDirection x="20" y="20" z="20" w="2"/></Item></MyPoints></Points>
  <ClusterSphere><centerAndRadius x="15" y="15" z="15" w="9"/></ClusterSphere></Item></Clusters>
 <EntityOverrides itemType="CScenarioEntityOverride"><Item>
   <EntityPosition x="100" y="200" z="300" />
   <EntityType>prop_chair</EntityType>
   <ScenarioPoints itemType="CExtensionDefSpawnPoint"><Item>
     <name /><offsetPosition x="1" y="2" z="3" /><offsetRotation x="0" y="0" z="0" w="1" />
   </Item></ScenarioPoints>
   <EntityMayNotAlwaysExist value="false" /><SpecificallyPreventArtPoints value="false" />
 </Item></EntityOverrides>
</CScenarioPointRegion>"#;

    fn window_with_scenario() -> (ProjectWindow, super::super::model::FileId, u32) {
        let mut w = ProjectWindow::default();
        let mut p = super::super::model::Project::new();
        let y = ScenarioYmt::from_xml(SCENARIO).unwrap();
        let id = p
            .add_entry(
                ProjectFileKind::Scenario,
                "alta.ymt".into(),
                std::path::PathBuf::new(),
                FileData::Scenario(Box::new(y)),
            )
            .unwrap();
        w.project = Some(p);
        (
            w,
            id,
            crate::world::project_items::region_hash_for_stem("alta"),
        )
    }

    fn edit(item: W, pos: Vec3, rot: glam::Quat) -> wsel::TransformEdit {
        let t = wsel::Transform {
            position: pos,
            rotation: rot,
            scale: Vec3::ONE,
        };
        wsel::TransformEdit {
            item,
            ymap: None,
            before: t,
            after: t,
            finished: true,
            step: None,
            history: wsel::EditHistory::New,
        }
    }

    #[test]
    fn cluster_points_move_through_the_project_with_undo() {
        let (mut w, id, region) = window_with_scenario();
        // world index 0 is the plain point, 1 and 2 the cluster points
        let item = W::ScenarioPoint { region, point: 2 };
        let ed = edit(
            item,
            Vec3::new(5.0, 6.0, 7.0),
            glam::Quat::from_rotation_z(0.75),
        );
        assert!(w.apply_extra_world_edit(&ed));
        let y = w
            .project
            .as_ref()
            .unwrap()
            .entry(id)
            .unwrap()
            .data
            .scenario()
            .unwrap();
        assert_eq!(y.clusters[0].points[1].position, Vec3::new(5.0, 6.0, 7.0));
        assert!((y.clusters[0].points[1].direction - 0.75).abs() < 1e-5);
        // the other points stay
        assert_eq!(y.clusters[0].points[0].position, Vec3::splat(10.0));
        assert_eq!(y.points[0].position, Vec3::new(1.0, 2.0, 3.0));
        assert!(w.project.as_ref().unwrap().entry(id).unwrap().has_changed);
        assert_eq!(w.undo.undo_label(), Some("Move ScenarioPoint"));
        // a region built from the project file has the point there
        let mut yy = y.clone();
        let r = yy
            .to_region(cw_world::scenarios::ScenarioRegionDef::default())
            .unwrap();
        assert_eq!(r.points[2].position, Vec3::new(5.0, 6.0, 7.0));

        w.undo_redo(false);
        let y = w
            .project
            .as_ref()
            .unwrap()
            .entry(id)
            .unwrap()
            .data
            .scenario()
            .unwrap();
        assert_eq!(y.clusters[0].points[1].position, Vec3::splat(20.0));
        w.undo_redo(true);
        let y = w
            .project
            .as_ref()
            .unwrap()
            .entry(id)
            .unwrap()
            .data
            .scenario()
            .unwrap();
        assert_eq!(y.clusters[0].points[1].position, Vec3::new(5.0, 6.0, 7.0));
    }

    #[test]
    fn plain_points_are_left_to_the_item_path() {
        let (mut w, _, region) = window_with_scenario();
        let ed = edit(
            W::ScenarioPoint { region, point: 0 },
            Vec3::ONE,
            glam::Quat::IDENTITY,
        );
        assert!(!w.apply_extra_world_edit(&ed));
        assert!(w.undo.undo_label().is_none());
    }

    #[test]
    fn entity_override_points_move_relative_to_their_entity() {
        let (mut w, id, region) = window_with_scenario();
        let item = W::ScenarioEntityPoint {
            region,
            entity: 0,
            point: 0,
        };
        let q = glam::Quat::from_rotation_z(1.0);
        let ed = edit(item, Vec3::new(110.0, 205.0, 310.0), q);
        assert!(w.apply_extra_world_edit(&ed));
        let y = w
            .project
            .as_ref()
            .unwrap()
            .entry(id)
            .unwrap()
            .data
            .scenario()
            .unwrap();
        let p = &y.entity_overrides[0].points[0];
        assert_eq!(p.offset_position, Vec3::new(10.0, 5.0, 10.0));
        assert!((p.offset_rotation.z - q.z).abs() < 1e-6);
        // the entity itself did not move
        assert_eq!(
            y.entity_overrides[0].position,
            Vec3::new(100.0, 200.0, 300.0)
        );
        assert_eq!(w.undo.undo_label(), Some("Move ScenarioEntityPoint"));
        w.undo_redo(false);
        let y = w
            .project
            .as_ref()
            .unwrap()
            .entry(id)
            .unwrap()
            .data
            .scenario()
            .unwrap();
        assert_eq!(
            y.entity_overrides[0].points[0].offset_position,
            Vec3::new(1.0, 2.0, 3.0)
        );
    }

    #[test]
    fn region_file_names_use_the_last_path_component() {
        assert_eq!(
            region_file_name("platform:/levels/gta5/scenario/ALTA"),
            "alta.ymt"
        );
        assert_eq!(region_file_name("myregion"), "myregion.ymt");
    }

    #[test]
    fn extension_offset_is_written_into_the_meta_block() {
        let mut y = cw_meta::YmapFile::default();
        y.meta.data_blocks.push(MetaDataBlock {
            data: vec![0u8; 64],
            ..Default::default()
        });
        let mut e = cw_meta::ymap::YmapEntity::default();
        e.extensions.push(ExtensionRef {
            name_hash: 1,
            pointer: cw_meta::MetaPointer::new(1, 8),
        });
        y.all_entities.push(e);
        assert!(set_entity_extension_offset(
            &mut y,
            0,
            0,
            Vec3::new(1.0, 2.0, 3.0)
        ));
        let info = crate::world::exts::ext_info(&y.meta, &y.all_entities[0].extensions[0]).unwrap();
        assert_eq!(info.offset, Vec3::new(1.0, 2.0, 3.0));
        // unknown extension / entity
        assert!(!set_entity_extension_offset(&mut y, 0, 5, Vec3::ZERO));
        assert!(!set_entity_extension_offset(&mut y, 3, 0, Vec3::ZERO));
    }
}
