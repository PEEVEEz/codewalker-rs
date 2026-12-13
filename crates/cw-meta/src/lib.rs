//! Meta, PSO and RBF formats, XML conversion, YMAP/YTYP.
//!
//! * [`meta`]: RSC7 meta resources (schemas + data blocks) and a generic structure reader.
//! * [`pso`]: big-endian PSO files with embedded schema.
//! * [`rbf`]: "RBF0" binary XML.
//! * [`xml`]: CodeWalker-style XML export of all three.
//! * [`ymap`] / [`ytyp`]: typed map data and archetype definitions.
//! * [`names`]: embedded MetaName table.

pub mod io;
pub mod meta;
pub mod meta_build;
pub mod meta_write;
pub mod names;
pub mod pso;
pub mod pso_write;
pub mod rbf;
pub mod rbf_write;
pub mod schema;
pub(crate) mod util;
pub mod xml;
pub mod xml_meta;
pub(crate) mod xml_util;
pub mod ymap;
pub mod ytyp;

pub use io::{
    AnyMeta, MetaFormat, any_from_bytes, detect_format, pso_to_meta, ymap_to_xml, ytyp_to_xml,
};
pub use meta::{Meta, MetaArray, MetaPointer};
pub use names::{meta_name, register_meta_names};
pub use pso::PsoFile;
pub use pso_write::{xml_to_pso, xml_to_pso_bytes};
pub use rbf::RbfFile;
pub use rbf_write::{xml_to_rbf, xml_to_rbf_bytes};
pub use xml::{meta_to_xml, pso_to_xml, rbf_to_xml};
pub use xml_meta::{xml_to_meta, xml_to_meta_bytes};
pub use ymap::{CEntityDef, YmapFile};
pub use ytyp::YtypFile;

#[cfg(test)]
mod tests;
