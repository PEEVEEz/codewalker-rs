//! LOD lights and distant LOD lights of loaded ymaps.
//!
//! A `distlodlights_*.ymap` holds the positions and colours of the lights, its child
//! `lodlights_*.ymap` holds the per-light data (direction, falloff, flags, ...) in
//! structure-of-arrays form (see `YmapLODLights.BuildLodLights` in CodeWalker). Light `i` of the
//! child uses position `i` and colour `i` of the parent.

use std::collections::HashMap;
use std::sync::Arc;

use cw_core::glam::Vec3;
use cw_meta::YmapFile;

/// Light type stored in bits 26..28 of the time and state flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LodLightType {
    /// Point light.
    Point,
    /// Spot light.
    Spot,
    /// Capsule light.
    Capsule,
    /// Anything else.
    Other(u8),
}

/// One LOD light.
#[derive(Clone, Copy, Debug)]
pub struct LodLight {
    /// World position (from the parent distant lights ymap).
    pub position: Vec3,
    /// Linear-ish RGB colour 0..1.
    pub colour: [f32; 3],
    /// Intensity (alpha of the packed colour) 0..1.
    pub intensity: f32,
    /// Direction (spot and capsule lights).
    pub direction: Vec3,
    /// Light radius.
    pub falloff: f32,
    /// Falloff exponent.
    pub falloff_exponent: f32,
    /// Raw time and state flags.
    pub time_and_state_flags: u32,
    /// Corona intensity.
    pub corona_intensity: u8,
    /// Spot inner cone angle (byte, `* pi/255` radians).
    pub cone_inner_angle: u8,
    /// Spot outer cone angle (`* pi/255`) or capsule half extent (`* 0.25`), a byte.
    pub cone_outer_angle_or_cap_ext: u8,
}

impl LodLight {
    /// Type of the light.
    pub fn light_type(&self) -> LodLightType {
        match (self.time_and_state_flags >> 26) & 7 {
            1 => LodLightType::Point,
            2 => LodLightType::Spot,
            4 => LodLightType::Capsule,
            n => LodLightType::Other(n as u8),
        }
    }

    /// Hours (bit mask, bit `h` set = on during hour `h`). Zero means always on.
    pub fn time_flags(&self) -> u32 {
        self.time_and_state_flags & 0xFF_FFFF
    }

    /// Is the light on at the given hour (0..24)?
    pub fn is_on_at(&self, hour: f32) -> bool {
        let f = self.time_flags();
        if f == 0 {
            return true;
        }
        let h = (hour.max(0.0) as u32) % 24;
        (f >> h) & 1 == 1
    }

    /// Street light flag (state flags 1, bit 0).
    pub fn is_street_light(&self) -> bool {
        (self.time_and_state_flags >> 24) & 1 == 1
    }
}

/// Distant light (position and colour only).
#[derive(Clone, Copy, Debug)]
pub struct DistantLight {
    /// World position.
    pub position: Vec3,
    /// RGB 0..1.
    pub colour: [f32; 3],
    /// Intensity 0..1.
    pub intensity: f32,
}

/// Unpack `0xAARRGGBB` into rgb and intensity (`Color.FromBgra`).
pub fn unpack_colour(c: u32) -> ([f32; 3], f32) {
    (
        [
            ((c >> 16) & 0xFF) as f32 / 255.0,
            ((c >> 8) & 0xFF) as f32 / 255.0,
            (c & 0xFF) as f32 / 255.0,
        ],
        (c >> 24) as f32 / 255.0,
    )
}

/// LOD lights of one ymap (needs its parent).
pub fn lod_lights_of(ymap: &YmapFile, parent: &YmapFile) -> Vec<LodLight> {
    let n = ymap
        .lod_light_directions
        .len()
        .min(parent.distant_lod_light_positions.len())
        .min(parent.distant_lod_light_rgbi.len())
        .min(ymap.lod_light_falloff.len())
        .min(ymap.lod_light_falloff_exponent.len())
        .min(ymap.lod_light_time_and_state_flags.len())
        .min(ymap.lod_light_corona_intensity.len())
        .min(ymap.lod_light_cone_inner_angle.len())
        .min(ymap.lod_light_cone_outer_angle_or_cap_ext.len());
    (0..n)
        .map(|i| {
            let (colour, intensity) = unpack_colour(parent.distant_lod_light_rgbi[i]);
            LodLight {
                position: parent.distant_lod_light_positions[i],
                colour,
                intensity,
                direction: ymap.lod_light_directions[i],
                falloff: ymap.lod_light_falloff[i],
                falloff_exponent: ymap.lod_light_falloff_exponent[i],
                time_and_state_flags: ymap.lod_light_time_and_state_flags[i],
                corona_intensity: ymap.lod_light_corona_intensity[i],
                cone_inner_angle: ymap.lod_light_cone_inner_angle[i],
                cone_outer_angle_or_cap_ext: ymap.lod_light_cone_outer_angle_or_cap_ext[i],
            }
        })
        .collect()
}

/// Distant lights of one ymap.
pub fn distant_lights_of(ymap: &YmapFile) -> Vec<DistantLight> {
    let n = ymap
        .distant_lod_light_positions
        .len()
        .min(ymap.distant_lod_light_rgbi.len());
    (0..n)
        .map(|i| {
            let (colour, intensity) = unpack_colour(ymap.distant_lod_light_rgbi[i]);
            DistantLight {
                position: ymap.distant_lod_light_positions[i],
                colour,
                intensity,
            }
        })
        .collect()
}

/// All lights of a set of loaded ymaps.
#[derive(Clone, Debug, Default)]
pub struct LightSet {
    /// Detailed LOD lights (child ymaps with a parent that has distant lights).
    pub lod_lights: Vec<LodLight>,
    /// Distant lights.
    pub distant_lights: Vec<DistantLight>,
    /// Number of ymaps contributing lod lights.
    pub lod_ymaps: usize,
    /// Number of ymaps contributing distant lights.
    pub distant_ymaps: usize,
}

/// Collect the LOD lights and distant lights of `ymaps` (as returned by `World::loaded_ymaps`).
pub fn collect_lights(ymaps: &[(u32, Arc<YmapFile>)]) -> LightSet {
    let by_hash: HashMap<u32, &Arc<YmapFile>> = ymaps.iter().map(|(h, y)| (*h, y)).collect();
    let mut set = LightSet::default();
    for (_, y) in ymaps {
        if !y.distant_lod_light_positions.is_empty() {
            set.distant_lights.extend(distant_lights_of(y));
            set.distant_ymaps += 1;
        }
        if !y.lod_light_directions.is_empty()
            && let Some(p) = by_hash.get(&y.cmap_data.parent)
        {
            let l = lod_lights_of(y, p);
            if !l.is_empty() {
                set.lod_lights.extend(l);
                set.lod_ymaps += 1;
            }
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_unpack() {
        let (c, a) = unpack_colour(0x80FF8000);
        assert!((c[0] - 1.0).abs() < 1e-6 && (c[1] - 128.0 / 255.0).abs() < 1e-6 && c[2] == 0.0);
        assert!((a - 128.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn flags() {
        let l = LodLight {
            position: Vec3::ZERO,
            colour: [1.0; 3],
            intensity: 1.0,
            direction: Vec3::Z,
            falloff: 1.0,
            falloff_exponent: 1.0,
            time_and_state_flags: (1 << 26) | (1 << 24) | (1 << 20),
            corona_intensity: 0,
            cone_inner_angle: 0,
            cone_outer_angle_or_cap_ext: 0,
        };
        assert_eq!(l.light_type(), LodLightType::Point);
        assert!(l.is_street_light());
        assert!(l.is_on_at(20.5) && !l.is_on_at(3.0));
    }

    /// Real game data: `GTA_FOLDER=... cargo test --release -p cw-world lodlights -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs GTA_FOLDER"]
    fn real_game_lights_and_graphics() {
        use crate::{GameFileCache, LoadState};
        let Ok(folder) = std::env::var("GTA_FOLDER") else {
            eprintln!("GTA_FOLDER not set");
            return;
        };
        cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
        let opts = cw_rpf::manager::RpfManagerOptions::default();
        let rpf = Arc::new(
            cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init"),
        );
        let cache = GameFileCache::new(rpf, Default::default());
        cache.init(|_| {});
        // graphics.ytd: water and distant light textures
        let LoadState::Loaded(g) = cache.load_ytd(cw_core::joaat_lower("graphics")) else {
            panic!("graphics.ytd");
        };
        for (n, h) in [
            ("waterbump", 2_826_194_296u32),
            ("waterbump2", 209_023_451),
            ("waterfog", 4_047_019_542),
            ("distant_light", 2_236_244_673),
        ] {
            let i = g.hashes.iter().position(|&x| x == h);
            let t = i.and_then(|i| g.textures.get(i));
            eprintln!(
                "{n}: {:?}",
                t.map(|t| (t.width, t.height, t.levels, t.format))
            );
            assert!(t.is_some(), "{n} missing");
        }
        // lod lights
        let mut ymaps = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for e in cache.rpf().iter_entries() {
            let n = e.name().to_ascii_lowercase();
            if !(n.starts_with("distlodlights_") || n.starts_with("lodlights_"))
                || !n.ends_with(".ymap")
                || !seen.insert(n.clone())
            {
                continue;
            }
            if let Ok(y) = crate::index::read_ymap(&e) {
                ymaps.push((
                    cw_core::joaat_lower(n.trim_end_matches(".ymap")),
                    Arc::new(y),
                ));
            }
        }
        eprintln!("{} light ymaps", ymaps.len());
        let set = collect_lights(&ymaps);
        eprintln!(
            "{} ymaps: {} lod lights, {} distant",
            ymaps.len(),
            set.lod_lights.len(),
            set.distant_lights.len()
        );
        let mut by_type = std::collections::BTreeMap::new();
        for l in &set.lod_lights {
            *by_type.entry(format!("{:?}", l.light_type())).or_insert(0) += 1;
        }
        eprintln!("lod light types: {by_type:?}");
        assert!(!set.distant_lights.is_empty());
    }
}
