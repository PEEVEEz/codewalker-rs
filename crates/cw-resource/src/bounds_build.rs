//! Geometry processing behind CodeWalker's bound saving and XML import: BVH builder
//! (`BVHBuilder`), octants, shrunk vertices, material and edge rebuilding, triangle areas.
//!
//! These are ports of the `Calculate*` / `Build*` / `Update*` methods of `BoundGeometry`,
//! `BoundBVH` and `BoundComposite` in `Bounds.cs`. The C# methods mutate the bound in place;
//! here they are free functions over [`Bounds`] (the geometry needs the bound's `transform`,
//! `margin` and box, just like the C# polygon helpers go through `Owner.GetVertexPos`).

use std::collections::HashMap;

use cw_core::glam::{Mat4, Vec3, Vec4};

use crate::base::Aabb;
use crate::bounds::*;

/// SharpDX `MathUtil.ZeroTolerance`.
const ZERO_TOLERANCE: f32 = 1e-6;

// ---------------------------------------------------------------------------------------------
// SharpDX math helpers
// ---------------------------------------------------------------------------------------------

/// C# `(short)f` (unchecked): truncation through `int`, `0` for NaN/overflow like x64 `cvttss2si`.
pub(crate) fn cs_short(f: f32) -> i16 {
    if !f.is_finite() || f.abs() >= 2_147_483_648.0 {
        return 0;
    }
    (f as i32) as i16
}

/// Quantise a vertex component (`BoundVertex_s(Vector3)`), clamped to +-32767. CodeWalker
/// truncates; this port rounds to nearest so that parse -> write is stable (see module docs of
/// `bounds_write`).
pub(crate) fn quantize(v: f32) -> i16 {
    if v.is_nan() {
        return 0;
    }
    v.clamp(-32767.0, 32767.0).round() as i16
}

/// `Vector3.Normalize` (SharpDX): zero length vectors stay unchanged.
pub(crate) fn normalize(v: Vec3) -> Vec3 {
    let len = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    if len.abs() < ZERO_TOLERANCE {
        return v;
    }
    let inv = 1.0 / len;
    Vec3::new(v.x * inv, v.y * inv, v.z * inv)
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}

fn length(v: Vec3) -> f32 {
    (v.x * v.x + v.y * v.y + v.z * v.z).sqrt()
}

fn length_sq(v: Vec3) -> f32 {
    v.x * v.x + v.y * v.y + v.z * v.z
}

/// `Vector3.Transform(v, m).XYZ()`: row vector times the SharpDX matrix (stored here as glam
/// columns, so `M(i+1)(j+1) = a[i][j]`).
pub(crate) fn transform_xyz(m: &Mat4, v: Vec3) -> Vec3 {
    let a = m.to_cols_array_2d();
    Vec3::new(
        v.x * a[0][0] + v.y * a[1][0] + v.z * a[2][0] + a[3][0],
        v.x * a[0][1] + v.y * a[1][1] + v.z * a[2][1] + a[3][1],
        v.x * a[0][2] + v.y * a[1][2] + v.z * a[2][2] + a[3][2],
    )
}

/// `Vector3.TransformCoordinate` (with the perspective divide).
fn transform_coordinate(m: &Mat4, v: Vec3) -> Vec3 {
    let a = m.to_cols_array_2d();
    let x = v.x * a[0][0] + v.y * a[1][0] + v.z * a[2][0] + a[3][0];
    let y = v.x * a[0][1] + v.y * a[1][1] + v.z * a[2][1] + a[3][1];
    let z = v.x * a[0][2] + v.y * a[1][2] + v.z * a[2][2] + a[3][2];
    let w = 1.0 / (v.x * a[0][3] + v.y * a[1][3] + v.z * a[2][3] + a[3][3]);
    Vec3::new(x * w, y * w, z * w)
}

/// `Vector3.TransformNormal`.
fn transform_normal(m: &Mat4, v: Vec3) -> Vec3 {
    let a = m.to_cols_array_2d();
    Vec3::new(
        v.x * a[0][0] + v.y * a[1][0] + v.z * a[2][0],
        v.x * a[0][1] + v.y * a[1][1] + v.z * a[2][1],
        v.x * a[0][2] + v.y * a[1][2] + v.z * a[2][2],
    )
}

/// CodeWalker `BoundingBox.Transform(Matrix)` extension.
pub(crate) fn transform_aabb(m: &Mat4, min: Vec3, max: Vec3) -> (Vec3, Vec3) {
    let mut ma = m.to_cols_array_2d();
    for col in &mut ma {
        for f in col.iter_mut() {
            *f = f.abs();
        }
    }
    let matabs = Mat4::from_cols_array_2d(&ma);
    let c = (max + min) * 0.5;
    let e = (max - min) * 0.5;
    let nc = transform_coordinate(m, c);
    let ne = transform_normal(&matabs, e).abs();
    (nc - ne, nc + ne)
}

/// `Matrix.Invert` of SharpDX (zero matrix when singular).
pub(crate) fn matrix_invert(m: &Mat4) -> Mat4 {
    if m.determinant().abs() < ZERO_TOLERANCE {
        return Mat4::ZERO;
    }
    m.inverse()
}

/// `float.CompareTo` (NaN sorts first).
fn cmp_f32(a: f32, b: f32) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    if a < b {
        Less
    } else if a > b {
        Greater
    } else if a == b {
        Equal
    } else if a.is_nan() {
        if b.is_nan() { Equal } else { Less }
    } else {
        Greater
    }
}

fn cmp_vec3(a: Vec3, b: Vec3) -> std::cmp::Ordering {
    cmp_f32(a.x, b.x)
        .then_with(|| cmp_f32(a.y, b.y))
        .then_with(|| cmp_f32(a.z, b.z))
}

// ---------------------------------------------------------------------------------------------
// Polygon helpers
// ---------------------------------------------------------------------------------------------

/// `GetVertexPos`: `(vertices[i] + center_geom)` through the bound's transform.
pub(crate) fn vertex_pos_tf(tf: &Mat4, g: &BoundGeometry, index: i32) -> Vec3 {
    let v = usize::try_from(index)
        .ok()
        .and_then(|i| g.vertices.get(i).copied())
        .unwrap_or(Vec3::ZERO);
    transform_xyz(tf, v + g.center_geom)
}

/// `BoundPolygon.BoxMin` / `BoxMax` (in the space of the parent composite).
pub(crate) fn polygon_box(tf: &Mat4, g: &BoundGeometry, p: &BoundPolygon) -> Option<(Vec3, Vec3)> {
    let vp = |i: i32| vertex_pos_tf(tf, g, i);
    Some(match p {
        BoundPolygon::Triangle(t) => {
            let (v1, v2, v3) = (
                vp(t.vert_index(0) as i32),
                vp(t.vert_index(1) as i32),
                vp(t.vert_index(2) as i32),
            );
            (v1.min(v2).min(v3), v1.max(v2).max(v3))
        }
        BoundPolygon::Sphere(s) => {
            let c = vp(s.sphere_index as i32);
            (
                c - Vec3::splat(s.sphere_radius),
                c + Vec3::splat(s.sphere_radius),
            )
        }
        BoundPolygon::Capsule(c) => {
            let (v1, v2) = (vp(c.capsule_index1 as i32), vp(c.capsule_index2 as i32));
            (
                v1.min(v2) - Vec3::splat(c.capsule_radius),
                v1.max(v2) + Vec3::splat(c.capsule_radius),
            )
        }
        BoundPolygon::Box(b) => {
            let v: Vec<Vec3> = b.box_index.iter().map(|&i| vp(i as i32)).collect();
            (
                v[0].min(v[1]).min(v[2]).min(v[3]),
                v[0].max(v[1]).max(v[2]).max(v[3]),
            )
        }
        BoundPolygon::Cylinder(c) => {
            let (v1, v2) = (vp(c.cylinder_index1 as i32), vp(c.cylinder_index2 as i32));
            (
                v1.min(v2) - Vec3::splat(c.cylinder_radius),
                v1.max(v2) + Vec3::splat(c.cylinder_radius),
            )
        }
        BoundPolygon::Unknown(_) => return None,
    })
}

/// `PackEdgeIndex`.
pub(crate) fn pack_edge_index(poly_index: i32) -> u16 {
    if !(0..=0xFFFF).contains(&poly_index) {
        0xFFFF
    } else {
        poly_index as u16
    }
}

/// `UnpackEdgeIndex`.
pub(crate) fn unpack_edge_index(e: u16) -> i32 {
    if e == 0xFFFF { -1 } else { e as i32 }
}

fn area_part(v1: Vec3, v2: Vec3, v3: Vec3) -> (f32, f32) {
    let va = v2 - v1;
    let vb = v3 - v1;
    let na = normalize(va);
    let nb = normalize(vb);
    let a = length(va);
    let b = length(vb);
    let c = (dot(na, nb) as f64).acos();
    let area = (0.5 * a as f64 * b as f64 * c.sin()) as f32;
    (area, c.abs() as f32)
}

/// `TriangleMath.Area`.
pub(crate) fn triangle_area(v1: Vec3, v2: Vec3, v3: Vec3) -> f32 {
    let (a1, t1) = area_part(v1, v2, v3);
    let (a2, t2) = area_part(v2, v3, v1);
    let (a3, t3) = area_part(v3, v1, v2);
    let fp = std::f32::consts::PI;
    let d1 = t1.min((t1 - fp).abs());
    let d2 = t2.min((t2 - fp).abs());
    let d3 = t3.min((t3 - fp).abs());
    if d1 >= d2 && a1 != 0.0 {
        if d1 >= d3 || a3 == 0.0 { a1 } else { a3 }
    } else if d2 >= d3 || a3 == 0.0 {
        a2
    } else {
        a3
    }
}

fn geometry_mut(b: &mut Bounds) -> Option<&mut BoundGeometry> {
    match &mut b.data {
        BoundsData::Geometry(g) => Some(g),
        BoundsData::Bvh(v) => Some(&mut v.geometry),
        _ => None,
    }
}

/// `BoundGeometry.CalculateQuantum`.
pub(crate) fn calculate_quantum(b: &mut Bounds) {
    let q = (b.box_max - b.box_min) * 0.5 / 32767.0;
    if let Some(g) = geometry_mut(b) {
        g.quantum = q;
    }
}

/// `BoundGeometry.BuildMaterials`: rebuild `materials` (unique, in order of first use) and
/// `polygon_material_indices` from the polygons' materials. `custom` supplies per-polygon
/// materials (XML import); otherwise the current material lookup is used.
pub(crate) fn build_materials(b: &mut Bounds, custom: Option<&[BoundMaterial]>) {
    let Some(g) = geometry_mut(b) else { return };
    let mut dict: HashMap<BoundMaterial, u8> = HashMap::new();
    let mut list: Vec<BoundMaterial> = Vec::new();
    let mut polymats: Vec<u8> = Vec::with_capacity(g.polygons.len());
    for i in 0..g.polygons.len() {
        let mat = match custom {
            Some(c) => c.get(i).copied().unwrap_or_default(),
            None => g.material(i),
        };
        let idx = *dict.entry(mat).or_insert_with(|| {
            let n = list.len() as u8;
            list.push(mat);
            n
        });
        polymats.push(idx);
    }
    g.materials_count = list.len() as u8;
    g.materials = list;
    g.polygon_material_indices = polymats;
}

/// `BoundGeometry.UpdateEdgeIndices`: triangle edge (neighbour) indices from shared vertices.
pub(crate) fn update_edge_indices(b: &mut Bounds) {
    let Some(g) = geometry_mut(b) else { return };
    // (triangle1, edge id1, triangle2, edge id2) in insertion order
    struct Edge {
        t1: usize,
        e1: usize,
        t2: Option<usize>,
        e2: usize,
    }
    let mut edges: Vec<Edge> = Vec::new();
    let mut lookup: HashMap<(i32, i32), usize> = HashMap::new();
    let tri_verts = |g: &BoundGeometry, i: usize| -> Option<[i32; 3]> {
        match &g.polygons[i] {
            BoundPolygon::Triangle(t) => Some([
                t.vert_index(0) as i32,
                t.vert_index(1) as i32,
                t.vert_index(2) as i32,
            ]),
            _ => None,
        }
    };
    let mut set_edge: Vec<(usize, usize, i32)> = Vec::new();
    for i in 0..g.polygons.len() {
        let Some(v) = tri_verts(g, i) else { continue };
        for k in 0..3 {
            let (a, c) = (v[k], v[(k + 1) % 3]);
            let key = (a.min(c), a.max(c));
            match lookup.get(&key).copied() {
                Some(ei) => {
                    let e = &mut edges[ei];
                    if e.t2.is_some() {
                        set_edge.push((i, k, e.t1 as i32));
                    } else {
                        e.t2 = Some(i);
                        e.e2 = k;
                    }
                }
                None => {
                    lookup.insert(key, edges.len());
                    edges.push(Edge {
                        t1: i,
                        e1: k,
                        t2: None,
                        e2: 0,
                    });
                }
            }
        }
    }
    let apply = |g: &mut BoundGeometry, tri: usize, edge: usize, poly: i32| {
        if let BoundPolygon::Triangle(t) = &mut g.polygons[tri] {
            t.edge_index[edge] = pack_edge_index(poly);
        }
    };
    for (t, k, p) in set_edge {
        apply(g, t, k, p);
    }
    for e in &edges {
        match e.t2 {
            None => apply(g, e.t1, e.e1, -1),
            Some(t2) => {
                apply(g, e.t1, e.e1, t2 as i32);
                apply(g, t2, e.e2, e.t1 as i32);
            }
        }
    }
}

/// `BoundGeometry.UpdateTriangleAreas`.
pub(crate) fn update_triangle_areas(b: &mut Bounds) {
    let tf = b.transform;
    let Some(g) = geometry_mut(b) else { return };
    let mut areas = Vec::new();
    for (i, p) in g.polygons.iter().enumerate() {
        if let BoundPolygon::Triangle(t) = p {
            let v1 = vertex_pos_tf(&tf, g, t.vert_index(0) as i32);
            let v2 = vertex_pos_tf(&tf, g, t.vert_index(1) as i32);
            let v3 = vertex_pos_tf(&tf, g, t.vert_index(2) as i32);
            areas.push((i, triangle_area(v1, v2, v3)));
        }
    }
    for (i, a) in areas {
        if let BoundPolygon::Triangle(t) = &mut g.polygons[i] {
            t.tri_area = a;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Octants
// ---------------------------------------------------------------------------------------------

/// `BoundGeometry.CalculateOctants`: only for plain `Geometry` bounds (none for BVH bounds).
pub(crate) fn calculate_octants(b: &mut Bounds) {
    if b.bounds_type != BoundsType::Geometry {
        if let Some(g) = geometry_mut(b) {
            g.octants = None;
        }
        return;
    }
    let Some(g) = geometry_mut(b) else { return };
    const FLIP: [[f32; 3]; 8] = [
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [1.0, -1.0, 1.0],
        [-1.0, -1.0, 1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [1.0, -1.0, -1.0],
        [-1.0, -1.0, -1.0],
    ];
    let is_shadowed = |v1: Vec3, v2: Vec3, octant: usize| -> bool {
        let d = v2 - v1;
        let f = FLIP[octant];
        d.x * f[0] >= 0.0 && d.y * f[1] >= 0.0 && d.z * f[2] >= 0.0
    };
    let vs = &g.vertices_shrunk;
    let mut oct = BoundGeomOctants::default();
    for i in 0..8 {
        let mut cur: Vec<u32> = Vec::new();
        for (ind1, &vertex) in vs.iter().enumerate() {
            let mut next: Vec<u32> = Vec::new();
            let mut shadowed = false;
            for &ind2 in &cur {
                let v2 = vs[ind2 as usize];
                if is_shadowed(vertex, v2, i) {
                    shadowed = true;
                    break;
                }
                if !is_shadowed(v2, vertex, i) {
                    next.push(ind2);
                }
            }
            if !shadowed {
                next.push(ind1 as u32);
                cur = next;
            }
        }
        oct.counts[i] = cur.len() as u32;
        oct.items[i] = cur;
    }
    g.octants = Some(oct);
}

// ---------------------------------------------------------------------------------------------
// Shrunk vertices
// ---------------------------------------------------------------------------------------------

/// SharpDX `Collision.RayIntersectsTriangle`.
fn ray_intersects_triangle(pos: Vec3, dir: Vec3, v1: Vec3, v2: Vec3, v3: Vec3) -> Option<f32> {
    let edge1 = v2 - v1;
    let edge2 = v3 - v1;
    let dce2 = Vec3::new(
        dir.y * edge2.z - dir.z * edge2.y,
        dir.z * edge2.x - dir.x * edge2.z,
        dir.x * edge2.y - dir.y * edge2.x,
    );
    let det = edge1.x * dce2.x + edge1.y * dce2.y + edge1.z * dce2.z;
    if det.abs() < ZERO_TOLERANCE {
        return None;
    }
    let inv_det = 1.0 / det;
    let dv = pos - v1;
    let u = (dv.x * dce2.x + dv.y * dce2.y + dv.z * dce2.z) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let dce1 = Vec3::new(
        dv.y * edge1.z - dv.z * edge1.y,
        dv.z * edge1.x - dv.x * edge1.z,
        dv.x * edge1.y - dv.y * edge1.x,
    );
    let v = (dir.x * dce1.x + dir.y * dce1.y + dir.z * dce1.z) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = (edge2.x * dce1.x + edge2.y * dce1.y + edge2.z * dce1.z) * inv_det;
    if t < 0.0 {
        return None;
    }
    Some(t)
}

fn tri_idx(p: &BoundPolygon) -> Option<(&BoundPolygonTriangle, [i32; 3])> {
    match p {
        BoundPolygon::Triangle(t) => Some((
            t,
            [
                t.vert_index(0) as i32,
                t.vert_index(1) as i32,
                t.vert_index(2) as i32,
            ],
        )),
        _ => None,
    }
}

fn shrink_polys_by_margin(g: &BoundGeometry, margin: f32) -> Vec<Vec3> {
    let mut verts = g.vertices.clone();
    let vc = verts.len() as i32;
    let polys = &g.polygons;
    let mut poly_normals = vec![Vec3::ZERO; polys.len()];
    for (pi, p) in polys.iter().enumerate() {
        let Some((_, [vi1, vi2, vi3])) = tri_idx(p) else {
            continue;
        };
        if vi1 >= vc || vi2 >= vc || vi3 >= vc {
            continue;
        }
        let v1 = g.vertices[vi1 as usize];
        let v2 = g.vertices[vi2 as usize];
        let v3 = g.vertices[vi3 as usize];
        poly_normals[pi] = normalize(cross(v3 - v2, v1 - v2));
    }
    let mut normals = [Vec3::ZERO; 64];
    let mut processed = vec![0u32; 2048];
    let neg_margin = -margin;
    for poly_index in 0..polys.len() {
        let Some((tri, _)) = tri_idx(&polys[poly_index]) else {
            continue;
        };
        for pvi in 0..3usize {
            let vertex_index = tri.vert_index(pvi) as i32;
            if vertex_index >= vc {
                continue;
            }
            let bucket = (vertex_index >> 5) as usize;
            let mask = 1u32 << (vertex_index & 0x1F);
            if processed[bucket] & mask != 0 {
                continue;
            }
            processed[bucket] |= mask;

            let vertex = verts[vertex_index as usize];
            let normal = poly_normals[poly_index];
            normals[0] = normal;
            let mut average_normal = normal;
            let mut prev_neighbour = poly_index as i32;
            let mut normal_count = 1usize;
            let mut neighbour_count = 0usize;
            let poly_neighbour_index = (pvi + 2) % 3;
            let mut neighbour = unpack_edge_index(tri.edge_index[poly_neighbour_index]);
            if neighbour < 0 {
                neighbour = unpack_edge_index(tri.edge_index[pvi]);
            }
            while neighbour >= 0 {
                let Some(neighbour_poly) = polys.get(neighbour as usize) else {
                    break;
                };
                let neighbour_tri = match neighbour_poly {
                    BoundPolygon::Triangle(t) => Some(t),
                    _ => None,
                };
                let neighbour_normal = poly_normals[neighbour as usize];
                average_normal += neighbour_normal;
                normals[neighbour_count + 1] = neighbour_normal;
                normal_count += 1;
                neighbour_count += 1;
                let mut new_neighbour = -1;
                if let Some(np) = neighbour_tri {
                    for j in 0..3usize {
                        let next_index = (j + 1) % 3;
                        let n = np.vert_index(next_index) as i32;
                        if n == vertex_index {
                            new_neighbour = unpack_edge_index(np.edge_index[j]);
                            if new_neighbour == prev_neighbour {
                                new_neighbour = unpack_edge_index(np.edge_index[next_index]);
                            }
                            prev_neighbour = neighbour;
                            neighbour = new_neighbour;
                            break;
                        }
                    }
                }
                if new_neighbour == poly_index as i32 {
                    break;
                }
                if neighbour_count >= 63 {
                    break;
                }
            }
            average_normal = normalize(average_normal);

            if normal_count == 1 {
                verts[vertex_index as usize] = vertex + normal * neg_margin;
            } else if normal_count == 2 {
                let c = cross(normal, normals[1]);
                let cross_mag_sq = length_sq(c);
                if cross_mag_sq < 0.1 {
                    verts[vertex_index as usize] = vertex + normal * neg_margin;
                    continue;
                }
                let length_inv = 1.0 / cross_mag_sq.sqrt();
                normals[2] = c * length_inv;
                normal_count = 3;
            }
            if normal_count < 3 {
                continue;
            }

            let nnc = (normal_count - 1) as i32;
            let mut shrunk = vertex + average_normal * neg_margin;
            let mut i = 0i32;
            while i < nnc - 1 {
                let mut j = 0i32;
                while j < nnc - i - 1 {
                    let mut k = 0i32;
                    while k < nnc - j - i - 1 {
                        let n1 = normals[i as usize];
                        let n2 = normals[(i + j + 1) as usize];
                        let n3 = normals[(i + j + k + 2) as usize];
                        let cross23 = cross(n2, n3);
                        let d = dot(n1, cross23);
                        if d.abs() > 0.25 {
                            let dotinv = 1.0 / d;
                            let cross31 = cross(n3, n1);
                            let cross12 = cross(n1, n2);
                            let new_normal = (cross23 + cross31 + cross12) * dotinv;
                            let new_shrink = vertex + new_normal * neg_margin;
                            let to_old = shrunk - vertex;
                            let to_new = new_shrink - vertex;
                            if length_sq(to_new) > length_sq(to_old) {
                                shrunk = new_shrink;
                            }
                        }
                        k += 1;
                    }
                    j += 1;
                }
                i += 1;
            }
            verts[vertex_index as usize] = shrunk;
        }
    }
    verts
}

fn check_shrunk_polys(g: &BoundGeometry, verts: &[Vec3]) -> bool {
    let vc = verts.len();
    if vc != g.vertices.len() {
        return false;
    }
    for i in 0..vc {
        let vertex = g.vertices[i];
        let shrunk_vertex = verts[i];
        let seg_pos = shrunk_vertex;
        let mut seg_dir = vertex - shrunk_vertex;
        let seg_len = length(seg_dir);
        if seg_len == 0.0 {
            continue;
        }
        seg_dir *= 1.0 / seg_len;
        for p in &g.polygons {
            let Some((_, [vi1, vi2, vi3])) = tri_idx(p) else {
                continue;
            };
            if vi1 as usize >= vc || vi2 as usize >= vc || vi3 as usize >= vc {
                return false;
            }
            if vi1 as usize == i || vi2 as usize == i || vi3 as usize == i {
                continue;
            }
            let (a, b, c) = (
                g.vertices[vi1 as usize],
                g.vertices[vi2 as usize],
                g.vertices[vi3 as usize],
            );
            if let Some(d) = ray_intersects_triangle(seg_pos, seg_dir, a, b, c)
                && d <= seg_len
            {
                return false;
            }
            let (sa, sb, sc) = (
                verts[vi1 as usize],
                verts[vi2 as usize],
                verts[vi3 as usize],
            );
            if let Some(d) = ray_intersects_triangle(seg_pos, seg_dir, sa, sb, sc)
                && d <= seg_len
            {
                return false;
            }
        }
    }
    true
}

/// `BoundGeometry.CalculateVertNormals`.
fn calculate_vert_normals(tf: &Mat4, g: &BoundGeometry) -> Vec<Vec3> {
    let mut vn = vec![Vec3::ZERO; g.vertices.len()];
    for p in &g.polygons {
        let Some((_, idx)) = tri_idx(p) else { continue };
        if idx.iter().any(|&i| i as usize >= vn.len()) {
            continue;
        }
        let p1 = vertex_pos_tf(tf, g, idx[0]);
        let p2 = vertex_pos_tf(tf, g, idx[1]);
        let p3 = vertex_pos_tf(tf, g, idx[2]);
        let n = normalize(cross(p1 - p2, p3 - p2));
        for &i in &idx {
            vn[i as usize] += n;
        }
    }
    for n in &mut vn {
        if *n == Vec3::ZERO {
            continue;
        }
        *n = normalize(*n);
    }
    vn
}

/// `BoundGeometry.CalculateVertsShrunkByNormals`.
pub(crate) fn calculate_verts_shrunk_by_normals(b: &mut Bounds) {
    let tf = b.transform;
    let margin = b.margin;
    let is_geometry = b.bounds_type == BoundsType::Geometry;
    let Some(g) = geometry_mut(b) else { return };
    if !is_geometry {
        g.vertices_shrunk.clear();
        return;
    }
    let normals = calculate_vert_normals(&tf, g);
    g.vertices_shrunk = g
        .vertices
        .iter()
        .zip(&normals)
        .map(|(v, n)| *v + *n * -margin)
        .collect();
}

/// `BoundGeometry.CalculateVertsShrunk`.
pub(crate) fn calculate_verts_shrunk(b: &mut Bounds) {
    let is_geometry = b.bounds_type == BoundsType::Geometry;
    let (box_min, box_max, margin0) = (b.box_min, b.box_max, b.margin);
    {
        let Some(g) = geometry_mut(b) else { return };
        g.vertices_shrunk.clear();
        if !is_geometry || g.vertices.is_empty() {
            return;
        }
    }
    let size = (box_max - box_min).abs() * 0.5;
    let mut margin = margin0.min(size.x).min(size.y).min(size.z);
    let mut result: Option<Vec<Vec3>> = None;
    if let Some(g) = geometry_mut(b) {
        while margin > 1e-6 {
            let verts = shrink_polys_by_margin(g, margin);
            if check_shrunk_polys(g, &verts) {
                result = Some(verts);
                break;
            }
            margin *= 0.5;
        }
    }
    let Some(mut verts) = result else {
        calculate_verts_shrunk_by_normals(b);
        return;
    };
    margin = margin.max(0.025);
    let Some(g) = geometry_mut(b) else { return };
    let shrunk_min = box_min + Vec3::splat(margin) - g.center_geom;
    let shrunk_max = box_max - Vec3::splat(margin) - g.center_geom;
    for v in &mut verts {
        *v = v.min(shrunk_max).max(shrunk_min);
    }
    g.vertices_shrunk = verts;
}

// ---------------------------------------------------------------------------------------------
// BVH builder
// ---------------------------------------------------------------------------------------------

/// One item for [`build_bvh`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct BvhItem {
    pub min: Vec3,
    pub max: Vec3,
    /// Index in the source list (polygon / child index).
    pub tag: usize,
}

struct BNode {
    children: Vec<usize>,
    /// Indices into the item list; `None` for inner nodes.
    items: Option<Vec<usize>>,
    min: Vec3,
    max: Vec3,
}

struct Builder<'a> {
    items: &'a mut Vec<(BvhItem, i32)>,
    nodes: Vec<BNode>,
}

const MAX_TREE_NODE_COUNT: usize = 127;

impl Builder<'_> {
    fn total_nodes(&self, n: usize) -> usize {
        1 + self.nodes[n]
            .children
            .iter()
            .map(|&c| self.total_nodes(c))
            .sum::<usize>()
    }

    fn total_items(&self, n: usize) -> usize {
        self.nodes[n].items.as_ref().map_or(0, |i| i.len())
            + self.nodes[n]
                .children
                .iter()
                .map(|&c| self.total_items(c))
                .sum::<usize>()
    }

    fn update_min_max(&mut self, n: usize) {
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        if let Some(items) = &self.nodes[n].items {
            for &i in items {
                min = min.min(self.items[i].0.min);
                max = max.max(self.items[i].0.max);
            }
        }
        let kids = self.nodes[n].children.clone();
        for c in kids {
            self.update_min_max(c);
            min = min.min(self.nodes[c].min);
            max = max.max(self.nodes[c].max);
        }
        self.nodes[n].min = min;
        self.nodes[n].max = max;
    }

    fn build(&mut self, n: usize, threshold: usize) {
        self.update_min_max(n);
        let Some(items) = self.nodes[n].items.clone() else {
            return;
        };
        if items.len() <= threshold {
            return;
        }
        let mut avgsum = Vec3::ZERO;
        for &i in &items {
            avgsum += self.items[i].0.min;
            avgsum += self.items[i].0.max;
        }
        let avg = avgsum * (0.5 / items.len() as f32);
        let (mut cx, mut cy, mut cz) = (0i32, 0i32, 0i32);
        let cen = |s: &Self, i: usize| (s.items[i].0.min + s.items[i].0.max) * 0.5;
        for &i in &items {
            let c = cen(self, i);
            if c.x < avg.x {
                cx += 1;
            }
            if c.y < avg.y {
                cy += 1;
            }
            if c.z < avg.z {
                cz += 1;
            }
        }
        let target = items.len() as f32 / 2.0;
        let dx = (target - cx as f32).abs();
        let dy = (target - cy as f32).abs();
        let dz = (target - cz as f32).abs();
        let axis = if dx <= dy && dx <= dz {
            0
        } else if dy <= dz {
            1
        } else {
            2
        };
        let mut l1: Vec<usize> = Vec::new();
        let mut l2: Vec<usize> = Vec::new();
        for &i in &items {
            let c = cen(self, i);
            let s = match axis {
                0 => c.x > avg.x,
                1 => c.y > avg.y,
                _ => c.z > avg.z,
            };
            if s {
                l1.push(i);
            } else {
                l2.push(i);
            }
        }
        if l1.is_empty() || l2.is_empty() {
            let mut l3: Vec<usize> = l1.iter().chain(l2.iter()).copied().collect();
            if l3.is_empty() {
                return;
            }
            l3.sort_by(|&a, &b| {
                cmp_vec3(self.items[a].0.min, self.items[b].0.min)
                    .then_with(|| cmp_vec3(self.items[a].0.max, self.items[b].0.max))
            });
            let h = l3.len() / 2;
            l1 = l3[..h].to_vec();
            l2 = l3[h..].to_vec();
        }
        self.nodes[n].items = None;
        let mut kids = Vec::with_capacity(2);
        for list in [l1, l2] {
            let id = self.nodes.len();
            self.nodes.push(BNode {
                children: Vec::new(),
                items: Some(list),
                min: Vec3::ZERO,
                max: Vec3::ZERO,
            });
            self.build(id, threshold);
            kids.push(id);
        }
        let totals: Vec<usize> = kids.iter().map(|&k| self.total_items(k)).collect();
        if totals[1] > totals[0] {
            kids.swap(0, 1);
        }
        self.nodes[n].children = kids;
    }

    fn gather_nodes(&self, n: usize, out: &mut Vec<usize>) {
        out.push(n);
        for &c in &self.nodes[n].children {
            self.gather_nodes(c, out);
        }
    }

    fn gather_trees(&self, n: usize, out: &mut Vec<usize>) {
        if self.total_nodes(n) > MAX_TREE_NODE_COUNT && !self.nodes[n].children.is_empty() {
            for &c in &self.nodes[n].children {
                self.gather_trees(c, out);
            }
        } else {
            out.push(n);
        }
    }
}

fn nan_c() -> f32 {
    // C# float.NaN
    f32::from_bits(0xFFC0_0000)
}

/// `BVHBuilder.Build`. Returns the BVH and, for `threshold > 1`, the new item order (item tags in
/// the order the BVH expects them); for `threshold <= 1` the order is the input order.
/// `total_count` is the size of the original item list including null entries (sets the node
/// capacity for composites).
pub(crate) fn build_bvh(
    items: &[BvhItem],
    threshold: usize,
    total_count: usize,
) -> (Bvh, Vec<usize>) {
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    for it in items {
        min = min.min(it.min);
        max = max.max(it.max);
    }
    let cen = (min + max) * 0.5;
    let q = Vec3::new(
        (min - cen).abs().x.max((max - cen).abs().x),
        (min - cen).abs().y.max((max - cen).abs().y),
        (min - cen).abs().z.max((max - cen).abs().z),
    );
    let quantum = Vec3::new(q.x / 32767.0, q.y / 32767.0, q.z / 32767.0);
    let qinv = Vec3::new(1.0 / quantum.x, 1.0 / quantum.y, 1.0 / quantum.z);
    let nan = nan_c();
    let mut bvh = Bvh {
        bounding_box_min: Vec4::new(min.x, min.y, min.z, nan),
        bounding_box_max: Vec4::new(max.x, max.y, max.z, nan),
        bounding_box_center: Vec4::new(cen.x, cen.y, cen.z, nan),
        quantum: Vec4::new(quantum.x, quantum.y, quantum.z, nan),
        quantum_inverse: Vec4::new(qinv.x, qinv.y, qinv.z, nan),
        ..Default::default()
    };

    let mut list: Vec<(BvhItem, i32)> = items.iter().map(|it| (*it, it.tag as i32)).collect();
    let mut builder = Builder {
        items: &mut list,
        nodes: vec![BNode {
            children: Vec::new(),
            items: Some((0..items.len()).collect()),
            min: Vec3::ZERO,
            max: Vec3::ZERO,
        }],
    };
    builder.build(0, threshold);
    let mut node_order = Vec::new();
    builder.gather_nodes(0, &mut node_order);
    let mut tree_nodes = Vec::new();
    builder.gather_trees(0, &mut tree_nodes);

    // Reorder items grouped by node (geometries); renumbers `Index`.
    let mut order: Vec<usize> = Vec::with_capacity(items.len());
    if threshold > 1 {
        let mut new_index: HashMap<usize, i32> = HashMap::new();
        for &n in &node_order {
            if let Some(its) = &builder.nodes[n].items {
                for &i in its {
                    new_index.insert(i, order.len() as i32);
                    order.push(builder.items[i].0.tag);
                }
            }
        }
        for (i, idx) in new_index {
            builder.items[i].1 = idx;
        }
    } else {
        order.extend(items.iter().map(|i| i.tag));
    }

    // node position lookup for trees
    let mut node_pos: HashMap<usize, usize> = HashMap::new();
    for (pos, &n) in node_order.iter().enumerate() {
        node_pos.insert(n, pos);
    }
    let mut nodes: Vec<BvhNode> = Vec::with_capacity(node_order.len());
    for &n in &node_order {
        let node = &builder.nodes[n];
        let id = node
            .items
            .as_ref()
            .and_then(|i| i.first())
            .map_or(0, |&i| builder.items[i].1);
        let tn = builder.total_nodes(n);
        let rel_min = (node.min - cen) * qinv;
        let rel_max = (node.max - cen) * qinv;
        let leaf = tn <= 1;
        nodes.push(BvhNode {
            min: [
                cs_short(rel_min.x),
                cs_short(rel_min.y),
                cs_short(rel_min.z),
            ],
            max: [
                cs_short(rel_max.x),
                cs_short(rel_max.y),
                cs_short(rel_max.z),
            ],
            item_id: if leaf { id as i16 } else { tn as i16 },
            item_count: if leaf {
                builder.total_items(n) as i16
            } else {
                0
            },
        });
    }
    let mut trees: Vec<BvhTreeInfo> = Vec::with_capacity(tree_nodes.len());
    for &n in &tree_nodes {
        let node = &builder.nodes[n];
        let rel_min = (node.min - cen) * qinv;
        let rel_max = (node.max - cen) * qinv;
        let index = node_pos.get(&n).copied().unwrap_or(0);
        trees.push(BvhTreeInfo {
            min: [
                cs_short(rel_min.x),
                cs_short(rel_min.y),
                cs_short(rel_min.z),
            ],
            max: [
                cs_short(rel_max.x),
                cs_short(rel_max.y),
                cs_short(rel_max.z),
            ],
            node_index1: index as i16,
            node_index2: (index + builder.total_nodes(n)) as i16,
        });
    }
    let node_count = nodes.len();
    if threshold <= 1 {
        let capacity = total_count * 2 + 1;
        let empty = BvhNode {
            item_id: 1,
            ..Default::default()
        };
        while nodes.len() < capacity {
            nodes.push(empty);
        }
    }
    bvh.nodes = nodes;
    bvh.nodes_count = node_count as u32;
    bvh.trees = trees;
    (bvh, order)
}

/// `BoundBVH.BuildBVH(false)` for a `GeometryBvh` bound: rebuild the BVH, reorder the polygons
/// and update the box/sphere. Does nothing for other bounds.
pub(crate) fn build_geometry_bvh(b: &mut Bounds) {
    if !matches!(b.data, BoundsData::Bvh(_)) {
        return;
    }
    let tf = b.transform;
    let (new_box, bvh_result) = {
        let BoundsData::Bvh(v) = &mut b.data else {
            return;
        };
        let g = &mut v.geometry;
        if g.polygons.is_empty() {
            v.bvh = None;
            return;
        }
        let mut items = Vec::new();
        for (i, p) in g.polygons.iter().enumerate() {
            if let Some((mn, mx)) = polygon_box(&tf, g, p) {
                items.push(BvhItem {
                    min: mn,
                    max: mx,
                    tag: i,
                });
            }
        }
        let (bvh, order) = build_bvh(&items, 4, items.len());
        let n = order.len();
        let mut lookup = vec![0usize; g.polygons.len()];
        for (i, &tag) in order.iter().enumerate() {
            lookup[tag] = i;
        }
        let mut newpolys = Vec::with_capacity(n);
        let mut newmats = Vec::with_capacity(n);
        for &tag in &order {
            let mut poly = g.polygons[tag];
            newmats.push(g.polygon_material_indices.get(tag).copied().unwrap_or(0));
            if let BoundPolygon::Triangle(t) = &mut poly {
                for slot in t.edge_index.iter_mut() {
                    let e = *slot as usize;
                    let ei = if e < lookup.len() {
                        lookup[e] as i32
                    } else {
                        -1
                    };
                    *slot = pack_edge_index(ei);
                }
            }
            newpolys.push(poly);
        }
        g.polygons = newpolys;
        g.polygon_material_indices = newmats;
        let bmin = bvh.bounding_box_min.truncate();
        let bmax = bvh.bounding_box_max.truncate();
        let bcen = bvh.bounding_box_center.truncate();
        (Some((bmin, bmax, bcen)), Some(bvh))
    };
    if let (Some((bmin, bmax, bcen)), Some(bvh)) = (new_box, bvh_result) {
        b.box_min = bmin;
        b.box_max = bmax;
        b.box_center = bcen;
        b.sphere_center = bcen;
        b.sphere_radius = length(bmax - bcen);
        if let BoundsData::Bvh(v) = &mut b.data {
            v.bvh = Some(bvh);
        }
    }
}

/// Options for the composite preparation (what C# derives from `Owner`).
#[derive(Clone, Copy, Debug, Default)]
pub struct BoundsWriteOptions {
    /// `Bounds.OwnerIsFragment`: composite children flags are not written and transformation
    /// flag words are `0x7f800001`.
    pub owner_is_fragment: bool,
    /// Do not build a BVH for the composite (the destroyed-archetype case of
    /// `BoundComposite.BuildBVH`).
    pub no_composite_bvh: bool,
}

/// `BoundComposite.BuildBVH` + `UpdateChildrenFlags` + `UpdateChildrenBounds` +
/// `UpdateChildrenTransformations`: fill the derived arrays of a composite from its children.
pub(crate) fn prepare_composite(
    b: &mut Bounds,
    children: &[Option<Bounds>],
    opt: &BoundsWriteOptions,
) {
    let BoundsData::Composite(c) = &mut b.data else {
        return;
    };
    let n = children.len();
    // BVH
    c.bvh = None;
    if n > 5 && !opt.no_composite_bvh {
        let mut items = Vec::new();
        for (i, ch) in children.iter().enumerate() {
            if let Some(ch) = ch {
                let (mn, mx) = transform_aabb(&ch.transform, ch.box_min, ch.box_max);
                items.push(BvhItem {
                    min: mn,
                    max: mx,
                    tag: i,
                });
            }
        }
        let (bvh, _) = build_bvh(&items, 1, n);
        c.bvh = Some(bvh);
    }
    // flags
    if opt.owner_is_fragment || n == 0 {
        c.children_flags1.clear();
        c.children_flags2.clear();
    } else {
        c.children_flags1 = children
            .iter()
            .map(|ch| ch.as_ref().map(|x| x.composite_flags1).unwrap_or_default())
            .collect();
        c.children_flags2 = children
            .iter()
            .map(|ch| ch.as_ref().map(|x| x.composite_flags2).unwrap_or_default())
            .collect();
    }
    // bounding boxes
    c.children_bounding_boxes = children
        .iter()
        .map(|ch| {
            let mut a = Aabb::default();
            if let Some(ch) = ch {
                a.min = ch.box_min.extend(f32::from_bits(1));
                a.max = ch.box_max.extend(ch.margin);
            }
            a
        })
        .collect();
    // transformations
    c.children_transformation1 = children
        .iter()
        .map(|ch| {
            let mut m = match ch {
                Some(ch) => matrix4f_from_mat4(&ch.transform),
                None => matrix4f_identity(),
            };
            if opt.owner_is_fragment {
                m.flags1 = 0x7f80_0001;
                m.flags2 = 0x7f80_0001;
                m.flags3 = 0x7f80_0001;
                m.flags4 = 0x7f80_0001;
            } else {
                m.flags1 = 0;
                m.flags2 = 1;
                m.flags3 = 1;
                m.flags4 = 0;
            }
            m
        })
        .collect();
    c.children_transformation2.clear();
    c.children_count1 = n as u16;
    c.children_count2 = n as u16;
}

/// `Matrix4F_s.Identity`.
pub(crate) fn matrix4f_identity() -> Matrix4F {
    Matrix4F {
        column1: Vec3::X,
        flags1: 0x7f80_0001,
        column2: Vec3::Y,
        flags2: 0x7f80_0001,
        column3: Vec3::Z,
        flags3: 0x7f80_0001,
        column4: Vec3::ZERO,
        flags4: 0x7f80_0001,
    }
}

/// `new Matrix4F_s(Matrix)`.
pub(crate) fn matrix4f_from_mat4(m: &Mat4) -> Matrix4F {
    Matrix4F {
        column1: m.x_axis.truncate(),
        flags1: 0x7f80_0001,
        column2: m.y_axis.truncate(),
        flags2: 0x7f80_0001,
        column3: m.z_axis.truncate(),
        flags3: 0x7f80_0001,
        column4: m.w_axis.truncate(),
        flags4: 0x7f80_0001,
    }
}

/// `BoundGeometry.GetReferences` preparation: `BuildMaterials`, `CalculateQuantum`,
/// `UpdateEdgeIndices`, `UpdateTriangleAreas` (and `BuildBVH` first for BVH geometries).
pub(crate) fn prepare_geometry_for_write(b: &mut Bounds) {
    build_geometry_bvh(b);
    build_materials(b, None);
    calculate_quantum(b);
    update_edge_indices(b);
    update_triangle_areas(b);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bvh_small_geometry() {
        let items: Vec<BvhItem> = (0..10)
            .map(|i| BvhItem {
                min: Vec3::new(i as f32, 0.0, 0.0),
                max: Vec3::new(i as f32 + 0.5, 1.0, 1.0),
                tag: i,
            })
            .collect();
        let (bvh, order) = build_bvh(&items, 4, 10);
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(sorted, (0..10).collect::<Vec<_>>());
        assert_eq!(bvh.trees.len(), 1);
        assert_eq!(bvh.nodes.len(), bvh.nodes_count as usize);
        // every leaf covers a contiguous range of the new order
        let leaf_items: usize = bvh
            .nodes
            .iter()
            .filter(|n| n.item_count > 0)
            .map(|n| n.item_count as usize)
            .sum();
        assert_eq!(leaf_items, 10);
        assert_eq!(bvh.trees[0].node_index2 as usize, bvh.nodes.len());
    }

    #[test]
    fn bvh_composite_capacity() {
        let items: Vec<BvhItem> = (0..7)
            .map(|i| BvhItem {
                min: Vec3::splat(i as f32),
                max: Vec3::splat(i as f32 + 1.0),
                tag: i,
            })
            .collect();
        let (bvh, order) = build_bvh(&items, 1, 7);
        assert_eq!(order, (0..7).collect::<Vec<_>>());
        assert_eq!(bvh.nodes.len(), 15);
        assert_eq!(bvh.nodes_count as usize, 13);
        assert_eq!(bvh.nodes[14].item_id, 1);
    }

    #[test]
    fn triangle_area_matches_cross() {
        let a = triangle_area(Vec3::ZERO, Vec3::X * 2.0, Vec3::Y * 2.0);
        assert!((a - 2.0).abs() < 1e-5);
    }

    #[test]
    fn edge_indices() {
        let tri = |a: u16, b: u16, c: u16| {
            BoundPolygon::Triangle(BoundPolygonTriangle {
                tri_index: [a, b, c],
                edge_index: [0; 3],
                ..Default::default()
            })
        };
        let g = BoundGeometry {
            polygons: vec![tri(0, 1, 2), tri(0, 2, 3)],
            vertices: vec![Vec3::ZERO; 4],
            ..Default::default()
        };
        let mut b = test_bounds(BoundsData::Geometry(Box::new(g)));
        update_edge_indices(&mut b);
        let g = b.geometry().expect("geometry");
        let BoundPolygon::Triangle(t0) = g.polygons[0] else {
            panic!()
        };
        let BoundPolygon::Triangle(t1) = g.polygons[1] else {
            panic!()
        };
        // edge 2->0 of tri 0 is shared with edge 0->2 of tri 1
        assert_eq!(t0.edge_index, [0xFFFF, 0xFFFF, 1]);
        assert_eq!(t1.edge_index, [0, 0xFFFF, 0xFFFF]);
    }

    /// A default bound for unit tests.
    pub(crate) fn test_bounds(data: BoundsData) -> Bounds {
        let ty = match &data {
            BoundsData::Geometry(_) => BoundsType::Geometry,
            BoundsData::Bvh(_) => BoundsType::GeometryBvh,
            BoundsData::Composite(_) => BoundsType::Composite,
            BoundsData::Sphere => BoundsType::Sphere,
            BoundsData::Capsule(_) => BoundsType::Capsule,
            BoundsData::Box => BoundsType::Box,
            BoundsData::Disc(_) => BoundsType::Disc,
            BoundsData::Cylinder(_) => BoundsType::Cylinder,
            BoundsData::Cloth => BoundsType::Cloth,
        };
        crate::bounds_write::new_bounds(ty, data)
    }
}
