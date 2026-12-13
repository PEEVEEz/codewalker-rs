//! Editing collision bounds from the world view (`MapSelection.SetPosition` / `SetRotation` /
//! `SetScale` for `CollisionVertex`, `CollisionPoly` and `CollisionBounds`, and the copies
//! `ProjectForm.NewCollisionPoly` / `NewCollisionBounds` make for Shift + drag).
//!
//! Bounds are addressed like the project's `ItemKind::Bounds`: 0 is the root, `i + 1` the child
//! `i` of a composite root. All positions here are in the space of the ybn (what the world view
//! shows for the world's ybns), that is the vertex positions run through the transform of their
//! bounds (`BoundGeometry.GetVertexPos` / `SetVertexPos`).

use cw_core::glam::{Mat3, Mat4, Quat, Vec3};
use cw_resource::bounds::{BoundGeometry, BoundPolygon, BoundPolygonTriangle, Bounds, BoundsData};

/// Position, rotation and scale of an item as the widget shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Position.
    pub position: Vec3,
    /// Rotation.
    pub rotation: Quat,
    /// Scale.
    pub scale: Vec3,
}

/// The bounds `i` of a root bounds (0 is the root itself).
pub fn bounds_ref(root: &Bounds, i: usize) -> Option<&Bounds> {
    if i == 0 {
        return Some(root);
    }
    root.composite()?.children.get(i - 1)?.as_ref()
}

/// The bounds `i` of a root bounds, mutable.
pub fn bounds_mut(root: &mut Bounds, i: usize) -> Option<&mut Bounds> {
    if i == 0 {
        return Some(root);
    }
    match &mut root.data {
        BoundsData::Composite(c) => c.children.get_mut(i - 1)?.as_mut(),
        _ => None,
    }
}

/// The geometry of a geometry or BVH bounds, mutable.
pub fn geometry_mut(b: &mut Bounds) -> Option<&mut BoundGeometry> {
    match &mut b.data {
        BoundsData::Geometry(g) => Some(g),
        BoundsData::Bvh(g) => Some(&mut g.geometry),
        _ => None,
    }
}

/// The vertex indices of a triangle polygon (`None` for other polygons or indices out of range).
pub fn triangle_vertices(g: &BoundGeometry, poly: usize) -> Option<[usize; 3]> {
    let BoundPolygon::Triangle(t) = g.polygons.get(poly)? else {
        return None;
    };
    let idx = [t.vert_index(0), t.vert_index(1), t.vert_index(2)];
    idx.iter().all(|&k| k < g.vertices.len()).then_some(idx)
}

/// `BoundGeometry.GetVertexPos`: the vertex run through the transform of its bounds.
pub fn vertex_world(b: &Bounds, vertex: usize) -> Option<Vec3> {
    let g = b.geometry()?;
    let v = g.vertices.get(vertex)?;
    Some(b.transform.transform_point3(*v + g.center_geom))
}

/// The value stored in `vertices` for a vertex that is at `p` (`BoundGeometry.SetVertexPos`).
pub fn raw_vertex(b: &Bounds, p: Vec3) -> Option<Vec3> {
    let g = b.geometry()?;
    if b.transform.determinant().abs() < 1e-12 {
        return None;
    }
    Some(b.transform.inverse().transform_point3(p) - g.center_geom)
}

/// The three corners of a triangle polygon in the space of the ybn.
pub fn poly_world(b: &Bounds, poly: usize) -> Option<[Vec3; 3]> {
    let g = b.geometry()?;
    let [a, c, d] = triangle_vertices(g, poly)?;
    Some([
        vertex_world(b, a)?,
        vertex_world(b, c)?,
        vertex_world(b, d)?,
    ])
}

/// The centre of a triangle (`BoundPolygonTriangle.Position`).
pub fn centroid(v: &[Vec3]) -> Vec3 {
    if v.is_empty() {
        return Vec3::ZERO;
    }
    v.iter().copied().sum::<Vec3>() / v.len() as f32
}

/// `BoundPolygonTriangle.Orientation`: `Quaternion.Invert(Quaternion.LookAtRH(0, side, up))` with
/// `side = cross(v3 - v1, v2 - v1)` and `up = normalize(cross(v2 - v1, side))`. Its Z axis is
/// the triangle normal.
pub fn tri_orientation(v: [Vec3; 3]) -> Quat {
    let dir = v[1] - v[0];
    let side = (v[2] - v[0]).cross(dir);
    let up = dir.cross(side).normalize_or_zero();
    let z = (-side).normalize_or_zero();
    let x = up.cross(z).normalize_or_zero();
    if z == Vec3::ZERO || x == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let y = z.cross(x);
    Quat::from_mat3(&Mat3::from_cols(x, y, z)).normalize()
}

/// The pose the widget shows for a triangle: its centre, its orientation and a scale of one.
pub fn poly_pose(v: [Vec3; 3]) -> Pose {
    Pose {
        position: centroid(&v),
        rotation: tri_orientation(v),
        scale: Vec3::ONE,
    }
}

/// The pose the widget shows for a bounds: its transform (`Bounds.Position`, `Orientation`,
/// `Scale`).
pub fn bounds_pose(b: &Bounds) -> Pose {
    let (scale, rotation, position) = b.transform.to_scale_rotation_translation();
    Pose {
        position,
        rotation,
        scale,
    }
}

/// Set the transform of a bounds (`Bounds.Position` / `Orientation` / `Scale` setters) and keep
/// its inverse in step.
pub fn set_bounds_pose(b: &mut Bounds, p: &Pose) {
    b.transform =
        Mat4::from_scale_rotation_translation(p.scale, p.rotation.normalize(), p.position);
    b.transform_inv = b.transform.inverse();
}

/// Where points go when their item changes from the pose `before` to `after`: rotated and scaled
/// around their centre like `BoundPolygon.Orientation` / `Scale` do (the scale along the axes of
/// `before.rotation`), then moved so that the centre is at `after.position`.
pub fn transform_points(points: &[Vec3], before: &Pose, after: &Pose) -> Vec<Vec3> {
    let c = centroid(points);
    let safe = |a: f32, b: f32| if b.abs() < 1e-9 { 1.0 } else { a / b };
    let ratio = Vec3::new(
        safe(after.scale.x, before.scale.x),
        safe(after.scale.y, before.scale.y),
        safe(after.scale.z, before.scale.z),
    );
    let inv = before.rotation.inverse();
    let dq = after.rotation * inv;
    points
        .iter()
        .map(|p| {
            let rel = before.rotation * (ratio * (inv * (*p - c)));
            after.position + dq * rel
        })
        .collect()
}

/// The new raw values of the vertices of a triangle polygon after the widget changed it from
/// `before` to `after`: `(vertex index, new value of vertices[i])`, each shared vertex once.
pub fn edit_poly(
    b: &Bounds,
    poly: usize,
    before: &Pose,
    after: &Pose,
) -> Option<Vec<(usize, Vec3)>> {
    let g = b.geometry()?;
    let idx = triangle_vertices(g, poly)?;
    let world = poly_world(b, poly)?;
    let moved = transform_points(&world, before, after);
    let mut out: Vec<(usize, Vec3)> = Vec::new();
    for (k, p) in idx.iter().zip(moved) {
        if out.iter().any(|(i, _)| i == k) {
            continue;
        }
        out.push((*k, raw_vertex(b, p)?));
    }
    Some(out)
}

/// The vertex of a triangle polygon nearest to `p`: `(vertex index, distance)`
/// (`BoundPolygonTriangle.NearestVertex`).
pub fn nearest_vertex(b: &Bounds, poly: usize, p: Vec3) -> Option<(usize, f32)> {
    let g = b.geometry()?;
    let idx = triangle_vertices(g, poly)?;
    let v = poly_world(b, poly)?;
    let d = [p.distance(v[0]), p.distance(v[1]), p.distance(v[2])];
    let k = if d[0] <= d[1] && d[0] <= d[2] {
        0
    } else if d[1] <= d[2] {
        1
    } else {
        2
    };
    Some((idx[k], d[k]))
}

/// `ProjectForm.NewCollisionPoly(type, copy)` for a triangle: a new polygon with three new
/// vertices at the positions of the copied one, the same material and vertex flags, and no
/// neighbours (`edgeIndex = 0xFFFF`). Returns the index of the new polygon.
pub fn clone_triangle(g: &mut BoundGeometry, poly: usize) -> Option<usize> {
    let BoundPolygon::Triangle(t) = *g.polygons.get(poly)? else {
        return None;
    };
    let idx = triangle_vertices(g, poly)?;
    let n = g.vertices.len();
    if n + 3 > 0x7FFF {
        return None;
    }
    let in_step_colours = g.vertex_colours.len() == n;
    for k in idx {
        g.vertices.push(g.vertices[k]);
        if in_step_colours {
            let c = g.vertex_colours[k];
            g.vertex_colours.push(c);
        }
    }
    let in_step_materials = g.polygon_material_indices.len() == g.polygons.len();
    let material = g.material_index(poly) as u8;
    let mut tri_index = [0u16; 3];
    for (j, ti) in tri_index.iter_mut().enumerate() {
        *ti = (n + j) as u16 | (t.tri_index[j] & 0x8000);
    }
    g.polygons
        .push(BoundPolygon::Triangle(BoundPolygonTriangle {
            tri_area: t.tri_area,
            tri_index,
            edge_index: [0xFFFF; 3],
        }));
    if in_step_materials {
        g.polygon_material_indices.push(material);
    }
    Some(g.polygons.len() - 1)
}

/// `ProjectForm.NewCollisionBounds(type, copy)`: an empty bounds of the same type with the
/// common fields of the copy (`Bounds.CopyFrom`) and an identity transform.
pub fn blank_like(src: &Bounds) -> Bounds {
    let data = match &src.data {
        BoundsData::Sphere => BoundsData::Sphere,
        BoundsData::Capsule(_) => BoundsData::Capsule([0; 4]),
        BoundsData::Box => BoundsData::Box,
        BoundsData::Disc(_) => BoundsData::Disc([0; 4]),
        BoundsData::Cylinder(_) => BoundsData::Cylinder([0; 4]),
        BoundsData::Cloth => BoundsData::Cloth,
        BoundsData::Geometry(_) => BoundsData::Geometry(Box::default()),
        BoundsData::Bvh(_) => BoundsData::Bvh(Box::default()),
        BoundsData::Composite(_) => BoundsData::Composite(Box::default()),
    };
    let mut b = cw_resource::bounds_write::new_bounds(src.bounds_type, data);
    b.sphere_radius = src.sphere_radius;
    b.sphere_center = src.sphere_center;
    b.box_center = src.box_center;
    b.box_min = src.box_min;
    b.box_max = src.box_max;
    b.margin = src.margin;
    b.unknown_3ch = src.unknown_3ch;
    b.material_index = src.material_index;
    b.material_color_index = src.material_color_index;
    b.procedural_id = src.procedural_id;
    b.room_id_and_ped_density = src.room_id_and_ped_density;
    b.unk_flags = src.unk_flags;
    b.poly_flags = src.poly_flags;
    b.unknown_60h = src.unknown_60h;
    b.volume = src.volume;
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_resource::bounds::BoundsType;

    fn tri_geometry(origin: Vec3) -> Bounds {
        let mut g = BoundGeometry {
            vertices: vec![origin, origin + Vec3::X, origin + Vec3::Y, origin + Vec3::Z],
            ..Default::default()
        };
        g.polygons
            .push(BoundPolygon::Triangle(BoundPolygonTriangle {
                tri_area: 0.5,
                tri_index: [0, 1, 2],
                edge_index: [0xFFFF; 3],
            }));
        g.polygons
            .push(BoundPolygon::Triangle(BoundPolygonTriangle {
                tri_area: 0.5,
                tri_index: [0, 1, 3 | 0x8000],
                edge_index: [0xFFFF; 3],
            }));
        g.polygon_material_indices = vec![0, 1];
        g.materials = vec![Default::default(), Default::default()];
        cw_resource::bounds_write::new_bounds(
            BoundsType::Geometry,
            BoundsData::Geometry(Box::new(g)),
        )
    }

    fn composite(child: Bounds) -> Bounds {
        let mut c = cw_resource::bounds::BoundComposite::default();
        c.children.push(Some(child));
        cw_resource::bounds_write::new_bounds(
            BoundsType::Composite,
            BoundsData::Composite(Box::new(c)),
        )
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    #[test]
    fn bounds_are_addressed_root_first_then_children() {
        let root = composite(tri_geometry(Vec3::ZERO));
        assert!(bounds_ref(&root, 0).unwrap().composite().is_some());
        assert!(bounds_ref(&root, 1).unwrap().geometry().is_some());
        assert!(bounds_ref(&root, 2).is_none());
    }

    #[test]
    fn triangle_orientation_has_the_normal_as_z_axis() {
        let v = [Vec3::ZERO, Vec3::X, Vec3::Y];
        let q = tri_orientation(v);
        assert!(close(q * Vec3::Z, Vec3::Z));
        // a triangle facing +X: normal is +X
        let v = [Vec3::ZERO, Vec3::Y, Vec3::Z];
        let q = tri_orientation(v);
        assert!(close(q * Vec3::Z, Vec3::X), "{:?}", q * Vec3::Z);
        // the rotation is orthonormal
        assert!(((q * Vec3::X).dot(q * Vec3::Y)).abs() < 1e-5);
    }

    #[test]
    fn vertices_go_through_the_transform_of_their_bounds() {
        let mut child = tri_geometry(Vec3::ZERO);
        set_bounds_pose(
            &mut child,
            &Pose {
                position: Vec3::new(10.0, 0.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        );
        let root = composite(child);
        let b = bounds_ref(&root, 1).unwrap();
        assert!(close(
            vertex_world(b, 1).unwrap(),
            Vec3::new(11.0, 0.0, 0.0)
        ));
        assert!(close(
            raw_vertex(b, Vec3::new(11.0, 0.0, 0.0)).unwrap(),
            Vec3::X
        ));
    }

    #[test]
    fn moving_a_poly_moves_its_shared_vertices() {
        let mut child = tri_geometry(Vec3::ZERO);
        set_bounds_pose(
            &mut child,
            &Pose {
                position: Vec3::new(0.0, 5.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        );
        let before = poly_pose(poly_world(&child, 0).unwrap());
        let mut after = before;
        after.position += Vec3::new(2.0, 0.0, 0.0);
        let e = edit_poly(&child, 0, &before, &after).unwrap();
        assert_eq!(e.len(), 3);
        for (i, v) in &e {
            // the raw value moved by the same offset (the transform is a translation)
            let old = child.geometry().unwrap().vertices[*i];
            assert!(close(*v, old + Vec3::new(2.0, 0.0, 0.0)));
        }
        // the neighbour polygon shares vertices 0 and 1: they move with the edit
        let g = geometry_mut(&mut child).unwrap();
        for (i, v) in e {
            g.vertices[i] = v;
        }
        let n = poly_world(&child, 1).unwrap();
        assert!(close(n[0], Vec3::new(2.0, 5.0, 0.0)));
        assert!(close(n[2], Vec3::new(0.0, 5.0, 1.0)), "vertex 3 stays");
    }

    #[test]
    fn rotating_a_poly_turns_it_around_its_centre() {
        let b = tri_geometry(Vec3::new(1.0, 1.0, 0.0));
        let v = poly_world(&b, 0).unwrap();
        let before = poly_pose(v);
        let mut after = before;
        after.rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2) * before.rotation;
        let e = edit_poly(&b, 0, &before, &after).unwrap();
        let moved: Vec<Vec3> = e.iter().map(|(_, p)| *p).collect();
        assert!(close(centroid(&moved), before.position));
        // the corner at the origin side swings a quarter turn
        let rel = v[0] - before.position;
        let want = before.position + Quat::from_rotation_z(std::f32::consts::FRAC_PI_2) * rel;
        assert!(close(moved[0], want));
    }

    #[test]
    fn scaling_a_poly_follows_the_axes_of_its_orientation() {
        let b = tri_geometry(Vec3::ZERO);
        let v = poly_world(&b, 0).unwrap();
        let before = poly_pose(v);
        let mut after = before;
        after.scale = Vec3::splat(2.0);
        let e = edit_poly(&b, 0, &before, &after).unwrap();
        let moved: Vec<Vec3> = e.iter().map(|(_, p)| *p).collect();
        assert!(close(centroid(&moved), before.position));
        assert!(((moved[1] - moved[0]).length() - 2.0).abs() < 1e-4);
    }

    #[test]
    fn nearest_vertex_returns_the_index_and_distance() {
        let b = tri_geometry(Vec3::ZERO);
        let (i, d) = nearest_vertex(&b, 0, Vec3::new(0.95, 0.0, 0.0)).unwrap();
        assert_eq!(i, 1);
        assert!((d - 0.05).abs() < 1e-5);
    }

    #[test]
    fn cloned_polygon_has_its_own_vertices_and_the_same_material() {
        let mut b = tri_geometry(Vec3::ZERO);
        let g = geometry_mut(&mut b).unwrap();
        let n = clone_triangle(g, 1).unwrap();
        assert_eq!(n, 2);
        assert_eq!(g.vertices.len(), 7);
        assert_eq!(g.polygon_material_indices, vec![0, 1, 1]);
        let BoundPolygon::Triangle(t) = g.polygons[2] else {
            panic!("not a triangle");
        };
        assert_eq!(t.tri_index, [4, 5, 6 | 0x8000]);
        assert_eq!(t.edge_index, [0xFFFF; 3]);
        // same corners
        let a = poly_world(&b, 1).unwrap();
        let c = poly_world(&b, 2).unwrap();
        assert_eq!(a, c);
        // the original is untouched
        assert_eq!(b.geometry().unwrap().polygons.len(), 3);
    }

    #[test]
    fn blank_bounds_copy_only_the_common_fields() {
        let mut src = tri_geometry(Vec3::ONE);
        src.margin = 0.25;
        src.volume = 3.0;
        src.box_min = Vec3::splat(-2.0);
        set_bounds_pose(
            &mut src,
            &Pose {
                position: Vec3::splat(9.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        );
        let b = blank_like(&src);
        assert_eq!(b.bounds_type, BoundsType::Geometry);
        assert_eq!(b.margin, 0.25);
        assert_eq!(b.volume, 3.0);
        assert_eq!(b.box_min, Vec3::splat(-2.0));
        assert_eq!(b.transform, Mat4::IDENTITY);
        assert!(b.geometry().unwrap().polygons.is_empty());
    }

    #[test]
    fn collision_tris_know_their_bounds() {
        let root = composite(tri_geometry(Vec3::ZERO));
        let mut tris = Vec::new();
        let mut ids = Vec::new();
        crate::collision::collect_collision_tris_ids(&root, Mat4::IDENTITY, &mut tris, &mut ids);
        assert_eq!(tris.len(), 2);
        assert_eq!(ids, vec![1, 1]);
        assert_eq!(tris[1].poly, 1);
    }
}
