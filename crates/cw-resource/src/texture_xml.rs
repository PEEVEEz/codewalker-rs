//! Texture dictionary XML (`YtdXml` / `XmlYtd` and the `WriteXml` / `ReadXml` methods of
//! `TextureDictionary`, `TextureBase` and `Texture`).

use std::path::Path;

use cw_core::error::ResultExt;
use cw_core::{Error, RawResource, Result};

use crate::dds;
use crate::texture::{Texture, TextureBase, TextureDictionary, TextureFormat, YTD_VERSION_GEN9};
use crate::xml::{
    Node, XmlWriter, child_string, child_u32, children, enum_str, flags_str, parse_doc, parse_enum,
    parse_flags, xml_escape,
};

/// `TextureUsage` member names.
pub const TEXTURE_USAGE_NAMES: &[(u32, &str)] = &[
    (0, "UNKNOWN"),
    (1, "DEFAULT"),
    (2, "TERRAIN"),
    (3, "CLOUDDENSITY"),
    (4, "CLOUDNORMAL"),
    (5, "CABLE"),
    (6, "FENCE"),
    (7, "ENVEFF"),
    (8, "SCRIPT"),
    (9, "WATERFLOW"),
    (10, "WATERFOAM"),
    (11, "WATERFOG"),
    (12, "WATEROCEAN"),
    (13, "WATER"),
    (14, "FOAMOPACITY"),
    (15, "FOAM"),
    (16, "DIFFUSEMIPSHARPEN"),
    (17, "DIFFUSEDETAIL"),
    (18, "DIFFUSEDARK"),
    (19, "DIFFUSEALPHAOPAQUE"),
    (20, "DIFFUSE"),
    (21, "DETAIL"),
    (22, "NORMAL"),
    (23, "SPECULAR"),
    (24, "EMISSIVE"),
    (25, "TINTPALETTE"),
    (26, "SKIPPROCESSING"),
    (27, "DONOTOPTIMIZE"),
    (28, "TEST"),
    (29, "COUNT"),
];

/// `TextureUsageFlags` member names.
pub const TEXTURE_USAGE_FLAG_NAMES: &[(u32, &str)] = &[
    (1, "NOT_HALF"),
    (1 << 1, "HD_SPLIT"),
    (1 << 2, "X2"),
    (1 << 3, "X4"),
    (1 << 4, "Y4"),
    (1 << 5, "X8"),
    (1 << 6, "X16"),
    (1 << 7, "X32"),
    (1 << 8, "X64"),
    (1 << 9, "Y64"),
    (1 << 10, "X128"),
    (1 << 11, "X256"),
    (1 << 12, "X512"),
    (1 << 13, "Y512"),
    (1 << 14, "X1024"),
    (1 << 15, "Y1024"),
    (1 << 16, "X2048"),
    (1 << 17, "Y2048"),
    (1 << 18, "EMBEDDEDSCRIPTRT"),
    (1 << 19, "UNK19"),
    (1 << 20, "UNK20"),
    (1 << 21, "UNK21"),
    (1 << 22, "FLAG_FULL"),
    (1 << 23, "MAPS_HALF"),
    (1 << 24, "UNK24"),
];

/// `TextureFormat` member names.
const TEXTURE_FORMAT_NAMES: &[(u32, &str)] = &[
    (21, "D3DFMT_A8R8G8B8"),
    (22, "D3DFMT_X8R8G8B8"),
    (25, "D3DFMT_A1R5G5B5"),
    (28, "D3DFMT_A8"),
    (32, "D3DFMT_A8B8G8R8"),
    (50, "D3DFMT_L8"),
    (0x3154_5844, "D3DFMT_DXT1"),
    (0x3354_5844, "D3DFMT_DXT3"),
    (0x3554_5844, "D3DFMT_DXT5"),
    (0x3149_5441, "D3DFMT_ATI1"),
    (0x3249_5441, "D3DFMT_ATI2"),
    (0x2037_4342, "D3DFMT_BC7"),
];

/// Write the `TextureBase` fields (`TextureBase.WriteXml`).
pub fn write_texture_base_xml(w: &mut XmlWriter, ind: usize, t: &TextureBase) {
    w.string(ind, "Name", &xml_escape(&t.name));
    w.value(ind, "Unk32", t.unknown_32h);
    w.string(
        ind,
        "Usage",
        &enum_str(t.usage_data & 0x1F, TEXTURE_USAGE_NAMES),
    );
    w.string(
        ind,
        "UsageFlags",
        &flags_str(t.usage_data >> 5, TEXTURE_USAGE_FLAG_NAMES),
    );
    w.value(ind, "ExtraFlags", t.extra_flags);
}

/// Read the `TextureBase` fields (`TextureBase.ReadXml`) into `t`.
pub fn read_texture_base_xml(node: Node<'_, '_>, t: &mut TextureBase) {
    let name = child_string(node, "Name");
    let usage = parse_enum(&child_string(node, "Usage"), TEXTURE_USAGE_NAMES);
    let flags = parse_flags(&child_string(node, "UsageFlags"), TEXTURE_USAGE_FLAG_NAMES);
    t.name_hash = if name.is_empty() {
        0
    } else {
        cw_core::JenkIndex::global().insert(cw_core::joaat_lower(&name), &name);
        cw_core::joaat_lower(&name)
    };
    t.name = name;
    t.unknown_32h = child_u32(node, "Unk32") as u16;
    t.usage_data = (flags << 5) | (usage & 0x1F);
    t.extra_flags = child_u32(node, "ExtraFlags");
}

/// Write a texture (`Texture.WriteXml`); the DDS file is written into `dds_folder` if given.
pub fn write_texture_xml(
    w: &mut XmlWriter,
    ind: usize,
    t: &Texture,
    dds_folder: Option<&Path>,
) -> Result<()> {
    write_texture_base_xml(w, ind, &t.base);
    w.value(ind, "Width", t.width);
    w.value(ind, "Height", t.height);
    w.value(ind, "MipLevels", t.levels);
    w.string(
        ind,
        "Format",
        &enum_str(t.format.to_u32(), TEXTURE_FORMAT_NAMES),
    );
    let file_name = format!("{}.dds", if t.name.is_empty() { "null" } else { &t.name });
    w.string(ind, "FileName", &xml_escape(&file_name));
    if let Some(folder) = dds_folder {
        std::fs::create_dir_all(folder)?;
        // CodeWalker ignores failures here (try/catch); keep going on unsupported formats.
        if let Ok(bytes) = dds::to_dds(t) {
            std::fs::write(folder.join(&file_name), bytes)?;
        }
    }
    Ok(())
}

/// Read a texture (`Texture.ReadXml`), loading the pixel data from `<FileName>` in `dds_folder`.
pub fn read_texture_xml(node: Node<'_, '_>, dds_folder: Option<&Path>) -> Result<Texture> {
    let mut t = Texture::default();
    read_texture_base_xml(node, &mut t.base);
    t.width = child_u32(node, "Width") as u16;
    t.height = child_u32(node, "Height") as u16;
    t.levels = child_u32(node, "MipLevels") as u8;
    t.format = TextureFormat::from_u32(parse_enum(
        &child_string(node, "Format"),
        TEXTURE_FORMAT_NAMES,
    ));
    let file_name = child_string(node, "FileName");
    if let (false, Some(folder)) = (file_name.is_empty(), dds_folder) {
        let path = folder.join(&file_name);
        if !path.exists() {
            return Err(Error::invalid(format!(
                "Texture file not found: {}",
                path.display()
            )));
        }
        let bytes = std::fs::read(&path)?;
        let tex = dds::from_dds(&bytes).map_err(|e| {
            Error::invalid(format!(
                "Texture file format not supported: {}: {e}",
                path.display()
            ))
        })?;
        t.data = tex.data.clone();
        t.width = tex.width;
        t.height = tex.height;
        t.depth = tex.depth;
        t.levels = tex.levels;
        t.format = tex.format;
        t.stride = tex.stride;
    }
    if t.stride == 0 {
        t.stride = t.calculate_stride();
    }
    Ok(t)
}

/// Write the `<Item>` list of a dictionary (`TextureDictionary.WriteXml`).
pub fn write_texture_dict_xml(
    w: &mut XmlWriter,
    ind: usize,
    d: &TextureDictionary,
    dds_folder: Option<&Path>,
) -> Result<()> {
    for t in &d.textures {
        w.open(ind, "Item");
        write_texture_xml(w, ind + 1, t, dds_folder)?;
        w.close(ind, "Item");
    }
    Ok(())
}

/// `TextureDictionary.WriteXmlNode`: `<name>` with the items, self-closing when empty.
pub fn write_texture_dict_node(
    w: &mut XmlWriter,
    ind: usize,
    d: &TextureDictionary,
    dds_folder: Option<&Path>,
    name: &str,
) -> Result<()> {
    if d.textures.is_empty() {
        w.self_closing(ind, name);
    } else {
        w.open(ind, name);
        write_texture_dict_xml(w, ind + 1, d, dds_folder)?;
        w.close(ind, name);
    }
    Ok(())
}

/// `TextureDictionary.ReadXml`: read all `<Item>` textures and sort them by hash.
pub fn read_texture_dict_xml(
    node: Node<'_, '_>,
    dds_folder: Option<&Path>,
) -> Result<TextureDictionary> {
    let mut textures = Vec::new();
    for item in children(node, "Item") {
        textures.push(read_texture_xml(item, dds_folder)?);
    }
    Ok(TextureDictionary::from_textures(textures))
}

/// `YtdXml.GetXml`: export a parsed `.ytd` resource.
pub fn ytd_to_xml(raw: &RawResource, dds_folder: Option<&Path>) -> Result<String> {
    let d = TextureDictionary::from_resource(raw)?;
    texture_dict_to_xml(&d, dds_folder)
}

/// XML text for a texture dictionary.
pub fn texture_dict_to_xml(d: &TextureDictionary, dds_folder: Option<&Path>) -> Result<String> {
    let mut w = XmlWriter::with_header();
    write_texture_dict_node(&mut w, 0, d, dds_folder, "TextureDictionary")?;
    Ok(w.finish())
}

/// `XmlYtd.GetYtd`: parse XML into a texture dictionary.
pub fn xml_to_texture_dict(xml: &str, dds_folder: Option<&Path>) -> Result<TextureDictionary> {
    let doc = parse_doc(xml)?;
    read_texture_dict_xml(doc.root_element(), dds_folder)
}

/// `XmlMeta.GetYtdData`: XML → `.ytd` file bytes.
pub fn xml_to_ytd(xml: &str, dds_folder: Option<&Path>) -> Result<Vec<u8>> {
    xml_to_texture_dict(xml, dds_folder)?
        .to_resource_bytes()
        .context("building ytd")
}

/// Is this a gen9 ytd version?
pub fn is_gen9_ytd(raw: &RawResource) -> bool {
    raw.version == YTD_VERSION_GEN9
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::parse_rsc7;
    use crate::texture::TextureFormat;

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn ytd_xml_roundtrip_with_dds() {
        let dir = std::env::temp_dir().join(format!("cwrs_ytd_xml_{}", std::process::id()));
        let mut t = Texture::default();
        t.name = "MyTex".into();
        t.width = 8;
        t.height = 8;
        t.depth = 1;
        t.levels = 1;
        t.format = TextureFormat::Dxt5;
        t.stride = 32;
        t.usage_data = 20 | ((1 | (1 << 24)) << 5);
        t.data = (0..64u8).collect();
        let d = TextureDictionary::from_textures(vec![t]);
        let xml = texture_dict_to_xml(&d, Some(&dir)).unwrap();
        assert!(xml.contains("<Usage>DIFFUSE</Usage>"));
        assert!(xml.contains("<UsageFlags>NOT_HALF, UNK24</UsageFlags>"));
        assert!(xml.contains("<Format>D3DFMT_DXT5</Format>"));
        let bytes = xml_to_ytd(&xml, Some(&dir)).unwrap();
        let d2 = TextureDictionary::from_resource(&parse_rsc7(&bytes).unwrap()).unwrap();
        let t2 = &d2.textures[0];
        assert_eq!(t2.name, "MyTex");
        assert_eq!(t2.usage_data, d.textures[0].usage_data);
        assert_eq!(t2.data, d.textures[0].data);
        assert_eq!(t2.format, TextureFormat::Dxt5);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
