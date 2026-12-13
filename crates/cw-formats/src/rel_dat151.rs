//! Typed `dat151` items edited by the project window (`Dat151AmbientZone`, `Dat151AmbientRule`,
//! `Dat151StaticEmitter`, `Dat151AmbientZoneList`, `Dat151StaticEmitterList`,
//! `Dat151InteriorSettings`, `Dat151InteriorRoom` of `RelFile.cs`): read from and written back to
//! the raw item bytes of a [`crate::rel::RelData`].

use cw_core::glam::Vec3;
use cw_core::{DataReader, DataWriter, Error, Result};

/// `Dat151RelType.StaticEmitter`.
pub const DAT151_STATIC_EMITTER: u8 = 6;
/// `Dat151RelType.StaticEmitterList`.
pub const DAT151_STATIC_EMITTER_LIST: u8 = 32;
/// `Dat151RelType.AmbientZone`.
pub const DAT151_AMBIENT_ZONE: u8 = 37;
/// `Dat151RelType.AmbientRule`.
pub const DAT151_AMBIENT_RULE: u8 = 38;
/// `Dat151RelType.AmbientZoneList`.
pub const DAT151_AMBIENT_ZONE_LIST: u8 = 39;
/// `Dat151RelType.InteriorSettings`.
pub const DAT151_INTERIOR_SETTINGS: u8 = 44;
/// `Dat151RelType.InteriorRoom`.
pub const DAT151_INTERIOR_ROOM: u8 = 46;

/// `Dat151ZoneShape`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dat151ZoneShape {
    /// Box.
    #[default]
    Box,
    /// Sphere.
    Sphere,
    /// Line.
    Line,
    /// Any other value.
    Other(u8),
}

impl Dat151ZoneShape {
    /// From the stored byte.
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Box,
            1 => Self::Sphere,
            2 => Self::Line,
            o => Self::Other(o),
        }
    }
    /// Stored byte.
    pub fn value(self) -> u8 {
        match self {
            Self::Box => 0,
            Self::Sphere => 1,
            Self::Line => 2,
            Self::Other(o) => o,
        }
    }
}

/// `Dat151AmbientZone.DirAmbience`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DirAmbience {
    /// Name hash.
    pub name: u32,
    /// Volume.
    pub volume: f32,
}

/// `Dat151AmbientZone`.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct Dat151AmbientZone {
    pub flags: u32,
    pub shape: Dat151ZoneShape,
    pub unused0: i16,
    pub unused00: u8,
    pub padding00: u32,
    pub activation_zone_centre: Vec3,
    pub unused01: f32,
    pub activation_zone_size: Vec3,
    pub unused02: f32,
    pub activation_zone_post_rotation_offset: Vec3,
    pub padding01: u32,
    pub activation_zone_size_scale: Vec3,
    pub padding02: u32,
    pub activation_zone_rotation_angle: u16,
    pub padding03: u16,
    pub padding04: u32,
    pub padding05: u32,
    pub padding06: u32,
    pub positioning_zone_centre: Vec3,
    pub unused06: f32,
    pub positioning_zone_size: Vec3,
    pub unused07: f32,
    pub positioning_zone_post_rotation_offset: Vec3,
    pub padding07: u32,
    pub positioning_zone_size_scale: Vec3,
    pub padding08: u32,
    pub positioning_zone_rotation_angle: u16,
    pub padding09: u16,
    pub padding10: u32,
    pub padding11: u32,
    pub padding12: u32,
    pub built_up_factor: f32,
    pub min_ped_density: f32,
    pub max_ped_density: f32,
    pub ped_density_tod: u32,
    pub ped_density_scalar: f32,
    pub max_wind_influence: f32,
    pub min_wind_influence: f32,
    pub wind_elevation_sounds: u32,
    pub environment_rule: u32,
    pub audio_scene: u32,
    pub underwater_creak_factor: f32,
    pub ped_walla_settings: u32,
    pub randomised_radio_settings: u32,
    pub num_rules_to_play: u8,
    pub zone_water_calculation: u8,
    pub unused11: u8,
    pub rules: Vec<u32>,
    pub unused12: u8,
    pub unused13: u8,
    pub unused14: u8,
    pub dir_ambiences: Vec<DirAmbience>,
}

/// `Dat151AmbientRule.Condition`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct AmbientRuleCondition {
    pub name: u32,
    pub value: f32,
    pub condition_type: u8,
    pub bank_loading: u8,
    pub padding: u16,
}

/// `Dat151AmbientRule`.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct Dat151AmbientRule {
    pub flags: u32,
    pub padding01: u32,
    pub padding02: u32,
    pub position: Vec3,
    pub padding03: u32,
    pub child_sound: u32,
    pub category: u32,
    pub last_play_time: u32,
    pub dynamic_bank_id: i32,
    pub dynamic_slot_type: u32,
    pub weight: f32,
    pub min_dist: f32,
    pub max_dist: f32,
    pub min_time_minutes: u16,
    pub max_time_minutes: u16,
    pub min_repeat_time: u16,
    pub min_repeat_time_variance: u16,
    pub spawn_height: u8,
    /// `ExplicitSpawnType` (0 disabled, 1 world relative, 2 interior relative).
    pub explicit_spawn: u8,
    pub max_local_instances: u8,
    pub max_global_instances: u8,
    pub blockability_factor: u8,
    pub max_path_depth: u8,
    pub conditions: Vec<AmbientRuleCondition>,
}

/// `Dat151StaticEmitter`.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct Dat151StaticEmitter {
    pub flags: u32,
    pub child_sound: u32,
    pub radio_station: u32,
    pub position: Vec3,
    pub min_distance: f32,
    pub max_distance: f32,
    pub emitted_volume: i32,
    pub lpf_cutoff: u16,
    pub hpf_cutoff: u16,
    pub rolloff_factor: u16,
    pub padding00: u16,
    pub interior: u32,
    pub room: u32,
    pub radio_station_for_score: u32,
    pub max_leakage: f32,
    pub min_leakage_distance: u16,
    pub max_leakage_distance: u16,
    pub alarm: u32,
    pub on_break_one_shot: u32,
    pub max_path_depth: u8,
    pub small_reverb_send: u8,
    pub medium_reverb_send: u8,
    pub large_reverb_send: u8,
    pub min_time_minutes: u16,
    pub max_time_minutes: u16,
    pub broken_health: f32,
    pub undamaged_health: f32,
}

/// `Dat151InteriorSettings`.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct Dat151InteriorSettings {
    pub flags: u32,
    pub interior_walla_sound_set: u32,
    pub interior_reflections: u32,
    pub rooms: Vec<u32>,
}

/// `Dat151InteriorRoom`.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct Dat151InteriorRoom {
    pub flags: u32,
    pub room_name: u32,
    pub ambient_zone: u32,
    pub interior_type: u8,
    pub padding00: u8,
    pub padding01: i16,
    pub reverb_small: f32,
    pub reverb_medium: f32,
    pub reverb_large: f32,
    pub room_tone_sound: u32,
    pub rain_type: u8,
    pub padding02: u8,
    pub padding03: i16,
    pub exterior_audibility: f32,
    pub room_occlusion_damping: f32,
    pub non_marked_portal_occlusion: f32,
    pub distance_from_portal_for_occlusion: f32,
    pub distance_from_portal_fade_distance: f32,
    pub weapon_metrics: u32,
    pub interior_walla_sound_set: u32,
}

/// Content of a typed `dat151` item.
#[derive(Clone, Debug, PartialEq)]
pub enum Dat151Data {
    /// Ambient zone.
    AmbientZone(Box<Dat151AmbientZone>),
    /// Ambient rule.
    AmbientRule(Box<Dat151AmbientRule>),
    /// Static emitter.
    StaticEmitter(Box<Dat151StaticEmitter>),
    /// Ambient zone list (zone name hashes).
    AmbientZoneList(Vec<u32>),
    /// Static emitter list (emitter name hashes).
    StaticEmitterList(Vec<u32>),
    /// Interior settings.
    InteriorSettings(Box<Dat151InteriorSettings>),
    /// Interior room.
    InteriorRoom(Box<Dat151InteriorRoom>),
}

/// A typed `dat151` item: the shared `Dat151RelData` header plus the content.
#[derive(Clone, Debug, PartialEq)]
pub struct Dat151Item {
    /// `NameTableOffset` (24 bits stored with the type id).
    pub name_table_offset: u32,
    /// Content.
    pub data: Dat151Data,
}

fn rd_vec3(r: &mut DataReader) -> Result<Vec3> {
    Ok(Vec3::new(r.f32()?, r.f32()?, r.f32()?))
}

fn wr_vec3(w: &mut DataWriter, v: Vec3) {
    w.f32(v.x);
    w.f32(v.y);
    w.f32(v.z);
}

fn pad16(w: &mut DataWriter) {
    while w.len() & 0xF != 0 {
        w.u8(0);
    }
}

impl Dat151Data {
    /// `Dat151RelType` id of the content.
    pub fn type_id(&self) -> u8 {
        match self {
            Self::AmbientZone(_) => DAT151_AMBIENT_ZONE,
            Self::AmbientRule(_) => DAT151_AMBIENT_RULE,
            Self::StaticEmitter(_) => DAT151_STATIC_EMITTER,
            Self::AmbientZoneList(_) => DAT151_AMBIENT_ZONE_LIST,
            Self::StaticEmitterList(_) => DAT151_STATIC_EMITTER_LIST,
            Self::InteriorSettings(_) => DAT151_INTERIOR_SETTINGS,
            Self::InteriorRoom(_) => DAT151_INTERIOR_ROOM,
        }
    }
}

impl Dat151Item {
    /// Is this item type one of the typed ones?
    pub fn is_supported(type_id: u8) -> bool {
        matches!(
            type_id,
            DAT151_AMBIENT_ZONE
                | DAT151_AMBIENT_RULE
                | DAT151_STATIC_EMITTER
                | DAT151_AMBIENT_ZONE_LIST
                | DAT151_STATIC_EMITTER_LIST
                | DAT151_INTERIOR_SETTINGS
                | DAT151_INTERIOR_ROOM
        )
    }

    /// Parse the raw bytes of an item (including the type byte). `Ok(None)` for other types.
    pub fn parse(bytes: &[u8]) -> Result<Option<Self>> {
        let mut r = DataReader::new(bytes);
        let head = r.u32()?;
        let type_id = (head & 0xFF) as u8;
        let name_table_offset = (head >> 8) & 0xFF_FFFF;
        let data = match type_id {
            DAT151_AMBIENT_ZONE => Dat151Data::AmbientZone(Box::new(read_zone(&mut r)?)),
            DAT151_AMBIENT_RULE => Dat151Data::AmbientRule(Box::new(read_rule(&mut r)?)),
            DAT151_STATIC_EMITTER => Dat151Data::StaticEmitter(Box::new(read_emitter(&mut r)?)),
            DAT151_AMBIENT_ZONE_LIST | DAT151_STATIC_EMITTER_LIST => {
                let n = r.u32()? as usize;
                if n > r.remaining() / 4 {
                    return Err(Error::invalid("dat151 list count exceeds item size"));
                }
                let v = r.u32_vec(n)?;
                if type_id == DAT151_AMBIENT_ZONE_LIST {
                    Dat151Data::AmbientZoneList(v)
                } else {
                    Dat151Data::StaticEmitterList(v)
                }
            }
            DAT151_INTERIOR_SETTINGS => {
                let flags = r.u32()?;
                let walla = r.u32()?;
                let refl = r.u32()?;
                let n = r.u32()? as usize;
                if n > r.remaining() / 4 {
                    return Err(Error::invalid(
                        "dat151 interior room count exceeds item size",
                    ));
                }
                Dat151Data::InteriorSettings(Box::new(Dat151InteriorSettings {
                    flags,
                    interior_walla_sound_set: walla,
                    interior_reflections: refl,
                    rooms: r.u32_vec(n)?,
                }))
            }
            DAT151_INTERIOR_ROOM => Dat151Data::InteriorRoom(Box::new(Dat151InteriorRoom {
                flags: r.u32()?,
                room_name: r.u32()?,
                ambient_zone: r.u32()?,
                interior_type: r.u8()?,
                padding00: r.u8()?,
                padding01: r.i16()?,
                reverb_small: r.f32()?,
                reverb_medium: r.f32()?,
                reverb_large: r.f32()?,
                room_tone_sound: r.u32()?,
                rain_type: r.u8()?,
                padding02: r.u8()?,
                padding03: r.i16()?,
                exterior_audibility: r.f32()?,
                room_occlusion_damping: r.f32()?,
                non_marked_portal_occlusion: r.f32()?,
                distance_from_portal_for_occlusion: r.f32()?,
                distance_from_portal_fade_distance: r.f32()?,
                weapon_metrics: r.u32()?,
                interior_walla_sound_set: r.u32()?,
            })),
            _ => return Ok(None),
        };
        Ok(Some(Self {
            name_table_offset,
            data,
        }))
    }

    /// New item with default values (`new Dat151AmbientZone(rel)` etc. as the project window
    /// creates them).
    pub fn new(data: Dat151Data) -> Self {
        Self {
            name_table_offset: 0,
            data,
        }
    }

    /// `Write`: the item bytes (type id and name table offset first).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = DataWriter::new();
        let tid = self.data.type_id() as u32;
        w.u32(((self.name_table_offset & 0xFF_FFFF) << 8) + tid);
        match &self.data {
            Dat151Data::AmbientZone(z) => write_zone(&mut w, z),
            Dat151Data::AmbientRule(x) => write_rule(&mut w, x),
            Dat151Data::StaticEmitter(x) => write_emitter(&mut w, x),
            Dat151Data::AmbientZoneList(v) | Dat151Data::StaticEmitterList(v) => {
                w.u32(v.len() as u32);
                for h in v {
                    w.u32(*h);
                }
            }
            Dat151Data::InteriorSettings(x) => {
                w.u32(x.flags);
                w.u32(x.interior_walla_sound_set);
                w.u32(x.interior_reflections);
                w.u32(x.rooms.len() as u32);
                for h in &x.rooms {
                    w.u32(*h);
                }
            }
            Dat151Data::InteriorRoom(x) => {
                w.u32(x.flags);
                w.u32(x.room_name);
                w.u32(x.ambient_zone);
                w.u8(x.interior_type);
                w.u8(x.padding00);
                w.i16(x.padding01);
                w.f32(x.reverb_small);
                w.f32(x.reverb_medium);
                w.f32(x.reverb_large);
                w.u32(x.room_tone_sound);
                w.u8(x.rain_type);
                w.u8(x.padding02);
                w.i16(x.padding03);
                w.f32(x.exterior_audibility);
                w.f32(x.room_occlusion_damping);
                w.f32(x.non_marked_portal_occlusion);
                w.f32(x.distance_from_portal_for_occlusion);
                w.f32(x.distance_from_portal_fade_distance);
                w.u32(x.weapon_metrics);
                w.u32(x.interior_walla_sound_set);
            }
        }
        w.into_inner()
    }

    /// `GetHashTableOffsets`, relative to the start of the item (the type byte), as the writer
    /// stores them in the hash table (`DataOffset + 8 + 4 + offset`, minus the file offset).
    pub fn hash_table_offsets(&self) -> Vec<u32> {
        match &self.data {
            Dat151Data::InteriorSettings(x) => {
                (0..x.rooms.len() as u32).map(|i| 4 + 16 + i * 4).collect()
            }
            Dat151Data::InteriorRoom(_) => vec![4 + 8],
            _ => Vec::new(),
        }
    }
}

fn read_zone(r: &mut DataReader) -> Result<Dat151AmbientZone> {
    let mut z = Dat151AmbientZone {
        flags: r.u32()?,
        shape: Dat151ZoneShape::from_u8(r.u8()?),
        unused0: r.i16()?,
        unused00: r.u8()?,
        padding00: r.u32()?,
        activation_zone_centre: rd_vec3(r)?,
        unused01: r.f32()?,
        activation_zone_size: rd_vec3(r)?,
        unused02: r.f32()?,
        activation_zone_post_rotation_offset: rd_vec3(r)?,
        padding01: r.u32()?,
        activation_zone_size_scale: rd_vec3(r)?,
        padding02: r.u32()?,
        activation_zone_rotation_angle: r.u16()?,
        padding03: r.u16()?,
        padding04: r.u32()?,
        padding05: r.u32()?,
        padding06: r.u32()?,
        positioning_zone_centre: rd_vec3(r)?,
        unused06: r.f32()?,
        positioning_zone_size: rd_vec3(r)?,
        unused07: r.f32()?,
        positioning_zone_post_rotation_offset: rd_vec3(r)?,
        padding07: r.u32()?,
        positioning_zone_size_scale: rd_vec3(r)?,
        padding08: r.u32()?,
        positioning_zone_rotation_angle: r.u16()?,
        padding09: r.u16()?,
        padding10: r.u32()?,
        padding11: r.u32()?,
        padding12: r.u32()?,
        built_up_factor: r.f32()?,
        min_ped_density: r.f32()?,
        max_ped_density: r.f32()?,
        ped_density_tod: r.u32()?,
        ped_density_scalar: r.f32()?,
        max_wind_influence: r.f32()?,
        min_wind_influence: r.f32()?,
        wind_elevation_sounds: r.u32()?,
        environment_rule: r.u32()?,
        audio_scene: r.u32()?,
        underwater_creak_factor: r.f32()?,
        ped_walla_settings: r.u32()?,
        randomised_radio_settings: r.u32()?,
        num_rules_to_play: r.u8()?,
        zone_water_calculation: r.u8()?,
        ..Default::default()
    };
    let num_rules = r.u8()? as usize;
    z.unused11 = r.u8()?;
    z.rules = r.u32_vec(num_rules)?;
    let num_dir = r.u8()? as usize;
    z.unused12 = r.u8()?;
    z.unused13 = r.u8()?;
    z.unused14 = r.u8()?;
    for _ in 0..num_dir {
        z.dir_ambiences.push(DirAmbience {
            name: r.u32()?,
            volume: r.f32()?,
        });
    }
    Ok(z)
}

fn write_zone(w: &mut DataWriter, z: &Dat151AmbientZone) {
    w.u32(z.flags);
    // CodeWalker writes the shape as a uint (the unused bytes become zero)
    w.u32(z.shape.value() as u32);
    w.u32(z.padding00);
    wr_vec3(w, z.activation_zone_centre);
    w.f32(z.unused01);
    wr_vec3(w, z.activation_zone_size);
    w.f32(z.unused02);
    wr_vec3(w, z.activation_zone_post_rotation_offset);
    w.u32(z.padding01);
    wr_vec3(w, z.activation_zone_size_scale);
    w.u32(z.padding02);
    w.u16(z.activation_zone_rotation_angle);
    w.u16(z.padding03);
    w.u32(z.padding04);
    w.u32(z.padding05);
    w.u32(z.padding06);
    wr_vec3(w, z.positioning_zone_centre);
    w.f32(z.unused06);
    wr_vec3(w, z.positioning_zone_size);
    w.f32(z.unused07);
    wr_vec3(w, z.positioning_zone_post_rotation_offset);
    w.u32(z.padding07);
    wr_vec3(w, z.positioning_zone_size_scale);
    w.u32(z.padding08);
    w.u16(z.positioning_zone_rotation_angle);
    w.u16(z.padding09);
    w.u32(z.padding10);
    w.u32(z.padding11);
    w.u32(z.padding12);
    w.f32(z.built_up_factor);
    w.f32(z.min_ped_density);
    w.f32(z.max_ped_density);
    w.u32(z.ped_density_tod);
    w.f32(z.ped_density_scalar);
    w.f32(z.max_wind_influence);
    w.f32(z.min_wind_influence);
    w.u32(z.wind_elevation_sounds);
    w.u32(z.environment_rule);
    w.u32(z.audio_scene);
    w.f32(z.underwater_creak_factor);
    w.u32(z.ped_walla_settings);
    w.u32(z.randomised_radio_settings);
    w.u8(z.num_rules_to_play);
    w.u8(z.zone_water_calculation);
    w.u8(z.rules.len() as u8);
    w.u8(z.unused11);
    for h in &z.rules {
        w.u32(*h);
    }
    w.u8(z.dir_ambiences.len() as u8);
    w.u8(z.unused12);
    w.u8(z.unused13);
    w.u8(z.unused14);
    for d in &z.dir_ambiences {
        w.u32(d.name);
        w.f32(d.volume);
    }
    pad16(w);
}

fn read_rule(r: &mut DataReader) -> Result<Dat151AmbientRule> {
    let mut x = Dat151AmbientRule {
        flags: r.u32()?,
        padding01: r.u32()?,
        padding02: r.u32()?,
        position: rd_vec3(r)?,
        padding03: r.u32()?,
        child_sound: r.u32()?,
        category: r.u32()?,
        last_play_time: r.u32()?,
        dynamic_bank_id: r.i32()?,
        dynamic_slot_type: r.u32()?,
        weight: r.f32()?,
        min_dist: r.f32()?,
        max_dist: r.f32()?,
        min_time_minutes: r.u16()?,
        max_time_minutes: r.u16()?,
        min_repeat_time: r.u16()?,
        min_repeat_time_variance: r.u16()?,
        spawn_height: r.u8()?,
        explicit_spawn: r.u8()?,
        max_local_instances: r.u8()?,
        max_global_instances: r.u8()?,
        blockability_factor: r.u8()?,
        max_path_depth: r.u8()?,
        conditions: Vec::new(),
    };
    let n = r.u16()? as usize;
    for _ in 0..n {
        x.conditions.push(AmbientRuleCondition {
            name: r.u32()?,
            value: r.f32()?,
            condition_type: r.u8()?,
            bank_loading: r.u8()?,
            padding: r.u16()?,
        });
    }
    Ok(x)
}

fn write_rule(w: &mut DataWriter, x: &Dat151AmbientRule) {
    w.u32(x.flags);
    w.u32(x.padding01);
    w.u32(x.padding02);
    wr_vec3(w, x.position);
    w.u32(x.padding03);
    w.u32(x.child_sound);
    w.u32(x.category);
    w.u32(x.last_play_time);
    w.i32(x.dynamic_bank_id);
    w.u32(x.dynamic_slot_type);
    w.f32(x.weight);
    w.f32(x.min_dist);
    w.f32(x.max_dist);
    w.u16(x.min_time_minutes);
    w.u16(x.max_time_minutes);
    w.u16(x.min_repeat_time);
    w.u16(x.min_repeat_time_variance);
    w.u8(x.spawn_height);
    w.u8(x.explicit_spawn);
    w.u8(x.max_local_instances);
    w.u8(x.max_global_instances);
    w.u8(x.blockability_factor);
    w.u8(x.max_path_depth);
    w.u16(x.conditions.len() as u16);
    if !x.conditions.is_empty() {
        for c in &x.conditions {
            w.u32(c.name);
            w.f32(c.value);
            w.u8(c.condition_type);
            w.u8(c.bank_loading);
            w.u16(c.padding);
        }
        pad16(w);
    }
}

fn read_emitter(r: &mut DataReader) -> Result<Dat151StaticEmitter> {
    Ok(Dat151StaticEmitter {
        flags: r.u32()?,
        child_sound: r.u32()?,
        radio_station: r.u32()?,
        position: rd_vec3(r)?,
        min_distance: r.f32()?,
        max_distance: r.f32()?,
        emitted_volume: r.i32()?,
        lpf_cutoff: r.u16()?,
        hpf_cutoff: r.u16()?,
        rolloff_factor: r.u16()?,
        padding00: r.u16()?,
        interior: r.u32()?,
        room: r.u32()?,
        radio_station_for_score: r.u32()?,
        max_leakage: r.f32()?,
        min_leakage_distance: r.u16()?,
        max_leakage_distance: r.u16()?,
        alarm: r.u32()?,
        on_break_one_shot: r.u32()?,
        max_path_depth: r.u8()?,
        small_reverb_send: r.u8()?,
        medium_reverb_send: r.u8()?,
        large_reverb_send: r.u8()?,
        min_time_minutes: r.u16()?,
        max_time_minutes: r.u16()?,
        broken_health: r.f32()?,
        undamaged_health: r.f32()?,
    })
}

fn write_emitter(w: &mut DataWriter, x: &Dat151StaticEmitter) {
    w.u32(x.flags);
    w.u32(x.child_sound);
    w.u32(x.radio_station);
    wr_vec3(w, x.position);
    w.f32(x.min_distance);
    w.f32(x.max_distance);
    w.i32(x.emitted_volume);
    w.u16(x.lpf_cutoff);
    w.u16(x.hpf_cutoff);
    w.u16(x.rolloff_factor);
    w.u16(x.padding00);
    w.u32(x.interior);
    w.u32(x.room);
    w.u32(x.radio_station_for_score);
    w.f32(x.max_leakage);
    w.u16(x.min_leakage_distance);
    w.u16(x.max_leakage_distance);
    w.u32(x.alarm);
    w.u32(x.on_break_one_shot);
    w.u8(x.max_path_depth);
    w.u8(x.small_reverb_send);
    w.u8(x.medium_reverb_send);
    w.u8(x.large_reverb_send);
    w.u16(x.min_time_minutes);
    w.u16(x.max_time_minutes);
    w.f32(x.broken_health);
    w.f32(x.undamaged_health);
}

/// `ProjectForm.NewAudioAmbientZone` defaults: a box zone (10 m positioning, 15 m activation)
/// centred at `pos`.
pub fn new_ambient_zone(pos: Vec3) -> Dat151AmbientZone {
    Dat151AmbientZone {
        flags: 0xAA80_0424,
        shape: Dat151ZoneShape::Box,
        positioning_zone_centre: pos,
        positioning_zone_size: Vec3::splat(10.0),
        positioning_zone_size_scale: Vec3::ONE,
        activation_zone_centre: pos,
        activation_zone_size: Vec3::splat(15.0),
        activation_zone_size_scale: Vec3::ONE,
        num_rules_to_play: 4,
        zone_water_calculation: 1,
        ..Default::default()
    }
}

/// `ProjectForm.NewAudioAmbientRule` defaults.
pub fn new_ambient_rule(pos: Vec3) -> Dat151AmbientRule {
    Dat151AmbientRule {
        position: pos,
        dynamic_bank_id: 0,
        min_dist: 0.0,
        max_dist: 20.0,
        weight: 1.0,
        min_time_minutes: 0,
        max_time_minutes: 1440,
        explicit_spawn: 1,
        max_local_instances: 1,
        max_global_instances: 1,
        blockability_factor: 100,
        max_path_depth: 3,
        ..Default::default()
    }
}

/// `ProjectForm.NewAudioStaticEmitter` defaults.
pub fn new_static_emitter(pos: Vec3) -> Dat151StaticEmitter {
    Dat151StaticEmitter {
        position: pos,
        min_distance: 0.0,
        max_distance: 20.0,
        max_leakage: 1.0,
        max_path_depth: 3,
        min_time_minutes: 0,
        max_time_minutes: 1440,
        ..Default::default()
    }
}

/// `ProjectForm.NewAudioInterior` defaults.
pub fn new_interior_settings() -> Dat151InteriorSettings {
    Dat151InteriorSettings {
        flags: 0xAAAA_A844,
        interior_walla_sound_set: 3_565_506_855,
        interior_reflections: cw_core::joaat("null_sound"),
        rooms: Vec::new(),
    }
}

/// `ProjectForm.NewAudioInteriorRoom` defaults.
pub fn new_interior_room() -> Dat151InteriorRoom {
    Dat151InteriorRoom {
        flags: 0xAAAA_AAAA,
        room_tone_sound: cw_core::joaat("null_sound"),
        interior_walla_sound_set: 3_565_506_855,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_items_round_trip() {
        let mut z = new_ambient_zone(Vec3::new(1.0, 2.0, 3.0));
        z.rules = vec![11, 22];
        z.dir_ambiences = vec![DirAmbience {
            name: 5,
            volume: 0.5,
        }];
        let items = [
            Dat151Data::AmbientZone(Box::new(z)),
            Dat151Data::AmbientRule(Box::new(Dat151AmbientRule {
                conditions: vec![AmbientRuleCondition {
                    name: 7,
                    value: 1.5,
                    condition_type: 2,
                    bank_loading: 1,
                    padding: 0,
                }],
                ..new_ambient_rule(Vec3::ONE)
            })),
            Dat151Data::StaticEmitter(Box::new(new_static_emitter(Vec3::ONE))),
            Dat151Data::AmbientZoneList(vec![1, 2, 3]),
            Dat151Data::StaticEmitterList(vec![]),
            Dat151Data::InteriorSettings(Box::new(Dat151InteriorSettings {
                rooms: vec![9, 8],
                ..Default::default()
            })),
            Dat151Data::InteriorRoom(Box::default()),
        ];
        for d in items {
            let it = Dat151Item {
                name_table_offset: 3,
                data: d,
            };
            let b = it.to_bytes();
            assert_eq!(b[0], it.data.type_id());
            let back = Dat151Item::parse(&b).unwrap().unwrap();
            assert_eq!(back, it);
            assert_eq!(back.to_bytes(), b);
        }
    }
}
