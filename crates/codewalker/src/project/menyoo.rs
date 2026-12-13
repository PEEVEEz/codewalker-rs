//! Menyoo "SpoonerPlacements" XML import (`MenyooXml.cs`, `ProjectForm.ImportMenyooXml`).

use cw_meta::YmapFile;
use cw_meta::ymap::{CCarGen, CEntityDef};
use glam::{Quat, Vec3, Vec4};

/// One `<Placement>`.
#[derive(Clone, Debug, Default)]
pub struct MenyooPlacement {
    /// Model hash.
    pub model_hash: u32,
    /// 1 = ped, 2 = vehicle, 3 = object.
    pub ty: i32,
    /// Dynamic object.
    pub dynamic: bool,
    /// Hash name.
    pub hash_name: String,
    /// LOD distance.
    pub lod_distance: f32,
    /// Position.
    pub position: Vec3,
    /// (yaw, pitch, roll) in degrees.
    pub rotation_ypr: Vec3,
    /// `<ObjectProperties>` children.
    pub object_properties: Vec<(String, String)>,
    /// `<VehicleProperties>` children.
    pub vehicle_properties: Vec<(String, String)>,
}

/// SharpDX `Quaternion.RotationYawPitchRoll`.
fn quat_ypr(yaw: f32, pitch: f32, roll: f32) -> Quat {
    let (sr, cr) = (roll * 0.5).sin_cos();
    let (sp, cp) = (pitch * 0.5).sin_cos();
    let (sy, cy) = (yaw * 0.5).sin_cos();
    Quat::from_xyzw(
        cy * sp * cr + sy * cp * sr,
        sy * cp * cr - cy * sp * sr,
        cy * cp * sr - sy * sp * cr,
        cy * cp * cr + sy * sp * sr,
    )
}

impl MenyooPlacement {
    /// `Rotation`: the entity rotation quaternion as stored in `CEntityDef.rotation`.
    pub fn rotation(&self) -> Vec4 {
        let pry = self.rotation_ypr * -(std::f32::consts::PI / 180.0);
        let q = quat_ypr(pry.z, pry.y, pry.x);
        Vec4::new(q.x, q.y, q.z, q.w)
    }
}

fn child_text<'a>(n: roxmltree::Node<'a, 'a>, name: &str) -> &'a str {
    n.children()
        .find(|c| c.has_tag_name(name))
        .and_then(|c| c.text())
        .unwrap_or("")
        .trim()
}

fn props(n: roxmltree::Node<'_, '_>, name: &str) -> Vec<(String, String)> {
    n.children()
        .find(|c| c.has_tag_name(name))
        .map(|p| {
            p.children()
                .filter(|c| c.is_element())
                .map(|c| {
                    (
                        c.tag_name().name().to_string(),
                        c.text().unwrap_or("").to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse a Menyoo XML document.
pub fn parse(xml: &str) -> Result<Vec<MenyooPlacement>, String> {
    let xml = xml.trim_start_matches('\u{feff}');
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("invalid XML: {e}"))?;
    let mut out = Vec::new();
    for n in doc
        .root_element()
        .children()
        .filter(|c| c.has_tag_name("Placement"))
    {
        let hs = child_text(n, "ModelHash").to_ascii_lowercase();
        let hs = hs.strip_prefix("0x").unwrap_or(&hs);
        let f = |s: &str| s.parse::<f32>().unwrap_or(0.0);
        let mut p = MenyooPlacement {
            model_hash: u32::from_str_radix(hs, 16).unwrap_or(0),
            ty: child_text(n, "Type").parse().unwrap_or(0),
            dynamic: child_text(n, "Dynamic").eq_ignore_ascii_case("true"),
            hash_name: child_text(n, "HashName").to_string(),
            lod_distance: f(child_text(n, "LodDistance")),
            object_properties: props(n, "ObjectProperties"),
            vehicle_properties: props(n, "VehicleProperties"),
            ..Default::default()
        };
        if let Some(pr) = n.children().find(|c| c.has_tag_name("PositionRotation")) {
            p.position = Vec3::new(
                f(child_text(pr, "X")),
                f(child_text(pr, "Y")),
                f(child_text(pr, "Z")),
            );
            p.rotation_ypr = Vec3::new(
                f(child_text(pr, "Yaw")),
                f(child_text(pr, "Pitch")),
                f(child_text(pr, "Roll")),
            );
        }
        if !p.hash_name.is_empty() {
            cw_core::JenkIndex::global().ensure(&p.hash_name);
        }
        out.push(p);
    }
    Ok(out)
}

/// Import counts: (entities, car generators, peds ignored, others ignored).
pub type ImportCounts = (usize, usize, usize, usize);

/// Fill a ymap from placements (`ImportMenyooXml`).
pub fn import_into(y: &mut YmapFile, placements: &[MenyooPlacement]) -> ImportCounts {
    let (mut ents, mut cars, mut peds, mut unk) = (0, 0, 0, 0);
    for p in placements {
        match p.ty {
            1 => peds += 1,
            2 => {
                let r = p.rotation();
                let q = Quat::from_xyzw(r.x, r.y, r.z, r.w).inverse();
                let dir = q * Vec3::new(0.0, 5.0, 0.0);
                let livery = p
                    .vehicle_properties
                    .iter()
                    .find(|(n, _)| n == "Livery")
                    .and_then(|(_, v)| v.trim().parse::<i8>().ok())
                    .unwrap_or(0);
                y.car_generators.push(CCarGen {
                    position: p.position,
                    orient_x: dir.x,
                    orient_y: dir.y,
                    perpendicular_length: 2.6,
                    car_model: p.model_hash,
                    flags: 3680,
                    body_color_remap: [-1; 4],
                    pop_group: 0,
                    livery,
                });
                cars += 1;
            }
            3 => {
                let tint = p
                    .object_properties
                    .iter()
                    .find(|(n, _)| n == "TextureVariation")
                    .and_then(|(_, v)| v.trim().parse::<u32>().ok())
                    .unwrap_or(0);
                let def = CEntityDef {
                    archetype_name: p.model_hash,
                    position: p.position,
                    rotation: p.rotation(),
                    scale_xy: 1.0,
                    scale_z: 1.0,
                    flags: if p.dynamic { 0 } else { 32 },
                    parent_index: -1,
                    lod_dist: p.lod_distance.min(10000.0),
                    lod_level: cw_meta::ymap::LODTYPE_ORPHAN_HD,
                    priority_level: 0,
                    ambient_occlusion_multiplier: 255,
                    artificial_ambient_occlusion: 255,
                    tint_value: tint,
                    ..Default::default()
                };
                y.all_entities.push(super::items::ymap_entity(def));
                ents += 1;
            }
            _ => unk += 1,
        }
    }
    super::ymaptools::rebuild_roots(y);
    (ents, cars, peds, unk)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="ISO-8859-1"?>
<SpoonerPlacements>
  <ReferenceCoords><X>1</X><Y>2</Y><Z>3</Z></ReferenceCoords>
  <Placement>
    <ModelHash>0x5A0E9A07</ModelHash>
    <Type>3</Type>
    <Dynamic>false</Dynamic>
    <HashName>prop_test</HashName>
    <ObjectProperties><TextureVariation>2</TextureVariation></ObjectProperties>
    <LodDistance>500</LodDistance>
    <PositionRotation><X>10</X><Y>20</Y><Z>30</Z><Pitch>0</Pitch><Roll>0</Roll><Yaw>90</Yaw></PositionRotation>
  </Placement>
  <Placement><ModelHash>0x1</ModelHash><Type>2</Type>
    <VehicleProperties><Livery>3</Livery></VehicleProperties>
    <PositionRotation><X>0</X><Y>0</Y><Z>0</Z><Pitch>0</Pitch><Roll>0</Roll><Yaw>0</Yaw></PositionRotation>
  </Placement>
  <Placement><ModelHash>0x2</ModelHash><Type>1</Type></Placement>
</SpoonerPlacements>"#;

    #[test]
    fn menyoo_import() {
        let p = parse(XML).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].model_hash, 0x5A0E_9A07);
        assert_eq!(p[0].position, Vec3::new(10.0, 20.0, 30.0));
        let mut y = YmapFile::default();
        let (e, c, peds, u) = import_into(&mut y, &p);
        assert_eq!((e, c, peds, u), (1, 1, 1, 0));
        let ent = &y.all_entities[0].def;
        assert_eq!(ent.tint_value, 2);
        assert_eq!(ent.lod_dist, 500.0);
        assert_eq!(ent.flags, 32);
        // yaw 90 -> rotation about Z by -90 degrees (stored inverted)
        let q = Quat::from_xyzw(
            ent.rotation.x,
            ent.rotation.y,
            ent.rotation.z,
            ent.rotation.w,
        );
        let (axis, ang) = q.to_axis_angle();
        assert!((ang.to_degrees() - 90.0).abs() < 1e-3, "{axis} {ang}");
        assert!(axis.z.abs() > 0.99);
        assert_eq!(y.car_generators[0].livery, 3);
        assert!((y.car_generators[0].orient_y - 5.0).abs() < 1e-4);
    }
}
