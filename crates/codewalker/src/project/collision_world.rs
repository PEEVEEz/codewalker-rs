//! World edits of collision, navmesh polys and interior (MLO) entities:
//!
//! * collision vertices, polygons and bounds (`MapSelection.SetPosition` / `SetOrientation` /
//!   `SetScale` for `CollisionVertex`, `CollisionPoly`, `CollisionBounds`): the game's ybn joins
//!   the project (`OnWorldCollision*Modified` -> `AddYbnToProject`), the edit becomes one undo
//!   step of vertex / bounds changes;
//! * navmesh polys (`NavPoly.SetPosition`): only the `Position` of the poly changes, the vertices
//!   do not move ("TODO: update vertex positions!!!" in CodeWalker), the ynv joins the project
//!   and is flagged changed, and there is no undo step (`GetUndoStep` is "todo...");
//! * interior entities (`YmapEntityDef.SetPosition` with `MloParent`): the entity of the MLO
//!   archetype in its ytyp changes (`UpdateMloArchetype`), the ytyp joins the project
//!   (`OnWorldEntityModified` -> `AddYtypToProject`), not the ymap.

use cw_core::{JenkIndex, joaat_lower};
use cw_world::collision_edit as ce;
use glam::{Quat, Vec3, Vec4};

use super::cwproj::ProjectFileKind;
use super::items::{ItemKind, ItemRef, ItemValue};
use super::model::{FileData, Project, ProjectEntry};
use super::undo::{self, Change};
use super::{ProjectWindow, Sel, overlay, wsel};

type W = wsel::ItemRef;

/// The project's ybn file with this name hash.
pub(super) fn ybn_entry(p: &Project, hash: u32) -> Option<&ProjectEntry> {
    p.files
        .iter()
        .find(|e| e.kind == ProjectFileKind::Ybn && joaat_lower(&e.stem()) == hash)
}

fn pose(t: &wsel::Transform) -> ce::Pose {
    ce::Pose {
        position: t.position,
        rotation: t.rotation,
        scale: t.scale,
    }
}

/// The changes that move the item of a collision edit; `None` when the data is not there.
pub(super) fn collision_changes(
    p: &Project,
    item: &W,
    before: &wsel::Transform,
    after: &wsel::Transform,
) -> Option<(Vec<Change>, ItemRef)> {
    match item {
        W::CollisionVertex { ybn, child, vertex } => {
            let e = ybn_entry(p, *ybn)?;
            let b = ce::bounds_ref(e.data.ybn()?, *child)?;
            let raw = ce::raw_vertex(b, after.position)?;
            let r = ItemRef {
                file: e.id,
                kind: ItemKind::BoundVertex { bounds: *child },
                index: *vertex,
            };
            let old = *b.geometry()?.vertices.get(*vertex)?;
            if old == raw {
                return None;
            }
            Some((
                vec![Change::Set {
                    item: r,
                    before: ItemValue::BoundVertex(old),
                    after: ItemValue::BoundVertex(raw),
                }],
                r,
            ))
        }
        W::CollisionPoly { ybn, child, poly } => {
            let e = ybn_entry(p, *ybn)?;
            let b = ce::bounds_ref(e.data.ybn()?, *child)?;
            let moved = ce::edit_poly(b, *poly, &pose(before), &pose(after))?;
            let g = b.geometry()?;
            let mut changes = Vec::new();
            for (vi, raw) in moved {
                let old = *g.vertices.get(vi)?;
                if old == raw {
                    continue;
                }
                changes.push(Change::Set {
                    item: ItemRef {
                        file: e.id,
                        kind: ItemKind::BoundVertex { bounds: *child },
                        index: vi,
                    },
                    before: ItemValue::BoundVertex(old),
                    after: ItemValue::BoundVertex(raw),
                });
            }
            if changes.is_empty() {
                return None;
            }
            let r = ItemRef {
                file: e.id,
                kind: ItemKind::BoundPoly { bounds: *child },
                index: *poly,
            };
            Some((changes, r))
        }
        W::CollisionBounds { ybn, child } => {
            let e = ybn_entry(p, *ybn)?;
            let b = ce::bounds_ref(e.data.ybn()?, *child)?;
            let mut nb = b.clone();
            ce::set_bounds_pose(&mut nb, &pose(after));
            if nb.transform == b.transform {
                return None;
            }
            let r = ItemRef {
                file: e.id,
                kind: ItemKind::Bounds,
                index: *child,
            };
            Some((
                vec![Change::Set {
                    item: r,
                    before: ItemValue::Bounds(Box::new(b.clone())),
                    after: ItemValue::Bounds(Box::new(nb)),
                }],
                r,
            ))
        }
        _ => None,
    }
}

impl ProjectWindow {
    /// The game's collision file joins the project (`AddYbnToProject`).
    pub(super) fn add_game_ybn(&mut self, hash: u32) {
        if self
            .project
            .as_ref()
            .is_some_and(|p| ybn_entry(p, hash).is_some())
        {
            return;
        }
        let Some(cache) = overlay::cache() else {
            return;
        };
        let cw_world::LoadState::Loaded(b) = cache.load_ybn(hash) else {
            self.status = "Could not load the collision file".into();
            return;
        };
        let name = format!("{}.ybn", JenkIndex::global().name_or_hex(hash));
        let p = self.ensure_project();
        let path = p.file.full_path(&name);
        if let Some(id) = p.add_entry(
            ProjectFileKind::Ybn,
            name.clone(),
            path,
            FileData::Ybn(Box::new((*b).clone())),
        ) {
            p.set_changed(id);
            self.current.insert(ProjectFileKind::Ybn, id);
            self.status = format!("Added {name} to the project");
        }
        self.dirty = true;
    }

    /// The game's ytyp joins the project (`AddYtypToProject`).
    pub(super) fn add_game_ytyp(&mut self, ytyp_hash: u32) {
        let Some(cache) = overlay::cache() else {
            return;
        };
        let index = cache.index();
        let Some(info) = index.ytyps.get(&ytyp_hash) else {
            return;
        };
        let stem = info
            .name
            .strip_suffix(".ytyp")
            .unwrap_or(&info.name)
            .to_string();
        let name = if stem.is_empty() {
            format!("{}.ytyp", JenkIndex::global().name_or_hex(ytyp_hash))
        } else {
            format!("{stem}.ytyp")
        };
        if self.project.as_ref().is_some_and(|p| {
            p.files
                .iter()
                .any(|e| e.kind == ProjectFileKind::Ytyp && e.name.eq_ignore_ascii_case(&name))
        }) {
            return;
        }
        let Some(entry) = cache.rpf().find_entry(&info.path) else {
            self.status = "Could not read the ytyp".into();
            return;
        };
        let y = match cw_world::index::read_ytyp(&entry) {
            Ok(y) => y,
            Err(e) => {
                self.status = format!("Could not load {name}: {e}");
                return;
            }
        };
        let p = self.ensure_project();
        let path = p.file.full_path(&name);
        if let Some(id) = p.add_entry(
            ProjectFileKind::Ytyp,
            name.clone(),
            path,
            FileData::Ytyp(Box::new(y)),
        ) {
            p.set_changed(id);
            self.current.insert(ProjectFileKind::Ytyp, id);
            self.status = format!("Added {name} to the project");
        }
        self.dirty = true;
    }

    /// A finished move / rotation / scale of a collision vertex, polygon or bounds.
    pub(super) fn apply_collision_world_edit(&mut self, ed: &wsel::TransformEdit) -> bool {
        let ybn = match &ed.item {
            W::CollisionPoly { ybn, .. }
            | W::CollisionVertex { ybn, .. }
            | W::CollisionBounds { ybn, .. } => *ybn,
            _ => return false,
        };
        self.add_game_ybn(ybn);
        let Some(p) = &mut self.project else {
            return true;
        };
        let Some((changes, r)) = collision_changes(p, &ed.item, &ed.before, &ed.after) else {
            return true;
        };
        let label = match r.kind {
            ItemKind::BoundPoly { .. } => "Move BoundPoly",
            ItemKind::BoundVertex { .. } => "Move BoundVertex",
            _ => "Move Bounds",
        };
        undo::do_changes(p, &mut self.undo, label, changes);
        self.select(Sel::Item(r));
        self.dirty = true;
        true
    }

    /// A finished move of a navmesh poly: only the poly's `Position` changes, the file joins the
    /// project and is flagged changed, there is no undo step (`NavPoly.SetPosition`).
    pub(super) fn apply_nav_poly_world_edit(&mut self, ed: &wsel::TransformEdit) -> bool {
        let W::NavPoly { cell, poly } = &ed.item else {
            return false;
        };
        self.add_game_navmesh_for_edit(*cell);
        let Some(p) = &mut self.project else {
            return true;
        };
        let Some(id) = p
            .files
            .iter()
            .find(|e| super::ynv_cell(e) == Some(*cell))
            .map(|e| e.id)
        else {
            return true;
        };
        let moved = p
            .entry_mut(id)
            .and_then(|e| e.data.ynv_mut())
            .and_then(|y| y.polys.get_mut(*poly))
            .map(|pl| pl.position = ed.after.position)
            .is_some();
        if moved {
            p.set_changed(id);
            self.dirty = true;
        }
        true
    }

    fn add_game_navmesh_for_edit(&mut self, cell: (i32, i32)) {
        self.ensure_world_item_file(&W::NavPoly { cell, poly: 0 });
    }

    /// A finished move of an entity of an MLO (`YmapEntityDef.SetPosition` with `MloParent`):
    /// the entity of the archetype in the ytyp changes, the ytyp joins the project.
    pub(super) fn apply_interior_world_edit(&mut self, ed: &wsel::TransformEdit) -> bool {
        let W::Entity {
            ymap,
            index,
            interior: Some(i),
        } = &ed.item
        else {
            return false;
        };
        let Some(cache) = overlay::cache() else {
            return true;
        };
        // the instance: in the project's ymap, else the game's
        let inst = self
            .project
            .as_ref()
            .and_then(|p| p.ymap_by_name_hash(*ymap))
            .and_then(|e| e.data.ymap())
            .and_then(|y| y.all_entities.get(*index).map(|e| e.def.clone()))
            .or_else(|| match cache.load_ymap(*ymap) {
                cw_world::LoadState::Loaded(y) => y.all_entities.get(*index).map(|e| e.def.clone()),
                _ => None,
            });
        let Some(inst) = inst else {
            return true;
        };
        let Some(arch) = cache.archetype(inst.archetype_name) else {
            return true;
        };
        let in_project = |p: &Project| find_mlo_archetype(p, inst.archetype_name);
        if self.project.as_ref().and_then(in_project).is_none() {
            self.add_game_ytyp(arch.ytyp_hash);
        }
        let Some(p) = &mut self.project else {
            return true;
        };
        let Some((file, ai)) = find_mlo_archetype(p, inst.archetype_name) else {
            self.status = "The interior is not in a project ytyp".into();
            return true;
        };
        let Some(change) = interior_change(p, file, ai, *i, &inst, &ed.after) else {
            return true;
        };
        if undo::do_changes(p, &mut self.undo, "Move MloEntity", vec![change]).is_empty() {
            return true;
        }
        self.dirty = true;
        true
    }
}

/// The local position and stored rotation of an interior entity that is at `t` in the world
/// when its MLO instance is `inst` (`YmapEntityDef.SetPosition` / `SetOrientation` with a
/// `MloParent`): `inv(mloOri) * (pos - mloPos)`, and the inverse of `inv(mloOri) * ori`.
pub(super) fn interior_local(
    inst: &cw_meta::ymap::CEntityDef,
    t: &wsel::Transform,
) -> (Vec3, Vec4) {
    let q = inst.rotation;
    let mlo_q = Quat::from_xyzw(q.x, q.y, q.z, q.w);
    let mlo_q = if mlo_q.length_squared() < 1e-12 {
        Quat::IDENTITY
    } else {
        mlo_q.normalize()
    };
    let pos = mlo_q.inverse() * (t.position - inst.position);
    let stored = (mlo_q.inverse() * t.rotation).normalize().inverse();
    (pos, Vec4::new(stored.x, stored.y, stored.z, stored.w))
}

/// The change that puts entity `index` (entities, then the entities of the sets in order) of the
/// MLO archetype `ai` of ytyp `file` at the world transform `t`.
pub(super) fn interior_change(
    p: &Project,
    file: super::model::FileId,
    ai: usize,
    index: usize,
    inst: &cw_meta::ymap::CEntityDef,
    t: &wsel::Transform,
) -> Option<Change> {
    let (local_pos, stored) = interior_local(inst, t);
    let apply = |d: &mut cw_meta::ymap::CEntityDef| {
        d.position = local_pos;
        d.rotation = stored;
        d.scale_xy = t.scale.x;
        d.scale_z = t.scale.z;
    };
    let m = p
        .entry(file)?
        .data
        .ytyp()?
        .archetypes
        .get(ai)?
        .mlo
        .as_ref()?;
    if index < m.entities.len() {
        let item = ItemRef {
            file,
            kind: ItemKind::MloEntity { archetype: ai },
            index,
        };
        let mut d = m.entities[index].clone();
        let before = ItemValue::MloEntity(Box::new(d.clone()));
        apply(&mut d);
        return Some(Change::Set {
            item,
            before,
            after: ItemValue::MloEntity(Box::new(d)),
        });
    }
    let mut rest = index - m.entities.len();
    for (si, s) in m.entity_sets.iter().enumerate() {
        if rest < s.entities.len() {
            let item = ItemRef {
                file,
                kind: ItemKind::MloEntitySet { archetype: ai },
                index: si,
            };
            let mut set = s.clone();
            let before = ItemValue::MloEntitySet(Box::new(set.clone()));
            apply(&mut set.entities[rest]);
            return Some(Change::Set {
                item,
                before,
                after: ItemValue::MloEntitySet(Box::new(set)),
            });
        }
        rest -= s.entities.len();
    }
    None
}

/// The project ytyp and archetype index that define the MLO archetype `name`.
pub(super) fn find_mlo_archetype(p: &Project, name: u32) -> Option<(super::model::FileId, usize)> {
    p.files.iter().find_map(|e| {
        let y = e.data.ytyp()?;
        let i = y
            .archetypes
            .iter()
            .position(|a| a.base.name == name && a.mlo.is_some())?;
        Some((e.id, i))
    })
}

/// World position of a collision item as the world view shows it (tests, status line).
#[allow(dead_code)]
pub(super) fn vertex_world_position(p: &Project, ybn: u32, child: usize, v: usize) -> Option<Vec3> {
    let e = ybn_entry(p, ybn)?;
    ce::vertex_world(ce::bounds_ref(e.data.ybn()?, child)?, v)
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::super::items::get_item;
    use super::*;
    use crate::project::model::Project;
    use cw_resource::bounds::{
        BoundComposite, BoundGeometry, BoundPolygon, BoundPolygonTriangle, Bounds, BoundsData,
        BoundsType,
    };

    fn ybn() -> Bounds {
        let g = BoundGeometry {
            vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::new(5.0, 5.0, 5.0)],
            polygons: vec![BoundPolygon::Triangle(BoundPolygonTriangle {
                tri_area: 0.5,
                tri_index: [0, 1, 2],
                edge_index: [0xFFFF; 3],
            })],
            polygon_material_indices: vec![0],
            materials: vec![Default::default()],
            ..Default::default()
        };
        let child = cw_resource::bounds_write::new_bounds(
            BoundsType::Geometry,
            BoundsData::Geometry(Box::new(g)),
        );
        let mut c = BoundComposite::default();
        c.children.push(Some(child));
        cw_resource::bounds_write::new_bounds(
            BoundsType::Composite,
            BoundsData::Composite(Box::new(c)),
        )
    }

    fn project() -> (Project, u32) {
        let mut p = Project::new();
        let id = p
            .add_entry(
                ProjectFileKind::Ybn,
                "test_coll.ybn".into(),
                "test_coll.ybn".into(),
                FileData::Ybn(Box::new(ybn())),
            )
            .expect("add");
        let _ = id;
        (p, joaat_lower("test_coll"))
    }

    fn tr(position: Vec3) -> wsel::Transform {
        wsel::Transform {
            position,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }

    #[test]
    fn a_vertex_move_is_one_set_of_the_raw_vertex() {
        let (mut p, hash) = project();
        let item = W::CollisionVertex {
            ybn: hash,
            child: 1,
            vertex: 1,
        };
        let (changes, r) =
            collision_changes(&p, &item, &tr(Vec3::X), &tr(Vec3::new(3.0, 0.0, 1.0))).unwrap();
        assert_eq!(changes.len(), 1);
        assert!(matches!(r.kind, ItemKind::BoundVertex { bounds: 1 }));
        let mut u = undo::UndoStack::default();
        undo::do_changes(&mut p, &mut u, "Move", changes);
        let ItemValue::BoundVertex(v) = get_item(&p, r).unwrap() else {
            panic!()
        };
        assert_eq!(v, Vec3::new(3.0, 0.0, 1.0));
        assert!(p.any_changes());
        u.undo(&mut p);
        let ItemValue::BoundVertex(v) = get_item(&p, r).unwrap() else {
            panic!()
        };
        assert_eq!(v, Vec3::X);
    }

    #[test]
    fn a_poly_move_moves_its_three_vertices_in_one_undo_step() {
        let (mut p, hash) = project();
        let item = W::CollisionPoly {
            ybn: hash,
            child: 1,
            poly: 0,
        };
        let c0 = (Vec3::ZERO + Vec3::X + Vec3::Y) / 3.0;
        let (changes, _) =
            collision_changes(&p, &item, &tr(c0), &tr(c0 + Vec3::new(0.0, 0.0, 2.0))).unwrap();
        assert_eq!(changes.len(), 3);
        let mut u = undo::UndoStack::default();
        undo::do_changes(&mut p, &mut u, "Move", changes);
        assert_eq!(u.steps().len(), 1);
        let v = vertex_world_position(&p, hash, 1, 0).unwrap();
        assert!((v - Vec3::new(0.0, 0.0, 2.0)).length() < 1e-5);
        // the fourth vertex is not part of the triangle
        let v3 = vertex_world_position(&p, hash, 1, 3).unwrap();
        assert_eq!(v3, Vec3::new(5.0, 5.0, 5.0));
        u.undo(&mut p);
        assert_eq!(vertex_world_position(&p, hash, 1, 0).unwrap(), Vec3::ZERO);
    }

    #[test]
    fn a_bounds_move_sets_its_transform() {
        let (mut p, hash) = project();
        let item = W::CollisionBounds {
            ybn: hash,
            child: 1,
        };
        let (changes, r) =
            collision_changes(&p, &item, &tr(Vec3::ZERO), &tr(Vec3::splat(7.0))).unwrap();
        let mut u = undo::UndoStack::default();
        undo::do_changes(&mut p, &mut u, "Move", changes);
        let ItemValue::Bounds(b) = get_item(&p, r).unwrap() else {
            panic!()
        };
        assert_eq!(b.transform.w_axis.truncate(), Vec3::splat(7.0));
        assert!((b.transform * b.transform_inv).abs_diff_eq(glam::Mat4::IDENTITY, 1e-5));
        // the geometry still follows the transform
        assert_eq!(
            vertex_world_position(&p, hash, 1, 1).unwrap(),
            Vec3::new(8.0, 7.0, 7.0)
        );
    }

    #[test]
    fn an_interior_entity_keeps_its_world_place_through_the_local_values() {
        let mut inst = cw_meta::ymap::CEntityDef::default();
        inst.position = Vec3::new(100.0, 200.0, 30.0);
        let q = Quat::from_rotation_z(0.7);
        inst.rotation = Vec4::new(q.x, q.y, q.z, q.w);
        let t = wsel::Transform {
            position: Vec3::new(103.0, 205.0, 31.0),
            rotation: Quat::from_rotation_z(1.1) * Quat::from_rotation_x(0.2),
            scale: Vec3::ONE,
        };
        let (pos, rot) = interior_local(&inst, &t);
        let mut d = cw_meta::ymap::CEntityDef::default();
        d.position = pos;
        d.rotation = rot;
        // what `World::emit_interior` makes of it
        let world_pos = inst.position + q * d.position;
        let world_rot = q * d.orientation();
        assert!((world_pos - t.position).length() < 1e-3);
        assert!(world_rot.angle_between(t.rotation) < 1e-3);
    }

    fn mlo_ytyp() -> cw_meta::ytyp::YtypFile {
        use cw_meta::ytyp::{Archetype, ArchetypeKind, MloData, MloEntitySet};
        let ent = |x: f32| {
            let mut d = cw_meta::ymap::CEntityDef::default();
            d.position = Vec3::new(x, 0.0, 0.0);
            d
        };
        let mlo = MloData {
            entities: vec![ent(1.0), ent(2.0)],
            entity_sets: vec![
                MloEntitySet {
                    entities: vec![ent(3.0)],
                    ..Default::default()
                },
                MloEntitySet {
                    entities: vec![ent(4.0), ent(5.0)],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut base = cw_meta::ytyp::CBaseArchetypeDef::default();
        base.name = 1234;
        cw_meta::ytyp::YtypFile {
            archetypes: vec![Archetype {
                kind: ArchetypeKind::Mlo,
                base,
                time_flags: 0,
                mlo: Some(mlo),
                extensions: Vec::new(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn interior_edits_change_the_entity_of_the_ytyp_with_undo() {
        let mut p = Project::new();
        p.add_entry(
            ProjectFileKind::Ytyp,
            "interiors.ytyp".into(),
            "interiors.ytyp".into(),
            FileData::Ytyp(Box::new(mlo_ytyp())),
        )
        .unwrap();
        let (file, ai) = find_mlo_archetype(&p, 1234).expect("found");
        assert_eq!(ai, 0);
        assert!(find_mlo_archetype(&p, 99).is_none());
        let inst = cw_meta::ymap::CEntityDef::default();
        let t = wsel::Transform {
            position: Vec3::new(10.0, 0.0, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::splat(2.0),
        };
        let mut u = undo::UndoStack::default();
        // 0..2 are plain entities, then the entities of the sets in order
        for index in 0..5usize {
            let c = interior_change(&p, file, ai, index, &inst, &t).expect("change");
            undo::do_changes(&mut p, &mut u, "Move MloEntity", vec![c]);
            let m = p.entry(file).unwrap().data.ytyp().unwrap().archetypes[0]
                .mlo
                .clone()
                .unwrap();
            let flat: Vec<_> = m
                .entities
                .iter()
                .chain(m.entity_sets.iter().flat_map(|s| s.entities.iter()))
                .collect();
            let moved: Vec<usize> = (0..flat.len())
                .filter(|&k| flat[k].position.x == 10.0)
                .collect();
            assert_eq!(moved, vec![index], "only entity {index} moved");
            assert_eq!(flat[index].scale_xy, 2.0);
            u.undo(&mut p);
            let m = p.entry(file).unwrap().data.ytyp().unwrap().archetypes[0]
                .mlo
                .clone()
                .unwrap();
            assert_eq!(m.entities[0].position.x, 1.0);
        }
        assert!(interior_change(&p, file, ai, 9, &inst, &t).is_none());
        assert!(p.any_changes());
    }

    #[test]
    fn a_portal_move_moves_both_ends_and_sets_the_angle() {
        use cw_formats::ynv::YnvPortal;
        let mut v = ItemValue::YnvPortal(YnvPortal {
            position_from: Vec3::new(1.0, 1.0, 1.0),
            position_to: Vec3::new(3.0, 1.0, 1.0),
            ..Default::default()
        });
        super::super::apply_transform(
            &mut v,
            &wsel::Transform {
                position: Vec3::new(2.0, 2.0, 2.0),
                rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                scale: Vec3::ONE,
            },
        );
        let ItemValue::YnvPortal(p) = v else { panic!() };
        assert_eq!(p.position_from, Vec3::new(2.0, 2.0, 2.0));
        assert_eq!(p.position_to, Vec3::new(4.0, 2.0, 2.0));
        // a quarter turn is 255 / 4 = 63.75 of 255
        assert_eq!(p.raw.angle, 64);
        // a negative yaw wraps like the byte cast of CodeWalker
        let mut v = ItemValue::YnvPortal(p);
        super::super::apply_transform(
            &mut v,
            &wsel::Transform {
                position: p.position_from,
                rotation: Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2),
                scale: Vec3::ONE,
            },
        );
        let ItemValue::YnvPortal(p) = v else { panic!() };
        assert_eq!(p.raw.angle, 192);
    }

    #[test]
    fn a_navpoly_move_changes_only_the_position_and_has_no_undo_step() {
        let mut f = cw_formats::YnvFile::default();
        f.polys.push(cw_formats::ynv::YnvPoly {
            vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            position: Vec3::new(0.33, 0.33, 0.0),
            ..Default::default()
        });
        crate::world::project_items::set_game_ynvs(&[((9, 9), std::sync::Arc::new(f))]);
        let mut w = ProjectWindow::default();
        w.project = Some(Project::new());
        let ed = wsel::TransformEdit {
            item: W::NavPoly {
                cell: (9, 9),
                poly: 0,
            },
            ymap: None,
            before: tr(Vec3::ZERO),
            after: tr(Vec3::new(5.0, 5.0, 0.0)),
            finished: true,
            step: None,
            history: wsel::EditHistory::New,
        };
        assert!(w.apply_nav_poly_world_edit(&ed));
        let p = w.project.as_ref().unwrap();
        let e = p.files.iter().find(|e| e.data.ynv().is_some()).unwrap();
        assert_eq!(e.name, "navmesh[9][9].ynv");
        let poly = &e.data.ynv().unwrap().polys[0];
        assert_eq!(poly.position, Vec3::new(5.0, 5.0, 0.0));
        // the vertices stay where they are
        assert_eq!(poly.vertices, vec![Vec3::ZERO, Vec3::X, Vec3::Y]);
        assert!(p.any_changes());
        assert!(!w.undo.can_undo());
    }

    #[test]
    fn the_mapping_to_project_items_and_back() {
        let (p, hash) = project();
        let w = W::CollisionPoly {
            ybn: hash,
            child: 1,
            poly: 0,
        };
        let r = super::super::world_to_project(&p, &w).unwrap();
        assert_eq!(super::super::project_to_world(&p, r), Some(w));
        let w = W::CollisionBounds {
            ybn: hash,
            child: 1,
        };
        let r = super::super::world_to_project(&p, &w).unwrap();
        assert_eq!(super::super::project_to_world(&p, r), Some(w));
        let w = W::CollisionVertex {
            ybn: hash,
            child: 1,
            vertex: 2,
        };
        let r = super::super::world_to_project(&p, &w).unwrap();
        assert_eq!(super::super::project_to_world(&p, r), Some(w));
    }

    /// Real data: pick, move and undo a collision polygon of a game ybn, and edit an interior
    /// entity of a game MLO through its ytyp, which the cache then serves. Needs `GTA_FOLDER`.
    #[test]
    #[ignore = "needs GTA_FOLDER"]
    fn real_game_collision_and_interior_edits() {
        let Ok(folder) = std::env::var("GTA_FOLDER") else {
            eprintln!("GTA_FOLDER not set");
            return;
        };
        cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf = std::sync::Arc::new(
            cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf"),
        );
        let cache = std::sync::Arc::new(cw_world::GameFileCache::new(
            rpf,
            cw_world::CacheOptions::default(),
        ));
        cache.init(|_| {});
        // makes the cache known to the project, like the world's hook does
        overlay::apply(&cache, Vec3::ZERO, Vec3::Y, 1.0, Vec::new());

        // ---- collision
        let index = cache.index();
        let mut found = None;
        for (&hash, _) in index.ybn.iter().take(200) {
            let mut state = cache.request_ybn(hash);
            for _ in 0..400 {
                if !state.is_pending() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
                cache.begin_frame();
                state = cache.request_ybn(hash);
            }
            if let cw_world::LoadState::Loaded(b) = state {
                let mut tris = Vec::new();
                let mut ids = Vec::new();
                cw_world::collision::collect_collision_tris_ids(
                    &b,
                    glam::Mat4::IDENTITY,
                    &mut tris,
                    &mut ids,
                );
                if tris.iter().any(|t| t.poly != u32::MAX) {
                    assert_eq!(tris.len(), ids.len());
                    found = Some((hash, b, tris, ids));
                    break;
                }
            }
        }
        let (hash, bounds, tris, ids) = found.expect("a ybn with triangles");
        let k = tris.iter().position(|t| t.poly != u32::MAX).unwrap();
        let child = ids[k] as usize;
        let poly = tris[k].poly as usize;
        let b = ce::bounds_ref(&bounds, child).expect("bounds");
        let v = ce::poly_world(b, poly).expect("poly");
        // the mesh triangle is the polygon the bounds reports
        for (a, c) in tris[k].v.iter().zip(&v) {
            assert!(a.distance(*c) < 1e-3, "{a} vs {c}");
        }
        let mut w = ProjectWindow::default();
        let item = W::CollisionPoly {
            ybn: hash,
            child,
            poly,
        };
        let before = ce::poly_pose(v);
        let mut after = before;
        after.position += Vec3::new(0.0, 0.0, 1.5);
        let ed = wsel::TransformEdit {
            item: item.clone(),
            ymap: None,
            before: wsel::Transform {
                position: before.position,
                rotation: before.rotation,
                scale: before.scale,
            },
            after: wsel::Transform {
                position: after.position,
                rotation: after.rotation,
                scale: after.scale,
            },
            finished: true,
            step: None,
            history: wsel::EditHistory::New,
        };
        // no project yet: the game's ybn joins a new one
        assert!(w.apply_collision_world_edit(&ed));
        let p = w.project.as_ref().expect("project made");
        let e = ybn_entry(p, hash).expect("ybn joined");
        assert!(p.any_changes());
        let moved =
            ce::poly_world(ce::bounds_ref(e.data.ybn().unwrap(), child).unwrap(), poly).unwrap();
        for (a, c) in v.iter().zip(&moved) {
            assert!(
                (*a + Vec3::new(0.0, 0.0, 1.5)).distance(*c) < 1e-2,
                "{a} -> {c}"
            );
        }
        // the world's collision mesh of the project's ybn has the moved triangle
        let mesh = cw_world::collision::CollisionMesh::from_bounds(hash, e.data.ybn().unwrap());
        assert!(mesh.tris.iter().any(|t| t.v[0].distance(moved[0]) < 1e-2));
        w.undo_redo(false);
        let p = w.project.as_ref().unwrap();
        let e = ybn_entry(p, hash).unwrap();
        let back =
            ce::poly_world(ce::bounds_ref(e.data.ybn().unwrap(), child).unwrap(), poly).unwrap();
        for (a, c) in v.iter().zip(&back) {
            assert!(a.distance(*c) < 1e-3);
        }
        // a clone of the polygon
        let done = w.clone_world_items(&[item]).expect("clone");
        assert_eq!(done.refs.len(), 1);

        // ---- interior
        let arch = index
            .archetypes
            .values()
            .find(|a| {
                a.is_mlo()
                    && a.mlo().is_some_and(|m| !m.entities.is_empty())
                    && index.ytyps.contains_key(&a.ytyp_hash)
            })
            .expect("an MLO archetype")
            .clone();
        let mut w = ProjectWindow::default();
        w.add_game_ytyp(arch.ytyp_hash);
        let p = w
            .project
            .as_ref()
            .unwrap_or_else(|| panic!("project made: {}", w.status));
        let (file, ai) = find_mlo_archetype(p, arch.def.base.name).expect("archetype in project");
        let mut inst = cw_meta::ymap::CEntityDef::default();
        inst.position = Vec3::new(1000.0, 2000.0, 30.0);
        let q = Quat::from_rotation_z(0.4);
        inst.rotation = Vec4::new(q.x, q.y, q.z, q.w);
        let world_pos =
            inst.position + q * arch.mlo().unwrap().entities[0].position + Vec3::X * 2.0;
        let t = wsel::Transform {
            position: world_pos,
            rotation: q * arch.mlo().unwrap().entities[0].orientation(),
            scale: Vec3::ONE,
        };
        let c = interior_change(p, file, ai, 0, &inst, &t).expect("change");
        let p = w.project.as_mut().unwrap();
        undo::do_changes(p, &mut w.undo, "Move MloEntity", vec![c]);
        // the project's archetypes replace the game's in the cache
        let list = crate::project::tools::project_archetypes(w.project.as_ref().unwrap());
        assert!(cache.set_project_archetypes(list));
        let served = cache.archetype(arch.hash).expect("archetype");
        let moved = served.mlo().unwrap().entities[0].position;
        let orig = arch.mlo().unwrap().entities[0].position;
        assert!(
            (moved - (orig + q.inverse() * Vec3::X * 2.0)).length() < 1e-2,
            "{moved} vs {orig}"
        );
        assert!(cache.set_project_archetypes(Vec::new()));
        assert_eq!(
            cache.archetype(arch.hash).unwrap().mlo().unwrap().entities[0].position,
            orig
        );
        eprintln!(
            "ybn {hash:#x} child {child} poly {poly}, mlo {:#x}",
            arch.hash
        );
    }
}
