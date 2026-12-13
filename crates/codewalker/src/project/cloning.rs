//! Cloning items from the world view (`WorldForm.CloneItem`: Shift + drag with the transform widget
//! calls `ProjectForm.NewObject(selection, copyPosition: true)`).
//!
//! CodeWalker creates a copy of every selected item in the file of the original (`NewEntity`,
//! `NewCarGen`, `NewLodLight`, `NewBoxOccluder`, `NewPathNode`, `NewScenarioNode`,
//! `NewAudioAmbientZone`, ...), at the position of the original, selects the copies and the drag
//! goes on with them. Here the world view asks for the copies ([`wsel::SelectionState`]), this
//! module creates them through the project (game ymaps and scenario / audio files join the project
//! first, like for a move) as one undo step, and the world view selects them.
//!
//! The world view's own undo steps of a clone ("Clone", then the drag as "Position") undo and redo
//! the copies through [`CloneOp`]; the project records those as steps of its own, so its history
//! stays valid.
//!
//! Not cloned: see the notes in `docs/PARITY.md` (collision, navmesh, grass batches, time cycle
//! modifiers, interior entities and ytyp items are not cloned by CodeWalker, or not selectable
//! as such here).

use cw_formats::ynd::NodeLink;
use cw_world::collision_edit as ce;

use super::items::{self, ItemKind, ItemRef, ItemValue, get_item, insert_item};
use super::model::{FileData, FileId, Project};
use super::undo::{self, Change, UndoStep};
use super::{ProjectWindow, Sel, kind_label, project_to_world, world_to_project, wsel};
use crate::world::selection::{CLONE_STEP_BIT, CloneOp};

type W = wsel::ItemRef;

/// What a finished clone knows about itself (for the undo and redo of the world view).
#[derive(Clone, Debug)]
pub struct CloneRecord {
    /// Label of the project step.
    label: String,
    /// The changes that made the copies.
    changes: Vec<Change>,
}

/// The result of a clone.
pub struct CloneDone {
    /// Id of the record.
    pub id: u64,
    /// Label for the undo lists.
    pub label: String,
    /// The copies, as the world view refers to them.
    pub refs: Vec<W>,
}

/// A whole-file change: run `op` on the data of `file`; it returns the index of the new item.
fn file_change(
    p: &mut Project,
    file: FileId,
    op: impl FnOnce(&mut FileData) -> Option<usize>,
) -> Option<(Change, usize)> {
    let e = p.entry_mut(file)?;
    let before = e.data.clone();
    let Some(i) = op(&mut e.data) else {
        e.data = before;
        return None;
    };
    e.has_changed = true;
    let after = e.data.clone();
    Some((
        Change::File {
            file,
            before: Box::new(before),
            after: Box::new(after),
        },
        i,
    ))
}

/// A copy of a path node linked with the original (`NewPathNode(copy)`): same flags, a link in
/// both directions with the flags of the original's first link.
fn clone_path_node(d: &mut FileData, source: usize) -> Option<usize> {
    let y = d.ynd_mut()?;
    let src = y.nodes.get(source)?.clone();
    let mut n = items::new_ynd_node(y, src.position);
    n.raw.flags0 = src.raw.flags0;
    n.raw.flags1 = src.raw.flags1;
    n.raw.flags2 = src.raw.flags2;
    n.raw.flags3 = src.raw.flags3;
    n.raw.flags4 = src.raw.flags4;
    n.link_count_unk = src.link_count_unk;
    let new_index = y.nodes.len();
    let (sa, sid) = (src.raw.area_id, src.raw.node_id);
    let mut forward = NodeLink {
        area_id: sa,
        node_id: sid,
        ..Default::default()
    };
    let mut back = NodeLink {
        area_id: n.raw.area_id,
        node_id: new_index as u16,
        ..Default::default()
    };
    if let Some(c) = src.links.first() {
        forward.flags0 = c.flags0;
        forward.flags1 = c.flags1;
        forward.flags2 = c.flags2;
        // the link of the other node that points back at the original
        let reverse = y
            .nodes
            .iter()
            .find(|o| o.raw.area_id == c.area_id && o.raw.node_id == c.node_id)
            .and_then(|o| {
                o.links
                    .iter()
                    .find(|l| l.area_id == sa && l.node_id == sid)
                    .copied()
            });
        if let Some(r) = reverse {
            back.flags0 = r.flags0;
            back.flags1 = r.flags1;
            back.flags2 = r.flags2;
        }
    }
    n.links = vec![forward];
    y.nodes.push(n);
    y.nodes[source].links.push(back);
    items::renumber_ynd_nodes(y);
    // `AddLink` sets the length of the new links (`YndLink.UpdateLength`: the distance between
    // the two nodes, 0 for a copy at the position of the original)
    items::update_ynd_link_lengths(y, new_index);
    Some(new_index)
}

/// `ScenarioRegion.AddNode(copy)` for a chaining node: a node of the same type with an edge from
/// the original (same flags as the original's first edge).
fn clone_chain_node(d: &mut FileData, source: usize) -> Option<usize> {
    let s = d.scenario_mut()?;
    let n = s.nodes.get(source)?.clone();
    s.nodes.push(n);
    let ni = s.nodes.len() - 1;
    let ex = s
        .edges
        .iter()
        .find(|e| e.from as usize == source || e.to as usize == source)
        .copied()
        .unwrap_or_default();
    s.edges.push(cw_world::scenarios::YmtChainEdge {
        from: source as u32,
        to: ni as u32,
        ..ex
    });
    let ei = (s.edges.len() - 1) as u32;
    if let Some(c) = s.chains.iter_mut().find(|c| {
        c.edge_ids.iter().any(|&id| {
            s.edges
                .get(id as usize)
                .is_some_and(|e| e.to as usize == source || e.from as usize == source)
        })
    }) {
        c.edge_ids.push(ei);
    }
    items::update_scenario_node_flags(s);
    Some(ni)
}

/// A copy of an audio item with a free name (`NewAudioAmbientZone` etc. always name them `<type>1`).
fn audio_copy(p: &Project, file: FileId, source: usize) -> Option<cw_formats::rel::RelData> {
    use cw_formats::rel_dat151::{DAT151_AMBIENT_RULE, DAT151_AMBIENT_ZONE, DAT151_STATIC_EMITTER};
    let rel = p.entry(file)?.data.rel()?;
    let src = rel.datas.get(source)?;
    let base = match src.type_id {
        DAT151_AMBIENT_ZONE => "ambientzone",
        DAT151_AMBIENT_RULE => "ambientrule",
        DAT151_STATIC_EMITTER => "staticemitter",
        _ => "item",
    };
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
    let mut d = src.clone();
    d.name = Some(name);
    d.name_hash = hash;
    d.data_offset = cw_formats::rel_write::NEW_ITEM_OFFSET;
    Some(d)
}

impl ProjectWindow {
    /// Handle what the world view asked for since the last frame: the undo / redo of clones, a
    /// refused clone, and new clones. Returns true when copies were made and queued for selection.
    pub(super) fn handle_world_clones(&mut self, st: &mut wsel::SelectionState) -> bool {
        let mut cloned = false;
        for op in st.take_clone_ops() {
            self.apply_clone_op(op);
        }
        if let Some(m) = st.take_clone_message() {
            self.status = m;
        }
        while let Some(items) = st.take_clone_request() {
            match self.clone_world_items(&items) {
                Ok(done) => {
                    cloned = true;
                    self.status = done.label.clone();
                    self.last_world_sel = done.refs.first().cloned();
                    st.clone_created(done.id, &done.label, done.refs);
                }
                Err(m) => {
                    self.status = m.clone();
                    st.clone_failed(&m);
                }
            }
        }
        cloned
    }

    /// Undo or redo the copies of the clone `id` as a step of the project.
    fn apply_clone_op(&mut self, op: CloneOp) {
        let (id, redo) = match op {
            CloneOp::Undo(id) => (id, false),
            CloneOp::Redo(id) => (id, true),
        };
        // the project's history has the step of the clone on top: pop (or replay) it
        if self.replay_world_step(id | CLONE_STEP_BIT, redo) {
            self.last_proj_sel = self.sel;
            self.dirty = true;
            return;
        }
        let Some(rec) = self.clones.get(&id) else {
            return;
        };
        let changes: Vec<Change> = if redo {
            rec.changes.clone()
        } else {
            rec.changes.iter().rev().map(Change::inverse).collect()
        };
        let label = format!("{} {}", if redo { "Redo" } else { "Undo" }, rec.label);
        let Some(p) = &mut self.project else {
            return;
        };
        let files = undo::do_changes(p, &mut self.undo, &label, changes);
        if let Some(f) = files.first() {
            self.select(Sel::File(*f));
        }
        self.last_proj_sel = self.sel;
        self.structure_changed = true;
        self.dirty = true;
        self.status = label;
    }

    /// Copy the world items into the project (`ProjectForm.NewObject(sel, copyPosition: true)`).
    pub(super) fn clone_world_items(&mut self, items: &[W]) -> Result<CloneDone, String> {
        // CodeWalker needs the project window only: `NewObject` makes the project when there is
        // none (`OnWorld*Modified` -> `NewProject()`)
        self.ensure_project();
        let mut changes: Vec<Change> = Vec::new();
        let mut refs: Vec<W> = Vec::new();
        let mut select: Option<ItemRef> = None;
        let mut label_kind = String::new();
        for w in items {
            // the game files of the item join the project first (like for a move)
            if let Some(h) = w.ymap()
                && h != 0
                && self.ymap_missing(h)
            {
                self.add_game_ymap(h);
            }
            if let W::LodLight { ymap, .. } = w {
                self.ensure_lod_light_files(*ymap);
            }
            self.ensure_world_item_file(w);
            let Some(p) = &mut self.project else {
                return Err("Clone: there is no project".into());
            };
            let (mut c, new_ref, new_item) =
                clone_one(p, w).ok_or_else(|| format!("Clone: cannot copy {}", describe(w)))?;
            if label_kind.is_empty() {
                label_kind = new_item.map_or_else(|| describe(w), |r| kind_label(r.kind).into());
            }
            changes.append(&mut c);
            refs.push(new_ref);
            select = select.or(new_item);
        }
        if changes.is_empty() {
            return Err("Clone: nothing to copy".into());
        }
        let label = if items.len() > 1 {
            format!("Clone {} items", items.len())
        } else {
            format!("Clone {label_kind}")
        };
        let id = self.next_clone;
        self.next_clone += 1;
        // the world view's "Clone" step has the same tag: undo and redo in either history pop
        // the step of the other
        self.undo.push(UndoStep {
            label: label.clone(),
            changes: changes.clone(),
            merge_key: None,
            time: 0.0,
            world: Some(id | CLONE_STEP_BIT),
        });
        self.clones.insert(
            id,
            CloneRecord {
                label: label.clone(),
                changes,
            },
        );
        // the copies are the project selection; the world view selects them itself
        match select {
            Some(r) => self.select(Sel::Item(r)),
            None => {
                if let Some(f) = self.current.values().next().copied() {
                    self.select(Sel::File(f));
                }
            }
        }
        self.last_proj_sel = self.sel;
        self.structure_changed = true;
        self.dirty = true;
        Ok(CloneDone { id, label, refs })
    }
}

fn describe(w: &W) -> String {
    match w {
        W::Entity { .. } | W::MloInstance { .. } => "Entity",
        W::CarGen { .. } => "CarGen",
        W::BoxOccluder { .. } => "BoxOccluder",
        W::LodLight { .. } => "LodLight",
        W::PathNode { .. } => "PathNode",
        W::TrainNode { .. } => "TrainNode",
        W::ScenarioPoint { .. } | W::ScenarioEntityPoint { .. } => "ScenarioPoint",
        W::ScenarioNode { .. } => "ScenarioNode",
        W::Audio { .. } => "AudioItem",
        W::CollisionPoly { .. } => "BoundPoly",
        W::CollisionBounds { .. } => "Bounds",
        _ => "item",
    }
    .to_string()
}

/// Copy one item. Returns the changes, the world reference of the copy and its project item (when
/// it is one).
fn clone_one(p: &mut Project, w: &W) -> Option<(Vec<Change>, W, Option<ItemRef>)> {
    match w {
        W::LodLight { ymap, index } => clone_lod_light(p, *ymap, *index),
        W::PathNode { .. } => {
            let r = world_to_project(p, w)?;
            let (c, i) = file_change(p, r.file, |d| clone_path_node(d, r.index))?;
            let nr = ItemRef { index: i, ..r };
            Some((vec![c], project_to_world(p, nr)?, Some(nr)))
        }
        W::ScenarioNode { .. } => {
            let r = world_to_project(p, w)?;
            let (c, i) = file_change(p, r.file, |d| clone_chain_node(d, r.index))?;
            let nr = ItemRef { index: i, ..r };
            Some((vec![c], project_to_world(p, nr)?, Some(nr)))
        }
        W::ScenarioPoint { region, point } => clone_scenario_point(p, w, *region, *point),
        W::ScenarioEntityPoint {
            region,
            entity,
            point,
        } => {
            let file = scenario_file(p, *region)?;
            let (c, i) = file_change(p, file, |d| {
                let e = d.scenario_mut()?.entity_overrides.get_mut(*entity)?;
                let pt = e.points.get(*point)?.clone();
                e.points.push(pt);
                Some(e.points.len() - 1)
            })?;
            Some((
                vec![c],
                W::ScenarioEntityPoint {
                    region: *region,
                    entity: *entity,
                    point: i,
                },
                None,
            ))
        }
        // `NewCollisionPoly(type, copy)`: a new polygon with three new vertices in the geometry
        // of the original
        W::CollisionPoly { ybn, child, poly } => {
            let file = super::collision_world::ybn_entry(p, *ybn)?.id;
            let (c, i) = file_change(p, file, |d| {
                let b = ce::bounds_mut(d.ybn_mut()?, *child)?;
                ce::clone_triangle(ce::geometry_mut(b)?, *poly)
            })?;
            let nr = ItemRef {
                file,
                kind: ItemKind::BoundPoly { bounds: *child },
                index: i,
            };
            Some((
                vec![c],
                W::CollisionPoly {
                    ybn: *ybn,
                    child: *child,
                    poly: i,
                },
                Some(nr),
            ))
        }
        // `NewCollisionBounds(type, copy)`: an empty bounds of the same type with the header
        // fields of the original, added to the composite (a position at the origin)
        W::CollisionBounds { ybn, child } if *child > 0 => {
            let file = super::collision_world::ybn_entry(p, *ybn)?.id;
            let src = ce::bounds_ref(p.entry(file)?.data.ybn()?, *child)?;
            let v = ItemValue::Bounds(Box::new(ce::blank_like(src)));
            insert_copy(
                p,
                ItemRef {
                    file,
                    kind: ItemKind::Bounds,
                    index: usize::MAX,
                },
                v,
                w,
            )
        }
        W::Audio { .. } => {
            let r = world_to_project(p, w)?;
            let v = ItemValue::AudioItem(Box::new(audio_copy(p, r.file, r.index)?));
            insert_copy(
                p,
                ItemRef {
                    index: usize::MAX,
                    ..r
                },
                v,
                w,
            )
        }
        // `TrainTrack.AddNode(afternode)`: the copy goes right after the original, same type and
        // position
        W::TrainNode { .. } => {
            let r = world_to_project(p, w)?;
            let v = get_item(p, r)?;
            insert_copy(
                p,
                ItemRef {
                    index: r.index + 1,
                    ..r
                },
                v,
                w,
            )
        }
        W::Entity { .. } | W::MloInstance { .. } | W::CarGen { .. } | W::BoxOccluder { .. } => {
            let r = world_to_project(p, w)?;
            let v = get_item(p, r)?;
            insert_copy(
                p,
                ItemRef {
                    index: usize::MAX,
                    ..r
                },
                v,
                w,
            )
        }
        _ => None,
    }
}

/// Insert `v` as a new item of the kind and file of `at`.
fn insert_copy(
    p: &mut Project,
    at: ItemRef,
    v: ItemValue,
    source: &W,
) -> Option<(Vec<Change>, W, Option<ItemRef>)> {
    let i = insert_item(p, at, &v)?;
    let nr = ItemRef { index: i, ..at };
    let mut wr = project_to_world(p, nr)?;
    // an interior instance stays one
    if let (W::MloInstance { .. }, W::Entity { ymap, index, .. }) = (source, &wr) {
        wr = W::MloInstance {
            ymap: *ymap,
            index: *index,
        };
    }
    Some((vec![Change::Insert { item: nr, value: v }], wr, Some(nr)))
}

fn scenario_file(p: &Project, region: u32) -> Option<FileId> {
    p.files.iter().find_map(|e| {
        (e.kind == super::cwproj::ProjectFileKind::Scenario
            && crate::world::project_items::region_hash_for_stem(&e.stem()) == region)
            .then_some(e.id)
    })
}

/// A plain point becomes a new plain point; a cluster point a new point of the same cluster.
fn clone_scenario_point(
    p: &mut Project,
    w: &W,
    region: u32,
    point: usize,
) -> Option<(Vec<Change>, W, Option<ItemRef>)> {
    let file = scenario_file(p, region)?;
    let y = p.entry(file)?.data.scenario()?;
    if let Some((ci, pi)) = y.cluster_point_index(point) {
        let plain = y.points.len();
        let before: usize = y.clusters.iter().take(ci).map(|c| c.points.len()).sum();
        let (c, i) = file_change(p, file, |d| {
            let cl = d.scenario_mut()?.clusters.get_mut(ci)?;
            let pt = cl.points.get(pi)?.clone();
            cl.points.push(pt);
            Some(cl.points.len() - 1)
        })?;
        // world index: plain points, then the points of the clusters in order
        return Some((
            vec![c],
            W::ScenarioPoint {
                region,
                point: plain + before + i,
            },
            None,
        ));
    }
    let r = world_to_project(p, w)?;
    let v = get_item(p, r)?;
    insert_copy(
        p,
        ItemRef {
            index: usize::MAX,
            ..r
        },
        v,
        w,
    )
}

/// `NewLodLight(copy, copyPosition)`: the light data goes to the lights ymap, the position and
/// colour to the distant lights ymap (its parent), at the same index.
fn clone_lod_light(
    p: &mut Project,
    child: u32,
    index: usize,
) -> Option<(Vec<Change>, W, Option<ItemRef>)> {
    let child_entry = p.ymap_by_name_hash(child)?;
    let child_id = child_entry.id;
    let parent = child_entry.data.ymap()?.cmap_data.parent;
    let parent_id = p.ymap_by_name_hash(parent)?.id;
    let src = ItemRef {
        file: child_id,
        kind: ItemKind::LodLight,
        index,
    };
    let value = get_item(p, src)?;
    let count = items::item_count(p, child_id, ItemKind::LodLight);
    let (pos, rgbi) = {
        let py = p.entry(parent_id)?.data.ymap()?;
        // the parent lists the lights of its child one to one
        if py.distant_lod_light_positions.len() != count {
            return None;
        }
        (
            *py.distant_lod_light_positions.get(index)?,
            py.distant_lod_light_rgbi
                .get(index)
                .copied()
                .unwrap_or(0xFFFF_FFFF),
        )
    };
    let (fc, _) = file_change(p, parent_id, |d| {
        let y = d.ymap_mut()?;
        y.distant_lod_light_rgbi.resize(count, 0xFFFF_FFFF);
        y.distant_lod_light_positions.push(pos);
        y.distant_lod_light_rgbi.push(rgbi);
        Some(count)
    })?;
    let at = ItemRef {
        index: usize::MAX,
        ..src
    };
    let i = insert_item(p, at, &value)?;
    let nr = ItemRef { index: i, ..src };
    Some((
        vec![fc, Change::Insert { item: nr, value }],
        W::LodLight {
            ymap: child,
            index: i,
        },
        Some(nr),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::cwproj::ProjectFileKind;
    use crate::project::items::{ItemValue, ymap_entity};
    use glam::Vec3;
    use std::path::PathBuf;

    fn window_with_ymap() -> (ProjectWindow, FileId, u32) {
        let mut w = ProjectWindow::default();
        let mut p = Project::new();
        let id = p
            .add_entry(
                ProjectFileKind::Ymap,
                "map1.ymap".into(),
                PathBuf::new(),
                FileData::Ymap(Box::default()),
            )
            .unwrap();
        w.project = Some(p);
        w.current.insert(ProjectFileKind::Ymap, id);
        (w, id, cw_core::joaat_lower("map1"))
    }

    fn add_entity(w: &mut ProjectWindow, id: FileId, pos: Vec3) -> usize {
        let p = w.project.as_mut().unwrap();
        let e = ymap_entity(items::new_entity_def(pos));
        insert_item(
            p,
            ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index: usize::MAX,
            },
            &ItemValue::Entity(Box::new(e)),
        )
        .unwrap()
    }

    fn entity_count(w: &ProjectWindow, id: FileId) -> usize {
        items::item_count(w.project.as_ref().unwrap(), id, ItemKind::Entity)
    }

    #[test]
    fn cloning_an_entity_copies_it_at_the_same_position_with_undo() {
        let (mut w, id, hash) = window_with_ymap();
        let i = add_entity(&mut w, id, Vec3::new(1.0, 2.0, 3.0));
        let src = W::Entity {
            ymap: hash,
            index: i,
            interior: None,
        };
        let done = w.clone_world_items(&[src]).expect("clone");
        assert_eq!(entity_count(&w, id), 2);
        assert_eq!(
            done.refs,
            vec![W::Entity {
                ymap: hash,
                index: 1,
                interior: None
            }]
        );
        let p = w.project.as_ref().unwrap();
        let copy = get_item(
            p,
            ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index: 1,
            },
        )
        .unwrap();
        assert_eq!(copy.position(), Some(Vec3::new(1.0, 2.0, 3.0)));
        // the project's history has the clone as one step
        assert_eq!(w.undo.undo_label(), Some("Clone Entity"));
        assert_eq!(w.undo.undo_tag(), Some(done.id | CLONE_STEP_BIT));
        let steps = w.undo.steps().len();

        // the world view's undo of the clone pops that step (no new steps), redo replays it
        w.apply_clone_op(CloneOp::Undo(done.id));
        assert_eq!(entity_count(&w, id), 1);
        assert_eq!(w.undo.steps().len(), steps - 1);
        assert_eq!(w.undo.redo_label(), Some("Clone Entity"));
        w.apply_clone_op(CloneOp::Redo(done.id));
        assert_eq!(entity_count(&w, id), 2);
        assert_eq!(w.undo.steps().len(), steps);
        assert!(w.undo.redo_label().is_none());

        // the project's own undo works on the same step, and tells the world view's history
        w.undo_redo(false);
        assert_eq!(entity_count(&w, id), 1);
        assert_eq!(w.world_follow, vec![(done.id | CLONE_STEP_BIT, false)]);
        w.undo_redo(false);
        assert_eq!(entity_count(&w, id), 1);
        w.undo_redo(true);
        assert_eq!(entity_count(&w, id), 2);
    }

    /// The project's history changed in between: the world view's undo of the clone still works
    /// (as a new step) and nothing is lost.
    #[test]
    fn world_undo_of_a_clone_falls_back_to_a_new_step() {
        let (mut w, id, hash) = window_with_ymap();
        let i = add_entity(&mut w, id, Vec3::ONE);
        let src = W::Entity {
            ymap: hash,
            index: i,
            interior: None,
        };
        let done = w.clone_world_items(&[src]).expect("clone");
        // another project edit lands on top of the clone
        let p = w.project.as_mut().unwrap();
        let r = ItemRef {
            file: id,
            kind: ItemKind::Entity,
            index: 0,
        };
        let mut v = get_item(p, r).unwrap();
        v.set_position(Vec3::splat(5.0));
        assert!(undo::do_set(p, &mut w.undo, "Edit", r, v, 0.0, false));
        let steps = w.undo.steps().len();
        w.apply_clone_op(CloneOp::Undo(done.id));
        assert_eq!(entity_count(&w, id), 1);
        assert_eq!(w.undo.steps().len(), steps + 1);
        w.apply_clone_op(CloneOp::Redo(done.id));
        assert_eq!(entity_count(&w, id), 2);
    }

    fn move_edit(
        item: W,
        from: Vec3,
        to: Vec3,
        step: u64,
        history: wsel::EditHistory,
    ) -> wsel::TransformEdit {
        let t = |p| wsel::Transform {
            position: p,
            rotation: glam::Quat::IDENTITY,
            scale: Vec3::ONE,
        };
        wsel::TransformEdit {
            item,
            ymap: None,
            before: t(from),
            after: t(to),
            finished: true,
            step: Some(step),
            history,
        }
    }

    fn entity_pos(w: &ProjectWindow, id: FileId, index: usize) -> Vec3 {
        get_item(
            w.project.as_ref().unwrap(),
            ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index,
            },
        )
        .unwrap()
        .position()
        .unwrap()
    }

    /// A widget move, then the world view's undo and redo of it: the project pops and replays the
    /// step it recorded instead of adding steps.
    #[test]
    fn world_undo_and_redo_of_a_move_pop_the_project_step() {
        use wsel::EditHistory as H;
        let (mut w, id, hash) = window_with_ymap();
        let i = add_entity(&mut w, id, Vec3::ONE);
        let e = W::Entity {
            ymap: hash,
            index: i,
            interior: None,
        };
        let (a, b) = (Vec3::ONE, Vec3::new(5.0, 6.0, 7.0));
        let ed = move_edit(e.clone(), a, b, 3, H::New);
        w.undo.tag = ed.step;
        w.apply_world_edit(&ed);
        w.undo.tag = None;
        assert_eq!(entity_pos(&w, id, i), b);
        assert_eq!(w.undo.undo_tag(), Some(3));
        let steps = w.undo.steps().len();

        // the world view undoes its step
        let rest = w.pop_world_history(vec![move_edit(e.clone(), b, a, 3, H::Undo)]);
        assert!(rest.is_empty());
        assert_eq!(entity_pos(&w, id, i), a);
        assert_eq!(w.undo.steps().len(), steps - 1);
        assert_eq!(w.undo.redo_tag(), Some(3));
        // and redoes it
        let rest = w.pop_world_history(vec![move_edit(e.clone(), a, b, 3, H::Redo)]);
        assert!(rest.is_empty());
        assert_eq!(entity_pos(&w, id, i), b);
        assert_eq!(w.undo.steps().len(), steps);

        // another step on top: the world view's undo is applied as a new step
        let r = ItemRef {
            file: id,
            kind: ItemKind::Entity,
            index: i,
        };
        let p = w.project.as_mut().unwrap();
        let mut v = get_item(p, r).unwrap();
        v.set_position(Vec3::splat(9.0));
        assert!(undo::do_set(p, &mut w.undo, "Edit", r, v, 0.0, false));
        let undo_edit = move_edit(e, b, a, 3, H::Undo);
        let rest = w.pop_world_history(vec![undo_edit.clone()]);
        assert_eq!(rest.len(), 1);
        w.apply_world_edit(&rest[0]);
        assert_eq!(entity_pos(&w, id, i), a);
        assert_eq!(w.undo.undo_tag(), None);
    }

    /// A path node file with two nodes, 10 m apart and linked both ways.
    fn window_with_paths() -> (ProjectWindow, FileId, i32) {
        let mut w = ProjectWindow::default();
        let mut p = Project::new();
        let mut y = cw_formats::YndFile::default();
        y.set_area_id(33);
        let mut a = items::new_ynd_node(&y, Vec3::new(1.0, 1.0, 0.0));
        a.raw.node_id = 0;
        let mut b = items::new_ynd_node(&y, Vec3::new(11.0, 1.0, 0.0));
        b.raw.node_id = 1;
        let link = |to: u16| NodeLink {
            area_id: 33,
            node_id: to,
            flags2: 0b0010_0100,
            link_length: 10,
            ..Default::default()
        };
        a.links = vec![link(1)];
        b.links = vec![link(0)];
        y.nodes = vec![a, b];
        items::sync_ynd_links(&mut y);
        let id = p
            .add_entry(
                ProjectFileKind::Ynd,
                "nodes33.ynd".into(),
                PathBuf::new(),
                FileData::Ynd(Box::new(y)),
            )
            .unwrap();
        w.project = Some(p);
        (w, id, 33)
    }

    fn node_links(w: &ProjectWindow, id: FileId, i: usize) -> Vec<NodeLink> {
        w.project
            .as_ref()
            .unwrap()
            .entry(id)
            .unwrap()
            .data
            .ynd()
            .unwrap()
            .nodes[i]
            .links
            .clone()
    }

    /// `NewPathNode(copy)`: the copy is linked with the original, both links have the length of
    /// the distance between the two nodes (0 at the same position), and moving the copy updates
    /// the length of its links and of the links back to it, through undo and redo as well.
    #[test]
    fn a_cloned_path_node_is_linked_with_length_zero_and_follows_its_moves() {
        let (mut w, id, cell) = window_with_paths();
        let src = W::PathNode { cell, node: 0 };
        let done = w.clone_world_items(&[src]).expect("clone a path node");
        assert_eq!(done.refs, vec![W::PathNode { cell, node: 2 }]);
        let copy = node_links(&w, id, 2);
        assert_eq!(copy.len(), 1);
        assert_eq!((copy[0].area_id, copy[0].node_id), (33, 0));
        assert_eq!(copy[0].link_length, 0);
        // the original has the link back, with the flags of its first link and length 0
        let orig = node_links(&w, id, 0);
        assert_eq!(orig.len(), 2);
        assert_eq!((orig[1].area_id, orig[1].node_id), (33, 2));
        assert_eq!(orig[1].link_length, 0);
        assert_eq!(copy[0].flags2, orig[0].flags2);

        // drag the copy 6 m along X: both links get the new length
        let r = ItemRef {
            file: id,
            kind: ItemKind::YndNode,
            index: 2,
        };
        let p = w.project.as_mut().unwrap();
        let mut v = get_item(p, r).unwrap();
        v.set_position(Vec3::new(7.0, 1.0, 0.0));
        assert!(undo::do_set(
            p,
            &mut w.undo,
            "Move PathNode",
            r,
            v,
            0.0,
            false
        ));
        assert_eq!(node_links(&w, id, 2)[0].link_length, 6);
        assert_eq!(node_links(&w, id, 0)[1].link_length, 6);
        // the old link between the first two nodes is untouched
        assert_eq!(node_links(&w, id, 0)[0].link_length, 10);
        assert_eq!(node_links(&w, id, 1)[0].link_length, 10);

        // undo puts the lengths back, redo sets them again
        w.undo_redo(false);
        assert_eq!(node_links(&w, id, 2)[0].link_length, 0);
        assert_eq!(node_links(&w, id, 0)[1].link_length, 0);
        w.undo_redo(true);
        assert_eq!(node_links(&w, id, 2)[0].link_length, 6);
        assert_eq!(node_links(&w, id, 0)[1].link_length, 6);
    }

    /// A train node of the game: its track joins the project, the copy goes right after the
    /// original with the same type and position, moves go through the project and undo works.
    #[test]
    fn train_nodes_clone_and_move_through_the_project() {
        use cw_formats::trains::{TrainTrack as GameTrack, TrainTrackNode};
        let node = |x: f32, t: i32| TrainTrackNode {
            position: Vec3::new(x, 0.0, 0.0),
            node_type: t,
            index: 0,
        };
        let track = GameTrack {
            filename: "common.rpf\\data\\levels\\gta5\\trains_unit1.dat".into(),
            nodes: vec![node(0.0, 0), node(10.0, 2), node(20.0, 0)],
            ..Default::default()
        };
        crate::world::project_items::set_game_trains(std::sync::Arc::new(
            cw_world::trains::Trains {
                tracks: vec![track],
            },
        ));
        let mut w = ProjectWindow {
            project: Some(Project::new()),
            ..Default::default()
        };
        let src = W::TrainNode { track: 0, node: 1 };
        let done = w.clone_world_items(&[src]).expect("clone a train node");
        assert_eq!(done.refs, vec![W::TrainNode { track: 0, node: 2 }]);
        let p = w.project.as_ref().unwrap();
        let e = p
            .files
            .iter()
            .find(|e| e.kind == ProjectFileKind::Trains)
            .expect("the track joined the project");
        assert_eq!(e.name, "trains_unit1.dat");
        let id = e.id;
        let nodes = &e.data.trains().unwrap().nodes;
        assert_eq!(nodes.len(), 4);
        assert_eq!(nodes[2], nodes[1]);
        assert_eq!(nodes[3].position.x, 20.0);

        // moving the copy (what the world view reports at the end of a drag)
        let ed = move_edit(
            done.refs[0].clone(),
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(12.0, 3.0, 0.0),
            9,
            wsel::EditHistory::New,
        );
        w.undo.tag = ed.step;
        w.apply_world_edit(&ed);
        w.undo.tag = None;
        let pos = |w: &ProjectWindow| {
            w.project
                .as_ref()
                .unwrap()
                .entry(id)
                .unwrap()
                .data
                .trains()
                .unwrap()
                .nodes[2]
                .position
        };
        assert_eq!(pos(&w), Vec3::new(12.0, 3.0, 0.0));
        // the world view's undo pops that step; the original node never moved
        let rest = w.pop_world_history(vec![move_edit(
            done.refs[0].clone(),
            Vec3::new(12.0, 3.0, 0.0),
            Vec3::new(10.0, 0.0, 0.0),
            9,
            wsel::EditHistory::Undo,
        )]);
        assert!(rest.is_empty());
        assert_eq!(pos(&w), Vec3::new(10.0, 0.0, 0.0));
        let n1 = w
            .project
            .as_ref()
            .unwrap()
            .entry(id)
            .unwrap()
            .data
            .trains()
            .unwrap()
            .nodes[1]
            .position;
        assert_eq!(n1, Vec3::new(10.0, 0.0, 0.0));
    }

    /// A navmesh point of the game: its navmesh joins the project (`navmesh[x][y].ynv`) and the
    /// move goes through the project; CodeWalker cannot copy navmesh items.
    #[test]
    fn nav_points_move_through_the_project_but_are_not_cloned() {
        let mut f = cw_formats::YnvFile::default();
        f.points.push(cw_formats::ynv::YnvPoint {
            raw: Default::default(),
            index: 0,
            position: Vec3::new(5.0, 6.0, 7.0),
        });
        crate::world::project_items::set_game_ynvs(&[((3, 4), std::sync::Arc::new(f))]);
        let mut w = ProjectWindow {
            project: Some(Project::new()),
            ..Default::default()
        };
        let pt = W::NavPoint {
            cell: (3, 4),
            index: 0,
        };
        assert!(w.clone_world_items(std::slice::from_ref(&pt)).is_err());
        let ed = move_edit(
            pt,
            Vec3::new(5.0, 6.0, 7.0),
            Vec3::new(8.0, 9.0, 10.0),
            4,
            wsel::EditHistory::New,
        );
        w.apply_world_edit(&ed);
        let p = w.project.as_ref().unwrap();
        let e = p.files.iter().find(|e| e.data.ynv().is_some()).unwrap();
        assert_eq!(e.name, "navmesh[3][4].ynv");
        assert_eq!(
            e.data.ynv().unwrap().points[0].position,
            Vec3::new(8.0, 9.0, 10.0)
        );
        assert_eq!(
            project_to_world(
                p,
                ItemRef {
                    file: e.id,
                    kind: ItemKind::YnvPoint,
                    index: 0
                }
            ),
            Some(W::NavPoint {
                cell: (3, 4),
                index: 0
            })
        );
    }

    #[test]
    fn cloning_several_items_is_one_step() {
        let (mut w, id, hash) = window_with_ymap();
        let a = add_entity(&mut w, id, Vec3::ONE);
        let b = add_entity(&mut w, id, Vec3::splat(2.0));
        let e = |i| W::Entity {
            ymap: hash,
            index: i,
            interior: None,
        };
        let done = w.clone_world_items(&[e(a), e(b)]).expect("clone");
        assert_eq!(entity_count(&w, id), 4);
        assert_eq!(done.refs, vec![e(2), e(3)]);
        assert_eq!(done.label, "Clone 2 items");
        w.undo_redo(false);
        assert_eq!(entity_count(&w, id), 2);
    }

    #[test]
    fn items_that_cannot_be_cloned_are_refused() {
        let (mut w, _, hash) = window_with_ymap();
        assert!(
            w.clone_world_items(&[W::Entity {
                ymap: hash,
                index: 7,
                interior: None
            }])
            .is_err()
        );
        assert!(w.clone_world_items(&[W::WaterQuad { index: 0 }]).is_err());
    }

    /// Real game data: clone a LOD light (lights ymap and distant lights parent) and an entity of
    /// real ymaps through the project, with the world view's undo and redo of the clone, and check
    /// the light sprites' data path (`patch_light_positions` + `collect_lights`) with a moved
    /// light. Needs `GTA_FOLDER`.
    #[test]
    #[ignore = "needs GTA_FOLDER"]
    fn real_game_lod_light_and_entity_clone() {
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
        let names = cw_core::JenkIndex::global();
        let mut hashes: Vec<u32> = cache.index().ymap.keys().copied().collect();
        hashes.sort_unstable();
        let load = |h: u32| match cache.load_ymap(h) {
            cw_world::LoadState::Loaded(y) => Some(y),
            _ => None,
        };
        // a lights ymap with its distant lights parent, one light per position
        let mut pair = None;
        for h in &hashes {
            let n = names.name_or_hex(*h);
            if !n.contains("lodlights") || n.contains("distlod") || n.starts_with("hash_") {
                continue;
            }
            let Some(c) = load(*h) else { continue };
            let count = c.lod_light_directions.len();
            let parent = c.cmap_data.parent;
            let Some(p) = (parent != 0).then(|| load(parent)).flatten() else {
                continue;
            };
            let pn = names.name_or_hex(parent);
            if count > 4 && p.distant_lod_light_positions.len() == count && !pn.starts_with("hash_")
            {
                pair = Some((*h, n, c, parent, pn, p));
                break;
            }
        }
        let (ch, cn, child, ph, pn, parent) = pair.expect("a lod lights ymap with a parent");
        eprintln!(
            "{cn} ({} lights) with parent {pn}",
            child.lod_light_directions.len()
        );

        let mut w = ProjectWindow::default();
        let mut p = Project::new();
        let cid = p
            .add_entry(
                ProjectFileKind::Ymap,
                format!("{cn}.ymap"),
                PathBuf::new(),
                FileData::Ymap(Box::new((*child).clone())),
            )
            .unwrap();
        let pid = p
            .add_entry(
                ProjectFileKind::Ymap,
                format!("{pn}.ymap"),
                PathBuf::new(),
                FileData::Ymap(Box::new((*parent).clone())),
            )
            .unwrap();
        w.project = Some(p);
        let n = child.lod_light_directions.len();
        let index = 2;
        let done = w
            .clone_world_items(&[W::LodLight { ymap: ch, index }])
            .expect("clone a LOD light");
        assert_eq!(done.refs, vec![W::LodLight { ymap: ch, index: n }]);
        let p = w.project.as_ref().unwrap();
        let cy = p.entry(cid).unwrap().data.ymap().unwrap();
        let py = p.entry(pid).unwrap().data.ymap().unwrap();
        assert_eq!(items::lod_light_count(cy), n + 1);
        assert_eq!(py.distant_lod_light_positions.len(), n + 1);
        assert_eq!(py.distant_lod_light_rgbi.len(), n + 1);
        assert_eq!(
            py.distant_lod_light_positions[n],
            parent.distant_lod_light_positions[index]
        );
        assert_eq!(
            py.distant_lod_light_rgbi[n],
            parent.distant_lod_light_rgbi[index]
        );
        assert_eq!(
            cy.lod_light_directions[n],
            child.lod_light_directions[index]
        );
        assert_eq!(
            cy.lod_light_time_and_state_flags[n],
            child.lod_light_time_and_state_flags[index]
        );
        // the light data of the project's pair reads back as n + 1 lights
        assert_eq!(cw_world::lodlights::lod_lights_of(cy, py).len(), n + 1);
        // the saved ymaps parse back with the extra light
        let bytes = crate::project::save::ymap_bytes(py).expect("write distant lights");
        let back = cw_meta::YmapFile::from_bytes(&bytes).expect("reparse");
        assert_eq!(back.distant_lod_light_positions.len(), n + 1);

        // undo and redo from the world view
        w.apply_clone_op(CloneOp::Undo(done.id));
        let p = w.project.as_ref().unwrap();
        assert_eq!(
            items::lod_light_count(p.entry(cid).unwrap().data.ymap().unwrap()),
            n
        );
        assert_eq!(
            p.entry(pid)
                .unwrap()
                .data
                .ymap()
                .unwrap()
                .distant_lod_light_positions,
            parent.distant_lod_light_positions
        );
        w.apply_clone_op(CloneOp::Redo(done.id));
        let p = w.project.as_ref().unwrap();
        assert_eq!(
            items::lod_light_count(p.entry(cid).unwrap().data.ymap().unwrap()),
            n + 1
        );

        // the sprites' data path: a moved light shows in the light set, the others do not move
        let ymaps = vec![(ch, child.clone()), (ph, parent.clone())];
        let before = cw_world::lodlights::collect_lights(&ymaps);
        let target = Vec3::new(1.0, 2.0, 3.0);
        let moves: std::collections::HashMap<(u32, usize), Vec3> =
            [((ch, index), target)].into_iter().collect();
        let patched = cw_world::world::patch_light_positions(&ymaps, &Default::default(), &moves);
        let ymaps2: Vec<_> = ymaps
            .iter()
            .map(|(h, f)| (*h, patched.get(h).cloned().unwrap_or_else(|| f.clone())))
            .collect();
        let after = cw_world::lodlights::collect_lights(&ymaps2);
        assert_eq!(after.lod_lights.len(), before.lod_lights.len());
        assert_eq!(after.lod_lights[index].position, target);
        assert_eq!(
            after.lod_lights[index + 1].position,
            before.lod_lights[index + 1].position
        );
        assert_eq!(
            after.lod_lights[index].falloff,
            before.lod_lights[index].falloff
        );

        // an entity of a real ymap
        let mut found = None;
        for h in &hashes {
            let n = names.name_or_hex(*h);
            if n.starts_with("hash_") {
                continue;
            }
            if let Some(y) = load(*h)
                && y.all_entities.len() > 3
            {
                found = Some((*h, n, y));
                break;
            }
        }
        let (eh, en, ey) = found.expect("a ymap with entities");
        let mut w = ProjectWindow::default();
        let mut p = Project::new();
        let id = p
            .add_entry(
                ProjectFileKind::Ymap,
                format!("{en}.ymap"),
                PathBuf::new(),
                FileData::Ymap(Box::new((*ey).clone())),
            )
            .unwrap();
        w.project = Some(p);
        let count = ey.all_entities.len();
        let src = W::Entity {
            ymap: eh,
            index: 1,
            interior: None,
        };
        let done = w.clone_world_items(&[src]).expect("clone an entity");
        assert_eq!(entity_count(&w, id), count + 1);
        let p = w.project.as_ref().unwrap();
        let a = get_item(
            p,
            ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index: 1,
            },
        )
        .unwrap();
        let b = get_item(
            p,
            ItemRef {
                file: id,
                kind: ItemKind::Entity,
                index: count,
            },
        )
        .unwrap();
        assert_eq!(a.position(), b.position());
        w.apply_clone_op(CloneOp::Undo(done.id));
        assert_eq!(entity_count(&w, id), count);
    }

    /// Real game data: the game's train tracks join the project when a node is cloned and moved,
    /// the file saves back as the game's text format with the extra node. Needs `GTA_FOLDER`.
    #[test]
    #[ignore = "needs GTA_FOLDER"]
    fn real_game_train_node_clone_and_move() {
        let Ok(folder) = std::env::var("GTA_FOLDER") else {
            eprintln!("GTA_FOLDER not set");
            return;
        };
        cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf =
            cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init");
        let trains = std::sync::Arc::new(cw_world::trains::Trains::load(&rpf));
        assert!(!trains.tracks.is_empty(), "no train tracks");
        let (ti, t) = trains
            .tracks
            .iter()
            .enumerate()
            .find(|(_, t)| t.nodes.len() > 3)
            .expect("a track with nodes");
        let n = t.nodes.len();
        crate::world::project_items::set_game_trains(trains.clone());
        let mut w = ProjectWindow {
            project: Some(Project::new()),
            ..Default::default()
        };
        let done = w
            .clone_world_items(&[W::TrainNode { track: ti, node: 2 }])
            .expect("clone");
        assert_eq!(done.refs, vec![W::TrainNode { track: ti, node: 3 }]);
        let p = w.project.as_ref().unwrap();
        let e = p
            .files
            .iter()
            .find(|e| e.kind == ProjectFileKind::Trains)
            .unwrap();
        let tr = e.data.trains().unwrap();
        assert_eq!(tr.nodes.len(), n + 1);
        assert_eq!(tr.nodes[3], tr.nodes[2]);
        assert_eq!(tr.nodes[4].position, t.nodes[3].position);
        // the text file has one more node and parses back
        let back = crate::project::trains::TrainTrack::parse(&tr.to_text());
        assert_eq!(back.nodes.len(), n + 1);
        eprintln!("{}: {} -> {} nodes", e.name, n, back.nodes.len());
    }

    fn ybn_project() -> (ProjectWindow, u32) {
        use cw_resource::bounds::{
            BoundComposite, BoundGeometry, BoundPolygon, BoundPolygonTriangle, BoundsData,
            BoundsType,
        };
        let g = BoundGeometry {
            vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            polygons: vec![BoundPolygon::Triangle(BoundPolygonTriangle {
                tri_area: 0.5,
                tri_index: [0, 1, 2],
                edge_index: [0xFFFF; 3],
            })],
            polygon_material_indices: vec![0],
            materials: vec![Default::default()],
            ..Default::default()
        };
        let mut child = cw_resource::bounds_write::new_bounds(
            BoundsType::Geometry,
            BoundsData::Geometry(Box::new(g)),
        );
        child.margin = 0.25;
        let mut c = BoundComposite::default();
        c.children.push(Some(child));
        let root = cw_resource::bounds_write::new_bounds(
            BoundsType::Composite,
            BoundsData::Composite(Box::new(c)),
        );
        let mut p = Project::new();
        p.add_entry(
            ProjectFileKind::Ybn,
            "coll1.ybn".into(),
            PathBuf::new(),
            FileData::Ybn(Box::new(root)),
        )
        .unwrap();
        let w = ProjectWindow {
            project: Some(p),
            ..Default::default()
        };
        (w, cw_core::joaat_lower("coll1"))
    }

    #[test]
    fn cloning_a_collision_poly_adds_a_polygon_with_new_vertices() {
        let (mut w, hash) = ybn_project();
        let src = W::CollisionPoly {
            ybn: hash,
            child: 1,
            poly: 0,
        };
        let done = w.clone_world_items(&[src]).expect("clone");
        assert_eq!(
            done.refs,
            vec![W::CollisionPoly {
                ybn: hash,
                child: 1,
                poly: 1
            }]
        );
        let p = w.project.as_ref().unwrap();
        let b = p.files[0].data.ybn().unwrap();
        let g = b.composite().unwrap().children[0]
            .as_ref()
            .unwrap()
            .geometry()
            .unwrap();
        assert_eq!((g.polygons.len(), g.vertices.len()), (2, 6));
        assert!(p.any_changes());
        // one undo step, and undo / redo through the world's clone ops
        assert_eq!(w.undo.steps().len(), 1);
        w.apply_clone_op(CloneOp::Undo(done.id));
        let p = w.project.as_ref().unwrap();
        let b = p.files[0].data.ybn().unwrap();
        let g = b.composite().unwrap().children[0]
            .as_ref()
            .unwrap()
            .geometry()
            .unwrap();
        assert_eq!(g.polygons.len(), 1);
    }

    #[test]
    fn cloning_collision_bounds_adds_an_empty_bounds_with_the_header_of_the_original() {
        let (mut w, hash) = ybn_project();
        let done = w
            .clone_world_items(&[W::CollisionBounds {
                ybn: hash,
                child: 1,
            }])
            .expect("clone");
        assert_eq!(
            done.refs,
            vec![W::CollisionBounds {
                ybn: hash,
                child: 2
            }]
        );
        let b = w.project.as_ref().unwrap().files[0].data.ybn().unwrap();
        let kids = &b.composite().unwrap().children;
        assert_eq!(kids.len(), 2);
        let n = kids[1].as_ref().unwrap();
        assert_eq!(n.margin, 0.25);
        assert!(n.geometry().unwrap().polygons.is_empty());
        // the root cannot be copied (`AddBounds` refuses a second root)
        assert!(
            w.clone_world_items(&[W::CollisionBounds {
                ybn: hash,
                child: 0
            }])
            .is_err()
        );
    }

    /// CodeWalker needs the project window only: `NewObject` makes a project when there is none.
    #[test]
    fn a_clone_without_a_project_creates_one() {
        let mut w = ProjectWindow {
            open: true,
            ..Default::default()
        };
        assert!(w.project.is_none());
        // nothing to copy here, but the project exists afterwards like `NewProject()` makes it
        let r = w.clone_world_items(&[W::CarGen { ymap: 1, index: 0 }]);
        assert!(r.is_err());
        assert!(w.project.is_some());
    }
}
