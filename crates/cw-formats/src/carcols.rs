//! `carcols.ymt` (`CarColsFile`), `carmodcols.ymt` (`CarModColsFile`) and `carvariations.ymt`
//! (`CarVariationsFile`). Parsed from the CodeWalker style XML of the (PSO / meta / XML) files.

use cw_core::{Error, Result};
use roxmltree::Node;

use crate::vehicles_util::*;

/// `CVehicleModelColor`.
#[derive(Clone, Debug, Default)]
pub struct VehicleModelColor {
    /// ARGB colour.
    pub color: u32,
    /// Metallic id.
    pub metallic_id: String,
    /// Colour name label.
    pub color_name: String,
}

impl VehicleModelColor {
    /// RGBA bytes of the colour.
    pub fn rgba(&self) -> [u8; 4] {
        [
            (self.color >> 16) as u8,
            (self.color >> 8) as u8,
            self.color as u8,
            255,
        ]
    }
}

/// `CVehicleModVisible`.
#[derive(Clone, Debug, Default)]
pub struct VehicleModVisible {
    /// Model (drawable) name hash.
    pub model_name: String,
    /// Mod shop label.
    pub mod_shop_label: String,
    /// Bones turned off by this mod.
    pub turn_off_bones: Vec<String>,
    /// Linked models.
    pub linked_models: Vec<String>,
    /// Type (`VMT_*`).
    pub mod_type: String,
    /// Bone (`chassis`, `bonnet`...).
    pub bone: String,
    /// Collision bone.
    pub collision_bone: String,
    /// Turns off an extra.
    pub turn_off_extra: bool,
}

/// `CVehicleKit`.
#[derive(Clone, Debug, Default)]
pub struct VehicleKit {
    /// Kit name.
    pub kit_name: String,
    /// Kit id.
    pub id: u32,
    /// Kit type (`MKT_STANDARD`, `MKT_SPECIAL`...).
    pub kit_type: String,
    /// Visible mods.
    pub visible_mods: Vec<VehicleModVisible>,
    /// Livery names.
    pub livery_names: Vec<String>,
    /// Secondary livery names.
    pub livery2_names: Vec<String>,
    /// Slot names (mod type -> label).
    pub slot_names: Vec<(String, String)>,
    /// `linkMods` (`CVehicleModLink`): `(model name, bone)` of the models a visible mod links.
    pub link_mods: Vec<(String, String)>,
}

/// `CVehicleWheel`.
#[derive(Clone, Debug, Default)]
pub struct VehicleWheel {
    /// Wheel name (hash source).
    pub wheel_name: String,
    /// Variation.
    pub wheel_variation: String,
    /// Label.
    pub mod_shop_label: String,
    /// Rim radius.
    pub rim_radius: f32,
    /// Rear wheel.
    pub rear: bool,
}

/// `CarColsFile` (carcols.ymt).
#[derive(Clone, Debug, Default)]
pub struct CarColsFile {
    /// Vehicle colours (palette ids index this list).
    pub colors: Vec<VehicleModelColor>,
    /// Kits.
    pub kits: Vec<VehicleKit>,
    /// Wheels per wheel type.
    pub wheels: Vec<Vec<VehicleWheel>>,
    /// Number of light settings.
    pub lights: usize,
    /// Number of siren settings.
    pub sirens: usize,
}

pub(crate) fn parse_kit(n: Node<'_, '_>) -> VehicleKit {
    let mut k = VehicleKit {
        kit_name: child_text(n, "kitName"),
        id: child_int(n, "id") as u32,
        kit_type: child_text(n, "kitType"),
        livery_names: string_items(n, "liveryNames"),
        livery2_names: string_items(n, "livery2Names"),
        ..Default::default()
    };
    for m in items(n, "visibleMods") {
        k.visible_mods.push(VehicleModVisible {
            model_name: child_text(m, "modelName"),
            mod_shop_label: child_text(m, "modShopLabel"),
            turn_off_bones: string_items(m, "turnOffBones"),
            linked_models: string_items(m, "linkedModels"),
            mod_type: child_text(m, "type"),
            bone: child_text(m, "bone"),
            collision_bone: child_text(m, "collisionBone"),
            turn_off_extra: child_bool(m, "turnOffExtra"),
        });
    }
    for l in items(n, "linkMods") {
        k.link_mods
            .push((child_text(l, "modelName"), child_text(l, "bone")));
    }
    for s in items(n, "slotNames") {
        k.slot_names
            .push((child_text(s, "slot"), child_text(s, "name")));
    }
    k
}

impl CarColsFile {
    /// Parse the XML of a carcols file.
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse_doc(xml).map_err(Error::invalid)?;
        let root = doc.root_element();
        let mut f = CarColsFile::default();
        for n in items(root, "Colors") {
            f.colors.push(VehicleModelColor {
                color: child_attr(n, "color", "value")
                    .map(|s| parse_int(&s) as u32)
                    .unwrap_or(0),
                metallic_id: child_text(n, "metallicID"),
                color_name: child_text(n, "colorName"),
            });
        }
        for n in items(root, "Kits") {
            f.kits.push(parse_kit(n));
        }
        for n in items(root, "Wheels") {
            let mut v = Vec::new();
            for w in n
                .children()
                .filter(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case("item"))
            {
                v.push(VehicleWheel {
                    wheel_name: child_text(w, "wheelName"),
                    wheel_variation: child_text(w, "wheelVariation"),
                    mod_shop_label: child_text(w, "modShopLabel"),
                    rim_radius: child_f32(w, "rimRadius"),
                    rear: child_bool(w, "rear"),
                });
            }
            f.wheels.push(v);
        }
        f.lights = items(root, "Lights").len();
        f.sirens = items(root, "Sirens").len();
        Ok(f)
    }
}

/// `CVehicleModColor` (carmodcols).
#[derive(Clone, Debug, Default)]
pub struct VehicleModColor {
    /// Colour id (index into the carcols colour list).
    pub col_id: u32,
    /// Label.
    pub name: String,
}

/// `CarModColsFile` (carmodcols.ymt): the mod shop colour lists plus kits.
#[derive(Clone, Debug, Default)]
pub struct CarModColsFile {
    /// Metallic colours.
    pub metallic: Vec<VehicleModColor>,
    /// Classic colours.
    pub classic: Vec<VehicleModColor>,
    /// Matte colours.
    pub matte: Vec<VehicleModColor>,
    /// Metal colours.
    pub metals: Vec<VehicleModColor>,
    /// Chrome colours.
    pub chrome: Vec<VehicleModColor>,
    /// Kits (when present).
    pub kits: Vec<VehicleKit>,
}

impl CarModColsFile {
    /// Parse the XML of a carmodcols file.
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse_doc(xml).map_err(Error::invalid)?;
        let root = doc.root_element();
        let list = |name: &str| -> Vec<VehicleModColor> {
            items(root, name)
                .into_iter()
                .map(|n| VehicleModColor {
                    col_id: child_int(n, "colorId").max(child_int(n, "col")) as u32,
                    name: child_text(n, "name"),
                })
                .collect()
        };
        Ok(Self {
            metallic: list("metallic"),
            classic: list("classic"),
            matte: list("matte"),
            metals: list("metals"),
            chrome: list("chrome"),
            kits: items(root, "Kits").into_iter().map(parse_kit).collect(),
        })
    }
}

/// One colour combination of a vehicle (`CVehicleModelInfoVariation_2575850962`).
#[derive(Clone, Debug, Default)]
pub struct VehicleColorSet {
    /// Indices: body, specular, pearl, wheels (plus 2 more in newer files).
    pub indices: Vec<u8>,
    /// Livery enable flags.
    pub liveries: Vec<bool>,
}

/// Variation data of one vehicle model.
#[derive(Clone, Debug, Default)]
pub struct VehicleVariation {
    /// Model name.
    pub model_name: String,
    /// Colour combinations.
    pub colors: Vec<VehicleColorSet>,
    /// Kit names.
    pub kits: Vec<String>,
    /// Windows with exposed edges.
    pub windows_with_exposed_edges: Vec<String>,
    /// Light settings id.
    pub light_settings: u8,
    /// Siren settings id.
    pub siren_settings: u8,
}

/// `CarVariationsFile`.
#[derive(Clone, Debug, Default)]
pub struct CarVariationsFile {
    /// Variation data per vehicle.
    pub variation_data: Vec<VehicleVariation>,
}

impl CarVariationsFile {
    /// Parse the XML of a carvariations file.
    #[allow(clippy::field_reassign_with_default)] // fields are filled conditionally
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse_doc(xml).map_err(Error::invalid)?;
        let root = doc.root_element();
        let mut f = CarVariationsFile::default();
        for n in items(root, "variationData") {
            let mut v = VehicleVariation {
                model_name: child_text(n, "modelName"),
                kits: string_items(n, "kits"),
                windows_with_exposed_edges: string_items(n, "windowsWithExposedEdges"),
                light_settings: child_int(n, "lightSettings") as u8,
                siren_settings: child_int(n, "sirenSettings") as u8,
                ..Default::default()
            };
            for cn in items(n, "colors") {
                let mut c = VehicleColorSet::default();
                c.indices = child_text(cn, "indices")
                    .split_whitespace()
                    .filter_map(|s| s.parse().ok())
                    .collect();
                if let Some(l) = child(cn, "liveries") {
                    let its = items(cn, "liveries");
                    if its.is_empty() {
                        c.liveries = l
                            .text()
                            .unwrap_or("")
                            .split_whitespace()
                            .filter_map(|s| s.parse::<u8>().ok())
                            .map(|b| b > 0)
                            .collect();
                    } else {
                        c.liveries = its
                            .iter()
                            .map(|i| {
                                i.attribute("value")
                                    .map(|s| s == "true" || s == "1")
                                    .unwrap_or(false)
                            })
                            .collect();
                    }
                }
                v.colors.push(c);
            }
            f.variation_data.push(v);
        }
        Ok(f)
    }

    /// Variation data of a model (case-insensitive).
    pub fn find(&self, model: &str) -> Option<&VehicleVariation> {
        self.variation_data
            .iter()
            .find(|v| v.model_name.eq_ignore_ascii_case(model))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_variations() {
        let xml = r#"<CVehicleModelInfoVariation><variationData><Item>
<modelName>adder</modelName>
<colors><Item><indices content="char_array">
 1 2 3 4 0 0
</indices><liveries><Item value="false"/><Item value="true"/></liveries></Item></colors>
<kits><Item>0_adder_modkit</Item></kits>
<lightSettings value="2"/><sirenSettings value="0"/>
</Item></variationData></CVehicleModelInfoVariation>"#;
        let f = CarVariationsFile::from_xml(xml).unwrap();
        let v = f.find("ADDER").unwrap();
        assert_eq!(v.colors[0].indices, vec![1, 2, 3, 4, 0, 0]);
        assert_eq!(v.colors[0].liveries, vec![false, true]);
        assert_eq!(v.kits, vec!["0_adder_modkit"]);
        assert_eq!(v.light_settings, 2);
    }

    #[test]
    fn parse_carcols() {
        let xml = r#"<CVehicleModelInfoVarGlobal>
<Colors><Item><color value="0xFF0A0A0A"/><metallicID>0</metallicID><colorName>BLACK</colorName></Item></Colors>
<Kits><Item><kitName>0_adder_modkit</kitName><id value="0"/><kitType>MKT_STANDARD</kitType>
<visibleMods><Item><modelName>adder_spl</modelName><modShopLabel>LBL</modShopLabel><type>VMT_SPOILER</type><bone>chassis</bone></Item></visibleMods></Item></Kits>
</CVehicleModelInfoVarGlobal>"#;
        let f = CarColsFile::from_xml(xml).unwrap();
        assert_eq!(f.colors[0].rgba(), [10, 10, 10, 255]);
        assert_eq!(f.kits[0].visible_mods[0].model_name, "adder_spl");
    }
}
