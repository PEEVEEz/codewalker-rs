//! Entity LOD hierarchy and the LOD selection of CodeWalker's `RenderLodManager`.
//!
//! The tree is an arena of entities of all active ymaps. Parent links inside a ymap follow
//! `YmapFile.BuildStructure`, links across ymaps follow the `LodInParentYmap` entity flag.

use std::sync::Arc;

use cw_core::glam::{Mat4, Vec3, Vec4};
use cw_meta::YmapFile;

use crate::archetype::Archetype;

/// `rage__eLodType` as CodeWalker defines it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LodLevel {
    /// High detail (`LODTYPES_DEPTH_HD`).
    Hd,
    /// Low detail.
    Lod,
    /// Super low detail 1.
    Slod1,
    /// Super low detail 2.
    Slod2,
    /// Super low detail 3.
    Slod3,
    /// High detail without a parent LOD (`LODTYPES_DEPTH_ORPHANHD`).
    OrphanHd,
    /// Super low detail 4.
    Slod4,
}

/// Numeric value of orphan HD (5 in CodeWalker's enum).
pub const LOD_ORPHAN_HD: i32 = 5;

impl LodLevel {
    /// Convert the stored `lodLevel` value (unknown values map to HD).
    pub fn from_i32(v: i32) -> LodLevel {
        match v {
            1 => LodLevel::Lod,
            2 => LodLevel::Slod1,
            3 => LodLevel::Slod2,
            4 => LodLevel::Slod3,
            5 => LodLevel::OrphanHd,
            6 => LodLevel::Slod4,
            _ => LodLevel::Hd,
        }
    }

    /// The stored numeric value.
    pub fn value(self) -> i32 {
        match self {
            LodLevel::Hd => 0,
            LodLevel::Lod => 1,
            LodLevel::Slod1 => 2,
            LodLevel::Slod2 => 3,
            LodLevel::Slod3 => 4,
            LodLevel::OrphanHd => 5,
            LodLevel::Slod4 => 6,
        }
    }
}

/// One entity in the LOD arena.
#[derive(Clone, Debug)]
pub struct LodNode {
    /// Slot of the owning ymap in the input list.
    pub ymap_slot: usize,
    /// Index into [`YmapFile::all_entities`].
    pub entity_index: usize,
    /// World position.
    pub position: Vec3,
    /// `LodDist`.
    pub lod_dist: f32,
    /// `ChildLodDist`.
    pub child_lod_dist: f32,
    /// Stored `lodLevel`.
    pub lod_level: i32,
    /// Declared child count.
    pub num_children: u32,
    /// Parent node (same or parent ymap).
    pub parent: Option<usize>,
    /// Child nodes.
    pub children: Vec<usize>,
    /// World matrix.
    pub matrix: Mat4,
    /// Entity flags.
    pub flags: u32,
    /// World space bounding sphere centre.
    pub bs_center: Vec3,
    /// World space bounding sphere radius.
    pub bs_radius: f32,
    /// Resolved archetype.
    pub archetype: Option<Arc<Archetype>>,
    /// The entity is an MLO instance.
    pub is_mlo: bool,
    /// Names of the default entity sets (MLO instances).
    pub default_entity_sets: Vec<u32>,
}

/// A ymap as input of the tree builder.
pub struct LodInput<'a> {
    /// Ymap name hash.
    pub hash: u32,
    /// Parsed ymap.
    pub file: &'a YmapFile,
    /// Name hash of the parent ymap (0 = none).
    pub parent_hash: u32,
}

/// Arena of entities with LOD links.
#[derive(Clone, Debug, Default)]
pub struct LodTree {
    /// All entities.
    pub nodes: Vec<LodNode>,
    /// First node of every input ymap.
    pub ymap_base: Vec<usize>,
    /// Number of nodes of every input ymap.
    pub ymap_len: Vec<usize>,
    /// Nodes without a parent, in node order.
    pub roots: Vec<usize>,
}

/// Selection parameters (`RenderLodManager`).
#[derive(Clone, Debug)]
pub struct LodSelectParams {
    /// Camera position.
    pub camera: Vec3,
    /// `LodDistMult`.
    pub lod_dist_mult: f32,
    /// `MaxLOD` (`None` = orphan HD = no limit).
    pub max_lod: Option<LodLevel>,
    /// View frustum planes (inside = `dot(n, p) + d >= 0`); `None` skips the test.
    pub frustum: Option<[Vec4; 6]>,
}

impl Default for LodSelectParams {
    fn default() -> Self {
        Self {
            camera: Vec3::ZERO,
            lod_dist_mult: 1.0,
            max_lod: None,
            frustum: None,
        }
    }
}

impl LodTree {
    /// Build the tree. Entities are numbered like CodeWalker numbers them (plain entities first,
    /// then MLO instances) because `parentIndex` refers to that order.
    pub fn build(
        inputs: &[LodInput<'_>],
        resolve: &dyn Fn(u32) -> Option<Arc<Archetype>>,
    ) -> LodTree {
        let mut tree = LodTree::default();
        let slot_of = |h: u32| inputs.iter().position(|i| i.hash == h);
        // C# index -> all_entities index, per ymap
        let mut orders: Vec<Vec<usize>> = Vec::with_capacity(inputs.len());
        for (slot, inp) in inputs.iter().enumerate() {
            let ents = &inp.file.all_entities;
            let mut order: Vec<usize> =
                (0..ents.len()).filter(|i| ents[*i].mlo.is_none()).collect();
            order.extend((0..ents.len()).filter(|i| ents[*i].mlo.is_some()));
            tree.ymap_base.push(tree.nodes.len());
            tree.ymap_len.push(order.len());
            for &ei in &order {
                let e = &ents[ei];
                let d = &e.def;
                let arch = resolve(d.archetype_name);
                let lod_dist = if d.lod_dist <= 0.0 {
                    arch.as_ref().map(|a| a.lod_dist()).unwrap_or(0.0)
                } else {
                    d.lod_dist
                };
                let child_lod_dist = if d.child_lod_dist < 0.0 {
                    lod_dist * 0.5
                } else {
                    d.child_lod_dist
                };
                let matrix = e.world_matrix();
                let scale = d.scale();
                let (bs_center, bs_radius) = match &arch {
                    Some(a) => (
                        matrix.transform_point3(a.bs_centre()),
                        a.bs_radius() * scale.x.abs().max(scale.z.abs()),
                    ),
                    None => (d.position, 0.0),
                };
                let default_entity_sets = match &e.mlo {
                    Some(m) => inp
                        .file
                        .meta
                        .hash_array(&m.default_entity_sets)
                        .unwrap_or_default(),
                    None => Vec::new(),
                };
                tree.nodes.push(LodNode {
                    ymap_slot: slot,
                    entity_index: ei,
                    position: d.position,
                    lod_dist,
                    child_lod_dist,
                    lod_level: d.lod_level,
                    num_children: d.num_children,
                    parent: None,
                    children: Vec::new(),
                    matrix,
                    flags: d.flags,
                    bs_center,
                    bs_radius,
                    archetype: arch,
                    is_mlo: e.mlo.is_some(),
                    default_entity_sets,
                });
            }
            orders.push(order);
        }

        // in-ymap structure
        for (slot, _) in inputs.iter().enumerate() {
            let base = tree.ymap_base[slot];
            let count = tree.ymap_len[slot];
            #[allow(clippy::needless_range_loop)]
            for i in 0..count {
                let n = base + i;
                let pind = inputs[slot].file.all_entities[orders[slot][i]]
                    .def
                    .parent_index;
                let lod_in_parent = inputs[slot].file.all_entities[orders[slot][i]]
                    .def
                    .lod_in_parent_ymap();
                if pind < 0 || pind as usize >= count || lod_in_parent {
                    continue;
                }
                let p = base + pind as usize;
                let (pl, dl) = (tree.nodes[p].lod_level, tree.nodes[n].lod_level);
                if pl <= dl || (pl == LOD_ORPHAN_HD && dl != LOD_ORPHAN_HD) {
                    continue;
                }
                tree.nodes[n].parent = Some(p);
                tree.nodes[p].children.push(n);
            }
        }
        // cross ymap links
        for (slot, inp) in inputs.iter().enumerate() {
            if inp.parent_hash == 0 {
                continue;
            }
            let Some(pslot) = slot_of(inp.parent_hash) else {
                continue;
            };
            let base = tree.ymap_base[slot];
            #[allow(clippy::needless_range_loop)]
            for i in 0..tree.ymap_len[slot] {
                let n = base + i;
                if tree.nodes[n].parent.is_some() {
                    continue;
                }
                let d = &inp.file.all_entities[orders[slot][i]].def;
                if d.parent_index < 0 || !d.lod_in_parent_ymap() {
                    continue;
                }
                let pind = d.parent_index as usize;
                if pind >= tree.ymap_len[pslot] {
                    continue;
                }
                let p = tree.ymap_base[pslot] + pind;
                tree.nodes[n].parent = Some(p);
                tree.nodes[p].children.push(n);
            }
        }
        tree.roots = (0..tree.nodes.len())
            .filter(|&n| tree.nodes[n].parent.is_none())
            .collect();
        tree
    }

    fn dist(&self, n: usize, cam: Vec3) -> f32 {
        (self.nodes[n].position - cam).length()
    }

    fn visible_at_max(&self, n: usize, max: Option<LodLevel>) -> bool {
        match max {
            Some(m) if m != LodLevel::OrphanHd => {
                let l = self.nodes[n].lod_level;
                !(l == LOD_ORPHAN_HD || l < m.value())
            }
            _ => true,
        }
    }

    fn children_visible_at_max(&self, n: usize, max: Option<LodLevel>) -> bool {
        match max {
            Some(m) if m != LodLevel::OrphanHd => {
                let l = self.nodes[n].lod_level;
                !(l == LOD_ORPHAN_HD || l <= m.value())
            }
            _ => true,
        }
    }

    /// The available children of `n`.
    fn avail_children<'a>(
        &'a self,
        n: usize,
        avail: &'a [bool],
    ) -> impl Iterator<Item = usize> + 'a {
        self.nodes[n]
            .children
            .iter()
            .copied()
            .filter(|c| avail.get(self.nodes[*c].ymap_slot).copied().unwrap_or(true))
    }

    /// Whether the available children of `n` are to be shown instead of it
    /// (`GetEntityChildren`).
    fn use_children(&self, n: usize, p: &LodSelectParams, avail: &[bool]) -> bool {
        if !self.children_visible_at_max(n, p.max_lod) {
            return false;
        }
        let node = &self.nodes[n];
        let count = self.avail_children(n, avail).count();
        if count == 0 || count < node.num_children as usize {
            return false;
        }
        if self.dist(n, p.camera) <= node.child_lod_dist * p.lod_dist_mult {
            return true;
        }
        self.avail_children(n, avail)
            .any(|c| self.dist(c, p.camera) <= self.nodes[c].lod_dist * p.lod_dist_mult)
    }

    fn in_frustum(&self, n: usize, p: &LodSelectParams) -> bool {
        let Some(planes) = &p.frustum else {
            return true;
        };
        let node = &self.nodes[n];
        planes
            .iter()
            .all(|pl| pl.truncate().dot(node.bs_center) + pl.w >= -node.bs_radius)
    }

    fn recurse(&self, n: usize, p: &LodSelectParams, avail: &[bool], out: &mut Vec<usize>) {
        if self.use_children(n, p, avail) {
            for c in self.avail_children(n, avail) {
                self.recurse(c, p, avail, out);
            }
        } else if self.in_frustum(n, p) {
            out.push(n);
        }
    }

    /// Select the visible leaf entities (`RenderLodManager.Update`). `avail[slot]` tells whether
    /// the ymap of that slot is available (parents loaded, hour mask); unavailable ymaps are
    /// skipped completely. The result lists node indices in traversal order.
    pub fn select_leaves(&self, p: &LodSelectParams, avail: &[bool]) -> Vec<usize> {
        let mut out = Vec::new();
        for &n in &self.roots {
            let node = &self.nodes[n];
            if !avail.get(node.ymap_slot).copied().unwrap_or(true) {
                continue;
            }
            if self.visible_at_max(n, p.max_lod)
                && self.dist(n, p.camera) <= node.lod_dist * p.lod_dist_mult
            {
                self.recurse(n, p, avail, &mut out);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_meta::ymap::CEntityDef;
    use cw_meta::ymap::YmapEntity;

    fn ent(pos: Vec3, lod: i32, parent: i32, lod_dist: f32, child: f32, n: u32) -> YmapEntity {
        YmapEntity {
            def: CEntityDef {
                position: pos,
                rotation: Vec4::new(0.0, 0.0, 0.0, 1.0),
                scale_xy: 1.0,
                scale_z: 1.0,
                parent_index: parent,
                lod_dist,
                child_lod_dist: child,
                lod_level: lod,
                num_children: n,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn sample() -> YmapFile {
        YmapFile {
            all_entities: vec![
                ent(Vec3::new(0.0, 0.0, 0.0), 1, -1, 500.0, 100.0, 2),
                ent(Vec3::new(-5.0, 0.0, 0.0), 0, 0, 100.0, 0.0, 0),
                ent(Vec3::new(5.0, 0.0, 0.0), 0, 0, 100.0, 0.0, 0),
            ],
            ..Default::default()
        }
    }

    fn select(tree: &LodTree, cam: Vec3, max: Option<LodLevel>) -> Vec<usize> {
        let p = LodSelectParams {
            camera: cam,
            max_lod: max,
            ..Default::default()
        };
        tree.select_leaves(&p, &[true])
    }

    #[test]
    fn parent_with_two_children() {
        let f = sample();
        let tree = LodTree::build(
            &[LodInput {
                hash: 1,
                file: &f,
                parent_hash: 0,
            }],
            &|_| None,
        );
        assert_eq!(tree.nodes[0].children, vec![1, 2]);
        assert_eq!(tree.nodes[1].parent, Some(0));
        // near: the children replace the parent
        assert_eq!(select(&tree, Vec3::new(0.0, 50.0, 0.0), None), vec![1, 2]);
        // far (inside the parent's lod distance): the parent is shown
        assert_eq!(select(&tree, Vec3::new(0.0, 300.0, 0.0), None), vec![0]);
        // beyond everything: nothing
        assert!(select(&tree, Vec3::new(0.0, 900.0, 0.0), None).is_empty());
        // limiting to LOD and above hides the HD children and shows the parent
        assert_eq!(
            select(&tree, Vec3::new(0.0, 50.0, 0.0), Some(LodLevel::Lod)),
            vec![0]
        );
        // lod distance multiplier
        let p = LodSelectParams {
            camera: Vec3::new(0.0, 300.0, 0.0),
            lod_dist_mult: 0.5,
            ..Default::default()
        };
        assert!(tree.select_leaves(&p, &[true]).is_empty());
    }

    #[test]
    fn children_needed_all_present() {
        let mut f = sample();
        f.all_entities[0].def.num_children = 3; // one child is missing
        let tree = LodTree::build(
            &[LodInput {
                hash: 1,
                file: &f,
                parent_hash: 0,
            }],
            &|_| None,
        );
        assert_eq!(select(&tree, Vec3::new(0.0, 50.0, 0.0), None), vec![0]);
    }

    #[test]
    fn cross_ymap_parent() {
        let parent = YmapFile {
            all_entities: vec![ent(Vec3::ZERO, 2, -1, 1000.0, 200.0, 1)],
            ..Default::default()
        };
        let mut child_def = ent(Vec3::new(1.0, 0.0, 0.0), 1, 0, 300.0, 0.0, 0);
        child_def.def.flags |= 8; // LodInParentYmap
        let child = YmapFile {
            all_entities: vec![child_def],
            ..Default::default()
        };
        let inputs = [
            LodInput {
                hash: 10,
                file: &parent,
                parent_hash: 0,
            },
            LodInput {
                hash: 20,
                file: &child,
                parent_hash: 10,
            },
        ];
        let tree = LodTree::build(&inputs, &|_| None);
        assert_eq!(tree.nodes[1].parent, Some(0));
        let near = LodSelectParams {
            camera: Vec3::new(0.0, 100.0, 0.0),
            ..Default::default()
        };
        assert_eq!(tree.select_leaves(&near, &[true, true]), vec![1]);
        let far = LodSelectParams {
            camera: Vec3::new(0.0, 600.0, 0.0),
            ..Default::default()
        };
        assert_eq!(tree.select_leaves(&far, &[true, true]), vec![0]);
        // child ymap unavailable: the parent stays
        assert_eq!(tree.select_leaves(&near, &[true, false]), vec![0]);
    }

    #[test]
    fn lod_level_values() {
        assert_eq!(LodLevel::from_i32(5), LodLevel::OrphanHd);
        assert_eq!(LodLevel::Slod4.value(), 6);
    }
}
