//! LOD diagnostics: why low detail parents are drawn instead of their HD children.

use std::collections::{HashMap, HashSet};

use cw_core::glam::Vec3;

use super::{VisibilityOptions, World};
use crate::lod::{LOD_ORPHAN_HD, LodSelectParams};
use crate::types::LoadState;

/// Counters of [`World::lod_report`].
#[derive(Clone, Debug, Default)]
pub struct LodReport {
    /// Ymaps in the world.
    pub ymaps: usize,
    /// Leaves selected by the LOD walk.
    pub leaves: usize,
    /// Leaves that are LOD / SLOD parents (they declare children).
    pub parent_leaves: usize,
    /// Parent leaves whose children are in range (the parent should have been swapped).
    pub parents_children_in_range: usize,
    /// Of those: some declared children are not in the tree.
    pub parents_missing_children: usize,
    /// Total number of declared children absent from the tree for those parents.
    pub missing_children: usize,
    /// Child ymaps (map data store) of the parents' ymaps that are not part of the world.
    pub child_ymaps_not_loaded: usize,
    /// Of those: the camera is inside their streaming extents (so they should be loaded).
    pub child_ymaps_not_loaded_in_extents: usize,
    /// Child ymaps in the world but unavailable (hour / weather / scripted filters).
    pub child_ymaps_unavailable: usize,
    /// Parents drawn by "wait for children" because some child drawable is still loading.
    pub waiting_parents: usize,
    /// Children of selected parents whose drawable is missing or failed to load.
    pub children_without_drawable: usize,
    /// Leaves whose drawable is still loading.
    pub pending_leaves: usize,
    /// Parent leaves within their own `childLodDist` (should show their children instead).
    pub parents_within_child_dist: usize,
    /// Entities with a `parentIndex` that are not linked to any parent (they become roots).
    pub unlinked_entities: usize,
    /// Of those: without the `LodInParentYmap` flag although the index is outside their ymap.
    pub unlinked_without_flag: usize,
    /// Unlinked entities whose ymap has a parent ymap in the world.
    pub unlinked_parent_ymap_loaded: usize,
    /// Unlinked entities that are leaves (drawn) right now.
    pub unlinked_leaves: usize,
}

impl World {
    /// Analyse the LOD selection at `cam` (streamed world only).
    pub fn lod_report(&self, cam: Vec3, opts: &VisibilityOptions) -> LodReport {
        let mut r = LodReport {
            ymaps: self.slots.len(),
            ..Default::default()
        };
        let avail: Vec<bool> = self
            .slots
            .iter()
            .map(|s| {
                (opts.show_scripted_ymaps || !s.file.is_scripted())
                    && self.ymap_available(s.hash, opts)
            })
            .collect();
        let params = LodSelectParams {
            camera: cam,
            lod_dist_mult: opts.lod_dist_mult,
            max_lod: opts.max_lod,
            frustum: opts.frustum,
        };
        let leaves = self.tree.select_leaves(&params, &avail);
        r.leaves = leaves.len();
        let slot_of: HashMap<u32, usize> = self
            .slots
            .iter()
            .enumerate()
            .map(|(i, s)| (s.hash, i))
            .collect();
        let mut children_of: HashMap<u32, Vec<u32>> = HashMap::new();
        for n in self
            .index
            .ymap_hierarchy
            .values()
            .chain(self.index.uncached_nodes.iter())
        {
            if n.parent_name.0 != 0 {
                children_of
                    .entry(n.parent_name.0)
                    .or_default()
                    .push(n.name.0);
            }
        }
        let mut counted_ymaps: HashSet<u32> = HashSet::new();
        let mut cache = HashMap::new();
        let mut waited: HashSet<usize> = HashSet::new();
        let leaf_set: HashSet<usize> = leaves.iter().copied().collect();
        let mult = opts.lod_dist_mult;
        let dist = |n: usize| (self.tree.nodes[n].position - cam).length();
        for (n, node) in self.tree.nodes.iter().enumerate() {
            if node.parent.is_some() || node.lod_level == LOD_ORPHAN_HD {
                continue;
            }
            let slot = &self.slots[node.ymap_slot];
            let Some(e) = slot.file.all_entities.get(node.entity_index) else {
                continue;
            };
            if e.def.parent_index < 0 {
                continue;
            }
            r.unlinked_entities += 1;
            let count = self.tree.ymap_len[node.ymap_slot];
            if !e.def.lod_in_parent_ymap() && e.def.parent_index as usize >= count {
                r.unlinked_without_flag += 1;
            }
            if slot_of.contains_key(&slot.file.cmap_data.parent) {
                r.unlinked_parent_ymap_loaded += 1;
            }
            if leaf_set.contains(&n) {
                r.unlinked_leaves += 1;
            }
        }
        for &n in &leaves {
            let node = &self.tree.nodes[n];
            if self.drawable_of(n, opts, &mut cache).is_pending() {
                r.pending_leaves += 1;
            }
            if let Some(p) = node.parent
                && opts.wait_for_children
                && !leaf_set.contains(&p)
                && waited.insert(p)
                && self.children_loading(p, &avail, opts, &mut cache)
            {
                r.waiting_parents += 1;
            }
            if node.num_children == 0 || node.lod_level == LOD_ORPHAN_HD || node.lod_level == 0 {
                continue;
            }
            r.parent_leaves += 1;
            if dist(n) <= node.child_lod_dist * mult {
                r.parents_within_child_dist += 1;
            }
            let kids: Vec<usize> = node
                .children
                .iter()
                .copied()
                .filter(|c| avail[self.tree.nodes[*c].ymap_slot])
                .collect();
            let in_range = dist(n) <= node.child_lod_dist * mult
                || kids
                    .iter()
                    .any(|&c| dist(c) <= self.tree.nodes[c].lod_dist * mult);
            if !in_range {
                continue;
            }
            r.parents_children_in_range += 1;
            for &c in &kids {
                if matches!(
                    self.drawable_of(c, opts, &mut cache),
                    LoadState::Missing | LoadState::Error(_)
                ) {
                    r.children_without_drawable += 1;
                }
            }
            if kids.len() < node.num_children as usize {
                r.parents_missing_children += 1;
                r.missing_children += node.num_children as usize - kids.len();
                let yh = self.slots[node.ymap_slot].hash;
                if counted_ymaps.insert(yh) {
                    for ch in children_of.get(&yh).into_iter().flatten() {
                        match slot_of.get(ch) {
                            Some(&s) if !avail[s] => r.child_ymaps_unavailable += 1,
                            Some(_) => {}
                            None => {
                                r.child_ymaps_not_loaded += 1;
                                if let Some(nd) = self.index.map_node(*ch) {
                                    let (a, b) =
                                        (nd.streaming_extents_min, nd.streaming_extents_max);
                                    if cam.x >= a.x && cam.x <= b.x && cam.y >= a.y && cam.y <= b.y
                                    {
                                        r.child_ymaps_not_loaded_in_extents += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        r
    }
}
