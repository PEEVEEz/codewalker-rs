//! World collision streaming: loads the `.ybn` files overlapping the camera (through the cache's
//! bounds store grid) and converts them to triangle meshes with a collision material per triangle.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use cw_core::glam::{Mat4, Vec3};
use cw_resource::bounds::{BoundPolygon, Bounds, BoundsData, BoundsMaterialTypes};
use cw_rpf::RpfManager;

use crate::cache::GameFileCache;
use crate::types::LoadState;
use crate::world::World;

/// One collision triangle in world space.
#[derive(Clone, Copy, Debug)]
pub struct CollisionTri {
    /// Corners.
    pub v: [Vec3; 3],
    /// Material type index (`BoundMaterial::material_type`).
    pub material: u8,
    /// Polygon index inside its geometry bound.
    pub poly: u32,
}

impl CollisionTri {
    /// Unit normal (zero for degenerate triangles).
    pub fn normal(&self) -> Vec3 {
        (self.v[1] - self.v[0])
            .cross(self.v[2] - self.v[0])
            .normalize_or_zero()
    }
}

/// The triangles of one ybn.
#[derive(Clone, Debug, Default)]
pub struct CollisionMesh {
    /// Name hash of the ybn.
    pub name: u32,
    /// Triangles (world space).
    pub tris: Vec<CollisionTri>,
    /// Bounding box minimum.
    pub min: Vec3,
    /// Bounding box maximum.
    pub max: Vec3,
}

/// Triangulate a bound with a material per triangle (`BoundsData::Composite` children are placed
/// by their transforms).
pub fn collect_collision_tris(b: &Bounds, m: Mat4, out: &mut Vec<CollisionTri>) {
    collect_inner(b, m, 0, out, &mut None);
}

/// [`collect_collision_tris`] that also records, for every triangle, the bounds it belongs to:
/// 0 for the root, `i + 1` for the child `i` of a composite root (the numbering of the project's
/// `ItemKind::Bounds`). Triangles of deeper bounds count for their top level child.
pub fn collect_collision_tris_ids(
    b: &Bounds,
    m: Mat4,
    out: &mut Vec<CollisionTri>,
    ids: &mut Vec<u16>,
) {
    collect_inner(b, m, 0, out, &mut Some(ids));
}

fn collect_inner(
    b: &Bounds,
    m: Mat4,
    id: u16,
    out: &mut Vec<CollisionTri>,
    ids: &mut Option<&mut Vec<u16>>,
) {
    let start = out.len();
    match &b.data {
        BoundsData::Composite(c) => {
            for (i, ch) in c.children.iter().enumerate() {
                if let Some(ch) = ch {
                    // only the children of the root are addressable
                    let cid = if id == 0 { (i + 1) as u16 } else { id };
                    collect_inner(ch, m * ch.transform, cid, out, ids);
                }
            }
        }
        BoundsData::Geometry(_) | BoundsData::Bvh(_) => {
            let Some(g) = b.geometry() else { return };
            for (i, poly) in g.polygons.iter().enumerate() {
                if let BoundPolygon::Triangle(t) = poly {
                    let idx = [t.vert_index(0), t.vert_index(1), t.vert_index(2)];
                    if idx.iter().any(|&k| k >= g.vertices.len()) {
                        continue;
                    }
                    out.push(CollisionTri {
                        v: [
                            m.transform_point3(g.vertex_pos(idx[0] as i32)),
                            m.transform_point3(g.vertex_pos(idx[1] as i32)),
                            m.transform_point3(g.vertex_pos(idx[2] as i32)),
                        ],
                        material: g.material(i).material_type(),
                        poly: i as u32,
                    });
                }
            }
            // primitive polygons (spheres, boxes ...) are approximated like the viewers do
            if g.polygons
                .iter()
                .any(|p| !matches!(p, BoundPolygon::Triangle(_)))
            {
                let all = b.to_triangles();
                let tri_count = g
                    .polygons
                    .iter()
                    .filter(|p| matches!(p, BoundPolygon::Triangle(_)))
                    .count();
                for t in all.into_iter().skip(tri_count) {
                    out.push(CollisionTri {
                        v: t.map(|p| m.transform_point3(p)),
                        material: 0,
                        poly: u32::MAX,
                    });
                }
            }
        }
        _ => {
            for t in b.to_triangles() {
                out.push(CollisionTri {
                    v: t.map(|p| m.transform_point3(p)),
                    material: 0,
                    poly: u32::MAX,
                });
            }
        }
    }
    // the composite recursion already recorded its children
    if let Some(ids) = ids
        && !matches!(b.data, BoundsData::Composite(_))
    {
        ids.extend(std::iter::repeat_n(id, out.len() - start));
    }
}

impl CollisionMesh {
    /// Build the mesh of a loaded bound.
    pub fn from_bounds(name: u32, b: &Bounds) -> Self {
        let mut tris = Vec::new();
        collect_collision_tris(b, Mat4::IDENTITY, &mut tris);
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        for t in &tris {
            for p in &t.v {
                min = min.min(*p);
                max = max.max(*p);
            }
        }
        Self {
            name,
            tris,
            min,
            max,
        }
    }

    /// Closest ray hit: `(t, triangle index)` with `t` in units of `dir`.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<(f32, usize)> {
        let mut best: Option<(f32, usize)> = None;
        for (i, t) in self.tris.iter().enumerate() {
            if let Some(d) = ray_triangle(origin, dir, t.v[0], t.v[1], t.v[2])
                && d <= max_t
                && best.is_none_or(|(b, _)| d < b)
            {
                best = Some((d, i));
            }
        }
        best
    }
}

/// Double sided Moeller-Trumbore ray / triangle test; returns `t` (units of `dir`).
pub fn ray_triangle(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 0.0).then_some(t)
}

/// Load `materials.dat` / `materialfx.dat` (collision material names and colours).
pub fn load_material_types(rpf: &RpfManager, enable_dlc: bool) -> BoundsMaterialTypes {
    let text = |p: &str| {
        rpf.get_file_data(p).and_then(|r| r.ok()).map(|d| {
            String::from_utf8_lossy(&d)
                .trim_start_matches('\u{feff}')
                .to_string()
        })
    };
    let fx = text("common.rpf\\data\\effects\\materialfx.dat");
    let mut mats = None;
    if enable_dlc {
        mats = text("update\\update.rpf\\common\\data\\materials\\materials.dat");
    }
    let mats = mats
        .or_else(|| text("common.rpf\\data\\materials\\materials.dat"))
        .unwrap_or_default();
    BoundsMaterialTypes::from_dat(&mats, fx.as_deref())
}

/// Streams the collision of the world around a position.
pub struct CollisionStreamer {
    meshes: HashMap<u32, Arc<CollisionMesh>>,
    empty: std::collections::HashSet<u32>,
    last_used: HashMap<u32, u64>,
    frame: u64,
    /// Meshes kept before the least recently used are dropped.
    pub max_meshes: usize,
    /// Meshes built per call at most.
    pub build_budget: usize,
    /// Bounds store layers 0, 1 and 2 to show (`GetItems(..., layers)`); other layers always pass.
    pub layers: [bool; 3],
}

impl Default for CollisionStreamer {
    fn default() -> Self {
        Self {
            meshes: HashMap::new(),
            empty: Default::default(),
            last_used: HashMap::new(),
            frame: 0,
            max_meshes: 1500,
            build_budget: 6,
            layers: [true; 3],
        }
    }
}

impl CollisionStreamer {
    /// Forget everything (game reload).
    pub fn clear(&mut self) {
        self.meshes.clear();
        self.empty.clear();
        self.last_used.clear();
    }

    /// Number of resident meshes.
    pub fn len(&self) -> usize {
        self.meshes.len()
    }

    /// True when no mesh is resident.
    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }

    /// Request the ybns of the bounds store items within `radius` of `pos` and return the meshes
    /// ready so far. Missing ones are loaded in the background and show up in later calls.
    pub fn update(
        &mut self,
        world: &World,
        cache: &GameFileCache,
        pos: Vec3,
        radius: f32,
    ) -> Vec<Arc<CollisionMesh>> {
        self.frame += 1;
        let r = Vec3::splat(radius);
        let mut items: Vec<(f32, u32)> = world
            .bounds_in_box(pos - r, pos + r)
            .iter()
            .filter(|b| b.layer >= 3 || self.layers[b.layer as usize])
            .map(|b| {
                let c = (b.min + b.max) * 0.5;
                (c.distance_squared(pos), b.name.0)
            })
            .collect();
        items.sort_by(|a, b| a.0.total_cmp(&b.0));
        items.dedup_by_key(|i| i.1);
        let start = Instant::now();
        let mut built = 0;
        let mut out = Vec::new();
        for (_, h) in items {
            if self.empty.contains(&h) {
                continue;
            }
            if let Some(m) = self.meshes.get(&h) {
                self.last_used.insert(h, self.frame);
                out.push(m.clone());
                continue;
            }
            if built >= self.build_budget || start.elapsed().as_millis() > 8 {
                // still request so the file gets loaded
                let _ = cache.request_ybn(h);
                continue;
            }
            match cache.request_ybn(h) {
                LoadState::Loaded(b) => {
                    let m = Arc::new(CollisionMesh::from_bounds(h, &b));
                    built += 1;
                    if m.tris.is_empty() {
                        self.empty.insert(h);
                    } else {
                        self.last_used.insert(h, self.frame);
                        self.meshes.insert(h, m.clone());
                        out.push(m);
                    }
                }
                LoadState::Missing | LoadState::Error(_) => {
                    self.empty.insert(h);
                }
                LoadState::Pending => {}
            }
        }
        if self.meshes.len() > self.max_meshes {
            let cutoff = self.frame.saturating_sub(120);
            let used = &self.last_used;
            self.meshes
                .retain(|h, _| used.get(h).copied().unwrap_or(0) >= cutoff);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_hits_triangle_both_sides() {
        let (a, b, c) = (
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
        );
        let t = ray_triangle(Vec3::new(0.5, 0.5, 5.0), Vec3::new(0.0, 0.0, -1.0), a, b, c);
        assert!((t.unwrap() - 5.0).abs() < 1e-5);
        let t = ray_triangle(Vec3::new(0.5, 0.5, -3.0), Vec3::new(0.0, 0.0, 1.0), a, b, c);
        assert!((t.unwrap() - 3.0).abs() < 1e-5);
        assert!(
            ray_triangle(Vec3::new(1.9, 1.9, 5.0), Vec3::new(0.0, 0.0, -1.0), a, b, c).is_none()
        );
        assert!(
            ray_triangle(Vec3::new(0.5, 0.5, 5.0), Vec3::new(0.0, 0.0, 1.0), a, b, c).is_none()
        );
    }

    #[test]
    fn mesh_raycast_picks_nearest() {
        let tri = |z: f32| CollisionTri {
            v: [
                Vec3::new(-1.0, -1.0, z),
                Vec3::new(1.0, -1.0, z),
                Vec3::new(0.0, 1.0, z),
            ],
            material: 0,
            poly: 0,
        };
        let m = CollisionMesh {
            tris: vec![tri(0.0), tri(2.0)],
            ..Default::default()
        };
        let (t, i) = m
            .raycast(Vec3::new(0.0, 0.0, 10.0), Vec3::new(0.0, 0.0, -1.0), 100.0)
            .unwrap();
        assert_eq!(i, 1);
        assert!((t - 8.0).abs() < 1e-5);
    }
}
