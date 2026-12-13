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
        return vis;
    };
    cache.set_project_archetypes(o.archetypes.clone());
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
        let (drawable, pending) = match cache.try_get_drawable(&arch) {
            LoadState::Loaded(d) => (Some(d), false),
            LoadState::Pending => (None, true),
            _ => (None, false),
        };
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

/// World hook: add the project's lines (paths, tracks, selection) to the scene.
pub fn draw(scene: &mut Scene) {
    let Some(o) = OVERLAY.read().clone() else {
        return;
    };
    for (a, b, c) in &o.lines {
        scene.add_line(*a, *b, *c);
    }
}
