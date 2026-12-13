//! Ymap editing helpers from `YmapFile.cs`: root entity list, `CalcFlags`, `CalcExtents` and
//! keeping the raw `CMapData` in sync with the typed fields before saving.

use glam::{Quat, Vec3};

use cw_meta::YmapFile;
use cw_meta::ymap::LODTYPE_ORPHAN_HD;

/// Archetype data needed for extents: bounding box, bounding sphere radius and LOD distance.
#[derive(Clone, Copy, Debug)]
pub struct ArchetypeBounds {
    /// Box min.
    pub bb_min: Vec3,
    /// Box max.
    pub bb_max: Vec3,
    /// Sphere radius.
    pub bs_radius: f32,
    /// LOD distance.
    pub lod_dist: f32,
}

/// Rebuild `root_entities` and the `parent` links (same rule as the reader's hierarchy build).
pub fn rebuild_roots(y: &mut YmapFile) {
    let n = y.all_entities.len();
    y.root_entities.clear();
    for i in 0..n {
        let pi = y.all_entities[i].def.parent_index;
        let child = y.all_entities[i].def.clone();
        let mut parent = None;
        if pi >= 0 && (pi as usize) < n && !child.lod_in_parent_ymap() && pi as usize != i {
            let p = &y.all_entities[pi as usize].def;
            let orphan_rule =
                p.lod_level == LODTYPE_ORPHAN_HD && child.lod_level != LODTYPE_ORPHAN_HD;
            if !(p.lod_level <= child.lod_level || orphan_rule) {
                parent = Some(pi as usize);
            }
        }
        y.all_entities[i].parent = parent;
        if parent.is_none() {
            y.root_entities.push(i);
        }
    }
}

/// `CalcFlags`: returns `(flags, content_flags)` and stores them. True when they changed.
pub fn calc_flags(y: &mut YmapFile) -> bool {
    let mut flags = 0u32;
    let mut cflags = 0u32;
    for e in &y.all_entities {
        match e.def.lod_level {
            0 | 5 => cflags |= 1,
            1 => {
                cflags |= 2;
                flags |= 2;
            }
            2 => {
                cflags |= 16;
                flags |= 2;
            }
            3 | 4 | 6 => {
                cflags |= 4 | 16;
                flags |= 2;
            }
            _ => {}
        }
        if e.mlo.is_some() {
            cflags |= 8;
        }
    }
    if !y.physics_dictionaries.is_empty() {
        cflags |= 64;
    }
    if !y.grass_batches.is_empty() {
        cflags |= 1024;
    }
    if !y.lod_light_directions.is_empty() {
        cflags |= 128;
    }
    if !y.distant_lod_light_positions.is_empty() {
        flags |= 2;
        cflags |= 256;
    }
    if !y.box_occluders.is_empty() || !y.occlude_models.is_empty() {
        cflags |= 32;
    }
    let changed = y.flags != flags || y.content_flags != cflags;
    y.flags = flags;
    y.content_flags = cflags;
    y.cmap_data.flags = flags;
    y.cmap_data.content_flags = cflags;
    changed
}

fn corners(a: Vec3, b: Vec3) -> [Vec3; 8] {
    [
        a,
        Vec3::new(a.x, a.y, b.z),
        Vec3::new(a.x, b.y, a.z),
        Vec3::new(a.x, b.y, b.z),
        Vec3::new(b.x, a.y, a.z),
        Vec3::new(b.x, a.y, b.z),
        Vec3::new(b.x, b.y, a.z),
        b,
    ]
}

/// `CalcExtents`: entity and streaming extents from entities (archetype boxes), grass, car
/// generators, LOD lights and occluders. True when they changed.
pub fn calc_extents(y: &mut YmapFile, arch: &dyn Fn(u32) -> Option<ArchetypeBounds>) -> bool {
    let mut emin = Vec3::splat(f32::MAX);
    let mut emax = Vec3::splat(f32::MIN);
    let mut smin = Vec3::splat(f32::MAX);
    let mut smax = Vec3::splat(f32::MIN);
    for e in &y.all_entities {
        let d = &e.def;
        let a = arch(d.archetype_name);
        let scale = d.scale();
        let ori: Quat = if e.mlo.is_some() {
            let r = d.rotation;
            Quat::from_xyzw(r.x, r.y, r.z, r.w)
        } else {
            d.orientation()
        };
        let mut loddist = d.lod_dist;
        let bsr = a.map(|a| a.bs_radius * scale.x.max(scale.z)).unwrap_or(1.0);
        let mut bbmin = d.position - bsr;
        let mut bbmax = d.position + bsr;
        let mut sbmin = bbmin - loddist;
        let mut sbmax = bbmax + loddist;
        if let Some(a) = a {
            if loddist <= 0.0 {
                loddist = a.lod_dist;
            }
            let c = corners(a.bb_min * scale, a.bb_max * scale);
            let s = corners(a.bb_min * scale - loddist, a.bb_max * scale + loddist);
            bbmin = Vec3::splat(f32::MAX);
            bbmax = Vec3::splat(f32::MIN);
            sbmin = Vec3::splat(f32::MAX);
            sbmax = Vec3::splat(f32::MIN);
            for j in 0..8 {
                let corn = ori * c[j] + d.position;
                bbmin = bbmin.min(corn);
                bbmax = bbmax.max(corn);
                let corn = ori * s[j] + d.position;
                sbmin = sbmin.min(corn);
                sbmax = sbmax.max(corn);
            }
        }
        emin = emin.min(bbmin);
        emax = emax.max(bbmax);
        smin = smin.min(sbmin);
        smax = smax.max(sbmax);
    }
    for g in &y.grass_batches {
        let a = g.batch.aabb_min.truncate();
        let b = g.batch.aabb_max.truncate();
        let ld = g.batch.lod_dist as f32;
        emin = emin.min(a);
        emax = emax.max(b);
        smin = smin.min(a - ld);
        smax = smax.max(b + ld);
    }
    for c in &y.car_generators {
        let len = c.perpendicular_length;
        emin = emin.min(c.position - len);
        emax = emax.max(c.position + len);
        smin = smin.min(c.position - len * 2.0);
        smax = smax.max(c.position + len * 2.0);
    }
    if !y.distant_lod_light_positions.is_empty() {
        let mut a = Vec3::splat(f32::MAX);
        let mut b = Vec3::splat(f32::MIN);
        for p in &y.distant_lod_light_positions {
            a = a.min(*p);
            b = b.max(*p);
        }
        emin = emin.min(a - 20.0);
        emax = emax.max(b + 20.0);
        smin = smin.min(a - 3000.0);
        smax = smax.max(b + 3000.0);
    }
    for b in &y.box_occluders {
        let siz = b.size().length() * 0.5;
        let p = b.position();
        emin = emin.min(p - siz);
        emax = emax.max(p + siz);
        smin = smin.min(p - siz);
        smax = smax.max(p + siz);
    }
    for m in &y.occlude_models {
        emin = emin.min(m.bmin);
        emax = emax.max(m.bmax);
        smin = smin.min(m.bmin);
        smax = smax.max(m.bmax);
    }
    let changed = y.entities_extents_min != emin
        || y.entities_extents_max != emax
        || y.streaming_extents_min != smin
        || y.streaming_extents_max != smax;
    y.entities_extents_min = emin;
    y.entities_extents_max = emax;
    y.streaming_extents_min = smin;
    y.streaming_extents_max = smax;
    sync_cmap(y);
    changed
}

/// Copy the typed header fields (name, parent, flags, extents) into `cmap_data` so writers that
/// read either representation see the same values.
pub fn sync_cmap(y: &mut YmapFile) {
    let h = |s: &str| {
        if s.is_empty() {
            0
        } else if let Some(hex) = s.strip_prefix("hash_") {
            u32::from_str_radix(hex, 16).unwrap_or(0)
        } else {
            cw_core::JenkIndex::global().ensure(s)
        }
    };
    y.cmap_data.name = h(&y.name);
    y.cmap_data.parent = h(&y.parent);
    y.cmap_data.flags = y.flags;
    y.cmap_data.content_flags = y.content_flags;
    y.cmap_data.streaming_extents_min = y.streaming_extents_min;
    y.cmap_data.streaming_extents_max = y.streaming_extents_max;
    y.cmap_data.entities_extents_min = y.entities_extents_min;
    y.cmap_data.entities_extents_max = y.entities_extents_max;
}

/// `SetName` from a file path: the ymap name is the file name without extension.
pub fn set_ymap_name_from_file(y: &mut YmapFile, file_name: &str) {
    let stem = file_name.split('.').next().unwrap_or(file_name).to_string();
    y.name = stem;
    sync_cmap(y);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::items::{new_car_gen, new_entity_def, ymap_entity};

    #[test]
    fn flags_and_extents() {
        let mut y = YmapFile::default();
        y.all_entities
            .push(ymap_entity(new_entity_def(Vec3::new(10.0, 0.0, 0.0))));
        y.car_generators
            .push(new_car_gen(Vec3::new(-5.0, 0.0, 0.0)));
        assert!(calc_flags(&mut y));
        assert_eq!(y.content_flags, 1);
        assert_eq!(y.flags, 0);
        let arch = |_h: u32| {
            Some(ArchetypeBounds {
                bb_min: Vec3::splat(-1.0),
                bb_max: Vec3::splat(1.0),
                bs_radius: 1.7,
                lod_dist: 100.0,
            })
        };
        assert!(calc_extents(&mut y, &arch));
        assert_eq!(y.entities_extents_max, Vec3::new(11.0, 2.6, 2.6));
        assert_eq!(y.streaming_extents_max, Vec3::new(211.0, 201.0, 201.0));
        assert_eq!(y.cmap_data.entities_extents_max, y.entities_extents_max);
        assert!((y.entities_extents_min.x - -7.6).abs() < 1e-4);
    }

    #[test]
    fn roots_follow_parent_index() {
        let mut y = YmapFile::default();
        let mut lod = new_entity_def(Vec3::ZERO);
        lod.lod_level = 1;
        let mut hd = new_entity_def(Vec3::ZERO);
        hd.lod_level = 0;
        hd.parent_index = 0;
        y.all_entities.push(ymap_entity(lod));
        y.all_entities.push(ymap_entity(hd));
        rebuild_roots(&mut y);
        assert_eq!(y.root_entities, vec![0]);
        assert_eq!(y.all_entities[1].parent, Some(0));
    }
}
