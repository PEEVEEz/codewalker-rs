//! Axis aligned bounding boxes, rays and frustum culling.

use glam::{Mat4, Vec3, Vec4};

/// A ray with origin and (not necessarily normalised) direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    /// Origin.
    pub origin: Vec3,
    /// Direction.
    pub dir: Vec3,
}

impl Ray {
    /// Point at parameter `t`.
    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.dir * t
    }

    /// Transform the ray by a matrix. The direction is not renormalised, so
    /// the parameter `t` stays valid in both spaces.
    pub fn transformed(&self, m: &Mat4) -> Ray {
        Ray {
            origin: m.transform_point3(self.origin),
            dir: m.transform_vector3(self.dir),
        }
    }
}

/// Axis aligned bounding box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    /// Minimum corner.
    pub min: Vec3,
    /// Maximum corner.
    pub max: Vec3,
}

impl Aabb {
    /// An empty (inverted) box, the identity of [`Aabb::union`].
    pub const EMPTY: Aabb = Aabb {
        min: Vec3::splat(f32::INFINITY),
        max: Vec3::splat(f32::NEG_INFINITY),
    };

    /// Create from corners.
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    /// Smallest box containing all points ([`Aabb::EMPTY`] for none).
    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Self {
        let mut b = Self::EMPTY;
        for p in points {
            b.min = b.min.min(p);
            b.max = b.max.max(p);
        }
        b
    }

    /// True when min <= max on all axes.
    pub fn is_valid(&self) -> bool {
        self.min.cmple(self.max).all() && self.min.is_finite() && self.max.is_finite()
    }

    /// Box centre.
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// Half size.
    pub fn half_extents(&self) -> Vec3 {
        (self.max - self.min) * 0.5
    }

    /// Radius of the bounding sphere around the centre.
    pub fn radius(&self) -> f32 {
        self.half_extents().length()
    }

    /// Union of two boxes.
    pub fn union(&self, o: &Aabb) -> Aabb {
        Aabb {
            min: self.min.min(o.min),
            max: self.max.max(o.max),
        }
    }

    /// The 8 corners.
    pub fn corners(&self) -> [Vec3; 8] {
        let (a, b) = (self.min, self.max);
        [
            Vec3::new(a.x, a.y, a.z),
            Vec3::new(b.x, a.y, a.z),
            Vec3::new(b.x, b.y, a.z),
            Vec3::new(a.x, b.y, a.z),
            Vec3::new(a.x, a.y, b.z),
            Vec3::new(b.x, a.y, b.z),
            Vec3::new(b.x, b.y, b.z),
            Vec3::new(a.x, b.y, b.z),
        ]
    }

    /// World space box that contains this box transformed by `m`.
    pub fn transformed(&self, m: &Mat4) -> Aabb {
        if !self.is_valid() {
            return *self;
        }
        Aabb::from_points(self.corners().into_iter().map(|c| m.transform_point3(c)))
    }

    /// Slab test. Returns the entry distance `t >= 0` (0 when the origin is inside).
    pub fn ray_intersect(&self, ray: &Ray) -> Option<f32> {
        let mut t_min = 0.0f32;
        let mut t_max = f32::INFINITY;
        for axis in 0..3 {
            let o = ray.origin[axis];
            let d = ray.dir[axis];
            if d.abs() < 1e-12 {
                if o < self.min[axis] || o > self.max[axis] {
                    return None;
                }
            } else {
                let inv = 1.0 / d;
                let mut t0 = (self.min[axis] - o) * inv;
                let mut t1 = (self.max[axis] - o) * inv;
                if t0 > t1 {
                    std::mem::swap(&mut t0, &mut t1);
                }
                t_min = t_min.max(t0);
                t_max = t_max.min(t1);
                if t_min > t_max {
                    return None;
                }
            }
        }
        Some(t_min)
    }

    /// Ray test against this box placed in the world by `transform` (an oriented box test).
    /// The returned distance is in units of `ray.dir` length.
    pub fn ray_intersect_transformed(&self, transform: &Mat4, ray: &Ray) -> Option<f32> {
        if transform.determinant().abs() < 1e-20 {
            return None;
        }
        let local = ray.transformed(&transform.inverse());
        self.ray_intersect(&local)
    }

    /// Append the 12 edges as line list vertices.
    pub fn edges(&self) -> [(Vec3, Vec3); 12] {
        let c = self.corners();
        [
            (c[0], c[1]),
            (c[1], c[2]),
            (c[2], c[3]),
            (c[3], c[0]),
            (c[4], c[5]),
            (c[5], c[6]),
            (c[6], c[7]),
            (c[7], c[4]),
            (c[0], c[4]),
            (c[1], c[5]),
            (c[2], c[6]),
            (c[3], c[7]),
        ]
    }
}

/// View frustum planes (left, right, bottom, top, near) for conservative culling.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    planes: [Vec4; 5],
}

impl Frustum {
    /// Extract the planes from a view-projection matrix with wgpu clip space (z in 0..1).
    /// Works for both normal and reverse-Z (infinite far plane) projections.
    pub fn from_view_proj(m: &Mat4) -> Self {
        let r0 = m.row(0);
        let r1 = m.row(1);
        let r2 = m.row(2);
        let r3 = m.row(3);
        let mut planes = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r3 - r2];
        // For a regular (non reverse) projection the near plane is r2, detect via clip of a point
        // is not needed: callers use reverse-Z. Normalise for distance tests.
        for p in planes.iter_mut() {
            let l = p.truncate().length();
            if l > 1e-12 {
                *p /= l;
            }
        }
        Self { planes }
    }

    /// True if the box may be visible (conservative).
    pub fn intersects_aabb(&self, b: &Aabb) -> bool {
        if !b.is_valid() {
            return true;
        }
        let c = b.center();
        let e = b.half_extents();
        for p in &self.planes {
            let n = p.truncate();
            let r = e.x * n.x.abs() + e.y * n.y.abs() + e.z * n.z.abs();
            if n.dot(c) + p.w < -r {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_box() -> Aabb {
        Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0))
    }

    #[test]
    fn ray_hits_box_front() {
        let r = Ray {
            origin: Vec3::new(-5.0, 0.0, 0.0),
            dir: Vec3::X,
        };
        let t = unit_box().ray_intersect(&r).unwrap();
        assert!((t - 4.0).abs() < 1e-5);
    }

    #[test]
    fn ray_misses_box() {
        let r = Ray {
            origin: Vec3::new(-5.0, 3.0, 0.0),
            dir: Vec3::X,
        };
        assert!(unit_box().ray_intersect(&r).is_none());
        // pointing away
        let r = Ray {
            origin: Vec3::new(-5.0, 0.0, 0.0),
            dir: -Vec3::X,
        };
        assert!(unit_box().ray_intersect(&r).is_none());
    }

    #[test]
    fn ray_inside_box_gives_zero() {
        let r = Ray {
            origin: Vec3::ZERO,
            dir: Vec3::Z,
        };
        assert_eq!(unit_box().ray_intersect(&r), Some(0.0));
    }

    #[test]
    fn ray_parallel_outside_slab() {
        let r = Ray {
            origin: Vec3::new(0.0, 0.0, 5.0),
            dir: Vec3::X,
        };
        assert!(unit_box().ray_intersect(&r).is_none());
    }

    #[test]
    fn transformed_box_hit_matches_world_distance() {
        let m =
            Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)) * Mat4::from_scale(Vec3::splat(2.0));
        let r = Ray {
            origin: Vec3::ZERO,
            dir: Vec3::X,
        };
        // box spans x in [8, 12] in world
        let t = unit_box().ray_intersect_transformed(&m, &r).unwrap();
        assert!((t - 8.0).abs() < 1e-4);
        assert!((r.at(t).x - 8.0).abs() < 1e-4);
    }

    #[test]
    fn rotated_box_obb_test() {
        // thin box rotated 45 degrees around Z: a ray along +X at y=1 misses a long thin axis-aligned box
        // but hits when rotated.
        let thin = Aabb::new(Vec3::new(-3.0, -0.1, -1.0), Vec3::new(3.0, 0.1, 1.0));
        let rot = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let r = Ray {
            origin: Vec3::new(-10.0, 1.5, 0.0),
            dir: Vec3::X,
        };
        assert!(
            thin.ray_intersect_transformed(&Mat4::IDENTITY, &r)
                .is_none()
        );
        assert!(thin.ray_intersect_transformed(&rot, &r).is_some());
    }

    #[test]
    fn transformed_aabb_contains_corners() {
        let m = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let b = unit_box().transformed(&m);
        assert!((b.max.x - 2f32.sqrt()).abs() < 1e-5);
        assert!((b.max.z - 1.0).abs() < 1e-5);
    }

    #[test]
    fn union_with_empty() {
        let b = Aabb::EMPTY.union(&unit_box());
        assert_eq!(b, unit_box());
        assert!(!Aabb::EMPTY.is_valid());
    }

    #[test]
    fn frustum_culls() {
        let view = Mat4::look_to_rh(Vec3::ZERO, Vec3::Y, Vec3::Z);
        let proj = Mat4::perspective_infinite_reverse_rh(1.0, 1.0, 0.1);
        let f = Frustum::from_view_proj(&(proj * view));
        // in front
        assert!(f.intersects_aabb(&Aabb::new(
            Vec3::new(-1.0, 10.0, -1.0),
            Vec3::new(1.0, 12.0, 1.0)
        )));
        // behind
        assert!(!f.intersects_aabb(&Aabb::new(
            Vec3::new(-1.0, -12.0, -1.0),
            Vec3::new(1.0, -10.0, 1.0)
        )));
        // far to the side
        assert!(!f.intersects_aabb(&Aabb::new(
            Vec3::new(500.0, 10.0, -1.0),
            Vec3::new(502.0, 12.0, 1.0)
        )));
        // very far away in front is still visible (infinite far plane)
        assert!(f.intersects_aabb(&Aabb::new(
            Vec3::new(-1.0, 90000.0, -1.0),
            Vec3::new(1.0, 90002.0, 1.0)
        )));
    }
}
