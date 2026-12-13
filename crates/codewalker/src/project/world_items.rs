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
use super::items::{ItemKind, ItemRef};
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
            W::ScenarioPoint { region, .. } | W::ScenarioNode { region, .. } => {
                self.add_game_scenario(*region)
            }
            _ => {}
        }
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
            _ => false,
        }
    }

    fn ymap_missing(&self, hash: u32) -> bool {
        hash != 0
            && self
                .project
                .as_ref()
                .is_some_and(|p| p.ymap_by_name_hash(hash).is_none())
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
