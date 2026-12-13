//! `gta5_cache_y.dat` and friends (port of `CacheDatFile.cs`).
//!
//! The file is a 100 byte version header followed by text lines
//! (`<fileDates>`, `<module>`, module names) interleaved with binary module
//! blobs: the map data store (`fwMapDataStore`, 64 byte entries), interior
//! proxies (`CInteriorProxy`, 104 bytes) and the bounds store (`BoundsStore`,
//! 32 bytes).
//!
//! The tree links of C# (`Children`, `InteriorProxies`) are expressed as
//! indices into [`CacheDatFile::all_map_nodes`] / [`CacheDatFile::all_interior_proxies`].

use std::collections::HashMap;

use cw_core::glam::{Quat, Vec3};
use cw_core::{DataReader, DataWriter, MetaHash, Result};

/// A file date entry: `"<hash> <filetime> [<fileid>]"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheFileDate {
    /// Hash of the rpf path.
    pub file_name: MetaHash,
    /// Windows FILETIME of the file.
    pub time_stamp: i64,
    /// Optional file id (0 when absent).
    pub file_id: u32,
}

impl CacheFileDate {
    /// Parse one text line; `None` if it is not a valid date line.
    pub fn parse(line: &str) -> Option<Self> {
        let mut p = line.split(' ');
        let file_name = MetaHash(p.next()?.trim().parse().ok()?);
        let time_stamp = p.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        let file_id = p.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        Some(Self {
            file_name,
            time_stamp,
            file_id,
        })
    }
    /// Text form (C# `ToCacheFileString`).
    pub fn to_cache_file_string(&self) -> String {
        if self.file_id == 0 {
            format!("{} {}", self.file_name.0, self.time_stamp)
        } else {
            format!("{} {} {}", self.file_name.0, self.time_stamp, self.file_id)
        }
    }
    /// Unix time in seconds (FILETIME is 100ns ticks since 1601-01-01).
    pub fn unix_seconds(&self) -> i64 {
        self.time_stamp / 10_000_000 - 11_644_473_600
    }
}

/// Collision bounds store entry (C# `BoundsStoreItem`, 32 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoundsStoreItem {
    pub name: MetaHash,
    pub min: Vec3,
    pub max: Vec3,
    pub layer: u32,
}

impl BoundsStoreItem {
    const SIZE: usize = 32;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        Ok(Self {
            name: MetaHash(r.u32()?),
            min: r.vec3()?,
            max: r.vec3()?,
            layer: r.u32()?,
        })
    }
    fn write(&self, w: &mut DataWriter) {
        w.u32(self.name.0);
        w.vec3(self.min);
        w.vec3(self.max);
        w.u32(self.layer);
    }
}

/// Interior proxy (C# `CInteriorProxy`, 104 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CInteriorProxy {
    pub unk01: u32,
    pub unk02: u32,
    pub unk03: u32,
    pub name: MetaHash,
    /// Name hash of the parent map node.
    pub parent: MetaHash,
    pub position: Vec3,
    pub orientation: Quat,
    pub bb_min: Vec3,
    pub bb_max: Vec3,
    pub unk11: u64,
    pub unk12: u64,
    pub unk13: u64,
    pub unk14: u64,
}

impl CInteriorProxy {
    const SIZE: usize = 104;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        Ok(Self {
            unk01: r.u32()?,
            unk02: r.u32()?,
            unk03: r.u32()?,
            name: MetaHash(r.u32()?),
            parent: MetaHash(r.u32()?),
            position: r.vec3()?,
            orientation: Quat::from_xyzw(r.f32()?, r.f32()?, r.f32()?, r.f32()?),
            bb_min: r.vec3()?,
            bb_max: r.vec3()?,
            unk11: r.u64()?,
            unk12: r.u64()?,
            unk13: r.u64()?,
            unk14: r.u64()?,
        })
    }
    fn write(&self, w: &mut DataWriter) {
        w.u32(self.unk01);
        w.u32(self.unk02);
        w.u32(self.unk03);
        w.u32(self.name.0);
        w.u32(self.parent.0);
        w.vec3(self.position);
        w.vec4(self.orientation.into());
        w.vec3(self.bb_min);
        w.vec3(self.bb_max);
        w.u64(self.unk11);
        w.u64(self.unk12);
        w.u64(self.unk13);
        w.u64(self.unk14);
    }
}

/// Map data store node (C# `MapDataStoreNode`, 64 bytes), one per ymap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapDataStoreNode {
    pub name: MetaHash,
    /// Parent ymap name hash (0 for roots).
    pub parent_name: MetaHash,
    pub content_flags: u32,
    pub streaming_extents_min: Vec3,
    pub streaming_extents_max: Vec3,
    pub entities_extents_min: Vec3,
    pub entities_extents_max: Vec3,
    pub unk1: u8,
    pub unk2: u8,
    pub unk3: u8,
    pub unk4: u8,
    /// Indices into [`CacheDatFile::all_map_nodes`] of child nodes.
    pub children: Vec<usize>,
    /// Indices into [`CacheDatFile::all_interior_proxies`] of interiors parented to this node.
    pub interior_proxies: Vec<usize>,
}

impl MapDataStoreNode {
    const SIZE: usize = 64;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        Ok(Self {
            name: MetaHash(r.u32()?),
            parent_name: MetaHash(r.u32()?),
            content_flags: r.u32()?,
            streaming_extents_min: r.vec3()?,
            streaming_extents_max: r.vec3()?,
            entities_extents_min: r.vec3()?,
            entities_extents_max: r.vec3()?,
            unk1: r.u8()?,
            unk2: r.u8()?,
            unk3: r.u8()?,
            unk4: r.u8()?,
            children: Vec::new(),
            interior_proxies: Vec::new(),
        })
    }
    fn write(&self, w: &mut DataWriter) {
        w.u32(self.name.0);
        w.u32(self.parent_name.0);
        w.u32(self.content_flags);
        w.vec3(self.streaming_extents_min);
        w.vec3(self.streaming_extents_max);
        w.vec3(self.entities_extents_min);
        w.vec3(self.entities_extents_max);
        w.u8(self.unk1);
        w.u8(self.unk2);
        w.u8(self.unk3);
        w.u8(self.unk4);
    }
}

/// A parsed cache file.
#[derive(Clone, Debug, Default)]
pub struct CacheDatFile {
    /// Version string from the header (without the `[VERSION]` tag).
    pub version: String,
    /// File date table.
    pub file_dates: Vec<CacheFileDate>,
    /// All map data store nodes in file order.
    pub all_map_nodes: Vec<MapDataStoreNode>,
    /// All interior proxies in file order.
    pub all_interior_proxies: Vec<CInteriorProxy>,
    /// All bounds store items in file order.
    pub all_bounds_store_items: Vec<BoundsStoreItem>,
    /// Map node name hash -> index into `all_map_nodes` (later duplicates win).
    pub map_node_dict: HashMap<u32, usize>,
    /// Indices of nodes with parent hash 0.
    pub root_map_nodes: Vec<usize>,
    /// Bounds name hash -> index into `all_bounds_store_items` (later duplicates win).
    pub bounds_store_dict: HashMap<u32, usize>,
}

/// Header region before the first text line.
const HEADER_LEN: usize = 100;

impl CacheDatFile {
    /// Parse a cache dat file (C# `Load`).
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut f = CacheDatFile::default();

        let hdr: String = data
            .iter()
            .take(HEADER_LEN)
            .take_while(|&&b| b != 0)
            .map(|&b| b as char)
            .collect();
        f.version = hdr.replace("[VERSION]", "").replace(['\r', '\n'], "");

        let mut line = String::new();
        let mut indates = false;
        let mut i = HEADER_LEN;
        while i < data.len() {
            let b = data[i];
            if b == 0 {
                break;
            }
            if b != 0x0A {
                line.push(b as char);
                i += 1;
                continue;
            }
            match line.as_str() {
                "<fileDates>" => indates = true,
                "</fileDates>" => indates = false,
                "<module>" | "</module>" => {}
                "fwMapDataStore" => {
                    i = Self::read_module(
                        data,
                        i,
                        MapDataStoreNode::SIZE,
                        &mut f.all_map_nodes,
                        MapDataStoreNode::read,
                    )?
                }
                "CInteriorProxy" => {
                    i = Self::read_module(
                        data,
                        i,
                        CInteriorProxy::SIZE,
                        &mut f.all_interior_proxies,
                        CInteriorProxy::read,
                    )?
                }
                "BoundsStore" => {
                    i = Self::read_module(
                        data,
                        i,
                        BoundsStoreItem::SIZE,
                        &mut f.all_bounds_store_items,
                        BoundsStoreItem::read,
                    )?
                }
                other => {
                    if indates {
                        match CacheFileDate::parse(other) {
                            Some(d) => f.file_dates.push(d),
                            None => log::warn!("cache dat: invalid file date line {other:?}"),
                        }
                    }
                }
            }
            line.clear();
            i += 1;
        }

        f.build_links();
        Ok(f)
    }

    /// Read a binary module whose newline is at `nl`; returns the new loop index
    /// (C#: `i += modlen + 4`, the loop's own `i++` follows).
    fn read_module<T>(
        data: &[u8],
        nl: usize,
        size: usize,
        out: &mut Vec<T>,
        read: fn(&mut DataReader<'_>) -> Result<T>,
    ) -> Result<usize> {
        let mut r = DataReader::new(data);
        r.set_position(nl + 1);
        let modlen = r.u32()? as usize;
        for _ in 0..modlen / size {
            out.push(read(&mut r)?);
        }
        Ok(nl + modlen + 4)
    }

    /// Build the dictionaries and parent/child links (end of C# `Load`).
    fn build_links(&mut self) {
        self.map_node_dict.clear();
        self.root_map_nodes.clear();
        for (i, n) in self.all_map_nodes.iter().enumerate() {
            self.map_node_dict.insert(n.name.0, i);
            if n.parent_name.0 == 0 {
                self.root_map_nodes.push(i);
            }
        }
        for i in 0..self.all_map_nodes.len() {
            let parent = self.all_map_nodes[i].parent_name.0;
            if let Some(&pi) = self.map_node_dict.get(&parent)
                && parent != 0
            {
                self.all_map_nodes[pi].children.push(i);
            }
        }
        self.bounds_store_dict.clear();
        for (i, b) in self.all_bounds_store_items.iter().enumerate() {
            self.bounds_store_dict.insert(b.name.0, i);
        }
        for i in 0..self.all_interior_proxies.len() {
            let parent = self.all_interior_proxies[i].parent.0;
            if let Some(&pi) = self.map_node_dict.get(&parent) {
                self.all_map_nodes[pi].interior_proxies.push(i);
            }
        }
    }

    /// Look up a map node by name hash.
    pub fn map_node(&self, name: u32) -> Option<&MapDataStoreNode> {
        self.map_node_dict
            .get(&name)
            .map(|&i| &self.all_map_nodes[i])
    }

    /// Look up a bounds store item by name hash.
    pub fn bounds_item(&self, name: u32) -> Option<&BoundsStoreItem> {
        self.bounds_store_dict
            .get(&name)
            .map(|&i| &self.all_bounds_store_items[i])
    }

    /// Serialise back to the cache file format (C# `Save`).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = DataWriter::new();
        w.bytes(format!("[VERSION]\n{}\n", self.version).as_bytes());
        while w.len() < HEADER_LEN {
            w.u8(0);
        }
        w.bytes(b"<fileDates>\n");
        for d in &self.file_dates {
            w.bytes(d.to_cache_file_string().as_bytes());
            w.u8(b'\n');
        }
        w.bytes(b"</fileDates>\n");
        w.bytes(b"<module>\nfwMapDataStore\n");
        w.u32((self.all_map_nodes.len() * MapDataStoreNode::SIZE) as u32);
        self.all_map_nodes.iter().for_each(|n| n.write(&mut w));
        w.bytes(b"</module>\n");
        w.bytes(b"<module>\nCInteriorProxy\n");
        w.u32((self.all_interior_proxies.len() * CInteriorProxy::SIZE) as u32);
        self.all_interior_proxies
            .iter()
            .for_each(|n| n.write(&mut w));
        w.bytes(b"</module>\n");
        w.bytes(b"<module>\nBoundsStore\n");
        w.u32((self.all_bounds_store_items.len() * BoundsStoreItem::SIZE) as u32);
        self.all_bounds_store_items
            .iter()
            .for_each(|n| n.write(&mut w));
        w.bytes(b"</module>\n");
        w.into_inner()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: u32, parent: u32) -> MapDataStoreNode {
        MapDataStoreNode {
            name: MetaHash(name),
            parent_name: MetaHash(parent),
            content_flags: 3,
            streaming_extents_min: Vec3::new(-1.0, -2.0, -3.0),
            streaming_extents_max: Vec3::new(1.0, 2.0, 3.0),
            entities_extents_min: Vec3::splat(-0.5),
            entities_extents_max: Vec3::splat(0.5),
            unk1: 1,
            ..Default::default()
        }
    }

    fn sample() -> CacheDatFile {
        CacheDatFile {
            version: "42".into(),
            file_dates: vec![
                CacheFileDate {
                    file_name: MetaHash(2740459947),
                    time_stamp: 130680580712018938,
                    file_id: 8944,
                },
                CacheFileDate {
                    file_name: MetaHash(7),
                    time_stamp: 5,
                    file_id: 0,
                },
            ],
            all_map_nodes: vec![node(10, 0), node(11, 10), node(12, 10), node(13, 999)],
            all_interior_proxies: vec![CInteriorProxy {
                unk01: 4,
                name: MetaHash(77),
                parent: MetaHash(11),
                position: Vec3::new(1.0, 2.0, 3.0),
                orientation: Quat::from_xyzw(0.0, 0.0, 0.5, 0.5),
                unk14: u64::MAX,
                ..Default::default()
            }],
            all_bounds_store_items: vec![BoundsStoreItem {
                name: MetaHash(555),
                min: Vec3::ZERO,
                max: Vec3::ONE,
                layer: 2,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn roundtrip_and_tree() {
        let bytes = sample().to_bytes();
        let f = CacheDatFile::from_bytes(&bytes).unwrap();
        assert_eq!(f.version, "42");
        assert_eq!(f.file_dates.len(), 2);
        assert_eq!(f.file_dates[0].file_id, 8944);
        assert_eq!(f.file_dates[1].to_cache_file_string(), "7 5");
        assert_eq!(f.all_map_nodes.len(), 4);
        assert_eq!(
            f.all_map_nodes[0].streaming_extents_max,
            Vec3::new(1.0, 2.0, 3.0)
        );
        assert_eq!(f.root_map_nodes, vec![0]);
        assert_eq!(f.all_map_nodes[0].children, vec![1, 2]);
        assert_eq!(f.map_node(10).unwrap().content_flags, 3);
        // node 13 has an unknown parent: not a root, attached nowhere
        assert!(f.map_node(13).is_some());
        assert_eq!(f.all_map_nodes[1].interior_proxies, vec![0]);
        assert_eq!(f.all_interior_proxies[0].unk14, u64::MAX);
        assert_eq!(
            f.all_interior_proxies[0].orientation,
            Quat::from_xyzw(0.0, 0.0, 0.5, 0.5)
        );
        assert_eq!(f.bounds_item(555).unwrap().layer, 2);
        assert_eq!(f.to_bytes(), bytes);
    }

    #[test]
    fn truncated_module_is_error() {
        let mut bytes = sample().to_bytes();
        bytes.truncate(bytes.len() - 100);
        assert!(CacheDatFile::from_bytes(&bytes).is_err());
    }

    #[test]
    fn date_parse() {
        let d = CacheFileDate::parse("2740459947 130680580712018938 8944").unwrap();
        assert_eq!(d.file_id, 8944);
        assert!(CacheFileDate::parse("abc").is_none());
    }
}
