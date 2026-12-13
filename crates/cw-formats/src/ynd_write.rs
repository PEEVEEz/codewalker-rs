//! Writing YND files (the `Write` / `GetReferences` side of CodeWalker's `Node.cs` plus
//! `YndFile.RecalculateNodeIndices`, `YndFile.BuildStructs` and `YndFile.Save`).

use std::collections::HashMap;

use cw_core::Result;
use cw_resource::builder::{BlockId, BlockWriter, ResWrite, ResourceBuilder, Segment, build_rsc7};

use crate::ynd::{Node, NodeDictionary, NodeJunction, NodeJunctionRef, NodeLink, YndFile};

/// Resource version of `.ynd` files.
pub const YND_VERSION: u32 = 1;

impl ResWrite for Node {
    /// `Node` struct, 40 bytes.
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u32(self.unused0);
        w.u32(self.unused1);
        w.u32(self.unused2);
        w.u32(self.unused3);
        w.u16(self.area_id);
        w.u16(self.node_id);
        w.u32(self.street_name);
        w.u16(self.unused4);
        w.u16(self.link_id);
        w.i16(self.position_x);
        w.i16(self.position_y);
        w.u8(self.flags0);
        w.u8(self.flags1);
        w.i16(self.position_z);
        w.u8(self.flags2);
        w.u8(self.link_count_flags);
        w.u8(self.flags3);
        w.u8(self.flags4);
        Ok(())
    }
}

impl ResWrite for NodeLink {
    /// `NodeLink` struct, 8 bytes.
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u16(self.area_id);
        w.u16(self.node_id);
        w.u8(self.flags0);
        w.u8(self.flags1);
        w.u8(self.flags2);
        w.u8(self.link_length);
        Ok(())
    }
}

impl ResWrite for NodeJunction {
    /// `NodeJunction` struct, 12 bytes.
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.i16(self.max_z);
        w.i16(self.position_x);
        w.i16(self.position_y);
        w.i16(self.min_z);
        w.u16(self.heightmap_ptr);
        w.u8(self.heightmap_dim_x);
        w.u8(self.heightmap_dim_y);
        Ok(())
    }
}

impl ResWrite for NodeJunctionRef {
    /// `NodeJunctionRef` struct, 8 bytes.
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u16(self.area_id);
        w.u16(self.node_id);
        w.u16(self.junction_id);
        w.u16(self.unk0);
        Ok(())
    }
}

impl NodeDictionary {
    /// Add the dictionary (112 byte root block plus the node / link / junction arrays) to the
    /// builder (`NodeDictionary.Write` + `GetReferences`). The counts in the header are taken
    /// from the arrays, like C#.
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        // C# order: root, pages info, then the references.
        let root = b.reserve(Segment::System);
        b.pages_info();

        let refs = b.add_array(&self.junction_refs)?;
        let heights = b.opt_bytes(Segment::System, self.junction_heightmap_bytes.clone());
        let juncs = b.add_array(&self.junctions)?;
        let links = b.add_array(&self.links)?;
        let nodes = b.add_array(&self.nodes)?;

        let mut w = BlockWriter::with_capacity(112);
        w.file_base(b, &self.base);
        w.ptr(nodes);
        w.u32(self.nodes.len() as u32);
        w.u32(self.nodes_count_vehicle);
        w.u32(self.nodes_count_ped);
        w.u32(self.unk_24h);
        w.ptr(links);
        w.u32(self.links.len() as u32);
        w.u32(self.unk_34h);
        w.ptr(juncs);
        w.ptr(heights);
        w.u32(self.unk_48h);
        w.u32(self.unk_4ch);
        w.ptr(refs);
        w.u16(self.junction_refs.len() as u16);
        w.u16(self.junction_refs_count1);
        w.u32(self.unk_5ch);
        w.u32(self.junctions.len() as u32);
        w.u32(self.junction_heightmap_bytes.len() as u32);
        w.u32(self.unk_68h);
        w.u32(self.unk_6ch);
        w.expect_len(112, "NodeDictionary")?;
        b.fill(root, w);
        Ok(root)
    }
}

impl YndFile {
    /// `YndFile.RecalculateNodeIndices`: when [`Self::should_recalculate_indices`] is set, sort
    /// the nodes (vehicle nodes first, ped nodes last, each ordered by node id), renumber them
    /// and update the vehicle / ped counts. Links pointing at a renumbered node of this file
    /// are remapped (C# links reference the node objects).
    pub fn recalculate_node_indices(&mut self) {
        if !self.should_recalculate_indices {
            return;
        }
        let old = std::mem::take(&mut self.nodes);
        let mut vehicle: Vec<_> = old.iter().filter(|n| !n.is_ped_node()).cloned().collect();
        let mut ped: Vec<_> = old.iter().filter(|n| n.is_ped_node()).cloned().collect();
        vehicle.sort_by_key(|n| n.raw.node_id);
        ped.sort_by_key(|n| n.raw.node_id);
        let vcount = vehicle.len() as u32;
        let pcount = ped.len() as u32;
        let mut nodes = vehicle;
        nodes.append(&mut ped);

        // (area, old node id) -> new node id, first occurrence wins.
        let mut map: HashMap<(u16, u16), u16> = HashMap::new();
        for (i, n) in nodes.iter_mut().enumerate() {
            let new_id = i as u16;
            map.entry((n.raw.area_id, n.raw.node_id)).or_insert(new_id);
            n.raw.node_id = new_id;
        }
        for n in &mut nodes {
            for l in &mut n.links {
                if let Some(&id) = map.get(&(l.area_id, l.node_id)) {
                    l.node_id = id;
                }
            }
        }
        // junction references follow their node (rebuilt in `build_structs`).
        self.node_dictionary.nodes_count_vehicle = vcount;
        self.node_dictionary.nodes_count_ped = pcount;
        self.node_dictionary.nodes_count = vcount + pcount;
        self.nodes = nodes;
        self.node_positions = self.nodes.iter().map(|n| n.position.extend(1.0)).collect();
        self.should_recalculate_indices = false;
    }

    /// `YndFile.BuildStructs`: rebuild the dictionary arrays (nodes, links, junctions,
    /// junction refs and heightmap bytes) from the high-level nodes. The raw node record is
    /// authoritative for the position; each node's `links` list and `link_count_unk` are
    /// authoritative for links.
    pub fn build_structs(&mut self) {
        let mut new_links: Vec<NodeLink> = Vec::new();
        let mut new_juncs: Vec<NodeJunction> = Vec::new();
        let mut new_refs: Vec<NodeJunctionRef> = Vec::new();
        let mut new_heights: Vec<u8> = Vec::new();
        let mut nodes: Vec<Node> = Vec::with_capacity(self.nodes.len());

        for node in &mut self.nodes {
            node.link_count = node.links.len();
            node.raw.link_id = new_links.len() as u16;
            new_links.extend_from_slice(&node.links);
            node.raw.link_count_flags = ((node.link_count << 3) as u8) | (node.link_count_unk & 7);
            nodes.push(node.raw);

            if let Some(j) = node.junction.and_then(|i| self.junctions.get_mut(i)) {
                let mut bytes = j.heightmap.to_bytes();
                let expected = j.heightmap.count_x * j.heightmap.count_y;
                if bytes.len() != expected {
                    bytes.resize(expected, 0);
                }
                j.raw.heightmap_ptr = new_heights.len() as u16;
                j.ref_data.area_id = node.raw.area_id;
                j.ref_data.node_id = node.raw.node_id;
                j.ref_data.junction_id = new_juncs.len() as u16;
                new_juncs.push(j.raw);
                new_refs.push(j.ref_data);
                new_heights.extend_from_slice(&bytes);
            }
        }

        let d = &mut self.node_dictionary;
        d.nodes_count = nodes.len() as u32;
        d.nodes = nodes;
        d.links_count = new_links.len() as u32;
        d.links = new_links.clone();
        d.junctions_count = new_juncs.len() as u32;
        d.junctions = new_juncs;
        d.junction_refs_count0 = new_refs.len() as u16;
        d.junction_refs_count1 = new_refs.len() as u16;
        d.junction_refs = new_refs;
        d.junction_heightmap_bytes_count = new_heights.len() as u32;
        d.junction_heightmap_bytes = new_heights;
        self.links = new_links;
    }

    /// `YndFile.Save`: renumber and rebuild the structures from the high-level nodes (unless
    /// [`Self::skip_build_structs`] is set) and build the complete RSC7 file (version 1).
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        let mut f = self.clone();
        if !f.skip_build_structs {
            f.recalculate_node_indices();
            f.build_structs();
        }
        let mut b = ResourceBuilder::new();
        let root = f.node_dictionary.write_block(&mut b)?;
        build_rsc7(b, root, YND_VERSION)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ynd::{YndJunction, YndJunctionHeightmap};
    use cw_resource::builder::parse_rsc7;

    /// A small file: 3 nodes (one ped node), links, one junction with a 2x2 heightmap.
    pub(crate) fn sample_file() -> YndFile {
        let mut d = NodeDictionary::default();
        d.base.unknown = 1;
        d.unk_48h = 1;
        let mk = |id: u16, x: i16, y: i16, z: i16, f1: u8, unk: u8| Node {
            area_id: 35,
            node_id: id,
            street_name: 0x1234_5678,
            position_x: x,
            position_y: y,
            position_z: z,
            flags0: 2,
            flags1: f1,
            flags2: 4,
            flags3: 64,
            flags4: 134,
            link_count_flags: unk,
            ..Default::default()
        };
        d.nodes = vec![
            mk(0, 40, 80, 64, 0, 2),
            mk(1, 400, 800, -32, 0, 3),
            mk(2, 8, 8, 8, 10 << 3, 0),
        ];
        d.links = vec![
            NodeLink {
                area_id: 35,
                node_id: 1,
                flags0: 1,
                flags1: 0,
                flags2: 0x24,
                link_length: 14,
            },
            NodeLink {
                area_id: 35,
                node_id: 0,
                flags0: 1,
                flags1: 0,
                flags2: 0x24,
                link_length: 14,
            },
        ];
        d.nodes[0].link_count_flags = (1 << 3) | 2;
        d.nodes[0].link_id = 0;
        d.nodes[1].link_count_flags = (1 << 3) | 3;
        d.nodes[1].link_id = 1;
        d.nodes[2].link_id = 2;
        d.nodes_count_vehicle = 2;
        d.nodes_count_ped = 1;
        d.junctions = vec![NodeJunction {
            max_z: 100,
            position_x: 40,
            position_y: 80,
            min_z: -100,
            heightmap_ptr: 0,
            heightmap_dim_x: 2,
            heightmap_dim_y: 2,
        }];
        d.junction_heightmap_bytes = vec![1, 2, 3, 4];
        d.junction_refs = vec![NodeJunctionRef {
            area_id: 35,
            node_id: 0,
            junction_id: 0,
            unk0: 0,
        }];
        d.junction_refs_count0 = 1;
        d.junction_refs_count1 = 1;
        let mut f = YndFile::from_dictionary(d);
        f.set_area_id(35);
        f
    }

    fn assert_same(a: &YndFile, b: &YndFile) {
        assert_eq!(a.nodes.len(), b.nodes.len());
        for (x, y) in a.nodes.iter().zip(&b.nodes) {
            assert_eq!(x.raw, y.raw);
            assert_eq!(x.links, y.links);
            assert_eq!(x.junction, y.junction);
            assert_eq!(x.position, y.position);
        }
        assert_eq!(a.links, b.links);
        assert_eq!(a.junctions.len(), b.junctions.len());
        for (x, y) in a.junctions.iter().zip(&b.junctions) {
            assert_eq!(x.raw, y.raw);
            assert_eq!(x.ref_data, y.ref_data);
            assert_eq!(x.heightmap, y.heightmap);
        }
        let (da, db) = (&a.node_dictionary, &b.node_dictionary);
        assert_eq!(da.nodes, db.nodes);
        assert_eq!(da.links, db.links);
        assert_eq!(da.junctions, db.junctions);
        assert_eq!(da.junction_refs, db.junction_refs);
        assert_eq!(da.junction_heightmap_bytes, db.junction_heightmap_bytes);
        assert_eq!(
            (
                da.nodes_count_vehicle,
                da.nodes_count_ped,
                da.unk_48h,
                da.base.vft,
                da.base.unknown
            ),
            (
                db.nodes_count_vehicle,
                db.nodes_count_ped,
                db.unk_48h,
                db.base.vft,
                db.base.unknown
            )
        );
    }

    #[test]
    fn ynd_roundtrip_and_stable() {
        let f = sample_file();
        let bytes = f.to_resource_bytes().unwrap();
        let raw = parse_rsc7(&bytes).unwrap();
        assert_eq!(raw.version, 1);
        let g = YndFile::from_resource(&raw).unwrap();
        assert_same(&f, &g);
        assert_eq!(g.nodes[0].junction, Some(0));
        let bytes2 = g.to_resource_bytes().unwrap();
        assert_eq!(bytes, bytes2);
    }

    #[test]
    fn edits_are_saved() {
        let mut f = sample_file();
        // add a link to node 2 and a new junction on node 1
        f.nodes[2].links.push(NodeLink {
            area_id: 35,
            node_id: 0,
            link_length: 7,
            ..Default::default()
        });
        f.nodes[1].junction = Some(f.junctions.len());
        f.junctions.push(YndJunction {
            raw: NodeJunction {
                heightmap_dim_x: 3,
                heightmap_dim_y: 1,
                ..Default::default()
            },
            ref_data: NodeJunctionRef::default(),
            heightmap: YndJunctionHeightmap {
                count_x: 3,
                count_y: 1,
                rows: vec![vec![9, 8, 7]],
            },
        });
        let g =
            YndFile::from_resource(&parse_rsc7(&f.to_resource_bytes().unwrap()).unwrap()).unwrap();
        assert_eq!(g.nodes[2].links.len(), 1);
        assert_eq!(g.nodes[2].raw.link_count(), 1);
        assert_eq!(g.links.len(), 3);
        assert_eq!(g.junctions.len(), 2);
        // nodes are visited in order, so node 1's junction comes after node 0's
        assert_eq!(g.junctions[1].heightmap.rows, vec![vec![9, 8, 7]]);
        assert_eq!(g.junctions[1].ref_data.node_id, 1);
        assert_eq!(
            g.node_dictionary.junction_heightmap_bytes,
            vec![1, 2, 3, 4, 9, 8, 7]
        );
        assert_eq!(g.junctions[1].raw.heightmap_ptr, 4);
    }

    #[test]
    fn recalculate_sorts_ped_nodes_last() {
        let mut f = sample_file();
        // make node 0 a ped node and flag for renumbering
        f.nodes[0].raw.flags1 = 10 << 3;
        f.nodes[2].raw.flags1 = 0;
        f.should_recalculate_indices = true;
        let g =
            YndFile::from_resource(&parse_rsc7(&f.to_resource_bytes().unwrap()).unwrap()).unwrap();
        // vehicle nodes: old 1, old 2 -> new 0, 1; ped: old 0 -> new 2
        assert_eq!(g.node_dictionary.nodes_count_vehicle, 2);
        assert_eq!(g.node_dictionary.nodes_count_ped, 1);
        assert_eq!(g.nodes[2].raw.flags1, 10 << 3);
        assert_eq!(g.nodes[0].raw.position_x, 400);
        for (i, n) in g.nodes.iter().enumerate() {
            assert_eq!(n.raw.node_id as usize, i);
        }
        // old node 1 had a link to old node 0 (now node 2)
        assert_eq!(g.nodes[0].links[0].node_id, 2);
        // the junction followed old node 0 to its new index
        assert_eq!(g.junctions[0].ref_data.node_id, 2);
    }
}
