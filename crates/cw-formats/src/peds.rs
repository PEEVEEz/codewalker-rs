//! Ped definitions: `peds.ymt` / `peds.meta` (`PedsFile`) and per-ped variation info
//! (`PedFile` / `MCPedVariationInfo`).
//!
//! Both are parsed from XML text. Binary PSO / Meta files are converted to CodeWalker style XML
//! first (see `cw_meta::pso_to_xml` / `cw_meta::meta_to_xml`) just like CodeWalker does.

use cw_core::{Error, Result};

use crate::vehicles_util::*;

/// One `CPedModelInfo__InitData` item of `peds.ymt`.
#[derive(Clone, Debug, Default)]
pub struct PedInitData {
    /// Ped model name (`Name`).
    pub name: String,
    /// Props name.
    pub props_name: String,
    /// Animation dictionary (`ClipDictionaryName`, a ycd name).
    pub clip_dictionary_name: String,
    /// Blend shape file.
    pub blend_shape_file_name: String,
    /// Expression set name.
    pub expression_set_name: String,
    /// Expression dictionary (a yed name).
    pub expression_dictionary_name: String,
    /// Expression name inside the dictionary.
    pub expression_name: String,
    /// Ped type.
    pub ped_type: String,
    /// Movement clip set.
    pub movement_clip_set: String,
    /// Ped capsule name.
    pub ped_capsule_name: String,
    /// Ped layout name.
    pub ped_layout_name: String,
    /// Component set name.
    pub ped_component_set_name: String,
    /// Component cloth name.
    pub ped_component_cloth_name: String,
    /// Whether the ped is a streamed GFX ped.
    pub is_streamed_gfx: bool,
    /// Head blend ped (freemode).
    pub is_head_blend_ped: bool,
    /// Relationship group.
    pub relationship_group: String,
    /// Remaining simple text fields (name, text).
    pub other: Vec<(String, String)>,
}

/// A parent / child texture dictionary relationship.
#[derive(Clone, Debug, Default)]
pub struct TxdRelationship {
    /// Parent.
    pub parent: String,
    /// Child.
    pub child: String,
}

/// `PedsFile` (peds.ymt / peds.meta).
#[derive(Clone, Debug, Default)]
pub struct PedsFile {
    /// `residentTxd`.
    pub resident_txd: String,
    /// `residentAnims`.
    pub resident_anims: Vec<String>,
    /// All peds.
    pub init_datas: Vec<PedInitData>,
    /// `txdRelationships`.
    pub txd_relationships: Vec<TxdRelationship>,
}

impl PedsFile {
    /// Parse the XML of a peds file.
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse_doc(xml).map_err(Error::invalid)?;
        let root = doc.root_element();
        let mut f = PedsFile {
            resident_txd: child_text(root, "residentTxd"),
            resident_anims: string_items(root, "residentAnims"),
            ..Default::default()
        };
        for n in items(root, "InitDatas") {
            let mut d = PedInitData {
                name: child_text(n, "Name"),
                props_name: child_text(n, "PropsName"),
                clip_dictionary_name: child_text(n, "ClipDictionaryName"),
                blend_shape_file_name: child_text(n, "BlendShapeFileName"),
                expression_set_name: child_text(n, "ExpressionSetName"),
                expression_dictionary_name: child_text(n, "ExpressionDictionaryName"),
                expression_name: child_text(n, "ExpressionName"),
                ped_type: child_text(n, "Pedtype"),
                movement_clip_set: child_text(n, "MovementClipSet"),
                ped_capsule_name: child_text(n, "PedCapsuleName"),
                ped_layout_name: child_text(n, "PedLayoutName"),
                ped_component_set_name: child_text(n, "PedComponentSetName"),
                ped_component_cloth_name: child_text(n, "PedComponentClothName"),
                is_streamed_gfx: child_bool(n, "IsStreamedGfx"),
                is_head_blend_ped: child_bool(n, "IsHeadBlendPed"),
                relationship_group: child_text(n, "RelationshipGroup"),
                other: Vec::new(),
            };
            for c in n.children().filter(|c| c.is_element()) {
                let tag = c.tag_name().name();
                if let Some(v) = c.attribute("value") {
                    d.other.push((tag.to_string(), v.to_string()));
                } else if let Some(t) = c.text() {
                    let t = t.trim();
                    if !t.is_empty() && c.children().all(|k| !k.is_element()) {
                        d.other.push((tag.to_string(), t.to_string()));
                    }
                }
            }
            f.init_datas.push(d);
        }
        for n in items(root, "txdRelationships") {
            f.txd_relationships.push(TxdRelationship {
                parent: child_text(n, "parent"),
                child: child_text(n, "child"),
            });
        }
        Ok(f)
    }

    /// Find a ped by (case insensitive) name.
    pub fn find(&self, name: &str) -> Option<&PedInitData> {
        self.init_datas
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(name))
    }
}

/// Component type names, indexed by component type (0..12).
pub const COMPONENT_TYPE_NAMES: [&str; 12] = [
    "head", "berd", "hair", "uppr", "lowr", "hand", "feet", "teef", "accs", "task", "decl", "jbib",
];

/// A texture variation (`CPVTextureData`).
#[derive(Clone, Copy, Debug, Default)]
pub struct PedTexData {
    /// Texture id (race suffix).
    pub tex_id: u8,
    /// Distribution.
    pub distribution: u8,
}

/// A component drawable (`MCPVDrawblData`).
#[derive(Clone, Debug, Default)]
pub struct PedDrawblData {
    /// Component type (0..12).
    pub component_type: usize,
    /// Index within the component.
    pub drawable_index: usize,
    /// Prop mask.
    pub prop_mask: u8,
    /// Number of alternatives.
    pub num_alternatives: u8,
    /// Texture variations.
    pub tex_data: Vec<PedTexData>,
    /// Whether the drawable owns cloth.
    pub owns_cloth: bool,
}

impl PedDrawblData {
    /// Prop type (bits 4-5 of the mask).
    pub fn prop_type(&self) -> u8 {
        (self.prop_mask >> 4) & 3
    }

    /// `GetDrawableName(alt)`, e.g. `head_000_r`.
    pub fn drawable_name(&self, alt: usize) -> String {
        let comp = COMPONENT_TYPE_NAMES
            .get(self.component_type)
            .copied()
            .unwrap_or("error");
        let kind = match self.prop_type() {
            0 => "u",
            1 => "r",
            _ => "m",
        };
        let mut r = format!("{comp}_{:03}_{kind}", self.drawable_index);
        if alt > 0 {
            r.push_str(&format!("_{alt}"));
        }
        r
    }

    /// `GetTexturePrefix()`, e.g. `head_diff_000_`.
    pub fn texture_prefix(&self) -> String {
        let comp = COMPONENT_TYPE_NAMES
            .get(self.component_type)
            .copied()
            .unwrap_or("error");
        format!("{comp}_diff_{:03}_", self.drawable_index)
    }

    /// `GetTextureSuffix(n)`, e.g. `a_whi`.
    pub fn texture_suffix(&self, texnum: usize) -> String {
        const ALPHAS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
        let id = self.tex_data.get(texnum).map(|t| t.tex_id).unwrap_or(0);
        let race = match id {
            0 => "uni",
            1 => "whi",
            2 => "bla",
            3 => "chi",
            4 => "lat",
            5 => "ara",
            8 => "kor",
            10 => "pak",
            _ => "whi",
        };
        format!("{}_{race}", ALPHAS[texnum % 26] as char)
    }

    /// `GetTextureName(n)`.
    pub fn texture_name(&self, texnum: usize) -> String {
        format!("{}{}", self.texture_prefix(), self.texture_suffix(texnum))
    }
}

/// A component slot (`MCPVComponentData`): all drawables of one component type.
#[derive(Clone, Debug, Default)]
pub struct PedComponentData {
    /// Number of available textures.
    pub num_avail_tex: u8,
    /// Drawables.
    pub drawables: Vec<PedDrawblData>,
}

/// A prop (`CPedPropMetaData`).
#[derive(Clone, Debug, Default)]
pub struct PedPropMetaData {
    /// Audio id hash.
    pub audio_id: String,
    /// Anchor id (0 head, 1 eyes, 2 ears, 3 mouth, 4 left hand, 5 right hand, 6 left wrist, 7 right wrist, 8 hip).
    pub anchor_id: i32,
    /// Prop index within the anchor.
    pub prop_id: i32,
    /// Texture variations.
    pub tex_data: Vec<PedTexData>,
    /// Number of alternatives.
    pub num_alternatives: u32,
}

/// Prop anchor names by anchor id.
pub const PROP_ANCHOR_NAMES: [&str; 9] = [
    "p_head", "p_eyes", "p_ears", "p_mouth", "p_lhand", "p_rhand", "p_lwrist", "p_rwrist", "p_hip",
];

impl PedPropMetaData {
    /// Drawable name of the prop, e.g. `p_head_000` (alternative suffix `_N`).
    pub fn drawable_name(&self, prop_index: usize, alt: usize) -> String {
        let a = PROP_ANCHOR_NAMES
            .get(self.anchor_id.max(0) as usize)
            .copied()
            .unwrap_or("p_head");
        let mut r = format!("{a}_{prop_index:03}");
        if alt > 0 {
            r.push_str(&format!("_{alt}"));
        }
        r
    }

    /// Texture name of the prop, e.g. `p_head_diff_000_a`.
    pub fn texture_name(&self, prop_index: usize, texnum: usize) -> String {
        const ALPHAS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
        let a = PROP_ANCHOR_NAMES
            .get(self.anchor_id.max(0) as usize)
            .copied()
            .unwrap_or("p_head");
        format!("{a}_diff_{prop_index:03}_{}", ALPHAS[texnum % 26] as char)
    }
}

/// `MCPedVariationInfo`: the per-ped `.ymt`.
#[derive(Clone, Debug, Default)]
pub struct PedVariationInfo {
    /// For each of the 12 component types, the index into [`Self::components`] (255 = none).
    pub component_indices: Vec<u8>,
    /// Component slots.
    pub components: Vec<PedComponentData>,
    /// Props (`propInfo.aPropMetaData`).
    pub props: Vec<PedPropMetaData>,
    /// Anchor table of the props: (anchor, props per anchor, texture counts...).
    pub anchors: Vec<(i32, Vec<i32>)>,
    /// Number of selection sets.
    pub selection_sets: usize,
}

impl PedVariationInfo {
    /// Parse the XML of a ped variation ymt (root `CPedVariationInfo`).
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse_doc(xml).map_err(Error::invalid)?;
        let root = doc.root_element();
        let mut v = PedVariationInfo {
            component_indices: Vec::new(),
            ..Default::default()
        };
        // availComp: 12 bytes, "255 255 0 ..." or one <Item> each
        let avail = {
            let t = tokens(root, "availComp");
            if t.is_empty() {
                string_items(root, "availComp")
            } else {
                t
            }
        };
        v.component_indices = avail.iter().map(|s| parse_int(s) as u8).collect();
        for cn in items(root, "aComponentData3") {
            let mut c = PedComponentData {
                num_avail_tex: child_int(cn, "numAvailTex") as u8,
                drawables: Vec::new(),
            };
            for (i, dn) in items(cn, "aDrawblData3").into_iter().enumerate() {
                let mut d = PedDrawblData {
                    drawable_index: i,
                    prop_mask: child_int(dn, "propMask") as u8,
                    num_alternatives: child_int(dn, "numAlternatives") as u8,
                    ..Default::default()
                };
                for tn in items(dn, "aTexData") {
                    d.tex_data.push(PedTexData {
                        tex_id: child_int(tn, "texId") as u8,
                        distribution: child_int(tn, "distribution") as u8,
                    });
                }
                if let Some(cl) = child(dn, "clothData") {
                    d.owns_cloth = child_bool(cl, "ownsCloth");
                }
                c.drawables.push(d);
            }
            v.components.push(c);
        }
        // assign component types (like MCPedVariationInfo.Load)
        for (ty, &ci) in v.component_indices.iter().enumerate().take(12) {
            if ci > 0
                && let Some(c) = v.components.get_mut(ci as usize)
            {
                for d in &mut c.drawables {
                    d.component_type = ty;
                }
            }
        }
        v.selection_sets = items(root, "aSelectionSets").len();
        if let Some(pi) = child(root, "propInfo") {
            for pn in items(pi, "aPropMetaData") {
                let mut p = PedPropMetaData {
                    audio_id: child_text(pn, "audioId"),
                    anchor_id: child_int(pn, "anchorId") as i32,
                    prop_id: child_int(pn, "propId") as i32,
                    num_alternatives: child_int(pn, "numAlternatives") as u32,
                    tex_data: Vec::new(),
                };
                for tn in items(pn, "texData") {
                    p.tex_data.push(PedTexData {
                        tex_id: child_int(tn, "texId") as u8,
                        distribution: child_int(tn, "distribution") as u8,
                    });
                }
                v.props.push(p);
            }
            for an in items(pi, "aAnchors") {
                let anchor = child_int(an, "anchor") as i32;
                let list = items(an, "props")
                    .into_iter()
                    .map(|i| parse_int(i.text().unwrap_or("")) as i32)
                    .collect();
                v.anchors.push((anchor, list));
            }
        }
        Ok(v)
    }

    /// Component data of a component type (`GetComponentData`).
    pub fn component_data(&self, component_type: usize) -> Option<&PedComponentData> {
        if component_type > 11 {
            return None;
        }
        let i = *self.component_indices.get(component_type)? as usize;
        self.components.get(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_peds() {
        let xml = r#"<?xml version="1.0"?>
<CPedModelInfo__InitDataList>
  <residentTxd>CommonTxd</residentTxd>
  <residentAnims/>
  <InitDatas>
    <Item><Name>A_C_Cat_01</Name><ClipDictionaryName>creaturemetadata</ClipDictionaryName>
      <IsStreamedGfx value="true"/><Age value="3"/></Item>
  </InitDatas>
</CPedModelInfo__InitDataList>"#;
        let f = PedsFile::from_xml(xml).unwrap();
        assert_eq!(f.init_datas.len(), 1);
        assert!(f.init_datas[0].is_streamed_gfx);
        assert_eq!(
            f.find("a_c_cat_01").unwrap().clip_dictionary_name,
            "creaturemetadata"
        );
    }

    #[test]
    fn drawable_names() {
        let d = PedDrawblData {
            component_type: 3,
            drawable_index: 5,
            prop_mask: 0x10,
            tex_data: vec![PedTexData {
                tex_id: 1,
                distribution: 0,
            }],
            ..Default::default()
        };
        assert_eq!(d.drawable_name(0), "uppr_005_r");
        assert_eq!(d.drawable_name(2), "uppr_005_r_2");
        assert_eq!(d.texture_name(0), "uppr_diff_005_a_whi");
    }

    /// Needs `CW_TEST_XML_DIR` with `peds.xml` / `veh.xml` dumped by `cw xml`.
    #[test]
    #[ignore]
    fn real_files() {
        let Ok(d) = std::env::var("CW_TEST_XML_DIR") else {
            return;
        };
        let p = std::fs::read_to_string(format!("{d}/peds.xml")).unwrap();
        let f = PedsFile::from_xml(&p).unwrap();
        assert!(f.init_datas.len() > 500, "{}", f.init_datas.len());
        assert!(f.find("Player_One").is_some());
        let v = std::fs::read_to_string(format!("{d}/veh.xml")).unwrap();
        let v = crate::vehicles::VehiclesFile::from_xml(&v).unwrap();
        assert!(v.init_datas.len() > 100, "{}", v.init_datas.len());
        assert!(v.init_datas.iter().all(|x| !x.model_name.is_empty()));
    }
}
