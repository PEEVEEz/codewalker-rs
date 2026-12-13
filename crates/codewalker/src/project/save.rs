//! Saving project files (`SaveYmap`, `SaveYtyp`, `SaveYnd`, ...). The binary writers live in
//! other crates (cw-meta for ymap / ytyp, cw-formats for ynd / ynv, cw-resource for ybn); every
//! call goes through one small function here.

use std::path::Path;

use cw_formats::{YndFile, YnvFile};
use cw_meta::{YmapFile, YtypFile};
use cw_resource::bounds::Bounds;

use super::model::{FileData, ProjectEntry};

/// Ymap to RSC7 bytes (`YmapFile.Save`).
pub fn ymap_bytes(y: &YmapFile) -> Result<Vec<u8>, String> {
    y.to_resource_bytes()
        .map_err(|e| format!("ymap writer: {e}"))
}

/// Ytyp to RSC7 bytes (`YtypFile.Save`).
pub fn ytyp_bytes(y: &YtypFile) -> Result<Vec<u8>, String> {
    y.to_resource_bytes()
        .map_err(|e| format!("ytyp writer: {e}"))
}

/// Ynd to RSC7 bytes (`YndFile.Save`).
pub fn ynd_bytes(y: &YndFile) -> Result<Vec<u8>, String> {
    y.to_resource_bytes()
        .map_err(|e| format!("ynd writer: {e}"))
}

/// Ynv to RSC7 bytes (`YnvFile.Save`).
pub fn ynv_bytes(y: &YnvFile) -> Result<Vec<u8>, String> {
    let fitted;
    let y = if y.nav.sector_tree.is_some() {
        let mut c = y.clone();
        if c.fit_height_range() {
            fitted = c;
            &fitted
        } else {
            y
        }
    } else {
        y
    };
    y.to_resource_bytes()
        .map_err(|e| format!("ynv writer: {e}"))
}

/// Ybn to RSC7 bytes (`YbnFile.Save`).
pub fn ybn_bytes(b: &Bounds) -> Result<Vec<u8>, String> {
    b.to_resource_bytes()
        .map_err(|e| format!("ybn writer: {e}"))
}

/// Bytes to write for a project entry.
pub fn entry_bytes(e: &ProjectEntry) -> Result<Vec<u8>, String> {
    match &e.data {
        FileData::Ymap(y) => {
            let mut y = (**y).clone();
            super::ymaptools::set_ymap_name_from_file(&mut y, &e.name);
            ymap_bytes(&y)
        }
        FileData::Ytyp(y) => ytyp_bytes(y),
        FileData::Ybn(b) => ybn_bytes(b),
        FileData::Ynd(y) => ynd_bytes(y),
        FileData::Ynv(y) => ynv_bytes(y),
        FileData::Trains(t) => Ok(t.to_text().into_bytes()),
        FileData::Scenario(y) => (**y)
            .clone()
            .to_bytes()
            .map_err(|e| format!("scenario writer: {e}")),
        FileData::AudioRel(r) => r.to_bytes().map_err(|e| format!("rel writer: {e}")),
        FileData::Raw(b) => Ok(b.clone()),
        FileData::Unloaded => Err(format!("{} is not loaded", e.name)),
    }
}

/// Write an entry to `path` (or its current path) and clear its changed flag. On success the
/// entry's path and name follow the new location.
pub fn save_entry(e: &mut ProjectEntry, path: Option<&Path>) -> Result<(), String> {
    let target = match path {
        Some(p) => p.to_path_buf(),
        None if !e.path.as_os_str().is_empty() => e.path.clone(),
        None => return Err(format!("{} has no file path", e.name)),
    };
    let new_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| e.name.clone());
    let old_name = std::mem::replace(&mut e.name, new_name);
    let data = match entry_bytes(e) {
        Ok(d) => d,
        Err(x) => {
            e.name = old_name;
            return Err(x);
        }
    };
    if let Some(dir) = target.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir).map_err(|x| format!("{}: {x}", dir.display()))?;
    }
    std::fs::write(&target, data).map_err(|x| format!("{}: {x}", target.display()))?;
    if let FileData::Ymap(y) = &mut e.data {
        super::ymaptools::set_ymap_name_from_file(y, &e.name);
    }
    e.path = target;
    e.has_changed = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::cwproj::ProjectFileKind;
    use crate::project::items::{
        ItemKind, ItemRef, ItemValue, get_item, new_entity_def, ymap_entity,
    };
    use crate::project::model::Project;
    use crate::project::undo::{UndoStack, do_insert};
    use glam::Vec3;

    /// New project, new ymap with one entity, save everything, re-open from disk.
    #[test]
    fn save_and_reopen_project() {
        let dir = std::env::temp_dir().join(format!("cw_project_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let proj_path = dir.join("test.cwproj");

        let mut p = Project::new();
        p.file.filepath = proj_path.clone();
        let name = p.free_name(ProjectFileKind::Ymap, "map", "ymap");
        let id = p
            .add_entry(
                ProjectFileKind::Ymap,
                name.clone(),
                dir.join(&name),
                FileData::Ymap(Box::default()),
            )
            .unwrap();
        let mut undo = UndoStack::default();
        let def = new_entity_def(Vec3::new(10.0, 20.0, 30.0));
        let arch = def.archetype_name;
        do_insert(
            &mut p,
            &mut undo,
            "New Entity",
            ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index: 0,
            },
            ItemValue::Entity(Box::new(ymap_entity(def))),
        )
        .unwrap();
        save_entry(p.entry_mut(id).unwrap(), None).unwrap();
        p.save_project(None).unwrap();

        let (q, errors) = Project::open(&proj_path).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(q.files.len(), 1);
        let e = &q.files[0];
        assert_eq!(e.name, "map1.ymap");
        let r = ItemRef {
            file: e.id,
            kind: ItemKind::Entity,
            index: 0,
        };
        let Some(ItemValue::Entity(ent)) = get_item(&q, r) else {
            panic!("entity missing after reload")
        };
        assert_eq!(ent.def.archetype_name, arch);
        assert_eq!(ent.def.position, Vec3::new(10.0, 20.0, 30.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real game data (`GTA_FOLDER`): take a game ymap, add it to a project with a new entity,
    /// save through the writers, re-open the project and compare.
    #[test]
    #[ignore = "needs GTA_FOLDER"]
    fn real_game_ymap_project_round_trip() {
        use std::sync::Arc;
        let Ok(folder) = std::env::var("GTA_FOLDER") else {
            eprintln!("GTA_FOLDER not set");
            return;
        };
        cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf = Arc::new(
            cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init"),
        );
        let cache = Arc::new(cw_world::GameFileCache::new(rpf, Default::default()));
        cache.init(|_| {});
        let idx = cache.index();
        // a deterministic game ymap with entities
        let mut hashes: Vec<u32> = idx.ymap.keys().copied().collect();
        hashes.sort_unstable();
        let (hash, game) = hashes
            .iter()
            .find_map(|h| match cache.load_ymap(*h) {
                cw_world::LoadState::Loaded(y) if y.all_entities.len() > 20 => Some((*h, y)),
                _ => None,
            })
            .expect("a game ymap with entities");
        let name = format!("{}.ymap", cw_core::JenkIndex::global().name_or_hex(hash));
        println!("game ymap {name}: {} entities", game.all_entities.len());

        let dir = std::env::temp_dir().join(format!("cw_project_real_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let proj_path = dir.join("real.cwproj");
        let mut p = Project::new();
        p.file.filepath = proj_path.clone();
        let mut y = (*game).clone();
        crate::project::ymaptools::set_ymap_name_from_file(&mut y, &name);
        let id = p
            .add_entry(
                ProjectFileKind::Ymap,
                name.clone(),
                dir.join(&name),
                FileData::Ymap(Box::new(y)),
            )
            .unwrap();
        // new entity from a real archetype at the first entity's position
        let arch = game.all_entities[0].def.archetype_name;
        let pos = game.all_entities[0].def.position + Vec3::new(5.0, 0.0, 0.0);
        let mut def = new_entity_def(pos);
        def.archetype_name = arch;
        let mut undo = UndoStack::default();
        let r = do_insert(
            &mut p,
            &mut undo,
            "New Entity",
            ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index: usize::MAX,
            },
            ItemValue::Entity(Box::new(ymap_entity(def))),
        )
        .unwrap();
        let bounds = |h: u32| {
            let a = cache.archetype(h)?;
            Some(crate::project::ymaptools::ArchetypeBounds {
                bb_min: a.bb_min(),
                bb_max: a.bb_max(),
                bs_radius: a.bs_radius(),
                lod_dist: a.lod_dist(),
            })
        };
        if let Some(FileData::Ymap(y)) = p.entry_mut(id).map(|e| &mut e.data) {
            crate::project::ymaptools::calc_flags(y);
            crate::project::ymaptools::calc_extents(y, &bounds);
            crate::project::ymaptools::sync_cmap(y);
        }
        save_entry(p.entry_mut(id).unwrap(), None).unwrap();
        p.save_project(None).unwrap();
        println!(
            "saved {} ({} bytes)",
            dir.join(&name).display(),
            std::fs::metadata(dir.join(&name)).unwrap().len()
        );

        let (q, errors) = Project::open(&proj_path).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        let e = &q.files[0];
        let y2 = e.data.ymap().expect("ymap reloaded");
        assert_eq!(y2.all_entities.len(), game.all_entities.len() + 1);
        for (a, b) in game.all_entities.iter().zip(&y2.all_entities) {
            assert_eq!(a.def.archetype_name, b.def.archetype_name);
            assert_eq!(a.def.position, b.def.position);
            assert_eq!(a.def.rotation, b.def.rotation);
            assert_eq!(a.def.lod_dist, b.def.lod_dist);
        }
        let Some(ItemValue::Entity(ne)) = get_item(&q, ItemRef { file: e.id, ..r }) else {
            panic!("new entity missing")
        };
        assert_eq!(ne.def.archetype_name, arch);
        assert_eq!(ne.def.position, pos);
        assert_eq!(y2.car_generators.len(), game.car_generators.len());
        println!(
            "reloaded: {} entities, extents {:?}..{:?}",
            y2.all_entities.len(),
            y2.streaming_extents_min,
            y2.streaming_extents_max
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
