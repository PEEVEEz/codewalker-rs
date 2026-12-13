//! Building new `.ynv` files from polygons (port of CodeWalker's `YnvBuilder` and the
//! `SpaceNavGrid` it uses, plus `NavMesh.SetDefaults` and `YnvFile.UpdateContentFlags`).
//!
//! Add polygons (anticlockwise vertex order) with [`YnvBuilder::add_poly`], optionally with
//! edges joining other builder polygons, then call [`YnvBuilder::build`]: polygons that cross the
//! 150 m navmesh cell borders are split and every polygon is assigned to the `.ynv` of its cell.

use std::collections::HashMap;

use cw_core::glam::{Vec3, Vec4};

use crate::ynv::{
    NavMesh, NavMeshEdge, NavMeshEdgePart, NavMeshFlags, NavMeshPoly, NavMeshSector, YnvEdge,
    YnvFile, YnvPoly,
};

/// Navmesh cell size (`SpaceNavGrid.CellSize`).
pub const NAV_CELL_SIZE: f32 = 150.0;
/// Cells per axis.
pub const NAV_CELL_COUNT: i32 = 100;
/// World position of cell (0, 0).
pub const NAV_CORNER: f32 = -6000.0;

/// `SpaceNavGrid.GetCellPos`: cell of a position (clamped to the grid).
pub fn nav_cell_pos(p: Vec3) -> (i32, i32) {
    let x = ((p.x - NAV_CORNER) / NAV_CELL_SIZE) as i32;
    let y = ((p.y - NAV_CORNER) / NAV_CELL_SIZE) as i32;
    (
        x.clamp(0, NAV_CELL_COUNT - 1),
        y.clamp(0, NAV_CELL_COUNT - 1),
    )
}

/// `SpaceNavGrid.GetCellRel`: position in cell units.
pub fn nav_cell_rel(p: Vec3) -> Vec3 {
    (p - Vec3::new(NAV_CORNER, NAV_CORNER, 0.0)) / NAV_CELL_SIZE
}

/// `SpaceNavGrid.GetCellMin`.
pub fn nav_cell_min(x: i32, y: i32) -> Vec3 {
    Vec3::new(
        NAV_CORNER + x as f32 * NAV_CELL_SIZE,
        NAV_CORNER + y as f32 * NAV_CELL_SIZE,
        0.0,
    )
}

/// File name (without extension) of the navmesh of a cell: `navmesh[x*3][y*3]`.
pub fn nav_cell_name(x: i32, y: i32) -> String {
    format!("navmesh[{}][{}]", x * 3, y * 3)
}

impl NavMesh {
    /// `NavMesh.SetDefaults`.
    pub fn set_defaults(&mut self, vehicle: bool) {
        self.version_unk1 = 0x0001_0011;
        self.version_unk2 = if vehicle { 0 } else { 0x85CB_3561 };
        self.transform = cw_core::glam::Mat4::IDENTITY;
    }
}

impl YnvFile {
    /// `YnvFile.UpdateContentFlags`.
    pub fn update_content_flags(&mut self, vehicle: bool) {
        let mut f = 0u32;
        if !self.polys.is_empty() {
            f |= NavMeshFlags::POLYGONS;
        }
        if !self.portals.is_empty() {
            f |= NavMeshFlags::PORTALS;
        }
        if vehicle {
            f |= NavMeshFlags::VEHICLE;
        } else {
            f |= NavMeshFlags::UNKNOWN8;
        }
        self.nav.content_flags = NavMeshFlags(f);
    }

    /// An empty navmesh for the cell containing `pos` (`ProjectForm.NewYnv` uses the builder's
    /// layout: area id `x + y * 100`, 150 m square sector tree root).
    pub fn new_for_cell(pos: Vec3) -> (String, YnvFile) {
        let (x, y) = nav_cell_pos(pos);
        let mut f = YnvFile::default();
        f.nav.set_defaults(false);
        f.nav.area_id = (x + y * NAV_CELL_COUNT) as u32;
        f.nav.aabb_size = Vec3::new(NAV_CELL_SIZE, NAV_CELL_SIZE, 0.0);
        let min = nav_cell_min(x, y);
        let max = min + Vec3::new(NAV_CELL_SIZE, NAV_CELL_SIZE, 0.0);
        f.nav.sector_tree = Some(NavMeshSector {
            aabb_min: Vec4::new(min.x, min.y, min.z, 0.0),
            aabb_max: Vec4::new(max.x, max.y, max.z, 0.0),
            ..Default::default()
        });
        f.update_content_flags(false);
        (nav_cell_name(x, y), f)
    }

    /// Grow the height range of the navmesh (`AABBSize.Z` and the sector tree root's z) so
    /// every polygon vertex fits; vertices are quantised relative to it. The range is only
    /// changed when a vertex lies outside it. Returns true when it changed.
    pub fn fit_height_range(&mut self) -> bool {
        let Some(s) = &mut self.nav.sector_tree else {
            return false;
        };
        let (mut zmin, mut zmax) = (s.aabb_min.z, s.aabb_min.z + self.nav.aabb_size.z);
        let (z0, z1) = (zmin, zmax);
        for p in &self.polys {
            for v in &p.vertices {
                zmin = zmin.min(v.z);
                zmax = zmax.max(v.z);
            }
        }
        if zmin == z0 && zmax == z1 {
            return false;
        }
        s.aabb_min.z = zmin;
        s.aabb_max.z = zmax;
        self.nav.aabb_size.z = zmax - zmin;
        true
    }
}

/// An edge of a builder polygon: the polygon on the other side (builder index), or none.
#[derive(Clone, Copy, Debug, Default)]
pub struct BuildEdge {
    /// Raw flags (poly ids / area indices are filled in by the builder).
    pub raw: NavMeshEdge,
    /// Adjacent builder polygon (`YnvEdge.Poly1` / `Poly2`, which the builder keeps equal).
    pub poly: Option<usize>,
}

/// A polygon given to the builder.
#[derive(Clone, Debug, Default)]
pub struct BuildPoly {
    /// Raw flags (`B02_IsFootpath`, `B18_IsRoad`, ...).
    pub raw: NavMeshPoly,
    /// Corners, anticlockwise.
    pub vertices: Vec<Vec3>,
    /// One edge per vertex (edge `i` joins vertex `i` and `i + 1`), or empty.
    pub edges: Vec<BuildEdge>,
}

#[derive(Clone, Copy)]
struct PolySplit {
    new1: usize,
    new2: usize,
    split1: usize,
    split2: usize,
}

/// `YnvBuilder`.
#[derive(Default)]
pub struct YnvBuilder {
    /// The polygons (`PolyList`).
    pub polys: Vec<BuildPoly>,
}

fn xy_equal(a: Vec3, b: Vec3) -> bool {
    a.x == b.x && a.y == b.y
}

fn split_pos(a: Vec3, b: Vec3, xaxis: bool) -> Vec3 {
    let ca = nav_cell_rel(a);
    let cb = nav_cell_rel(b);
    let fa = if xaxis { ca.x } else { ca.y };
    let fb = if xaxis { cb.x } else { cb.y };
    let f = if fb > fa {
        let ib = fb.floor();
        (ib - fa) / (fb - fa)
    } else {
        let ia = fa.floor();
        (fa - ia) / (fa - fb)
    };
    a + (b - a) * f.clamp(0.0, 1.0)
}

fn nearest(arena: &[BuildPoly], s: &PolySplit, v: Vec3) -> usize {
    let d = |p: usize| {
        arena[p]
            .vertices
            .iter()
            .map(|x| (v - *x).length_squared())
            .fold(f32::MAX, f32::min)
    };
    if arena[s.new1].vertices.is_empty() {
        return s.new2;
    }
    if arena[s.new2].vertices.is_empty() {
        return s.new1;
    }
    let l1 = d(s.new1);
    if l1 == 0.0 {
        return s.new1;
    }
    let l2 = d(s.new2);
    if l2 == 0.0 {
        return s.new2;
    }
    if l1 <= l2 { s.new1 } else { s.new2 }
}

impl YnvBuilder {
    /// New empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// `AddPoly`: returns the polygon's builder index, or `None` for fewer than 3 vertices.
    pub fn add_poly(&mut self, verts: Vec<Vec3>) -> Option<usize> {
        if verts.len() < 3 {
            return None;
        }
        self.polys.push(BuildPoly {
            raw: NavMeshPoly {
                area_id: 0x3FFF,
                ..Default::default()
            },
            vertices: verts,
            edges: Vec::new(),
        });
        Some(self.polys.len() - 1)
    }

    /// `SplitPolys`: split the polygons crossing cell borders along one axis. `arena` holds all
    /// polygons ever created (edges refer to arena indices); `list` the current set.
    fn split_polys(arena: &mut Vec<BuildPoly>, list: &[usize], xaxis: bool) -> Vec<usize> {
        let mut out = Vec::new();
        let mut splits: HashMap<usize, PolySplit> = HashMap::new();
        for &pi in list {
            let verts = arena[pi].vertices.clone();
            if verts.len() < 3 {
                continue;
            }
            let mut gprev = nav_cell_pos(verts[0]);
            let (mut split1, mut split2) = (0usize, 0usize);
            for (i, v) in verts.iter().enumerate().skip(1) {
                let g = nav_cell_pos(*v);
                let (g1, g2) = if xaxis {
                    (g.0, gprev.0)
                } else {
                    (g.1, gprev.1)
                };
                if g1 != g2 {
                    if split1 == 0 {
                        split1 = i;
                    } else {
                        split2 = i;
                        break;
                    }
                }
                gprev = g;
            }
            if split1 == 0 {
                out.push(pi);
                continue;
            }
            let split2beg = if split2 > 0 {
                split2 - 1
            } else {
                verts.len() - 1
            };
            let split2end = split2beg + 1;
            let sv11 = verts[split1 - 1];
            let sv12 = verts[split1];
            let sv21 = verts[split2beg];
            let sv22 = verts[split2]; // split2 == 0 wraps to the first vertex
            let sp1 = split_pos(sv11, sv12, xaxis);
            let sp2 = split_pos(sv21, sv22, xaxis);
            let valid = !(xy_equal(sp1, sp2)
                || xy_equal(sp1, sv11)
                || xy_equal(sp1, sv12)
                || xy_equal(sp2, sv21)
                || xy_equal(sp2, sv22));
            if !valid {
                out.push(pi);
                continue;
            }
            let mut v1: Vec<Vec3> = verts[..split1].to_vec();
            v1.push(sp1);
            v1.push(sp2);
            v1.extend_from_slice(&verts[split2end.min(verts.len())..]);
            let mut v2 = vec![sp1];
            v2.extend_from_slice(&verts[split1..split2end]);
            v2.push(sp2);
            let raw = arena[pi].raw;
            arena.push(BuildPoly {
                raw,
                vertices: v1,
                edges: Vec::new(),
            });
            let n1 = arena.len() - 1;
            arena.push(BuildPoly {
                raw,
                vertices: v2,
                edges: Vec::new(),
            });
            let n2 = arena.len() - 1;
            splits.insert(
                pi,
                PolySplit {
                    new1: n1,
                    new2: n2,
                    split1,
                    split2: split2end,
                },
            );
            out.push(n1);
            out.push(n2);
        }

        // new edges for the split polygons
        let keys: Vec<usize> = splits.keys().copied().collect();
        for orig in keys {
            let s = splits[&orig];
            let edges = arena[orig].edges.clone();
            let verts = arena[orig].vertices.clone();
            let ec = edges.len();
            if ec == 0 || ec != verts.len() {
                continue;
            }
            let split1beg = s.split1 - 1;
            let split1end = s.split1;
            let split2beg = s.split2 - 1;
            let split2end = s.split2;
            let se1 = edges[split1beg];
            let se2 = edges[split2beg];
            let sp1 = se1.poly.and_then(|p| splits.get(&p).copied());
            let sp2 = se2.poly.and_then(|p| splits.get(&p).copied());
            let other = |sp: &PolySplit, p: usize| if p == sp.new1 { sp.new2 } else { sp.new1 };
            let (sp1a, sp1b) = match &sp1 {
                Some(sp) => {
                    let a = nearest(arena, sp, verts[split1beg]);
                    (Some(a), Some(other(sp, a)))
                }
                None => (se1.poly, se1.poly),
            };
            let (sp2a, sp2b) = match &sp2 {
                Some(sp) => {
                    let b = nearest(arena, sp, verts[split2beg]);
                    (Some(other(sp, b)), Some(b))
                }
                None => (se2.poly, se2.poly),
            };
            let mk = |e: BuildEdge, p: Option<usize>| BuildEdge {
                raw: e.raw,
                poly: p,
            };
            let mut e1: Vec<BuildEdge> = edges[..split1beg].to_vec();
            e1.push(mk(se1, sp1a));
            e1.push(mk(se1, Some(s.new2)));
            e1.push(mk(se2, sp2a));
            e1.extend_from_slice(&edges[split2end.min(ec)..]);
            let mut e2 = vec![mk(se1, sp1b)];
            e2.extend_from_slice(&edges[split1end..split2beg]);
            e2.push(mk(se2, sp2b));
            e2.push(mk(se1, Some(s.new1)));
            arena[s.new1].edges = e1;
            arena[s.new2].edges = e2;
        }

        // untouched edges that joined split polygons
        for &pi in &out {
            if arena[pi].edges.len() != arena[pi].vertices.len() {
                continue;
            }
            for i in 0..arena[pi].edges.len() {
                let Some(p) = arena[pi].edges[i].poly else {
                    continue;
                };
                if let Some(s) = splits.get(&p).copied() {
                    let v = arena[pi].vertices[i];
                    arena[pi].edges[i].poly = Some(nearest(arena, &s, v));
                }
            }
        }
        out
    }

    /// `Build(false)`: split, assign to cells and finalize. Returns `(file name without
    /// extension, ynv)` per generated cell; the files have their structures built
    /// ([`YnvFile::build_structs`]) so they can be saved or shown directly.
    pub fn build(self) -> cw_core::Result<Vec<(String, YnvFile)>> {
        let mut arena = self.polys;
        let list: Vec<usize> = (0..arena.len()).collect();
        let sx = Self::split_polys(&mut arena, &list, true);
        let sy = Self::split_polys(&mut arena, &sx, false);

        // AddPolysIntoGrid
        let mut cells: Vec<((i32, i32), Vec<usize>)> = Vec::new();
        let mut cell_of: HashMap<usize, (u32, usize)> = HashMap::new(); // arena -> (area, index)
        for &pi in &sy {
            let p = &arena[pi];
            let c = p.vertices.iter().copied().sum::<Vec3>() / p.vertices.len().max(1) as f32;
            let cell = nav_cell_pos(c);
            let ci = match cells.iter().position(|(k, _)| *k == cell) {
                Some(i) => i,
                None => {
                    cells.push((cell, Vec::new()));
                    cells.len() - 1
                }
            };
            let area = (cell.0 + cell.1 * NAV_CELL_COUNT) as u32;
            cell_of.insert(pi, (area, cells[ci].1.len()));
            cells[ci].1.push(pi);
        }

        let mut out = Vec::new();
        for ((cx, cy), polys) in cells {
            let area = (cx + cy * NAV_CELL_COUNT) as u32;
            let (name, mut ynv) = YnvFile::new_for_cell(nav_cell_min(cx, cy));
            // FinalizeYnvs: z range
            let mut zmin = f32::MAX;
            let mut zmax = f32::MIN;
            for &pi in &polys {
                for v in &arena[pi].vertices {
                    zmin = zmin.min(v.z);
                    zmax = zmax.max(v.z);
                }
            }
            if zmin > zmax {
                zmin = 0.0;
                zmax = 0.0;
            }
            ynv.nav.aabb_size.z = zmax - zmin;
            if let Some(s) = &mut ynv.nav.sector_tree {
                s.aabb_min.z = zmin;
                s.aabb_max.z = zmax;
            }
            for (index, &pi) in polys.iter().enumerate() {
                let bp = &arena[pi];
                let mut raw = bp.raw;
                raw.area_id = area as u16;
                let mut border = false;
                let mut edges = Vec::with_capacity(bp.edges.len());
                for e in &bp.edges {
                    let mut raw_e = e.raw;
                    let (a, id) = match e.poly.and_then(|p| cell_of.get(&p)) {
                        Some(&(a, id)) => (a, id as u32),
                        None => (0x3FFF, 0x3FFF),
                    };
                    let set_id = |p: &mut NavMeshEdgePart| {
                        p.0 = (p.0 & !(0x3FFF << 5)) | ((id & 0x3FFF) << 5);
                    };
                    set_id(&mut raw_e.poly1);
                    set_id(&mut raw_e.poly2);
                    if e.poly.is_some() && a != area && a != 0x3FFF {
                        // crash without this (YnvBuilder.FinalizeYnvs)
                        raw_e.poly1.0 &= !(0x3 << 19);
                        raw_e.poly2.0 &= !(0x3 << 19);
                        raw_e.poly2.0 = (raw_e.poly2.0 & !(0x7FF << 21)) | (4 << 21);
                        border = true;
                    }
                    edges.push(YnvEdge {
                        raw: raw_e,
                        area_id1: a,
                        area_id2: a,
                    });
                }
                if border {
                    raw.poly_flags1 |= 2048;
                } else {
                    raw.poly_flags1 &= !2048;
                }
                let position =
                    bp.vertices.iter().copied().sum::<Vec3>() / bp.vertices.len().max(1) as f32;
                ynv.polys.push(YnvPoly {
                    raw,
                    index,
                    position,
                    indices: Vec::new(),
                    vertices: bp.vertices.clone(),
                    edges,
                    portal_links: Vec::new(),
                });
            }
            ynv.update_content_flags(false);
            ynv.build_structs()?;
            out.push((name, ynv));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_math() {
        assert_eq!(nav_cell_pos(Vec3::new(-6000.0, -6000.0, 0.0)), (0, 0));
        assert_eq!(nav_cell_pos(Vec3::new(0.0, 0.0, 0.0)), (40, 40));
        assert_eq!(nav_cell_name(40, 41), "navmesh[120][123]");
    }

    #[test]
    fn builds_and_splits_across_cells() {
        // a quad straddling the x border at 0 (cells 39 / 40)
        let mut b = YnvBuilder::new();
        let i = b
            .add_poly(vec![
                Vec3::new(-10.0, 10.0, 5.0),
                Vec3::new(-10.0, 0.0, 5.0),
                Vec3::new(10.0, 0.0, 6.0),
                Vec3::new(10.0, 10.0, 6.0),
            ])
            .unwrap();
        b.polys[i].raw.poly_flags0 |= 4; // footpath
        b.add_poly(vec![
            Vec3::new(20.0, 20.0, 1.0),
            Vec3::new(30.0, 20.0, 1.0),
            Vec3::new(25.0, 30.0, 2.0),
        ])
        .unwrap();
        let ynvs = b.build().unwrap();
        assert_eq!(ynvs.len(), 2);
        let total: usize = ynvs.iter().map(|(_, y)| y.polys.len()).sum();
        assert_eq!(total, 3);
        for (name, y) in &ynvs {
            assert!(name.starts_with("navmesh["));
            assert!(y.nav.content_flags.has(NavMeshFlags::POLYGONS));
            // write and parse back
            let bytes = y.to_resource_bytes().unwrap();
            let raw = cw_rpf_free_parse(&bytes);
            let back = YnvFile::from_resource(&raw).unwrap();
            assert_eq!(back.polys.len(), y.polys.len());
            assert_eq!(back.area_id(), y.area_id());
            for (a, p) in back.polys.iter().zip(&y.polys) {
                assert_eq!(a.vertices.len(), p.vertices.len());
                for (va, vp) in a.vertices.iter().zip(&p.vertices) {
                    assert!((*va - *vp).length() < 0.05, "{va} {vp}");
                }
                assert_eq!(a.raw.poly_flags0 & 4, p.raw.poly_flags0 & 4);
            }
        }
    }

    fn cw_rpf_free_parse(bytes: &[u8]) -> cw_core::RawResource {
        cw_resource::builder::parse_rsc7(bytes).unwrap()
    }
}
