//! Format detection and loading of typed YMAP / YTYP files from raw bytes (RSC7 Meta, PSO or
//! RBF), plus the generic "any meta file" loader used for ymt / ymf / .meta files.

use std::sync::Arc;

use cw_core::{Error, Result};

use crate::meta::Meta;
use crate::pso::PsoFile;
use crate::rbf::RbfFile;
use crate::xml::{meta_to_xml, pso_to_xml, rbf_to_xml};
use crate::xml_meta::xml_to_meta;
use crate::ymap::YmapFile;
use crate::ytyp::YtypFile;

/// Container format of a meta-like file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetaFormat {
    /// RSC7 resource (version 2 "meta").
    Rsc,
    /// `PSIN` PSO file.
    Pso,
    /// `RBF0` binary XML.
    Rbf,
    /// Plain text XML.
    Xml,
}

/// Detect the container format of `data`.
pub fn detect_format(data: &[u8]) -> Option<MetaFormat> {
    if cw_rpf::has_rsc7_header(data) {
        Some(MetaFormat::Rsc)
    } else if PsoFile::is_pso(data) {
        Some(MetaFormat::Pso)
    } else if RbfFile::is_rbf(data) {
        Some(MetaFormat::Rbf)
    } else {
        let t = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
        let t: &[u8] = {
            let mut i = 0;
            while i < t.len() && t[i].is_ascii_whitespace() {
                i += 1;
            }
            &t[i..]
        };
        if t.first() == Some(&b'<') {
            Some(MetaFormat::Xml)
        } else {
            None
        }
    }
}

/// Convert a PSO file to an in-memory [`Meta`] (through CodeWalker's PSO XML and the Meta XML
/// importer), so that the typed Meta based readers can be used on it.
pub fn pso_to_meta(pso: &PsoFile) -> Result<Meta> {
    // Some PSO strings contain control characters that are not valid in XML: drop them.
    let xml: String = pso_to_xml(pso)
        .chars()
        .filter(|&c| {
            matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
        })
        .collect();
    xml_to_meta(&xml)
}

/// A parsed meta-like file of any container format (`YmtFile` / `YmfFile` / `.meta` payloads).
#[derive(Clone, Debug)]
pub enum AnyMeta {
    /// RSC7 meta resource.
    Meta(Meta),
    /// PSO file.
    Pso(PsoFile),
    /// RBF file.
    Rbf(RbfFile),
}

impl AnyMeta {
    /// Parse RSC7 Meta, PSO or RBF bytes (`any_from_bytes`).
    pub fn from_bytes(data: &[u8]) -> Result<AnyMeta> {
        match detect_format(data) {
            Some(MetaFormat::Rsc) => {
                let raw = cw_rpf::parse_rsc7(data)?;
                Ok(AnyMeta::Meta(Meta::from_resource(&raw)?))
            }
            Some(MetaFormat::Pso) => Ok(AnyMeta::Pso(PsoFile::from_bytes(data)?)),
            Some(MetaFormat::Rbf) => Ok(AnyMeta::Rbf(RbfFile::from_bytes(data)?)),
            _ => Err(Error::invalid("not an RSC7 meta, PSO or RBF file")),
        }
    }

    /// CodeWalker XML of the file (`MetaXml.GetXml(...)`).
    pub fn to_xml(&self) -> String {
        match self {
            AnyMeta::Meta(m) => meta_to_xml(m),
            AnyMeta::Pso(p) => pso_to_xml(p),
            AnyMeta::Rbf(r) => rbf_to_xml(r),
        }
    }

    /// File name suffix CodeWalker appends for the XML (`.xml`, `.pso.xml`, `.rbf.xml`).
    pub fn xml_suffix(&self) -> &'static str {
        match self {
            AnyMeta::Meta(_) => ".xml",
            AnyMeta::Pso(_) => ".pso.xml",
            AnyMeta::Rbf(_) => ".rbf.xml",
        }
    }
}

/// `any_from_bytes`: parse a meta-like file of any container format.
pub fn any_from_bytes(data: &[u8]) -> Result<AnyMeta> {
    AnyMeta::from_bytes(data)
}

impl YmapFile {
    /// Load from RSC7 meta, PSO or (untyped, so an error) RBF bytes.
    pub fn from_bytes(data: &[u8]) -> Result<YmapFile> {
        match detect_format(data) {
            Some(MetaFormat::Rsc) => Self::from_resource(&cw_rpf::parse_rsc7(data)?),
            Some(MetaFormat::Pso) => Self::from_pso(PsoFile::from_bytes(data)?),
            Some(MetaFormat::Rbf) => Err(Error::invalid(
                "RBF ymap files have no typed representation (use any_from_bytes)",
            )),
            _ => Err(Error::invalid("not an RSC7 meta or PSO ymap")),
        }
    }

    /// Typed ymap from a parsed PSO file.
    pub fn from_pso(pso: PsoFile) -> Result<YmapFile> {
        let meta = pso_to_meta(&pso)?;
        let mut y = Self::from_meta(meta)?;
        y.pso = Some(Arc::new(pso));
        Ok(y)
    }

    /// Build the [`Meta`] from the typed fields (`YmapFile.Save` before the resource builder).
    pub fn to_meta(&self) -> Result<Meta> {
        crate::meta_write::build_ymap_meta(self)
    }

    /// Serialise the typed ymap as a complete RSC7 file (`YmapFile.Save`): the meta is rebuilt
    /// from the typed fields, so edits are included.
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        crate::meta_build::meta_to_resource_bytes(&self.to_meta()?)
    }

    /// CodeWalker's XML of this ymap (`MetaXml.GetXml(YmapFile)`): the PSO XML for PSO files,
    /// otherwise the Meta XML.
    pub fn to_xml(&self) -> String {
        match &self.pso {
            Some(p) => pso_to_xml(p),
            None => meta_to_xml(&self.meta),
        }
    }
}

impl YtypFile {
    /// Load from RSC7 meta, PSO or (untyped, so an error) RBF bytes. `entry_name` (e.g.
    /// `"vehicles.ytyp"`) is the fallback for the name hash.
    pub fn from_bytes(data: &[u8], entry_name: &str) -> Result<YtypFile> {
        match detect_format(data) {
            Some(MetaFormat::Rsc) => {
                Self::from_resource(&cw_rpf::parse_rsc7(data)?, Some(entry_name))
            }
            Some(MetaFormat::Pso) => Self::from_pso(PsoFile::from_bytes(data)?, Some(entry_name)),
            Some(MetaFormat::Rbf) => Err(Error::invalid(
                "RBF ytyp files have no typed representation (use any_from_bytes)",
            )),
            _ => Err(Error::invalid("not an RSC7 meta or PSO ytyp")),
        }
    }

    /// Typed ytyp from a parsed PSO file.
    pub fn from_pso(pso: PsoFile, entry_name: Option<&str>) -> Result<YtypFile> {
        let meta = pso_to_meta(&pso)?;
        let mut y = Self::from_meta(meta, entry_name)?;
        y.pso = Some(Arc::new(pso));
        Ok(y)
    }

    /// Build the [`Meta`] from the typed fields (`YtypFile.Save` before the resource builder).
    pub fn to_meta(&self) -> Result<Meta> {
        crate::meta_write::build_ytyp_meta(self)
    }

    /// Serialise the typed ytyp as a complete RSC7 file (`YtypFile.Save`): the meta is rebuilt
    /// from the typed fields, so edits are included.
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        crate::meta_build::meta_to_resource_bytes(&self.to_meta()?)
    }

    /// CodeWalker's XML of this ytyp (`MetaXml.GetXml(YtypFile)`).
    pub fn to_xml(&self) -> String {
        match &self.pso {
            Some(p) => pso_to_xml(p),
            None => meta_to_xml(&self.meta),
        }
    }
}

/// `MetaXml.GetXml(YmapFile)`.
pub fn ymap_to_xml(y: &YmapFile) -> String {
    y.to_xml()
}

/// `MetaXml.GetXml(YtypFile)`.
pub fn ytyp_to_xml(y: &YtypFile) -> String {
    y.to_xml()
}
