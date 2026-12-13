//! Scenario point regions (`Scenarios.cs`): `sp_manifest.ymt` and the region `.ymt` files with
//! their points, clusters and chaining graph.
//!
//! The region files are PSO / meta files; they are converted to XML with `cw_meta` and read from
//! there, which keeps this module independent of the typed meta structures.

use std::collections::HashMap;
use std::sync::Arc;

use cw_core::glam::Vec3;
use cw_core::hash::joaat_lower;
use cw_rpf::RpfManager;
use parking_lot::Mutex;

/// A region entry of `sp_manifest.ymt`.
#[derive(Clone, Debug, Default)]
pub struct ScenarioRegionDef {
    /// Name (`platform:/levels/gta5/scenario/ALTA`).
    pub name: String,
    /// Region bounding box minimum.
    pub min: Vec3,
    /// Region bounding box maximum.
    pub max: Vec3,
}

/// A scenario point (`CScenarioPoint`).
#[derive(Clone, Debug, Default)]
pub struct ScenarioPoint {
    /// World position.
    pub position: Vec3,
    /// Heading in radians.
    pub direction: f32,
    /// Type hash (resolved through the region's `TypeNames`).
    pub type_hash: u32,
    /// Raw type id.
    pub type_id: u32,
    /// Model set id.
    pub model_set_id: u32,
    /// Interior id.
    pub interior: u32,
    /// Required imap id.
    pub required_imap_id: u32,
    /// Probability.
    pub probability: u32,
    /// Available in SP/MP flag.
    pub available_in_mp_sp: u32,
    /// Start hour override.
    pub time_start: u32,
    /// End hour override.
    pub time_end: u32,
    /// Radius.
    pub radius: u32,
    /// Time till ped leaves.
    pub time_till_ped_leaves: u32,
    /// Scenario group.
    pub group: u32,
    /// Flags text.
    pub flags: String,
    /// Index of the cluster the point belongs to (`None` for plain points).
    pub cluster: Option<usize>,
}

/// A node of the chaining graph.
#[derive(Clone, Debug, Default)]
pub struct ScenarioChainNode {
    /// World position.
    pub position: Vec3,
    /// Scenario type hash.
    pub scenario_type: u32,
    /// Has incoming edges.
    pub has_incoming: bool,
    /// Has outgoing edges.
    pub has_outgoing: bool,
}

/// An edge of the chaining graph.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScenarioChainEdge {
    /// Source node.
    pub from: u32,
    /// Target node.
    pub to: u32,
    /// Action.
    pub action: u32,
    /// Navigation mode.
    pub nav_mode: u32,
    /// Navigation speed.
    pub nav_speed: u32,
}

/// A cluster of points with its bounding sphere.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScenarioCluster {
    /// Sphere centre.
    pub centre: Vec3,
    /// Sphere radius.
    pub radius: f32,
}

/// A scenario point of an entity override (`CExtensionDefSpawnPoint`): its world position is the
/// entity position plus the offset (`MCExtensionDefSpawnPoint.Position`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScenarioEntityPoint {
    /// Index of the entity override.
    pub entity: usize,
    /// Index of the point inside the override.
    pub point: usize,
    /// `EntityPosition` of the override.
    pub entity_position: Vec3,
    /// World position (entity position + offset).
    pub position: Vec3,
    /// `offsetRotation` (quaternion x, y, z, w).
    pub rotation: glam::Vec4,
}

/// A loaded scenario region.
#[derive(Clone, Debug, Default)]
pub struct ScenarioRegion {
    /// Manifest entry.
    pub def: ScenarioRegionDef,
    /// Points (plain points first, cluster points after).
    pub points: Vec<ScenarioPoint>,
    /// Clusters.
    pub clusters: Vec<ScenarioCluster>,
    /// Chaining nodes.
    pub nodes: Vec<ScenarioChainNode>,
    /// Chaining edges.
    pub edges: Vec<ScenarioChainEdge>,
    /// Chains: lists of edge ids.
    pub chains: Vec<Vec<u32>>,
    /// Number of entity overrides.
    pub entity_override_count: usize,
    /// The scenario points of the entity overrides (drawn, picked and moved in the world).
    pub entity_points: Vec<ScenarioEntityPoint>,
}

/// `hash_XXXXXXXX` / plain name / number to a hash.
pub fn parse_hash(s: &str) -> u32 {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("hash_")
        && let Ok(v) = u32::from_str_radix(h, 16)
    {
        return v;
    }
    if let Some(h) = s.strip_prefix("0x")
        && let Ok(v) = u32::from_str_radix(h, 16)
    {
        return v;
    }
    if let Ok(v) = s.parse::<u32>() {
        return v;
    }
    joaat_lower(s)
}

fn child<'a, 'b>(n: roxmltree::Node<'a, 'b>, name: &str) -> Option<roxmltree::Node<'a, 'b>> {
    n.children()
        .find(|c| c.is_element() && c.has_tag_name(name))
}

fn val_u(n: roxmltree::Node, name: &str) -> u32 {
    child(n, name)
        .and_then(|c| c.attribute("value"))
        .and_then(|v| v.parse::<i64>().ok())
        .map(|v| v as u32)
        .unwrap_or(0)
}

fn xyz(n: roxmltree::Node) -> Vec3 {
    let f = |a: &str| n.attribute(a).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    Vec3::new(f("x"), f("y"), f("z"))
}

fn text_of(n: roxmltree::Node, name: &str) -> String {
    child(n, name)
        .and_then(|c| c.text())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn parse_points(
    my_points: roxmltree::Node,
    cluster: Option<usize>,
    types: &[u32],
    out: &mut Vec<ScenarioPoint>,
) {
    for it in my_points
        .children()
        .filter(|c| c.is_element() && c.has_tag_name("Item"))
    {
        let Some(pd) = child(it, "vPositionAndDirection") else {
            continue;
        };
        let type_id = val_u(it, "iType");
        out.push(ScenarioPoint {
            position: xyz(pd),
            direction: pd
                .attribute("w")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0),
            type_hash: types.get(type_id as usize).copied().unwrap_or(0),
            type_id,
            model_set_id: val_u(it, "ModelSetId"),
            interior: val_u(it, "iInterior"),
            required_imap_id: val_u(it, "iRequiredIMapId"),
            probability: val_u(it, "iProbability"),
            available_in_mp_sp: val_u(it, "uAvailableInMpSp"),
            time_start: val_u(it, "iTimeStartOverride"),
            time_end: val_u(it, "iTimeEndOverride"),
            radius: val_u(it, "iRadius"),
            time_till_ped_leaves: val_u(it, "iTimeTillPedLeaves"),
            group: val_u(it, "iScenarioGroup"),
            flags: text_of(it, "Flags"),
            cluster,
        });
    }
}

impl ScenarioRegion {
    /// Parse the XML of a `CScenarioPointRegion`.
    pub fn from_xml(def: ScenarioRegionDef, xml: &str) -> Option<Self> {
        let doc = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')).ok()?;
        let root = doc.root_element();
        let mut r = ScenarioRegion {
            def,
            ..Default::default()
        };
        let types: Vec<u32> = child(root, "LookUps")
            .and_then(|l| child(l, "TypeNames"))
            .map(|t| {
                t.children()
                    .filter(|c| c.is_element())
                    .map(|c| parse_hash(c.text().unwrap_or("")))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(p) = child(root, "Points").and_then(|p| child(p, "MyPoints")) {
            parse_points(p, None, &types, &mut r.points);
        }
        if let Some(cl) = child(root, "Clusters") {
            for (i, c) in cl
                .children()
                .filter(|c| c.is_element() && c.has_tag_name("Item"))
                .enumerate()
            {
                if let Some(mp) = child(c, "Points").and_then(|p| child(p, "MyPoints")) {
                    parse_points(mp, Some(i), &types, &mut r.points);
                }
                let sph = child(c, "ClusterSphere")
                    .and_then(|s| child(s, "centerAndRadius"))
                    .map(|s| {
                        (
                            xyz(s),
                            s.attribute("w").and_then(|v| v.parse().ok()).unwrap_or(0.0),
                        )
                    })
                    .unwrap_or_default();
                r.clusters.push(ScenarioCluster {
                    centre: sph.0,
                    radius: sph.1,
                });
            }
        }
        if let Some(eo) = child(root, "EntityOverrides") {
            r.entity_override_count = eo
                .children()
                .filter(|c| c.is_element() && c.has_tag_name("Item"))
                .count();
            // override scenario points
            for (ei, it) in eo
                .children()
                .filter(|c| c.is_element() && c.has_tag_name("Item"))
                .enumerate()
            {
                let Some(sp) = child(it, "ScenarioPoints") else {
                    continue;
                };
                parse_points(sp, None, &types, &mut r.points);
                let entity_position = child(it, "EntityPosition").map(xyz).unwrap_or_default();
                for (pi, p) in sp
                    .children()
                    .filter(|c| c.is_element() && c.has_tag_name("Item"))
                    .enumerate()
                {
                    let off = child(p, "offsetPosition").map(xyz).unwrap_or_default();
                    let rot = child(p, "offsetRotation")
                        .map(|q| {
                            let f = |n: &str| {
                                q.attribute(n).and_then(|v| v.parse().ok()).unwrap_or(0.0)
                            };
                            glam::Vec4::new(f("x"), f("y"), f("z"), f("w"))
                        })
                        .unwrap_or(glam::Vec4::W);
                    r.entity_points.push(ScenarioEntityPoint {
                        entity: ei,
                        point: pi,
                        entity_position,
                        position: entity_position + off,
                        rotation: rot,
                    });
                }
            }
        }
        if let Some(g) = child(root, "ChainingGraph") {
            if let Some(n) = child(g, "Nodes") {
                for it in n
                    .children()
                    .filter(|c| c.is_element() && c.has_tag_name("Item"))
                {
                    r.nodes.push(ScenarioChainNode {
                        position: child(it, "Position").map(xyz).unwrap_or_default(),
                        scenario_type: parse_hash(&text_of(it, "ScenarioType")),
                        has_incoming: child(it, "HasIncomingEdges")
                            .and_then(|c| c.attribute("value"))
                            == Some("true"),
                        has_outgoing: child(it, "HasOutgoingEdges")
                            .and_then(|c| c.attribute("value"))
                            == Some("true"),
                    });
                }
            }
            if let Some(e) = child(g, "Edges") {
                for it in e
                    .children()
                    .filter(|c| c.is_element() && c.has_tag_name("Item"))
                {
                    r.edges.push(ScenarioChainEdge {
                        from: val_u(it, "NodeIndexFrom"),
                        to: val_u(it, "NodeIndexTo"),
                        action: val_u(it, "Action"),
                        nav_mode: val_u(it, "NavMode"),
                        nav_speed: val_u(it, "NavSpeed"),
                    });
                }
            }
            if let Some(c) = child(g, "Chains") {
                for it in c
                    .children()
                    .filter(|c| c.is_element() && c.has_tag_name("Item"))
                {
                    r.chains.push(
                        text_of(it, "EdgeIds")
                            .split_whitespace()
                            .filter_map(|s| s.parse().ok())
                            .collect(),
                    );
                }
            }
        }
        Some(r)
    }

    /// Display name of the region (last path component).
    pub fn name(&self) -> &str {
        self.def.name.rsplit('/').next().unwrap_or(&self.def.name)
    }
}

/// Convert a PSO / meta file (or an RSC7 meta resource) to XML.
pub fn meta_file_to_xml(bytes: &[u8]) -> Option<String> {
    cw_meta::register_meta_names();
    if cw_meta::PsoFile::is_pso(bytes) {
        let p = cw_meta::PsoFile::from_bytes(bytes).ok()?;
        return Some(cw_meta::pso_to_xml(&p));
    }
    if bytes.starts_with(b"<?xml") {
        return Some(String::from_utf8_lossy(bytes).into_owned());
    }
    let raw = cw_rpf::rsc7::parse_rsc7(bytes).ok()?;
    if cw_meta::PsoFile::is_pso(&raw.system) {
        let p = cw_meta::PsoFile::from_bytes(&raw.system).ok()?;
        return Some(cw_meta::pso_to_xml(&p));
    }
    let meta = cw_meta::Meta::from_resource(&raw).ok()?;
    Some(cw_meta::meta_to_xml(&meta))
}

/// Read a game file as XML (meta / pso / plain xml).
fn file_xml(rpf: &RpfManager, path: &str) -> Option<String> {
    let e = rpf.find_entry(path)?;
    if e.entry().is_directory() {
        return None;
    }
    if e.entry().is_resource() {
        let raw = e.extract_resource().ok()?;
        if cw_meta::PsoFile::is_pso(&raw.system) {
            let p = cw_meta::PsoFile::from_bytes(&raw.system).ok()?;
            cw_meta::register_meta_names();
            return Some(cw_meta::pso_to_xml(&p));
        }
        cw_meta::register_meta_names();
        let meta = cw_meta::Meta::from_resource(&raw).ok()?;
        return Some(cw_meta::meta_to_xml(&meta));
    }
    meta_file_to_xml(&e.extract_file().ok()?)
}

/// Read the region list of `sp_manifest.ymt`.
pub fn load_manifest(rpf: &RpfManager) -> Vec<ScenarioRegionDef> {
    let xml = file_xml(
        rpf,
        "update\\update.rpf\\x64\\levels\\gta5\\sp_manifest.ymt",
    )
    .or_else(|| file_xml(rpf, "x64a.rpf\\levels\\gta5\\sp_manifest.ymt"));
    let Some(xml) = xml else { return Vec::new() };
    let Ok(doc) = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let Some(defs) = child(doc.root_element(), "RegionDefs") else {
        return Vec::new();
    };
    defs.children()
        .filter(|c| c.is_element() && c.has_tag_name("Item"))
        .map(|it| {
            let bb = child(it, "AABB");
            ScenarioRegionDef {
                name: text_of(it, "Name"),
                min: bb
                    .and_then(|b| child(b, "min"))
                    .map(xyz)
                    .unwrap_or_default(),
                max: bb
                    .and_then(|b| child(b, "max"))
                    .map(xyz)
                    .unwrap_or_default(),
            }
        })
        .collect()
}

/// Load one region file (blocking).
pub fn load_region(
    rpf: &RpfManager,
    def: &ScenarioRegionDef,
    enable_dlc: bool,
) -> Option<ScenarioRegion> {
    let file = format!("{}.ymt", def.name);
    let base = file.replace("platform:", "x64a.rpf").replace('/', "\\");
    let upd = file
        .replace("platform:", "update\\update.rpf\\x64")
        .replace('/', "\\");
    let xml = if enable_dlc {
        file_xml(rpf, &upd).or_else(|| file_xml(rpf, &base))
    } else {
        file_xml(rpf, &base)
    }?;
    ScenarioRegion::from_xml(def.clone(), &xml)
}

enum Slot {
    Loading,
    Ready(Arc<ScenarioRegion>),
    Failed,
}

/// Streams scenario regions in background threads as the camera comes near them.
pub struct Scenarios {
    rpf: Arc<RpfManager>,
    enable_dlc: bool,
    /// Manifest regions.
    pub defs: Arc<Vec<ScenarioRegionDef>>,
    slots: Arc<Mutex<HashMap<usize, Slot>>>,
}

impl Scenarios {
    /// Read the manifest (blocking, small).
    pub fn new(rpf: Arc<RpfManager>, enable_dlc: bool) -> Self {
        let defs = Arc::new(load_manifest(&rpf));
        Self {
            rpf,
            enable_dlc,
            defs,
            slots: Default::default(),
        }
    }

    /// Loaded regions whose box (grown by `margin`) contains the position; missing ones start
    /// loading in the background.
    pub fn regions_near(&self, pos: Vec3, margin: f32) -> Vec<Arc<ScenarioRegion>> {
        let mut out = Vec::new();
        for (i, d) in self.defs.iter().enumerate() {
            let m = Vec3::splat(margin);
            if !(pos.cmpge(d.min - m).all() && pos.cmple(d.max + m).all()) {
                continue;
            }
            let mut slots = self.slots.lock();
            match slots.get(&i) {
                Some(Slot::Ready(r)) => out.push(r.clone()),
                Some(_) => {}
                None => {
                    slots.insert(i, Slot::Loading);
                    drop(slots);
                    let rpf = self.rpf.clone();
                    let def = d.clone();
                    let store = self.slots.clone();
                    let dlc = self.enable_dlc;
                    rayon::spawn(move || {
                        let r = load_region(&rpf, &def, dlc);
                        store.lock().insert(
                            i,
                            match r {
                                Some(r) => Slot::Ready(Arc::new(r)),
                                None => Slot::Failed,
                            },
                        );
                    });
                }
            }
        }
        out
    }

    /// Number of regions loaded so far.
    pub fn loaded_count(&self) -> usize {
        self.slots
            .lock()
            .values()
            .filter(|s| matches!(s, Slot::Ready(_)))
            .count()
    }
}

// ---------------------------------------------------------------------------------------------
// Editing and saving (`YmtFile` with `ScenarioRegion.Save`)
// ---------------------------------------------------------------------------------------------

/// `CScenarioPointFlags__Flags.ExtendedRange` name in the flags text.
const EXTENDED_RANGE: &str = "ExtendedRange";

/// An editable `CScenarioPoint` (values as stored: ids index the region's look-up lists).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YmtScenarioPoint {
    /// `iType`: index into [`YmtLookUps::type_names`].
    pub type_id: u32,
    /// `ModelSetId`: index into the ped (or vehicle) model set names.
    pub model_set_id: u32,
    /// `iInterior`: index into the interior names.
    pub interior_id: u32,
    /// `iRequiredIMapId`: index into the required imap names.
    pub required_imap_id: u32,
    /// `iProbability`.
    pub probability: u32,
    /// `uAvailableInMpSp`.
    pub available_in_mp_sp: u32,
    /// `iTimeStartOverride`.
    pub time_start: u32,
    /// `iTimeEndOverride`.
    pub time_end: u32,
    /// `iRadius`.
    pub radius: u32,
    /// `iTimeTillPedLeaves`.
    pub time_till_ped_leaves: u32,
    /// `iScenarioGroup`: index into the group names.
    pub group_id: u32,
    /// `Flags` (space separated flag names).
    pub flags: String,
    /// Position.
    pub position: Vec3,
    /// Heading (radians, `vPositionAndDirection.w`).
    pub direction: f32,
}

impl YmtScenarioPoint {
    /// `ScenarioRegion.AddNode` defaults for a point at `pos` (interior, group and imap
    /// `none`, time 0 to 24).
    pub fn new_at(pos: Vec3) -> Self {
        Self {
            position: pos,
            time_start: 0,
            time_end: 24,
            ..Default::default()
        }
    }
}

/// An editable chaining graph node (`CScenarioChainingNode`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YmtChainNode {
    /// Position.
    pub position: Vec3,
    /// `hash_9B1D60AB` (the attached entity type name or hash text).
    pub unk_hash: String,
    /// `ScenarioType` name or hash text.
    pub scenario_type: String,
    /// `HasIncomingEdges`.
    pub has_incoming: bool,
    /// `HasOutgoingEdges`.
    pub has_outgoing: bool,
}

/// An editable chaining graph edge (`CScenarioChainingEdge`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct YmtChainEdge {
    /// `NodeIndexFrom`.
    pub from: u32,
    /// `NodeIndexTo`.
    pub to: u32,
    /// `Action`.
    pub action: u32,
    /// `NavMode`.
    pub nav_mode: u32,
    /// `NavSpeed`.
    pub nav_speed: u32,
}

/// An editable chain (`CScenarioChain`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct YmtChain {
    /// `hash_44F1B77A` (max users).
    pub unk: u32,
    /// Edge ids.
    pub edge_ids: Vec<u32>,
}

/// An editable point cluster (`CScenarioPointCluster`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YmtCluster {
    /// Points of the cluster.
    pub points: Vec<YmtScenarioPoint>,
    /// `LoadSavePoints` element kept verbatim.
    pub load_save_points_xml: String,
    /// Sphere centre.
    pub centre: Vec3,
    /// Sphere radius.
    pub radius: f32,
    /// `hash_4151BB75` (next spawn attempt delay).
    pub unk1: u32,
    /// `hash_BA87159C` (all points required for spawn).
    pub unk2: bool,
}

/// A scenario point attached to an entity override (`CExtensionDefSpawnPoint`). Hash valued
/// fields are kept as the names or `hash_XXXXXXXX` text of the XML so they round trip.
#[derive(Clone, Debug, PartialEq)]
pub struct YmtEntityPoint {
    /// `name`.
    pub name: String,
    /// `offsetPosition` (relative to the entity).
    pub offset_position: Vec3,
    /// `offsetRotation` (quaternion x, y, z, w).
    pub offset_rotation: glam::Vec4,
    /// `spawnType`.
    pub spawn_type: String,
    /// `pedType`.
    pub ped_type: String,
    /// `group`.
    pub group: String,
    /// `interior`.
    pub interior: String,
    /// `requiredImap`.
    pub required_imap: String,
    /// `availableInMpSp` (`kBoth`, `kOnlySp`, `kOnlyMp`).
    pub available_in_mp_sp: String,
    /// `probability`.
    pub probability: f32,
    /// `timeTillPedLeaves`.
    pub time_till_ped_leaves: f32,
    /// `radius`.
    pub radius: f32,
    /// `start` hour.
    pub start: u32,
    /// `end` hour.
    pub end: u32,
    /// `flags` (space separated flag names).
    pub flags: String,
    /// `highPri`.
    pub high_pri: bool,
    /// `extendedRange`.
    pub extended_range: bool,
    /// `shortRange`.
    pub short_range: bool,
}

impl Default for YmtEntityPoint {
    fn default() -> Self {
        Self {
            name: String::new(),
            offset_position: Vec3::ZERO,
            offset_rotation: glam::Vec4::new(0.0, 0.0, 0.0, 1.0),
            spawn_type: String::new(),
            ped_type: String::new(),
            group: String::new(),
            interior: String::new(),
            required_imap: String::new(),
            available_in_mp_sp: "kBoth".into(),
            probability: 0.0,
            time_till_ped_leaves: -1.0,
            radius: 0.0,
            start: 0,
            end: 24,
            flags: String::new(),
            high_pri: false,
            extended_range: false,
            short_range: false,
        }
    }
}

/// An editable entity override (`CScenarioEntityOverride`, CodeWalker `MCScenarioEntityOverride`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YmtEntityOverride {
    /// `EntityPosition`.
    pub position: Vec3,
    /// `EntityType` (archetype name or `hash_XXXXXXXX`).
    pub entity_type: String,
    /// `ScenarioPoints`.
    pub points: Vec<YmtEntityPoint>,
    /// `EntityMayNotAlwaysExist`.
    pub may_not_always_exist: bool,
    /// `SpecificallyPreventArtPoints`.
    pub specifically_prevent_art_points: bool,
}

/// Look-up name lists (`CScenarioPointLookUps`), as names or `hash_XXXXXXXX` text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YmtLookUps {
    /// `TypeNames`.
    pub type_names: Vec<String>,
    /// `PedModelSetNames`.
    pub ped_model_set_names: Vec<String>,
    /// `VehicleModelSetNames`.
    pub vehicle_model_set_names: Vec<String>,
    /// `GroupNames`.
    pub group_names: Vec<String>,
    /// `InteriorNames`.
    pub interior_names: Vec<String>,
    /// `RequiredIMapNames`.
    pub required_imap_names: Vec<String>,
}

impl YmtLookUps {
    /// Index of `name` in `list`, appending it when missing.
    pub fn ensure(list: &mut Vec<String>, name: &str) -> u32 {
        let h = parse_hash(name);
        if let Some(i) = list.iter().position(|n| parse_hash(n) == h) {
            return i as u32;
        }
        list.push(name.to_string());
        (list.len() - 1) as u32
    }
}

/// An editable scenario region file (`.ymt` holding a `CScenarioPointRegion`).
///
/// Parts the project window does not edit (load/save points, entity overrides) are kept as
/// XML text. [`ScenarioYmt::to_bytes`] rebuilds the acceleration grid like CodeWalker's
/// `RebuildAccelGrid` and writes the file through the meta XML importer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScenarioYmt {
    /// `VersionNumber`.
    pub version: u32,
    /// `Points/LoadSavePoints` element kept verbatim.
    pub load_save_points_xml: String,
    /// `Points/MyPoints`.
    pub points: Vec<YmtScenarioPoint>,
    /// `EntityOverrides`.
    pub entity_overrides: Vec<YmtEntityOverride>,
    /// Chaining graph nodes.
    pub nodes: Vec<YmtChainNode>,
    /// Chaining graph edges.
    pub edges: Vec<YmtChainEdge>,
    /// Chains.
    pub chains: Vec<YmtChain>,
    /// Clusters.
    pub clusters: Vec<YmtCluster>,
    /// Look-ups.
    pub lookups: YmtLookUps,
}

fn elem_children<'a, 'b>(
    n: roxmltree::Node<'a, 'b>,
    name: &'b str,
) -> impl Iterator<Item = roxmltree::Node<'a, 'b>> {
    n.children()
        .filter(move |c| c.is_element() && c.has_tag_name(name))
}

fn val_bool(n: roxmltree::Node, name: &str) -> bool {
    child(n, name).and_then(|c| c.attribute("value")) == Some("true")
}

fn xyzw(n: roxmltree::Node) -> (Vec3, f32) {
    (
        xyz(n),
        n.attribute("w").and_then(|v| v.parse().ok()).unwrap_or(0.0),
    )
}

fn name_list(n: Option<roxmltree::Node>) -> Vec<String> {
    n.map(|l| {
        elem_children(l, "Item")
            .map(|c| c.text().unwrap_or("").trim().to_string())
            .collect()
    })
    .unwrap_or_default()
}

fn ymt_points(n: Option<roxmltree::Node>) -> Vec<YmtScenarioPoint> {
    let Some(n) = n else { return Vec::new() };
    elem_children(n, "Item")
        .map(|it| {
            let (position, direction) = child(it, "vPositionAndDirection")
                .map(xyzw)
                .unwrap_or_default();
            YmtScenarioPoint {
                type_id: val_u(it, "iType"),
                model_set_id: val_u(it, "ModelSetId"),
                interior_id: val_u(it, "iInterior"),
                required_imap_id: val_u(it, "iRequiredIMapId"),
                probability: val_u(it, "iProbability"),
                available_in_mp_sp: val_u(it, "uAvailableInMpSp"),
                time_start: val_u(it, "iTimeStartOverride"),
                time_end: val_u(it, "iTimeEndOverride"),
                radius: val_u(it, "iRadius"),
                time_till_ped_leaves: val_u(it, "iTimeTillPedLeaves"),
                group_id: val_u(it, "iScenarioGroup"),
                flags: text_of(it, "Flags"),
                position,
                direction,
            }
        })
        .collect()
}

fn attr_f(n: roxmltree::Node, name: &str) -> f32 {
    n.attribute(name)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0)
}

fn val_f(n: roxmltree::Node, name: &str, default: f32) -> f32 {
    child(n, name)
        .and_then(|c| c.attribute("value"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn ymt_entity_overrides(n: Option<roxmltree::Node>) -> Vec<YmtEntityOverride> {
    let Some(n) = n else { return Vec::new() };
    elem_children(n, "Item")
        .map(|it| {
            let points = child(it, "ScenarioPoints")
                .map(|sp| {
                    elem_children(sp, "Item")
                        .map(|p| {
                            let rot = child(p, "offsetRotation");
                            YmtEntityPoint {
                                name: text_of(p, "name"),
                                offset_position: child(p, "offsetPosition")
                                    .map(xyz)
                                    .unwrap_or_default(),
                                offset_rotation: rot
                                    .map(|r| {
                                        glam::Vec4::new(
                                            attr_f(r, "x"),
                                            attr_f(r, "y"),
                                            attr_f(r, "z"),
                                            attr_f(r, "w"),
                                        )
                                    })
                                    .unwrap_or(glam::Vec4::W),
                                spawn_type: text_of(p, "spawnType"),
                                ped_type: text_of(p, "pedType"),
                                group: text_of(p, "group"),
                                interior: text_of(p, "interior"),
                                required_imap: text_of(p, "requiredImap"),
                                available_in_mp_sp: text_of(p, "availableInMpSp"),
                                probability: val_f(p, "probability", 0.0),
                                time_till_ped_leaves: val_f(p, "timeTillPedLeaves", -1.0),
                                radius: val_f(p, "radius", 0.0),
                                start: val_u(p, "start"),
                                end: val_u(p, "end"),
                                flags: text_of(p, "flags"),
                                high_pri: val_bool(p, "highPri"),
                                extended_range: val_bool(p, "extendedRange"),
                                short_range: val_bool(p, "shortRange"),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            YmtEntityOverride {
                position: child(it, "EntityPosition").map(xyz).unwrap_or_default(),
                entity_type: text_of(it, "EntityType"),
                points,
                may_not_always_exist: val_bool(it, "EntityMayNotAlwaysExist"),
                specifically_prevent_art_points: val_bool(it, "SpecificallyPreventArtPoints"),
            }
        })
        .collect()
}

fn write_text(out: &mut String, ind: &str, tag: &str, v: &str) {
    let v = v.trim();
    if v.is_empty() {
        out.push_str(&format!("{ind}<{tag} />\n"));
    } else {
        out.push_str(&format!("{ind}<{tag}>{}</{tag}>\n", esc(v)));
    }
}

fn write_entity_overrides(out: &mut String, list: &[YmtEntityOverride]) {
    if list.is_empty() {
        out.push_str(" <EntityOverrides itemType=\"CScenarioEntityOverride\" />\n");
        return;
    }
    out.push_str(" <EntityOverrides itemType=\"CScenarioEntityOverride\">\n");
    for e in list {
        out.push_str("  <Item>\n");
        out.push_str(&format!(
            "   <EntityPosition x=\"{}\" y=\"{}\" z=\"{}\" />\n",
            e.position.x, e.position.y, e.position.z
        ));
        write_text(out, "   ", "EntityType", &e.entity_type);
        if e.points.is_empty() {
            out.push_str("   <ScenarioPoints itemType=\"CExtensionDefSpawnPoint\" />\n");
        } else {
            out.push_str("   <ScenarioPoints itemType=\"CExtensionDefSpawnPoint\">\n");
            for p in &e.points {
                let i = "     ";
                out.push_str("    <Item>\n");
                write_text(out, i, "name", &p.name);
                out.push_str(&format!(
                    "{i}<offsetPosition x=\"{}\" y=\"{}\" z=\"{}\" />\n",
                    p.offset_position.x, p.offset_position.y, p.offset_position.z
                ));
                out.push_str(&format!(
                    "{i}<offsetRotation x=\"{}\" y=\"{}\" z=\"{}\" w=\"{}\" />\n",
                    p.offset_rotation.x,
                    p.offset_rotation.y,
                    p.offset_rotation.z,
                    p.offset_rotation.w
                ));
                write_text(out, i, "spawnType", &p.spawn_type);
                write_text(out, i, "pedType", &p.ped_type);
                write_text(out, i, "group", &p.group);
                write_text(out, i, "interior", &p.interior);
                write_text(out, i, "requiredImap", &p.required_imap);
                let av = if p.available_in_mp_sp.trim().is_empty() {
                    "kBoth"
                } else {
                    p.available_in_mp_sp.as_str()
                };
                write_text(out, i, "availableInMpSp", av);
                out.push_str(&format!(
                    "{i}<probability value=\"{}\" />\n{i}<timeTillPedLeaves value=\"{}\" />\n{i}<radius value=\"{}\" />\n{i}<start value=\"{}\" />\n{i}<end value=\"{}\" />\n",
                    p.probability, p.time_till_ped_leaves, p.radius, p.start, p.end
                ));
                write_text(out, i, "flags", &p.flags);
                out.push_str(&format!(
                    "{i}<highPri value=\"{}\" />\n{i}<extendedRange value=\"{}\" />\n{i}<shortRange value=\"{}\" />\n",
                    p.high_pri, p.extended_range, p.short_range
                ));
                out.push_str("    </Item>\n");
            }
            out.push_str("   </ScenarioPoints>\n");
        }
        out.push_str(&format!(
            "   <EntityMayNotAlwaysExist value=\"{}\" />\n   <SpecificallyPreventArtPoints value=\"{}\" />\n",
            e.may_not_always_exist, e.specifically_prevent_art_points
        ));
        out.push_str("  </Item>\n");
    }
    out.push_str(" </EntityOverrides>\n");
}

fn xml_slice(xml: &str, n: Option<roxmltree::Node>) -> String {
    n.map(|n| xml[n.range()].to_string()).unwrap_or_default()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn write_ids(out: &mut String, tag: &str, ids: &[u32], ind: &str) {
    if ids.is_empty() {
        out.push_str(&format!("{ind}<{tag} />\n"));
        return;
    }
    out.push_str(&format!("{ind}<{tag}>\n"));
    for c in ids.chunks(10) {
        let line: Vec<String> = c.iter().map(|v| v.to_string()).collect();
        out.push_str(&format!("{ind} {}\n", line.join(" ")));
    }
    out.push_str(&format!("{ind}</{tag}>\n"));
}

fn write_points(out: &mut String, pts: &[YmtScenarioPoint], ind: &str) {
    if pts.is_empty() {
        out.push_str(&format!("{ind}<MyPoints itemType=\"CScenarioPoint\" />\n"));
        return;
    }
    out.push_str(&format!("{ind}<MyPoints itemType=\"CScenarioPoint\">\n"));
    for p in pts {
        let i2 = format!("{ind}  ");
        out.push_str(&format!("{ind} <Item>\n"));
        let v = |out: &mut String, t: &str, x: u32| {
            out.push_str(&format!("{i2}<{t} value=\"{x}\" />\n"));
        };
        v(out, "iType", p.type_id);
        v(out, "ModelSetId", p.model_set_id);
        v(out, "iInterior", p.interior_id);
        v(out, "iRequiredIMapId", p.required_imap_id);
        v(out, "iProbability", p.probability);
        v(out, "uAvailableInMpSp", p.available_in_mp_sp);
        v(out, "iTimeStartOverride", p.time_start);
        v(out, "iTimeEndOverride", p.time_end);
        v(out, "iRadius", p.radius);
        v(out, "iTimeTillPedLeaves", p.time_till_ped_leaves);
        v(out, "iScenarioGroup", p.group_id);
        if p.flags.trim().is_empty() {
            out.push_str(&format!("{i2}<Flags />\n"));
        } else {
            out.push_str(&format!("{i2}<Flags>{}</Flags>\n", esc(p.flags.trim())));
        }
        out.push_str(&format!(
            "{i2}<vPositionAndDirection x=\"{}\" y=\"{}\" z=\"{}\" w=\"{}\" />\n",
            p.position.x, p.position.y, p.position.z, p.direction
        ));
        out.push_str(&format!("{ind} </Item>\n"));
    }
    out.push_str(&format!("{ind}</MyPoints>\n"));
}

fn write_names(out: &mut String, tag: &str, names: &[String]) {
    if names.is_empty() {
        out.push_str(&format!("  <{tag} />\n"));
        return;
    }
    out.push_str(&format!("  <{tag}>\n"));
    for n in names {
        out.push_str(&format!("   <Item>{}</Item>\n", esc(n)));
    }
    out.push_str(&format!("  </{tag}>\n"));
}

/// Acceleration grid (`rage__spdGrid2D`) and cell end indices of [`ScenarioYmt::accel_grid`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YmtAccelGrid {
    /// Min cell x.
    pub min_x: i32,
    /// Max cell x.
    pub max_x: i32,
    /// Min cell y.
    pub min_y: i32,
    /// Max cell y.
    pub max_y: i32,
    /// Cell size.
    pub cell_size: f32,
    /// Point end index per cell (+32768 for cells with extended range points).
    pub cell_ends: Vec<u32>,
    /// Point order (indices into the old point list).
    pub order: Vec<usize>,
}

impl ScenarioYmt {
    /// Parse the XML of a `CScenarioPointRegion`.
    pub fn from_xml(xml: &str) -> cw_core::Result<Self> {
        let xml = xml.trim_start_matches('\u{feff}');
        let doc = roxmltree::Document::parse(xml)
            .map_err(|e| cw_core::Error::invalid(format!("scenario xml: {e}")))?;
        let root = doc.root_element();
        if !root.has_tag_name("CScenarioPointRegion") {
            return Err(cw_core::Error::invalid("not a CScenarioPointRegion file"));
        }
        let mut s = ScenarioYmt {
            version: val_u(root, "VersionNumber"),
            ..Default::default()
        };
        if let Some(p) = child(root, "Points") {
            s.load_save_points_xml = xml_slice(xml, child(p, "LoadSavePoints"));
            s.points = ymt_points(child(p, "MyPoints"));
        }
        s.entity_overrides = ymt_entity_overrides(child(root, "EntityOverrides"));
        if let Some(g) = child(root, "ChainingGraph") {
            if let Some(n) = child(g, "Nodes") {
                s.nodes = elem_children(n, "Item")
                    .map(|it| YmtChainNode {
                        position: child(it, "Position").map(xyz).unwrap_or_default(),
                        unk_hash: text_of(it, "hash_9B1D60AB"),
                        scenario_type: text_of(it, "ScenarioType"),
                        has_incoming: val_bool(it, "HasIncomingEdges"),
                        has_outgoing: val_bool(it, "HasOutgoingEdges"),
                    })
                    .collect();
            }
            if let Some(e) = child(g, "Edges") {
                s.edges = elem_children(e, "Item")
                    .map(|it| YmtChainEdge {
                        from: val_u(it, "NodeIndexFrom"),
                        to: val_u(it, "NodeIndexTo"),
                        action: val_u(it, "Action"),
                        nav_mode: val_u(it, "NavMode"),
                        nav_speed: val_u(it, "NavSpeed"),
                    })
                    .collect();
            }
            if let Some(c) = child(g, "Chains") {
                s.chains = elem_children(c, "Item")
                    .map(|it| YmtChain {
                        unk: val_u(it, "hash_44F1B77A"),
                        edge_ids: text_of(it, "EdgeIds")
                            .split_whitespace()
                            .filter_map(|v| v.parse().ok())
                            .collect(),
                    })
                    .collect();
            }
        }
        if let Some(cl) = child(root, "Clusters") {
            s.clusters = elem_children(cl, "Item")
                .map(|it| {
                    let pts = child(it, "Points");
                    let (centre, radius) = child(it, "ClusterSphere")
                        .and_then(|c| child(c, "centerAndRadius"))
                        .map(xyzw)
                        .unwrap_or_default();
                    YmtCluster {
                        points: ymt_points(pts.and_then(|p| child(p, "MyPoints"))),
                        load_save_points_xml: xml_slice(
                            xml,
                            pts.and_then(|p| child(p, "LoadSavePoints")),
                        ),
                        centre,
                        radius,
                        unk1: val_u(it, "hash_4151BB75"),
                        unk2: val_bool(it, "hash_BA87159C"),
                    }
                })
                .collect();
        }
        if let Some(l) = child(root, "LookUps") {
            s.lookups = YmtLookUps {
                type_names: name_list(child(l, "TypeNames")),
                ped_model_set_names: name_list(child(l, "PedModelSetNames")),
                vehicle_model_set_names: name_list(child(l, "VehicleModelSetNames")),
                group_names: name_list(child(l, "GroupNames")),
                interior_names: name_list(child(l, "InteriorNames")),
                required_imap_names: name_list(child(l, "RequiredIMapNames")),
            };
        }
        Ok(s)
    }

    /// Load from the file bytes (RSC7 meta, PSO or XML).
    pub fn from_bytes(bytes: &[u8]) -> cw_core::Result<Self> {
        let xml = meta_file_to_xml(bytes)
            .ok_or_else(|| cw_core::Error::invalid("not a meta / pso / xml file"))?;
        Self::from_xml(&xml)
    }

    /// A new, empty region (`ProjectForm.NewYmt`): look-up lists start with `none`.
    pub fn new_empty() -> Self {
        let none = || vec!["none".to_string()];
        Self {
            version: 242,
            load_save_points_xml: String::new(),
            lookups: YmtLookUps {
                type_names: Vec::new(),
                ped_model_set_names: none(),
                vehicle_model_set_names: none(),
                group_names: none(),
                interior_names: none(),
                required_imap_names: none(),
            },
            ..Default::default()
        }
    }

    /// `RebuildAccelGrid`: grid extents and the point order sorted into cells.
    pub fn accel_grid(&self) -> YmtAccelGrid {
        let (mut vmin, mut vmax) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for p in &self.points {
            vmin = vmin.min(p.position);
            vmax = vmax.max(p.position);
        }
        if self.points.is_empty() {
            vmin = Vec3::ZERO;
            vmax = Vec3::ZERO;
        }
        let mut cell = 32.0f32;
        let (mut gmin, mut gmax) = (vmin.truncate() / cell, vmax.truncate() / cell);
        let range = |gmin: cw_core::glam::Vec2, gmax: cw_core::glam::Vec2| {
            let (ix0, iy0) = (gmin.x as i32, gmin.y as i32);
            let (ix1, iy1) = (gmax.x as i32, gmax.y as i32);
            (ix0, iy0, ix1, iy1, 1 + ix1 - ix0, 1 + iy1 - iy0)
        };
        let mut r = range(gmin, gmax);
        while r.4 as i64 * r.5 as i64 > 999 {
            cell *= 2.0;
            gmin *= 0.5;
            gmax *= 0.5;
            r = range(gmin, gmax);
        }
        let (ix0, iy0, ix1, iy1, rx, ry) = r;
        let count = (rx * ry).max(1) as usize;
        let mut cells: Vec<Vec<usize>> = vec![Vec::new(); count];
        for (i, p) in self.points.iter().enumerate() {
            let gx = ((p.position.x / cell) as i32 - ix0).clamp(0, rx - 1);
            let gy = ((p.position.y / cell) as i32 - iy0).clamp(0, ry - 1);
            let idx = ((gx + gy * rx) as usize).min(count - 1);
            cells[idx].push(i);
        }
        let mut order = Vec::with_capacity(self.points.len());
        let mut ends = Vec::with_capacity(count);
        for c in &cells {
            let ext = c.iter().any(|&i| {
                self.points[i]
                    .flags
                    .split_whitespace()
                    .any(|f| f == EXTENDED_RANGE)
            });
            order.extend_from_slice(c);
            let mut id = order.len() as u32;
            if ext {
                id += 32768;
            }
            ends.push(id);
        }
        YmtAccelGrid {
            min_x: ix0,
            max_x: ix1,
            min_y: iy0,
            max_y: iy1,
            cell_size: cell,
            cell_ends: ends,
            order,
        }
    }

    /// The region as meta XML, after rebuilding the acceleration grid (points are reordered by
    /// cell, as CodeWalker does on save).
    pub fn to_xml(&mut self) -> String {
        let grid = self.accel_grid();
        let pts: Vec<YmtScenarioPoint> =
            grid.order.iter().map(|&i| self.points[i].clone()).collect();
        self.points = pts;

        let mut o = String::with_capacity(64 * 1024);
        o.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<CScenarioPointRegion>\n");
        o.push_str(&format!(" <VersionNumber value=\"{}\" />\n", self.version));
        o.push_str(" <Points>\n");
        if self.load_save_points_xml.is_empty() {
            o.push_str("  <LoadSavePoints itemType=\"CExtensionDefSpawnPoint\" />\n");
        } else {
            o.push_str(&format!("  {}\n", self.load_save_points_xml));
        }
        write_points(&mut o, &self.points, "  ");
        o.push_str(" </Points>\n");
        write_entity_overrides(&mut o, &self.entity_overrides);
        o.push_str(" <ChainingGraph>\n");
        if self.nodes.is_empty() {
            o.push_str("  <Nodes itemType=\"CScenarioChainingNode\" />\n");
        } else {
            o.push_str("  <Nodes itemType=\"CScenarioChainingNode\">\n");
            for n in &self.nodes {
                o.push_str("   <Item>\n");
                o.push_str(&format!(
                    "    <Position x=\"{}\" y=\"{}\" z=\"{}\" />\n",
                    n.position.x, n.position.y, n.position.z
                ));
                for (t, v) in [
                    ("hash_9B1D60AB", &n.unk_hash),
                    ("ScenarioType", &n.scenario_type),
                ] {
                    if v.is_empty() {
                        o.push_str(&format!("    <{t} />\n"));
                    } else {
                        o.push_str(&format!("    <{t}>{}</{t}>\n", esc(v)));
                    }
                }
                o.push_str(&format!(
                    "    <HasIncomingEdges value=\"{}\" />\n    <HasOutgoingEdges value=\"{}\" />\n",
                    n.has_incoming, n.has_outgoing
                ));
                o.push_str("   </Item>\n");
            }
            o.push_str("  </Nodes>\n");
        }
        if self.edges.is_empty() {
            o.push_str("  <Edges itemType=\"CScenarioChainingEdge\" />\n");
        } else {
            o.push_str("  <Edges itemType=\"CScenarioChainingEdge\">\n");
            for e in &self.edges {
                o.push_str(&format!(
                    "   <Item>\n    <NodeIndexFrom value=\"{}\" />\n    <NodeIndexTo value=\"{}\" />\n    <Action value=\"{}\" />\n    <NavMode value=\"{}\" />\n    <NavSpeed value=\"{}\" />\n   </Item>\n",
                    e.from, e.to, e.action, e.nav_mode, e.nav_speed
                ));
            }
            o.push_str("  </Edges>\n");
        }
        if self.chains.is_empty() {
            o.push_str("  <Chains itemType=\"CScenarioChain\" />\n");
        } else {
            o.push_str("  <Chains itemType=\"CScenarioChain\">\n");
            for c in &self.chains {
                o.push_str(&format!(
                    "   <Item>\n    <hash_44F1B77A value=\"{}\" />\n",
                    c.unk
                ));
                write_ids(&mut o, "EdgeIds", &c.edge_ids, "    ");
                o.push_str("   </Item>\n");
            }
            o.push_str("  </Chains>\n");
        }
        o.push_str(" </ChainingGraph>\n");
        o.push_str(&format!(
            " <AccelGrid>\n  <MinCellX value=\"{}\" />\n  <MaxCellX value=\"{}\" />\n  <MinCellY value=\"{}\" />\n  <MaxCellY value=\"{}\" />\n  <CellDimX value=\"{}\" />\n  <CellDimY value=\"{}\" />\n </AccelGrid>\n",
            grid.min_x, grid.max_x, grid.min_y, grid.max_y, grid.cell_size, grid.cell_size
        ));
        write_ids(&mut o, "hash_E529D603", &grid.cell_ends, " ");
        if self.clusters.is_empty() {
            o.push_str(" <Clusters itemType=\"CScenarioPointCluster\" />\n");
        } else {
            o.push_str(" <Clusters itemType=\"CScenarioPointCluster\">\n");
            for c in &self.clusters {
                o.push_str("  <Item>\n   <Points>\n");
                if c.load_save_points_xml.is_empty() {
                    o.push_str("    <LoadSavePoints itemType=\"CExtensionDefSpawnPoint\" />\n");
                } else {
                    o.push_str(&format!("    {}\n", c.load_save_points_xml));
                }
                write_points(&mut o, &c.points, "    ");
                o.push_str("   </Points>\n");
                o.push_str(&format!(
                    "   <ClusterSphere>\n    <centerAndRadius x=\"{}\" y=\"{}\" z=\"{}\" w=\"{}\" />\n   </ClusterSphere>\n",
                    c.centre.x, c.centre.y, c.centre.z, c.radius
                ));
                o.push_str(&format!(
                    "   <hash_4151BB75 value=\"{}\" />\n   <hash_BA87159C value=\"{}\" />\n  </Item>\n",
                    c.unk1, c.unk2
                ));
            }
            o.push_str(" </Clusters>\n");
        }
        o.push_str(" <LookUps>\n");
        let l = &self.lookups;
        write_names(&mut o, "TypeNames", &l.type_names);
        write_names(&mut o, "PedModelSetNames", &l.ped_model_set_names);
        write_names(&mut o, "VehicleModelSetNames", &l.vehicle_model_set_names);
        write_names(&mut o, "GroupNames", &l.group_names);
        write_names(&mut o, "InteriorNames", &l.interior_names);
        write_names(&mut o, "RequiredIMapNames", &l.required_imap_names);
        o.push_str(" </LookUps>\n</CScenarioPointRegion>\n");
        o
    }

    /// `YmtFile.Save`: the RSC7 meta resource bytes.
    pub fn to_bytes(&mut self) -> cw_core::Result<Vec<u8>> {
        cw_meta::register_meta_names();
        let xml = self.to_xml();
        cw_meta::xml_to_meta_bytes(&xml)
    }

    /// The read-only view used by the world overlay.
    pub fn to_region(&mut self, def: ScenarioRegionDef) -> Option<ScenarioRegion> {
        ScenarioRegion::from_xml(def, &self.to_xml())
    }

    /// The cluster point behind a world point index. The world view lists the plain points
    /// first and the points of the clusters after them ([`ScenarioRegion::points`]); returns
    /// `(cluster, point inside the cluster)`, or `None` for a plain point or an index past the end.
    pub fn cluster_point_index(&self, world_index: usize) -> Option<(usize, usize)> {
        let mut rest = world_index.checked_sub(self.points.len())?;
        for (ci, c) in self.clusters.iter().enumerate() {
            if rest < c.points.len() {
                return Some((ci, rest));
            }
            rest -= c.points.len();
        }
        None
    }

    /// Bounding box of all points, nodes and clusters (`EditScenarioYmtPanel` "calculate
    /// extents").
    pub fn extents(&self) -> Option<(Vec3, Vec3)> {
        let mut it = self
            .points
            .iter()
            .map(|p| p.position)
            .chain(self.nodes.iter().map(|n| n.position))
            .chain(
                self.clusters
                    .iter()
                    .flat_map(|c| c.points.iter().map(|p| p.position)),
            );
        let first = it.next()?;
        Some(it.fold((first, first), |(a, b), p| (a.min(p), b.max(p))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?><CScenarioPointRegion>
 <Points><MyPoints itemType="CScenarioPoint"><Item>
   <iType value="1"/><ModelSetId value="2"/><iInterior value="0"/><iRequiredIMapId value="0"/><iProbability value="0"/>
   <uAvailableInMpSp value="1"/><iTimeStartOverride value="11"/><iTimeEndOverride value="20"/><iRadius value="0"/>
   <iTimeTillPedLeaves value="0"/><iScenarioGroup value="0"/><Flags>A B</Flags>
   <vPositionAndDirection x="1.5" y="2.5" z="3.5" w="0.5"/></Item></MyPoints></Points>
 <ChainingGraph>
  <Nodes><Item><Position x="1" y="2" z="3"/><ScenarioType>hash_C0498D43</ScenarioType><HasIncomingEdges value="false"/><HasOutgoingEdges value="true"/></Item>
  <Item><Position x="4" y="5" z="6"/><ScenarioType>hash_C0498D43</ScenarioType><HasIncomingEdges value="true"/><HasOutgoingEdges value="false"/></Item></Nodes>
  <Edges><Item><NodeIndexFrom value="0"/><NodeIndexTo value="1"/><Action value="0"/><NavMode value="1"/><NavSpeed value="2"/></Item></Edges>
  <Chains><Item><EdgeIds>0 3 4</EdgeIds></Item></Chains>
 </ChainingGraph>
 <Clusters><Item><Points><MyPoints><Item><iType value="0"/><vPositionAndDirection x="9" y="9" z="9" w="1"/></Item></MyPoints></Points>
  <ClusterSphere><centerAndRadius x="9" y="9" z="9" w="5"/></ClusterSphere></Item></Clusters>
 <LookUps><TypeNames><Item>hash_83504C9C</Item><Item>hash_CD02F9C4</Item></TypeNames></LookUps>
</CScenarioPointRegion>"#;

    #[test]
    fn parses_region() {
        let r = ScenarioRegion::from_xml(ScenarioRegionDef::default(), XML).unwrap();
        assert_eq!(r.points.len(), 2);
        assert_eq!(r.points[0].position, Vec3::new(1.5, 2.5, 3.5));
        assert_eq!(r.points[0].type_hash, 0xCD02F9C4);
        assert_eq!(r.points[0].flags, "A B");
        assert_eq!(r.points[1].cluster, Some(0));
        assert_eq!(r.nodes.len(), 2);
        assert!(r.nodes[0].has_outgoing && !r.nodes[0].has_incoming);
        assert_eq!(r.edges[0].nav_speed, 2);
        assert_eq!(r.chains[0], vec![0, 3, 4]);
        assert_eq!(r.clusters[0].radius, 5.0);
    }

    const OVERRIDE_XML: &str = r#"<?xml version="1.0"?><CScenarioPointRegion>
 <VersionNumber value="242"/>
 <Points><LoadSavePoints itemType="CExtensionDefSpawnPoint" /><MyPoints itemType="CScenarioPoint" /></Points>
 <EntityOverrides itemType="CScenarioEntityOverride">
  <Item>
   <EntityPosition x="2449.8428" y="3779.0476" z="40.61766" />
   <EntityType>prop_skid_chair_01</EntityType>
   <ScenarioPoints itemType="CExtensionDefSpawnPoint">
    <Item>
     <name />
     <offsetPosition x="0.012085" y="0.014268" z="0.100104" />
     <offsetRotation x="-0" y="-0" z="-0.999991" w="0.004185" />
     <spawnType>hash_AAF6DBE7</spawnType>
     <pedType>hash_5986A68B</pedType>
     <group />
     <interior />
     <requiredImap />
     <availableInMpSp>kBoth</availableInMpSp>
     <probability value="0" />
     <timeTillPedLeaves value="-1" />
     <radius value="36" />
     <start value="15" />
     <end value="4" />
     <flags>EventsInRadiusTriggerThreatResponse</flags>
     <highPri value="false" />
     <extendedRange value="true" />
     <shortRange value="false" />
    </Item>
   </ScenarioPoints>
   <EntityMayNotAlwaysExist value="true" />
   <SpecificallyPreventArtPoints value="false" />
  </Item>
 </EntityOverrides>
</CScenarioPointRegion>"#;

    #[test]
    fn region_lists_the_points_of_entity_overrides() {
        let r = ScenarioRegion::from_xml(ScenarioRegionDef::default(), OVERRIDE_XML).unwrap();
        assert!(r.points.is_empty());
        assert_eq!(r.entity_points.len(), 1);
        let e = r.entity_points[0];
        assert_eq!((e.entity, e.point), (0, 0));
        assert_eq!(e.entity_position, Vec3::new(2449.8428, 3779.0476, 40.61766));
        // the world position is the entity position plus the offset
        assert!(
            (e.position - e.entity_position - Vec3::new(0.012085, 0.014268, 0.100104)).length()
                < 1e-3
        );
        assert!((e.rotation.z + 0.999991).abs() < 1e-6 && (e.rotation.w - 0.004185).abs() < 1e-6);
    }

    #[test]
    fn world_point_indices_map_to_cluster_points() {
        let mut s = ScenarioYmt::from_xml(XML).unwrap();
        // one plain point, then the cluster point
        assert_eq!(s.points.len(), 1);
        assert_eq!(s.cluster_point_index(0), None);
        assert_eq!(s.cluster_point_index(1), Some((0, 0)));
        assert_eq!(s.cluster_point_index(2), None);
        let extra = s.clusters[0].points[0].clone();
        s.clusters[0].points.push(extra.clone());
        s.clusters.push(YmtCluster {
            points: vec![extra],
            ..s.clusters[0].clone()
        });
        assert_eq!(s.cluster_point_index(2), Some((0, 1)));
        assert_eq!(s.cluster_point_index(3), Some((1, 0)));
        // the region built from the file lists them in the same order
        let r = s.to_region(ScenarioRegionDef::default()).unwrap();
        assert_eq!(r.points.len(), 4);
        assert_eq!(r.points[3].cluster, Some(1));
    }

    #[test]
    fn entity_overrides_are_typed_and_round_trip() {
        let mut s = ScenarioYmt::from_xml(OVERRIDE_XML).unwrap();
        assert_eq!(s.entity_overrides.len(), 1);
        let e = &mut s.entity_overrides[0];
        assert_eq!(e.entity_type, "prop_skid_chair_01");
        assert!(e.may_not_always_exist && !e.specifically_prevent_art_points);
        assert_eq!(e.points.len(), 1);
        assert_eq!(e.points[0].spawn_type, "hash_AAF6DBE7");
        assert_eq!(e.points[0].radius, 36.0);
        assert!(e.points[0].extended_range);
        // edit, write, parse again
        e.entity_type = "prop_hobo_seat_01".into();
        e.points[0].radius = 12.5;
        e.points[0].start = 8;
        let mut p2 = e.points[0].clone();
        p2.offset_position = Vec3::new(1.0, 2.0, 3.0);
        e.points.push(p2);
        let xml = s.to_xml();
        let back = ScenarioYmt::from_xml(&xml).unwrap();
        assert_eq!(back.entity_overrides, s.entity_overrides);
        assert_eq!(back.entity_overrides[0].points.len(), 2);
        assert_eq!(back.entity_overrides[0].points[0].radius, 12.5);
        // writing again must not change anything
        let mut b2 = back.clone();
        assert_eq!(b2.to_xml(), xml);
        // and through the meta importer (RSC7)
        let bytes = s.to_bytes().expect("to_bytes");
        let again = ScenarioYmt::from_bytes(&bytes).expect("from_bytes");
        assert_eq!(again.entity_overrides.len(), 1);
        assert_eq!(again.entity_overrides[0].points.len(), 2);
        assert_eq!(again.entity_overrides[0].entity_type, "prop_hobo_seat_01");
        assert_eq!(
            again.entity_overrides[0].points[1].offset_position,
            Vec3::new(1.0, 2.0, 3.0)
        );
        assert!(again.entity_overrides[0].may_not_always_exist);
    }

    #[test]
    fn hash_parsing() {
        assert_eq!(parse_hash("hash_00000010"), 16);
        assert_eq!(parse_hash("1234"), 1234);
        assert_eq!(parse_hash("None"), joaat_lower("none"));
    }
}
