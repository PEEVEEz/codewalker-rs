//! Distant lights files (`distantlights.dat`, `distantlights_hd.dat`, port of `DistantLightsFile.cs`).
//!
//! Big-endian: a header (node count, path count), three per-cell tables, the node array
//! (three `i16` each) and the path array. The cell grid is 32x32 cells of 512 units for the HD
//! file and 16x16 cells of 1024 units otherwise; cells start at -8192.

use cw_core::glam::{Vec2, Vec3};
use cw_core::{DataReader, Endian, Error, Result};

/// One light node (C# `DistantLightsNode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DistantLightsNode {
    /// X.
    pub x: i16,
    /// Y.
    pub y: i16,
    /// Z.
    pub z: i16,
}

impl DistantLightsNode {
    /// The node as a vector.
    pub fn vector(&self) -> Vec3 {
        Vec3::new(self.x as f32, self.y as f32, self.z as f32)
    }
}

/// A run of nodes with a bounding rectangle (C# `DistantLightsPath`).
#[derive(Clone, Debug, Default)]
pub struct DistantLightsPath {
    /// Centre X.
    pub center_x: i16,
    /// Centre Y.
    pub center_y: i16,
    /// Size X.
    pub size_x: u16,
    /// Size Y.
    pub size_y: u16,
    /// Index of the first node in the node array.
    pub node_index: u16,
    /// Number of nodes.
    pub node_count: u16,
    /// Unknown (HD only).
    pub short7: u16,
    /// Unknown (HD only).
    pub short8: u16,
    /// Unknown (HD only).
    pub float1: f32,
    /// Unknown byte 1.
    pub byte1: u8,
    /// Unknown byte 2.
    pub byte2: u8,
    /// Unknown byte 3 (HD only).
    pub byte3: u8,
    /// Unknown byte 4 (HD only).
    pub byte4: u8,
}

/// A grid cell with the indices of its paths.
#[derive(Clone, Debug, Default)]
pub struct DistantLightsCell {
    /// Cell index (`x * grid_size + y`).
    pub index: u32,
    /// Cell column.
    pub cell_x: u32,
    /// Cell row.
    pub cell_y: u32,
    /// Minimum corner in world space.
    pub cell_min: Vec2,
    /// Maximum corner in world space.
    pub cell_max: Vec2,
    /// Indices into [`DistantLightsFile::paths`] (first list).
    pub paths1: Vec<usize>,
    /// Indices into [`DistantLightsFile::paths`] (second list).
    pub paths2: Vec<usize>,
}

/// A loaded distant lights file.
#[derive(Clone, Debug)]
pub struct DistantLightsFile {
    /// High detail variant (`*_hd.dat`).
    pub hd: bool,
    /// Grid size (cells per side).
    pub grid_size: u32,
    /// Cell size in world units.
    pub cell_size: u32,
    /// Number of cells.
    pub cell_count: u32,
    /// Index of the first path of each cell.
    pub path_indices: Vec<u32>,
    /// Number of paths in the first list of each cell.
    pub path_counts1: Vec<u32>,
    /// Number of paths in the second list of each cell.
    pub path_counts2: Vec<u32>,
    /// All nodes.
    pub nodes: Vec<DistantLightsNode>,
    /// All paths.
    pub paths: Vec<DistantLightsPath>,
    /// Cells built from the tables.
    pub cells: Vec<DistantLightsCell>,
}

impl DistantLightsFile {
    /// Parse a file. `hd` selects the HD layout (`entry name ends with _hd.dat`).
    pub fn from_bytes(data: &[u8], hd: bool) -> Result<Self> {
        let (grid_size, cell_size, cell_count) = if hd { (32, 512, 1024) } else { (16, 1024, 256) };
        let mut r = DataReader::with_endian(data, Endian::Big);
        let node_count = r.u32()? as usize;
        let path_count = r.u32()? as usize;
        // sanity: tables + nodes + paths must fit the file
        let need =
            8 + cell_count as usize * 12 + node_count * 6 + path_count * if hd { 20 } else { 14 };
        if need > data.len() {
            return Err(Error::Eof {
                offset: data.len() as u64,
                needed: need - data.len(),
                len: data.len(),
            });
        }
        let table = |r: &mut DataReader<'_>| -> Result<Vec<u32>> {
            (0..cell_count).map(|_| r.u32()).collect()
        };
        let path_indices = table(&mut r)?;
        let path_counts1 = table(&mut r)?;
        let path_counts2 = table(&mut r)?;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            nodes.push(DistantLightsNode {
                x: r.i16()?,
                y: r.i16()?,
                z: r.i16()?,
            });
        }
        let mut paths = Vec::with_capacity(path_count);
        for _ in 0..path_count {
            let mut p = DistantLightsPath {
                center_x: r.i16()?,
                center_y: r.i16()?,
                size_x: r.u16()?,
                size_y: r.u16()?,
                node_index: r.u16()?,
                node_count: r.u16()?,
                ..Default::default()
            };
            if hd {
                p.short7 = r.u16()?;
                p.short8 = r.u16()?;
                p.float1 = r.f32()?;
                p.byte1 = r.u8()?;
                p.byte2 = r.u8()?;
                p.byte3 = r.u8()?;
                p.byte4 = r.u8()?;
            } else {
                p.byte1 = r.u8()?;
                p.byte2 = r.u8()?;
            }
            paths.push(p);
        }
        let mut cells = Vec::with_capacity(cell_count as usize);
        for x in 0..grid_size {
            for y in 0..grid_size {
                let i = (x * grid_size + y) as usize;
                let first = path_indices[i] as usize;
                let (c1, c2) = (path_counts1[i] as usize, path_counts2[i] as usize);
                let min = Vec2::new(x as f32, y as f32) * cell_size as f32 - 8192.0;
                let in_range = |a: usize, n: usize| -> Vec<usize> {
                    (a..a + n).filter(|&k| k < paths.len()).collect()
                };
                cells.push(DistantLightsCell {
                    index: i as u32,
                    cell_x: x,
                    cell_y: y,
                    cell_min: min,
                    cell_max: min + Vec2::splat(cell_size as f32),
                    paths1: in_range(first, c1),
                    paths2: in_range(first + c1, c2),
                });
            }
        }
        Ok(Self {
            hd,
            grid_size,
            cell_size,
            cell_count,
            path_indices,
            path_counts1,
            path_counts2,
            nodes,
            paths,
            cells,
        })
    }

    /// The nodes of a path.
    pub fn path_nodes(&self, p: &DistantLightsPath) -> &[DistantLightsNode] {
        let a = (p.node_index as usize).min(self.nodes.len());
        let b = (a + p.node_count as usize).min(self.nodes.len());
        &self.nodes[a..b]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_small_synthetic_file() {
        let mut b = Vec::new();
        b.extend_from_slice(&2u32.to_be_bytes()); // nodes
        b.extend_from_slice(&1u32.to_be_bytes()); // paths
        for _ in 0..256u32 {
            b.extend_from_slice(&0u32.to_be_bytes());
        }
        for i in 0..256u32 {
            b.extend_from_slice(&(if i == 5 { 1u32 } else { 0 }).to_be_bytes());
        }
        for _ in 0..256u32 {
            b.extend_from_slice(&0u32.to_be_bytes());
        }
        for v in [10i16, -20, 30, 11, -21, 31] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        for v in [1i16, 2] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        for v in [3u16, 4, 0, 2] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&[7, 8]);
        let f = DistantLightsFile::from_bytes(&b, false).unwrap();
        assert_eq!(f.nodes.len(), 2);
        assert_eq!(f.nodes[0].vector(), Vec3::new(10.0, -20.0, 30.0));
        assert_eq!(f.paths[0].byte2, 8);
        assert_eq!(f.cells[5].paths1, vec![0]);
        assert_eq!(f.path_nodes(&f.paths[0]).len(), 2);
        assert!(DistantLightsFile::from_bytes(&b[..50], false).is_err());
    }
}
