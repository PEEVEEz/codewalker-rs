//! World selection (port of `MapSelection.cs` and the selection code of `WorldForm`).
//!
//! * [`SelectionMode`]: what the mouse picks (the "Mode" combo box of the Selection tab).
//! * [`ItemRef`]: stable identity of a world item (which file it belongs to, which index).
//! * [`pick`]: ray picking per mode (per triangle for entities and collision, nearest node for
//!   paths / trains / scenarios, ...).
//! * [`SelectionState`]: hover, click / ctrl-click selection, the transform widget, in-memory
//!   edits and the transform deltas for the project window ([`TransformEdit`]).
//!
//! # Contract with the project window
//!
//! * [`SelectionState::selection`] gives the current [`Selection`] (every [`SelectedItem`]
//!   carries its [`ItemRef`], the ymap it belongs to and its current [`Transform`]).
//! * Every widget drag or panel edit appends a [`TransformEdit`] (`before` / `after`, `finished`
//!   on mouse release); the project window drains them with [`SelectionState::take_edits`].
//! * The project window can select items with [`SelectionState::select_refs`] and push its own
//!   changes into the view with [`SelectionState::set_transform`].

use std::collections::HashMap;
use std::sync::Arc;

use cw_core::JenkIndex;
use cw_render::{Aabb, Instance, ModelId, Ray, Scene};
use cw_resource::bounds::Bounds;
use cw_resource::drawable::DrawableBase;
use cw_world::collision::{CollisionMesh, collect_collision_tris_ids};
use cw_world::collision_edit as ce;
use cw_world::{DrawableRef, GameFileCache, VisibleEntity, World};
use glam::{Mat4, Quat, Vec3};

use super::overlays::{OverlayFrame, ymaps_near};
use super::widget::{TransformWidget, WidgetChange, WidgetMode, WidgetView};

// ------------------------------------------------------------------------- modes

/// The selection mode combo box (`MapSelectionMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SelectionMode {
    /// Entities (drawables).
    #[default]
    Entity,
    /// Entity extensions.
    EntityExtension,
    /// Archetype extensions.
    ArchetypeExtension,
    /// Time cycle modifiers.
    TimeCycleModifier,
    /// Car generators.
    CarGenerator,
    /// Grass batches.
    Grass,
    /// Water quads.
    WaterQuad,
    /// Water calming quads.
    CalmingQuad,
    /// Water wave quads.
    WaveQuad,
    /// Collision polygons.
    Collision,
    /// Nav mesh polygons and points.
    NavMesh,
    /// Path nodes.
    Path,
    /// Train track nodes.
    TrainTrack,
    /// LOD lights.
    LodLights,
    /// MLO instances.
    MloInstance,
    /// Scenario points and chain nodes.
    Scenario,
    /// Population zones.
    PopZone,
    /// Heightmap.
    Heightmap,
    /// Watermap.
    Watermap,
    /// Audio zones / emitters.
    Audio,
    /// Occluders.
    Occlusion,
}

impl SelectionMode {
    /// All modes in combo box order.
    pub const ALL: [SelectionMode; 21] = [
        SelectionMode::Entity,
        SelectionMode::EntityExtension,
        SelectionMode::ArchetypeExtension,
        SelectionMode::TimeCycleModifier,
        SelectionMode::CarGenerator,
        SelectionMode::Grass,
        SelectionMode::WaterQuad,
        SelectionMode::CalmingQuad,
        SelectionMode::WaveQuad,
        SelectionMode::Collision,
        SelectionMode::NavMesh,
        SelectionMode::Path,
        SelectionMode::TrainTrack,
        SelectionMode::LodLights,
        SelectionMode::MloInstance,
        SelectionMode::Scenario,
        SelectionMode::PopZone,
        SelectionMode::Heightmap,
        SelectionMode::Watermap,
        SelectionMode::Audio,
        SelectionMode::Occlusion,
    ];

    /// Name shown in the combo box.
    pub fn name(self) -> &'static str {
        match self {
            SelectionMode::Entity => "Entity",
            SelectionMode::EntityExtension => "Entity Extension",
            SelectionMode::ArchetypeExtension => "Archetype Extension",
            SelectionMode::TimeCycleModifier => "Time Cycle Modifier",
            SelectionMode::CarGenerator => "Car Generator",
            SelectionMode::Grass => "Grass",
            SelectionMode::WaterQuad => "Water Quad",
            SelectionMode::CalmingQuad => "Water Calming Quad",
            SelectionMode::WaveQuad => "Water Wave Quad",
            SelectionMode::Collision => "Collision",
            SelectionMode::NavMesh => "Nav Mesh",
            SelectionMode::Path => "Path",
            SelectionMode::TrainTrack => "Train Track",
            SelectionMode::LodLights => "LOD Light",
            SelectionMode::MloInstance => "Mlo Instance",
            SelectionMode::Scenario => "Scenario",
            SelectionMode::PopZone => "Pop Zone",
            SelectionMode::Heightmap => "Heightmap",
            SelectionMode::Watermap => "Watermap",
            SelectionMode::Audio => "Audio",
            SelectionMode::Occlusion => "Occlusion",
        }
    }

    /// True when picking in this mode is implemented.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn is_supported(self) -> bool {
        true
    }
}

// ------------------------------------------------------------------------- items

/// Stable identity of a world item.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ItemRef {
    /// An entity of a ymap (`index` into `YmapFile::all_entities`); `interior` is the index of
    /// the entity inside the MLO archetype when `index` is the MLO instance.
    Entity {
        /// Name hash of the ymap.
        ymap: u32,
        /// Entity index.
        index: usize,
        /// Entity index inside the MLO archetype.
        interior: Option<usize>,
    },
    /// A car generator.
    CarGen {
        /// Ymap name hash.
        ymap: u32,
        /// Index.
        index: usize,
    },
    /// A time cycle modifier.
    TimeCycleMod {
        /// Ymap name hash.
        ymap: u32,
        /// Index.
        index: usize,
    },
    /// A box occluder.
    BoxOccluder {
        /// Ymap name hash.
        ymap: u32,
        /// Index.
        index: usize,
    },
    /// A grass batch.
    GrassBatch {
        /// Ymap name hash.
        ymap: u32,
        /// Index.
        index: usize,
    },
    /// An MLO instance (entity index in the ymap).
    MloInstance {
        /// Ymap name hash.
        ymap: u32,
        /// Entity index.
        index: usize,
    },
    /// A collision polygon (`MapSelection.CollisionPoly`).
    CollisionPoly {
        /// Name hash of the ybn.
        ybn: u32,
        /// Bounds inside the ybn: 0 is the root, `i + 1` the child `i` of a composite root.
        child: usize,
        /// Polygon index in the geometry.
        poly: usize,
    },
    /// A collision bounds (`MapSelection.CollisionBounds`): primitives and project selections.
    CollisionBounds {
        /// Name hash of the ybn.
        ybn: u32,
        /// Bounds inside the ybn.
        child: usize,
    },
    /// A vertex of a collision geometry (`MapSelection.CollisionVertex`).
    CollisionVertex {
        /// Name hash of the ybn.
        ybn: u32,
        /// Bounds inside the ybn.
        child: usize,
        /// Vertex index in the geometry.
        vertex: usize,
    },
    /// A navmesh polygon.
    NavPoly {
        /// Grid cell.
        cell: (i32, i32),
        /// Polygon index.
        poly: usize,
    },
    /// A navmesh point.
    NavPoint {
        /// Grid cell.
        cell: (i32, i32),
        /// Point index.
        index: usize,
    },
    /// A navmesh portal (`MapSelection.NavPortal`).
    NavPortal {
        /// Grid cell.
        cell: (i32, i32),
        /// Portal index.
        index: usize,
    },
    /// A path node.
    PathNode {
        /// Path file cell id.
        cell: i32,
        /// Node index in the file.
        node: usize,
    },
    /// A train track node.
    TrainNode {
        /// Track index.
        track: usize,
        /// Node index.
        node: usize,
    },
    /// A scenario point.
    ScenarioPoint {
        /// Region name hash.
        region: u32,
        /// Point index.
        point: usize,
    },
    /// A scenario point of an entity override (`MCExtensionDefSpawnPoint`).
    ScenarioEntityPoint {
        /// Region name hash.
        region: u32,
        /// Index of the entity override.
        entity: usize,
        /// Index of the point inside the override.
        point: usize,
    },
    /// A scenario chaining node.
    ScenarioNode {
        /// Region name hash.
        region: u32,
        /// Node index.
        node: usize,
    },
    /// A population zone box.
    PopZone {
        /// Zone label.
        label: String,
        /// Box index.
        index: usize,
    },
    /// A water quad (index in `water.xml` order).
    WaterQuad {
        /// Index.
        index: usize,
    },
    /// A water calming quad.
    CalmingQuad {
        /// Index.
        index: usize,
    },
    /// A water wave quad.
    WaveQuad {
        /// Index.
        index: usize,
    },
    /// A LOD light of a `lodlights_*.ymap`.
    LodLight {
        /// Ymap name hash (the child ymap holding the light data).
        ymap: u32,
        /// Light index.
        index: usize,
    },
    /// A heightmap cell.
    Heightmap {
        /// Heightmap file index.
        file: usize,
        /// Cell x.
        x: usize,
        /// Cell y.
        y: usize,
    },
    /// A watermap river / lake / pool.
    Watermap {
        /// 1 river, 2 lake, 3 pool.
        kind: u8,
        /// Index in the array of its kind.
        index: usize,
    },
    /// An audio zone, rule or emitter.
    Audio {
        /// Name hash of the REL file.
        file: u32,
        /// Item index in the REL file.
        index: usize,
    },
    /// An extension of a ymap entity.
    EntityExt {
        /// Ymap name hash.
        ymap: u32,
        /// Entity index.
        index: usize,
        /// Extension index.
        ext: usize,
    },
    /// An extension of an archetype.
    ArchExt {
        /// Archetype hash.
        archetype: u32,
        /// Extension index.
        ext: usize,
    },
}

impl ItemRef {
    /// Name hash of the ymap this item belongs to, for items stored in ymap files.
    pub fn ymap(&self) -> Option<u32> {
        match self {
            ItemRef::Entity { ymap, .. }
            | ItemRef::CarGen { ymap, .. }
            | ItemRef::TimeCycleMod { ymap, .. }
            | ItemRef::BoxOccluder { ymap, .. }
            | ItemRef::GrassBatch { ymap, .. }
            | ItemRef::MloInstance { ymap, .. }
            | ItemRef::LodLight { ymap, .. }
            | ItemRef::EntityExt { ymap, .. } => Some(*ymap),
            _ => None,
        }
    }
}

/// Position, rotation and scale of an item in world space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    /// Position.
    pub position: Vec3,
    /// Rotation.
    pub rotation: Quat,
    /// Scale.
    pub scale: Vec3,
}

impl Transform {
    /// Identity.
    #[allow(dead_code)] // kept as API, no caller yet
    pub const IDENTITY: Transform = Transform {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// As a matrix.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.position)
    }

    /// From a matrix.
    pub fn from_matrix(m: &Mat4) -> Self {
        let (scale, rotation, position) = m.to_scale_rotation_translation();
        Self {
            position,
            rotation,
            scale,
        }
    }
}

/// One group of rows in the selection info panel (a tab of CodeWalker's property grids).
#[derive(Clone, Debug, Default)]
pub struct InfoSection {
    /// Tab title.
    pub title: String,
    /// Name / value rows.
    pub rows: Vec<(String, String)>,
}

/// What can be changed with the widget.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// Can be moved.
    pub translate: bool,
    /// Can be rotated.
    pub rotate: bool,
    /// Can be scaled.
    pub scale: bool,
}

/// A selected item with everything the panel and the widget need.
#[derive(Clone, Debug)]
pub struct SelectedItem {
    /// Identity.
    pub item: ItemRef,
    /// Display name.
    pub name: String,
    /// Current transform (world space).
    pub transform: Transform,
    /// What can be edited.
    pub caps: Caps,
    /// Local space box drawn as the selection bounds (placed by `transform`).
    pub local_box: Option<(Vec3, Vec3)>,
    /// World space outline (collision / navmesh polygons).
    pub outline: Vec<Vec3>,
    /// World space bounding sphere (centre, radius).
    pub sphere: (Vec3, f32),
    /// Info tabs.
    pub sections: Vec<InfoSection>,
}

impl SelectedItem {
    /// Ymap the item belongs to.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn ymap_hash(&self) -> Option<u32> {
        self.item.ymap()
    }

    /// World space bounding box of the selection bounds.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn world_aabb(&self) -> Aabb {
        if let Some((lo, hi)) = self.local_box {
            Aabb::new(lo, hi).transformed(&self.transform.matrix())
        } else if !self.outline.is_empty() {
            Aabb::from_points(self.outline.iter().copied())
        } else {
            let r = self.sphere.1.max(1.0);
            Aabb::new(
                self.transform.position - Vec3::splat(r),
                self.transform.position + Vec3::splat(r),
            )
        }
    }
}

/// The current selection.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    /// Selected items; the first is the primary one shown in the panel.
    pub items: Vec<SelectedItem>,
}

impl Selection {
    /// The primary item.
    pub fn primary(&self) -> Option<&SelectedItem> {
        self.items.first()
    }
    /// True when nothing is selected.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    /// True when `r` is selected.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn contains(&self, r: &ItemRef) -> bool {
        self.items.iter().any(|i| &i.item == r)
    }
    /// The item references.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn refs(&self) -> Vec<ItemRef> {
        self.items.iter().map(|i| i.item.clone()).collect()
    }
}

/// A transform change for the project window.
#[derive(Clone, Debug)]
pub struct TransformEdit {
    /// The edited item.
    pub item: ItemRef,
    /// Ymap the item belongs to (if any).
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub ymap: Option<u32>,
    /// Transform when the edit started (first change of a drag).
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub before: Transform,
    /// Transform now.
    pub after: Transform,
    /// True on the last event of a drag (mouse released) and for panel edits: the project window
    /// should create its undo step now.
    pub finished: bool,
    /// The world undo step the edit belongs to ([`WorldUndoStep::key`]): set on the finished edits
    /// of a drag and on the edits an undo / redo of the world view makes.
    pub step: Option<u64>,
    /// The edit comes from the world view's own undo or redo (the project pops / replays the
    /// step it recorded for it instead of recording a new one).
    pub history: EditHistory,
}

/// Where a [`TransformEdit`] comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditHistory {
    /// A widget drag or a panel edit.
    New,
    /// The world view undid a step.
    Undo,
    /// The world view redid a step.
    Redo,
}

// ------------------------------------------------------------------------- picking math

/// Closest ray / oriented box hit: the box `[lo, hi]` placed by `m`. `t` is in units of `ray.dir`.
pub fn ray_obb(ray: &Ray, lo: Vec3, hi: Vec3, m: &Mat4) -> Option<f32> {
    Aabb::new(lo.min(hi), lo.max(hi)).ray_intersect_transformed(m, ray)
}

/// Distance of the point `p` from the ray and the ray parameter of the closest point.
pub fn point_ray_distance(ray: &Ray, p: Vec3) -> (f32, f32) {
    let d2 = ray.dir.length_squared().max(1e-12);
    let t = ((p - ray.origin).dot(ray.dir) / d2).max(0.0);
    ((ray.origin + ray.dir * t - p).length(), t)
}

/// Triangles of a drawable in model space.
#[derive(Clone, Debug, Default)]
pub struct TriMesh {
    /// Triangles.
    pub tris: Vec<[Vec3; 3]>,
    /// Bounding box.
    pub aabb: Option<Aabb>,
}

impl TriMesh {
    /// Build from triangles.
    pub fn from_tris(tris: Vec<[Vec3; 3]>) -> Self {
        let aabb = (!tris.is_empty()).then(|| Aabb::from_points(tris.iter().flatten().copied()));
        Self { tris, aabb }
    }

    /// Closest hit of a ray in the space of the mesh: `(t, triangle index)`.
    pub fn raycast(&self, ray: &Ray) -> Option<(f32, usize)> {
        if let Some(b) = &self.aabb
            && b.ray_intersect(ray).is_none()
        {
            return None;
        }
        let mut best: Option<(f32, usize)> = None;
        for (i, t) in self.tris.iter().enumerate() {
            if let Some(d) =
                cw_world::collision::ray_triangle(ray.origin, ray.dir, t[0], t[1], t[2])
                && best.is_none_or(|(b, _)| d < b)
            {
                best = Some((d, i));
            }
        }
        best
    }

    /// Ray hit for a mesh placed in the world by `m`: `t` in units of the world ray direction.
    pub fn raycast_transformed(&self, m: &Mat4, ray: &Ray) -> Option<(f32, usize)> {
        let local = ray.transformed(&m.inverse());
        self.raycast(&local)
    }
}

/// Decode the triangles of the best available LOD of a drawable.
pub fn drawable_tri_mesh(base: &DrawableBase) -> TriMesh {
    let models = [
        &base.models.high,
        &base.models.med,
        &base.models.low,
        &base.models.vlow,
    ];
    let mut tris = Vec::new();
    for list in models {
        if list.is_empty() {
            continue;
        }
        for m in list {
            for g in &m.geometries {
                let Ok(mesh) = g.decode_mesh() else { continue };
                for i in mesh.indices.as_chunks::<3>().0 {
                    let (a, b, c) = (i[0] as usize, i[1] as usize, i[2] as usize);
                    if let (Some(&a), Some(&b), Some(&c)) = (
                        mesh.positions.get(a),
                        mesh.positions.get(b),
                        mesh.positions.get(c),
                    ) {
                        tris.push([a, b, c]);
                    }
                }
            }
        }
        break;
    }
    TriMesh::from_tris(tris)
}

/// Cache of drawable triangle meshes (decoded on demand on the UI thread, a few per frame).
#[derive(Default)]
pub struct TriCache {
    map: HashMap<(usize, usize), Option<Arc<TriMesh>>>,
    budget: usize,
}

impl TriCache {
    /// Allow decoding `n` more drawables this frame.
    pub fn begin_frame(&mut self, n: usize) {
        self.budget = n;
        if self.map.len() > 800 {
            self.map.clear();
        }
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// Triangles of a drawable; `None` while over the per frame budget or when undecodable.
    pub fn get(&mut self, d: &DrawableRef) -> Option<Arc<TriMesh>> {
        let id = d.id();
        if let Some(m) = self.map.get(&id) {
            return m.clone();
        }
        if self.budget == 0 {
            return None;
        }
        self.budget -= 1;
        let m = d
            .base()
            .map(drawable_tri_mesh)
            .filter(|m| !m.tris.is_empty())
            .map(Arc::new);
        self.map.insert(id, m.clone());
        m
    }
}

// ------------------------------------------------------------------------- picking

/// A pick result.
#[derive(Clone, Debug)]
pub struct Hit {
    /// What was hit.
    pub item: ItemRef,
    /// Ray parameter (units of the ray direction).
    pub t: f32,
    /// World hit point.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub point: Vec3,
    /// Hit triangle / polygon for highlighting.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub outline: Vec<Vec3>,
}

/// Everything picking needs from the world view.
pub struct PickCtx<'a> {
    /// Mouse ray.
    pub ray: Ray,
    /// Camera position.
    pub cam: Vec3,
    /// Viewport height in pixels (point pick tolerance).
    pub height_px: f32,
    /// The world.
    pub world: &'a World,
    /// The cache.
    pub cache: &'a Arc<GameFileCache>,
    /// Entities drawn this frame, parallel to `instances`.
    pub entities: &'a [VisibleEntity],
    /// Scene instances of the entities (transforms include edits).
    pub instances: &'a [Instance],
    /// Model bounding boxes.
    pub model_aabb: &'a dyn Fn(ModelId) -> Option<Aabb>,
    /// Overlay data of this frame.
    pub frame: &'a OverlayFrame,
    /// Edited transforms.
    pub edits: &'a HashMap<ItemRef, Transform>,
}

impl PickCtx<'_> {
    fn tolerance(&self, dist: f32) -> f32 {
        (10.0 / self.height_px.max(1.0) * dist).max(0.25)
    }
}

/// Pick an entity: the AABB of the model prefilters, the decoded triangles decide.
pub fn pick_entity(c: &PickCtx, tc: &mut TriCache) -> Option<Hit> {
    let mut cands: Vec<(f32, usize)> = Vec::new();
    for (i, inst) in c.instances.iter().enumerate() {
        let Some(b) = (c.model_aabb)(inst.model) else {
            continue;
        };
        if !b.is_valid() {
            continue;
        }
        if let Some(t) = b.ray_intersect_transformed(&inst.transform, &c.ray) {
            cands.push((t, i));
        }
    }
    cands.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut best: Option<(f32, usize, Option<[Vec3; 3]>)> = None;
    for (n, (t0, i)) in cands.into_iter().enumerate() {
        if let Some((bt, ..)) = best
            && t0 > bt
        {
            break;
        }
        if n > 40 {
            break;
        }
        let Some(e) = c.entities.get(i) else { continue };
        let m = c.instances[i].transform;
        // like CodeWalker, only entities that are drawn (their drawable is loaded) can be hit
        if e.drawable.is_none() {
            continue;
        }
        let mesh = e.drawable.as_ref().and_then(|d| tc.get(d));
        let hit = match mesh {
            Some(mesh) => mesh
                .raycast_transformed(&m, &c.ray)
                .map(|(t, ti)| (t, Some(mesh.tris[ti].map(|p| m.transform_point3(p))))),
            // no triangles yet: fall back to the box hit so the entity is still selectable
            None => Some((t0, None)),
        };
        if let Some((t, tri)) = hit
            && best.is_none_or(|(bt, ..)| t < bt)
        {
            best = Some((t, i, tri));
        }
    }
    let (t, i, tri) = best?;
    let e = &c.entities[i];
    Some(Hit {
        item: ItemRef::Entity {
            ymap: e.ymap_hash,
            index: e.entity_index,
            interior: e.interior_index,
        },
        t,
        point: c.ray.at(t),
        outline: tri.map(|t| t.to_vec()).unwrap_or_default(),
    })
}

/// The bounds of a ybn the world shows: the project's ybn replaces the game's of the same name
/// (`ProjectForm.GetVisibleYbns`).
pub fn ybn_bounds(frame: &OverlayFrame, cache: &GameFileCache, name: u32) -> Option<Arc<Bounds>> {
    if let Some(p) = &frame.project
        && let Some(y) = p.world_items.ybns.iter().find(|y| y.name == name)
    {
        return Some(y.bounds.clone());
    }
    match cache.request_ybn(name) {
        cw_world::LoadState::Loaded(b) => Some(b),
        _ => None,
    }
}

/// `(ybn, bounds pointer, bounds of each triangle)` of the meshes picked lately.
type TriIds = Vec<(u32, usize, Arc<Vec<u16>>)>;

static TRI_IDS: parking_lot::Mutex<TriIds> = parking_lot::Mutex::new(Vec::new());

/// The bounds each triangle of the mesh of `b` belongs to (see `collect_collision_tris_ids`).
fn tri_ids(name: u32, b: &Arc<Bounds>) -> Arc<Vec<u16>> {
    let key = Arc::as_ptr(b) as usize;
    let mut g = TRI_IDS.lock();
    if let Some((_, _, ids)) = g.iter().find(|(n, p, _)| *n == name && *p == key) {
        return ids.clone();
    }
    let mut tris = Vec::new();
    let mut ids = Vec::new();
    collect_collision_tris_ids(b, Mat4::IDENTITY, &mut tris, &mut ids);
    let ids = Arc::new(ids);
    if g.len() >= 8 {
        g.remove(0);
    }
    g.push((name, key, ids.clone()));
    ids
}

/// Distance within which a hit selects the nearest vertex of the polygon instead
/// (`UpdateCollisionFromRayHit`: `vertexDist = 0.1f`).
const COLLISION_VERTEX_DIST: f32 = 0.1;

fn pick_collision(c: &PickCtx) -> Option<Hit> {
    let mut best: Option<(f32, usize, &Arc<CollisionMesh>)> = None;
    for m in &c.frame.collision {
        let b = Aabb::new(m.min, m.max);
        if !b.is_valid() || b.ray_intersect(&c.ray).is_none() {
            continue;
        }
        if let Some((t, i)) = m.raycast(c.ray.origin, c.ray.dir, f32::MAX)
            && best.is_none_or(|(bt, ..)| t < bt)
        {
            best = Some((t, i, m));
        }
    }
    let (t, i, m) = best?;
    let root = ybn_bounds(c.frame, c.cache, m.name)?;
    let point = c.ray.at(t);
    let (item, outline) = collision_item(m, i, &root, point)?;
    Some(Hit {
        item,
        t,
        point,
        outline,
    })
}

/// What a ray hit on triangle `i` of the mesh selects (`UpdateCollisionFromRayHit`): the nearest
/// vertex when it is close, else the polygon; primitives select their bounds.
fn collision_item(
    m: &CollisionMesh,
    i: usize,
    root: &Arc<Bounds>,
    point: Vec3,
) -> Option<(ItemRef, Vec<Vec3>)> {
    let tri = m.tris.get(i)?;
    let ids = tri_ids(m.name, root);
    if ids.len() != m.tris.len() {
        return None; // the mesh and the bounds are not the same version: wait for the next frame
    }
    let child = ids[i] as usize;
    let b = ce::bounds_ref(root, child)?;
    if tri.poly == u32::MAX {
        return Some((ItemRef::CollisionBounds { ybn: m.name, child }, Vec::new()));
    }
    let poly = tri.poly as usize;
    Some(match ce::nearest_vertex(b, poly, point) {
        Some((vertex, d)) if d < COLLISION_VERTEX_DIST => (
            ItemRef::CollisionVertex {
                ybn: m.name,
                child,
                vertex,
            },
            Vec::new(),
        ),
        _ => (
            ItemRef::CollisionPoly {
                ybn: m.name,
                child,
                poly,
            },
            tri.v.to_vec(),
        ),
    })
}

fn pick_navmesh(c: &PickCtx, with_points: bool) -> Option<Hit> {
    let mut best: Option<Hit> = None;
    for (cell, f) in &c.frame.ynvs {
        for (pi, poly) in f.polys.iter().enumerate() {
            let v = &poly.vertices;
            if v.len() < 3 {
                continue;
            }
            for k in 1..v.len() - 1 {
                if let Some(t) =
                    cw_world::collision::ray_triangle(c.ray.origin, c.ray.dir, v[0], v[k], v[k + 1])
                    && best.as_ref().is_none_or(|h| t < h.t)
                {
                    best = Some(Hit {
                        item: ItemRef::NavPoly {
                            cell: *cell,
                            poly: pi,
                        },
                        t,
                        point: c.ray.at(t),
                        outline: v.clone(),
                    });
                }
            }
        }
        if with_points {
            for (i, p) in f.points.iter().enumerate() {
                let (d, t) = point_ray_distance(&c.ray, p.position);
                if d < c.tolerance(t * c.ray.dir.length()) && best.as_ref().is_none_or(|h| t < h.t)
                {
                    best = Some(Hit {
                        item: ItemRef::NavPoint {
                            cell: *cell,
                            index: i,
                        },
                        t,
                        point: p.position,
                        outline: Vec::new(),
                    });
                }
            }
            // portals are picked like points, at their `Position` (`PositionFrom`)
            for (i, p) in f.portals.iter().enumerate() {
                let (d, t) = point_ray_distance(&c.ray, p.position_from);
                if d < c.tolerance(t * c.ray.dir.length()) && best.as_ref().is_none_or(|h| t < h.t)
                {
                    best = Some(Hit {
                        item: ItemRef::NavPortal {
                            cell: *cell,
                            index: i,
                        },
                        t,
                        point: p.position_from,
                        outline: Vec::new(),
                    });
                }
            }
        }
    }
    best
}

fn nearest_point<I: Iterator<Item = (ItemRef, Vec3)>>(c: &PickCtx, pts: I) -> Option<Hit> {
    let mut best: Option<Hit> = None;
    for (item, p) in pts {
        let (d, t) = point_ray_distance(&c.ray, p);
        let dist = (p - c.cam).length();
        if d < c.tolerance(dist) && best.as_ref().is_none_or(|h| t < h.t) {
            best = Some(Hit {
                item,
                t,
                point: p,
                outline: Vec::new(),
            });
        }
    }
    best
}

fn edited_pos(c: &PickCtx, item: &ItemRef, p: Vec3) -> Vec3 {
    c.edits.get(item).map(|t| t.position).unwrap_or(p)
}

fn pick_path(c: &PickCtx) -> Option<Hit> {
    let pts = c.frame.ynds.iter().flat_map(|(cell, f)| {
        f.nodes.iter().enumerate().map(move |(i, n)| {
            (
                ItemRef::PathNode {
                    cell: *cell,
                    node: i,
                },
                n.position,
            )
        })
    });
    nearest_point(
        c,
        pts.map(|(r, p)| {
            let p = edited_pos(c, &r, p);
            (r, p)
        }),
    )
}

fn pick_train(c: &PickCtx) -> Option<Hit> {
    let t = c.frame.trains.as_ref()?;
    let pts = t.tracks.iter().enumerate().flat_map(|(ti, tr)| {
        tr.nodes.iter().enumerate().map(move |(ni, n)| {
            (
                ItemRef::TrainNode {
                    track: ti,
                    node: ni,
                },
                n.position,
            )
        })
    });
    nearest_point(
        c,
        pts.map(|(r, p)| {
            let p = edited_pos(c, &r, p);
            (r, p)
        }),
    )
}

/// Hash of a scenario region name (identity in [`ItemRef`]).
pub fn region_hash(name: &str) -> u32 {
    cw_core::joaat_lower(name)
}

fn pick_scenario(c: &PickCtx) -> Option<Hit> {
    let mut best: Option<Hit> = None;
    for r in &c.frame.scenario_regions {
        let rh = region_hash(&r.def.name);
        let pts = r
            .points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                (
                    ItemRef::ScenarioPoint {
                        region: rh,
                        point: i,
                    },
                    p.position,
                )
            })
            .chain(r.entity_points.iter().map(|e| {
                (
                    ItemRef::ScenarioEntityPoint {
                        region: rh,
                        entity: e.entity,
                        point: e.point,
                    },
                    e.position,
                )
            }))
            .chain(r.nodes.iter().enumerate().map(|(i, n)| {
                (
                    ItemRef::ScenarioNode {
                        region: rh,
                        node: i,
                    },
                    n.position,
                )
            }))
            .map(|(r, p)| {
                let p = edited_pos(c, &r, p);
                (r, p)
            });
        if let Some(h) = nearest_point(c, pts)
            && best.as_ref().is_none_or(|b| h.t < b.t)
        {
            best = Some(h);
        }
    }
    best
}

fn pick_popzone(c: &PickCtx) -> Option<Hit> {
    let z = c.frame.pop_zones.as_ref()?;
    // the zones are drawn flat at z = 0; hit the plane and test the boxes
    if c.ray.dir.z.abs() < 1e-9 {
        return None;
    }
    let t = -c.ray.origin.z / c.ray.dir.z;
    if t < 0.0 {
        return None;
    }
    let p = c.ray.at(t);
    for g in z.groups.values() {
        for (i, b) in g.boxes.iter().enumerate() {
            if p.x >= b.min.x && p.x <= b.max.x && p.y >= b.min.y && p.y <= b.max.y {
                return Some(Hit {
                    item: ItemRef::PopZone {
                        label: g.name_label.clone(),
                        index: i,
                    },
                    t,
                    point: p,
                    outline: vec![
                        Vec3::new(b.min.x, b.min.y, 0.0),
                        Vec3::new(b.max.x, b.min.y, 0.0),
                        Vec3::new(b.max.x, b.max.y, 0.0),
                        Vec3::new(b.min.x, b.max.y, 0.0),
                    ],
                });
            }
        }
    }
    None
}

fn pick_ymap_items(c: &PickCtx, mode: SelectionMode) -> Option<Hit> {
    let mut best: Option<Hit> = None;
    let mut offer = |item: ItemRef, t: f32, ray: &Ray| {
        if best.as_ref().is_none_or(|h| t < h.t) {
            best = Some(Hit {
                item,
                t,
                point: ray.at(t),
                outline: Vec::new(),
            });
        }
    };
    for (yh, y) in ymaps_near(c.world, c.cam, 500.0) {
        match mode {
            SelectionMode::CarGenerator => {
                for (i, cg) in y.car_generators.iter().enumerate() {
                    let item = ItemRef::CarGen { ymap: yh, index: i };
                    let tr = c.edits.get(&item).copied().unwrap_or(Transform {
                        position: cg.position,
                        rotation: cg.orientation(),
                        scale: Vec3::splat(cg.perpendicular_length),
                    });
                    let h = tr.scale.x * 0.5;
                    let m = Mat4::from_rotation_translation(tr.rotation, tr.position);
                    if let Some(t) = ray_obb(&c.ray, Vec3::splat(-h), Vec3::splat(h), &m) {
                        offer(item, t, &c.ray);
                    }
                }
            }
            SelectionMode::TimeCycleModifier => {
                for (i, tc) in y.time_cycle_modifiers.iter().enumerate() {
                    let item = ItemRef::TimeCycleMod { ymap: yh, index: i };
                    let (lo, hi) = (tc.min_extents.truncate(), tc.max_extents.truncate());
                    let off = c
                        .edits
                        .get(&item)
                        .map(|t| t.position - (lo + hi) * 0.5)
                        .unwrap_or(Vec3::ZERO);
                    if let Some(t) = ray_obb(&c.ray, lo, hi, &Mat4::from_translation(off)) {
                        offer(item, t, &c.ray);
                    }
                }
            }
            SelectionMode::Occlusion => {
                for (i, b) in y.box_occluders.iter().enumerate() {
                    let item = ItemRef::BoxOccluder { ymap: yh, index: i };
                    let tr = c.edits.get(&item).copied().unwrap_or(Transform {
                        position: b.position(),
                        rotation: Quat::from_rotation_z(b.angle()),
                        scale: b.size(),
                    });
                    let m = Mat4::from_rotation_translation(tr.rotation, tr.position);
                    if let Some(t) = ray_obb(&c.ray, -tr.scale * 0.5, tr.scale * 0.5, &m) {
                        offer(item, t, &c.ray);
                    }
                }
            }
            SelectionMode::Grass => {
                for (i, g) in y.grass_batches.iter().enumerate() {
                    let b = Aabb::new(g.batch.aabb_min.truncate(), g.batch.aabb_max.truncate());
                    if let Some(t) = b.ray_intersect(&c.ray) {
                        offer(ItemRef::GrassBatch { ymap: yh, index: i }, t, &c.ray);
                    }
                }
            }
            SelectionMode::MloInstance => {
                for (i, e) in y.all_entities.iter().enumerate() {
                    if e.mlo.is_none() {
                        continue;
                    }
                    let Some(a) = c.cache.archetype(e.def.archetype_name) else {
                        continue;
                    };
                    let item = ItemRef::MloInstance { ymap: yh, index: i };
                    let m = c
                        .edits
                        .get(&item)
                        .map(|t| t.matrix())
                        .unwrap_or_else(|| e.world_matrix());
                    let (lo, hi) = mlo_local_box(&a);
                    if let Some(t) = ray_obb(&c.ray, lo, hi, &m) {
                        offer(item, t, &c.ray);
                    }
                }
            }
            _ => {}
        }
    }
    best
}

/// Local box of an MLO archetype: the union of its rooms, or the archetype box.
pub fn mlo_local_box(a: &cw_world::Archetype) -> (Vec3, Vec3) {
    if let Some(m) = a.mlo()
        && !m.rooms.is_empty()
    {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for r in &m.rooms {
            lo = lo.min(r.bb_min);
            hi = hi.max(r.bb_max);
        }
        return (lo, hi);
    }
    (a.bb_min(), a.bb_max())
}

/// Pick in the given mode.
pub fn pick(mode: SelectionMode, c: &PickCtx, tc: &mut TriCache) -> Option<Hit> {
    match mode {
        SelectionMode::Entity => pick_entity(c, tc),
        SelectionMode::EntityExtension => pick_entity_ext(c),
        SelectionMode::ArchetypeExtension => pick_arch_ext(c),
        SelectionMode::WaterQuad | SelectionMode::CalmingQuad | SelectionMode::WaveQuad => {
            pick_water(c, mode)
        }
        SelectionMode::LodLights => pick_lod_lights(c),
        SelectionMode::Heightmap => pick_heightmap_cell(c),
        SelectionMode::Watermap => pick_watermap(c),
        SelectionMode::Audio => pick_audio(c),
        SelectionMode::Collision => pick_collision(c),
        SelectionMode::NavMesh => pick_navmesh(c, true),
        SelectionMode::Path => pick_path(c),
        SelectionMode::TrainTrack => pick_train(c),
        SelectionMode::Scenario => pick_scenario(c),
        SelectionMode::PopZone => pick_popzone(c),
        SelectionMode::CarGenerator
        | SelectionMode::TimeCycleModifier
        | SelectionMode::Occlusion
        | SelectionMode::Grass
        | SelectionMode::MloInstance => pick_ymap_items(c, mode),
    }
}

/// Entities within reach of the extension pick.
const EXT_RANGE: f32 = 250.0;

fn best_of(best: &mut Option<Hit>, item: ItemRef, t: f32, ray: &Ray, outline: Vec<Vec3>) {
    if t > 0.0 && best.as_ref().is_none_or(|h| t < h.t) {
        *best = Some(Hit {
            item,
            t,
            point: ray.at(t),
            outline,
        });
    }
}

/// Entity extensions (`WorldForm.UpdateMouseHits` in the extension mode: the box of an extension
/// is `offsetPosition +- size`, placed by the entity).
fn pick_entity_ext(c: &PickCtx) -> Option<Hit> {
    let ymaps: HashMap<u32, Arc<cw_meta::YmapFile>> = c.world.loaded_ymaps().into_iter().collect();
    let mut best = None;
    for (i, e) in c.entities.iter().enumerate() {
        if e.interior_index.is_some() || e.distance > EXT_RANGE {
            continue;
        }
        let Some(y) = ymaps.get(&e.ymap_hash) else {
            continue;
        };
        let Some(ent) = y.all_entities.get(e.entity_index) else {
            continue;
        };
        if ent.extensions.is_empty() {
            continue;
        }
        let m = c
            .instances
            .get(i)
            .map(|x| x.transform)
            .unwrap_or(e.world_matrix);
        for (k, x) in super::exts::ext_infos(&y.meta, &ent.extensions)
            .iter()
            .enumerate()
        {
            let item = ItemRef::EntityExt {
                ymap: e.ymap_hash,
                index: e.entity_index,
                ext: k,
            };
            let mut x = *x;
            if let Some(ed) = c.edits.get(&item) {
                // moved from the world: the box follows the edited position
                x.offset = m.inverse().transform_point3(ed.position);
            }
            let (lo, hi) = super::exts::ext_box(&x);
            if let Some(t) = ray_obb(&c.ray, lo, hi, &m) {
                best_of(&mut best, item, t, &c.ray, Vec::new());
            }
        }
    }
    best
}

/// Archetype extensions of the visible entities.
fn pick_arch_ext(c: &PickCtx) -> Option<Hit> {
    let cache = c.frame.arch_exts.as_ref()?;
    let mut best = None;
    for (i, e) in c.entities.iter().enumerate() {
        if e.distance > EXT_RANGE || e.archetype.extensions.is_empty() {
            continue;
        }
        let Some(infos) = cache.get(c.cache, &e.archetype) else {
            continue;
        };
        let m = c
            .instances
            .get(i)
            .map(|x| x.transform)
            .unwrap_or(e.world_matrix);
        for (k, x) in infos.iter().enumerate() {
            let (lo, hi) = super::exts::ext_box(x);
            if let Some(t) = ray_obb(&c.ray, lo, hi, &m) {
                let item = ItemRef::ArchExt {
                    archetype: e.archetype.hash,
                    ext: k,
                };
                best_of(&mut best, item, t, &c.ray, Vec::new());
            }
        }
    }
    best
}

/// Water quads: the ray hits the flat quad; the smallest quad wins (`UpdateMouseHits<T>`).
fn pick_water(c: &PickCtx, mode: SelectionMode) -> Option<Hit> {
    let w = c.frame.water.as_ref()?;
    if c.ray.dir.z.abs() < 1e-9 {
        return None;
    }
    let list: Vec<(ItemRef, cw_world::water::QuadBounds)> = match mode {
        SelectionMode::WaterQuad => w
            .water_quads
            .iter()
            .enumerate()
            .map(|(i, q)| (ItemRef::WaterQuad { index: i }, q.bounds))
            .collect(),
        SelectionMode::CalmingQuad => w
            .calming_quads
            .iter()
            .enumerate()
            .map(|(i, q)| (ItemRef::CalmingQuad { index: i }, q.bounds))
            .collect(),
        _ => w
            .wave_quads
            .iter()
            .enumerate()
            .map(|(i, q)| (ItemRef::WaveQuad { index: i }, q.bounds))
            .collect(),
    };
    let mut best: Option<(f32, Hit)> = None;
    for (item, b) in list {
        let mut b = b;
        if let Some(e) = c.edits.get(&item) {
            // moved from the world: the quad is drawn around the edited centre
            let (dx, dy, dz) = (
                e.position.x - (b.min_x + b.max_x) * 0.5,
                e.position.y - (b.min_y + b.max_y) * 0.5,
                e.position.z - b.z,
            );
            b.min_x += dx;
            b.max_x += dx;
            b.min_y += dy;
            b.max_y += dy;
            b.z += dz;
        }
        let t = (b.z - c.ray.origin.z) / c.ray.dir.z;
        if t <= 0.0 {
            continue;
        }
        let p = c.ray.at(t);
        if p.x < b.min_x || p.x > b.max_x || p.y < b.min_y || p.y > b.max_y {
            continue;
        }
        let area = (b.max_x - b.min_x) * (b.max_y - b.min_y);
        if best.as_ref().is_none_or(|(a, _)| area < *a) {
            best = Some((
                area,
                Hit {
                    item,
                    t,
                    point: p,
                    outline: vec![
                        Vec3::new(b.min_x, b.min_y, b.z),
                        Vec3::new(b.max_x, b.min_y, b.z),
                        Vec3::new(b.max_x, b.max_y, b.z),
                        Vec3::new(b.min_x, b.max_y, b.z),
                    ],
                },
            ));
        }
    }
    best.map(|(_, h)| h)
}

/// LOD lights: a 0.5 m sphere around each light (`PathBVHNode` hit test).
fn pick_lod_lights(c: &PickCtx) -> Option<Hit> {
    let mut best = None;
    for (h, child, parent) in &c.frame.lod_lights {
        let n = child
            .lod_light_directions
            .len()
            .min(parent.distant_lod_light_positions.len());
        for (i, &pos) in parent
            .distant_lod_light_positions
            .iter()
            .enumerate()
            .take(n)
        {
            let item = ItemRef::LodLight { ymap: *h, index: i };
            let p = edited_pos(c, &item, pos);
            let dist = (p - c.cam).length();
            if dist > 400.0 {
                continue;
            }
            let rad = 0.5f32.max(c.tolerance(dist));
            if let Some(t) = super::audio::ray_sphere(&c.ray, p, rad) {
                best_of(&mut best, item, t, &c.ray, Vec::new());
            }
        }
    }
    best
}

/// Heightmap cells (the ray is marched through the min / max planes).
fn pick_heightmap_cell(c: &PickCtx) -> Option<Hit> {
    let hm = c.frame.heightmaps.as_ref()?;
    let mut best = None;
    for (fi, (_, f)) in hm.files.iter().enumerate() {
        if let Some((x, y, t)) = super::maps::pick_heightmap(f, &c.ray, 30000.0) {
            let w = f.width as usize;
            let h = f.max_heights.get(y * w + x).copied().unwrap_or(0);
            let o = vec![
                super::maps::height_pos(f, x, y, h),
                super::maps::height_pos(f, x + 1, y, h),
                super::maps::height_pos(f, x + 1, y + 1, h),
                super::maps::height_pos(f, x, y + 1, h),
            ];
            best_of(
                &mut best,
                ItemRef::Heightmap { file: fi, x, y },
                t,
                &c.ray,
                o,
            );
        }
    }
    best
}

/// Watermap rivers / lakes / pools.
fn pick_watermap(c: &PickCtx) -> Option<Hit> {
    let wm = c.frame.watermaps.as_ref()?;
    let mut best = None;
    for s in &wm.shapes {
        if let Some(t) = super::maps::ray_shape(s, &c.ray) {
            best_of(
                &mut best,
                ItemRef::Watermap {
                    kind: s.ty as u8,
                    index: s.index,
                },
                t,
                &c.ray,
                Vec::new(),
            );
        }
    }
    best
}

/// Audio zones, rules and emitters.
fn pick_audio(c: &PickCtx) -> Option<Hit> {
    let mut best = None;
    for p in c.frame.audio_placements() {
        if (p.position - c.cam).length() > 5000.0 {
            continue;
        }
        if let Some(t) = p.ray_hit(&c.ray) {
            best_of(
                &mut best,
                ItemRef::Audio {
                    file: p.file,
                    index: p.index,
                },
                t,
                &c.ray,
                Vec::new(),
            );
        }
    }
    best
}

// ------------------------------------------------------------------------- describing

fn sec(title: &str, rows: Vec<(String, String)>) -> InfoSection {
    InfoSection {
        title: title.into(),
        rows,
    }
}

fn r(k: &str, v: impl Into<String>) -> (String, String) {
    (k.to_string(), v.into())
}

fn f3(v: Vec3) -> String {
    format!("{:.3}, {:.3}, {:.3}", v.x, v.y, v.z)
}

fn hn(h: u32) -> String {
    if h == 0 {
        "-".into()
    } else {
        JenkIndex::global().name_or_hex(h)
    }
}

/// What describing needs.
pub struct DescribeCtx<'a> {
    /// The world.
    pub world: &'a World,
    /// The cache.
    pub cache: &'a Arc<GameFileCache>,
    /// Entities drawn this frame.
    pub entities: &'a [VisibleEntity],
    /// Overlay data.
    pub frame: &'a OverlayFrame,
    /// Edited transforms.
    pub edits: &'a HashMap<ItemRef, Transform>,
    /// Collision material names.
    pub material_name: &'a dyn Fn(u8) -> String,
}

fn interior_def(mlo: &cw_meta::ytyp::MloData, idx: usize) -> Option<&cw_meta::ymap::CEntityDef> {
    if idx < mlo.entities.len() {
        return mlo.entities.get(idx);
    }
    let mut rest = idx - mlo.entities.len();
    for s in &mlo.entity_sets {
        if rest < s.entities.len() {
            return s.entities.get(rest);
        }
        rest -= s.entities.len();
    }
    None
}

fn describe_entity(
    d: &DescribeCtx,
    ymap: u32,
    index: usize,
    interior: Option<usize>,
) -> Option<SelectedItem> {
    let item = ItemRef::Entity {
        ymap,
        index,
        interior,
    };
    let ve = d
        .entities
        .iter()
        .find(|e| e.ymap_hash == ymap && e.entity_index == index && e.interior_index == interior);
    let loaded = d.world.loaded_ymaps().into_iter().find(|(h, _)| *h == ymap);
    // entities of project ymaps are not part of the loaded world: use what the view knows
    let (ent_def, ent_exts, ent_matrix) =
        match loaded.as_ref().and_then(|(_, y)| y.all_entities.get(index)) {
            Some(e) => (e.def.clone(), e.extensions.clone(), e.world_matrix()),
            None => {
                let v = ve.filter(|_| interior.is_none())?;
                (
                    cw_meta::ymap::CEntityDef {
                        archetype_name: v.archetype_hash,
                        ..Default::default()
                    },
                    Vec::new(),
                    v.world_matrix,
                )
            }
        };
    let (arch_hash, matrix, def) = match interior {
        None => (ent_def.archetype_name, ent_matrix, ent_def.clone()),
        Some(i) => {
            let a = d.cache.archetype(ent_def.archetype_name)?;
            let def = interior_def(a.mlo()?, i)?;
            let r = ent_def.rotation;
            let q = Quat::from_xyzw(r.x, r.y, r.z, r.w);
            let pos = ent_def.position + q * def.position;
            let m = Mat4::from_scale_rotation_translation(def.scale(), q * def.orientation(), pos);
            (def.archetype_name, m, def.clone())
        }
    };
    let def = &def;
    let arch = ve
        .map(|e| e.archetype.clone())
        .or_else(|| d.cache.archetype(arch_hash))?;
    let tr =
        d.edits.get(&item).copied().unwrap_or_else(|| {
            Transform::from_matrix(&ve.map(|e| e.world_matrix).unwrap_or(matrix))
        });
    let m = tr.matrix();
    let bs_c = m.transform_point3(arch.bs_centre());
    let bs_r = arch.bs_radius() * tr.scale.x.abs().max(tr.scale.z.abs());
    let mut ent_rows = vec![
        r("Archetype", hn(arch_hash)),
        r("Ymap", hn(ymap)),
        r("Entity index", index.to_string()),
        r("Position", f3(tr.position)),
        r(
            "Rotation",
            format!(
                "{:.4}, {:.4}, {:.4}, {:.4}",
                tr.rotation.x, tr.rotation.y, tr.rotation.z, tr.rotation.w
            ),
        ),
        r("Scale", f3(tr.scale)),
        r("Flags", format!("{:#x}", def.flags)),
        r(
            "LOD level",
            crate::viewers::ymap::lod_level_name(def.lod_level),
        ),
        r("LOD dist", format!("{:.1}", def.lod_dist)),
        r("Child LOD dist", format!("{:.1}", def.child_lod_dist)),
        r("Num children", def.num_children.to_string()),
        r("Parent index", def.parent_index.to_string()),
        r("Priority level", def.priority_level.to_string()),
        r("GUID", format!("{:#x}", def.guid)),
        r("Tint value", def.tint_value.to_string()),
        r(
            "Ambient occlusion mult",
            def.ambient_occlusion_multiplier.to_string(),
        ),
        r(
            "Artificial AO",
            def.artificial_ambient_occlusion.to_string(),
        ),
    ];
    if let Some(i) = interior {
        ent_rows.push(r("Interior entity", i.to_string()));
    }
    if let Some(e) = ve {
        ent_rows.push(r("Distance", format!("{:.1}", e.distance)));
    }
    let arch_rows = vec![
        r("Name", hn(arch.name_hash())),
        r("Asset name", hn(arch.asset_hash())),
        r("Kind", format!("{:?}", arch.kind())),
        r("Texture dictionary", hn(arch.texture_dict())),
        r("Drawable dictionary", hn(arch.drawable_dict())),
        r("Clip dictionary", hn(arch.clip_dict())),
        r("Physics dictionary", hn(arch.def.base.physics_dictionary)),
        r("Flags", format!("{:#x}", arch.flags())),
        r("LOD dist", format!("{:.1}", arch.lod_dist())),
        r(
            "HD texture dist",
            format!("{:.1}", arch.def.base.hd_texture_dist),
        ),
        r("BB min", f3(arch.bb_min())),
        r("BB max", f3(arch.bb_max())),
        r("BS centre", f3(arch.bs_centre())),
        r("BS radius", format!("{:.3}", arch.bs_radius())),
        r("Ytyp", hn(arch.ytyp_hash)),
    ];
    let mut sections = vec![sec("Entity", ent_rows), sec("Archetype", arch_rows)];
    if let Some(dr) = ve.and_then(|e| e.drawable.as_ref())
        && let Some(base) = dr.base()
    {
        let mut rows = vec![
            r(
                "Type",
                match dr {
                    DrawableRef::Drawable(_) => "ydr",
                    DrawableRef::Dict(..) => "ydd",
                    DrawableRef::Frag(_) => "yft",
                },
            ),
            r("Models (high)", base.models.high.len().to_string()),
            r("Models (med)", base.models.med.len().to_string()),
            r("Models (low)", base.models.low.len().to_string()),
            r("Models (vlow)", base.models.vlow.len().to_string()),
        ];
        let geoms: usize = base.models.high.iter().map(|m| m.geometries.len()).sum();
        let tris: u32 = base
            .models
            .high
            .iter()
            .flat_map(|m| &m.geometries)
            .map(|g| g.triangles_count)
            .sum();
        rows.push(r("Geometries (high)", geoms.to_string()));
        rows.push(r("Triangles (high)", tris.to_string()));
        if let Some(sg) = &base.shader_group {
            rows.push(r("Shaders", sg.shaders.len().to_string()));
        }
        sections.push(sec("Drawable", rows));
    }
    if !ent_exts.is_empty() || !arch.extensions.is_empty() {
        let mut rows = Vec::new();
        for e in &ent_exts {
            rows.push(r("Entity extension", hn(e.name_hash)));
        }
        for e in &arch.extensions {
            rows.push(r("Archetype extension", hn(e.name_hash)));
        }
        sections.push(sec("Ext", rows));
    }
    let boxm = (arch.bb_min(), arch.bb_max());
    Some(SelectedItem {
        item,
        name: hn(arch_hash),
        transform: tr,
        caps: Caps {
            translate: true,
            rotate: true,
            scale: true,
        },
        local_box: Some(boxm),
        outline: Vec::new(),
        sphere: (bs_c, bs_r),
        sections,
    })
}

/// Build the selection details of an item (`None` when the data is not loaded).
pub fn describe(item: &ItemRef, d: &DescribeCtx) -> Option<SelectedItem> {
    match item {
        ItemRef::Entity {
            ymap,
            index,
            interior,
        } => describe_entity(d, *ymap, *index, *interior),
        ItemRef::CarGen { ymap, index } => {
            let (_, y) = d
                .world
                .loaded_ymaps()
                .into_iter()
                .find(|(h, _)| h == ymap)?;
            let cg = y.car_generators.get(*index)?;
            let tr = d.edits.get(item).copied().unwrap_or(Transform {
                position: cg.position,
                rotation: cg.orientation(),
                scale: Vec3::splat(cg.perpendicular_length),
            });
            let h = tr.scale.x * 0.5;
            let model = if cg.car_model == 0 {
                cg.pop_group
            } else {
                cg.car_model
            };
            Some(SelectedItem {
                item: item.clone(),
                name: hn(model),
                transform: tr,
                caps: Caps {
                    translate: true,
                    rotate: true,
                    scale: true,
                },
                local_box: Some((Vec3::splat(-h), Vec3::splat(h))),
                outline: vec![],
                sphere: (tr.position, h * 1.7),
                sections: vec![sec(
                    "Car Generator",
                    vec![
                        r("Car model", hn(cg.car_model)),
                        r("Pop group", hn(cg.pop_group)),
                        r("Ymap", hn(*ymap)),
                        r("Index", index.to_string()),
                        r("Position", f3(tr.position)),
                        r("Orient X", format!("{:.4}", cg.orient_x)),
                        r("Orient Y", format!("{:.4}", cg.orient_y)),
                        r(
                            "Perpendicular length",
                            format!("{:.3}", cg.perpendicular_length),
                        ),
                        r("Flags", format!("{:#x}", cg.flags)),
                        r("Body colour remap", format!("{:?}", cg.body_color_remap)),
                        r("Livery", cg.livery.to_string()),
                    ],
                )],
            })
        }
        ItemRef::TimeCycleMod { ymap, index } => {
            let (_, y) = d
                .world
                .loaded_ymaps()
                .into_iter()
                .find(|(h, _)| h == ymap)?;
            let t = y.time_cycle_modifiers.get(*index)?;
            let (lo, hi) = (t.min_extents.truncate(), t.max_extents.truncate());
            let centre = d
                .edits
                .get(item)
                .map(|e| e.position)
                .unwrap_or((lo + hi) * 0.5);
            let half = (hi - lo) * 0.5;
            Some(SelectedItem {
                item: item.clone(),
                name: hn(t.name),
                transform: Transform {
                    position: centre,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: Some((-half, half)),
                outline: vec![],
                sphere: (centre, half.length()),
                sections: vec![sec(
                    "Time Cycle Modifier",
                    vec![
                        r("Name", hn(t.name)),
                        r("Ymap", hn(*ymap)),
                        r("Min extents", f3(lo)),
                        r("Max extents", f3(hi)),
                        r("Percentage", format!("{:.3}", t.percentage)),
                        r("Range", format!("{:.3}", t.range)),
                        r("Start hour", t.start_hour.to_string()),
                        r("End hour", t.end_hour.to_string()),
                    ],
                )],
            })
        }
        ItemRef::BoxOccluder { ymap, index } => {
            let (_, y) = d
                .world
                .loaded_ymaps()
                .into_iter()
                .find(|(h, _)| h == ymap)?;
            let b = y.box_occluders.get(*index)?;
            let tr = d.edits.get(item).copied().unwrap_or(Transform {
                position: b.position(),
                rotation: Quat::from_rotation_z(b.angle()),
                scale: b.size(),
            });
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Box occluder {index}"),
                transform: tr,
                caps: Caps {
                    translate: true,
                    rotate: true,
                    scale: true,
                },
                local_box: Some((Vec3::splat(-0.5), Vec3::splat(0.5))),
                outline: vec![],
                sphere: (tr.position, tr.scale.length() * 0.5),
                sections: vec![sec(
                    "Box Occluder",
                    vec![
                        r("Ymap", hn(*ymap)),
                        r("Index", index.to_string()),
                        r("Position", f3(tr.position)),
                        r("Size", f3(b.size())),
                        r("Angle", format!("{:.2} deg", b.angle().to_degrees())),
                    ],
                )],
            })
        }
        ItemRef::GrassBatch { ymap, index } => {
            let (_, y) = d
                .world
                .loaded_ymaps()
                .into_iter()
                .find(|(h, _)| h == ymap)?;
            let g = y.grass_batches.get(*index)?;
            let (lo, hi) = (g.batch.aabb_min.truncate(), g.batch.aabb_max.truncate());
            let centre = (lo + hi) * 0.5;
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Grass {}", hn(g.batch.archetype_name)),
                transform: Transform {
                    position: centre,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps::default(),
                local_box: Some((lo - centre, hi - centre)),
                outline: vec![],
                sphere: (centre, (hi - lo).length() * 0.5),
                sections: vec![sec(
                    "Grass Batch",
                    vec![
                        r("Ymap", hn(*ymap)),
                        r("Archetype", hn(g.batch.archetype_name)),
                        r("Instances", g.instances.len().to_string()),
                        r("AABB min", f3(lo)),
                        r("AABB max", f3(hi)),
                        r("Scale range", f3(g.batch.scale_range)),
                        r("LOD dist", g.batch.lod_dist.to_string()),
                        r(
                            "LOD fade start",
                            format!("{:.2}", g.batch.lod_fade_start_dist),
                        ),
                        r(
                            "LOD inst fade range",
                            format!("{:.2}", g.batch.lod_inst_fade_range),
                        ),
                        r(
                            "Orient to terrain",
                            format!("{:.2}", g.batch.orient_to_terrain),
                        ),
                    ],
                )],
            })
        }
        ItemRef::MloInstance { ymap, index } => {
            let (_, y) = d
                .world
                .loaded_ymaps()
                .into_iter()
                .find(|(h, _)| h == ymap)?;
            let e = y.all_entities.get(*index)?;
            let inst = e.mlo.as_ref()?;
            let a = d.cache.archetype(e.def.archetype_name)?;
            let tr = d
                .edits
                .get(item)
                .copied()
                .unwrap_or_else(|| Transform::from_matrix(&e.world_matrix()));
            let (lo, hi) = mlo_local_box(&a);
            let mut rows = vec![
                r("Archetype", hn(e.def.archetype_name)),
                r("Ymap", hn(*ymap)),
                r("Position", f3(tr.position)),
                r("Group id", inst.group_id.to_string()),
                r("Floor id", inst.floor_id.to_string()),
                r("Exit portals", inst.num_exit_portals.to_string()),
                r("MLO instance flags", format!("{:#x}", inst.mlo_inst_flags)),
                r("Entity flags", format!("{:#x}", e.def.flags)),
            ];
            if let Some(m) = a.mlo() {
                rows.push(r("Rooms", m.rooms.len().to_string()));
                rows.push(r("Portals", m.portals.len().to_string()));
                rows.push(r("Entities", m.entities.len().to_string()));
                rows.push(r("Entity sets", m.entity_sets.len().to_string()));
            }
            Some(SelectedItem {
                item: item.clone(),
                name: hn(e.def.archetype_name),
                transform: tr,
                caps: Caps {
                    translate: true,
                    rotate: true,
                    scale: false,
                },
                local_box: Some((lo, hi)),
                outline: vec![],
                sphere: (
                    tr.matrix().transform_point3((lo + hi) * 0.5),
                    (hi - lo).length() * 0.5,
                ),
                sections: vec![sec("Mlo Instance", rows)],
            })
        }
        ItemRef::CollisionPoly { ybn, child, poly } => {
            let root = ybn_bounds(d.frame, d.cache, *ybn)?;
            let b = ce::bounds_ref(&root, *child)?;
            let v = ce::poly_world(b, *poly)?;
            let pose = ce::poly_pose(v);
            let g = b.geometry()?;
            let mat = g.material(*poly);
            let n = (v[1] - v[0]).cross(v[2] - v[0]).normalize_or_zero();
            Some(SelectedItem {
                item: item.clone(),
                name: format!("{} / poly {}", hn(*ybn), poly),
                transform: Transform {
                    position: pose.position,
                    rotation: pose.rotation,
                    scale: pose.scale,
                },
                caps: Caps {
                    translate: true,
                    rotate: true,
                    scale: true,
                },
                local_box: None,
                outline: v.to_vec(),
                sphere: (pose.position, 1.0),
                sections: vec![sec(
                    "Collision",
                    vec![
                        r("Ybn", hn(*ybn)),
                        r("Bounds", child.to_string()),
                        r("Polygon", poly.to_string()),
                        r("Material type", mat.material_type().to_string()),
                        r("Material name", (d.material_name)(mat.material_type())),
                        r("Vertex 1", f3(v[0])),
                        r("Vertex 2", f3(v[1])),
                        r("Vertex 3", f3(v[2])),
                        r("Normal", f3(n)),
                        r("Polygons in bounds", g.polygons.len().to_string()),
                    ],
                )],
            })
        }
        ItemRef::CollisionVertex { ybn, child, vertex } => {
            let root = ybn_bounds(d.frame, d.cache, *ybn)?;
            let b = ce::bounds_ref(&root, *child)?;
            let p = ce::vertex_world(b, *vertex)?;
            Some(SelectedItem {
                item: item.clone(),
                name: format!("{} / vertex {}", hn(*ybn), vertex),
                transform: Transform {
                    position: p,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                // `SetRotation` does nothing for a vertex, and a vertex has no scale
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: Some((Vec3::splat(-0.1), Vec3::splat(0.1))),
                outline: Vec::new(),
                sphere: (p, 0.5),
                sections: vec![sec(
                    "Collision vertex",
                    vec![
                        r("Ybn", hn(*ybn)),
                        r("Bounds", child.to_string()),
                        r("Vertex", vertex.to_string()),
                        r("Position", f3(p)),
                    ],
                )],
            })
        }
        ItemRef::CollisionBounds { ybn, child } => {
            let root = ybn_bounds(d.frame, d.cache, *ybn)?;
            let b = ce::bounds_ref(&root, *child)?;
            let pose = ce::bounds_pose(b);
            let (lo, hi) = (b.box_min, b.box_max);
            let valid = lo.cmple(hi).all();
            Some(SelectedItem {
                item: item.clone(),
                name: format!("{} / bounds {}", hn(*ybn), child),
                transform: Transform {
                    position: pose.position,
                    rotation: pose.rotation,
                    scale: pose.scale,
                },
                caps: Caps {
                    translate: true,
                    rotate: true,
                    scale: true,
                },
                local_box: valid.then_some((lo, hi)),
                outline: Vec::new(),
                sphere: (
                    b.transform.transform_point3(b.box_center),
                    (hi - lo).length().max(1.0) * 0.5,
                ),
                sections: vec![sec(
                    "Collision bounds",
                    vec![
                        r("Ybn", hn(*ybn)),
                        r("Bounds", child.to_string()),
                        r("Type", format!("{:?}", b.bounds_type)),
                        r("Box min", f3(lo)),
                        r("Box max", f3(hi)),
                        r("Margin", format!("{:.4}", b.margin)),
                        r("Sphere radius", format!("{:.3}", b.sphere_radius)),
                        r("Volume", format!("{:.3}", b.volume)),
                        r("Position", f3(pose.position)),
                    ],
                )],
            })
        }
        ItemRef::NavPoly { cell, poly } => {
            let (_, f) = d.frame.ynvs.iter().find(|(c, _)| c == cell)?;
            let p = f.polys.get(*poly)?;
            // `YnvPoly.Position` is what the widget moves (`NavPoly.SetPosition`)
            let c = d
                .edits
                .get(item)
                .map_or_else(|| p.centroid(), |t| t.position);
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Nav poly {poly} ({}, {})", cell.0, cell.1),
                transform: Transform {
                    position: c,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                // `WidgetAxis.XYZ`, position only
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: None,
                outline: p.vertices.clone(),
                sphere: (c, 2.0),
                sections: vec![sec(
                    "Nav Poly",
                    vec![
                        r("Area id", f.area_id().to_string()),
                        r("Cell", format!("{}, {}", f.cell_x(), f.cell_y())),
                        r("Polygon", poly.to_string()),
                        r("Vertices", p.vertices.len().to_string()),
                        r("Centroid", f3(c)),
                        r("Flags 1", format!("{:#x}", p.raw.flags1())),
                        r("Flags 2", format!("{:#x}", p.raw.flags2())),
                        r("Flags 3", format!("{:#x}", p.raw.flags3())),
                        r("Flags 4", format!("{:#x}", p.raw.flags4())),
                        r("Flags 5", format!("{:#x}", p.raw.flags5())),
                        r("Part id", p.raw.part_id().to_string()),
                        r("Portal links", p.raw.portal_link_count().to_string()),
                        r("Is road", p.raw.is_road().to_string()),
                        r("Is cell edge", p.raw.is_cell_edge().to_string()),
                        r("Is train track", p.raw.is_train_track().to_string()),
                        r("Is shallow water", p.raw.is_shallow_water().to_string()),
                    ],
                )],
            })
        }
        ItemRef::NavPoint { cell, index } => {
            let (_, f) = d.frame.ynvs.iter().find(|(c, _)| c == cell)?;
            let p = f.points.get(*index)?;
            let pos = d.edits.get(item).map_or(p.position, |t| t.position);
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Nav point {index}"),
                transform: Transform {
                    position: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: None,
                outline: vec![],
                sphere: (p.position, 1.0),
                sections: vec![sec(
                    "Nav Point",
                    vec![
                        r("Cell", format!("{}, {}", cell.0, cell.1)),
                        r("Index", index.to_string()),
                        r("Position", f3(p.position)),
                    ],
                )],
            })
        }
        ItemRef::NavPortal { cell, index } => {
            let (_, f) = d.frame.ynvs.iter().find(|(c, _)| c == cell)?;
            let p = f.portals.get(*index)?;
            // `YnvPortal.Orientation`: the angle byte around Z
            let rot = Quat::from_rotation_z(std::f32::consts::TAU * f32::from(p.raw.angle) / 255.0);
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Nav portal {index}"),
                transform: Transform {
                    position: p.position_from,
                    rotation: rot,
                    scale: Vec3::ONE,
                },
                // `WidgetAxis.Z`
                caps: Caps {
                    translate: true,
                    rotate: true,
                    scale: false,
                },
                local_box: None,
                outline: vec![],
                sphere: (p.position_from, 1.0),
                sections: vec![sec(
                    "Nav Portal",
                    vec![
                        r("Cell", format!("{}, {}", cell.0, cell.1)),
                        r("Index", index.to_string()),
                        r("Type", p.raw.ty.to_string()),
                        r("Angle", p.raw.angle.to_string()),
                        r("Position from", f3(p.position_from)),
                        r("Position to", f3(p.position_to)),
                        r("Poly from", p.raw.poly_id_from1.to_string()),
                        r("Poly to", p.raw.poly_id_to1.to_string()),
                    ],
                )],
            })
        }
        ItemRef::PathNode { cell, node } => {
            let (_, f) = d.frame.ynds.iter().find(|(c, _)| c == cell)?;
            let n = f.nodes.get(*node)?;
            let pos = d.edits.get(item).map(|t| t.position).unwrap_or(n.position);
            let mut rows = vec![
                r("Area id", n.area_id().to_string()),
                r("Node id", n.node_id().to_string()),
                r("Position", f3(pos)),
                r("Street name", hn(n.raw.street_name)),
                r("Links", n.link_count.to_string()),
                r("Speed", format!("{:?}", n.speed())),
                r("Special", format!("{:?}", n.special())),
                r("Off road", n.off_road().to_string()),
                r("No big vehicles", n.no_big_vehicles().to_string()),
                r("Cannot go left", n.cannot_go_left().to_string()),
                r("Slip road", n.slip_road().to_string()),
                r("Indicate keep left", n.indicate_keep_left().to_string()),
                r("Indicate keep right", n.indicate_keep_right().to_string()),
                r("Left turns only", n.left_turns_only().to_string()),
                r("No GPS", n.no_gps().to_string()),
                r("Junction", n.is_junction().to_string()),
                r("Highway", n.highway().to_string()),
                r("Tunnel", n.tunnel().to_string()),
                r("Heuristic", n.heuristic_value().to_string()),
                r("Density", n.density().to_string()),
                r("Dead-endness", n.dead_endness().to_string()),
                r(
                    "Flags 0..4",
                    format!(
                        "{:#x} {:#x} {:#x} {:#x} {:#x}",
                        n.raw.flags0, n.raw.flags1, n.raw.flags2, n.raw.flags3, n.raw.flags4
                    ),
                ),
            ];
            for (i, l) in n.links.iter().enumerate() {
                rows.push(r(
                    &format!("Link {i}"),
                    format!(
                        "-> area {} node {}, lanes {}/{}, length {}, {}",
                        l.area_id,
                        l.node_id,
                        l.lane_count_forward(),
                        l.lane_count_backward(),
                        l.link_length,
                        if l.is_two_way() { "two way" } else { "one way" }
                    ),
                ));
            }
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Node {}.{}", n.area_id(), n.node_id()),
                transform: Transform {
                    position: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: Some((Vec3::splat(-0.5), Vec3::splat(0.5))),
                outline: vec![],
                sphere: (pos, 1.0),
                sections: vec![sec("Path Node", rows)],
            })
        }
        ItemRef::TrainNode { track, node } => {
            let t = d.frame.trains.as_ref()?.tracks.get(*track)?;
            let n = t.nodes.get(*node)?;
            let pos = d.edits.get(item).map(|t| t.position).unwrap_or(n.position);
            Some(SelectedItem {
                item: item.clone(),
                name: format!("{} node {}", t.name, node),
                transform: Transform {
                    position: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: Some((Vec3::splat(-0.5), Vec3::splat(0.5))),
                outline: vec![],
                sphere: (pos, 1.0),
                sections: vec![sec(
                    "Train Track Node",
                    vec![
                        r("Track", t.name.clone()),
                        r("File", t.filename.clone()),
                        r("Train config", t.train_config_name.clone()),
                        r("Ping pong", t.is_ping_pong_track.to_string()),
                        r("Stops at stations", t.stops_at_stations.to_string()),
                        r("MP stops at stations", t.mp_stops_at_stations.to_string()),
                        r("Speed", format!("{:.1}", t.speed)),
                        r("Braking dist", format!("{:.1}", t.braking_dist)),
                        r("Node count", t.nodes.len().to_string()),
                        r("Station count", t.station_count().to_string()),
                        r("Node index", node.to_string()),
                        r("Node type", n.node_type.to_string()),
                        r("Position", f3(pos)),
                    ],
                )],
            })
        }
        ItemRef::ScenarioPoint { region, point } => {
            let reg = d
                .frame
                .scenario_regions
                .iter()
                .find(|r| region_hash(&r.def.name) == *region)?;
            let p = reg.points.get(*point)?;
            let tr = d.edits.get(item).copied().unwrap_or(Transform {
                position: p.position,
                rotation: Quat::from_rotation_z(p.direction),
                scale: Vec3::ONE,
            });
            Some(SelectedItem {
                item: item.clone(),
                name: format!("{} ({})", hn(p.type_hash), reg.name()),
                transform: tr,
                caps: Caps {
                    translate: true,
                    rotate: true,
                    scale: false,
                },
                local_box: Some((Vec3::splat(-0.3), Vec3::splat(0.3))),
                outline: vec![],
                sphere: (tr.position, 1.0),
                sections: vec![sec(
                    "Scenario Point",
                    vec![
                        r("Region", reg.name().to_string()),
                        r("Type", hn(p.type_hash)),
                        r("Type id", p.type_id.to_string()),
                        r("Model set id", p.model_set_id.to_string()),
                        r("Position", f3(tr.position)),
                        r("Direction", format!("{:.3} rad", p.direction)),
                        r("Interior", p.interior.to_string()),
                        r("Required imap id", p.required_imap_id.to_string()),
                        r("Probability", p.probability.to_string()),
                        r("Available in MP/SP", p.available_in_mp_sp.to_string()),
                        r("Time start", p.time_start.to_string()),
                        r("Time end", p.time_end.to_string()),
                        r("Radius", p.radius.to_string()),
                        r("Time till ped leaves", p.time_till_ped_leaves.to_string()),
                        r("Scenario group", p.group.to_string()),
                        r("Flags", p.flags.clone()),
                        r(
                            "Cluster",
                            p.cluster.map(|c| c.to_string()).unwrap_or("-".into()),
                        ),
                    ],
                )],
            })
        }
        ItemRef::ScenarioEntityPoint {
            region,
            entity,
            point,
        } => {
            let reg = d
                .frame
                .scenario_regions
                .iter()
                .find(|r| region_hash(&r.def.name) == *region)?;
            let e = reg
                .entity_points
                .iter()
                .find(|e| e.entity == *entity && e.point == *point)?;
            let q = Quat::from_xyzw(e.rotation.x, e.rotation.y, e.rotation.z, e.rotation.w);
            let tr = d.edits.get(item).copied().unwrap_or(Transform {
                position: e.position,
                rotation: if q.length_squared() > 1e-6 {
                    q.normalize()
                } else {
                    Quat::IDENTITY
                },
                scale: Vec3::ONE,
            });
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Entity point {entity}.{point} ({})", reg.name()),
                transform: tr,
                caps: Caps {
                    translate: true,
                    rotate: true,
                    scale: false,
                },
                local_box: Some((Vec3::splat(-0.3), Vec3::splat(0.3))),
                outline: vec![],
                sphere: (tr.position, 1.0),
                sections: vec![sec(
                    "Scenario Entity Point",
                    vec![
                        r("Region", reg.name().to_string()),
                        r("Entity override", entity.to_string()),
                        r("Point", point.to_string()),
                        r("Entity position", f3(e.entity_position)),
                        r("Position", f3(tr.position)),
                        r("Offset", f3(tr.position - e.entity_position)),
                    ],
                )],
            })
        }
        ItemRef::ScenarioNode { region, node } => {
            let reg = d
                .frame
                .scenario_regions
                .iter()
                .find(|r| region_hash(&r.def.name) == *region)?;
            let n = reg.nodes.get(*node)?;
            let pos = d.edits.get(item).map(|t| t.position).unwrap_or(n.position);
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Chain node {node} ({})", reg.name()),
                transform: Transform {
                    position: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: Some((Vec3::splat(-0.3), Vec3::splat(0.3))),
                outline: vec![],
                sphere: (pos, 1.0),
                sections: vec![sec(
                    "Scenario Chain Node",
                    vec![
                        r("Region", reg.name().to_string()),
                        r("Index", node.to_string()),
                        r("Position", f3(pos)),
                        r("Scenario type", hn(n.scenario_type)),
                        r("Has incoming edges", n.has_incoming.to_string()),
                        r("Has outgoing edges", n.has_outgoing.to_string()),
                    ],
                )],
            })
        }
        ItemRef::PopZone { label, index } => {
            let g = d.frame.pop_zones.as_ref()?.groups.get(label)?;
            let b = g.boxes.get(*index)?;
            let c = (b.min + b.max) * 0.5;
            Some(SelectedItem {
                item: item.clone(),
                name: label.clone(),
                transform: Transform {
                    position: c,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps::default(),
                local_box: Some((b.min - c, b.max - c)),
                outline: vec![],
                sphere: (c, (b.max - b.min).length() * 0.5),
                sections: vec![sec(
                    "Pop Zone",
                    vec![
                        r("Label", label.clone()),
                        r("Id", b.id.clone()),
                        r("Min", f3(b.min)),
                        r("Max", f3(b.max)),
                        r("Value", format!("{:.2}", b.unk_val)),
                        r("Boxes in zone", g.boxes.len().to_string()),
                    ],
                )],
            })
        }
        ItemRef::WaterQuad { .. } | ItemRef::CalmingQuad { .. } | ItemRef::WaveQuad { .. } => {
            describe_water(item, d)
        }
        ItemRef::LodLight { ymap, index } => {
            let (_, child, parent) = d.frame.lod_lights.iter().find(|(h, ..)| h == ymap)?;
            let l = cw_world::lodlights::lod_lights_of(child, parent)
                .get(*index)
                .copied()?;
            let pos = d.edits.get(item).map(|t| t.position).unwrap_or(l.position);
            Some(SelectedItem {
                item: item.clone(),
                name: format!("LOD light {index}"),
                transform: Transform {
                    position: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: Some((Vec3::splat(-0.5), Vec3::splat(0.5))),
                outline: vec![],
                sphere: (pos, l.falloff.max(0.5)),
                sections: vec![sec(
                    "LOD Light",
                    vec![
                        r("Ymap", hn(*ymap)),
                        r("Index", index.to_string()),
                        r("Type", format!("{:?}", l.light_type())),
                        r("Position", f3(pos)),
                        r("Direction", f3(l.direction)),
                        r("Colour", f3(Vec3::from(l.colour))),
                        r("Intensity", format!("{:.3}", l.intensity)),
                        r("Falloff", format!("{:.3}", l.falloff)),
                        r("Falloff exponent", format!("{:.3}", l.falloff_exponent)),
                        r(
                            "Time and state flags",
                            format!("{:#010x}", l.time_and_state_flags),
                        ),
                        r("Corona intensity", l.corona_intensity.to_string()),
                    ],
                )],
            })
        }
        ItemRef::Heightmap { file, x, y } => {
            let hm = d.frame.heightmaps.as_ref()?;
            let (name, f) = hm.files.get(*file)?;
            let w = f.width as usize;
            let lo = f.min_heights.get(y * w + x).copied()?;
            let hi = f.max_heights.get(y * w + x).copied()?;
            let a = super::maps::height_pos(f, *x, *y, hi);
            let b = super::maps::height_pos(f, x + 1, y + 1, lo);
            let c = (a + b) * 0.5;
            Some(SelectedItem {
                item: item.clone(),
                name: format!("Heightmap cell {x}, {y}"),
                transform: Transform {
                    position: c,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps::default(),
                local_box: Some(((b - c).min(a - c), (b - c).max(a - c))),
                outline: vec![],
                sphere: (c, (a - b).length() * 0.5),
                sections: vec![sec(
                    "Heightmap",
                    vec![
                        r("File", name.clone()),
                        r("Cell", format!("{x}, {y}")),
                        r("Size", format!("{} x {}", f.width, f.height)),
                        r("Min height", format!("{:.2} ({lo})", a.z.min(b.z))),
                        r("Max height", format!("{:.2} ({hi})", a.z.max(b.z))),
                        r("Bounds min", f3(f.bb_min)),
                        r("Bounds max", f3(f.bb_max)),
                    ],
                )],
            })
        }
        ItemRef::Watermap { kind, index } => {
            let wm = d.frame.watermaps.as_ref()?;
            let (list, label) = match kind {
                1 => (&wm.file.rivers, "River"),
                2 => (&wm.file.lakes, "Lake"),
                _ => (&wm.file.pools, "Pool"),
            };
            let it = list.get(*index)?;
            let shape = wm
                .shapes
                .iter()
                .find(|s| s.ty as u8 == *kind && s.index == *index)?;
            let pts: Vec<Vec3> = shape.quads.iter().flatten().copied().collect();
            let bb = Aabb::from_points(pts.iter().copied());
            let c = bb.center();
            Some(SelectedItem {
                item: item.clone(),
                name: format!("{label} {index}"),
                transform: Transform {
                    position: c,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
                caps: Caps::default(),
                local_box: Some((bb.min - c, bb.max - c)),
                outline: vec![],
                sphere: (c, bb.radius()),
                sections: vec![sec(
                    label,
                    vec![
                        r("Index", index.to_string()),
                        r("Position", f3(it.position)),
                        r("Size", f3(it.size)),
                        r("Vectors", it.vectors.len().to_string()),
                        r(
                            "Colour",
                            format!(
                                "{}, {}, {}, {}",
                                it.colour[0], it.colour[1], it.colour[2], it.colour[3]
                            ),
                        ),
                    ],
                )],
            })
        }
        ItemRef::Audio { file, index } => {
            let p = d.frame.audio_find(*file, *index)?;
            let pos = d.edits.get(item).map(|t| t.position).unwrap_or(p.position);
            let boxed = matches!(
                p.shape,
                super::audio::ZoneShape::Box | super::audio::ZoneShape::Line
            );
            let mut rows = vec![
                r("Type", p.kind.full_name()),
                r("Name", p.name_string()),
                r("File", p.file_name.clone()),
                r("Shape", format!("{:?}", p.shape)),
                r("Position", f3(pos)),
            ];
            rows.extend(p.rows.iter().map(|(k, v)| (k.clone(), v.clone())));
            Some(SelectedItem {
                item: item.clone(),
                name: p.name_string(),
                transform: Transform {
                    position: pos,
                    rotation: p.orientation,
                    scale: Vec3::ONE,
                },
                caps: Caps {
                    translate: true,
                    rotate: false,
                    scale: false,
                },
                local_box: boxed.then_some((p.hitbox_min, p.hitbox_max)),
                outline: vec![],
                sphere: (pos, p.hit_sphere_rad.max(p.outer_radius.min(50.0)).max(1.0)),
                sections: vec![sec(p.kind.short_name(), rows)],
            })
        }
        ItemRef::EntityExt { ymap, index, ext } => {
            let (_, y) = d
                .world
                .loaded_ymaps()
                .into_iter()
                .find(|(h, _)| h == ymap)?;
            let ent = y.all_entities.get(*index)?;
            let infos = super::exts::ext_infos(&y.meta, &ent.extensions);
            let x = infos.get(*ext)?;
            let m = d
                .entities
                .iter()
                .find(|e| {
                    e.ymap_hash == *ymap && e.entity_index == *index && e.interior_index.is_none()
                })
                .map(|e| e.world_matrix)
                .unwrap_or_else(|| ent.world_matrix());
            Some(ext_selected(
                item,
                d,
                m,
                x,
                "Entity Extension",
                ent.def.archetype_name,
            ))
        }
        ItemRef::ArchExt { archetype, ext } => {
            let a = d.cache.archetype(*archetype)?;
            let infos = d.frame.arch_exts.as_ref()?.get(d.cache, &a)?;
            let x = infos.get(*ext)?;
            let m = d
                .entities
                .iter()
                .find(|e| e.archetype.hash == *archetype)
                .map(|e| e.world_matrix)?;
            let mut si = ext_selected(item, d, m, x, "Archetype Extension", *archetype);
            // archetype extensions live in the ytyp of the game: not editable from the world
            si.caps = Caps::default();
            Some(si)
        }
    }
}

/// Selected extension: a box around the offset position, placed by the entity matrix.
fn ext_selected(
    item: &ItemRef,
    d: &DescribeCtx,
    m: Mat4,
    x: &super::exts::ExtInfo,
    title: &str,
    owner: u32,
) -> SelectedItem {
    let base = Transform::from_matrix(&m);
    let pos = d
        .edits
        .get(item)
        .map(|t| t.position)
        .unwrap_or_else(|| m.transform_point3(x.offset));
    SelectedItem {
        item: item.clone(),
        name: hn(x.name_hash),
        transform: Transform {
            position: pos,
            ..base
        },
        caps: Caps {
            translate: true,
            rotate: false,
            scale: false,
        },
        local_box: Some((Vec3::splat(-x.size), Vec3::splat(x.size))),
        outline: vec![],
        sphere: (pos, x.size),
        sections: vec![sec(
            title,
            vec![
                r("Extension type", hn(x.name_hash)),
                r("Owner", hn(owner)),
                r("Offset position", f3(m.inverse().transform_point3(pos))),
                r("World position", f3(pos)),
                r("Box size", format!("{:.2}", x.size)),
            ],
        )],
    }
}

fn describe_water(item: &ItemRef, d: &DescribeCtx) -> Option<SelectedItem> {
    let w = d.frame.water.as_ref()?;
    let (b, label, mut rows) = match item {
        ItemRef::WaterQuad { index } => {
            let q = w.water_quads.get(*index)?;
            (
                q.bounds,
                "Water Quad",
                vec![
                    r("Type", q.ty.to_string()),
                    r("Invisible", q.is_invisible.to_string()),
                    r("Limited depth", q.has_limited_depth.to_string()),
                    r("No stencil", q.no_stencil.to_string()),
                    r("Alpha 1", format!("{:.1}", q.a1)),
                    r("Alpha 2", format!("{:.1}", q.a2)),
                    r("Alpha 3", format!("{:.1}", q.a3)),
                    r("Alpha 4", format!("{:.1}", q.a4)),
                ],
            )
        }
        ItemRef::CalmingQuad { index } => {
            let q = w.calming_quads.get(*index)?;
            (
                q.bounds,
                "Water Calming Quad",
                vec![r("Dampening", format!("{:.3}", q.dampening))],
            )
        }
        ItemRef::WaveQuad { index } => {
            let q = w.wave_quads.get(*index)?;
            (
                q.bounds,
                "Water Wave Quad",
                vec![
                    r("Amplitude", format!("{:.3}", q.amplitude)),
                    r("X direction", format!("{:.3}", q.x_direction)),
                    r("Y direction", format!("{:.3}", q.y_direction)),
                ],
            )
        }
        _ => return None,
    };
    let c0 = Vec3::new((b.min_x + b.max_x) * 0.5, (b.min_y + b.max_y) * 0.5, b.z);
    // moved from the world (kept in memory: CodeWalker has no water file in the project)
    let c = d.edits.get(item).map(|t| t.position).unwrap_or(c0);
    let half = Vec3::new((b.max_x - b.min_x) * 0.5, (b.max_y - b.min_y) * 0.5, 0.0);
    let mut all = vec![
        r("Min", format!("{:.2}, {:.2}", c.x - half.x, c.y - half.y)),
        r("Max", format!("{:.2}, {:.2}", c.x + half.x, c.y + half.y)),
        r("Z", format!("{:.2}", c.z)),
    ];
    all.append(&mut rows);
    Some(SelectedItem {
        item: item.clone(),
        name: label.to_string(),
        transform: Transform {
            position: c,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        },
        caps: Caps {
            translate: true,
            rotate: false,
            scale: false,
        },
        local_box: Some((-half, half)),
        outline: vec![],
        sphere: (c, half.length()),
        sections: vec![sec(label, all)],
    })
}

// ------------------------------------------------------------------------- state

/// What the overlays draw instead of the file data while items are being dragged (and for a few
/// frames after: the project needs one frame to publish the moved data). CodeWalker moves the
/// objects themselves, so everything drawn from them (scenario links, chain edges, ...) follows
/// the mouse; here the overlays read the dragged positions from this table.
static LIVE_DRAG: parking_lot::RwLock<Option<Arc<HashMap<ItemRef, Transform>>>> =
    parking_lot::RwLock::new(None);

/// Frames the live positions are kept after the drag ended.
const LIVE_HOLD_FRAMES: u8 = 4;

/// The positions of the items being dragged right now (empty when nothing is).
pub fn live_drag_edits() -> Arc<HashMap<ItemRef, Transform>> {
    LIVE_DRAG.read().clone().unwrap_or_default()
}

fn publish_live_drag(m: Option<HashMap<ItemRef, Transform>>) {
    *LIVE_DRAG.write() = m.map(Arc::new);
}

struct DragState {
    start: Vec<(ItemRef, Transform)>,
    pivot: Transform,
    last: Vec<(ItemRef, Transform)>,
    /// Shift + drag: the project is still creating the copies, the drag moves nothing until the
    /// copies are selected (`WorldForm.CloneItem` selects the new item before the drag goes on).
    clone_pending: bool,
}

/// What the project has to do for the undo / redo of a clone made in the world view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneOp {
    /// Remove the copies of the clone with this id again.
    Undo(u64),
    /// Create them again.
    Redo(u64),
}

/// Frames a clone may take before the drag is given up.
const CLONE_WAIT_FRAMES: u32 = 240;

/// Selection, hover, widget and edits of the world view.
/// One world undo step (`EntityPositionUndoStep`, `MultiRotationUndoStep`, ...): the transforms
/// of the dragged items before and after.
#[derive(Clone, Debug)]
pub struct WorldUndoStep {
    /// Number of the step (unique in the view), see [`WorldUndoStep::key`].
    pub id: u64,
    /// Label shown in the toolbar's undo list ("name: Position", "3 items: Rotation").
    pub label: String,
    /// (item, before, after).
    pub items: Vec<(ItemRef, Transform, Transform)>,
    /// The step is a clone: the id the project knows its copies by, and their references.
    pub clone: Option<(u64, Vec<ItemRef>)>,
}

/// Set in the key of a clone step (its number comes from the project, not from the view).
pub const CLONE_STEP_BIT: u64 = 1 << 63;

impl WorldUndoStep {
    /// The number the project tags its own undo step with, so both histories can follow each
    /// other.
    pub fn key(&self) -> u64 {
        match &self.clone {
            Some((id, _)) => id | CLONE_STEP_BIT,
            None => self.id,
        }
    }
}

pub struct SelectionState {
    /// Current mode.
    pub mode: SelectionMode,
    /// Mouse picking enabled (CodeWalker's "Mouse select", key `C`).
    pub mouse_select: bool,
    /// The widget.
    pub widget: TransformWidget,
    sel: Selection,
    hover: Option<Hit>,
    /// Description of the hovered item (white box) and the ray it was picked with.
    hover_desc: Option<SelectedItem>,
    hover_picked: Option<Ray>,
    hover_tick: u32,
    edits: HashMap<ItemRef, Transform>,
    pending: Vec<TransformEdit>,
    drag: Option<DragState>,
    /// The world view's own undo / redo steps (`WorldForm.UndoSteps` / `RedoSteps`): one per
    /// widget drag, independent of the project window.
    undo: Vec<WorldUndoStep>,
    redo: Vec<WorldUndoStep>,
    next_step: u64,
    /// Frames the live drag positions stay published after a drag.
    live_hold: u8,
    tri_cache: TriCache,
    focus: Option<Aabb>,
    last_ray: Option<Ray>,
    /// Selection requested from outside (project window), retried while the items load.
    requested: Option<(Vec<ItemRef>, u32)>,
    /// Active info tab of the panel.
    pub info_tab: usize,
    /// Position snapping of the widget (`SnapMode`, `SnapGridSize`).
    pub snap: super::snap::Snap,
    /// Items to clone (Shift + drag), taken by the project window.
    clone_requests: Vec<Vec<ItemRef>>,
    /// Message for the user from a refused clone.
    clone_message: Option<String>,
    /// Undo / redo of clones for the project window.
    clone_ops: Vec<CloneOp>,
    /// Frames the running clone has been waiting.
    clone_wait: u32,
}

impl Default for SelectionState {
    fn default() -> Self {
        Self {
            mode: SelectionMode::Entity,
            mouse_select: true,
            widget: TransformWidget::default(),
            sel: Selection::default(),
            hover: None,
            hover_desc: None,
            hover_picked: None,
            hover_tick: 0,
            edits: HashMap::new(),
            pending: Vec::new(),
            drag: None,
            undo: Vec::new(),
            redo: Vec::new(),
            next_step: 1,
            live_hold: 0,
            tri_cache: TriCache::default(),
            focus: None,
            last_ray: None,
            requested: None,
            info_tab: 0,
            snap: Default::default(),
            clone_requests: Vec::new(),
            clone_message: None,
            clone_ops: Vec::new(),
            clone_wait: 0,
        }
    }
}

/// Pointer / keyboard input captured from the last viewport output.
#[derive(Clone, Debug, Default)]
pub struct ViewInput {
    /// Mouse ray while hovering.
    pub hover_ray: Option<Ray>,
    /// Ray of a selection click (right mouse down with mouse select on; set by the caller).
    pub clicked_ray: Option<Ray>,
    /// Primary button went down in the view.
    pub primary_pressed: bool,
    /// Primary button held.
    pub primary_down: bool,
    /// Ctrl held.
    pub ctrl: bool,
    /// Shift held.
    pub shift: bool,
    /// Viewport height in pixels.
    pub height_px: f32,
}

impl ViewInput {
    /// Capture from a viewport output.
    pub fn from_output(out: &cw_render::ViewportOutput) -> Self {
        Self {
            hover_ray: out.hover_ray,
            clicked_ray: None,
            primary_pressed: out.primary_pressed_ray.is_some(),
            primary_down: out.left_down,
            ctrl: out.modifiers.ctrl || out.modifiers.command,
            shift: out.modifiers.shift,
            height_px: out.rect.height() * 1.0,
        }
    }
}

/// Per frame inputs of [`SelectionState::frame`].
pub struct FrameInput<'a> {
    /// Camera position.
    pub cam: Vec3,
    /// Viewport height in pixels.
    pub height_px: f32,
    /// Orthographic view size (None = perspective).
    pub ortho_size: Option<f32>,
    /// Mouse ray while the pointer is over the view.
    pub hover_ray: Option<Ray>,
    /// Ray of a primary click.
    pub clicked_ray: Option<Ray>,
    /// The pointer is over the view.
    pub hovered: bool,
    /// Primary button went down this frame.
    pub primary_pressed: bool,
    /// Primary button is held.
    pub primary_down: bool,
    /// Ctrl held (multi select).
    pub ctrl: bool,
    /// Shift held (Shift + drag with the widget clones the selection).
    pub shift: bool,
    /// The project window exists, so items can be cloned (`ProjectForm != null`).
    pub clone_enabled: bool,
    /// The world.
    pub world: &'a World,
    /// The cache.
    pub cache: &'a Arc<GameFileCache>,
    /// Entities drawn this frame (parallel to `scene.instances`).
    pub entities: &'a [VisibleEntity],
    /// Overlay data of this frame.
    pub frame: &'a OverlayFrame,
    /// Collision material names.
    pub material_name: &'a dyn Fn(u8) -> String,
    /// Model bounding boxes.
    pub model_aabb: &'a dyn Fn(ModelId) -> Option<Aabb>,
}

impl SelectionState {
    /// Name of the hovered item (the status bar shows it, CodeWalker `MousedLabel`).
    pub fn hover_name(&self) -> Option<&str> {
        self.hover_desc.as_ref().map(|h| h.name.as_str())
    }

    /// The current selection (for the project window).
    pub fn selection(&self) -> &Selection {
        &self.sel
    }

    /// Edited transforms by item (what the view currently shows).
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn edited(&self) -> &HashMap<ItemRef, Transform> {
        &self.edits
    }

    /// Drain the transform changes made since the last call.
    pub fn take_edits(&mut self) -> Vec<TransformEdit> {
        std::mem::take(&mut self.pending)
    }

    /// Drop the selection.
    pub fn clear(&mut self) {
        self.sel.items.clear();
        self.hover = None;
        self.drag = None;
    }

    /// Forget everything (game reload).
    pub fn reset(&mut self) {
        self.clear();
        self.edits.clear();
        self.pending.clear();
        self.tri_cache.clear();
        self.snap.reset();
    }

    /// Request the camera to frame the selection; returns the box once.
    pub fn take_focus_request(&mut self) -> Option<Aabb> {
        self.focus.take()
    }

    /// "Move camera to selected".
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn focus_selected(&mut self) {
        if self.sel.is_empty() {
            return;
        }
        let mut b = Aabb::EMPTY;
        for i in &self.sel.items {
            b = b.union(&i.world_aabb());
        }
        let r = b.radius().max(2.0);
        let c = b.center();
        self.focus = Some(Aabb::new(c - Vec3::splat(r), c + Vec3::splat(r)));
    }

    /// Edited matrix of an entity (so the world view draws it where the user moved it).
    pub fn entity_matrix(&self, e: &VisibleEntity) -> Mat4 {
        if self.edits.is_empty() {
            return e.world_matrix;
        }
        match self.edits.get(&ItemRef::Entity {
            ymap: e.ymap_hash,
            index: e.entity_index,
            interior: e.interior_index,
        }) {
            Some(t) => t.matrix(),
            None => e.world_matrix,
        }
    }

    /// True when the item has an edited transform.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn is_edited(&self, r: &ItemRef) -> bool {
        self.edits.contains_key(r)
    }

    /// Ask for a selection from outside the frame loop (the project window): applied in the next
    /// frame, retried for a few seconds while the items are not loaded yet. An empty list
    /// clears the selection.
    pub fn request_select(&mut self, refs: Vec<ItemRef>) {
        if refs.is_empty() {
            self.requested = None;
            self.clear();
        } else {
            self.requested = Some((refs, 0));
        }
    }

    /// Select items by reference (project window). Items that are not loaded are skipped.
    pub fn select_refs(&mut self, refs: &[ItemRef], fi: &FrameInput) {
        let d = DescribeCtx {
            world: fi.world,
            cache: fi.cache,
            entities: fi.entities,
            frame: fi.frame,
            edits: &self.edits,
            material_name: fi.material_name,
        };
        let items: Vec<SelectedItem> = refs.iter().filter_map(|r| describe(r, &d)).collect();
        if self.clone_pending() {
            // the copies of a Shift + drag: wait until all of them are there, then the drag goes
            // on with them (the widget stays under the mouse)
            if items.len() == refs.len() && !items.is_empty() {
                self.sel.items = items;
                self.retarget_clone_drag();
            }
            return;
        }
        self.sel.items = items;
        self.sync_widget();
    }

    /// Set the transform of a selected item from outside (property panel, project window).
    pub fn set_transform(&mut self, item: &ItemRef, t: Transform, finished: bool) {
        let Some(si) = self.sel.items.iter_mut().find(|i| &i.item == item) else {
            self.edits.insert(item.clone(), t);
            return;
        };
        let before = si.transform;
        let t = constrain(si.caps, before, t);
        si.transform = t;
        si.sphere.0 += t.position - before.position;
        self.edits.insert(item.clone(), t);
        self.pending.push(TransformEdit {
            item: item.clone(),
            ymap: item.ymap(),
            before,
            after: t,
            finished,
            step: None,
            history: EditHistory::New,
        });
        self.sync_widget();
    }

    /// Undo labels, newest first (`UpdateUndoUI`).
    pub fn undo_labels(&self) -> Vec<String> {
        self.undo.iter().rev().map(|s| s.label.clone()).collect()
    }

    /// Redo labels, next first.
    pub fn redo_labels(&self) -> Vec<String> {
        self.redo.iter().rev().map(|s| s.label.clone()).collect()
    }

    /// Undo (`redo == false`) or redo the last world step. Returns false when there is none.
    pub fn undo_redo(&mut self, redo: bool) -> bool {
        if self.drag.is_some() {
            return false;
        }
        let step = if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        };
        let Some(step) = step else { return false };
        if let Some((id, refs)) = &step.clone {
            if redo {
                self.clone_ops.push(CloneOp::Redo(*id));
            } else {
                self.clone_ops.push(CloneOp::Undo(*id));
                self.forget_items(refs);
            }
        }
        let key = step.key();
        for (item, before, after) in &step.items {
            let t = if redo { *after } else { *before };
            let prev = if redo { *before } else { *after };
            self.show_transform(item, t);
            // the project window applies finished edits like a widget drag
            self.pending.push(TransformEdit {
                item: item.clone(),
                ymap: item.ymap(),
                before: prev,
                after: t,
                finished: true,
                step: Some(key),
                history: if redo {
                    EditHistory::Redo
                } else {
                    EditHistory::Undo
                },
            });
        }
        if redo {
            self.undo.push(step);
        } else {
            self.redo.push(step);
        }
        self.sync_widget();
        true
    }

    /// The copies of a clone are gone: drop them from the selection and the edits.
    fn forget_items(&mut self, refs: &[ItemRef]) {
        for r in refs {
            self.edits.remove(r);
        }
        self.sel.items.retain(|i| !refs.contains(&i.item));
    }

    /// Show `item` at `t` (selection, widget sphere and edits) without telling the project.
    fn show_transform(&mut self, item: &ItemRef, t: Transform) {
        if let Some(si) = self.sel.items.iter_mut().find(|i| &i.item == item) {
            si.sphere.0 += t.position - si.transform.position;
            si.transform = t;
        }
        self.edits.insert(item.clone(), t);
    }

    /// The project window undid (`redo == false`) or redid the project step tagged `key` itself
    /// (its own Ctrl + Z): the world view's step of the same number follows, without sending
    /// edits back (the project has applied them already). Returns true when a step moved.
    pub fn follow_project_history(&mut self, key: u64, redo: bool) -> bool {
        if self.drag.is_some() {
            return false;
        }
        let top = if redo { &self.redo } else { &self.undo };
        if top.last().is_none_or(|s| s.key() != key) {
            return false;
        }
        let Some(step) = (if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        }) else {
            return false;
        };
        if let Some((_, refs)) = &step.clone
            && !redo
        {
            self.forget_items(refs);
        }
        for (item, before, after) in &step.items {
            self.show_transform(item, if redo { *after } else { *before });
        }
        if redo {
            self.undo.push(step);
        } else {
            self.redo.push(step);
        }
        self.sync_widget();
        true
    }

    fn sync_widget(&mut self) {
        let n = self.sel.items.len();
        if n == 0 {
            return;
        }
        if n == 1 {
            let t = self.sel.items[0].transform;
            self.widget.set_transform(t.position, t.rotation, t.scale);
        } else {
            let c = self
                .sel
                .items
                .iter()
                .map(|i| i.transform.position)
                .sum::<Vec3>()
                / n as f32;
            self.widget.set_transform(c, Quat::IDENTITY, Vec3::ONE);
            self.widget.object_space = false;
        }
    }

    /// The widget owns the mouse (hovered or dragged): the camera must not rotate.
    pub fn widget_active(&self) -> bool {
        !self.sel.is_empty()
            && self.widget.visible
            && (self.widget.is_under_mouse() || self.widget.is_dragging())
    }

    /// CodeWalker "edit mode": a widget mode other than select is active on a selection.
    pub fn edit_mode(&self) -> bool {
        !self.sel.is_empty() && self.widget.mode != WidgetMode::Default
    }

    /// `WorldForm_KeyDown` for the edit keys: `if (Widget.Mode == mode) ToggleWidgetSpace(); else
    /// SetWidgetMode(mode)`.
    fn edit_key(&mut self, mode: WidgetMode) {
        if self.widget.mode == mode {
            self.widget.object_space = !self.widget.object_space;
        } else {
            self.widget.mode = mode;
        }
    }

    /// Apply the widget key actions of the world input (`ExitEditMode` = Q, `EditPosition` = W,
    /// `EditRotation` = E, `EditScale` = R in CodeWalker). Q while already in select mode toggles
    /// object / world space like CodeWalker.
    pub fn apply_actions(&mut self, actions: &[super::input::WorldAction]) {
        use super::input::WorldAction as A;
        for a in actions {
            match a {
                A::ExitEditMode => {
                    if self.widget.mode == WidgetMode::Default {
                        self.widget.object_space = !self.widget.object_space;
                    } else {
                        self.widget.mode = WidgetMode::Default;
                    }
                }
                // W / E / R: switch to the mode, or toggle the widget space when already in it
                A::EditPosition if !self.sel.is_empty() => self.edit_key(WidgetMode::Position),
                A::EditRotation if !self.sel.is_empty() => self.edit_key(WidgetMode::Rotation),
                A::EditScale if !self.sel.is_empty() => self.edit_key(WidgetMode::Scale),
                _ => {}
            }
        }
    }

    /// Run hover, click selection and the widget for one frame, and add highlights to the scene.
    pub fn frame(&mut self, fi: &FrameInput, scene: &mut Scene) {
        self.tri_cache.begin_frame(6);
        if self.clone_pending() {
            self.clone_wait += 1;
            if self.clone_wait > CLONE_WAIT_FRAMES {
                self.clone_failed("Clone: the copy did not appear");
            }
        }
        if let Some((refs, tries)) = self.requested.take() {
            let waiting_for_clone = self.clone_pending();
            self.select_refs(&refs, fi);
            let unresolved = if waiting_for_clone {
                self.clone_pending()
            } else {
                self.sel.is_empty()
            };
            if unresolved && tries < 180 {
                self.requested = Some((refs, tries + 1));
            }
        }
        if let Some(r) = fi.hover_ray {
            self.last_ray = Some(r);
        }

        // ---- widget
        let mut widget_active = false;
        if !self.sel.is_empty() && self.widget.visible {
            let ray = fi.hover_ray.or(self.last_ray);
            if let Some(ray) = ray {
                let view = WidgetView {
                    cam_pos: fi.cam,
                    ray,
                    height_px: fi.height_px,
                    ortho_size: fi.ortho_size,
                };
                if !self.widget.is_dragging() {
                    // hover test, then start dragging on mouse down over a handle
                    self.widget.update(&view);
                    if fi.primary_pressed && fi.hovered && self.widget.is_under_mouse() {
                        // `WorldForm_MouseDown`: Shift clones the item before the drag goes on
                        let clone = fi.shift && fi.clone_enabled;
                        if !clone || self.begin_clone() {
                            if !clone {
                                self.begin_drag();
                            }
                            self.widget.set_dragging(true);
                        }
                    }
                }
                if self.widget.is_dragging() {
                    if !fi.primary_down {
                        self.widget.set_dragging(false);
                        self.widget.update(&view);
                        self.end_drag();
                    } else if let Some(ch) = self.widget.update(&view) {
                        // `Widget_OnPositionChange`: `SnapPosition(newpos)`
                        let ch = match ch {
                            WidgetChange::Position { new, old } => WidgetChange::Position {
                                new: self.snap.snap(new, fi.world, fi.cache),
                                old,
                            },
                            other => other,
                        };
                        self.apply_change(ch);
                    }
                    widget_active = true;
                } else if self.widget.is_under_mouse() {
                    widget_active = true;
                }
                // draw
                self.widget.draw(scene, &view);
            }
        }

        // ---- hover (every frame while "Mouse select" is on, like CodeWalker's RenderMoused) and click
        let fi_click = fi.clicked_ray.is_some();
        let can_pick = self.mouse_select && !widget_active && self.drag.is_none();
        let ray_now = if can_pick {
            fi.clicked_ray.or(fi.hover_ray)
        } else {
            None
        };
        if ray_now.is_none() {
            self.hover = None;
            self.hover_desc = None;
            self.hover_picked = None;
        }
        if let Some(ray) = ray_now {
            // the hover pick is only redone when the ray changed (mouse or camera moved), plus a
            // periodic refresh while streaming brings in new entities
            self.hover_tick = self.hover_tick.wrapping_add(1);
            let changed = self.hover_picked != Some(ray) || self.hover_tick.is_multiple_of(30);
            if fi_click || changed {
                let pc = PickCtx {
                    ray,
                    cam: fi.cam,
                    height_px: fi.height_px,
                    world: fi.world,
                    cache: fi.cache,
                    entities: fi.entities,
                    instances: &scene.instances,
                    model_aabb: fi.model_aabb,
                    frame: fi.frame,
                    edits: &self.edits,
                };
                let hit = pick(self.mode, &pc, &mut self.tri_cache);
                self.hover_picked = Some(ray);
                if fi_click {
                    self.click(hit, fi);
                    self.hover = None;
                    self.hover_desc = None;
                } else {
                    self.hover_desc = hit.as_ref().and_then(|h| {
                        let d = DescribeCtx {
                            world: fi.world,
                            cache: fi.cache,
                            entities: fi.entities,
                            frame: fi.frame,
                            edits: &self.edits,
                            material_name: fi.material_name,
                        };
                        describe(&h.item, &d)
                    });
                    self.hover = hit;
                }
            }
        }

        self.publish_live();
        self.draw_state(fi, scene);
    }

    /// Hand the positions of the dragged items to the overlays.
    fn publish_live(&mut self) {
        match &self.drag {
            Some(d) if !d.clone_pending => {
                let m: HashMap<ItemRef, Transform> = d.last.iter().cloned().collect();
                publish_live_drag(Some(m));
                self.live_hold = LIVE_HOLD_FRAMES;
            }
            _ if self.live_hold > 0 => {
                // the drag ended: keep the last positions until the project has published them
                self.live_hold -= 1;
                if self.live_hold == 0 {
                    publish_live_drag(None);
                }
            }
            _ => {}
        }
    }

    fn click(&mut self, hit: Option<Hit>, fi: &FrameInput) {
        let Some(h) = hit else {
            if !fi.ctrl {
                self.clear();
            }
            return;
        };
        let d = DescribeCtx {
            world: fi.world,
            cache: fi.cache,
            entities: fi.entities,
            frame: fi.frame,
            edits: &self.edits,
            material_name: fi.material_name,
        };
        if fi.ctrl {
            if let Some(pos) = self.sel.items.iter().position(|i| i.item == h.item) {
                self.sel.items.remove(pos);
            } else if let Some(si) = describe(&h.item, &d) {
                self.sel.items.push(si);
            }
        } else if let Some(si) = describe(&h.item, &d) {
            self.sel.items = vec![si];
            self.info_tab = 0;
        }
        self.sync_widget();
    }

    fn begin_drag(&mut self) {
        let start: Vec<(ItemRef, Transform)> = self
            .sel
            .items
            .iter()
            .map(|i| (i.item.clone(), i.transform))
            .collect();
        self.drag = Some(DragState {
            last: start.clone(),
            start,
            pivot: Transform {
                position: self.widget.position,
                rotation: self.widget.rotation,
                scale: self.widget.scale,
            },
            clone_pending: false,
        });
    }

    /// Shift + drag on the widget (`WorldForm.CloneItem`): the project creates copies of the
    /// selected items, the copies get selected and the drag goes on with them. Returns false when
    /// the drag must not start (several path nodes).
    fn begin_clone(&mut self) -> bool {
        let refs = self.sel.refs();
        if refs.len() > 1 && matches!(refs[0], ItemRef::PathNode { .. }) {
            self.clone_message = Some("You cannot clone multiple path nodes at once".into());
            return false;
        }
        // `CanCopyPaste` is true for navmesh polys and points, but `NewNavPoly` / `NewNavPoint` are
        // TODO stubs that return null: `SelectObject(null)` deselects
        if refs.iter().all(|r| {
            matches!(
                r,
                ItemRef::NavPoly { .. } | ItemRef::NavPoint { .. } | ItemRef::NavPortal { .. }
            )
        }) {
            self.clone_message = Some("Clone: navmesh items cannot be copied".into());
            self.clear();
            return false;
        }
        let items: Vec<ItemRef> = refs.into_iter().filter(can_clone).collect();
        self.begin_drag();
        if items.is_empty() {
            // `SelectedItem.CanCopyPaste` is false: a plain drag
            return true;
        }
        if let Some(d) = &mut self.drag {
            d.clone_pending = true;
        }
        self.clone_wait = 0;
        self.clone_requests.push(items);
        true
    }

    /// A clone is waiting for its copies.
    pub fn clone_pending(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.clone_pending)
    }

    /// The copies are selected: the drag goes on with them.
    fn retarget_clone_drag(&mut self) {
        let start: Vec<(ItemRef, Transform)> = self
            .sel
            .items
            .iter()
            .map(|i| (i.item.clone(), i.transform))
            .collect();
        if let Some(d) = &mut self.drag {
            d.last = start.clone();
            d.start = start;
            d.clone_pending = false;
        }
    }

    /// Give up a clone: the drag ends, nothing moves.
    pub fn clone_failed(&mut self, message: &str) {
        self.clone_message = Some(message.to_string());
        // `ProjectForm.NewObject` returned null: `SelectObject(null)` deselects
        self.clear();
        if self.clone_pending() {
            self.drag = None;
            self.widget.set_dragging(false);
        }
        self.requested = None;
    }

    /// The project made the copies (`items` are their references, selected next): one world undo
    /// step ("Clone") that removes them again.
    pub fn clone_created(&mut self, id: u64, label: &str, items: Vec<ItemRef>) {
        self.redo.clear();
        let step = self.next_step;
        self.next_step += 1;
        self.undo.push(WorldUndoStep {
            id: step,
            label: label.to_string(),
            items: Vec::new(),
            clone: Some((id, items.clone())),
        });
        self.request_select(items);
    }

    /// Items waiting to be cloned (the project window creates the copies).
    pub fn take_clone_request(&mut self) -> Option<Vec<ItemRef>> {
        if self.clone_requests.is_empty() {
            None
        } else {
            Some(self.clone_requests.remove(0))
        }
    }

    /// A message of a refused clone.
    pub fn take_clone_message(&mut self) -> Option<String> {
        self.clone_message.take()
    }

    /// Undo / redo of clones for the project window.
    pub fn take_clone_ops(&mut self) -> Vec<CloneOp> {
        std::mem::take(&mut self.clone_ops)
    }

    /// The indices of project items changed: forget the view's stale per-item transforms, but
    /// keep the selection and the drag of a clone that is waiting for its copies.
    pub fn reset_after_structure_change(&mut self) {
        if self.clone_pending() {
            self.edits.clear();
            self.pending.clear();
            self.tri_cache.clear();
        } else {
            self.reset();
        }
    }

    fn end_drag(&mut self) {
        if self.clone_pending() {
            // released before the copies came: nothing to record, the copies get selected later
            self.drag = None;
            self.sync_widget();
            return;
        }
        if let Some(d) = self.drag.take() {
            let mut step = None;
            // `MarkUndoEnd`: one undo step per drag that changed something
            let changed: Vec<(ItemRef, Transform, Transform)> = d
                .last
                .iter()
                .filter_map(|(item, t)| {
                    let (_, b) = d.start.iter().find(|(i, _)| i == item)?;
                    (b != t).then(|| (item.clone(), *b, *t))
                })
                .collect();
            // `NavPoly` has no undo step in CodeWalker ("todo...")
            let changed: Vec<_> = changed
                .into_iter()
                .filter(|(i, ..)| !matches!(i, ItemRef::NavPoly { .. }))
                .collect();
            if !changed.is_empty() {
                let what = match self.widget.mode {
                    WidgetMode::Rotation => "Rotation",
                    WidgetMode::Scale => "Scale",
                    _ => "Position",
                };
                let label = if changed.len() > 1 {
                    format!("{} items: {what}", changed.len())
                } else {
                    let name = self
                        .sel
                        .items
                        .iter()
                        .find(|i| i.item == changed[0].0)
                        .map(|i| i.name.clone())
                        .unwrap_or_default();
                    format!("{name}: {what}")
                };
                self.redo.clear();
                let id = self.next_step;
                self.next_step += 1;
                step = Some(id);
                self.undo.push(WorldUndoStep {
                    id,
                    label,
                    items: changed,
                    clone: None,
                });
            }
            for (item, t) in d.last {
                if let Some((_, b)) = d.start.iter().find(|(i, _)| *i == item)
                    && *b != t
                {
                    self.pending.push(TransformEdit {
                        ymap: item.ymap(),
                        item,
                        before: *b,
                        after: t,
                        finished: true,
                        step,
                        history: EditHistory::New,
                    });
                }
            }
        }
        self.sync_widget();
    }

    fn apply_change(&mut self, ch: WidgetChange) {
        let Some(d) = &self.drag else { return };
        if d.clone_pending {
            return;
        }
        let pivot = d.pivot;
        let starts = d.start.clone();
        let mut lasts = Vec::new();
        for (item, st) in &starts {
            let Some(si) = self.sel.items.iter_mut().find(|i| &i.item == item) else {
                continue;
            };
            let mut t = *st;
            match ch {
                WidgetChange::Position { new, .. } => {
                    t.position = st.position + (new - pivot.position);
                }
                WidgetChange::Rotation { new, .. } => {
                    let dq = new * pivot.rotation.inverse();
                    t.position = pivot.position + dq * (st.position - pivot.position);
                    t.rotation = (dq * st.rotation).normalize();
                }
                WidgetChange::Scale { new, .. } => {
                    let ratio = new / pivot.scale.max(Vec3::splat(1e-6));
                    t.position = pivot.position + (st.position - pivot.position) * ratio;
                    t.scale = st.scale * ratio;
                }
            }
            let t = constrain(si.caps, *st, t);
            let before = si.transform;
            si.transform = t;
            si.sphere.0 += t.position - before.position;
            if matches!(si.item, ItemRef::CollisionPoly { .. }) && !si.outline.is_empty() {
                // the outline follows the widget while the mesh waits for the release
                let delta = t.matrix() * before.matrix().inverse();
                for p in &mut si.outline {
                    *p = delta.transform_point3(*p);
                }
            }
            self.edits.insert(item.clone(), t);
            lasts.push((item.clone(), t));
            self.pending.push(TransformEdit {
                item: item.clone(),
                ymap: item.ymap(),
                before: *st,
                after: t,
                finished: false,
                step: None,
                history: EditHistory::New,
            });
        }
        // keep only the latest unfinished edit per item to avoid flooding the queue
        let mut seen = std::collections::HashSet::new();
        let mut keep: Vec<TransformEdit> = Vec::new();
        for e in self.pending.drain(..).rev() {
            if e.finished || seen.insert(e.item.clone()) {
                keep.push(e);
            }
        }
        keep.reverse();
        self.pending = keep;
        if let Some(d) = &mut self.drag {
            d.last = lasts;
        }
    }

    fn draw_state(&mut self, fi: &FrameInput, scene: &mut Scene) {
        // CodeWalker: hovered item white (`WhiteBoxes`), selected items green (`SelectionBoxes`),
        // entity pivot axes for selected entities. No hover tint, no model tint.
        fn item_lines(si: &SelectedItem, col: [u8; 4], scene: &mut Scene) {
            if let Some((lo, hi)) = si.local_box {
                let a = Aabb::new(lo, hi);
                let m = si.transform.matrix();
                for (p, q) in a.edges() {
                    scene
                        .overlay_lines
                        .push(cw_render::LineVertex::new(m.transform_point3(p), col));
                    scene
                        .overlay_lines
                        .push(cw_render::LineVertex::new(m.transform_point3(q), col));
                }
            }
            let n = si.outline.len();
            for i in 0..n {
                scene
                    .overlay_lines
                    .push(cw_render::LineVertex::new(si.outline[i], col));
                scene
                    .overlay_lines
                    .push(cw_render::LineVertex::new(si.outline[(i + 1) % n], col));
            }
        }
        if let Some(h) = &self.hover_desc
            && (!self.sel.items.iter().any(|i| i.item == h.item) || h.local_box.is_some())
        {
            item_lines(h, [255, 255, 255, 255], scene);
        }
        for si in &self.sel.items {
            item_lines(si, [0, 255, 0, 255], scene);
            if matches!(si.item, ItemRef::Entity { .. }) {
                // RenderSelectionEntityPivot: 120 px axes in red / green / blue
                let pos = si.transform.position;
                let size = 120.0 / fi.height_px.max(1.0) * (pos - fi.cam).length();
                let cols = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
                for (i, ax) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
                    let d = si.transform.rotation * ax;
                    let end = pos + d * size;
                    let rad = size * 0.066;
                    let side = d.any_orthogonal_vector().normalize() * rad;
                    let back = pos + d * size * 0.8;
                    for (p, q) in [(pos, end), (end, back + side), (end, back - side)] {
                        scene
                            .overlay_lines
                            .push(cw_render::LineVertex::new(p, cols[i]));
                        scene
                            .overlay_lines
                            .push(cw_render::LineVertex::new(q, cols[i]));
                    }
                }
            }
        }
    }
}

/// Items the project can copy (`MapSelection.CanCopyPaste`, as far as the world view can move
/// them through the project).
pub fn can_clone(r: &ItemRef) -> bool {
    matches!(
        r,
        ItemRef::Entity { interior: None, .. }
            | ItemRef::MloInstance { .. }
            | ItemRef::CarGen { .. }
            | ItemRef::BoxOccluder { .. }
            | ItemRef::LodLight { .. }
            | ItemRef::PathNode { .. }
            | ItemRef::TrainNode { .. }
            | ItemRef::ScenarioPoint { .. }
            | ItemRef::ScenarioEntityPoint { .. }
            | ItemRef::ScenarioNode { .. }
            | ItemRef::Audio { .. }
            | ItemRef::CollisionPoly { .. }
            | ItemRef::CollisionBounds { .. }
    )
}

/// Keep only the components an item allows to change.
fn constrain(caps: Caps, before: Transform, mut t: Transform) -> Transform {
    if !caps.translate {
        t.position = before.position;
    }
    if !caps.rotate {
        t.rotation = before.rotation;
    }
    if !caps.scale {
        t.scale = before.scale;
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ray(o: Vec3, d: Vec3) -> Ray {
        Ray {
            origin: o,
            dir: d.normalize(),
        }
    }

    #[test]
    fn modes_have_names_and_all_listed() {
        assert_eq!(SelectionMode::ALL.len(), 21);
        let names: std::collections::HashSet<_> =
            SelectionMode::ALL.iter().map(|m| m.name()).collect();
        assert_eq!(names.len(), 21);
        assert_eq!(SelectionMode::default(), SelectionMode::Entity);
    }

    #[test]
    fn obb_pick_respects_rotation() {
        // a thin long box along X rotated 90 degrees about Z becomes long along Y
        let m = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let (lo, hi) = (Vec3::new(-5.0, -0.5, -0.5), Vec3::new(5.0, 0.5, 0.5));
        let hit = ray_obb(&ray(Vec3::new(0.0, 4.0, 10.0), Vec3::NEG_Z), lo, hi, &m);
        assert!(hit.is_some());
        let miss = ray_obb(&ray(Vec3::new(4.0, 0.0, 10.0), Vec3::NEG_Z), lo, hi, &m);
        assert!(miss.is_none());
        assert!((hit.unwrap() - 9.5).abs() < 1e-4);
    }

    #[test]
    fn point_ray_distance_basics() {
        let r = ray(Vec3::ZERO, Vec3::X);
        let (d, t) = point_ray_distance(&r, Vec3::new(5.0, 2.0, 0.0));
        assert!((d - 2.0).abs() < 1e-5 && (t - 5.0).abs() < 1e-5);
        // behind the origin: distance to the origin
        let (d, t) = point_ray_distance(&r, Vec3::new(-3.0, 4.0, 0.0));
        assert!((d - 5.0).abs() < 1e-5 && t == 0.0);
    }

    #[test]
    fn mesh_raycast_is_per_triangle() {
        // an L shaped surface: the AABB of the mesh covers the empty corner, the triangles do not
        let mesh = TriMesh::from_tris(vec![
            [
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
            ],
            [
                Vec3::new(4.0, 4.0, 0.0),
                Vec3::new(5.0, 4.0, 0.0),
                Vec3::new(4.0, 5.0, 0.0),
            ],
        ]);
        let inside_box_only = ray(Vec3::new(3.0, 3.0, 5.0), Vec3::NEG_Z);
        assert!(mesh.raycast(&inside_box_only).is_none());
        let hit = mesh
            .raycast(&ray(Vec3::new(4.2, 4.2, 5.0), Vec3::NEG_Z))
            .unwrap();
        assert_eq!(hit.1, 1);
        assert!((hit.0 - 5.0).abs() < 1e-5);
    }

    #[test]
    fn mesh_raycast_transformed_matches_world_t() {
        let mesh = TriMesh::from_tris(vec![[
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ]]);
        let m = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            Quat::IDENTITY,
            Vec3::new(10.0, 0.0, 3.0),
        );
        let r = ray(Vec3::new(10.0, 0.0, 13.0), Vec3::NEG_Z);
        let (t, _) = mesh.raycast_transformed(&m, &r).unwrap();
        assert!((t - 10.0).abs() < 1e-4, "t = {t}");
    }

    #[test]
    fn nearest_point_pick_prefers_closest_along_ray() {
        let c = PickCtxForTest::new(ray(Vec3::ZERO, Vec3::X));
        let pts = vec![
            (
                ItemRef::TrainNode { track: 0, node: 0 },
                Vec3::new(50.0, 0.1, 0.0),
            ),
            (
                ItemRef::TrainNode { track: 0, node: 1 },
                Vec3::new(20.0, 0.1, 0.0),
            ),
            (
                ItemRef::TrainNode { track: 0, node: 2 },
                Vec3::new(10.0, 8.0, 0.0),
            ),
        ];
        let h = c.nearest(pts).unwrap();
        assert_eq!(h.item, ItemRef::TrainNode { track: 0, node: 1 });
    }

    /// Minimal stand-in for [`PickCtx`] in tests (which would need a whole world).
    struct PickCtxForTest {
        ray: Ray,
    }
    impl PickCtxForTest {
        fn new(ray: Ray) -> Self {
            Self { ray }
        }
        fn nearest(&self, pts: Vec<(ItemRef, Vec3)>) -> Option<Hit> {
            let mut best: Option<Hit> = None;
            for (item, p) in pts {
                let (d, t) = point_ray_distance(&self.ray, p);
                let tol = (10.0f32 / 1000.0 * p.length()).max(0.25);
                if d < tol && best.as_ref().is_none_or(|h| t < h.t) {
                    best = Some(Hit {
                        item,
                        t,
                        point: p,
                        outline: vec![],
                    });
                }
            }
            best
        }
    }

    #[test]
    fn transform_roundtrip() {
        let t = Transform {
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_z(0.7),
            scale: Vec3::new(2.0, 2.0, 3.0),
        };
        let b = Transform::from_matrix(&t.matrix());
        assert!((b.position - t.position).length() < 1e-5);
        assert!((b.scale - t.scale).length() < 1e-5);
        assert!(b.rotation.dot(t.rotation).abs() > 0.9999);
    }

    #[test]
    fn constrain_keeps_disallowed_components() {
        let before = Transform::IDENTITY;
        let t = Transform {
            position: Vec3::ONE,
            rotation: Quat::from_rotation_x(1.0),
            scale: Vec3::splat(3.0),
        };
        let c = constrain(
            Caps {
                translate: true,
                rotate: false,
                scale: false,
            },
            before,
            t,
        );
        assert_eq!(c.position, Vec3::ONE);
        assert_eq!(c.rotation, Quat::IDENTITY);
        assert_eq!(c.scale, Vec3::ONE);
    }

    fn entity_item(index: usize, x: f32) -> SelectedItem {
        SelectedItem {
            item: ItemRef::Entity {
                ymap: 5,
                index,
                interior: None,
            },
            name: "prop".into(),
            transform: Transform {
                position: Vec3::new(x, 0.0, 0.0),
                ..Transform::IDENTITY
            },
            caps: Caps {
                translate: true,
                rotate: true,
                scale: true,
            },
            local_box: None,
            outline: vec![],
            sphere: (Vec3::new(x, 0.0, 0.0), 1.0),
            sections: vec![],
        }
    }

    #[test]
    fn shift_drag_clones_then_moves_the_copy() {
        let mut s = SelectionState::default();
        s.sel.items = vec![entity_item(0, 1.0)];
        s.sync_widget();
        s.widget.mode = WidgetMode::Position;
        assert!(s.begin_clone());
        assert!(s.clone_pending());
        // the project gets the request
        assert_eq!(
            s.take_clone_request(),
            Some(vec![s.sel.items[0].item.clone()])
        );
        assert!(s.take_clone_request().is_none());
        // the widget moves while the copy is not there: nothing changes
        s.apply_change(WidgetChange::Position {
            new: Vec3::new(9.0, 0.0, 0.0),
            old: Vec3::ZERO,
        });
        assert_eq!(s.sel.items[0].transform.position.x, 1.0);
        assert!(s.edited().is_empty());
        // the structure changed meanwhile: the drag and selection survive
        s.reset_after_structure_change();
        assert!(s.clone_pending() && !s.sel.is_empty());

        // the copy exists and is selected: the drag goes on with it
        let copy = entity_item(1, 1.0);
        s.clone_created(7, "Clone Entity", vec![copy.item.clone()]);
        assert_eq!(s.undo_labels(), vec!["Clone Entity".to_string()]);
        s.sel.items = vec![copy];
        s.retarget_clone_drag();
        assert!(!s.clone_pending());
        s.apply_change(WidgetChange::Position {
            new: Vec3::new(9.0, 0.0, 0.0),
            old: Vec3::ZERO,
        });
        assert_eq!(s.sel.items[0].transform.position.x, 9.0);
        s.end_drag();
        s.take_edits();
        // the original stays where it was: only the copy has an edit
        assert_eq!(s.edited().len(), 1);
        assert_eq!(
            s.undo_labels(),
            vec!["prop: Position".to_string(), "Clone Entity".to_string()]
        );

        // undo: the move first, then the clone (the project removes the copy)
        assert!(s.undo_redo(false));
        assert!(s.take_clone_ops().is_empty());
        assert!(s.undo_redo(false));
        assert_eq!(s.take_clone_ops(), vec![CloneOp::Undo(7)]);
        assert!(s.sel.is_empty());
        // the copy's edit is gone with it
        assert!(!s.edited().contains_key(&ItemRef::Entity {
            ymap: 5,
            index: 1,
            interior: None
        }));
        assert!(s.undo_labels().is_empty());
        // redo: the clone, then the move
        assert!(s.undo_redo(true));
        assert_eq!(s.take_clone_ops(), vec![CloneOp::Redo(7)]);
        assert!(s.undo_redo(true));
        assert!(s.take_clone_ops().is_empty());
    }

    #[test]
    fn world_undo_edits_carry_the_step_and_the_project_can_make_the_world_follow() {
        let mut s = SelectionState::default();
        s.sel.items = vec![entity_item(0, 1.0)];
        s.sync_widget();
        s.widget.mode = WidgetMode::Position;
        s.begin_drag();
        s.apply_change(WidgetChange::Position {
            new: Vec3::new(4.0, 0.0, 0.0),
            old: Vec3::ZERO,
        });
        s.end_drag();
        let key = s.undo[0].key();
        let edits = s.take_edits();
        // the finished edit of the drag names its step, the live ones do not
        assert!(
            edits
                .iter()
                .filter(|e| !e.finished)
                .all(|e| e.step.is_none())
        );
        let fin = edits.iter().find(|e| e.finished).unwrap();
        assert_eq!((fin.step, fin.history), (Some(key), EditHistory::New));

        // the world view's undo / redo say which step they replay
        assert!(s.undo_redo(false));
        let e = s.take_edits();
        assert_eq!(
            (e[0].step, e[0].history, e[0].after.position.x),
            (Some(key), EditHistory::Undo, 1.0)
        );
        assert!(s.undo_redo(true));
        let e = s.take_edits();
        assert_eq!((e[0].step, e[0].history), (Some(key), EditHistory::Redo));

        // the project undid / redid the step itself: the view follows and sends nothing back
        assert!(!s.follow_project_history(key + 1, false));
        assert!(s.follow_project_history(key, false));
        assert!(s.take_edits().is_empty());
        assert_eq!(s.sel.items[0].transform.position.x, 1.0);
        assert!(s.undo_labels().is_empty());
        assert_eq!(s.redo_labels().len(), 1);
        assert!(!s.follow_project_history(key, false));
        assert!(s.follow_project_history(key, true));
        assert_eq!(s.sel.items[0].transform.position.x, 4.0);
        assert_eq!(s.undo_labels().len(), 1);
    }

    #[test]
    fn the_project_undoing_a_clone_removes_the_copies_from_the_view() {
        let mut s = SelectionState::default();
        let copy = entity_item(1, 1.0);
        s.sel.items = vec![copy.clone()];
        s.clone_created(7, "Clone Entity", vec![copy.item.clone()]);
        let key = 7 | CLONE_STEP_BIT;
        assert_eq!(s.undo[0].key(), key);
        assert!(s.follow_project_history(key, false));
        assert!(s.sel.is_empty());
        assert!(s.take_clone_ops().is_empty(), "the project did it itself");
        assert!(s.follow_project_history(key, true));
        assert_eq!(s.undo_labels(), vec!["Clone Entity".to_string()]);
    }

    #[test]
    fn cloning_refuses_several_path_nodes_and_plain_drags_unclonable_items() {
        let mut s = SelectionState::default();
        let node = |i: usize| {
            let mut it = entity_item(0, 0.0);
            it.item = ItemRef::PathNode { cell: 1, node: i };
            it
        };
        s.sel.items = vec![node(0), node(1)];
        s.sync_widget();
        assert!(!s.begin_clone());
        assert!(!s.clone_pending() && s.drag.is_none());
        assert_eq!(
            s.take_clone_message().as_deref(),
            Some("You cannot clone multiple path nodes at once")
        );
        // navmesh items: CodeWalker's NewNavPoly / NewNavPoint return null, which deselects
        let mut nav = entity_item(0, 0.0);
        nav.item = ItemRef::NavPoint {
            cell: (1, 1),
            index: 0,
        };
        s.sel.items = vec![nav];
        assert!(!s.begin_clone());
        assert!(s.sel.is_empty() && s.drag.is_none() && s.take_clone_request().is_none());
        // a collision vertex cannot be copied (`CanCopyPaste`): a normal drag starts
        let mut it = entity_item(0, 0.0);
        it.item = ItemRef::CollisionVertex {
            ybn: 1,
            child: 0,
            vertex: 0,
        };
        s.sel.items = vec![it];
        s.sync_widget();
        assert!(s.begin_clone());
        assert!(!s.clone_pending() && s.drag.is_some());
        assert!(s.take_clone_request().is_none());
        // a single path node can be cloned
        s.drag = None;
        s.sel.items = vec![node(3)];
        assert!(s.begin_clone());
        assert!(s.clone_pending());
        assert!(can_clone(&ItemRef::TrainNode { track: 0, node: 0 }));
        assert!(can_clone(&ItemRef::CollisionPoly {
            ybn: 1,
            child: 1,
            poly: 0
        }));
        assert!(can_clone(&ItemRef::CollisionBounds { ybn: 1, child: 1 }));
        assert!(can_clone(&ItemRef::ScenarioEntityPoint {
            region: 1,
            entity: 0,
            point: 0
        }));
    }

    #[test]
    fn a_clone_that_never_arrives_is_given_up() {
        let mut s = SelectionState::default();
        s.sel.items = vec![entity_item(0, 1.0)];
        s.sync_widget();
        assert!(s.begin_clone());
        s.widget.set_dragging(true);
        s.clone_failed("Clone: nothing to copy");
        assert!(!s.clone_pending() && s.drag.is_none());
        assert!(!s.widget.is_dragging());
        assert_eq!(
            s.take_clone_message().as_deref(),
            Some("Clone: nothing to copy")
        );
    }

    #[test]
    fn group_rotation_orbits_around_pivot() {
        // two items, rotate the group by 90 degrees about Z around the pivot
        let mut s = SelectionState::default();
        let mk = |x: f32, id: usize| SelectedItem {
            item: ItemRef::TrainNode { track: 0, node: id },
            name: String::new(),
            transform: Transform {
                position: Vec3::new(x, 0.0, 0.0),
                ..Transform::IDENTITY
            },
            caps: Caps {
                translate: true,
                rotate: true,
                scale: true,
            },
            local_box: None,
            outline: vec![],
            sphere: (Vec3::new(x, 0.0, 0.0), 1.0),
            sections: vec![],
        };
        s.sel.items = vec![mk(0.0, 0), mk(10.0, 1)];
        s.sync_widget();
        assert_eq!(s.widget.position, Vec3::new(5.0, 0.0, 0.0));
        s.begin_drag();
        let q = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        s.apply_change(WidgetChange::Rotation {
            new: q,
            old: Quat::IDENTITY,
        });
        let p0 = s.sel.items[0].transform.position;
        let p1 = s.sel.items[1].transform.position;
        assert!((p0 - Vec3::new(5.0, -5.0, 0.0)).length() < 1e-4, "{p0:?}");
        assert!((p1 - Vec3::new(5.0, 5.0, 0.0)).length() < 1e-4, "{p1:?}");
        s.end_drag();
        // live (unfinished) edits are emitted during the drag; the release adds one finished edit per item
        let edits = s.take_edits();
        let finished: Vec<_> = edits.iter().filter(|e| e.finished).collect();
        assert_eq!(finished.len(), 2);
    }

    #[test]
    fn position_edits_are_coalesced_per_drag_step() {
        let mut s = SelectionState::default();
        s.sel.items = vec![SelectedItem {
            item: ItemRef::TrainNode { track: 0, node: 0 },
            name: String::new(),
            transform: Transform::IDENTITY,
            caps: Caps {
                translate: true,
                rotate: false,
                scale: false,
            },
            local_box: None,
            outline: vec![],
            sphere: (Vec3::ZERO, 1.0),
            sections: vec![],
        }];
        s.sync_widget();
        s.begin_drag();
        for i in 1..=5 {
            s.apply_change(WidgetChange::Position {
                new: Vec3::X * i as f32,
                old: Vec3::ZERO,
            });
        }
        assert_eq!(s.pending.len(), 1);
        assert_eq!(s.pending[0].after.position, Vec3::X * 5.0);
        assert_eq!(s.pending[0].before.position, Vec3::ZERO);
        s.end_drag();
        let e = s.take_edits();
        assert_eq!(e.len(), 2);
        assert!(!e[0].finished && e[1].finished);
    }

    #[test]
    fn widget_drag_is_undoable_without_a_project() {
        let mut s = SelectionState::default();
        s.sel.items = vec![SelectedItem {
            item: ItemRef::TrainNode { track: 0, node: 0 },
            name: "node".into(),
            transform: Transform::IDENTITY,
            caps: Caps {
                translate: true,
                rotate: false,
                scale: false,
            },
            local_box: None,
            outline: vec![],
            sphere: (Vec3::ZERO, 1.0),
            sections: vec![],
        }];
        s.sync_widget();
        s.widget.mode = WidgetMode::Position;
        s.begin_drag();
        s.apply_change(WidgetChange::Position {
            new: Vec3::Z * 10.0,
            old: Vec3::ZERO,
        });
        s.end_drag();
        assert_eq!(s.undo_labels(), vec!["node: Position".to_string()]);
        s.take_edits();

        assert!(s.undo_redo(false));
        assert_eq!(s.sel.items[0].transform.position, Vec3::ZERO);
        let e = s.take_edits();
        assert_eq!(e.len(), 1);
        assert!(e[0].finished && e[0].after.position == Vec3::ZERO);
        assert!(s.undo_labels().is_empty());
        assert_eq!(s.redo_labels(), vec!["node: Position".to_string()]);

        assert!(s.undo_redo(true));
        assert_eq!(s.sel.items[0].transform.position, Vec3::Z * 10.0);
        assert!(!s.undo_redo(true));
    }

    fn coll_root() -> Arc<Bounds> {
        use cw_resource::bounds::{
            BoundComposite, BoundGeometry, BoundPolygon, BoundPolygonTriangle, BoundsData,
            BoundsType,
        };
        let mut g = BoundGeometry {
            vertices: vec![Vec3::ZERO, Vec3::X * 4.0, Vec3::Y * 4.0],
            ..Default::default()
        };
        g.polygons
            .push(BoundPolygon::Triangle(BoundPolygonTriangle {
                tri_area: 8.0,
                tri_index: [0, 1, 2],
                edge_index: [0xFFFF; 3],
            }));
        g.polygon_material_indices = vec![0];
        g.materials = vec![Default::default()];
        let child = cw_resource::bounds_write::new_bounds(
            BoundsType::Geometry,
            BoundsData::Geometry(Box::new(g)),
        );
        let mut c = BoundComposite::default();
        c.children.push(Some(child));
        Arc::new(cw_resource::bounds_write::new_bounds(
            BoundsType::Composite,
            BoundsData::Composite(Box::new(c)),
        ))
    }

    #[test]
    fn a_collision_hit_selects_the_poly_or_a_close_vertex() {
        let root = coll_root();
        let m = CollisionMesh::from_bounds(7, &root);
        assert_eq!(m.tris.len(), 1);
        // the middle of the triangle: the polygon with its outline
        let (item, outline) = collision_item(&m, 0, &root, Vec3::new(1.0, 1.0, 0.0)).unwrap();
        assert_eq!(
            item,
            ItemRef::CollisionPoly {
                ybn: 7,
                child: 1,
                poly: 0
            }
        );
        assert_eq!(outline.len(), 3);
        // within 0.1 of a corner: the vertex (CodeWalker's `vertexDist`)
        let (item, _) = collision_item(&m, 0, &root, Vec3::new(3.95, 0.02, 0.0)).unwrap();
        assert_eq!(
            item,
            ItemRef::CollisionVertex {
                ybn: 7,
                child: 1,
                vertex: 1
            }
        );
        // a mesh of another version is not trusted
        let other = Arc::new(CollisionMesh {
            name: 7,
            tris: Vec::new(),
            min: Vec3::ZERO,
            max: Vec3::ZERO,
        });
        assert!(collision_item(&other, 0, &root, Vec3::ZERO).is_none());
    }

    #[test]
    fn the_poly_outline_follows_a_drag_and_navpoly_has_no_undo_step() {
        let mut s = SelectionState::default();
        let mut poly = entity_item(0, 0.0);
        poly.item = ItemRef::CollisionPoly {
            ybn: 1,
            child: 1,
            poly: 0,
        };
        poly.outline = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
        poly.caps = Caps {
            translate: true,
            rotate: true,
            scale: true,
        };
        s.sel.items = vec![poly];
        s.sync_widget();
        s.begin_drag();
        s.apply_change(WidgetChange::Position {
            old: Vec3::ZERO,
            new: Vec3::new(0.0, 0.0, 3.0),
        });
        let o = &s.sel.items[0].outline;
        assert!((o[1] - Vec3::new(1.0, 0.0, 3.0)).length() < 1e-5);
        s.end_drag();
        assert_eq!(s.undo.len(), 1);
        // a navmesh poly moves, but CodeWalker has no undo step for it
        let mut nav = entity_item(0, 0.0);
        nav.item = ItemRef::NavPoly {
            cell: (1, 1),
            poly: 0,
        };
        nav.caps = Caps {
            translate: true,
            rotate: false,
            scale: false,
        };
        s.sel.items = vec![nav];
        s.sync_widget();
        s.begin_drag();
        s.apply_change(WidgetChange::Position {
            old: Vec3::ZERO,
            new: Vec3::new(2.0, 0.0, 0.0),
        });
        s.end_drag();
        assert_eq!(s.undo.len(), 1);
        let edits = s.take_edits();
        assert!(
            edits.iter().any(|e| e.finished
                && matches!(e.item, ItemRef::NavPoly { .. })
                && e.step.is_none())
        );
    }
}
