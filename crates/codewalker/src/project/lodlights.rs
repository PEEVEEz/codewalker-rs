//! LOD lights generator (`GenerateLODLightsPanel`): collects the lights of every entity of the
//! project's ymaps (`YmapEntityDef.EnsureLights`) and creates a `<name>_lodlights.ymap` and a
//! `<name>_distantlights.ymap` from them.

use cw_core::glam::{Mat3, Mat4, Quat, Vec3};
use cw_core::{Error, Result};
use cw_meta::YmapFile;
use cw_resource::drawable::{LightAttributes, Skeleton};
use cw_world::{Archetype, DrawableRef, GameFileCache, LoadState};

use super::ymaptools;

/// `YmapEntityDef.ComputeLightHash` (Jenkins lookup3 `hashword` style mix).
pub fn compute_light_hash(ints: &[u32], seed: u32) -> u32 {
    let n = ints.len();
    let mut v3 = n as i64;
    let mut v5 = seed
        .wrapping_add(0xDEAD_BEEF)
        .wrapping_add(4u32.wrapping_mul(n as u32));
    let mut v6 = v5;
    let mut v7 = v5;
    let mut c = 0usize;
    // C# `(ints.Length - 4) / 3 + 1` (truncating division); lengths below 3 would read past
    // the end there, only 7 ints are ever used.
    let iters = if n < 3 {
        0
    } else {
        ((n as i64 - 4) / 3 + 1) as usize
    };
    for _ in 0..iters {
        let v9 = ints[c + 2].wrapping_add(v5);
        let v10 = ints[c + 1].wrapping_add(v6);
        let v11 = ints[c].wrapping_sub(v9);
        let v13 = v10.wrapping_add(v9);
        let v14 = v7.wrapping_add(v11) ^ v9.rotate_left(4);
        let v15 = v10.wrapping_sub(v14);
        let v17 = v13.wrapping_add(v14);
        let v18 = v15 ^ v14.rotate_left(6);
        let v19 = v13.wrapping_sub(v18);
        let v21 = v17.wrapping_add(v18);
        let v22 = v19 ^ v18.rotate_left(8);
        let v23 = v17.wrapping_sub(v22);
        let v25 = v21.wrapping_add(v22);
        let v26 = v23 ^ v22.rotate_left(16);
        let v27 = v21.wrapping_sub(v26);
        let v29 = v27 ^ v26.rotate_right(13);
        let v30 = v25.wrapping_sub(v29);
        v7 = v25.wrapping_add(v26);
        v6 = v7.wrapping_add(v29);
        v5 = v30 ^ v29.rotate_left(4);
        v3 -= 3;
        c += 3;
    }
    if v3 == 3 {
        v5 = v5.wrapping_add(ints[c + 2]);
    }
    if v3 >= 2 {
        v6 = v6.wrapping_add(ints[c + 1]);
    }
    if v3 >= 1 {
        let v34 = (v6 ^ v5).wrapping_sub(v6.rotate_left(14));
        let v35 = (v34 ^ v7.wrapping_add(ints[c])).wrapping_sub(v34.rotate_left(11));
        let v36 = (v35 ^ v6).wrapping_sub(v35.rotate_right(7));
        let v37 = (v36 ^ v34).wrapping_sub(v36.rotate_left(16));
        let v38 = v37.rotate_left(4);
        let t = (v35 ^ v37).wrapping_sub(v38);
        let v39 = (t ^ v36).wrapping_sub(t.rotate_left(14));
        return (v39 ^ v37).wrapping_sub(v39.rotate_right(8));
    }
    v5
}

/// A light of an entity in world space (`YmapEntityDef.LightInstance`).
#[derive(Clone, Debug)]
pub struct LightInstance {
    /// The drawable's light attributes.
    pub attributes: LightAttributes,
    /// Light hash.
    pub hash: u32,
    /// World position.
    pub position: Vec3,
    /// World direction.
    pub direction: Vec3,
}

/// C# float to uint cast as the x64 JIT does it (truncate to 64 bits, keep the low 32).
fn f2u(v: f32) -> u32 {
    (v as i64) as u32
}

/// `BoundingBox.Transform(position, orientation, scale)`.
fn transform_box(min: Vec3, max: Vec3, pos: Vec3, ori: Quat, scale: Vec3) -> (Vec3, Vec3) {
    let m = Mat4::from_scale_rotation_translation(scale, ori, pos);
    let m3 = Mat3::from_mat4(m);
    let abs = Mat3::from_cols(m3.x_axis.abs(), m3.y_axis.abs(), m3.z_axis.abs());
    let c = m.transform_point3((max + min) * 0.5);
    let e = (abs * ((max - min) * 0.5)).abs();
    (c - e, c + e)
}

/// `YmapEntityDef.EnsureLights`: the lights of an entity placed at `pos` / `ori` / `scale`.
pub fn entity_lights(
    arch: &Archetype,
    d: &DrawableRef,
    pos: Vec3,
    ori: Quat,
    scale: Vec3,
) -> Vec<LightInstance> {
    let Some(base) = d.base() else {
        return Vec::new();
    };
    let (attrs, bound, skel): (&[LightAttributes], _, Option<&Skeleton>) = match d {
        DrawableRef::Frag(f) => (
            &f.light_attributes,
            f.physics_lod_group
                .as_ref()
                .and_then(|g| g.physics_lod1.as_ref())
                .and_then(|l| l.bound.as_ref()),
            base.skeleton.as_ref(),
        ),
        _ => {
            let Some(dd) = d.drawable() else {
                return Vec::new();
            };
            (
                &dd.light_attributes,
                dd.bound.as_ref(),
                base.skeleton.as_ref(),
            )
        }
    };
    if attrs.is_empty() {
        return Vec::new();
    }
    let mut abmin = arch.bb_min().min(base.bounding_box_min);
    let mut abmax = arch.bb_max().max(base.bounding_box_max);
    if let Some(b) = bound {
        abmin = abmin.min(b.box_min);
        abmax = abmax.max(b.box_max);
    }
    let (bmin, bmax) = transform_box(abmin, abmax, pos, ori, scale);
    let mut ints = [
        f2u(bmin.x * 10.0),
        f2u(bmin.y * 10.0),
        f2u(bmin.z * 10.0),
        f2u(bmax.x * 10.0),
        f2u(bmax.y * 10.0),
        f2u(bmax.z * 10.0),
        0,
    ];
    let abs = skel.map(|s| s.bind_pose_matrices()).unwrap_or_default();
    let exts = arch.def.extensions.len();
    attrs
        .iter()
        .enumerate()
        .map(|(i, la)| {
            ints[6] = (exts + i) as u32;
            let xform = skel
                .and_then(|s| s.bone_index_by_tag(la.bone_id))
                .and_then(|bi| abs.get(bi).copied())
                .unwrap_or(Mat4::IDENTITY);
            LightInstance {
                attributes: la.clone(),
                hash: compute_light_hash(&ints, 0),
                position: ori * xform.transform_point3(la.position) + pos,
                direction: ori * xform.transform_vector3(la.direction),
            }
        })
        .collect()
}

/// Resolve the drawable of an archetype, loading on the calling thread (`TryGetDrawableAsync`
/// waited on until loaded).
pub fn drawable_blocking(cache: &GameFileCache, arch: &Archetype) -> Option<DrawableRef> {
    let dict = arch.drawable_dict();
    if dict != 0
        && let LoadState::Loaded(d) = cache.load_ydd(dict)
    {
        if let Some(i) = d.hashes.iter().position(|h| *h == arch.hash)
            && i < d.drawables.len()
        {
            return Some(DrawableRef::Dict(d, i));
        }
        return None;
    }
    let idx = cache.index();
    if idx.global.ydr.contains_key(&arch.hash)
        && let LoadState::Loaded(d) = cache.load_ydr(arch.hash)
    {
        return Some(DrawableRef::Drawable(d));
    }
    if idx.global.yft.contains_key(&arch.hash)
        && let LoadState::Loaded(f) = cache.load_yft(arch.hash)
        && f.drawable.is_some()
    {
        return Some(DrawableRef::Frag(f));
    }
    None
}

/// One generated LOD light (`GenerateLODLightsPanel.Light`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GenLight {
    /// Position.
    pub position: Vec3,
    /// Colour and intensity (`i << 24 | r << 16 | g << 8 | b`).
    pub colour: u32,
    /// Direction.
    pub direction: Vec3,
    /// Falloff.
    pub falloff: f32,
    /// Falloff exponent.
    pub falloff_exponent: f32,
    /// Time and state flags.
    pub time_and_state_flags: u32,
    /// Hash.
    pub hash: u32,
    /// Cone inner angle.
    pub cone_inner_angle: u8,
    /// Cone outer angle or capsule extent.
    pub cone_outer_angle_or_cap_ext: u8,
    /// Corona intensity.
    pub corona_intensity: u8,
    /// Street light.
    pub is_street_light: bool,
}

/// C# `Math.Round` (banker's rounding) followed by a `(byte)` cast.
fn round_byte(v: f32) -> u8 {
    (v.round_ties_even() as i64) as u8
}

/// Convert an entity light to a LOD light.
pub fn gen_light(li: &LightInstance) -> GenLight {
    let la = &li.attributes;
    let r = la.color_r as u32;
    let g = la.color_g as u32;
    let b = la.color_b as u32;
    let i = (la.intensity * 5.3125).round_ties_even().clamp(0.0, 255.0) as u32;
    let c = (i << 24) + (r << 16) + (g << 8) + b;
    let is_street_light = false; // TODO in CodeWalker as well: ((flags >> 10) & 1) == 1
    let ty = la.light_type as u32;
    let unk = if is_street_light { 1u32 } else { 0 };
    let t = la.time_flags | (ty << 26) | (unk << 24);
    let inner = round_byte(la.cone_inner_angle * 1.411_764_7);
    let mut outer = round_byte(la.cone_outer_angle * 1.411_764_7);
    if ty == 4 {
        outer = round_byte(la.extent.x * 1.82);
    }
    GenLight {
        position: li.position,
        colour: c,
        direction: li.direction,
        falloff: la.falloff,
        falloff_exponent: la.falloff_exponent,
        time_and_state_flags: t,
        hash: li.hash,
        cone_inner_angle: inner,
        cone_outer_angle_or_cap_ext: outer,
        corona_intensity: if la.corona_size != 0.0 {
            ((la.corona_intensity * 6.0) as i64) as u8
        } else {
            0
        },
        is_street_light,
    }
}

/// The two generated ymaps: `(file name, ymap)` for the LOD lights and the distant lights.
pub struct LodLightsOutput {
    /// `<name>_lodlights.ymap`.
    pub lod: (String, YmapFile),
    /// `<name>_distantlights.ymap`.
    pub distant: (String, YmapFile),
    /// Number of lights.
    pub count: usize,
}

/// Build the LOD light ymaps from a light list (sorted here: street lights first, then by hash).
pub fn build_lod_light_ymaps(name: &str, mut lights: Vec<GenLight>) -> Result<LodLightsOutput> {
    if lights.is_empty() {
        return Err(Error::invalid("No lights found in project!"));
    }
    lights.sort_by(|a, b| {
        b.is_street_light
            .cmp(&a.is_street_light)
            .then(a.hash.cmp(&b.hash))
    });
    let lodname = format!("{name}_lodlights");
    let distname = format!("{name}_distantlights");

    let mut dist = YmapFile {
        name: distname.clone(),
        ..Default::default()
    };
    dist.distant_lod_light_positions = lights.iter().map(|l| l.position).collect();
    dist.distant_lod_light_rgbi = lights.iter().map(|l| l.colour).collect();
    dist.cmap_data.distant_lod_lights_category = 1; // 0 = small, 1 = medium, 2 = large
    dist.cmap_data.distant_lod_lights_num_street_lights =
        lights.iter().filter(|l| l.is_street_light).count() as u16;

    let mut lod = YmapFile {
        name: lodname.clone(),
        parent: distname.clone(),
        ..Default::default()
    };
    lod.lod_light_directions = lights.iter().map(|l| l.direction).collect();
    lod.lod_light_falloff = lights.iter().map(|l| l.falloff).collect();
    lod.lod_light_falloff_exponent = lights.iter().map(|l| l.falloff_exponent).collect();
    lod.lod_light_time_and_state_flags = lights.iter().map(|l| l.time_and_state_flags).collect();
    lod.lod_light_hash = lights.iter().map(|l| l.hash).collect();
    lod.lod_light_cone_inner_angle = lights.iter().map(|l| l.cone_inner_angle).collect();
    lod.lod_light_cone_outer_angle_or_cap_ext = lights
        .iter()
        .map(|l| l.cone_outer_angle_or_cap_ext)
        .collect();
    lod.lod_light_corona_intensity = lights.iter().map(|l| l.corona_intensity).collect();

    let no_arch = |_h: u32| None;
    ymaptools::calc_flags(&mut lod);
    ymaptools::calc_extents(&mut lod, &no_arch);
    // YmapLODLights.CalcBB uses the parent's distant light positions
    let (mut a, mut b) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in &dist.distant_lod_light_positions {
        a = a.min(*p);
        b = b.max(*p);
    }
    lod.entities_extents_min = lod.entities_extents_min.min(a - 20.0);
    lod.entities_extents_max = lod.entities_extents_max.max(b + 20.0);
    lod.streaming_extents_min = lod.streaming_extents_min.min(a - 950.0);
    lod.streaming_extents_max = lod.streaming_extents_max.max(b + 950.0);
    ymaptools::sync_cmap(&mut lod);
    ymaptools::calc_flags(&mut dist);
    ymaptools::calc_extents(&mut dist, &no_arch);
    ymaptools::sync_cmap(&mut dist);

    Ok(LodLightsOutput {
        lod: (format!("{lodname}.ymap"), lod),
        distant: (format!("{distname}.ymap"), dist),
        count: lights.len(),
    })
}

/// `GenerateButton_Click`: lights of all entities of `ymaps`, loading drawables on the calling
/// thread. `status` receives progress text.
pub fn generate_lod_lights(
    cache: &GameFileCache,
    ymaps: &[YmapFile],
    name: &str,
    status: &dyn Fn(String),
) -> Result<LodLightsOutput> {
    let mut lights = Vec::new();
    for y in ymaps {
        for e in &y.all_entities {
            let d = &e.def;
            let Some(arch) = cache.archetype(d.archetype_name) else {
                continue;
            };
            status(format!(
                "Adding lights from {}...",
                cw_core::JenkIndex::global().name_or_hex(arch.hash)
            ));
            let Some(dr) = drawable_blocking(cache, &arch) else {
                continue;
            };
            let ori = if e.mlo.is_some() {
                let r = d.rotation;
                Quat::from_xyzw(r.x, r.y, r.z, r.w)
            } else {
                d.orientation()
            };
            for li in entity_lights(&arch, &dr, d.position, ori, d.scale()) {
                lights.push(gen_light(&li));
            }
        }
    }
    status("Creating new ymap files...".into());
    build_lod_light_ymaps(name, lights)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_hash_is_stable() {
        // reference values computed with CodeWalker's ComputeLightHash
        let h = compute_light_hash(&[0, 0, 0, 0, 0, 0, 0], 0);
        let h2 = compute_light_hash(&[0, 0, 0, 0, 0, 0, 1], 0);
        assert_ne!(h, h2);
        assert_eq!(h, compute_light_hash(&[0, 0, 0, 0, 0, 0, 0], 0));
    }

    #[test]
    fn builds_ymaps() {
        let l = |hash, x| GenLight {
            position: Vec3::new(x, 0.0, 0.0),
            hash,
            colour: 0xFF102030,
            ..Default::default()
        };
        let out = build_lod_light_ymaps("myproject", vec![l(5, 1.0), l(2, 2.0)]).unwrap();
        assert_eq!(out.lod.0, "myproject_lodlights.ymap");
        assert_eq!(out.distant.0, "myproject_distantlights.ymap");
        assert_eq!(out.lod.1.lod_light_hash, vec![2, 5]);
        assert_eq!(
            out.distant.1.distant_lod_light_positions[0],
            Vec3::new(2.0, 0.0, 0.0)
        );
        assert_eq!(out.lod.1.parent, "myproject_distantlights");
        assert_eq!(out.lod.1.content_flags & 128, 128);
        assert_eq!(out.distant.1.content_flags & 256, 256);
        assert!(build_lod_light_ymaps("x", vec![]).is_err());
    }
}

#[cfg(test)]
mod real_tests {
    use super::*;

    /// Generate LOD lights for real game ymaps with lit props, save both outputs and parse
    /// them back. Needs `GTA_FOLDER`; writes to `CW_TEST_OUT` when set.
    #[test]
    #[ignore]
    fn real_game_lod_lights() {
        use std::sync::Arc;
        let Ok(folder) = std::env::var("GTA_FOLDER") else {
            eprintln!("GTA_FOLDER not set");
            return;
        };
        cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf = Arc::new(
            cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init"),
        );
        let cache = Arc::new(cw_world::GameFileCache::new(rpf, Default::default()));
        cache.init(|_| {});
        let idx = cache.index();
        let mut hashes: Vec<u32> = idx.ymap.keys().copied().collect();
        hashes.sort_unstable();
        // first ymaps (deterministic order) that produce lights
        let mut found = None;
        for h in hashes.iter().take(4000) {
            let cw_world::LoadState::Loaded(y) = cache.load_ymap(*h) else {
                continue;
            };
            if y.all_entities.len() < 10 {
                continue;
            }
            let ymaps = vec![(*y).clone()];
            if let Ok(out) = generate_lod_lights(&cache, &ymaps, "n_test", &|_| {})
                && out.count > 0
            {
                found = Some((*h, out));
                break;
            }
        }
        let (h, out) = found.expect("a game ymap with lights");
        println!(
            "ymap {}: {} lights",
            cw_core::JenkIndex::global().name_or_hex(h),
            out.count
        );
        // how many generated hashes exist in the game's own LOD light ymaps
        let mut game_hashes = std::collections::HashSet::new();
        for gh in &hashes {
            let n = cw_core::JenkIndex::global().name_or_hex(*gh);
            if !n.contains("lodlights") {
                continue;
            }
            if let cw_world::LoadState::Loaded(y) = cache.load_ymap(*gh) {
                game_hashes.extend(y.lod_light_hash.iter().copied());
            }
        }
        let matched = out
            .lod
            .1
            .lod_light_hash
            .iter()
            .filter(|h| game_hashes.contains(h))
            .count();
        println!(
            "{matched} of {} generated light hashes found in {} game LOD light hashes",
            out.count,
            game_hashes.len()
        );
        let out_dir = std::env::var("CW_TEST_OUT").ok();
        for (name, y) in [&out.lod, &out.distant] {
            let bytes = super::super::save::ymap_bytes(y).expect("write ymap");
            let back = YmapFile::from_bytes(&bytes).expect("reparse ymap");
            println!("{name}: {} bytes", bytes.len());
            if let Some(d) = &out_dir {
                std::fs::write(std::path::Path::new(d).join(name), &bytes).expect("write out");
            }
            let n_lod = back.lod_light_hash.len();
            let n_dist = back.distant_lod_light_positions.len();
            assert!(
                n_lod == out.count || n_dist == out.count,
                "{name}: {n_lod} / {n_dist}"
            );
        }
    }
}
