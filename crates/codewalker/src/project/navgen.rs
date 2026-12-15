//! Nav mesh generator (`GenerateNavMeshPanel`): ray casts the static collision of an area on a
//! grid, builds polygons from the hits and turns them into `.ynv` files with
//! [`cw_formats::ynv_build::YnvBuilder`].
//!
//! The algorithm follows `GenerateButton_Click` of the C# panel: a downward ray is cast per grid
//! vertex (every 0.5 m, several hits per column), neighbouring hits are connected, marching
//! squares turn the grid into polygons, which are then merged, simplified and split into convex
//! polygons before the builder cuts them into nav mesh cells.

use std::collections::{HashMap, HashSet};

use cw_core::glam::{Mat4, Vec2, Vec3};
use cw_core::{Error, Result};
use cw_formats::YnvFile;
use cw_formats::ynv_build::YnvBuilder;
use cw_resource::bounds::{BoundPolygon, Bounds, BoundsData};
use cw_world::collision::ray_triangle;
use cw_world::{GameFileCache, LoadState};

/// Distance between the vertices of the initial grid.
const DENSITY: f32 = 0.5;

/// A ray hit on the static collision, as `Space.RayIntersect` reports it.
#[derive(Clone, Copy, Debug)]
pub struct NavHit {
    /// World position of the hit.
    pub position: Vec3,
    /// Surface normal.
    pub normal: Vec3,
    /// Distance from the ray origin.
    pub dist: f32,
    /// Bound material type index (`BoundsMaterialType.Index`).
    pub material: u8,
    /// Bound material flags (`BoundMaterial_s.Flags`).
    pub flags: u16,
}

// ---------------------------------------------------------------------------------------------
// generator data

#[derive(Clone, Copy, Debug)]
struct GenVertex {
    position: Vec3,
    normal: Vec3,
    material: u8,
    poly_flags: u16,
    prev_x: i32,
    prev_y: i32,
    next_x: i32,
    next_y: i32,
    comp_prev_x: bool,
    comp_prev_y: bool,
    comp_next_x: bool,
    comp_next_y: bool,
}

#[derive(Clone, Debug)]
struct GenPoly {
    index: usize,
    normal: Vec3,
    material: u8,
    poly_flags: u16,
    vertices: Vec<Vec3>,
    merged: bool,
}

impl GenPoly {
    fn from_vertex(verts: &[Vec3], v: &GenVertex) -> Self {
        Self {
            index: 0,
            normal: v.normal,
            material: v.material,
            poly_flags: v.poly_flags,
            vertices: verts.to_vec(),
            merged: false,
        }
    }

    fn from_poly(verts: Vec<Vec3>, orig: &GenPoly) -> Self {
        Self {
            index: 0,
            normal: orig.normal,
            material: orig.material,
            poly_flags: orig.poly_flags,
            vertices: verts,
            merged: false,
        }
    }

    fn center(&self) -> Vec3 {
        let mut c = Vec3::ZERO;
        if !self.vertices.is_empty() {
            for v in &self.vertices {
                c += *v;
            }
            c /= self.vertices.len() as f32;
        }
        c
    }

    fn find_vertex(&self, v: Vec3) -> i32 {
        self.vertices
            .iter()
            .position(|x| *x == v)
            .map(|i| i as i32)
            .unwrap_or(-1)
    }

    fn remove_vertex(&mut self, v: Vec3) {
        if self.vertices.contains(&v) {
            self.vertices.retain(|x| *x != v);
        }
    }
}

/// Plane from a point and a (not necessarily normalised) normal, like `SharpDX.Plane`.
struct Plane {
    n: Vec3,
    d: f32,
}

impl Plane {
    fn new(point: Vec3, normal: Vec3) -> Self {
        Self {
            n: normal,
            d: -normal.dot(point),
        }
    }

    fn dot_coordinate(&self, v: Vec3) -> f32 {
        self.n.dot(v) + self.d
    }
}

type EdgeKey = [u32; 6];

fn edge_key(a: Vec3, b: Vec3) -> EdgeKey {
    // `+ 0.0` turns -0.0 into 0.0 so equal positions hash equally
    let f = |x: f32| (x + 0.0).to_bits();
    [f(a.x), f(a.y), f(a.z), f(b.x), f(b.y), f(b.z)]
}

#[derive(Clone, Copy, Debug)]
struct GenEdge {
    poly1: Option<usize>,
    poly2: Option<usize>,
    edge_index1: i32,
    edge_index2: i32,
}

#[derive(Default)]
struct EdgeDict(HashMap<EdgeKey, GenEdge>);

impl EdgeDict {
    /// The key under which the edge `v1`-`v2` (in either direction) is stored.
    fn find_key(&self, v1: Vec3, v2: Vec3) -> Option<EdgeKey> {
        let k1 = edge_key(v1, v2);
        if self.0.contains_key(&k1) {
            return Some(k1);
        }
        let k2 = edge_key(v2, v1);
        self.0.contains_key(&k2).then_some(k2)
    }

    fn remove(&mut self, v1: Vec3, v2: Vec3) {
        self.0.remove(&edge_key(v1, v2));
        self.0.remove(&edge_key(v2, v1));
    }

    /// `buildEdgeDict`: register the edges of all polys and set their `index`.
    fn build(polys: &[Option<usize>], arena: &mut [GenPoly]) -> Self {
        let mut d = Self::default();
        for (p, pid) in polys.iter().enumerate() {
            let Some(pid) = *pid else { continue };
            arena[pid].index = p;
            let n = arena[pid].vertices.len();
            for i in 0..n {
                let ip = (i + 1) % n;
                let (va, vb) = (arena[pid].vertices[i], arena[pid].vertices[ip]);
                match d.find_key(va, vb) {
                    Some(k) => {
                        if let Some(e) = d.0.get_mut(&k) {
                            e.poly2 = Some(pid);
                            e.edge_index2 = i as i32;
                        }
                    }
                    None => {
                        d.0.insert(
                            edge_key(va, vb),
                            GenEdge {
                                poly1: Some(pid),
                                poly2: None,
                                edge_index1: i as i32,
                                edge_index2: 0,
                            },
                        );
                    }
                }
            }
        }
        d
    }
}

// ---------------------------------------------------------------------------------------------
// vertex grid

struct VertexGrid {
    vertices: Vec<GenVertex>,
    offsets: Vec<usize>,
    counts: Vec<usize>,
    count_x: usize,
    count_y: usize,
}

impl VertexGrid {
    fn new(count_x: usize, count_y: usize) -> Self {
        Self {
            vertices: Vec::new(),
            offsets: vec![0; count_x * count_y],
            counts: vec![0; count_x * count_y],
            count_x,
            count_y,
        }
    }

    fn cell(&self, x: usize, y: usize) -> usize {
        x * self.count_y + y
    }

    /// Index of the closest vertex in the x,y cell within the Z threshold, or -1.
    fn find_vertex(&self, x: usize, y: usize, z: f32, thresh: f32) -> i32 {
        let c = self.cell(x, y);
        let offset = self.offsets[c];
        let last = offset + self.counts[c];
        let mut minz = f32::MAX;
        let mut mini = -1;
        for (i, v) in (offset..).zip(&self.vertices[offset..last]) {
            let dz = (v.position.z - z).abs();
            if dz < thresh && dz < minz {
                minz = dz;
                mini = i as i32;
            }
        }
        mini
    }

    fn compare_vertex_types(&self, i1: usize, i2: usize) -> bool {
        self.vertices[i1].material == self.vertices[i2].material
            && self.vertices[i1].poly_flags == self.vertices[i2].poly_flags
    }

    fn connect_vertices(&mut self) {
        let connect_thresh = 0.4f32;
        let density = DENSITY;
        for vx in 0..self.count_x {
            for vy in 0..self.count_y {
                let c = self.cell(vx, vy);
                let imin = self.offsets[c];
                let imax = self.counts[c] + imin;
                for i in imin..imax {
                    let vz = self.vertices[i].position.z;
                    let vn = self.vertices[i].normal;
                    let nz = vn.z.max(1e-5);
                    let vxz = vz + (vn.x / nz) * density;
                    let vyz = vz + (vn.y / nz) * density;
                    let prev_x = if vx == 0 {
                        -1
                    } else {
                        self.find_vertex(vx - 1, vy, vxz, connect_thresh)
                    };
                    let prev_y = if vy == 0 {
                        -1
                    } else {
                        self.find_vertex(vx, vy - 1, vyz, connect_thresh)
                    };
                    let comp_prev_x = prev_x >= 0 && self.compare_vertex_types(i, prev_x as usize);
                    let comp_prev_y = prev_y >= 0 && self.compare_vertex_types(i, prev_y as usize);
                    {
                        let v = &mut self.vertices[i];
                        v.prev_x = prev_x;
                        v.prev_y = prev_y;
                        v.comp_prev_x = comp_prev_x;
                        v.comp_prev_y = comp_prev_y;
                    }
                    if prev_x >= 0 {
                        let v = &mut self.vertices[prev_x as usize];
                        v.next_x = i as i32;
                        v.comp_next_x = comp_prev_x;
                    }
                    if prev_y >= 0 {
                        let v = &mut self.vertices[prev_y as usize];
                        v.next_y = i as i32;
                        v.comp_next_y = comp_prev_y;
                    }
                }
            }
        }
    }

    /// `GenPolys2`: marching squares over the connected grid.
    fn gen_polys2(&self) -> Vec<GenPoly> {
        let mut polys: Vec<GenPoly> = Vec::new();
        for vx in 0..self.count_x {
            for vy in 0..self.count_y {
                let c = self.cell(vx, vy);
                let imin = self.offsets[c];
                let imax = self.counts[c] + imin;
                for i in imin..imax {
                    let nidx = self.vertices[i].next_x;
                    let nidy = self.vertices[i].next_y;
                    if nidx < 0 || nidy < 0 {
                        continue;
                    }
                    let mut nidxy = self.vertices[nidx as usize].next_y;
                    let nidyx = self.vertices[nidy as usize].next_x;
                    if nidxy == -1 {
                        if nidyx == -1 {
                            continue;
                        }
                        nidxy = nidyx;
                    }
                    let (nidx, nidy, nidxy) = (nidx as usize, nidy as usize, nidxy as usize);

                    let f0 = self.compare_vertex_types(i, nidx);
                    let f1 = self.compare_vertex_types(nidx, nidxy);
                    let f2 = self.compare_vertex_types(nidy, nidxy);
                    let f3 = self.compare_vertex_types(i, nidy);

                    let v0 = self.vertices[i];
                    let v1 = self.vertices[nidx];
                    let v2 = self.vertices[nidxy];
                    let v3 = self.vertices[nidy];
                    let (p0, p1, p2, p3) = (v0.position, v1.position, v2.position, v3.position);

                    let s0 = (p0 + p1) * 0.5;
                    let s1 = (p1 + p2) * 0.5;
                    let s2 = (p2 + p3) * 0.5;
                    let s3 = (p3 + p0) * 0.5;
                    let sc = (s0 + s2) * 0.5;

                    let id = (if f0 { 8 } else { 0 })
                        + (if f1 { 4 } else { 0 })
                        + (if f2 { 2 } else { 0 })
                        + (if f3 { 1 } else { 0 });
                    let mut add = |verts: &[Vec3], v: &GenVertex| {
                        polys.push(GenPoly::from_vertex(verts, v));
                    };
                    match id {
                        15 => add(&[p0, p1, p2, p3], &v0),
                        3 => {
                            add(&[s0, p1, s1], &v1);
                            add(&[s1, p2, p3, p0, s0], &v2);
                        }
                        5 => {
                            add(&[s0, p1, p2, s2], &v1);
                            add(&[s2, p3, p0, s0], &v3);
                        }
                        6 => {
                            add(&[s0, p1, p2, p3, s3], &v1);
                            add(&[s3, p0, s0], &v0);
                        }
                        9 => {
                            add(&[s1, p2, s2], &v2);
                            add(&[s2, p3, p0, p1, s1], &v3);
                        }
                        10 => {
                            add(&[s1, p2, p3, s3], &v2);
                            add(&[s3, p0, p1, s1], &v0);
                        }
                        12 => {
                            add(&[s2, p3, s3], &v3);
                            add(&[s3, p0, p1, p2, s2], &v0);
                        }
                        1 => {
                            add(&[p0, s0, sc, s2, p3], &v0);
                            add(&[p1, s1, sc, s0], &v1);
                            add(&[p2, s2, sc, s1], &v2);
                        }
                        2 => {
                            add(&[p0, s0, sc, s3], &v0);
                            add(&[p1, s1, sc, s0], &v1);
                            add(&[p2, p3, s3, sc, s1], &v2);
                        }
                        4 => {
                            add(&[p0, s0, sc, s3], &v0);
                            add(&[p1, p2, s2, sc, s0], &v1);
                            add(&[p3, s3, sc, s2], &v3);
                        }
                        8 => {
                            add(&[p0, p1, s1, sc, s3], &v0);
                            add(&[p2, s2, sc, s1], &v2);
                            add(&[p3, s3, sc, s2], &v3);
                        }
                        0 => {
                            add(&[p0, s0, sc, s3], &v0);
                            add(&[p1, s1, sc, s0], &v1);
                            add(&[p2, s2, sc, s1], &v2);
                            add(&[p3, s3, sc, s2], &v3);
                        }
                        _ => {}
                    }
                }
            }
        }
        polys
    }
}

// ---------------------------------------------------------------------------------------------
// convexify helpers (the closures of the C# method)

fn get_angle(poly: &GenPoly, i1: i32, i2: i32) -> f32 {
    let e = poly.vertices[i2 as usize] - poly.vertices[i1 as usize];
    (e.y as f64).atan2(e.x as f64) as f32
}

fn get_angle_diff(a1: f32, a2: f32) -> f32 {
    let mut d = a2 - a1;
    if (d as f64) > std::f64::consts::PI {
        d -= (std::f64::consts::PI * 2.0) as f32;
    }
    if (d as f64) < -std::f64::consts::PI {
        d += (std::f64::consts::PI * 2.0) as f32;
    }
    d
}

fn find_inflection(poly: &GenPoly, starti: i32) -> i32 {
    let vcnt = poly.vertices.len() as i32;
    if vcnt == 0 {
        return -1;
    }
    let mut i0 = starti % vcnt;
    let mut i1 = (i0 + 1) % vcnt;
    let mut angl0 = get_angle(poly, i0, i1);
    let mut curangl = angl0;
    for i in (starti + 1)..=vcnt {
        i0 = i % vcnt;
        i1 = (i0 + 1) % vcnt;
        angl0 = get_angle(poly, i0, i1);
        if get_angle_diff(curangl, angl0) < 0.0 {
            return i0;
        }
        curangl = angl0;
    }
    -1
}

fn find_intersection(poly: &GenPoly, i0: i32, i1: i32) -> i32 {
    let vcnt = poly.vertices.len() as i32;
    let v0 = poly.vertices[i0 as usize];
    let v1 = poly.vertices[i1 as usize];
    let minx0 = v0.x.min(v1.x);
    let miny0 = v0.y.min(v1.y);
    let maxx0 = v0.x.max(v1.x);
    let maxy0 = v0.y.max(v1.y);
    for i in 1..vcnt {
        let i2 = (i + i0) % vcnt;
        let i3 = (i2 + 1) % vcnt;
        if i3 == i1 {
            break;
        }
        let v2 = poly.vertices[i2 as usize];
        let v3 = poly.vertices[i3 as usize];
        if v0 == v2 || v0 == v3 || v1 == v2 || v1 == v3 {
            continue;
        }
        let a1 = v1.y - v0.y;
        let b1 = v0.x - v1.x;
        let c1 = a1 * v0.x + b1 * v0.y;
        let a2 = v3.y - v2.y;
        let b2 = v2.x - v3.x;
        let c2 = a2 * v2.x + b2 * v2.y;
        let delta = a1 * b2 - a2 * b1;
        if delta != 0.0 {
            let deltai = 1.0 / delta;
            let vix = (b2 * c1 - b1 * c2) * deltai;
            let viy = (a1 * c2 - a2 * c1) * deltai;
            let minx1 = v2.x.min(v3.x);
            let miny1 = v2.y.min(v3.y);
            let maxx1 = v2.x.max(v3.x);
            let maxy1 = v2.y.max(v3.y);
            if vix >= minx0
                && vix >= minx1
                && vix <= maxx0
                && vix <= maxx1
                && viy >= miny0
                && viy >= miny1
                && viy <= maxy0
                && viy <= maxy1
            {
                return i2;
            }
        }
    }
    -1
}

fn find_convex_split(poly: &GenPoly, starti: i32) -> i32 {
    let vcnt = poly.vertices.len() as i32;

    // step backwards to find a valid split
    let mut i0 = starti - 1;
    if i0 < 0 {
        i0 += vcnt;
    }
    let mut curangl = get_angle(poly, i0, starti);
    let mut prevangl = curangl;
    let mut iok = starti - 2;
    if iok < 0 {
        iok += vcnt;
    }
    let mut anyok = false;
    let mut i = -2;
    while i >= -vcnt {
        let mut i1 = i + starti;
        if i1 < 0 {
            i1 += vcnt;
        }
        let angl0 = get_angle(poly, starti, i1);
        if get_angle_diff(curangl, angl0) < 0.0 {
            break;
        }
        let i2 = (i1 + 1) % vcnt;
        let angl1 = get_angle(poly, i1, i2);
        if get_angle_diff(angl0, angl1) < 0.0 {
            break;
        }
        let angl2 = get_angle(poly, i1, i2);
        if get_angle_diff(angl2, prevangl) < 0.0 {
            break;
        }
        if find_intersection(poly, starti, i1) >= 0 {
            break;
        }
        prevangl = angl2;
        anyok = true;
        iok = i1;
        i -= 1;
    }
    if anyok {
        return iok;
    }

    // couldn't split by stepping backwards... so try split by stepping forwards
    i0 = (starti + 1) % vcnt;
    curangl = get_angle(poly, starti, i0);
    prevangl = curangl;
    iok = (starti + 2) % vcnt;
    for i in 2..=vcnt {
        let i1 = (i + starti) % vcnt;
        let angl0 = get_angle(poly, i1, starti);
        if get_angle_diff(angl0, curangl) < 0.0 {
            break;
        }
        let mut i2 = i1 - 1;
        if i2 < 0 {
            i2 += vcnt;
        }
        let angl1 = get_angle(poly, i2, i1);
        if get_angle_diff(angl1, angl0) < 0.0 {
            break;
        }
        let angl2 = get_angle(poly, i2, i1);
        if get_angle_diff(prevangl, angl2) < 0.0 {
            break;
        }
        if find_intersection(poly, i1, starti) >= 0 {
            break;
        }
        prevangl = angl2;
        anyok = true;
        iok = i1;
    }
    if anyok {
        return iok | 0x4000_0000; // flag: polys got switched
    }
    -1
}

// ---------------------------------------------------------------------------------------------
// the generator

/// Generate nav meshes of the XY box `min`..`max` with an arbitrary ray caster. `cast` receives a
/// ray origin (the ray points straight down) and a maximum distance and returns the closest hit.
/// `zmax` is the top of the collision of the area (rays start at `zmax + 1`); `zmin` is only the
/// bottom, kept for symmetry with the C# code. Returns `(file name, ynv)` per nav mesh cell.
pub fn generate_with(
    min: Vec2,
    max: Vec2,
    zmin: f32,
    zmax: f32,
    cast: &mut dyn FnMut(Vec3, f32) -> Option<NavHit>,
    status: &dyn Fn(String),
) -> Result<Vec<(String, YnvFile)>> {
    let _ = zmin;
    if min == max {
        return Err(Error::invalid(
            "no valid area was specified: min and max must form a box",
        ));
    }
    let count_xy = (max - min) / DENSITY;
    let count_x = (count_xy.x as i32 + 1).max(1) as usize;
    let count_y = (count_xy.y as i32 + 1).max(1) as usize;

    let mut hit_test_count = 0usize;
    let mut hit_count = 0usize;

    // ray-cast each XY vertex position, and find the height and surface; continue casting down
    // to find more surfaces
    status("Processing...".into());
    let mut grid = VertexGrid::new(count_x, count_y);
    for vx in 0..count_x {
        for vy in 0..count_y {
            let c = grid.cell(vx, vy);
            grid.offsets[c] = grid.vertices.len();
            let mut cur = 0usize;
            let mut origin = Vec3::new(
                min.x + vx as f32 * DENSITY,
                min.y + vy as f32 * DENSITY,
                zmax + 1.0,
            );
            let mut hit = cast(origin, f32::MAX);
            hit_test_count += 1;
            while let Some(h) = hit {
                if h.dist > 0.0 {
                    hit_count += 1;
                    grid.vertices.push(GenVertex {
                        position: h.position,
                        normal: h.normal,
                        material: h.material,
                        poly_flags: h.flags,
                        prev_x: -1,
                        prev_y: -1,
                        next_x: -1,
                        next_y: -1,
                        comp_prev_x: false,
                        comp_prev_y: false,
                        comp_next_x: false,
                        comp_next_y: false,
                    });
                    cur += 1;
                    if cur > 15 {
                        break; // too many hits
                    }
                }
                // continue down until no more hits, stepping by 3 m
                origin.z = h.position.z - 3.0;
                hit = cast(origin, f32::MAX);
            }
            grid.counts[c] = cur;
        }
    }

    grid.connect_vertices();

    // all polys live in an arena, `polys` lists them (None = removed)
    let mut arena: Vec<GenPoly> = grid.gen_polys2();
    let mut polys: Vec<Option<usize>> = (0..arena.len()).map(Some).collect();

    // try merge generated polys into bigger ones, while keeping convex
    status("Building edge dictionary...".into());
    let mut dict = EdgeDict::build(&polys, &mut arena);

    status("Merging polygons...".into());
    let plthresh = 0.3f32; // threshold for plane dist test
    let dpthresh = 0.75f32; // threshold for plane normals test
    let dthresh = 6.0f32; // absolute distance thresh
    let mut p = 0;
    while p < polys.len() {
        let cur = p;
        p += 1;
        let Some(pid) = polys[cur] else { continue };
        if arena[pid].merged {
            continue;
        }
        let verts = arena[pid].vertices.clone();
        let p1cnt = verts.len();
        if p1cnt < 3 {
            continue;
        }
        let (pnormal, pmaterial, pflags) = (
            arena[pid].normal,
            arena[pid].material,
            arena[pid].poly_flags,
        );
        let vplane = Plane::new(verts[0], pnormal);
        let polycenter = arena[pid].center();

        for i in 0..p1cnt {
            let ip = (i + 1) % p1cnt;
            let eind1 = i as i32;
            let Some(key) = dict.find_key(verts[i], verts[ip]) else {
                continue;
            };
            let edge = dict.0[&key];
            let mut poly2 = edge.poly1;
            let mut eind2 = edge.edge_index1;
            if poly2 == Some(pid) {
                poly2 = edge.poly2;
                eind2 = edge.edge_index2;
            }
            let Some(p2id) = poly2 else { continue };
            if p2id == pid {
                continue; // can't merge with itself! redundant edges/verts
            }
            if arena[p2id].merged {
                continue;
            }
            if pmaterial != arena[p2id].material {
                continue;
            }
            if pflags != arena[p2id].poly_flags {
                continue;
            }

            let poly2center = arena[p2id].center();
            let npdist = vplane.dot_coordinate(poly2center).abs();
            if npdist > plthresh {
                continue;
            }
            let dpval = pnormal.dot(arena[p2id].normal);
            if dpval < dpthresh {
                continue;
            }
            let dist = (polycenter - poly2center).length();
            if dist > dthresh {
                continue;
            }

            // if we got here, can merge these 2 polys
            let v2s = arena[p2id].vertices.clone();
            let p2cnt = v2s.len() as i32;
            let l2beg = (eind2 + 2) % p2cnt;
            let mut l2end = eind2;
            if l2end < l2beg {
                l2end += p2cnt;
            }
            let l1beg = eind1 + 2;
            if l1beg > p1cnt as i32 {
                l2end -= 1; // don't add the first vertex again in this case
            }
            let mut newverts: Vec<Vec3> = Vec::new();
            for j in 0..=eind1 {
                newverts.push(verts[j as usize]);
            }
            for j in l2beg..=l2end {
                newverts.push(v2s[(j % p2cnt) as usize]);
            }
            for j in l1beg..p1cnt as i32 {
                newverts.push(verts[j as usize]);
            }

            // remove redundant edges
            let mut varr = newverts;
            let mut newverts: Vec<Vec3> = Vec::new();
            let mut remredun = true;
            while remredun {
                remredun = false;
                newverts.clear();
                let n = varr.len() as i32;
                let mut j = 0i32;
                while j < n {
                    let j0 = if j - 1 < 0 { j - 1 + n } else { j - 1 };
                    let j2 = (j + 1) % n;
                    let (v0, v1, v2) = (varr[j0 as usize], varr[j as usize], varr[j2 as usize]);
                    if v0 == v2 {
                        if j2 > j {
                            j = j2;
                        } else {
                            if j == n - 1 {
                                newverts.pop();
                            }
                            j = n;
                        }
                        remredun = true;
                    } else {
                        newverts.push(v1);
                    }
                    j += 1;
                }
                varr = newverts.clone();
            }

            let mut newpoly = GenPoly::from_poly(newverts, &arena[pid]);
            newpoly.index = polys.len();
            let nid = arena.len();
            let nverts = newpoly.vertices.clone();
            arena.push(newpoly);
            polys.push(Some(nid));

            // update the edges of the new poly
            let nn = nverts.len();
            for j in 0..nn {
                let jp = (j + 1) % nn;
                let Some(k) = dict.find_key(nverts[j], nverts[jp]) else {
                    continue;
                };
                let Some(t) = dict.0.get_mut(&k) else {
                    continue;
                };
                let j = j as i32;
                if t.poly1 == Some(pid) {
                    t.poly1 = Some(nid);
                    t.edge_index1 = j;
                }
                if t.poly2 == Some(pid) {
                    t.poly2 = Some(nid);
                    t.edge_index2 = j;
                }
                if t.poly1 == Some(p2id) {
                    t.poly1 = Some(nid);
                    t.edge_index1 = j;
                }
                if t.poly2 == Some(p2id) {
                    t.poly2 = Some(nid);
                    t.edge_index2 = j;
                }
            }

            polys[cur] = None;
            let p2index = arena[p2id].index;
            if p2index < polys.len() {
                polys[p2index] = None;
            }
            arena[pid].merged = true;
            arena[p2id].merged = true;
            break; // don't do more than 1 merge at a time
        }
    }

    polys = polys
        .iter()
        .copied()
        .filter(|p| p.is_some_and(|id| !arena[id].merged))
        .collect();

    status("Merging edges...".into());
    dict = EdgeDict::build(&polys, &mut arena);
    let dpthresh1 = 0.5f32;
    let dpthresh2 = 0.7f32; // try preserve shape more when not attached
    for pid in polys.iter().flatten().copied().collect::<Vec<_>>() {
        if arena[pid].vertices.len() < 5 {
            continue;
        }
        let mut i = 1usize;
        while i < arena[pid].vertices.len() {
            let len = arena[pid].vertices.len();
            let ni = i - 1;
            let (vert0, verti) = (arena[pid].vertices[ni], arena[pid].vertices[i]);
            let Some(k0) = dict.find_key(vert0, verti) else {
                i += 1;
                continue;
            };
            let edge0 = dict.0[&k0];
            let poly0 = if edge0.poly1 != Some(pid) {
                edge0.poly1
            } else {
                edge0.poly2
            };

            let ip = (i + 1) % len;
            let ip2 = (i + 2) % len;
            let vert1 = arena[pid].vertices[ip];
            let vert2 = arena[pid].vertices[ip2];
            let Some(k1) = dict.find_key(verti, vert1) else {
                i += 1;
                continue;
            };
            let edge1 = dict.0[&k1];
            let poly1 = if edge1.poly1 != Some(pid) {
                edge1.poly1
            } else {
                edge1.poly2
            };
            let dp = (verti - vert0).normalize().dot((vert2 - verti).normalize());
            let dp2 = (verti - vert0).normalize().dot((vert1 - verti).normalize());
            let usedpthresh = if poly0.is_none() || poly0 == Some(pid) {
                dpthresh2
            } else {
                dpthresh1
            };
            if poly0 != poly1 || dp < usedpthresh || dp2 < -0.05 {
                i += 1;
                continue;
            }
            if let Some(p0) = poly0
                && arena[p0].vertices.len() < 5
            {
                i += 1;
                continue;
            }

            // remove the relevant vertex from both polys, and start again for this poly
            arena[pid].remove_vertex(verti);
            if let Some(p0) = poly0 {
                arena[p0].remove_vertex(verti);
            }

            dict.remove(vert0, verti);
            dict.remove(verti, vert1);

            let edge = GenEdge {
                poly1: Some(pid),
                poly2: poly0,
                edge_index1: (i - 1) as i32,
                edge_index2: poly0.map(|p0| arena[p0].find_vertex(vert0)).unwrap_or(-1),
            };
            dict.0.insert(edge_key(vert0, vert1), edge);

            i = 1;
            if arena[pid].vertices.len() < 5 {
                break;
            }
        }
    }

    status("Convexifying polygons...".into());
    let mut merged_polys: Vec<usize> = Vec::new();
    for pid in polys.iter().flatten().copied().collect::<Vec<_>>() {
        let mut infi = find_inflection(&arena[pid], 0);
        let mut infi1 = infi;
        let mut guard = 0usize;
        while infi >= 0 {
            guard += 1;
            if guard > 10_000 {
                break; // safety net, the C# loop is unbounded
            }
            let convi = find_convex_split(&arena[pid], infi);
            if convi >= 0 {
                let flag = 0x4000_0000;
                let reversed = (convi & flag) == flag;
                let mut convi = convi & 0x3FFF_FFFF;

                // make a new poly, starting at convi and ending at the inflection
                let vcnt = arena[pid].vertices.len() as i32;
                let mut endi = infi;
                if endi < convi {
                    endi += vcnt;
                }
                let mut varr1 = Vec::new();
                for i in convi..=endi {
                    varr1.push(arena[pid].vertices[(i % vcnt) as usize]);
                }
                // the remaining vertices of the current poly
                if convi < endi {
                    convi += vcnt;
                }
                let mut varr2 = Vec::new();
                for i in endi..=convi {
                    varr2.push(arena[pid].vertices[(i % vcnt) as usize]);
                }

                let newpoly = GenPoly::from_poly(
                    if reversed {
                        varr2.clone()
                    } else {
                        varr1.clone()
                    },
                    &arena[pid],
                );
                let nid = arena.len();
                arena.push(newpoly);
                merged_polys.push(nid);
                arena[pid].vertices = if reversed { varr1 } else { varr2 };

                infi = find_inflection(&arena[pid], 0);
                infi1 = infi;
            } else {
                // couldn't split at this inflection point, move on to the next
                let infi2 = find_inflection(&arena[pid], infi);
                infi = if infi2 != infi1 { infi2 } else { -1 };
            }
        }
        merged_polys.push(pid);
    }
    let final_polys = merged_polys;
    let new_count = final_polys.len();

    status("Building YNVs...".into());
    let mut builder = YnvBuilder::new();
    for pid in &final_polys {
        let poly = &arena[*pid];
        let Some(bi) = builder.add_poly(poly.vertices.clone()) else {
            continue;
        };
        let raw = &mut builder.polys[bi].raw;
        // B02_IsFootpath
        if poly.material == 1 {
            raw.poly_flags0 |= 4;
        } else {
            raw.poly_flags0 &= !4;
        }
        // B18_IsRoad (material types 4, 5, 6 are roads, the C# only flags 4)
        if poly.material == 4 {
            raw.poly_flags1 |= 1024;
        } else {
            raw.poly_flags1 &= !1024;
        }
    }
    let ynvs = builder.build()?;

    let stats = format!(
        "{} hit tests, {} hits, {} new polys",
        hit_test_count, hit_count, new_count
    );
    status(format!("Process complete. {stats}"));
    Ok(ynvs)
}

// ---------------------------------------------------------------------------------------------
// cache backed wrapper

#[derive(Clone, Copy)]
struct NavTri {
    v: [Vec3; 3],
    material: u8,
    flags: u16,
}

/// Triangulate a bound keeping the material type and flags per triangle (same traversal as
/// `cw_world::collision::collect_collision_tris`).
fn collect_tris(b: &Bounds, m: Mat4, out: &mut Vec<NavTri>) {
    match &b.data {
        BoundsData::Composite(c) => {
            for ch in c.children.iter().flatten() {
                collect_tris(ch, m * ch.transform, out);
            }
        }
        BoundsData::Geometry(_) | BoundsData::Bvh(_) => {
            let Some(g) = b.geometry() else { return };
            let mut tri_count = 0;
            for (i, poly) in g.polygons.iter().enumerate() {
                if let BoundPolygon::Triangle(t) = poly {
                    tri_count += 1;
                    let idx = [t.vert_index(0), t.vert_index(1), t.vert_index(2)];
                    if idx.iter().any(|&k| k >= g.vertices.len()) {
                        continue;
                    }
                    let mat = g.material(i);
                    out.push(NavTri {
                        v: [
                            m.transform_point3(g.vertex_pos(idx[0] as i32)),
                            m.transform_point3(g.vertex_pos(idx[1] as i32)),
                            m.transform_point3(g.vertex_pos(idx[2] as i32)),
                        ],
                        material: mat.material_type(),
                        flags: mat.flags(),
                    });
                }
            }
            // primitive polygons (spheres, boxes ...) are approximated by their triangles
            if g.polygons
                .iter()
                .any(|p| !matches!(p, BoundPolygon::Triangle(_)))
            {
                for t in b.to_triangles().into_iter().skip(tri_count) {
                    out.push(NavTri {
                        v: t.map(|p| m.transform_point3(p)),
                        material: 0,
                        flags: 0,
                    });
                }
            }
        }
        _ => {
            for t in b.to_triangles() {
                out.push(NavTri {
                    v: t.map(|p| m.transform_point3(p)),
                    material: 0,
                    flags: 0,
                });
            }
        }
    }
}

/// Size of the cells of the triangle lookup grid.
const ACCEL_CELL: f32 = 4.0;

/// 2D XY grid over the generated area that lists the triangles overlapping each cell.
struct TriGrid {
    tris: Vec<NavTri>,
    min: Vec2,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
}

impl TriGrid {
    fn new(min: Vec2, max: Vec2, tris: Vec<NavTri>) -> Self {
        let nx = (((max.x - min.x) / ACCEL_CELL).ceil() as usize).max(1);
        let ny = (((max.y - min.y) / ACCEL_CELL).ceil() as usize).max(1);
        let mut cells: Vec<Vec<u32>> = vec![Vec::new(); nx * ny];
        let to_cell = |v: f32, lo: f32, n: usize| -> Option<usize> {
            let c = ((v - lo) / ACCEL_CELL).floor();
            if c.is_nan() {
                return None;
            }
            Some((c.max(0.0) as usize).min(n - 1))
        };
        let mut kept = Vec::with_capacity(tris.len());
        for t in tris {
            let lo = t.v[0].min(t.v[1]).min(t.v[2]);
            let hi = t.v[0].max(t.v[1]).max(t.v[2]);
            // outside the area (a margin of one cell covers rays on the border)
            if hi.x < min.x - 0.01
                || lo.x > max.x + 0.01
                || hi.y < min.y - 0.01
                || lo.y > max.y + 0.01
            {
                continue;
            }
            let (Some(x0), Some(x1), Some(y0), Some(y1)) = (
                to_cell(lo.x, min.x, nx),
                to_cell(hi.x, min.x, nx),
                to_cell(lo.y, min.y, ny),
                to_cell(hi.y, min.y, ny),
            ) else {
                continue;
            };
            let id = kept.len() as u32;
            kept.push(t);
            for x in x0..=x1 {
                for y in y0..=y1 {
                    cells[x * ny + y].push(id);
                }
            }
        }
        Self {
            tris: kept,
            min,
            nx,
            ny,
            cells,
        }
    }

    /// Closest hit of a downward ray.
    fn cast(&self, origin: Vec3, max_dist: f32) -> Option<NavHit> {
        let cx = ((origin.x - self.min.x) / ACCEL_CELL).floor();
        let cy = ((origin.y - self.min.y) / ACCEL_CELL).floor();
        if cx.is_nan() || cy.is_nan() {
            return None;
        }
        let cx = (cx.max(0.0) as usize).min(self.nx - 1);
        let cy = (cy.max(0.0) as usize).min(self.ny - 1);
        let dir = Vec3::new(0.0, 0.0, -1.0);
        let mut best: Option<(f32, usize)> = None;
        for &ti in &self.cells[cx * self.ny + cy] {
            let t = &self.tris[ti as usize];
            if let Some(d) = ray_triangle(origin, dir, t.v[0], t.v[1], t.v[2])
                && d <= max_dist
                && best.is_none_or(|(b, _)| d < b)
            {
                best = Some((d, ti as usize));
            }
        }
        best.map(|(d, ti)| {
            let t = &self.tris[ti];
            let normal = (t.v[1] - t.v[0]).cross(t.v[2] - t.v[0]).normalize_or_zero();
            NavHit {
                position: origin + dir * d,
                normal,
                dist: d,
                material: t.material,
                flags: t.flags,
            }
        })
    }
}

/// Generate the nav meshes of the XY box `min`..`max` from the game's static collision
/// (bounds store layer 0, the low byte of the stored layer value), loading ybns on the calling thread. Returns `(file name without
/// extension, ynv)` per navmesh cell. `status` receives progress text.
pub fn generate_navmesh(
    cache: &GameFileCache,
    min: Vec2,
    max: Vec2,
    status: &dyn Fn(String),
) -> Result<Vec<(String, YnvFile)>> {
    if min == max {
        return Err(Error::invalid(
            "no valid area was specified: min and max must form a box",
        ));
    }
    status("Loading YBNs...".into());

    // bounds store items overlapping the area (collision layer 0 only)
    let idx = cache.index();
    let mut names: Vec<u32> = Vec::new();
    let mut seen = HashSet::new();
    for cf in &idx.cache_files {
        for b in &cf.all_bounds_store_items {
            if b.layer & 0xFF == 0
                && b.min.x <= max.x
                && b.max.x >= min.x
                && b.min.y <= max.y
                && b.max.y >= min.y
                && seen.insert(b.name.0)
            {
                names.push(b.name.0);
            }
        }
    }

    // load the ybns, find the min/max Z and gather the triangles
    let mut zmin = 0.0f32;
    let mut zmax = 0.0f32;
    let mut tris: Vec<NavTri> = Vec::new();
    status(format!(
        "Found {} bounds store items ({} cache files)",
        names.len(),
        idx.cache_files.len()
    ));
    for h in names {
        let bounds = match cache.load_ybn(h) {
            LoadState::Loaded(b) => b,
            _ => continue, // ybn not found
        };
        zmin = zmin.min(bounds.box_min.z);
        zmax = zmax.max(bounds.box_max.z);
        collect_tris(&bounds, Mat4::IDENTITY, &mut tris);
    }
    status(format!(
        "Collected {} collision triangles, z {zmin}..{zmax}",
        tris.len()
    ));
    let grid = TriGrid::new(min, max, tris);
    generate_with(
        min,
        max,
        zmin,
        zmax,
        &mut |origin, max_dist| grid.cast(origin, max_dist),
        status,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up_hit(origin: Vec3, z: f32, material: u8) -> NavHit {
        NavHit {
            position: Vec3::new(origin.x, origin.y, z),
            normal: Vec3::Z,
            dist: origin.z - z,
            material,
            flags: 0,
        }
    }

    fn round_trip(ynvs: &[(String, YnvFile)]) -> usize {
        let mut total = 0;
        for (name, y) in ynvs {
            assert!(name.starts_with("navmesh["), "{name}");
            let bytes = y.to_resource_bytes().expect("write ynv");
            let raw = cw_resource::builder::parse_rsc7(&bytes).expect("rsc7");
            let back = YnvFile::from_resource(&raw).expect("parse ynv");
            assert_eq!(back.polys.len(), y.polys.len(), "{name}");
            total += back.polys.len();
        }
        total
    }

    #[test]
    fn flat_plane_generates_polys() {
        // a 20x20 m plane at z=10 straddling a nav cell border (x=0 / y=0)
        let mut cast = |o: Vec3, _m: f32| {
            let inside = o.x >= -10.0 && o.x <= 10.0 && o.y >= -10.0 && o.y <= 10.0;
            (inside && o.z > 10.0).then(|| up_hit(o, 10.0, 0))
        };
        let msgs = std::cell::RefCell::new(Vec::new());
        let status = |s: String| msgs.borrow_mut().push(s);
        let ynvs = generate_with(
            Vec2::new(-10.0, -10.0),
            Vec2::new(10.0, 10.0),
            0.0,
            10.0,
            &mut cast,
            &status,
        )
        .expect("generate");
        assert!(!ynvs.is_empty());
        let total = round_trip(&ynvs);
        assert!(total > 0);
        for (_, y) in &ynvs {
            for p in &y.polys {
                for v in &p.vertices {
                    assert!((v.z - 10.0).abs() < 0.1, "vertex off the plane: {v}");
                }
            }
        }
        let last = msgs.borrow().last().cloned().unwrap_or_default();
        assert!(
            last.starts_with("Process complete. 1681 hit tests, 1681 hits, "),
            "{last}"
        );
    }

    #[test]
    fn plane_with_raised_block_and_materials() {
        // plane z=10 (footpath) with a 6x6 block of road material whose top is at z=12
        let mut cast = |o: Vec3, _m: f32| {
            let inside = o.x >= 100.0 && o.x <= 120.0 && o.y >= 100.0 && o.y <= 120.0;
            if !inside {
                return None;
            }
            let on_block = o.x >= 105.0 && o.x <= 111.0 && o.y >= 105.0 && o.y <= 111.0;
            if on_block && o.z > 12.0 {
                return Some(up_hit(o, 12.0, 4));
            }
            (o.z > 10.0).then(|| up_hit(o, 10.0, 1))
        };
        let ynvs = generate_with(
            Vec2::new(100.0, 100.0),
            Vec2::new(120.0, 120.0),
            0.0,
            12.0,
            &mut cast,
            &|_| {},
        )
        .expect("generate");
        let total = round_trip(&ynvs);
        assert!(total > 0);
        let mut footpath = 0;
        let mut road = 0;
        for (_, y) in &ynvs {
            for p in &y.polys {
                if p.raw.poly_flags0 & 4 != 0 {
                    footpath += 1;
                }
                if p.raw.is_road() {
                    road += 1;
                }
                for v in &p.vertices {
                    assert!(v.z >= 9.9 && v.z <= 12.1, "z out of range: {v}");
                }
            }
        }
        assert!(footpath > 0 && road > 0, "footpath {footpath} road {road}");
    }

    #[test]
    fn empty_area_gives_no_ynvs() {
        let mut cast = |_o: Vec3, _m: f32| None;
        let ynvs = generate_with(
            Vec2::new(0.0, 0.0),
            Vec2::new(5.0, 5.0),
            0.0,
            0.0,
            &mut cast,
            &|_| {},
        )
        .expect("generate");
        assert!(ynvs.is_empty());
    }

    /// Needs the game: `GTA_FOLDER=... cargo test --release -p codewalker --bin codewalker navgen -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs GTA_FOLDER"]
    fn real_game_legion_square() {
        use std::sync::Arc;
        let Ok(folder) = std::env::var("GTA_FOLDER") else {
            eprintln!("GTA_FOLDER not set");
            return;
        };
        let out_dir = std::env::var("NAVGEN_OUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("cw_navgen_out"));
        std::fs::create_dir_all(&out_dir).expect("out dir");

        cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf = Arc::new(
            cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init"),
        );
        let cache = Arc::new(cw_world::GameFileCache::new(rpf, Default::default()));
        cache.init(|_| {});

        let t0 = std::time::Instant::now();
        let last = std::sync::Mutex::new(String::new());
        let ynvs = generate_navmesh(
            &cache,
            Vec2::new(160.0, -960.0),
            Vec2::new(200.0, -920.0),
            &|s| {
                eprintln!("status: {s}");
                if let Ok(mut l) = last.lock() {
                    *l = s;
                }
            },
        )
        .expect("generate");
        let elapsed = t0.elapsed();

        let mut total = 0;
        for (name, y) in &ynvs {
            let bytes = y.to_resource_bytes().expect("write");
            std::fs::write(out_dir.join(format!("{name}.ynv")), &bytes).expect("save");
            let raw = cw_resource::builder::parse_rsc7(&bytes).expect("rsc7");
            let back = YnvFile::from_resource(&raw).expect("parse");
            assert_eq!(back.polys.len(), y.polys.len());
            eprintln!("{name}: {} polys, {} bytes", back.polys.len(), bytes.len());
            total += back.polys.len();
        }
        eprintln!(
            "{} ynvs, {total} polys in {:.2?}; {}",
            ynvs.len(),
            elapsed,
            last.lock().map(|l| l.clone()).unwrap_or_default()
        );
        assert!(total > 0);
    }
}
