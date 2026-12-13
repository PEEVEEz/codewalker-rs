//! Vehicle definitions: `vehicles.meta` (`VehiclesFile`, `VehicleInitData`).
//!
//! Parsed from XML (`vehicles.meta` is a plain XML file in the game archives; PSO versions can
//! be converted with `cw_meta::pso_to_xml`).

use std::collections::HashMap;

use cw_core::{Error, Result};

use crate::vehicles_util::*;

/// One `CVehicleModelInfo__InitData` item (the commonly used fields).
#[derive(Clone, Debug, Default)]
pub struct VehicleInitData {
    /// Model name.
    pub model_name: String,
    /// Texture dictionary name.
    pub txd_name: String,
    /// Handling id.
    pub handling_id: String,
    /// Game (display name label) name.
    pub game_name: String,
    /// Make name label.
    pub vehicle_make_name: String,
    /// Expression dictionary.
    pub expression_dict_name: String,
    /// Expression.
    pub expression_name: String,
    /// Convertible roof animation dictionary (`null` when none).
    pub anim_conv_roof_dict_name: String,
    /// Convertible roof clip.
    pub anim_conv_roof_name: String,
    /// Layout.
    pub layout: String,
    /// Vehicle type (`VEHICLE_TYPE_CAR`...).
    pub vehicle_type: String,
    /// Vehicle class (`VC_MUSCLE`...).
    pub vehicle_class: String,
    /// Wheel type (`VWT_MUSCLE`...).
    pub wheel_type: String,
    /// Plate type.
    pub plate_type: String,
    /// Dashboard type.
    pub dashboard_type: String,
    /// Front wheel scale.
    pub wheel_scale: f32,
    /// Rear wheel scale.
    pub wheel_scale_rear: f32,
    /// Diffuse tint (ARGB).
    pub diffuse_tint: u32,
    /// LOD distances.
    pub lod_distances: Vec<f32>,
    /// Flags (`FLAG_...`).
    pub flags: Vec<String>,
    /// Required extras (`EXTRA_1`...).
    pub required_extras: Vec<String>,
    /// Frequency.
    pub frequency: f32,
    /// Max num.
    pub max_num: i32,
    /// Allow body color mapping.
    pub allow_body_color_mapping: bool,
    /// Trailers.
    pub trailers: Vec<String>,
}

impl VehicleInitData {
    fn load(n: roxmltree::Node<'_, '_>) -> Self {
        Self {
            model_name: child_text(n, "modelName"),
            txd_name: child_text(n, "txdName"),
            handling_id: child_text(n, "handlingId"),
            game_name: child_text(n, "gameName"),
            vehicle_make_name: child_text(n, "vehicleMakeName"),
            expression_dict_name: child_text(n, "expressionDictName"),
            expression_name: child_text(n, "expressionName"),
            anim_conv_roof_dict_name: child_text(n, "animConvRoofDictName"),
            anim_conv_roof_name: child_text(n, "animConvRoofName"),
            layout: child_text(n, "layout"),
            vehicle_type: child_text(n, "type"),
            vehicle_class: child_text(n, "vehicleClass"),
            wheel_type: child_text(n, "wheelType"),
            plate_type: child_text(n, "plateType"),
            dashboard_type: child_text(n, "dashboardType"),
            wheel_scale: child_f32(n, "wheelScale"),
            wheel_scale_rear: child_f32(n, "wheelScaleRear"),
            diffuse_tint: child_attr(n, "diffuseTint", "value")
                .map(|s| parse_int(&s) as u32)
                .unwrap_or(0),
            lod_distances: float_list(n, "lodDistances"),
            flags: tokens(n, "flags"),
            required_extras: tokens(n, "requiredExtras"),
            frequency: child_f32(n, "frequency"),
            max_num: child_int(n, "maxNum") as i32,
            allow_body_color_mapping: child_bool(n, "AllowBodyColorMapping"),
            trailers: string_items(n, "trailers"),
        }
    }

    /// Whether the vehicle has a convertible roof animation.
    pub fn has_conv_roof(&self) -> bool {
        !self.anim_conv_roof_dict_name.is_empty()
            && !self.anim_conv_roof_dict_name.eq_ignore_ascii_case("null")
    }
}

/// `VehiclesFile`.
#[derive(Clone, Debug, Default)]
pub struct VehiclesFile {
    /// `residentTxd`.
    pub resident_txd: String,
    /// All vehicles.
    pub init_datas: Vec<VehicleInitData>,
    /// `txdRelationships` as child -> parent.
    pub txd_relationships: HashMap<String, String>,
}

impl VehiclesFile {
    /// Parse the XML of a `vehicles.meta`.
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse_doc(xml).map_err(Error::invalid)?;
        let root = doc.root_element();
        let mut f = VehiclesFile {
            resident_txd: child_text(root, "residentTxd"),
            ..Default::default()
        };
        for n in items(root, "InitDatas") {
            f.init_datas.push(VehicleInitData::load(n));
        }
        for n in items(root, "txdRelationships") {
            let parent = child_text(n, "parent");
            let child = child_text(n, "child");
            if !parent.is_empty() && !child.is_empty() {
                f.txd_relationships.entry(child).or_insert(parent);
            }
        }
        Ok(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_vehicles() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<CVehicleModelInfo__InitDataList>
<residentTxd>vehshare</residentTxd>
<InitDatas><Item><modelName>adder</modelName><txdName>adder</txdName>
<gameName>ADDER</gameName><animConvRoofDictName>null</animConvRoofDictName>
<wheelScale value="0.25"/><diffuseTint value="0x00FFFFFF"/>
<lodDistances content="float_array">
 10.0
 25.0
</lodDistances><flags>FLAG_A FLAG_B</flags></Item></InitDatas>
<txdRelationships><Item><parent>vehshare</parent><child>adder</child></Item></txdRelationships>
</CVehicleModelInfo__InitDataList>"#;
        let f = VehiclesFile::from_xml(xml).unwrap();
        assert_eq!(f.init_datas[0].model_name, "adder");
        assert_eq!(f.init_datas[0].lod_distances, vec![10.0, 25.0]);
        assert_eq!(f.init_datas[0].flags.len(), 2);
        assert!(!f.init_datas[0].has_conv_roof());
        assert_eq!(f.txd_relationships["adder"], "vehshare");
    }
}
