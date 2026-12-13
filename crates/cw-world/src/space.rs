//! Spatial lookups of `Space.cs`: map data store, path node grid and navmesh grid.

use std::sync::Arc;

use cw_core::glam::{Vec2, Vec3};
use cw_core::joaat;
use cw_formats::cachedat::MapDataStoreNode;

const GRID_CELLS: usize = 128;

/// Spatial index over map data nodes (CodeWalker's `SpaceMapDataStore` quadtree). Point queries
/// test the streaming extents on XY, box queries test the entity extents, like the original.
#[derive(Clone, Debug, Default)]
pub struct MapDataStore {
    nodes: Vec<Arc<MapDataStoreNode>>,
    min: Vec2,
    cell: Vec2,
    cells: Vec<Vec<u32>>,
    /// Items covering a big part of the world.
    global: Vec<u32>,
}

impl MapDataStore {
    /// Build the index.
    pub fn new(nodes: Vec<Arc<MapDataStoreNode>>) -> Self {
        let mut min = Vec2::splat(f32::MAX);
        let mut max = Vec2::splat(f32::MIN);
        for n in &nodes {
            let (a, b) = (n.streaming_extents_min, n.streaming_extents_max);
            if !(a.is_finite() && b.is_finite()) {
                continue;
            }
            min = min.min(a.truncate().min(b.truncate()));
            max = max.max(a.truncate().max(b.truncate()));
        }
        if nodes.is_empty() || min.x > max.x {
            return Self {
                nodes,
                ..Default::default()
            };
        }
        let size = (max - min).max(Vec2::splat(1.0));
        let cell = size / GRID_CELLS as f32;
        let mut s = Self {
            nodes,
            min,
            cell,
            cells: vec![Vec::new(); GRID_CELLS * GRID_CELLS],
            global: Vec::new(),
        };
        for i in 0..s.nodes.len() {
            let (a, b) = (
                s.nodes[i].streaming_extents_min,
                s.nodes[i].streaming_extents_max,
            );
            if !(a.is_finite() && b.is_finite()) {
                continue;
            }
            let (x0, y0) = s.cell_of(a.truncate().min(b.truncate()));
            let (x1, y1) = s.cell_of(a.truncate().max(b.truncate()));
            let count = (x1 - x0 + 1) * (y1 - y0 + 1);
            if count > GRID_CELLS * GRID_CELLS / 4 {
                s.global.push(i as u32);
                continue;
            }
            for y in y0..=y1 {
                for x in x0..=x1 {
                    s.cells[y * GRID_CELLS + x].push(i as u32);
                }
            }
        }
        s
    }

    fn cell_of(&self, p: Vec2) -> (usize, usize) {
        let c = ((p - self.min) / self.cell).floor();
        (
            (c.x.max(0.0) as usize).min(GRID_CELLS - 1),
            (c.y.max(0.0) as usize).min(GRID_CELLS - 1),
        )
    }

    /// All nodes.
    pub fn nodes(&self) -> &[Arc<MapDataStoreNode>] {
        &self.nodes
    }

    /// Nodes whose streaming extents contain the point (XY).
    pub fn at_point(&self, p: Vec3) -> Vec<Arc<MapDataStoreNode>> {
        let mut out = Vec::new();
        let inside = |n: &MapDataStoreNode| {
            p.x >= n.streaming_extents_min.x
                && p.x <= n.streaming_extents_max.x
                && p.y >= n.streaming_extents_min.y
                && p.y <= n.streaming_extents_max.y
        };
        for &i in &self.global {
            if inside(&self.nodes[i as usize]) {
                out.push(self.nodes[i as usize].clone());
            }
        }
        if !self.cells.is_empty() {
            let (x, y) = self.cell_of(p.truncate());
            for &i in &self.cells[y * GRID_CELLS + x] {
                if inside(&self.nodes[i as usize]) {
                    out.push(self.nodes[i as usize].clone());
                }
            }
        }
        out
    }

    /// Nodes whose entity extents overlap the box.
    pub fn in_box(&self, bmin: Vec3, bmax: Vec3) -> Vec<Arc<MapDataStoreNode>> {
        self.nodes
            .iter()
            .filter(|n| {
                n.entities_extents_min.x <= bmax.x
                    && n.entities_extents_max.x >= bmin.x
                    && n.entities_extents_min.y <= bmax.y
                    && n.entities_extents_max.y >= bmin.y
                    && n.entities_extents_min.z <= bmax.z
                    && n.entities_extents_max.z >= bmin.z
            })
            .cloned()
            .collect()
    }
}

/// `SpaceNodeGrid`: path node files `nodes{ID}.ynd`, 32x32 cells of 512 units from -8192.
pub struct NodeGrid;

impl NodeGrid {
    /// Cells per axis.
    pub const CELL_COUNT: i32 = 32;
    /// Cell size.
    pub const CELL_SIZE: f32 = 512.0;
    /// World coordinate of the grid corner.
    pub const CORNER: f32 = -8192.0;

    /// Cell coordinates of a world position (clamped to the grid).
    pub fn cell_of(p: Vec3) -> (i32, i32) {
        let f = |v: f32| {
            (((v - Self::CORNER) / Self::CELL_SIZE).floor() as i32).clamp(0, Self::CELL_COUNT - 1)
        };
        (f(p.x), f(p.y))
    }

    /// File ID of a cell (`y * 32 + x`).
    pub fn cell_id(x: i32, y: i32) -> i32 {
        y * Self::CELL_COUNT + x
    }

    /// File name hash (`joaat("nodes{ID}")`) of a cell.
    pub fn file_hash(x: i32, y: i32) -> u32 {
        joaat(&format!("nodes{}", Self::cell_id(x, y)))
    }

    /// Cells within `range` cells of the position.
    pub fn cells_around(p: Vec3, range: i32) -> Vec<(i32, i32)> {
        let (cx, cy) = Self::cell_of(p);
        let mut v = Vec::new();
        for y in (cy - range).max(0)..=(cy + range).min(Self::CELL_COUNT - 1) {
            for x in (cx - range).max(0)..=(cx + range).min(Self::CELL_COUNT - 1) {
                v.push((x, y));
            }
        }
        v
    }
}

/// `SpaceNavGrid`: navmesh files `navmesh[x*3][y*3].ynv`, 100x100 cells of 150 units from -6000.
pub struct NavGrid;

impl NavGrid {
    /// Cells per axis.
    pub const CELL_COUNT: i32 = 100;
    /// Cell size.
    pub const CELL_SIZE: f32 = 150.0;
    /// World coordinate of the grid corner.
    pub const CORNER: f32 = -6000.0;

    /// Cell coordinates of a world position (clamped to the grid).
    pub fn cell_of(p: Vec3) -> (i32, i32) {
        let f = |v: f32| {
            (((v - Self::CORNER) / Self::CELL_SIZE).floor() as i32).clamp(0, Self::CELL_COUNT - 1)
        };
        (f(p.x), f(p.y))
    }

    /// File name hash of a cell.
    pub fn file_hash(x: i32, y: i32) -> u32 {
        joaat(&format!("navmesh[{}][{}]", x * 3, y * 3))
    }

    /// Cells within `range` cells of the position.
    pub fn cells_around(p: Vec3, range: i32) -> Vec<(i32, i32)> {
        let (cx, cy) = Self::cell_of(p);
        let mut v = Vec::new();
        for y in (cy - range).max(0)..=(cy + range).min(Self::CELL_COUNT - 1) {
            for x in (cx - range).max(0)..=(cx + range).min(Self::CELL_COUNT - 1) {
                v.push((x, y));
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: u32, min: Vec3, max: Vec3) -> Arc<MapDataStoreNode> {
        Arc::new(MapDataStoreNode {
            name: name.into(),
            streaming_extents_min: min,
            streaming_extents_max: max,
            entities_extents_min: min,
            entities_extents_max: max,
            ..Default::default()
        })
    }

    #[test]
    fn point_and_box_queries() {
        let store = MapDataStore::new(vec![
            node(1, Vec3::new(0.0, 0.0, 0.0), Vec3::new(100.0, 100.0, 50.0)),
            node(
                2,
                Vec3::new(1000.0, 1000.0, 0.0),
                Vec3::new(1100.0, 1100.0, 50.0),
            ),
            node(
                3,
                Vec3::new(-5000.0, -5000.0, 0.0),
                Vec3::new(5000.0, 5000.0, 50.0),
            ),
        ]);
        let mut hits: Vec<u32> = store
            .at_point(Vec3::new(50.0, 50.0, 10.0))
            .iter()
            .map(|n| n.name.0)
            .collect();
        hits.sort();
        assert_eq!(hits, vec![1, 3]);
        let hits: Vec<u32> = store
            .at_point(Vec3::new(1050.0, 1050.0, 0.0))
            .iter()
            .map(|n| n.name.0)
            .collect();
        assert!(hits.contains(&2) && hits.contains(&3));
        assert_eq!(
            store
                .in_box(Vec3::new(990.0, 990.0, 0.0), Vec3::new(995.0, 995.0, 1.0))
                .len(),
            1
        );
    }

    #[test]
    fn grids() {
        assert_eq!(NodeGrid::cell_of(Vec3::new(-8192.0, -8192.0, 0.0)), (0, 0));
        assert_eq!(NodeGrid::cell_id(3, 2), 67);
        assert_eq!(NodeGrid::file_hash(3, 2), joaat("nodes67"));
        assert_eq!(NavGrid::cell_of(Vec3::new(0.0, 0.0, 0.0)), (40, 40));
        assert_eq!(NavGrid::file_hash(1, 2), joaat("navmesh[3][6]"));
    }
}
