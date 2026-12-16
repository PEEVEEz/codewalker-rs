//! Project editing additions: the "New ..." actions the simple item list of
//! [`ProjectWindow::new_item`](super::ProjectWindow) does not cover (occlude models, time cycle
//! modifiers, nav polygons / points / portals, collision bounds and polygons, scenario points,
//! chain nodes, edges and clusters, audio zones / rules / emitters / lists / interiors / rooms)
//! and the LOD light and nav mesh generator jobs.

use cw_core::glam::{Vec2, Vec3, Vec4};
use cw_formats::rel::{RelDatFileType, RelFile};
use cw_formats::rel_dat151::{
    DAT151_AMBIENT_RULE, DAT151_AMBIENT_ZONE, DAT151_AMBIENT_ZONE_LIST, DAT151_INTERIOR_ROOM,
    DAT151_INTERIOR_SETTINGS, DAT151_STATIC_EMITTER, DAT151_STATIC_EMITTER_LIST, Dat151Data,
    Dat151Item, new_ambient_rule, new_ambient_zone, new_interior_room, new_interior_settings,
    new_static_emitter,
};
use cw_formats::ynv::{NavMeshPoly, YnvPoint, YnvPoly, YnvPortal};
use cw_meta::ymap::{CTimeCycleModifier, OccludeModel};
use cw_world::scenarios::{
    YmtChainEdge, YmtChainNode, YmtCluster, YmtEntityOverride, YmtEntityPoint, YmtScenarioPoint,
};

use super::cwproj::ProjectFileKind;
use super::items::{self, ItemKind, ItemRef, ItemValue, get_item, item_count};
use super::model::{FileData, FileId, Project};
use super::{Job, ProjectWindow, Sel, spawn_pos, undo};
use crate::game::Pending;
use crate::toasts::Toasts;

/// Audio item types the project window can create (`NewAudio*`), with their menu labels.
pub const AUDIO_NEW_TYPES: [(u8, &str); 7] = [
    (DAT151_AMBIENT_ZONE, "New Ambient Zone"),
    (DAT151_AMBIENT_RULE, "New Ambient Rule"),
    (DAT151_STATIC_EMITTER, "New Static Emitter"),
    (DAT151_AMBIENT_ZONE_LIST, "New Ambient Zone List"),
    (DAT151_STATIC_EMITTER_LIST, "New Static Emitter List"),
    (DAT151_INTERIOR_SETTINGS, "New Interior"),
    (DAT151_INTERIOR_ROOM, "New Interior Room"),
];

/// An empty `dat151` file (`NewAudioFile`).
pub fn new_rel_file(name: &str) -> RelFile {
    let mut w = cw_core::DataWriter::new();
    w.u32(RelDatFileType::Dat151.value());
    w.u32(4);
    w.u32(0); // data block: DataUnkVal only
    w.u32(4);
    w.u32(0); // name table
    w.u32(0); // index
    w.u32(0); // hash table
    w.u32(0); // pack table
    // a fixed, valid layout: parsing it cannot fail
    let mut f = RelFile::from_bytes(&w.into_inner(), name)
        .unwrap_or_else(|e| unreachable!("empty rel layout: {e}"));
    f.name = name.to_string();
    f
}

/// `NewAudioFile` name: `dlc<i>_game.dat151.rel`.
pub fn free_audio_name(p: &Project) -> String {
    let mut i = 1;
    loop {
        let n = format!("dlc{i}_game.dat151.rel");
        if !p.contains_name(ProjectFileKind::AudioRel, &n) {
            return n;
        }
        i += 1;
    }
}

/// `YmapOccludeModel.BuildData` for one triangle at `pos` (`pos`, `pos + Y`, `pos + X`): the
/// vertex / index bytes go into a new meta byte block that the model points at.
pub fn add_occlude_model(y: &mut cw_meta::YmapFile, verts: &[Vec3], inds: &[u8]) -> usize {
    let mut m = OccludeModel::default();
    build_occlude_data(y, &mut m, verts, inds, false);
    y.occlude_models.push(m);
    y.occlude_models.len() - 1
}

/// `YmapOccludeModel.BuildData`: write `verts` / `inds` as the model's data block and update
/// its bounds, sizes and triangle count. With `reuse` the model's current block is replaced in
/// place when nothing else points into it, otherwise a new block is appended.
fn build_occlude_data(
    y: &mut cw_meta::YmapFile,
    m: &mut OccludeModel,
    verts: &[Vec3],
    inds: &[u8],
    reuse: bool,
) {
    let mut data = Vec::with_capacity(verts.len() * 12 + inds.len());
    let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for v in verts {
        for c in v.to_array() {
            data.extend_from_slice(&c.to_le_bytes());
        }
        min = min.min(*v);
        max = max.max(*v);
    }
    if verts.is_empty() {
        min = Vec3::ZERO;
        max = Vec3::ZERO;
    }
    data.extend_from_slice(inds);
    let old_id = (m.verts_pointer & 0xFFF) as usize;
    let old_off = (m.verts_pointer >> 12) & 0xFFFFF;
    let shared = y
        .occlude_models
        .iter()
        .filter(|o| (o.verts_pointer & 0xFFF) as usize == old_id)
        .count()
        > 1;
    let can_reuse = reuse
        && old_id >= 1
        && old_off == 0
        && !shared
        && old_id <= y.meta.data_blocks.len()
        && y.meta.data_blocks[old_id - 1].structure_name_hash == cw_meta::meta::type_name::BYTE;
    if can_reuse {
        let b = &mut y.meta.data_blocks[old_id - 1];
        b.data_length = data.len() as i32;
        b.data = data.clone();
    } else {
        y.meta.data_blocks.push(cw_meta::meta::MetaDataBlock {
            structure_name_hash: cw_meta::meta::type_name::BYTE,
            data_length: data.len() as i32,
            data_pointer: 0,
            data: data.clone(),
        });
        m.verts_pointer = y.meta.data_blocks.len() as u64; // 1-based block index, offset 0
    }
    m.bmin = min;
    m.bmax = max;
    m.data_size = data.len() as u32;
    m.num_verts_in_bytes = (verts.len() * 12) as u16;
    m.num_tris = (inds.len() / 3 + 32768) as u16;
}

/// `YmapOccludeModel.BuildVertices`: rebuild the shared vertex list and the byte indices from
/// triangle corners. Vertices equal by value are shared; past 255 vertices index 0 is used,
/// like CodeWalker.
pub fn occlude_from_triangles(tris: &[[Vec3; 3]]) -> (Vec<Vec3>, Vec<u8>) {
    let mut verts: Vec<Vec3> = Vec::new();
    let mut inds = Vec::with_capacity(tris.len() * 3);
    for t in tris {
        for c in t {
            let key = c.to_array().map(f32::to_bits);
            let found = verts
                .iter()
                .position(|v| v.to_array().map(f32::to_bits) == key);
            let i = match found {
                Some(i) => i as u8,
                None if verts.len() > 255 => 0,
                None => {
                    verts.push(*c);
                    (verts.len() - 1) as u8
                }
            };
            inds.push(i);
        }
    }
    (verts, inds)
}

/// Replace the geometry of occlude model `index` (`BuildData`). Returns false when the index
/// is out of range.
pub fn set_occlude_geometry(
    y: &mut cw_meta::YmapFile,
    index: usize,
    verts: &[Vec3],
    inds: &[u8],
) -> bool {
    let Some(mut m) = y.occlude_models.get(index).cloned() else {
        return false;
    };
    build_occlude_data(y, &mut m, verts, inds, true);
    y.occlude_models[index] = m;
    true
}

/// Default time cycle modifier: a 20 m box around `pos`, full strength all day.
pub fn new_time_cycle_modifier(pos: Vec3) -> CTimeCycleModifier {
    CTimeCycleModifier {
        name: 0,
        min_extents: Vec4::new(pos.x - 10.0, pos.y - 10.0, pos.z - 10.0, 0.0),
        max_extents: Vec4::new(pos.x + 10.0, pos.y + 10.0, pos.z + 10.0, 0.0),
        percentage: 100.0,
        range: 10.0,
        start_hour: 0,
        end_hour: 23,
    }
}

/// A new nav polygon: a triangle at `pos` (anticlockwise), in the navmesh's area.
pub fn new_nav_poly(area_id: u32, pos: Vec3) -> YnvPoly {
    let vertices = vec![pos, pos + Vec3::X, pos + Vec3::Y];
    YnvPoly {
        raw: NavMeshPoly {
            area_id: area_id as u16,
            ..Default::default()
        },
        index: 0,
        position: (vertices[0] + vertices[1] + vertices[2]) / 3.0,
        indices: Vec::new(),
        vertices,
        edges: Vec::new(),
        portal_links: Vec::new(),
    }
}

/// Add a triangle (`BoundGeometry.AddPolygon(Triangle)` with `NewCollisionPoly` positions:
/// `pos`, `pos + X`, `pos + Y`) to a geometry. Returns the polygon index.
fn add_bound_triangle(b: &mut cw_resource::bounds::Bounds, pos: Vec3) -> Option<usize> {
    use cw_resource::bounds::{BoundPolygon, BoundPolygonTriangle, BoundsData};
    let g = match &mut b.data {
        BoundsData::Geometry(g) => &mut **g,
        BoundsData::Bvh(v) => &mut v.geometry,
        _ => return None,
    };
    let local = pos - g.center_geom;
    let v0 = g.vertices.len();
    if v0 + 3 > 0x7FFF {
        return None;
    }
    g.vertices.extend([local, local + Vec3::X, local + Vec3::Y]);
    let in_step = g.polygon_material_indices.len() == g.polygons.len();
    g.polygons
        .push(BoundPolygon::Triangle(BoundPolygonTriangle {
            tri_area: 0.5,
            tri_index: [v0 as u16, v0 as u16 + 1, v0 as u16 + 2],
            edge_index: [0xFFFF; 3],
        }));
    if in_step {
        g.polygon_material_indices.push(0);
    }
    if g.materials.is_empty() {
        g.materials.push(Default::default());
    }
    Some(g.polygons.len() - 1)
}

impl ProjectWindow {
    /// Run a file operation as one undo step and select the item it created.
    fn file_op_new(
        &mut self,
        file: FileId,
        kind: ItemKind,
        op: impl FnOnce(&mut FileData) -> Option<usize>,
    ) {
        let label = format!("New {}", super::kind_label(kind));
        let Some(p) = &mut self.project else {
            return;
        };
        let mut idx = None;
        let ok = undo::do_file_op(p, &mut self.undo, &label, file, |d| {
            idx = op(d);
            idx.is_some()
        });
        match (ok, idx) {
            (true, Some(index)) => {
                self.structure_changed = true;
                self.select(Sel::Item(ItemRef { file, kind, index }));
                self.status = label;
            }
            _ => self.status = format!("{label}: not possible here"),
        }
    }

    /// The "New ..." actions not handled by the simple list in `new_item`.
    pub(super) fn new_item_extra(&mut self, kind: ItemKind, file: FileId, pos: Vec3) {
        let Some(p) = &self.project else {
            return;
        };
        let sel = self.selected_item().filter(|r| r.file == file);
        let r = ItemRef {
            file,
            kind,
            index: usize::MAX,
        };
        let label = format!("New {}", super::kind_label(kind));
        match kind {
            ItemKind::OccludeModel => self.file_op_new(file, kind, move |d| {
                let y = d.ymap_mut()?;
                Some(add_occlude_model(
                    y,
                    &[pos, pos + Vec3::Y, pos + Vec3::X],
                    &[0, 1, 2],
                ))
            }),
            ItemKind::TimeCycleModifier => {
                let v = ItemValue::TimeCycleModifier(new_time_cycle_modifier(pos));
                self.insert(r, v, &label);
            }
            ItemKind::YnvPoly => {
                let Some(y) = p.entry(file).and_then(|e| e.data.ynv()) else {
                    return;
                };
                let v = ItemValue::YnvPoly(Box::new(new_nav_poly(y.nav.area_id, pos)));
                self.insert(r, v, &label);
            }
            ItemKind::YnvPoint => {
                let v = ItemValue::YnvPoint(YnvPoint {
                    position: pos,
                    ..Default::default()
                });
                self.insert(r, v, &label);
            }
            ItemKind::YnvPortal => {
                let Some(y) = p.entry(file).and_then(|e| e.data.ynv()) else {
                    return;
                };
                let a = y.nav.area_id & 0x3FFF;
                let mut v = YnvPortal {
                    position_from: pos,
                    position_to: pos + Vec3::new(0.0, 1.0, 0.0),
                    ..Default::default()
                };
                v.raw.ty = 1;
                v.raw.area_flags = a | (a << 14);
                self.insert(r, ItemValue::YnvPortal(v), &label);
            }
            ItemKind::Bounds => {
                // NewCollisionBounds: a new BVH geometry child of the composite root
                let Some(FileData::Ybn(root)) = p.entry(file).map(|e| &e.data) else {
                    return;
                };
                if root.composite().is_none() {
                    self.status = "New Bounds needs a composite root".into();
                    return;
                }
                let mut b = cw_resource::bounds_write::new_bounds(
                    cw_resource::bounds::BoundsType::GeometryBvh,
                    cw_resource::bounds::BoundsData::Bvh(Box::default()),
                );
                if let cw_resource::bounds::BoundsData::Bvh(v) = &mut b.data {
                    v.geometry.center_geom = pos;
                }
                b.box_center = pos;
                b.sphere_center = pos;
                let _ = add_bound_triangle(&mut b, pos);
                self.insert(r, ItemValue::Bounds(Box::new(b)), &label);
            }
            ItemKind::BoundPoly { .. } | ItemKind::BoundVertex { .. } => {
                // the selected bounds, else the root or the first geometry child
                let bi = match sel.map(|s| s.kind) {
                    Some(ItemKind::BoundPoly { bounds } | ItemKind::BoundVertex { bounds }) => {
                        Some(bounds)
                    }
                    Some(ItemKind::Bounds) => sel.map(|s| s.index),
                    _ => None,
                };
                let bi = bi.or_else(|| {
                    let n = item_count(p, file, ItemKind::Bounds);
                    (0..n).find(|&i| {
                        matches!(
                            get_item(p, ItemRef { file, kind: ItemKind::Bounds, index: i }),
                            Some(ItemValue::Bounds(b)) if b.geometry().is_some()
                        )
                    })
                });
                let Some(bi) = bi else {
                    self.status = "New Polygon needs a geometry bounds".into();
                    return;
                };
                self.file_op_new(file, ItemKind::BoundPoly { bounds: bi }, move |d| {
                    let FileData::Ybn(root) = d else {
                        return None;
                    };
                    let b = if bi == 0 {
                        &mut **root
                    } else {
                        match &mut root.data {
                            cw_resource::bounds::BoundsData::Composite(c) => {
                                c.children.get_mut(bi - 1)?.as_mut()?
                            }
                            _ => return None,
                        }
                    };
                    add_bound_triangle(b, pos)
                });
            }
            ItemKind::ScenarioPoint => {
                // copy the selected point like ScenarioRegion.AddNode(copy)
                let blank = std::mem::take(&mut self.new_blank_point);
                let mut pt = match sel.and_then(|s| get_item(p, s)) {
                    Some(ItemValue::ScenarioPoint(c)) if !blank => *c,
                    _ => YmtScenarioPoint::new_at(pos),
                };
                pt.position = pos;
                self.insert(r, ItemValue::ScenarioPoint(Box::new(pt)), &label);
            }
            ItemKind::ScenarioNode => {
                let copy = match sel.and_then(|s| get_item(p, s).map(|v| (s, v))) {
                    Some((s, ItemValue::ScenarioNode(n))) => Some((s.index, *n)),
                    _ => None,
                };
                // AddNode(copy) with a chaining node: also add an edge from the copied node
                self.file_op_new(file, kind, move |d| {
                    let s = d.scenario_mut()?;
                    let mut n = copy.as_ref().map(|c| c.1.clone()).unwrap_or(YmtChainNode {
                        scenario_type: "standing".into(),
                        ..Default::default()
                    });
                    n.position = pos;
                    s.nodes.push(n);
                    let ni = s.nodes.len() - 1;
                    if let Some((from, _)) = copy {
                        let ex = s
                            .edges
                            .iter()
                            .find(|e| e.from as usize == from || e.to as usize == from)
                            .copied()
                            .unwrap_or_default();
                        s.edges.push(YmtChainEdge {
                            from: from as u32,
                            to: ni as u32,
                            ..ex
                        });
                        let ei = (s.edges.len() - 1) as u32;
                        if let Some(c) = s.chains.iter_mut().find(|c| {
                            c.edge_ids.iter().any(|&id| {
                                s.edges.get(id as usize).is_some_and(|e| {
                                    e.to as usize == from || e.from as usize == from
                                })
                            })
                        }) {
                            c.edge_ids.push(ei);
                        }
                    }
                    items::update_scenario_node_flags(s);
                    Some(ni)
                });
            }
            ItemKind::ScenarioEdge => {
                let (from, to) = match sel.and_then(|s| get_item(p, s).map(|v| (s, v))) {
                    Some((s, ItemValue::ScenarioNode(_))) => (s.index as u32, s.index as u32),
                    Some((_, ItemValue::ScenarioEdge(e))) => (e.from, e.to),
                    _ => (0, 0),
                };
                self.file_op_new(file, kind, move |d| {
                    let s = d.scenario_mut()?;
                    if s.nodes.is_empty() {
                        return None;
                    }
                    s.edges.push(YmtChainEdge {
                        from,
                        to,
                        ..Default::default()
                    });
                    items::update_scenario_node_flags(s);
                    Some(s.edges.len() - 1)
                });
            }
            ItemKind::ScenarioCluster => {
                let c = YmtCluster {
                    points: vec![YmtScenarioPoint::new_at(pos)],
                    centre: pos,
                    radius: 10.0,
                    unk1: 0,
                    unk2: false,
                    load_save_points_xml: String::new(),
                };
                self.insert(r, ItemValue::ScenarioCluster(Box::new(c)), &label);
            }
            ItemKind::ScenarioEntity => {
                // `AddScenarioEntity`: copy the selected override (type and points), else a bare
                // one at the spawn position
                let mut e = match sel.and_then(|s| get_item(p, s)) {
                    Some(ItemValue::ScenarioEntity(e)) => *e,
                    _ => YmtEntityOverride {
                        entity_type: String::new(),
                        points: vec![YmtEntityPoint::default()],
                        ..Default::default()
                    },
                };
                e.position = pos;
                self.insert(r, ItemValue::ScenarioEntity(Box::new(e)), &label);
            }
            ItemKind::AudioItem => self.new_audio_item(file, DAT151_AMBIENT_ZONE),
            _ => self.status = format!("New {} is not available", super::kind_label(kind)),
        }
    }

    /// `NewAudioAmbientZone`, `NewAudioAmbientRule`, `NewAudioStaticEmitter`,
    /// `NewAudioAmbientZoneList`, `NewAudioStaticEmitterList`, `NewAudioInterior`,
    /// `NewAudioInteriorRoom`.
    pub(super) fn new_audio_item(&mut self, file: FileId, type_id: u8) {
        let pos = spawn_pos(20.0);
        let Some(rel) = self
            .project
            .as_ref()
            .and_then(|p| p.entry(file))
            .and_then(|e| e.data.rel())
        else {
            return;
        };
        let (base, data) = match type_id {
            DAT151_AMBIENT_ZONE => (
                "ambientzone",
                Dat151Data::AmbientZone(Box::new(new_ambient_zone(pos))),
            ),
            DAT151_AMBIENT_RULE => (
                "ambientrule",
                Dat151Data::AmbientRule(Box::new(new_ambient_rule(pos))),
            ),
            DAT151_STATIC_EMITTER => (
                "staticemitter",
                Dat151Data::StaticEmitter(Box::new(new_static_emitter(pos))),
            ),
            DAT151_AMBIENT_ZONE_LIST => ("zonelist", Dat151Data::AmbientZoneList(Vec::new())),
            DAT151_STATIC_EMITTER_LIST => {
                ("emitterlist", Dat151Data::StaticEmitterList(Vec::new()))
            }
            DAT151_INTERIOR_SETTINGS => (
                "interior",
                Dat151Data::InteriorSettings(Box::new(new_interior_settings())),
            ),
            DAT151_INTERIOR_ROOM => (
                "room",
                Dat151Data::InteriorRoom(Box::new(new_interior_room())),
            ),
            _ => return,
        };
        // CodeWalker always names them `<base>1`; pick a free name instead of a duplicate
        let mut n = 1;
        let (name, hash) = loop {
            let name = format!("{base}{n}");
            let h = cw_core::joaat(&name);
            if !rel.data_dict.contains_key(&h) {
                break (name, h);
            }
            n += 1;
        };
        cw_core::JenkIndex::global().ensure(&name);
        let bytes = Dat151Item::new(data).to_bytes();
        let d = cw_formats::rel::RelData {
            name: Some(name),
            name_hash: hash,
            data_offset: cw_formats::rel_write::NEW_ITEM_OFFSET,
            data_length: bytes.len() as u32,
            type_id,
            data: bytes,
            item: cw_formats::rel::RelItem::Raw,
            references: Vec::new(),
        };
        let r = ItemRef {
            file,
            kind: ItemKind::AudioItem,
            index: usize::MAX,
        };
        let label = AUDIO_NEW_TYPES
            .iter()
            .find(|t| t.0 == type_id)
            .map_or("New Audio Item", |t| t.1)
            .to_string();
        self.insert(r, ItemValue::AudioItem(Box::new(d)), &label);
    }

    /// Delete a scenario chain node with its edges (one undo step).
    pub(super) fn delete_scenario_node(&mut self, r: ItemRef) -> bool {
        let Some(p) = &mut self.project else {
            return false;
        };
        undo::do_file_op(p, &mut self.undo, "Delete ScenarioNode", r.file, |d| {
            d.scenario_mut()
                .is_some_and(|s| items::remove_scenario_node(s, r.index))
        })
    }

    // ------------------------------------------------------------------ generators

    /// `GenerateLODLightsPanel.GenerateButton_Click`.
    pub(super) fn start_lod_lights(&mut self, ctx: &cw_render::egui::Context) {
        let Some(cache) = super::overlay::cache() else {
            self.tools.status = "Game files are not loaded".into();
            return;
        };
        let Some(p) = &self.project else {
            self.tools.status = "No project open".into();
            return;
        };
        let ymaps: Vec<cw_meta::YmapFile> = p
            .entries_of(ProjectFileKind::Ymap)
            .filter_map(|e| e.data.ymap().cloned())
            .collect();
        let name = self.tools.lod_lights_name.trim().to_string();
        let progress = self.tools.progress.clone();
        self.tools.busy = true;
        self.jobs.push(Job::LodLights(Pending::spawn_thread(
            ctx,
            "Generate LOD lights",
            move || {
                let status = |s: String| {
                    if let Ok(mut p) = progress.lock() {
                        *p = s;
                    }
                };
                super::lodlights::generate_lod_lights(&cache, &ymaps, &name, &status)
                    .map_err(|e| e.to_string())
            },
        )));
    }

    /// `GenerateNavMeshPanel.GenerateButton_Click`.
    pub(super) fn start_navmesh(&mut self, ctx: &cw_render::egui::Context) {
        let Some(cache) = super::overlay::cache() else {
            self.tools.status = "Game files are not loaded".into();
            return;
        };
        let min = Vec2::from(self.tools.nav_min);
        let max = Vec2::from(self.tools.nav_max);
        if min == max {
            self.tools.status = "Unable to generate - No valid area was specified! Make sure Min and Max form a box around the area you want to generate the nav meshes for.".into();
            return;
        }
        if min.x < -6000.0 || min.y < -6000.0 || max.x > 9000.0 || max.y > 9000.0 {
            self.status =
                "Warning: min/max goes outside the possible navmesh area (-6000 to 9000)".into();
        }
        let progress = self.tools.progress.clone();
        self.tools.busy = true;
        self.jobs.push(Job::NavMesh(Pending::spawn_thread(
            ctx,
            "Generate nav meshes",
            move || {
                let last = std::sync::Mutex::new(String::new());
                let status = |s: String| {
                    if let Ok(mut l) = last.lock() {
                        *l = s.clone();
                    }
                    if let Ok(mut p) = progress.lock() {
                        *p = s;
                    }
                };
                let r = super::navgen::generate_navmesh(&cache, min, max, &status)
                    .map_err(|e| e.to_string())?;
                let msg = last.lock().map(|l| l.clone()).unwrap_or_default();
                Ok((r, msg))
            },
        )));
    }

    /// Add the generated LOD light ymaps to the project (`AddYmapToProject`).
    pub(super) fn apply_lod_lights(
        &mut self,
        r: Result<super::lodlights::LodLightsOutput, String>,
        toasts: &mut Toasts,
    ) {
        self.tools.busy = false;
        let out = match r {
            Ok(o) => o,
            Err(e) => {
                self.tools.status = e.clone();
                toasts.error(e);
                return;
            }
        };
        let n = out.count;
        for (name, y) in [out.lod, out.distant] {
            self.add_generated(ProjectFileKind::Ymap, name, FileData::Ymap(Box::new(y)));
        }
        self.tools.status = format!("Process complete. {n} lights.");
    }

    /// Add the generated ynvs to the project.
    pub(super) fn apply_navmesh(
        &mut self,
        r: Result<(Vec<(String, cw_formats::YnvFile)>, String), String>,
        toasts: &mut Toasts,
    ) {
        self.tools.busy = false;
        let (ynvs, msg) = match r {
            Ok(o) => o,
            Err(e) => {
                self.tools.status = e.clone();
                toasts.error(e);
                return;
            }
        };
        let n = ynvs.len();
        for (name, y) in ynvs {
            self.add_generated(
                ProjectFileKind::Ynv,
                format!("{name}.ynv"),
                FileData::Ynv(Box::new(y)),
            );
        }
        self.tools.status = if msg.is_empty() {
            format!("Process complete. {n} nav meshes.")
        } else {
            format!("{msg} ({n} nav meshes)")
        };
    }

    /// Add (or replace) a generated file in the project, marked as changed.
    fn add_generated(&mut self, kind: ProjectFileKind, name: String, data: FileData) {
        let p = self.ensure_project();
        let old = p
            .entries_of(kind)
            .find(|e| e.name.eq_ignore_ascii_case(&name))
            .map(|e| e.id);
        if let Some(old) = old {
            p.remove_entry(old);
        }
        let path = p.file.full_path(&name);
        if let Some(id) = p.add_entry(kind, name, path, data) {
            p.set_changed(id);
            self.current.insert(kind, id);
        }
        self.undo.clear();
        self.structure_changed = true;
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::items::insert_item;
    use crate::project::model::parse_file;
    use crate::project::save::entry_bytes;
    use std::path::PathBuf;

    fn add(p: &mut Project, kind: ProjectFileKind, name: &str, data: FileData) -> FileId {
        p.add_entry(kind, name.into(), PathBuf::new(), data)
            .expect("add entry")
    }

    fn ins(p: &mut Project, file: FileId, kind: ItemKind, v: ItemValue) -> usize {
        let r = ItemRef {
            file,
            kind,
            index: usize::MAX,
        };
        insert_item(p, r, &v).expect("insert")
    }

    /// Save a project file and parse the bytes back like opening it again.
    fn reopen(p: &Project, id: FileId) -> FileData {
        let e = p.entry(id).expect("entry");
        let bytes = entry_bytes(e).expect("save");
        parse_file(e.kind, &e.name, bytes).expect("reparse")
    }

    fn tris_of(g: &cw_meta::ymap::OccludeModelData) -> Vec<[Vec3; 3]> {
        g.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|k| {
                [
                    g.vertices[k[0] as usize],
                    g.vertices[k[1] as usize],
                    g.vertices[k[2] as usize],
                ]
            })
            .collect()
    }

    /// Edit a triangle, add one and delete one on a synthetic model, save and re-parse.
    #[test]
    fn occlude_triangle_edit_round_trip() {
        let mut y = cw_meta::YmapFile::default();
        let p = Vec3::new(10.0, 20.0, 30.0);
        let i = add_occlude_model(&mut y, &[p, p + Vec3::Y, p + Vec3::X], &[0, 1, 2]);
        let tris = |y: &cw_meta::YmapFile| -> Vec<[Vec3; 3]> {
            let g = y.occlude_model_data(&y.occlude_models[i]).unwrap();
            tris_of(&g)
        };
        let mut t = tris(&y);
        // move a corner, add a copy shifted up
        t[0][1] = p + Vec3::new(0.0, 5.0, 1.0);
        let mut extra = t[0];
        for c in &mut extra {
            c.z += 10.0;
        }
        t.push(extra);
        let (v, ind) = occlude_from_triangles(&t);
        assert!(set_occlude_geometry(&mut y, i, &v, &ind));
        assert_eq!(tris(&y), t);
        assert_eq!(y.occlude_models[i].num_tris, 2 + 32768);
        // delete the first triangle
        t.remove(0);
        let (v, ind) = occlude_from_triangles(&t);
        assert!(set_occlude_geometry(&mut y, i, &v, &ind));
        let bytes = y.to_resource_bytes().expect("write");
        let back = cw_meta::YmapFile::from_bytes(&bytes).expect("reparse");
        let g = back.occlude_model_data(&back.occlude_models[i]).unwrap();
        let got: Vec<[Vec3; 3]> = tris_of(&g);
        assert_eq!(got, t);
        assert_eq!(back.occlude_models[i].bmin, p + Vec3::new(0.0, 0.0, 10.0));
    }

    /// Edit a real game ymap's occlude model and save / re-parse it (`GTA_FOLDER`).
    #[test]
    #[ignore = "needs GTA_FOLDER"]
    fn real_occlude_model_edit_round_trip() {
        let Ok(folder) = std::env::var("GTA_FOLDER") else {
            eprintln!("GTA_FOLDER not set");
            return;
        };
        let cache = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join("codewalker-rs").join("keys.bin"));
        cw_crypto::GtaKeys::load_for_game(&folder, false, cache.as_deref()).expect("keys");
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf = cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf");
        let mut tested = 0;
        for n in 0..8 {
            let path = format!(
                "update\\update.rpf\\dlc_patch\\mpapartment\\x64\\levels\\gta5\\_hills\\cityhills_02\\ch2_occl.rpf\\apa_ch2_occl_{n:02}.ymap"
            );
            let Some(e) = rpf.find_entry(&path) else {
                continue;
            };
            let bytes = e.extract_raw().expect("extract");
            let mut y = cw_meta::YmapFile::from_bytes(&bytes).expect("parse");
            if y.occlude_models.is_empty() {
                continue;
            }
            let before: Vec<_> = y
                .occlude_models
                .iter()
                .map(|m| y.occlude_model_data(m).expect("geometry"))
                .collect();
            let mi = 0;
            let g = &before[mi];
            let mut t: Vec<[Vec3; 3]> = tris_of(g);
            assert!(!t.is_empty());
            let n_before = t.len();
            t[0][0] += Vec3::new(0.0, 0.0, 2.5); // move a corner
            t.push(t[0]); // add a triangle
            if t.len() > 3 {
                t.remove(1); // delete a triangle
            }
            let (v, ind) = occlude_from_triangles(&t);
            assert!(set_occlude_geometry(&mut y, mi, &v, &ind));
            let out = y.to_resource_bytes().expect("write ymap");
            if let Ok(d) = std::env::var("CW_TEST_OUT") {
                let _ = std::fs::write(std::path::Path::new(&d).join("s3_occlude_edit.ymap"), &out);
            }
            let back = cw_meta::YmapFile::from_bytes(&out).expect("reparse");
            assert_eq!(back.occlude_models.len(), y.occlude_models.len());
            let g2 = back
                .occlude_model_data(&back.occlude_models[mi])
                .expect("geometry");
            let got: Vec<[Vec3; 3]> = tris_of(&g2);
            assert_eq!(got, t);
            assert_eq!(back.occlude_models[mi].num_tris as usize - 32768, t.len());
            // the other models are untouched
            for (k, b) in before.iter().enumerate().skip(1) {
                let g3 = back
                    .occlude_model_data(&back.occlude_models[k])
                    .expect("geometry");
                assert_eq!(g3.vertices, b.vertices, "model {k}");
                assert_eq!(g3.indices, b.indices, "model {k}");
            }
            println!(
                "{path}: model 0 {n_before} -> {} triangles, {} models",
                t.len(),
                back.occlude_models.len()
            );
            tested += 1;
            if tested == 3 {
                break;
            }
        }
        assert!(tested > 0, "no occlude ymap found");
    }

    #[test]
    fn new_occlude_model_and_tcm_save() {
        let mut p = Project::new();
        let id = add(
            &mut p,
            ProjectFileKind::Ymap,
            "occl.ymap",
            FileData::Ymap(Box::default()),
        );
        let pos = Vec3::new(100.0, 200.0, 30.0);
        if let Some(FileData::Ymap(y)) = p.entry_mut(id).map(|e| &mut e.data) {
            add_occlude_model(y, &[pos, pos + Vec3::Y, pos + Vec3::X], &[0, 1, 2]);
            add_occlude_model(y, &[pos, pos + Vec3::Z, pos + Vec3::X], &[0, 2, 1]);
        }
        ins(
            &mut p,
            id,
            ItemKind::TimeCycleModifier,
            ItemValue::TimeCycleModifier(new_time_cycle_modifier(pos)),
        );
        let FileData::Ymap(y) = reopen(&p, id) else {
            panic!("not a ymap");
        };
        assert_eq!(y.occlude_models.len(), 2);
        assert_eq!(y.time_cycle_modifiers.len(), 1);
        let m = &y.occlude_models[1];
        assert_eq!(m.num_tris, 32769);
        assert_eq!(m.num_verts_in_bytes, 36);
        assert_eq!(m.bmin, pos);
        assert_eq!(m.bmax, pos + Vec3::ONE.with_y(0.0));
        let id1 = (m.verts_pointer & 0xFFF) as u32;
        let off = (m.verts_pointer >> 12) as u32;
        let data = y
            .meta
            .byte_array_at(id1.saturating_sub(1), off, m.data_size)
            .expect("occlude data");
        assert_eq!(&data[36..39], &[0, 2, 1]);
        assert_eq!(
            f32::from_le_bytes([data[12], data[13], data[14], data[15]]),
            pos.x
        );
    }

    #[test]
    fn new_nav_items_save() {
        let mut p = Project::new();
        let pos = Vec3::new(160.0, -950.0, 30.0);
        let (name, y) = cw_formats::YnvFile::new_for_cell(pos);
        let area = y.nav.area_id;
        let id = add(
            &mut p,
            ProjectFileKind::Ynv,
            &format!("{name}.ynv"),
            FileData::Ynv(Box::new(y)),
        );
        ins(
            &mut p,
            id,
            ItemKind::YnvPoly,
            ItemValue::YnvPoly(Box::new(new_nav_poly(area, pos))),
        );
        ins(
            &mut p,
            id,
            ItemKind::YnvPoly,
            ItemValue::YnvPoly(Box::new(new_nav_poly(
                area,
                pos + Vec3::new(3.0, 0.0, 50.0),
            ))),
        );
        ins(
            &mut p,
            id,
            ItemKind::YnvPoint,
            ItemValue::YnvPoint(YnvPoint {
                position: pos,
                ..Default::default()
            }),
        );
        let FileData::Ynv(back) = reopen(&p, id) else {
            panic!("not a ynv");
        };
        assert_eq!(back.polys.len(), 2);
        assert_eq!(back.points.len(), 1);
        assert_eq!(back.nav.area_id, area);
        let v = back.polys[1].vertices[0];
        assert!(
            (v - (pos + Vec3::new(3.0, 0.0, 50.0))).length() < 0.1,
            "{v}"
        );
    }

    #[test]
    fn new_collision_polys_save() {
        use cw_resource::bounds::{BoundsData, BoundsType};
        let pos = Vec3::new(10.0, 20.0, 5.0);
        let mut b = cw_resource::bounds_write::new_bounds(
            BoundsType::GeometryBvh,
            BoundsData::Bvh(Box::default()),
        );
        assert_eq!(add_bound_triangle(&mut b, pos), Some(0));
        assert_eq!(add_bound_triangle(&mut b, pos + Vec3::X * 4.0), Some(1));
        let mut p = Project::new();
        let id = add(
            &mut p,
            ProjectFileKind::Ybn,
            "coll.ybn",
            FileData::Ybn(Box::new(b)),
        );
        let FileData::Ybn(back) = reopen(&p, id) else {
            panic!("not a ybn");
        };
        let g = back.geometry().expect("geometry");
        assert_eq!(g.polygons.len(), 2);
        assert_eq!(g.vertices.len(), 6);
    }

    #[test]
    fn new_scenario_items_save() {
        let mut p = Project::new();
        let id = add(
            &mut p,
            ProjectFileKind::Scenario,
            "new.ymt",
            FileData::Scenario(Box::new(cw_world::scenarios::ScenarioYmt::new_empty())),
        );
        let pos = Vec3::new(1.0, 2.0, 3.0);
        ins(
            &mut p,
            id,
            ItemKind::ScenarioPoint,
            ItemValue::ScenarioPoint(Box::new(YmtScenarioPoint::new_at(pos))),
        );
        ins(
            &mut p,
            id,
            ItemKind::ScenarioNode,
            ItemValue::ScenarioNode(Box::new(YmtChainNode {
                position: pos,
                scenario_type: "standing".into(),
                ..Default::default()
            })),
        );
        let FileData::Scenario(s) = reopen(&p, id) else {
            panic!("not a scenario");
        };
        assert_eq!(s.points.len(), 1);
        assert_eq!(s.nodes.len(), 1);
        assert!((s.points[0].position - pos).length() < 0.01);
    }

    #[test]
    fn new_audio_items_save() {
        let mut p = Project::new();
        let name = free_audio_name(&p);
        assert_eq!(name, "dlc1_game.dat151.rel");
        let id = add(
            &mut p,
            ProjectFileKind::AudioRel,
            &name,
            FileData::AudioRel(Box::new(new_rel_file(&name))),
        );
        let pos = Vec3::new(5.0, 6.0, 7.0);
        for (i, data) in [
            Dat151Data::AmbientZone(Box::new(new_ambient_zone(pos))),
            Dat151Data::StaticEmitter(Box::new(new_static_emitter(pos))),
            Dat151Data::InteriorRoom(Box::new(new_interior_room())),
        ]
        .into_iter()
        .enumerate()
        {
            let n = format!("n_test_item{i}");
            let t = data.type_id();
            let bytes = Dat151Item::new(data).to_bytes();
            let d = cw_formats::rel::RelData {
                name: Some(n.clone()),
                name_hash: cw_core::joaat(&n),
                data_offset: cw_formats::rel_write::NEW_ITEM_OFFSET,
                data_length: bytes.len() as u32,
                type_id: t,
                data: bytes,
                item: cw_formats::rel::RelItem::Raw,
                references: Vec::new(),
            };
            ins(
                &mut p,
                id,
                ItemKind::AudioItem,
                ItemValue::AudioItem(Box::new(d)),
            );
        }
        let FileData::AudioRel(r) = reopen(&p, id) else {
            panic!("not a rel");
        };
        assert_eq!(r.datas.len(), 3);
        let zone = r
            .datas
            .iter()
            .find(|d| d.type_id == DAT151_AMBIENT_ZONE)
            .expect("zone");
        match Dat151Item::parse(&zone.data) {
            Ok(Some(Dat151Item {
                data: Dat151Data::AmbientZone(z),
                ..
            })) => assert_eq!(z.positioning_zone_centre, pos),
            _ => panic!("zone did not parse"),
        }
    }
}
