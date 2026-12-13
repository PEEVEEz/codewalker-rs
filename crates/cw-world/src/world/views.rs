//! The "Ymap view" and "Model view" modes of `WorldForm` (`RenderYmaps`, `RenderSingleItem`):
//! instead of streaming the map around the camera, [`World`] shows only the listed ymaps or a
//! single archetype.
//!
//! The ymap view follows `Renderer.RenderYmap`: with dynamic LOD the root entities of every
//! listed ymap are drawn with the child ymaps swapped in by distance (`RenderYmapLOD`, using the
//! detail threshold of the Ymaps tab); without it only the root entities (or, with "Show
//! children", the entities without children) are drawn.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_core::glam::{Mat4, Vec3};
use cw_meta::YmapFile;

use super::{LodInput, LodTree, Slot, VisibilityOptions, VisibleEntity, World, final_render_ok};
use crate::index::GameIndex;
use crate::types::LoadState;

/// Settings of the ymap view (the Ymaps tab of the tools panel).
#[derive(Clone, Debug, PartialEq)]
pub struct YmapViewSpec {
    /// Name hashes of the ymaps to show (`ymaplist`).
    pub names: Vec<u32>,
    /// "Dynamic LOD" (`Renderer.usedynamiclod`).
    pub dynamic_lod: bool,
    /// "Show children" (`Renderer.renderchildents`, only without dynamic LOD).
    pub show_children: bool,
    /// `Renderer.lodthreshold` (`50 / (0.1 + detail)`).
    pub lod_threshold: f32,
}

impl Default for YmapViewSpec {
    fn default() -> Self {
        Self {
            names: Vec::new(),
            dynamic_lod: true,
            show_children: false,
            lod_threshold: 50.0 / (0.1 + 5.0),
        }
    }
}

/// What the world shows instead of the streamed map.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewOverride {
    /// Ymap view: only the listed ymaps.
    Ymaps(YmapViewSpec),
    /// Model view: the archetype with this name hash at the origin (a ymap of that name is shown
    /// like in the ymap view when no archetype has the name).
    Model(u32),
}

/// Cached child lookup (parent ymap name hash to child ymap name hashes).
pub(super) struct ChildMap {
    index: Arc<GameIndex>,
    map: HashMap<u32, Vec<u32>>,
}

fn child_map(index: &Arc<GameIndex>) -> HashMap<u32, Vec<u32>> {
    let mut m: HashMap<u32, Vec<u32>> = HashMap::new();
    for n in index
        .ymap_hierarchy
        .values()
        .chain(index.uncached_nodes.iter())
    {
        if n.parent_name.0 != 0 {
            m.entry(n.parent_name.0).or_default().push(n.name.0);
        }
    }
    m
}

impl World {
    /// Show only the listed ymaps or one model (`None` = the streamed world again).
    pub fn set_view(&mut self, v: Option<ViewOverride>) {
        if self.view == v {
            return;
        }
        let was_none = self.view.is_none();
        self.view = v;
        if self.view.is_none() || was_none {
            // force the streamed ymap set to be rebuilt
            self.slots.clear();
            self.tree = LodTree::default();
        }
    }

    /// The active view override.
    pub fn view(&self) -> Option<&ViewOverride> {
        self.view.as_ref()
    }

    fn view_ymap_spec(&self) -> Option<YmapViewSpec> {
        match self.view.as_ref()? {
            ViewOverride::Ymaps(s) => Some(s.clone()),
            ViewOverride::Model(h) if self.index.archetype(*h).is_none() => Some(YmapViewSpec {
                names: vec![*h],
                ..Default::default()
            }),
            ViewOverride::Model(_) => None,
        }
    }

    /// `update` while a view override is active: load the listed ymaps (and their child ymaps
    /// for the dynamic LOD).
    pub(super) fn update_view(&mut self) {
        let Some(spec) = self.view_ymap_spec() else {
            if !self.slots.is_empty() {
                self.slots.clear();
                self.tree = LodTree::default();
            }
            return;
        };
        if self
            .view_children
            .as_ref()
            .is_none_or(|c| !Arc::ptr_eq(&c.index, &self.index))
        {
            self.view_children = Some(ChildMap {
                index: self.index.clone(),
                map: child_map(&self.index),
            });
        }
        let children = &self.view_children.as_ref().map(|c| &c.map);
        let mut found: Vec<(u32, Arc<YmapFile>)> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        let mut queue: Vec<(u32, u32)> = spec.names.iter().map(|h| (*h, 0)).collect();
        while let Some((h, depth)) = queue.pop() {
            if h == 0 || !seen.insert(h) {
                continue;
            }
            if let LoadState::Loaded(f) = self.cache.request_ymap(h) {
                found.push((h, f));
                if spec.dynamic_lod
                    && depth < 6
                    && let Some(kids) = children.and_then(|m| m.get(&h))
                {
                    queue.extend(kids.iter().map(|k| (*k, depth + 1)));
                }
            }
        }
        found.sort_by_key(|(h, _)| *h);
        let same = found.len() == self.slots.len()
            && found
                .iter()
                .zip(&self.slots)
                .all(|((h, f), s)| *h == s.hash && Arc::ptr_eq(f, &s.file));
        if same {
            return;
        }
        self.slots = found
            .into_iter()
            .map(|(hash, file)| Slot { hash, file })
            .collect();
        let inputs: Vec<LodInput<'_>> = self
            .slots
            .iter()
            .map(|s| LodInput {
                hash: s.hash,
                file: &s.file,
                parent_hash: s.file.cmap_data.parent,
            })
            .collect();
        let idx = self.index.clone();
        self.tree = LodTree::build(&inputs, &|h| idx.archetype(h).cloned());
    }

    /// `visible_entities` while a view override is active.
    pub(super) fn visible_view(&self, cam: Vec3, opts: &VisibilityOptions) -> Vec<VisibleEntity> {
        let mut out = Vec::new();
        let mut drawables = HashMap::new();
        if let Some(ViewOverride::Model(h)) = &self.view
            && let Some(arch) = self.index.archetype(*h).cloned()
        {
            let state = if opts.resolve_drawables {
                self.cache.try_get_drawable(&arch)
            } else {
                LoadState::Missing
            };
            let pending = state.is_pending();
            out.push(VisibleEntity {
                archetype_hash: arch.hash,
                world_matrix: Mat4::IDENTITY,
                lod_level: crate::lod::LodLevel::Hd,
                drawable: state.loaded(),
                drawable_pending: pending,
                ymap_hash: 0,
                entity_index: 0,
                interior_index: None,
                distance: cam.length(),
                bs_center: arch.bs_centre(),
                bs_radius: arch.bs_radius(),
                archetype: arch,
            });
            return out;
        }
        let Some(spec) = self.view_ymap_spec() else {
            return out;
        };
        let listed: HashSet<u32> = spec.names.iter().copied().collect();
        let tree = &self.tree;
        let mut emitted: HashSet<usize> = HashSet::new();
        for (slot, s) in self.slots.iter().enumerate() {
            if !listed.contains(&s.hash) {
                continue;
            }
            let base = tree.ymap_base[slot];
            for n in base..base + tree.ymap_len[slot] {
                let node = &tree.nodes[n];
                if spec.dynamic_lod {
                    if node.parent.is_none() {
                        self.lod_rec(n, cam, &spec, opts, &mut drawables, &mut emitted, &mut out);
                    }
                } else {
                    let pick = if spec.show_children {
                        node.children.is_empty()
                    } else {
                        node.parent.is_none()
                    };
                    if pick && emitted.insert(n) {
                        self.emit(n, cam, opts, &mut drawables, &mut out);
                    }
                }
            }
        }
        out
    }

    /// `Renderer.RenderYmapLOD`: true when the entity (or its children) were drawn.
    #[allow(clippy::too_many_arguments)]
    fn lod_rec(
        &self,
        n: usize,
        cam: Vec3,
        spec: &YmapViewSpec,
        opts: &VisibilityOptions,
        drawables: &mut HashMap<u32, LoadState<crate::types::DrawableRef>>,
        emitted: &mut HashSet<usize>,
        out: &mut Vec<VisibleEntity>,
    ) -> bool {
        let node = &self.tree.nodes[n];
        let Some(arch) = &node.archetype else {
            return false;
        };
        if !final_render_ok(arch, node.flags, opts) {
            return false;
        }
        let mut usechild = false;
        let dist = (node.bs_center - cam).length();
        let rad = arch.bs_radius();
        let lod_dist = if node.lod_dist < 1.0 {
            200.0
        } else {
            node.lod_dist
        };
        let mindist = (dist - rad).max(1.0) * spec.lod_threshold;
        if mindist < lod_dist && !node.children.is_empty() {
            usechild = true;
            for &c in &node.children {
                let ok = self.lod_rec(c, cam, spec, opts, drawables, emitted, out);
                if !ok && opts.wait_for_children {
                    usechild = false;
                }
            }
        }
        if usechild {
            return true;
        }
        if !emitted.insert(n) {
            return true;
        }
        let before = out.len();
        self.emit(n, cam, opts, drawables, out);
        // like `RenderArchetype`: false while the drawable is still loading
        match out[before..].last() {
            Some(e) => e.drawable.is_some(),
            None => node.is_mlo,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: u32, hours: u32, weather: &[u32]) -> crate::manifest::YmfMapDataGroup {
        crate::manifest::YmfMapDataGroup {
            name,
            weather_types: weather.to_vec(),
            hours_on_off: hours,
            ..Default::default()
        }
    }

    #[test]
    fn time_filter_uses_hour_mask() {
        let g = [group(1, 0b1111 << 20, &[])];
        assert!(super::super::groups_allow(g.iter(), 1, Some(21), 0));
        assert!(!super::super::groups_allow(g.iter(), 1, Some(12), 0));
        // filter off, other ymap, or no mask: always available
        assert!(super::super::groups_allow(g.iter(), 1, None, 0));
        assert!(super::super::groups_allow(g.iter(), 2, Some(12), 0));
        let g0 = [group(1, 0, &[])];
        assert!(super::super::groups_allow(g0.iter(), 1, Some(12), 0));
    }

    #[test]
    fn weather_filter_uses_weather_list() {
        let g = [group(1, 0, &[10, 11])];
        assert!(super::super::groups_allow(g.iter(), 1, None, 10));
        assert!(!super::super::groups_allow(g.iter(), 1, None, 12));
        // filter off: weather 0
        assert!(super::super::groups_allow(g.iter(), 1, None, 0));
        // several groups: any list holding the weather is enough
        let g2 = [group(1, 0, &[10]), group(1, 0, &[12])];
        assert!(super::super::groups_allow(g2.iter(), 1, None, 12));
        assert!(!super::super::groups_allow(g2.iter(), 1, None, 13));
    }

    #[test]
    fn default_threshold_matches_track_bar_five() {
        let s = YmapViewSpec::default();
        assert!((s.lod_threshold - 50.0 / 5.1).abs() < 1e-5);
        assert!(s.dynamic_lod && !s.show_children);
    }
}
