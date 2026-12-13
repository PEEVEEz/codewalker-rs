//! XML export / import for every resource type CodeWalker can convert: `ynd` / `ynv` are handled
//! here, everything else is delegated to [`cw_resource::xml`].

use std::path::Path;

use cw_core::{RawResource, Result};
use cw_resource::xml::normalize_file_type;

use crate::{YndFile, YnvFile, ynd_xml, ynv_xml};

/// Export a resource as CodeWalker XML (`MetaXml.GetXml`). `file_type` is the extension
/// (`ynd`, `ynv`, `ytd`, `ydr`, `ydd`, `yft`, `ybn`; leading dots and file names are accepted).
/// Textures are written as `.dds` files into `textures_out` when given.
pub fn export(file_type: &str, raw: &RawResource, textures_out: Option<&Path>) -> Result<String> {
    match normalize_file_type(file_type).as_str() {
        "ynd" => Ok(ynd_xml::ynd_to_xml(&YndFile::from_resource(raw)?)),
        "ynv" => Ok(ynv_xml::ynv_to_xml(&YnvFile::from_resource(raw)?)),
        _ => cw_resource::xml::export(file_type, raw, textures_out),
    }
}

/// Import CodeWalker XML and build the resource (`XmlMeta.GetData`). Returns the complete RSC7
/// file bytes. Textures referenced by `FileName` are loaded from `textures_dir`.
pub fn import(file_type: &str, xml: &str, textures_dir: Option<&Path>) -> Result<Vec<u8>> {
    match normalize_file_type(file_type).as_str() {
        "ynd" => ynd_xml::xml_to_ynd_bytes(xml),
        "ynv" => ynv_xml::xml_to_ynv_bytes(xml),
        _ => cw_resource::xml::import(file_type, xml, textures_dir),
    }
}

/// File types handled by [`export`] / [`import`].
pub const SUPPORTED_TYPES: &[&str] = &["ynd", "ynv", "ytd", "ydr", "ydd", "yft", "ybn"];

/// Export a parsed path node file (`YndXml.GetXml`).
pub fn ynd_to_xml(f: &YndFile) -> String {
    ynd_xml::ynd_to_xml(f)
}

/// Parse YND XML (`XmlYnd.GetYnd`).
pub fn xml_to_ynd(xml: &str) -> Result<YndFile> {
    ynd_xml::xml_to_ynd(xml)
}

/// Export a parsed navmesh file (`YnvXml.GetXml`).
pub fn ynv_to_xml(f: &YnvFile) -> String {
    ynv_xml::ynv_to_xml(f)
}

/// Parse YNV XML (`XmlYnv.GetYnv`).
pub fn xml_to_ynv(xml: &str) -> Result<YnvFile> {
    ynv_xml::xml_to_ynv(xml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_ynd_and_other() {
        let f = crate::ynd_write::tests::sample_file();
        let bytes = f.to_resource_bytes().unwrap();
        let raw = cw_resource::builder::parse_rsc7(&bytes).unwrap();
        let xml = export(".YND", &raw, None).unwrap();
        assert!(xml.contains("<NodeDictionary>"));
        let back = import("nodes35.ynd", &xml, None).unwrap();
        let g = YndFile::from_resource(&cw_resource::builder::parse_rsc7(&back).unwrap()).unwrap();
        assert_eq!(g.node_dictionary.nodes, f.node_dictionary.nodes);
        assert!(export("xyz", &raw, None).is_err());
        assert!(import("xyz", "<a/>", None).is_err());
    }

    #[test]
    fn dispatch_ynv() {
        let f = crate::ynv_write::tests::sample_file(true);
        let raw = cw_resource::builder::parse_rsc7(&f.to_resource_bytes().unwrap()).unwrap();
        let xml = export("ynv", &raw, None).unwrap();
        assert!(xml.contains("<NavMesh>"));
        assert!(import("ynv", &xml, None).is_ok());
    }
}
