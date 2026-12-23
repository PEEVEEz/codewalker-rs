//! Project items in the world view (`ProjectForm.GetVisibleYmaps` and friends): the project
//! window publishes a snapshot of what to draw, and the world view calls [`apply`] / [`draw`]
//! from its scene build. Project ymaps replace the game's ymaps of the same name; the options
//! "Render GTAV Map" and "Render Project Items" are honoured.
//!
//! The snapshot is shared through a global so the world view only needs two one-line hooks.
//! The world view also hands back its [`GameFileCache`] and camera, which the project window
//! uses for archetype lookups and spawn positions (`GetSpawnPos`).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cw_render::Scene;
use cw_world::{GameFileCache, LoadState, LodLevel, VisibleEntity};
use glam::{Mat4, Vec3};
use parking_lot::{Mutex, RwLock};

/// An entity of a project ymap to draw.
#[derive(Clone, Debug)]
pub struct OverlayEntity {
    /// Archetype hash.
    pub archetype: u32,
    /// World matrix.
    pub matrix: Mat4,
    /// Entity LOD distance (0 = use the archetype's).
    pub lod_dist: f32,
    /// Raw LOD level.
    pub lod_level: i32,
    /// Name hash of the project ymap.
    pub ymap_hash: u32,
    /// Index in the ymap's entity list.
    pub index: usize,
    /// For an MLO instance: the entity sets it shows (its rooms' entities are drawn).
    pub mlo_sets: Option<Vec<u32>>,
}

/// What the world view should draw for the project.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    /// Entities of the project ymaps.
    pub entities: Vec<OverlayEntity>,
    /// Game ymaps replaced by project ymaps (name hashes).
    pub hidden_ymaps: HashSet<u32>,
    /// "Render GTAV Map" unchecked: hide all game entities.
    pub hide_gtav_map: bool,
    /// Extra lines (path nodes, train tracks, car generators, selection box).
    pub lines: Vec<(Vec3, Vec3, [u8; 4])>,
    /// Positions of the distant lights of the project ymaps (by ymap name hash): the world view
    /// moves the LOD light sprites of the game ymap of the same name there.
    pub lod_light_positions: std::collections::HashMap<u32, Arc<Vec<Vec3>>>,
    /// Scenario regions and audio placements of the project files (world overlays and picking).
    pub world_items: crate::world::project_items::ProjectWorldItems,
    /// Archetypes of the project's ytyp files: the world uses them instead of the game's of the
    /// same hash (`GameFileCache.AddProjectArchetype`), so edits of interiors show.
    pub archetypes: Vec<Arc<cw_world::archetype::Archetype>>,
    /// Model and texture files of the project: the world uses them instead of the game's of the
    /// same name (`GameFileCache.AddProjectFile`).
    pub files: Vec<(cw_world::FileKind, u32, cw_world::CachedFile)>,
}

static OVERLAY: RwLock<Option<Arc<Overlay>>> = RwLock::new(None);
static CACHE: RwLock<Option<Arc<GameFileCache>>> = RwLock::new(None);
static CAMERA: Mutex<(Vec3, Vec3)> = Mutex::new((Vec3::ZERO, Vec3::Y));
static OPEN_REQUEST: AtomicBool = AtomicBool::new(false);

/// Publish a new overlay (or clear it with `None`).
pub fn publish(o: Option<Overlay>) {
    *OVERLAY.write() = o.map(Arc::new);
}

/// The overlay the project last published (for the world overlays of scenarios and audio).
pub fn current() -> Option<Arc<Overlay>> {
    OVERLAY.read().clone()
}

/// The world's game file cache, once the world view has loaded.
pub fn cache() -> Option<Arc<GameFileCache>> {
    CACHE.read().clone()
}

/// Last world camera position and view direction.
pub fn camera() -> (Vec3, Vec3) {
    *CAMERA.lock()
}

/// Take a pending open request.
pub fn take_open_request() -> bool {
    OPEN_REQUEST.swap(false, Ordering::Relaxed)
}

fn lod_level(v: i32) -> LodLevel {
    match v {
        0 => LodLevel::Hd,
        1 => LodLevel::Lod,
        2 => LodLevel::Slod1,
        3 => LodLevel::Slod2,
        4 => LodLevel::Slod3,
        6 => LodLevel::Slod4,
        _ => LodLevel::OrphanHd,
    }
}

/// World hook: filter the game's visible entities and add the project's. Also records the
/// cache and camera for the project window. `camera_dir` is the view direction.
pub fn apply(
    cache: &Arc<GameFileCache>,
    camera_pos: Vec3,
    camera_dir: Vec3,
    lod_mult: f32,
    mut vis: Vec<VisibleEntity>,
) -> Vec<VisibleEntity> {
    {
        let mut c = CACHE.write();
        if !c.as_ref().is_some_and(|x| Arc::ptr_eq(x, cache)) {
            *c = Some(cache.clone());
        }
    }
    *CAMERA.lock() = (camera_pos, camera_dir);
    let Some(o) = OVERLAY.read().clone() else {
        cache.set_project_archetypes(Vec::new());
        cache.set_project_files(Vec::new());
        return vis;
    };
    cache.set_project_archetypes(o.archetypes.clone());
    cache.set_project_files(o.files.clone());
    if o.hide_gtav_map {
        vis.clear();
    } else if !o.hidden_ymaps.is_empty() {
        vis.retain(|e| !o.hidden_ymaps.contains(&e.ymap_hash));
    }
    for e in &o.entities {
        let Some(arch) = cache.archetype(e.archetype) else {
            continue;
        };
        let pos = e.matrix.w_axis.truncate();
        let dist = pos.distance(camera_pos);
        let ld = if e.lod_dist > 0.0 {
            e.lod_dist
        } else {
            arch.lod_dist()
        };
        if dist > ld * lod_mult.max(0.01) {
            continue;
        }
        // an interior: its rooms' entities (`MloInstanceData`)
        if let (Some(sets), Some(mlo)) = (&e.mlo_sets, arch.mlo()) {
            let (_, rot, pos) = e.matrix.to_scale_rotation_translation();
            for c in cw_world::interior_entities(cache, mlo, pos, rot, sets) {
                let (drawable, pending) = drawable_state(cache, &c.archetype);
                vis.push(VisibleEntity {
                    archetype_hash: c.archetype.hash,
                    archetype: c.archetype,
                    world_matrix: c.matrix,
                    lod_level: c.lod_level,
                    drawable,
                    drawable_pending: pending,
                    ymap_hash: e.ymap_hash,
                    entity_index: e.index,
                    interior_index: Some(c.index),
                    distance: c.position.distance(camera_pos),
                    bs_center: c.bs_center,
                    bs_radius: c.bs_radius,
                });
            }
            continue;
        }
        let (drawable, pending) = drawable_state(cache, &arch);
        let (scale, _, _) = e.matrix.to_scale_rotation_translation();
        let bs_center = e.matrix.transform_point3(arch.bs_centre());
        vis.push(VisibleEntity {
            archetype_hash: e.archetype,
            archetype: arch.clone(),
            world_matrix: e.matrix,
            lod_level: lod_level(e.lod_level),
            drawable,
            drawable_pending: pending,
            ymap_hash: e.ymap_hash,
            entity_index: e.index,
            interior_index: None,
            distance: dist,
            bs_center,
            bs_radius: arch.bs_radius() * scale.max_element(),
        });
    }
    vis
}

fn drawable_state(
    cache: &GameFileCache,
    arch: &cw_world::archetype::Archetype,
) -> (Option<cw_world::DrawableRef>, bool) {
    match cache.try_get_drawable(arch) {
        LoadState::Loaded(d) => (Some(d), false),
        LoadState::Pending => (None, true),
        _ => (None, false),
    }
}

/// World hook: add the project's lines (paths, tracks, selection) to the scene.
pub fn draw(scene: &mut Scene) {
    let Some(o) = OVERLAY.read().clone() else {
        return;
    };
    for (a, b, c) in &o.lines {
        scene.add_line(*a, *b, *c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::cwproj::ProjectFileKind;
    use crate::project::model::{Project, parse_file};

    /// A whole MLO resource (ymap + ytyp + models + textures) imported into a project shows its
    /// interior in the world with the project's models (`MLO_DIR` = the resource's stream folder).
    #[test]
    #[ignore = "needs GTA_FOLDER and MLO_DIR"]
    fn imported_interior_is_drawn_with_the_project_models() {
        let (Ok(folder), Ok(dir)) = (std::env::var("GTA_FOLDER"), std::env::var("MLO_DIR")) else {
            eprintln!("GTA_FOLDER / MLO_DIR not set");
            return;
        };
        let keys = std::env::var("CW_KEYS").ok().map(std::path::PathBuf::from);
        cw_crypto::GtaKeys::load_for_game(&folder, false, keys.as_deref()).expect("keys");
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf =
            Arc::new(cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf"));
        let cache = Arc::new(GameFileCache::new(rpf, cw_world::CacheOptions::default()));
        cache.init(|_| {});

        let mut p = Project::default();
        for f in std::fs::read_dir(&dir).expect("MLO_DIR") {
            let path = f.expect("entry").path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let kind = match path.extension().map(|e| e.to_string_lossy().to_lowercase()) {
                Some(e) if e == "ymap" => ProjectFileKind::Ymap,
                Some(e) if e == "ytyp" => ProjectFileKind::Ytyp,
                Some(e) if e == "ydr" => ProjectFileKind::Ydr,
                Some(e) if e == "ydd" => ProjectFileKind::Ydd,
                Some(e) if e == "yft" => ProjectFileKind::Yft,
                Some(e) if e == "ytd" => ProjectFileKind::Ytd,
                _ => continue,
            };
            let data = parse_file(kind, &name, std::fs::read(&path).unwrap()).expect(&name);
            p.add_entry(kind, name, path, data);
        }
        let o = crate::project::tools::build_overlay(&p, true, true, None, Some(&cache));
        assert!(
            !o.files.is_empty(),
            "the models and textures are handed to the world"
        );
        let mlo = o
            .entities
            .iter()
            .find(|e| e.mlo_sets.is_some())
            .expect("an MLO instance");
        let at = mlo.matrix.w_axis.truncate();
        publish(Some(o.clone()));
        let mut vis = Vec::new();
        for _ in 0..500 {
            vis = apply(&cache, at + Vec3::Z * 3.0, Vec3::Y, 1.0, Vec::new());
            if !vis.iter().any(|v| v.drawable_pending) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            cache.begin_frame();
        }
        publish(None);

        let inside: Vec<_> = vis.iter().filter(|v| v.interior_index.is_some()).collect();
        let drawn = inside.iter().filter(|v| v.drawable.is_some()).count();
        for v in &inside {
            println!(
                "{:<32} {}",
                cw_world::search::name_of(v.archetype_hash),
                if v.drawable.is_some() {
                    "drawn"
                } else {
                    "no model"
                }
            );
        }
        println!("{drawn} of {} interior entities have a model", inside.len());
        assert!(!inside.is_empty(), "the interior's entities are added");
        assert!(drawn * 2 >= inside.len(), "most have a model");
        // the project's textures are found for its models
        for (kind, hash, _) in &o.files {
            if *kind == cw_world::FileKind::Ytd {
                assert!(matches!(cache.request_ytd(*hash), LoadState::Loaded(_)));
            }
        }
    }
}
