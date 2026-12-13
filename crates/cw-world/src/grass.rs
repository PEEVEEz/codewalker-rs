//! Grass instance batches of loaded ymaps (`YmapGrassInstanceBatch`).
//!
//! A batch is an axis aligned box with up to thousands of 16 byte instances: 16 bit position
//! relative to the box, packed normal, colour, scale and ambient occlusion. All batches of a ymap
//! draw one archetype (the grass blade drawable).

use std::sync::Arc;

use cw_core::glam::{Vec3, Vec4};
use cw_meta::YmapFile;
use cw_meta::ymap::GrassInstanceData;

/// One grass batch ready for rendering.
#[derive(Clone, Debug)]
pub struct GrassBatchRef {
    /// Hash of the ymap the batch belongs to.
    pub ymap: u32,
    /// Index of the batch in the ymap.
    pub index: usize,
    /// Archetype (drawable) of the grass blade.
    pub archetype: u32,
    /// Box minimum.
    pub aabb_min: Vec3,
    /// Box maximum.
    pub aabb_max: Vec3,
    /// `x`: min scale, `y`: max scale, `z`: ?
    pub scale_range: Vec3,
    /// Draw distance.
    pub lod_dist: f32,
    /// Distance where the fade starts.
    pub lod_fade_start_dist: f32,
    /// Range over which instances fade out.
    pub lod_inst_fade_range: f32,
    /// 0..1: how much instances follow the terrain normal.
    pub orient_to_terrain: f32,
    /// Instances.
    pub instances: Arc<Vec<GrassInstanceData>>,
}

impl GrassBatchRef {
    /// Stable identity of the batch.
    pub fn key(&self) -> (u32, usize) {
        (self.ymap, self.index)
    }

    /// Centre of the box.
    pub fn center(&self) -> Vec3 {
        (self.aabb_min + self.aabb_max) * 0.5
    }

    /// Radius of the sphere around the box.
    pub fn radius(&self) -> f32 {
        (self.aabb_max - self.aabb_min).length() * 0.5
    }

    /// World position of an instance (`aabbMin + delta * p / 65535`).
    pub fn instance_position(&self, i: &GrassInstanceData) -> Vec3 {
        let d = self.aabb_max - self.aabb_min;
        let p = Vec3::new(
            i.position[0] as f32,
            i.position[1] as f32,
            i.position[2] as f32,
        ) / 65535.0;
        self.aabb_min + d * p
    }
}

/// Decode the packed instance normal (`x`, `y` bytes, z reconstructed).
pub fn instance_normal(i: &GrassInstanceData) -> Vec3 {
    let x = i.normal_x as f32 * (2.0 / 255.0) - 1.0;
    let y = i.normal_y as f32 * (2.0 / 255.0) - 1.0;
    let z = (1.0 - x * x - y * y).max(0.0).sqrt();
    Vec3::new(x, y, z)
}

/// Collect the grass batches of the given ymaps that are within `range` (plus the batch lod
/// distance) of `pos`.
pub fn collect_batches(
    ymaps: &[(u32, Arc<YmapFile>)],
    pos: Vec3,
    dist_mult: f32,
) -> Vec<GrassBatchRef> {
    collect_batches_filtered(ymaps, pos, dist_mult, &|_| false)
}

/// Like [`collect_batches`], but batches for which `have(key)` is true come back with an empty
/// instance list (the caller already holds their data), which avoids copying every frame.
pub fn collect_batches_filtered(
    ymaps: &[(u32, Arc<YmapFile>)],
    pos: Vec3,
    dist_mult: f32,
    have: &dyn Fn((u32, usize)) -> bool,
) -> Vec<GrassBatchRef> {
    let mut out = Vec::new();
    for (hash, y) in ymaps {
        for (index, b) in y.grass_batches.iter().enumerate() {
            let d = &b.batch;
            let min = d.aabb_min.truncate();
            let max = d.aabb_max.truncate();
            let lod = d.lod_dist as f32 * dist_mult;
            // CodeWalker reduces the distance a bit for performance
            let r = lod * 0.75;
            if pos.x < min.x - r
                || pos.x > max.x + r
                || pos.y < min.y - r
                || pos.y > max.y + r
                || pos.z < min.z - r
                || pos.z > max.z + r
            {
                continue;
            }
            if b.instances.is_empty() {
                continue;
            }
            out.push(GrassBatchRef {
                ymap: *hash,
                index,
                archetype: d.archetype_name,
                aabb_min: min,
                aabb_max: max,
                scale_range: d.scale_range,
                lod_dist: lod,
                lod_fade_start_dist: d.lod_fade_start_dist,
                lod_inst_fade_range: d.lod_inst_fade_range,
                orient_to_terrain: d.orient_to_terrain,
                instances: if have((*hash, index)) {
                    Arc::new(Vec::new())
                } else {
                    Arc::new(b.instances.clone())
                },
            });
        }
    }
    out
}

/// Unused helper kept for symmetry with the C# `Vector4` AABB fields.
pub fn aabb_w(v: Vec4) -> f32 {
    v.w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_and_normal_decode() {
        let b = GrassBatchRef {
            ymap: 1,
            index: 0,
            archetype: 0,
            aabb_min: Vec3::new(0.0, 0.0, 0.0),
            aabb_max: Vec3::new(10.0, 20.0, 30.0),
            scale_range: Vec3::ONE,
            lod_dist: 100.0,
            lod_fade_start_dist: 50.0,
            lod_inst_fade_range: 10.0,
            orient_to_terrain: 0.0,
            instances: Arc::new(vec![]),
        };
        let i = GrassInstanceData {
            position: [65535, 0, 32768],
            normal_x: 127,
            normal_y: 128,
            ..Default::default()
        };
        let p = b.instance_position(&i);
        assert!((p.x - 10.0).abs() < 1e-3 && p.y == 0.0 && (p.z - 15.0).abs() < 0.01);
        let n = instance_normal(&i);
        assert!((n.length() - 1.0).abs() < 0.05 && n.z > 0.99);
    }
}
