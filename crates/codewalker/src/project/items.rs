//! Project items (entities, car generators, archetypes, path nodes, ...): references into the
//! project files, value snapshots used by the edit panels, undo and copy / paste, and the
//! insert / remove / set primitives (`YmapFile.AddEntity`, `RemoveEntity`, ...).

use cw_core::JenkIndex;
use cw_formats::ynd::{NodeLink, YndNode};
use cw_formats::ynv::{YnvPoint, YnvPoly, YnvPortal};
use cw_meta::YmapFile;
use cw_meta::ymap::{
    BoxOccluder, CCarGen, CEntityDef, CTimeCycleModifier, GrassBatch, OccludeModel, YmapEntity,
};
use cw_meta::ytyp::{
    Archetype, ArchetypeKind, CBaseArchetypeDef, CMloRoomDef, MloEntitySet, MloPortal,
};
use glam::{Vec3, Vec4};

use cw_formats::rel::RelData;
use cw_world::scenarios::{
    YmtChainEdge, YmtChainNode, YmtCluster, YmtEntityOverride, YmtScenarioPoint,
};

use super::model::{FileData, FileId, Project};
use super::trains::TrainNode;
use super::ymaptools::rebuild_roots;

/// What kind of item an [`ItemRef`] points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    /// Ymap entity (`YmapEntityDef`).
    Entity,
    /// Ymap car generator.
    CarGen,
    /// Ymap LOD light.
    LodLight,
    /// Ymap box occluder.
    BoxOccluder,
    /// Ymap occlude model.
    OccludeModel,
    /// Ymap grass instance batch.
    GrassBatch,
    /// Ymap time cycle modifier.
    TimeCycleModifier,
    /// Ytyp archetype.
    Archetype,
    /// Entity of an MLO archetype (`archetype` index in the ytyp).
    MloEntity {
        /// Archetype index.
        archetype: usize,
    },
    /// MLO room.
    MloRoom {
        /// Archetype index.
        archetype: usize,
    },
    /// MLO portal.
    MloPortal {
        /// Archetype index.
        archetype: usize,
    },
    /// MLO entity set.
    MloEntitySet {
        /// Archetype index.
        archetype: usize,
    },
    /// Ynd path node.
    YndNode,
    /// Ynv polygon.
    YnvPoly,
    /// Ynv point.
    YnvPoint,
    /// Ynv portal.
    YnvPortal,
    /// Train track node.
    TrainNode,
    /// Ybn bounds: index 0 is the root, `i + 1` the composite child `i`.
    Bounds,
    /// Vertex of a ybn geometry (`bounds` as in [`ItemKind::Bounds`]).
    BoundVertex {
        /// Bounds index.
        bounds: usize,
    },
    /// Polygon of a ybn geometry.
    BoundPoly {
        /// Bounds index.
        bounds: usize,
    },
    /// Scenario point (`Points/MyPoints`).
    ScenarioPoint,
    /// Scenario chaining graph node.
    ScenarioNode,
    /// Scenario chaining graph edge.
    ScenarioEdge,
    /// Scenario point cluster.
    ScenarioCluster,
    /// Scenario entity override (`EntityOverrides`).
    ScenarioEntity,
    /// Audio rel item (ambient zone, rule, static emitter, list, interior, room, ...).
    AudioItem,
}

impl ItemKind {
    /// Name used in labels / undo step names.
    pub fn label(self) -> &'static str {
        match self {
            Self::Entity => "Entity",
            Self::CarGen => "CarGen",
            Self::LodLight => "LodLight",
            Self::BoxOccluder => "BoxOccluder",
            Self::OccludeModel => "OccludeModel",
            Self::GrassBatch => "GrassBatch",
            Self::TimeCycleModifier => "TimeCycleModifier",
            Self::Archetype => "Archetype",
            Self::MloEntity { .. } => "MloEntity",
            Self::MloRoom { .. } => "MloRoom",
            Self::MloPortal { .. } => "MloPortal",
            Self::MloEntitySet { .. } => "MloEntitySet",
            Self::YndNode => "PathNode",
            Self::YnvPoly => "NavPoly",
            Self::YnvPoint => "NavPoint",
            Self::YnvPortal => "NavPortal",
            Self::TrainNode => "TrainNode",
            Self::Bounds => "Bounds",
            Self::BoundVertex { .. } => "BoundVertex",
            Self::BoundPoly { .. } => "BoundPoly",
            Self::ScenarioPoint => "ScenarioPoint",
            Self::ScenarioNode => "ScenarioNode",
            Self::ScenarioEdge => "ScenarioEdge",
            Self::ScenarioCluster => "ScenarioCluster",
            Self::ScenarioEntity => "ScenarioEntity",
            Self::AudioItem => "AudioItem",
        }
    }
}

/// Reference to one item of a project file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ItemRef {
    /// The file.
    pub file: FileId,
    /// Item kind.
    pub kind: ItemKind,
    /// Index in its list.
    pub index: usize,
}

/// A LOD light of a ymap (one element of the `CLODLight` SOA arrays).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LodLight {
    /// Direction.
    pub direction: Vec3,
    /// Falloff.
    pub falloff: f32,
    /// Falloff exponent.
    pub falloff_exponent: f32,
    /// Time and state flags.
    pub time_and_state_flags: u32,
    /// Hash.
    pub hash: u32,
    /// Cone inner angle.
    pub cone_inner_angle: u8,
    /// Cone outer angle or capsule extent.
    pub cone_outer_angle_or_cap_ext: u8,
    /// Corona intensity.
    pub corona_intensity: u8,
}

/// An MLO room with its name.
#[derive(Clone, Debug, Default)]
pub struct MloRoom {
    /// Room definition.
    pub def: CMloRoomDef,
    /// Room name.
    pub name: String,
}

/// Snapshot of one item.
#[derive(Clone, Debug)]
pub enum ItemValue {
    /// Entity.
    Entity(Box<YmapEntity>),
    /// Car generator.
    CarGen(CCarGen),
    /// LOD light.
    LodLight(LodLight),
    /// Box occluder.
    BoxOccluder(BoxOccluder),
    /// Occlude model.
    OccludeModel(OccludeModel),
    /// Grass batch.
    GrassBatch(Box<GrassBatch>),
    /// Time cycle modifier.
    TimeCycleModifier(CTimeCycleModifier),
    /// Archetype.
    Archetype(Box<Archetype>),
    /// MLO entity.
    MloEntity(Box<CEntityDef>),
    /// MLO room.
    MloRoom(Box<MloRoom>),
    /// MLO portal.
    MloPortal(Box<MloPortal>),
    /// MLO entity set.
    MloEntitySet(Box<MloEntitySet>),
    /// Path node.
    YndNode(Box<YndNode>),
    /// Nav polygon.
    YnvPoly(Box<YnvPoly>),
    /// Nav point.
    YnvPoint(YnvPoint),
    /// Nav portal.
    YnvPortal(YnvPortal),
    /// Train node.
    TrainNode(TrainNode),
    /// Bounds (without the composite children when it is the root).
    Bounds(Box<cw_resource::bounds::Bounds>),
    /// Bound geometry vertex.
    BoundVertex(Vec3),
    /// Bound polygon.
    BoundPoly(cw_resource::bounds::BoundPolygon),
    /// Scenario point.
    ScenarioPoint(Box<YmtScenarioPoint>),
    /// Scenario chaining node.
    ScenarioNode(Box<YmtChainNode>),
    /// Scenario chaining edge.
    ScenarioEdge(YmtChainEdge),
    /// Scenario cluster.
    ScenarioCluster(Box<YmtCluster>),
    /// Scenario entity override.
    ScenarioEntity(Box<YmtEntityOverride>),
    /// Audio rel item (raw bytes; typed dat151 items are decoded by the panel).
    AudioItem(Box<RelData>),
}

impl ItemValue {
    /// The kind of value (without the parent indices).
    pub fn matches(&self, kind: ItemKind) -> bool {
        matches!(
            (self, kind),
            (ItemValue::Entity(_), ItemKind::Entity)
                | (ItemValue::CarGen(_), ItemKind::CarGen)
                | (ItemValue::LodLight(_), ItemKind::LodLight)
                | (ItemValue::BoxOccluder(_), ItemKind::BoxOccluder)
                | (ItemValue::OccludeModel(_), ItemKind::OccludeModel)
                | (ItemValue::GrassBatch(_), ItemKind::GrassBatch)
                | (ItemValue::TimeCycleModifier(_), ItemKind::TimeCycleModifier)
                | (ItemValue::Archetype(_), ItemKind::Archetype)
                | (ItemValue::MloEntity(_), ItemKind::MloEntity { .. })
                | (ItemValue::MloRoom(_), ItemKind::MloRoom { .. })
                | (ItemValue::MloPortal(_), ItemKind::MloPortal { .. })
                | (ItemValue::MloEntitySet(_), ItemKind::MloEntitySet { .. })
                | (ItemValue::YndNode(_), ItemKind::YndNode)
                | (ItemValue::YnvPoly(_), ItemKind::YnvPoly)
                | (ItemValue::YnvPoint(_), ItemKind::YnvPoint)
                | (ItemValue::YnvPortal(_), ItemKind::YnvPortal)
                | (ItemValue::TrainNode(_), ItemKind::TrainNode)
                | (ItemValue::Bounds(_), ItemKind::Bounds)
                | (ItemValue::BoundVertex(_), ItemKind::BoundVertex { .. })
                | (ItemValue::BoundPoly(_), ItemKind::BoundPoly { .. })
                | (ItemValue::ScenarioPoint(_), ItemKind::ScenarioPoint)
                | (ItemValue::ScenarioNode(_), ItemKind::ScenarioNode)
                | (ItemValue::ScenarioEdge(_), ItemKind::ScenarioEdge)
                | (ItemValue::ScenarioCluster(_), ItemKind::ScenarioCluster)
                | (ItemValue::ScenarioEntity(_), ItemKind::ScenarioEntity)
                | (ItemValue::AudioItem(_), ItemKind::AudioItem)
        )
    }

    /// World position of the item, when it has one (for "Go to" and spawning copies).
    pub fn position(&self) -> Option<Vec3> {
        Some(match self {
            ItemValue::Entity(e) => e.def.position,
            ItemValue::CarGen(c) => c.position,
            ItemValue::BoxOccluder(b) => b.position(),
            ItemValue::OccludeModel(m) => (m.bmin + m.bmax) * 0.5,
            ItemValue::GrassBatch(g) => {
                (g.batch.aabb_min.truncate() + g.batch.aabb_max.truncate()) * 0.5
            }
            ItemValue::TimeCycleModifier(t) => {
                (t.min_extents.truncate() + t.max_extents.truncate()) * 0.5
            }
            ItemValue::MloEntity(e) => e.position,
            ItemValue::YndNode(n) => n.position,
            ItemValue::YnvPoly(p) => p.position,
            ItemValue::YnvPoint(p) => p.position,
            ItemValue::YnvPortal(p) => p.position_from,
            ItemValue::TrainNode(n) => n.position,
            ItemValue::Bounds(b) => b.box_center,
            ItemValue::BoundVertex(v) => *v,
            ItemValue::ScenarioPoint(p) => p.position,
            ItemValue::ScenarioNode(n) => n.position,
            ItemValue::ScenarioCluster(c) => c.centre,
            ItemValue::ScenarioEntity(e) => e.position,
            ItemValue::AudioItem(d) => audio_item_position(d)?,
            _ => return None,
        })
    }

    /// Move the item to a world position (spawning copies at the camera).
    pub fn set_position(&mut self, p: Vec3) {
        match self {
            ItemValue::Entity(e) => {
                e.def.position = p;
                if let Some(m) = &mut e.mlo {
                    m.entity.position = p;
                }
            }
            ItemValue::CarGen(c) => c.position = p,
            ItemValue::BoxOccluder(b) => {
                b.i_center_x = (p.x * 4.0).round() as i16;
                b.i_center_y = (p.y * 4.0).round() as i16;
                b.i_center_z = (p.z * 4.0).round() as i16;
            }
            ItemValue::MloEntity(e) => e.position = p,
            ItemValue::YndNode(n) => set_ynd_node_position(n, p),
            ItemValue::YnvPoint(pt) => pt.position = p,
            ItemValue::TrainNode(n) => n.position = p,
            ItemValue::BoundVertex(v) => *v = p,
            ItemValue::ScenarioPoint(pt) => pt.position = p,
            ItemValue::ScenarioNode(n) => n.position = p,
            ItemValue::ScenarioEntity(e) => e.position = p,
            ItemValue::ScenarioCluster(c) => {
                let d = p - c.centre;
                c.centre = p;
                for pt in &mut c.points {
                    pt.position += d;
                }
            }
            ItemValue::AudioItem(d) => set_audio_item_position(d, p),
            _ => {}
        }
    }
}

/// Position of a typed audio item (`AudioPlacement.Position`: the positioning zone centre of
/// an ambient zone, the position of a rule / static emitter).
pub fn audio_item_position(d: &RelData) -> Option<Vec3> {
    use cw_formats::rel_dat151::{Dat151Data, Dat151Item};
    let it = Dat151Item::parse(&d.data).ok()??;
    match it.data {
        Dat151Data::AmbientZone(z) => Some(z.positioning_zone_centre),
        Dat151Data::AmbientRule(r) => Some(r.position),
        Dat151Data::StaticEmitter(e) => Some(e.position),
        _ => None,
    }
}

/// `AudioPlacement.SetPosition`: moves both zone boxes of an ambient zone.
pub fn set_audio_item_position(d: &mut RelData, p: Vec3) {
    use cw_formats::rel_dat151::{Dat151Data, Dat151Item};
    let Ok(Some(mut it)) = Dat151Item::parse(&d.data) else {
        return;
    };
    match &mut it.data {
        Dat151Data::AmbientZone(z) => {
            let delta = p - z.positioning_zone_centre;
            z.positioning_zone_centre = p;
            z.activation_zone_centre += delta;
        }
        Dat151Data::AmbientRule(r) => r.position = p,
        Dat151Data::StaticEmitter(e) => e.position = p,
        _ => return,
    }
    d.data = it.to_bytes();
}

/// Set a path node position and its quantised raw coordinates.
pub fn set_ynd_node_position(n: &mut YndNode, p: Vec3) {
    n.position = p;
    n.raw.position_x = (p.x * 4.0).round().clamp(-32768.0, 32767.0) as i16;
    n.raw.position_y = (p.y * 4.0).round().clamp(-32768.0, 32767.0) as i16;
    n.raw.position_z = (p.z * 32.0).round().clamp(-32768.0, 32767.0) as i16;
}

fn ymap_lod_light(y: &YmapFile, i: usize) -> Option<LodLight> {
    if i >= y.lod_light_hash.len().max(y.lod_light_directions.len()) {
        return None;
    }
    Some(LodLight {
        direction: y.lod_light_directions.get(i).copied().unwrap_or_default(),
        falloff: y.lod_light_falloff.get(i).copied().unwrap_or_default(),
        falloff_exponent: y
            .lod_light_falloff_exponent
            .get(i)
            .copied()
            .unwrap_or_default(),
        time_and_state_flags: y
            .lod_light_time_and_state_flags
            .get(i)
            .copied()
            .unwrap_or_default(),
        hash: y.lod_light_hash.get(i).copied().unwrap_or_default(),
        cone_inner_angle: y
            .lod_light_cone_inner_angle
            .get(i)
            .copied()
            .unwrap_or_default(),
        cone_outer_angle_or_cap_ext: y
            .lod_light_cone_outer_angle_or_cap_ext
            .get(i)
            .copied()
            .unwrap_or_default(),
        corona_intensity: y
            .lod_light_corona_intensity
            .get(i)
            .copied()
            .unwrap_or_default(),
    })
}

/// Number of LOD lights of a ymap.
pub fn lod_light_count(y: &YmapFile) -> usize {
    y.lod_light_hash.len().max(y.lod_light_directions.len())
}

fn pad_lod_lights(y: &mut YmapFile) {
    let n = lod_light_count(y);
    y.lod_light_directions.resize(n, Vec3::ZERO);
    y.lod_light_falloff.resize(n, 0.0);
    y.lod_light_falloff_exponent.resize(n, 0.0);
    y.lod_light_time_and_state_flags.resize(n, 0);
    y.lod_light_hash.resize(n, 0);
    y.lod_light_cone_inner_angle.resize(n, 0);
    y.lod_light_cone_outer_angle_or_cap_ext.resize(n, 0);
    y.lod_light_corona_intensity.resize(n, 0);
}

fn ymap_set_lod_light(y: &mut YmapFile, i: usize, l: &LodLight) {
    pad_lod_lights(y);
    if i >= lod_light_count(y) {
        return;
    }
    y.lod_light_directions[i] = l.direction;
    y.lod_light_falloff[i] = l.falloff;
    y.lod_light_falloff_exponent[i] = l.falloff_exponent;
    y.lod_light_time_and_state_flags[i] = l.time_and_state_flags;
    y.lod_light_hash[i] = l.hash;
    y.lod_light_cone_inner_angle[i] = l.cone_inner_angle;
    y.lod_light_cone_outer_angle_or_cap_ext[i] = l.cone_outer_angle_or_cap_ext;
    y.lod_light_corona_intensity[i] = l.corona_intensity;
}

fn ymap_insert_lod_light(y: &mut YmapFile, i: usize, l: &LodLight) {
    pad_lod_lights(y);
    let i = i.min(lod_light_count(y));
    y.lod_light_directions.insert(i, l.direction);
    y.lod_light_falloff.insert(i, l.falloff);
    y.lod_light_falloff_exponent.insert(i, l.falloff_exponent);
    y.lod_light_time_and_state_flags
        .insert(i, l.time_and_state_flags);
    y.lod_light_hash.insert(i, l.hash);
    y.lod_light_cone_inner_angle.insert(i, l.cone_inner_angle);
    y.lod_light_cone_outer_angle_or_cap_ext
        .insert(i, l.cone_outer_angle_or_cap_ext);
    y.lod_light_corona_intensity.insert(i, l.corona_intensity);
}

fn ymap_remove_lod_light(y: &mut YmapFile, i: usize) -> Option<LodLight> {
    pad_lod_lights(y);
    let l = ymap_lod_light(y, i)?;
    y.lod_light_directions.remove(i);
    y.lod_light_falloff.remove(i);
    y.lod_light_falloff_exponent.remove(i);
    y.lod_light_time_and_state_flags.remove(i);
    y.lod_light_hash.remove(i);
    y.lod_light_cone_inner_angle.remove(i);
    y.lod_light_cone_outer_angle_or_cap_ext.remove(i);
    y.lod_light_corona_intensity.remove(i);
    Some(l)
}

/// Length of a link between two positions (`YndLink.UpdateLength`: the distance, at most 255).
pub fn ynd_link_length(a: Vec3, b: Vec3) -> u8 {
    (b - a).length().min(255.0) as u8
}

/// `YndNode.UpdateLinkLengths`: after node `i` moved, set the length of each of its links and of
/// the links of the other nodes of the file that lead back to it. Links to nodes of other files
/// keep their length (the file only knows its own nodes).
pub fn update_ynd_link_lengths(y: &mut cw_formats::YndFile, i: usize) {
    let Some(node) = y.nodes.get(i) else { return };
    let (area, id, pos) = (node.raw.area_id, node.raw.node_id, node.position);
    let at: std::collections::HashMap<(u16, u16), Vec3> = y
        .nodes
        .iter()
        .map(|n| ((n.raw.area_id, n.raw.node_id), n.position))
        .collect();
    for l in &mut y.nodes[i].links {
        if let Some(t) = at.get(&(l.area_id, l.node_id)) {
            l.link_length = ynd_link_length(pos, *t);
        }
    }
    for n in &mut y.nodes {
        let np = n.position;
        for l in &mut n.links {
            if l.area_id == area && l.node_id == id {
                l.link_length = ynd_link_length(np, pos);
            }
        }
    }
    // links with the same node on both ends were set twice with the same value
    sync_ynd_links(y);
}

/// Rebuild a ynd's flat link array and node link ids / counts from the per-node links (keeps
/// the low 3 link count flag bits).
pub fn sync_ynd_links(y: &mut cw_formats::YndFile) {
    let mut links: Vec<NodeLink> = Vec::new();
    for n in &mut y.nodes {
        n.raw.link_id = links.len() as u16;
        n.link_count = n.links.len();
        n.raw.link_count_flags = ((n.links.len() as u8) << 3) | (n.link_count_unk & 7);
        links.extend_from_slice(&n.links);
    }
    y.links = links;
}

fn bounds_ref(b: &cw_resource::bounds::Bounds, i: usize) -> Option<&cw_resource::bounds::Bounds> {
    if i == 0 {
        return Some(b);
    }
    b.composite()?.children.get(i - 1)?.as_ref()
}

fn bounds_mut(
    b: &mut cw_resource::bounds::Bounds,
    i: usize,
) -> Option<&mut cw_resource::bounds::Bounds> {
    if i == 0 {
        return Some(b);
    }
    match &mut b.data {
        cw_resource::bounds::BoundsData::Composite(c) => c.children.get_mut(i - 1)?.as_mut(),
        _ => None,
    }
}

/// The geometry of a bounds item (geometry or BVH bounds).
pub fn bound_geometry(
    b: &cw_resource::bounds::Bounds,
) -> Option<&cw_resource::bounds::BoundGeometry> {
    b.geometry()
}

fn bound_geometry_mut(
    b: &mut cw_resource::bounds::Bounds,
) -> Option<&mut cw_resource::bounds::BoundGeometry> {
    match &mut b.data {
        cw_resource::bounds::BoundsData::Geometry(g) => Some(g),
        cw_resource::bounds::BoundsData::Bvh(g) => Some(&mut g.geometry),
        _ => None,
    }
}

/// Read an item.
pub fn get_item(p: &Project, r: ItemRef) -> Option<ItemValue> {
    let d = &p.entry(r.file)?.data;
    let i = r.index;
    Some(match r.kind {
        ItemKind::Entity => ItemValue::Entity(Box::new(d.ymap()?.all_entities.get(i)?.clone())),
        ItemKind::CarGen => ItemValue::CarGen(d.ymap()?.car_generators.get(i)?.clone()),
        ItemKind::LodLight => ItemValue::LodLight(ymap_lod_light(d.ymap()?, i)?),
        ItemKind::BoxOccluder => ItemValue::BoxOccluder(*d.ymap()?.box_occluders.get(i)?),
        ItemKind::OccludeModel => ItemValue::OccludeModel(d.ymap()?.occlude_models.get(i)?.clone()),
        ItemKind::GrassBatch => {
            ItemValue::GrassBatch(Box::new(d.ymap()?.grass_batches.get(i)?.clone()))
        }
        ItemKind::TimeCycleModifier => {
            ItemValue::TimeCycleModifier(d.ymap()?.time_cycle_modifiers.get(i)?.clone())
        }
        ItemKind::Archetype => ItemValue::Archetype(Box::new(d.ytyp()?.archetypes.get(i)?.clone())),
        ItemKind::MloEntity { archetype } => {
            let m = d.ytyp()?.archetypes.get(archetype)?.mlo.as_ref()?;
            ItemValue::MloEntity(Box::new(m.entities.get(i)?.clone()))
        }
        ItemKind::MloRoom { archetype } => {
            let m = d.ytyp()?.archetypes.get(archetype)?.mlo.as_ref()?;
            ItemValue::MloRoom(Box::new(MloRoom {
                def: m.rooms.get(i)?.clone(),
                name: m.room_names.get(i).cloned().unwrap_or_default(),
            }))
        }
        ItemKind::MloPortal { archetype } => {
            let m = d.ytyp()?.archetypes.get(archetype)?.mlo.as_ref()?;
            ItemValue::MloPortal(Box::new(m.portals.get(i)?.clone()))
        }
        ItemKind::MloEntitySet { archetype } => {
            let m = d.ytyp()?.archetypes.get(archetype)?.mlo.as_ref()?;
            ItemValue::MloEntitySet(Box::new(m.entity_sets.get(i)?.clone()))
        }
        ItemKind::YndNode => ItemValue::YndNode(Box::new(d.ynd()?.nodes.get(i)?.clone())),
        ItemKind::YnvPoly => ItemValue::YnvPoly(Box::new(d.ynv()?.polys.get(i)?.clone())),
        ItemKind::YnvPoint => ItemValue::YnvPoint(*d.ynv()?.points.get(i)?),
        ItemKind::YnvPortal => ItemValue::YnvPortal(*d.ynv()?.portals.get(i)?),
        ItemKind::TrainNode => ItemValue::TrainNode(*d.trains()?.nodes.get(i)?),
        ItemKind::Bounds => {
            let b = bounds_ref(d.ybn()?, i)?;
            ItemValue::Bounds(Box::new(b.clone()))
        }
        ItemKind::BoundVertex { bounds } => {
            let g = bound_geometry(bounds_ref(d.ybn()?, bounds)?)?;
            ItemValue::BoundVertex(*g.vertices.get(i)?)
        }
        ItemKind::BoundPoly { bounds } => {
            let g = bound_geometry(bounds_ref(d.ybn()?, bounds)?)?;
            ItemValue::BoundPoly(*g.polygons.get(i)?)
        }
        ItemKind::ScenarioPoint => {
            ItemValue::ScenarioPoint(Box::new(d.scenario()?.points.get(i)?.clone()))
        }
        ItemKind::ScenarioNode => {
            ItemValue::ScenarioNode(Box::new(d.scenario()?.nodes.get(i)?.clone()))
        }
        ItemKind::ScenarioEdge => ItemValue::ScenarioEdge(*d.scenario()?.edges.get(i)?),
        ItemKind::ScenarioCluster => {
            ItemValue::ScenarioCluster(Box::new(d.scenario()?.clusters.get(i)?.clone()))
        }
        ItemKind::ScenarioEntity => {
            ItemValue::ScenarioEntity(Box::new(d.scenario()?.entity_overrides.get(i)?.clone()))
        }
        ItemKind::AudioItem => ItemValue::AudioItem(Box::new(d.rel()?.datas.get(i)?.clone())),
    })
}

/// Overwrite an existing item. Returns false when the reference or value kind is invalid.
pub fn set_item(p: &mut Project, r: ItemRef, v: &ItemValue) -> bool {
    let ok = set_item_inner(p, r, v).is_some();
    if ok {
        p.set_changed(r.file);
    }
    ok
}

fn set_item_inner(p: &mut Project, r: ItemRef, v: &ItemValue) -> Option<()> {
    let d = &mut p.entry_mut(r.file)?.data;
    let i = r.index;
    match (r.kind, v) {
        (ItemKind::Entity, ItemValue::Entity(e)) => {
            let y = d.ymap_mut()?;
            *y.all_entities.get_mut(i)? = (**e).clone();
            rebuild_roots(y);
        }
        (ItemKind::CarGen, ItemValue::CarGen(c)) => {
            *d.ymap_mut()?.car_generators.get_mut(i)? = c.clone()
        }
        (ItemKind::LodLight, ItemValue::LodLight(l)) => {
            let y = d.ymap_mut()?;
            if i >= lod_light_count(y) {
                return None;
            }
            ymap_set_lod_light(y, i, l)
        }
        (ItemKind::BoxOccluder, ItemValue::BoxOccluder(b)) => {
            *d.ymap_mut()?.box_occluders.get_mut(i)? = *b
        }
        (ItemKind::OccludeModel, ItemValue::OccludeModel(m)) => {
            *d.ymap_mut()?.occlude_models.get_mut(i)? = m.clone()
        }
        (ItemKind::GrassBatch, ItemValue::GrassBatch(g)) => {
            *d.ymap_mut()?.grass_batches.get_mut(i)? = (**g).clone()
        }
        (ItemKind::TimeCycleModifier, ItemValue::TimeCycleModifier(t)) => {
            *d.ymap_mut()?.time_cycle_modifiers.get_mut(i)? = t.clone()
        }
        (ItemKind::Archetype, ItemValue::Archetype(a)) => {
            *d.ytyp_mut()?.archetypes.get_mut(i)? = (**a).clone()
        }
        (ItemKind::MloEntity { archetype }, ItemValue::MloEntity(e)) => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            *m.entities.get_mut(i)? = (**e).clone();
        }
        (ItemKind::MloRoom { archetype }, ItemValue::MloRoom(room)) => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            *m.rooms.get_mut(i)? = room.def.clone();
            m.room_names.resize(m.rooms.len(), String::new());
            m.room_names[i] = room.name.clone();
        }
        (ItemKind::MloPortal { archetype }, ItemValue::MloPortal(x)) => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            *m.portals.get_mut(i)? = (**x).clone();
        }
        (ItemKind::MloEntitySet { archetype }, ItemValue::MloEntitySet(x)) => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            *m.entity_sets.get_mut(i)? = (**x).clone();
        }
        (ItemKind::YndNode, ItemValue::YndNode(n)) => {
            let y = d.ynd_mut()?;
            let slot = y.nodes.get_mut(i)?;
            let moved = slot.position != n.position;
            *slot = (**n).clone();
            // `YndNode.SetPosition` -> `UpdateLinkLengths`
            if moved {
                update_ynd_link_lengths(y, i);
            }
            sync_ynd_links(y);
        }
        (ItemKind::YnvPoly, ItemValue::YnvPoly(x)) => {
            *d.ynv_mut()?.polys.get_mut(i)? = (**x).clone()
        }
        (ItemKind::YnvPoint, ItemValue::YnvPoint(x)) => *d.ynv_mut()?.points.get_mut(i)? = *x,
        (ItemKind::YnvPortal, ItemValue::YnvPortal(x)) => *d.ynv_mut()?.portals.get_mut(i)? = *x,
        (ItemKind::TrainNode, ItemValue::TrainNode(x)) => *d.trains_mut()?.nodes.get_mut(i)? = *x,
        (ItemKind::Bounds, ItemValue::Bounds(b)) => {
            let target = bounds_mut(d.ybn_mut()?, i)?;
            // keep the composite children when overwriting the root
            let keep = std::mem::replace(&mut target.data, cw_resource::bounds::BoundsData::Box);
            let mut nb = (**b).clone();
            if let (
                cw_resource::bounds::BoundsData::Composite(old),
                cw_resource::bounds::BoundsData::Composite(new),
            ) = (&keep, &mut nb.data)
            {
                new.children = old.children.clone();
            }
            *target = nb;
        }
        (ItemKind::BoundVertex { bounds }, ItemValue::BoundVertex(v)) => {
            let g = bound_geometry_mut(bounds_mut(d.ybn_mut()?, bounds)?)?;
            *g.vertices.get_mut(i)? = *v;
        }
        (ItemKind::BoundPoly { bounds }, ItemValue::BoundPoly(x)) => {
            let g = bound_geometry_mut(bounds_mut(d.ybn_mut()?, bounds)?)?;
            *g.polygons.get_mut(i)? = *x;
        }
        (ItemKind::ScenarioPoint, ItemValue::ScenarioPoint(x)) => {
            *d.scenario_mut()?.points.get_mut(i)? = (**x).clone();
        }
        (ItemKind::ScenarioNode, ItemValue::ScenarioNode(x)) => {
            *d.scenario_mut()?.nodes.get_mut(i)? = (**x).clone();
        }
        (ItemKind::ScenarioEdge, ItemValue::ScenarioEdge(x)) => {
            *d.scenario_mut()?.edges.get_mut(i)? = *x;
        }
        (ItemKind::ScenarioCluster, ItemValue::ScenarioCluster(x)) => {
            *d.scenario_mut()?.clusters.get_mut(i)? = (**x).clone();
        }
        (ItemKind::ScenarioEntity, ItemValue::ScenarioEntity(x)) => {
            *d.scenario_mut()?.entity_overrides.get_mut(i)? = (**x).clone();
        }
        (ItemKind::AudioItem, ItemValue::AudioItem(x)) => {
            let rel = d.rel_mut()?;
            let old = rel.datas.get_mut(i)?;
            *old = (**x).clone();
            rel.rebuild_dict();
        }
        _ => return None,
    }
    Some(())
}

/// Insert an item at `r.index` (clamped to the list length). Returns the actual index.
pub fn insert_item(p: &mut Project, r: ItemRef, v: &ItemValue) -> Option<usize> {
    let res = insert_item_inner(p, r, v);
    if res.is_some() {
        p.set_changed(r.file);
    }
    res
}

fn ins<T: Clone>(list: &mut Vec<T>, i: usize, v: &T) -> usize {
    let i = i.min(list.len());
    list.insert(i, v.clone());
    i
}

fn insert_item_inner(p: &mut Project, r: ItemRef, v: &ItemValue) -> Option<usize> {
    let d = &mut p.entry_mut(r.file)?.data;
    let i = r.index;
    Some(match (r.kind, v) {
        (ItemKind::Entity, ItemValue::Entity(e)) => {
            let y = d.ymap_mut()?;
            let i = ins(&mut y.all_entities, i, &**e);
            rebuild_roots(y);
            i
        }
        (ItemKind::CarGen, ItemValue::CarGen(c)) => ins(&mut d.ymap_mut()?.car_generators, i, c),
        (ItemKind::LodLight, ItemValue::LodLight(l)) => {
            let y = d.ymap_mut()?;
            let i = i.min(lod_light_count(y));
            ymap_insert_lod_light(y, i, l);
            i
        }
        (ItemKind::BoxOccluder, ItemValue::BoxOccluder(b)) => {
            ins(&mut d.ymap_mut()?.box_occluders, i, b)
        }
        (ItemKind::OccludeModel, ItemValue::OccludeModel(m)) => {
            ins(&mut d.ymap_mut()?.occlude_models, i, m)
        }
        (ItemKind::GrassBatch, ItemValue::GrassBatch(g)) => {
            ins(&mut d.ymap_mut()?.grass_batches, i, &**g)
        }
        (ItemKind::TimeCycleModifier, ItemValue::TimeCycleModifier(t)) => {
            ins(&mut d.ymap_mut()?.time_cycle_modifiers, i, t)
        }
        (ItemKind::Archetype, ItemValue::Archetype(a)) => {
            ins(&mut d.ytyp_mut()?.archetypes, i, &**a)
        }
        (ItemKind::MloEntity { archetype }, ItemValue::MloEntity(e)) => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            ins(&mut m.entities, i, &**e)
        }
        (ItemKind::MloRoom { archetype }, ItemValue::MloRoom(room)) => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            m.room_names.resize(m.rooms.len(), String::new());
            let i = ins(&mut m.rooms, i, &room.def);
            m.room_names.insert(i, room.name.clone());
            i
        }
        (ItemKind::MloPortal { archetype }, ItemValue::MloPortal(x)) => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            ins(&mut m.portals, i, &**x)
        }
        (ItemKind::MloEntitySet { archetype }, ItemValue::MloEntitySet(x)) => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            ins(&mut m.entity_sets, i, &**x)
        }
        (ItemKind::YndNode, ItemValue::YndNode(n)) => {
            let y = d.ynd_mut()?;
            let i = ins(&mut y.nodes, i, &**n);
            renumber_ynd_nodes(y);
            sync_ynd_links(y);
            i
        }
        (ItemKind::YnvPoly, ItemValue::YnvPoly(x)) => ins(&mut d.ynv_mut()?.polys, i, &**x),
        (ItemKind::YnvPoint, ItemValue::YnvPoint(x)) => ins(&mut d.ynv_mut()?.points, i, x),
        (ItemKind::YnvPortal, ItemValue::YnvPortal(x)) => ins(&mut d.ynv_mut()?.portals, i, x),
        (ItemKind::TrainNode, ItemValue::TrainNode(x)) => ins(&mut d.trains_mut()?.nodes, i, x),
        (ItemKind::Bounds, ItemValue::Bounds(b)) if i > 0 => match &mut d.ybn_mut()?.data {
            cw_resource::bounds::BoundsData::Composite(c) => {
                let ci = (i - 1).min(c.children.len());
                c.children.insert(ci, Some((**b).clone()));
                ci + 1
            }
            _ => return None,
        },
        (ItemKind::BoundVertex { bounds }, ItemValue::BoundVertex(v)) => {
            let g = bound_geometry_mut(bounds_mut(d.ybn_mut()?, bounds)?)?;
            ins(&mut g.vertices, i, v)
        }
        (ItemKind::BoundPoly { bounds }, ItemValue::BoundPoly(x)) => {
            let g = bound_geometry_mut(bounds_mut(d.ybn_mut()?, bounds)?)?;
            let i = ins(&mut g.polygons, i, x);
            // keep the per polygon material indices in step
            if g.polygon_material_indices.len() + 1 == g.polygons.len() {
                g.polygon_material_indices.insert(i, 0);
            }
            i
        }
        (ItemKind::ScenarioPoint, ItemValue::ScenarioPoint(x)) => {
            ins(&mut d.scenario_mut()?.points, i, &**x)
        }
        (ItemKind::ScenarioNode, ItemValue::ScenarioNode(x)) => {
            ins(&mut d.scenario_mut()?.nodes, i, &**x)
        }
        (ItemKind::ScenarioEdge, ItemValue::ScenarioEdge(x)) => {
            ins(&mut d.scenario_mut()?.edges, i, x)
        }
        (ItemKind::ScenarioCluster, ItemValue::ScenarioCluster(x)) => {
            ins(&mut d.scenario_mut()?.clusters, i, &**x)
        }
        (ItemKind::ScenarioEntity, ItemValue::ScenarioEntity(x)) => {
            ins(&mut d.scenario_mut()?.entity_overrides, i, &**x)
        }
        (ItemKind::AudioItem, ItemValue::AudioItem(x)) => {
            d.rel_mut()?.insert_item(i, (**x).clone())
        }
        _ => return None,
    })
}

/// Remove an item, returning its value.
pub fn remove_item(p: &mut Project, r: ItemRef) -> Option<ItemValue> {
    let v = get_item(p, r)?;
    remove_item_inner(p, r)?;
    p.set_changed(r.file);
    Some(v)
}

fn rm<T>(list: &mut Vec<T>, i: usize) -> Option<()> {
    if i < list.len() {
        list.remove(i);
        Some(())
    } else {
        None
    }
}

fn remove_item_inner(p: &mut Project, r: ItemRef) -> Option<()> {
    let d = &mut p.entry_mut(r.file)?.data;
    let i = r.index;
    match r.kind {
        ItemKind::Entity => {
            let y = d.ymap_mut()?;
            rm(&mut y.all_entities, i)?;
            rebuild_roots(y);
        }
        ItemKind::CarGen => rm(&mut d.ymap_mut()?.car_generators, i)?,
        ItemKind::LodLight => {
            ymap_remove_lod_light(d.ymap_mut()?, i)?;
        }
        ItemKind::BoxOccluder => rm(&mut d.ymap_mut()?.box_occluders, i)?,
        ItemKind::OccludeModel => rm(&mut d.ymap_mut()?.occlude_models, i)?,
        ItemKind::GrassBatch => rm(&mut d.ymap_mut()?.grass_batches, i)?,
        ItemKind::TimeCycleModifier => rm(&mut d.ymap_mut()?.time_cycle_modifiers, i)?,
        ItemKind::Archetype => rm(&mut d.ytyp_mut()?.archetypes, i)?,
        ItemKind::MloEntity { archetype } => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            rm(&mut m.entities, i)?
        }
        ItemKind::MloRoom { archetype } => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            rm(&mut m.rooms, i)?;
            if i < m.room_names.len() {
                m.room_names.remove(i);
            }
        }
        ItemKind::MloPortal { archetype } => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            rm(&mut m.portals, i)?
        }
        ItemKind::MloEntitySet { archetype } => {
            let m = d.ytyp_mut()?.archetypes.get_mut(archetype)?.mlo.as_mut()?;
            rm(&mut m.entity_sets, i)?
        }
        ItemKind::YndNode => {
            let y = d.ynd_mut()?;
            rm(&mut y.nodes, i)?;
            renumber_ynd_nodes(y);
            sync_ynd_links(y);
        }
        ItemKind::YnvPoly => rm(&mut d.ynv_mut()?.polys, i)?,
        ItemKind::YnvPoint => rm(&mut d.ynv_mut()?.points, i)?,
        ItemKind::YnvPortal => rm(&mut d.ynv_mut()?.portals, i)?,
        ItemKind::TrainNode => rm(&mut d.trains_mut()?.nodes, i)?,
        ItemKind::Bounds => {
            if i == 0 {
                return None;
            }
            match &mut d.ybn_mut()?.data {
                cw_resource::bounds::BoundsData::Composite(c) => rm(&mut c.children, i - 1)?,
                _ => return None,
            }
        }
        ItemKind::BoundVertex { bounds } => {
            let g = bound_geometry_mut(bounds_mut(d.ybn_mut()?, bounds)?)?;
            rm(&mut g.vertices, i)?
        }
        ItemKind::BoundPoly { bounds } => {
            let g = bound_geometry_mut(bounds_mut(d.ybn_mut()?, bounds)?)?;
            rm(&mut g.polygons, i)?;
            if i < g.polygon_material_indices.len() {
                g.polygon_material_indices.remove(i);
            }
        }
        ItemKind::ScenarioPoint => rm(&mut d.scenario_mut()?.points, i)?,
        ItemKind::ScenarioNode => rm(&mut d.scenario_mut()?.nodes, i)?,
        ItemKind::ScenarioEdge => rm(&mut d.scenario_mut()?.edges, i)?,
        ItemKind::ScenarioCluster => rm(&mut d.scenario_mut()?.clusters, i)?,
        ItemKind::ScenarioEntity => rm(&mut d.scenario_mut()?.entity_overrides, i)?,
        ItemKind::AudioItem => {
            d.rel_mut()?.remove_item(i)?;
        }
    }
    Some(())
}

/// Give every node of a ynd its index as node id (`YndFile.UpdateAllNodePositions` keeps
/// node ids equal to the index). Links inside the same area are not remapped here; callers
/// that delete nodes use [`remove_ynd_node_links`] first.
pub fn renumber_ynd_nodes(y: &mut cw_formats::YndFile) {
    for (i, n) in y.nodes.iter_mut().enumerate() {
        n.raw.node_id = i as u16;
    }
}

/// `YndFile.RemoveNode` link fixup: drop links to `(area, node)` and shift links to later
/// nodes of the same area down by one. Call before removing the node.
pub fn remove_ynd_node_links(y: &mut cw_formats::YndFile, area: u16, node: u16) {
    for n in &mut y.nodes {
        n.links
            .retain(|l| !(l.area_id == area && l.node_id == node));
        for l in &mut n.links {
            if l.area_id == area && l.node_id > node {
                l.node_id -= 1;
            }
        }
    }
}

/// Number of items of a kind in a file.
pub fn item_count(p: &Project, file: FileId, kind: ItemKind) -> usize {
    let Some(e) = p.entry(file) else { return 0 };
    let d = &e.data;
    match kind {
        ItemKind::Entity => d.ymap().map_or(0, |y| y.all_entities.len()),
        ItemKind::CarGen => d.ymap().map_or(0, |y| y.car_generators.len()),
        ItemKind::LodLight => d.ymap().map_or(0, lod_light_count),
        ItemKind::BoxOccluder => d.ymap().map_or(0, |y| y.box_occluders.len()),
        ItemKind::OccludeModel => d.ymap().map_or(0, |y| y.occlude_models.len()),
        ItemKind::GrassBatch => d.ymap().map_or(0, |y| y.grass_batches.len()),
        ItemKind::TimeCycleModifier => d.ymap().map_or(0, |y| y.time_cycle_modifiers.len()),
        ItemKind::Archetype => d.ytyp().map_or(0, |y| y.archetypes.len()),
        ItemKind::MloEntity { archetype } => mlo(d, archetype).map_or(0, |m| m.entities.len()),
        ItemKind::MloRoom { archetype } => mlo(d, archetype).map_or(0, |m| m.rooms.len()),
        ItemKind::MloPortal { archetype } => mlo(d, archetype).map_or(0, |m| m.portals.len()),
        ItemKind::MloEntitySet { archetype } => {
            mlo(d, archetype).map_or(0, |m| m.entity_sets.len())
        }
        ItemKind::YndNode => d.ynd().map_or(0, |y| y.nodes.len()),
        ItemKind::YnvPoly => d.ynv().map_or(0, |y| y.polys.len()),
        ItemKind::YnvPoint => d.ynv().map_or(0, |y| y.points.len()),
        ItemKind::YnvPortal => d.ynv().map_or(0, |y| y.portals.len()),
        ItemKind::TrainNode => d.trains().map_or(0, |t| t.nodes.len()),
        ItemKind::Bounds => d
            .ybn()
            .map_or(0, |b| 1 + b.composite().map_or(0, |c| c.children.len())),
        ItemKind::BoundVertex { bounds } => d
            .ybn()
            .and_then(|b| bounds_ref(b, bounds))
            .and_then(bound_geometry)
            .map_or(0, |g| g.vertices.len()),
        ItemKind::BoundPoly { bounds } => d
            .ybn()
            .and_then(|b| bounds_ref(b, bounds))
            .and_then(bound_geometry)
            .map_or(0, |g| g.polygons.len()),
        ItemKind::ScenarioPoint => d.scenario().map_or(0, |s| s.points.len()),
        ItemKind::ScenarioNode => d.scenario().map_or(0, |s| s.nodes.len()),
        ItemKind::ScenarioEdge => d.scenario().map_or(0, |s| s.edges.len()),
        ItemKind::ScenarioCluster => d.scenario().map_or(0, |s| s.clusters.len()),
        ItemKind::ScenarioEntity => d.scenario().map_or(0, |s| s.entity_overrides.len()),
        ItemKind::AudioItem => d.rel().map_or(0, |r| r.datas.len()),
    }
}

fn mlo(d: &FileData, a: usize) -> Option<&cw_meta::ytyp::MloData> {
    d.ytyp()?.archetypes.get(a)?.mlo.as_ref()
}

fn hash_name(h: u32) -> String {
    if h == 0 {
        String::new()
    } else {
        JenkIndex::global().name_or_hex(h)
    }
}

/// Tree label of an item (the C# `ToString()` overrides).
pub fn item_label(p: &Project, r: ItemRef) -> String {
    let Some(v) = get_item(p, r) else {
        return format!("{} {}", r.kind.label(), r.index);
    };
    match &v {
        ItemValue::Entity(e) => {
            format!("{}: {}", r.index, hash_name(e.def.archetype_name))
        }
        ItemValue::CarGen(c) => format!(
            "{}: {}",
            r.index,
            if c.car_model == 0 {
                format!(
                    "{:.1}, {:.1}, {:.1}",
                    c.position.x, c.position.y, c.position.z
                )
            } else {
                hash_name(c.car_model)
            }
        ),
        ItemValue::LodLight(l) => format!("{}: {}", r.index, hash_name(l.hash)),
        ItemValue::BoxOccluder(b) => {
            let pp = b.position();
            format!("{}: {:.1}, {:.1}, {:.1}", r.index, pp.x, pp.y, pp.z)
        }
        ItemValue::OccludeModel(m) => format!("{}: {} tris", r.index, m.num_tris),
        ItemValue::GrassBatch(g) => format!(
            "{}: {} ({} instances)",
            r.index,
            hash_name(g.batch.archetype_name),
            g.instances.len()
        ),
        ItemValue::TimeCycleModifier(t) => format!("{}: {}", r.index, hash_name(t.name)),
        ItemValue::Archetype(a) => hash_name(a.base.name),
        ItemValue::MloEntity(e) => format!("[{}] {}", r.index, hash_name(e.archetype_name)),
        ItemValue::MloRoom(room) => format!("{}: {}", r.index, room.name),
        ItemValue::MloPortal(pt) => {
            format!("{}: {} to {}", r.index, pt.def.room_from, pt.def.room_to)
        }
        ItemValue::MloEntitySet(s) => hash_name(s.def.name),
        ItemValue::YndNode(n) => format!("{}.{}", n.raw.area_id, n.raw.node_id),
        ItemValue::YnvPoly(pp) => format!("{}: {} verts", r.index, pp.vertices.len()),
        ItemValue::YnvPoint(_) => format!("{}: point", r.index),
        ItemValue::YnvPortal(pp) => format!("{}: portal {}", r.index, pp.raw.area_id_to()),
        ItemValue::TrainNode(n) => format!(
            "{}: {:.1}, {:.1}, {:.1}",
            r.index, n.position.x, n.position.y, n.position.z
        ),
        ItemValue::Bounds(b) => {
            if r.index == 0 {
                format!("{:?}", b.bounds_type)
            } else {
                format!("{}: {:?}", r.index - 1, b.bounds_type)
            }
        }
        ItemValue::BoundVertex(v) => format!("{}: {:.2}, {:.2}, {:.2}", r.index, v.x, v.y, v.z),
        ItemValue::BoundPoly(pp) => format!(
            "{}: {}",
            r.index,
            pp.polygon_type().map_or("?".into(), |t| format!("{t:?}"))
        ),
        ItemValue::ScenarioPoint(pt) => {
            let ty = p
                .entry(r.file)
                .and_then(|e| e.data.scenario())
                .and_then(|s| s.lookups.type_names.get(pt.type_id as usize).cloned())
                .unwrap_or_default();
            format!("{}: {}", r.index, ty)
        }
        ItemValue::ScenarioNode(n) => format!("{}: {}", r.index, n.scenario_type),
        ItemValue::ScenarioEdge(e) => format!("{}: {} -> {}", r.index, e.from, e.to),
        ItemValue::ScenarioCluster(c) => format!("{}: {} points", r.index, c.points.len()),
        ItemValue::ScenarioEntity(e) => {
            format!("{}: {}, {} points", r.index, e.entity_type, e.points.len())
        }
        ItemValue::AudioItem(d) => {
            let t = p
                .entry(r.file)
                .and_then(|e| e.data.rel())
                .map(|f| f.type_name(d))
                .unwrap_or_default();
            format!("{} ({t})", d.name_string())
        }
    }
}

/// `ScenarioRegion.RemoveNode` for a chaining node: removes the edges using the node, shifts
/// the later node indices of the remaining edges down and drops the removed edges from chains.
pub fn remove_scenario_node(s: &mut cw_world::scenarios::ScenarioYmt, node: usize) -> bool {
    if node >= s.nodes.len() {
        return false;
    }
    s.nodes.remove(node);
    let n = node as u32;
    let mut remap = Vec::with_capacity(s.edges.len());
    let mut kept = Vec::with_capacity(s.edges.len());
    for e in &s.edges {
        if e.from == n || e.to == n {
            remap.push(None);
            continue;
        }
        let mut e = *e;
        if e.from > n {
            e.from -= 1;
        }
        if e.to > n {
            e.to -= 1;
        }
        remap.push(Some(kept.len() as u32));
        kept.push(e);
    }
    s.edges = kept;
    for c in &mut s.chains {
        c.edge_ids = c
            .edge_ids
            .iter()
            .filter_map(|&id| remap.get(id as usize).copied().flatten())
            .collect();
    }
    s.chains.retain(|c| !c.edge_ids.is_empty());
    true
}

/// Update `HasIncomingEdges` / `HasOutgoingEdges` of every node from the edge list.
pub fn update_scenario_node_flags(s: &mut cw_world::scenarios::ScenarioYmt) {
    for n in &mut s.nodes {
        n.has_incoming = false;
        n.has_outgoing = false;
    }
    for e in s.edges.clone() {
        if let Some(n) = s.nodes.get_mut(e.from as usize) {
            n.has_outgoing = true;
        }
        if let Some(n) = s.nodes.get_mut(e.to as usize) {
            n.has_incoming = true;
        }
    }
}

/// `NewEntity` defaults (no copy): `prop_alien_egg_01`, ORPHANHD, lodDist 200, flags 32.
pub fn new_entity_def(position: Vec3) -> CEntityDef {
    CEntityDef {
        archetype_name: JenkIndex::global().ensure("prop_alien_egg_01"),
        rotation: Vec4::new(0.0, 0.0, 0.0, 1.0),
        position,
        scale_xy: 1.0,
        scale_z: 1.0,
        flags: 32,
        parent_index: -1,
        lod_dist: 200.0,
        lod_level: cw_meta::ymap::LODTYPE_ORPHAN_HD,
        priority_level: 0,
        ambient_occlusion_multiplier: 255,
        artificial_ambient_occlusion: 255,
        ..Default::default()
    }
}

/// Wrap an entity def as a ymap entity.
pub fn ymap_entity(def: CEntityDef) -> YmapEntity {
    YmapEntity {
        def,
        mlo: None,
        extensions: Vec::new(),
        parent: None,
    }
}

/// `NewCarGen` defaults.
pub fn new_car_gen(position: Vec3) -> CCarGen {
    CCarGen {
        position,
        flags: 3680,
        orient_x: 5.0,
        orient_y: 0.0,
        perpendicular_length: 2.6,
        body_color_remap: [-1; 4],
        livery: -1,
        ..Default::default()
    }
}

/// `NewLodLight` defaults.
pub fn new_lod_light() -> LodLight {
    LodLight {
        direction: Vec3::new(0.0, 0.0, -1.0),
        falloff: 10.0,
        falloff_exponent: 32.0,
        time_and_state_flags: 0x00FF_FFFF,
        hash: 0,
        cone_inner_angle: 0,
        cone_outer_angle_or_cap_ext: 255,
        corona_intensity: 63,
    }
}

/// `NewBoxOccluder` defaults (a 2m cube at `position`).
pub fn new_box_occluder(position: Vec3) -> BoxOccluder {
    BoxOccluder {
        i_center_x: (position.x * 4.0).round() as i16,
        i_center_y: (position.y * 4.0).round() as i16,
        i_center_z: (position.z * 4.0).round() as i16,
        i_cos_z: 32767,
        i_sin_z: 0,
        i_length: 8,
        i_width: 8,
        i_height: 8,
    }
}

/// `NewGrassBatch` defaults (`proc_grasses01`).
pub fn new_grass_batch(position: Vec3) -> GrassBatch {
    let mut g = GrassBatch::default();
    g.batch.archetype_name = JenkIndex::global().ensure("proc_grasses01");
    g.batch.lod_dist = 120;
    g.batch.lod_fade_start_dist = 15.0;
    g.batch.lod_inst_fade_range = 0.75;
    g.batch.orient_to_terrain = 1.0;
    g.batch.scale_range = Vec3::new(0.3, 0.2, 0.7);
    g.batch.aabb_min = (position - Vec3::splat(1.0)).extend(0.0);
    g.batch.aabb_max = (position + Vec3::splat(1.0)).extend(0.0);
    g
}

/// `YtypFile.AddArchetype` defaults (drawable asset, lodDist 60, hdTextureDist 15).
pub fn new_archetype(name: &str) -> Archetype {
    let h = JenkIndex::global().ensure(name);
    Archetype {
        kind: ArchetypeKind::Base,
        base: CBaseArchetypeDef {
            asset_type: 2,
            lod_dist: 60.0,
            hd_texture_dist: 15.0,
            name: h,
            asset_name: h,
            bb_min: Vec3::splat(-1.0),
            bb_max: Vec3::splat(1.0),
            bs_radius: 1.732,
            ..Default::default()
        },
        time_flags: 0,
        mlo: None,
        extensions: Vec::new(),
    }
}

/// `NewMloRoom` defaults.
pub fn new_mlo_room() -> MloRoom {
    MloRoom {
        def: CMloRoomDef {
            flags: 96,
            blend: 1.0,
            exterior_visibility_depth: -1,
            ..Default::default()
        },
        name: "NewRoom".into(),
    }
}

/// `NewMloPortal` defaults (room 1 to 0, unit square corners).
pub fn new_mlo_portal() -> MloPortal {
    let mut p = MloPortal::default();
    p.def.room_from = 1;
    p.def.room_to = 0;
    p.corners = vec![
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(0.0, 1.0, 1.0),
        Vec3::new(0.0, 1.0, 0.0),
    ];
    p
}

/// `NewMloEntitySet` defaults.
pub fn new_mlo_entity_set() -> MloEntitySet {
    let mut s = MloEntitySet::default();
    s.def.name = JenkIndex::global().ensure("NewEntitySet");
    s
}

/// `YndFile.AddNode` defaults: a vehicle node at `position` with the file's area id.
pub fn new_ynd_node(y: &cw_formats::YndFile, position: Vec3) -> YndNode {
    let mut n = YndNode::default();
    n.raw.area_id = y.area_id().clamp(0, u16::MAX as i32) as u16;
    n.raw.node_id = y.nodes.len() as u16;
    n.raw.flags0 = 2;
    n.raw.flags1 = 0;
    n.raw.flags2 = 0;
    n.raw.flags3 = 64;
    n.raw.flags4 = 134;
    set_ynd_node_position(&mut n, position);
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::cwproj::ProjectFileKind;
    use std::path::PathBuf;

    pub(crate) fn project_with_ymap() -> (Project, FileId) {
        let mut p = Project::new();
        let id = p
            .add_entry(
                ProjectFileKind::Ymap,
                "map1.ymap".into(),
                PathBuf::new(),
                FileData::Ymap(Box::default()),
            )
            .unwrap();
        (p, id)
    }

    #[test]
    fn add_and_delete_entities() {
        let (mut p, id) = project_with_ymap();
        for i in 0..3 {
            let e = ymap_entity(new_entity_def(Vec3::splat(i as f32)));
            let r = ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index: usize::MAX,
            };
            assert_eq!(
                insert_item(&mut p, r, &ItemValue::Entity(Box::new(e))),
                Some(i)
            );
        }
        assert_eq!(item_count(&p, id, ItemKind::Entity), 3);
        let y = p.entry(id).unwrap().data.ymap().unwrap();
        assert_eq!(y.root_entities, vec![0, 1, 2]);
        assert!(p.entry(id).unwrap().has_changed);
        let removed = remove_item(
            &mut p,
            ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index: 1,
            },
        )
        .unwrap();
        assert_eq!(removed.position(), Some(Vec3::splat(1.0)));
        let y = p.entry(id).unwrap().data.ymap().unwrap();
        assert_eq!(y.all_entities.len(), 2);
        assert_eq!(y.all_entities[1].def.position, Vec3::splat(2.0));
        assert_eq!(y.root_entities, vec![0, 1]);
        let e = &y.all_entities[0].def;
        assert_eq!(e.lod_dist, 200.0);
        assert_eq!(e.flags, 32);
        assert_eq!(e.archetype_name, cw_core::joaat("prop_alien_egg_01"));
    }

    #[test]
    fn lod_lights_soa() {
        let (mut p, id) = project_with_ymap();
        let r = ItemRef {
            file: id,
            kind: ItemKind::LodLight,
            index: 0,
        };
        insert_item(&mut p, r, &ItemValue::LodLight(new_lod_light())).unwrap();
        let mut l = new_lod_light();
        l.hash = 7;
        insert_item(&mut p, r, &ItemValue::LodLight(l)).unwrap();
        assert_eq!(item_count(&p, id, ItemKind::LodLight), 2);
        match get_item(&p, r) {
            Some(ItemValue::LodLight(x)) => assert_eq!(x.hash, 7),
            o => panic!("{o:?}"),
        }
        remove_item(&mut p, r).unwrap();
        assert_eq!(item_count(&p, id, ItemKind::LodLight), 1);
    }
}
