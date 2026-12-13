//! Audio zones, ambient rules and static emitters of the world (port of
//! `CodeWalker.Core/World/AudioZones.cs`): the placements of the dat151 REL files with the
//! hit boxes / spheres picking uses.

use std::collections::HashMap;

use cw_formats::rel::{RelDatFileType, RelFile};
use cw_rpf::RpfManager;
use glam::{Mat4, Quat, Vec3};

/// `Dat151RelType.StaticEmitter`.
const TYPE_STATIC_EMITTER: u8 = 6;
/// `Dat151RelType.AmbientZone`.
const TYPE_AMBIENT_ZONE: u8 = 37;
/// `Dat151RelType.AmbientRule`.
const TYPE_AMBIENT_RULE: u8 = 38;

/// `Dat151ZoneShape`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneShape {
    /// Oriented box.
    Box,
    /// Sphere.
    Sphere,
    /// Line (drawn as a box along its length).
    Line,
}

/// Kind of audio placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioKind {
    /// `Dat151AmbientZone`.
    AmbientZone,
    /// `Dat151AmbientRule`.
    AmbientRule,
    /// `Dat151StaticEmitter`.
    StaticEmitter,
}

impl AudioKind {
    /// `AudioPlacement.FullTypeName`.
    pub fn full_name(self) -> &'static str {
        match self {
            AudioKind::AmbientZone => "Ambient Zone",
            AudioKind::AmbientRule => "Ambient Rule",
            AudioKind::StaticEmitter => "Static Emitter",
        }
    }
    /// `AudioPlacement.ShortTypeName`.
    pub fn short_name(self) -> &'static str {
        match self {
            AudioKind::AmbientZone => "AmbientZone",
            AudioKind::AmbientRule => "AmbientRule",
            AudioKind::StaticEmitter => "StaticEmitter",
        }
    }
}

/// An audio placement (`AudioPlacement`).
#[derive(Clone, Debug)]
pub struct AudioPlacement {
    /// Name hash of the REL file.
    pub file: u32,
    /// REL file name.
    pub file_name: String,
    /// Index of the item in the REL file.
    pub index: usize,
    /// Kind.
    pub kind: AudioKind,
    /// Name.
    pub name: String,
    /// Name hash.
    pub name_hash: u32,
    /// Shape.
    pub shape: ZoneShape,
    /// Inner (positioning) centre.
    pub inner_pos: Vec3,
    /// Inner box min (local).
    pub inner_min: Vec3,
    /// Inner box max (local).
    pub inner_max: Vec3,
    /// Inner radius.
    pub inner_radius: f32,
    /// Inner orientation.
    pub inner_ori: Quat,
    /// Outer (activation) centre.
    pub outer_pos: Vec3,
    /// Outer box min (local).
    pub outer_min: Vec3,
    /// Outer box max (local).
    pub outer_max: Vec3,
    /// Outer radius.
    pub outer_radius: f32,
    /// Outer orientation.
    pub outer_ori: Quat,
    /// Position used for picking and the widget.
    pub position: Vec3,
    /// Hit box min (local).
    pub hitbox_min: Vec3,
    /// Hit box max (local).
    pub hitbox_max: Vec3,
    /// Orientation of the hit box.
    pub orientation: Quat,
    /// Hit sphere radius.
    pub hit_sphere_rad: f32,
    /// Details for the info panel.
    pub rows: Vec<(String, String)>,
}

fn f32_at(d: &[u8], o: usize) -> f32 {
    d.get(o..o + 4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0.0)
}
fn u32_at(d: &[u8], o: usize) -> u32 {
    d.get(o..o + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0)
}
fn u16_at(d: &[u8], o: usize) -> u16 {
    d.get(o..o + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .unwrap_or(0)
}
fn v3_at(d: &[u8], o: usize) -> Vec3 {
    Vec3::new(f32_at(d, o), f32_at(d, o + 4), f32_at(d, o + 8))
}

fn hn(h: u32) -> String {
    cw_formats::rel::hash_display(h)
}

/// Look direction of CodeWalker's `Quaternion.LookAtLH(eye, target, up)` inverted, as used for
/// line zones (`InnerOri`).
pub fn line_orientation(from: Vec3, to: Vec3) -> Quat {
    // SharpDX LookAtLH builds a view matrix (looking along +Z in the local frame of the result);
    // the placement uses the inverse so that the local +Z axis points from `from` to `to`.
    let z = (to - from).normalize_or_zero();
    if z == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let up = Vec3::Z;
    let mut x = up.cross(z);
    if x.length_squared() < 1e-8 {
        x = Vec3::X;
    }
    let x = x.normalize();
    let y = z.cross(x);
    Quat::from_mat3(&glam::Mat3::from_cols(x, y, z))
}

impl AudioPlacement {
    fn base(
        file: u32,
        file_name: &str,
        index: usize,
        kind: AudioKind,
        name: String,
        name_hash: u32,
    ) -> Self {
        Self {
            file,
            file_name: file_name.to_string(),
            index,
            kind,
            name,
            name_hash,
            shape: ZoneShape::Sphere,
            inner_pos: Vec3::ZERO,
            inner_min: Vec3::ZERO,
            inner_max: Vec3::ZERO,
            inner_radius: 0.0,
            inner_ori: Quat::IDENTITY,
            outer_pos: Vec3::ZERO,
            outer_min: Vec3::ZERO,
            outer_max: Vec3::ZERO,
            outer_radius: 0.0,
            outer_ori: Quat::IDENTITY,
            position: Vec3::ZERO,
            hitbox_min: Vec3::ZERO,
            hitbox_max: Vec3::ZERO,
            orientation: Quat::IDENTITY,
            hit_sphere_rad: 0.0,
            rows: Vec::new(),
        }
    }

    /// `AudioPlacement(rel, Dat151AmbientZone)` from the raw data (type byte included).
    pub fn from_zone(
        file: u32,
        file_name: &str,
        index: usize,
        name: String,
        name_hash: u32,
        d: &[u8],
    ) -> Self {
        let mut p = Self::base(
            file,
            file_name,
            index,
            AudioKind::AmbientZone,
            name,
            name_hash,
        );
        let shape = match d.get(8).copied().unwrap_or(0) {
            1 => ZoneShape::Sphere,
            2 => ZoneShape::Line,
            _ => ZoneShape::Box,
        };
        let act_centre = v3_at(d, 16);
        let act_size = v3_at(d, 32);
        let act_angle = u16_at(d, 80);
        let pos_centre = v3_at(d, 96);
        let pos_size = v3_at(d, 112);
        let pos_angle = u16_at(d, 160);
        let deg2rad = std::f32::consts::PI / 180.0;
        p.shape = shape;
        match shape {
            ZoneShape::Box => {
                p.inner_pos = pos_centre;
                p.inner_max = pos_size * 0.5;
                p.inner_min = -p.inner_max;
                p.inner_ori = Quat::from_rotation_z(pos_angle as f32 * deg2rad);
            }
            ZoneShape::Sphere => {
                p.inner_pos = pos_centre;
                p.inner_ori = Quat::IDENTITY;
                p.inner_radius = pos_size.x;
                p.outer_radius = act_size.x;
            }
            ZoneShape::Line => {
                p.inner_pos = pos_centre;
                p.inner_min = Vec3::new(-1.0, -1.0, 0.0);
                p.inner_max = Vec3::new(1.0, 1.0, (pos_size - pos_centre).length());
                p.inner_ori = line_orientation(pos_centre, pos_size);
            }
        }
        p.outer_pos = act_centre;
        p.outer_max = act_size * 0.5;
        p.outer_min = -p.outer_max;
        p.outer_ori = Quat::from_rotation_z(act_angle as f32 * deg2rad);
        let useouter = p.inner_max.x == 0.0 || p.inner_max.y == 0.0 || p.inner_max.z == 0.0;
        p.position = if useouter { p.outer_pos } else { p.inner_pos };
        p.hitbox_max = if useouter { p.outer_max } else { p.inner_max };
        p.hitbox_min = if useouter { p.outer_min } else { p.inner_min };
        p.orientation = if useouter { p.outer_ori } else { p.inner_ori };
        p.hit_sphere_rad = p.inner_radius;
        if shape == ZoneShape::Sphere {
            p.position = p.inner_pos;
        }
        p.rows = vec![
            ("Flags".into(), format!("{:#x}", u32_at(d, 4))),
            ("Shape".into(), format!("{shape:?}")),
            ("Activation zone centre".into(), f3(act_centre)),
            ("Activation zone size".into(), f3(act_size)),
            ("Activation zone angle".into(), act_angle.to_string()),
            ("Positioning zone centre".into(), f3(pos_centre)),
            ("Positioning zone size".into(), f3(pos_size)),
            ("Positioning zone angle".into(), pos_angle.to_string()),
            ("Built up factor".into(), f32_at(d, 176).to_string()),
            ("Min ped density".into(), f32_at(d, 180).to_string()),
            ("Max ped density".into(), f32_at(d, 184).to_string()),
            ("Ped density TOD".into(), hn(u32_at(d, 188))),
            ("Environment rule".into(), hn(u32_at(d, 208))),
            ("Audio scene".into(), hn(u32_at(d, 212))),
            (
                "Num rules to play".into(),
                d.get(228).copied().unwrap_or(0).to_string(),
            ),
            (
                "Num rules".into(),
                d.get(230).copied().unwrap_or(0).to_string(),
            ),
        ];
        p
    }

    /// `AudioPlacement(rel, Dat151AmbientRule)`.
    pub fn from_rule(
        file: u32,
        file_name: &str,
        index: usize,
        name: String,
        name_hash: u32,
        d: &[u8],
    ) -> Self {
        let mut p = Self::base(
            file,
            file_name,
            index,
            AudioKind::AmbientRule,
            name,
            name_hash,
        );
        let pos = v3_at(d, 16);
        let (min_d, max_d) = (f32_at(d, 56), f32_at(d, 60));
        p.shape = ZoneShape::Sphere;
        p.inner_pos = pos;
        p.outer_pos = pos;
        p.inner_radius = if min_d == 0.0 { 1.0 } else { min_d };
        p.outer_radius = max_d;
        p.position = pos;
        p.hit_sphere_rad = p.inner_radius;
        p.rows = vec![
            ("Flags".into(), format!("{:#x}", u32_at(d, 4))),
            ("Position".into(), f3(pos)),
            ("Child sound".into(), hn(u32_at(d, 32))),
            ("Category".into(), hn(u32_at(d, 36))),
            ("Weight".into(), f32_at(d, 52).to_string()),
            ("Min dist".into(), min_d.to_string()),
            ("Max dist".into(), max_d.to_string()),
        ];
        p
    }

    /// `AudioPlacement(rel, Dat151StaticEmitter)`.
    pub fn from_emitter(
        file: u32,
        file_name: &str,
        index: usize,
        name: String,
        name_hash: u32,
        d: &[u8],
    ) -> Self {
        let mut p = Self::base(
            file,
            file_name,
            index,
            AudioKind::StaticEmitter,
            name,
            name_hash,
        );
        let pos = v3_at(d, 16);
        let (min_d, max_d) = (f32_at(d, 28), f32_at(d, 32));
        p.shape = ZoneShape::Sphere;
        p.inner_pos = pos;
        p.outer_pos = pos;
        p.inner_radius = if min_d == 0.0 { 1.0 } else { min_d };
        p.outer_radius = max_d;
        p.position = pos;
        p.hit_sphere_rad = p.inner_radius;
        p.rows = vec![
            ("Flags".into(), format!("{:#x}", u32_at(d, 4))),
            ("Child sound".into(), hn(u32_at(d, 8))),
            ("Radio station".into(), hn(u32_at(d, 12))),
            ("Position".into(), f3(pos)),
            ("Min distance".into(), min_d.to_string()),
            ("Max distance".into(), max_d.to_string()),
            ("Emitted volume".into(), u32_at(d, 36).to_string()),
            ("Interior".into(), hn(u32_at(d, 48))),
            ("Room".into(), hn(u32_at(d, 52))),
        ];
        p
    }

    /// Display name (`GetNameString`).
    pub fn name_string(&self) -> String {
        if self.name.is_empty() {
            hn(self.name_hash)
        } else {
            self.name.clone()
        }
    }

    /// Matrix of the hit box.
    pub fn hit_matrix(&self) -> Mat4 {
        Mat4::from_rotation_translation(self.orientation, self.position)
    }

    /// Ray test: box shapes test the hit box in its own space, spheres the hit sphere. Returns
    /// the ray parameter (in units of `ray.dir`).
    pub fn ray_hit(&self, ray: &cw_render::Ray) -> Option<f32> {
        match self.shape {
            ZoneShape::Box | ZoneShape::Line => {
                super::selection::ray_obb(ray, self.hitbox_min, self.hitbox_max, &self.hit_matrix())
            }
            ZoneShape::Sphere => {
                if self.inner_pos == Vec3::ZERO && self.outer_pos == Vec3::ZERO {
                    return None;
                }
                ray_sphere(ray, self.position, self.hit_sphere_rad)
            }
        }
    }
}

fn f3(v: Vec3) -> String {
    format!("{:.3}, {:.3}, {:.3}", v.x, v.y, v.z)
}

/// Nearest positive ray / sphere hit parameter.
pub fn ray_sphere(ray: &cw_render::Ray, c: Vec3, r: f32) -> Option<f32> {
    let d2 = ray.dir.length_squared().max(1e-12);
    let oc = ray.origin - c;
    let b = oc.dot(ray.dir);
    let cc = oc.length_squared() - r * r;
    let disc = b * b - d2 * cc;
    if disc < 0.0 {
        return None;
    }
    let s = disc.sqrt();
    let t0 = (-b - s) / d2;
    let t1 = (-b + s) / d2;
    if t0 > 0.0 {
        Some(t0)
    } else if t1 > 0.0 {
        Some(t1)
    } else {
        None
    }
}

/// All audio placements of the game.
#[derive(Default)]
pub struct AudioZones {
    /// Placements.
    pub placements: Vec<AudioPlacement>,
}

impl AudioZones {
    /// Placement of the item `index` of REL file `file`.
    #[allow(dead_code)] // the overlay frame looks placements up across game and project
    pub fn find(&self, file: u32, index: usize) -> Option<&AudioPlacement> {
        self.placements
            .iter()
            .find(|p| p.file == file && p.index == index)
    }

    /// Placements from the parsed REL file.
    pub fn add_rel(&mut self, rel: &RelFile, file_hash: u32) {
        for (i, d) in rel.datas.iter().enumerate() {
            let name = d.name_string();
            let p = match d.type_id {
                TYPE_AMBIENT_ZONE => {
                    AudioPlacement::from_zone(file_hash, &rel.name, i, name, d.name_hash, &d.data)
                }
                TYPE_AMBIENT_RULE => {
                    AudioPlacement::from_rule(file_hash, &rel.name, i, name, d.name_hash, &d.data)
                }
                TYPE_STATIC_EMITTER => AudioPlacement::from_emitter(
                    file_hash,
                    &rel.name,
                    i,
                    name,
                    d.name_hash,
                    &d.data,
                ),
                _ => continue,
            };
            self.placements.push(p);
        }
    }

    /// Load the dat151 REL files of the game (base `audio_rel.rpf`, update and DLC archives; a
    /// later archive replaces a file of the same name).
    pub fn load(rpf: &RpfManager, dlc: bool) -> Self {
        let mut best: HashMap<String, (u8, cw_rpf::EntryRef)> = HashMap::new();
        for e in rpf.iter_entries() {
            let name = e.name().to_ascii_lowercase();
            if !name.ends_with(".dat151.rel") {
                continue;
            }
            let path = e.path().to_ascii_lowercase();
            let prio = if path.contains("dlc") {
                2
            } else if path.starts_with("update") {
                1
            } else {
                0
            };
            if prio > 0 && !dlc {
                continue;
            }
            match best.get(&name) {
                Some((p, _)) if *p >= prio => {}
                _ => {
                    best.insert(name, (prio, e));
                }
            }
        }
        let mut z = AudioZones::default();
        let mut names: Vec<_> = best.into_iter().collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, (_, e)) in names {
            let Ok(data) = e.extract_file() else { continue };
            let Ok(rel) = RelFile::from_bytes(&data, e.name()) else {
                continue;
            };
            if rel.rel_type != RelDatFileType::Dat151 {
                continue;
            }
            let h = cw_core::joaat_lower(name.trim_end_matches(".rel"));
            z.add_rel(&rel, h);
        }
        log::info!("audio zones: {} placements", z.placements.len());
        z
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_render::Ray;

    fn put_f(d: &mut [u8], o: usize, v: f32) {
        d[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn zone_box_uses_inner_box_and_rotation() {
        let mut d = vec![0u8; 240];
        d[0] = 37;
        d[8] = 0; // box
        for (i, v) in [100.0f32, 200.0, 30.0].iter().enumerate() {
            put_f(&mut d, 16 + i * 4, *v); // activation centre
            put_f(&mut d, 96 + i * 4, *v); // positioning centre
        }
        for (i, v) in [100.0f32, 20.0, 10.0].iter().enumerate() {
            put_f(&mut d, 32 + i * 4, *v * 2.0); // activation size
            put_f(&mut d, 112 + i * 4, *v); // positioning size
        }
        d[160..162].copy_from_slice(&90u16.to_le_bytes());
        let p = AudioPlacement::from_zone(1, "t", 0, "z".into(), 5, &d);
        assert_eq!(p.shape, ZoneShape::Box);
        assert_eq!(p.position, Vec3::new(100.0, 200.0, 30.0));
        assert_eq!(p.hitbox_max, Vec3::new(50.0, 10.0, 5.0));
        // rotated 90 degrees about Z: the long X axis now points along Y
        let hit = |origin: Vec3| {
            p.ray_hit(&Ray {
                origin,
                dir: Vec3::NEG_Z,
            })
        };
        assert!(hit(Vec3::new(100.0, 240.0, 100.0)).is_some());
        assert!(hit(Vec3::new(140.0, 200.0, 100.0)).is_none());
    }

    #[test]
    fn rule_sphere_hit() {
        let mut d = vec![0u8; 80];
        d[0] = 38;
        put_f(&mut d, 16, 10.0);
        put_f(&mut d, 20, 10.0);
        put_f(&mut d, 24, 10.0);
        put_f(&mut d, 56, 0.0); // min dist 0 -> radius 1
        put_f(&mut d, 60, 50.0);
        let p = AudioPlacement::from_rule(1, "t", 0, "r".into(), 5, &d);
        assert_eq!(p.hit_sphere_rad, 1.0);
        let ray = Ray {
            origin: Vec3::new(10.0, 10.0, 30.0),
            dir: Vec3::NEG_Z,
        };
        let t = p.ray_hit(&ray).unwrap();
        assert!((t - 19.0).abs() < 1e-4, "{t}");
    }

    #[test]
    fn sphere_ray_math() {
        let r = Ray {
            origin: Vec3::new(0.0, 0.0, 10.0),
            dir: Vec3::NEG_Z * 2.0,
        };
        // direction not normalised: t is in units of dir
        let t = ray_sphere(&r, Vec3::ZERO, 1.0).unwrap();
        assert!((t - 4.5).abs() < 1e-5);
        assert!(ray_sphere(&r, Vec3::new(5.0, 0.0, 0.0), 1.0).is_none());
    }

    #[test]
    fn line_orientation_points_z_along_line() {
        let q = line_orientation(Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0));
        let z = q * Vec3::Z;
        assert!((z - Vec3::X).length() < 1e-4);
    }
}
