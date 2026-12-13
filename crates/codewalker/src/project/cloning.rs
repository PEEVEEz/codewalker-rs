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
//! Not cloned (the world view cannot move them through the project either): collision, navmesh,
//! train nodes, grass batches, time cycle modifiers and the entities inside an interior.

use cw_formats::ynd::NodeLink;

use super::items::{self, ItemKind, ItemRef, ItemValue, get_item, insert_item};
use super::model::{FileData, FileId, Project};
use super::undo::{self, Change, UndoStep};
use super::{ProjectWindow, Sel, kind_label, project_to_world, world_to_project, wsel};
use crate::world::selection::CloneOp;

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
    items::sync_ynd_links(y);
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
        if self.project.is_none() {
            return Err("Clone: there is no project".into());
        }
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
        self.undo.push(UndoStep {
            label: label.clone(),
            changes: changes.clone(),
            merge_key: None,
            time: 0.0,
        });
        let id = self.next_clone;
        self.next_clone += 1;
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
        W::ScenarioPoint { .. } | W::ScenarioEntityPoint { .. } => "ScenarioPoint",
        W::ScenarioNode { .. } => "ScenarioNode",
        W::Audio { .. } => "AudioItem",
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

        // the world view's undo of the clone removes it, redo brings it back
        w.apply_clone_op(CloneOp::Undo(done.id));
        assert_eq!(entity_count(&w, id), 1);
        w.apply_clone_op(CloneOp::Redo(done.id));
        assert_eq!(entity_count(&w, id), 2);
        // the project's own undo works on top of that
        w.undo_redo(false);
        assert_eq!(entity_count(&w, id), 1);
        w.undo_redo(false);
        assert_eq!(entity_count(&w, id), 2);
        w.undo_redo(false);
        assert_eq!(entity_count(&w, id), 1);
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
}
