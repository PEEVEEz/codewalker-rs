//! RSC7 resource parsing.
//!
//! A resource is a pair of memory segments (system and graphics) with internal
//! 64-bit pointers. [`ResourceReader`] resolves those pointers and
//! [`ResCursor`] reads fields sequentially, following the layout of the C#
//! `Read(ResourceDataReader)` methods in CodeWalker.
//!
//! Modules:
//! * [`base`]     – shared building blocks (pgBase, lists, dictionaries)
//! * [`texture`]  – textures and texture dictionaries (YTD)
//! * [`dds`]      – DDS export/import and pixel decoding
//! * [`shader`]   – shader groups and shader parameters
//! * [`vertex`]   – vertex declarations and vertex/index buffers
//! * [`drawable`] – drawables, models, geometries, skeletons (YDR/YDD)
//! * [`frag`]     – fragments (YFT)
//! * [`bounds`]   – collision bounds (YBN)

pub mod base;
pub mod bounds;
pub mod bounds_build;
pub mod bounds_write;
pub mod bounds_xml;
pub mod builder;
pub mod clip;
pub mod dds;
pub mod drawable;
pub mod drawable_write;
pub mod drawable_xml;
pub mod expression;
pub mod filter;
pub mod frag;
pub mod frag_write;
pub mod frag_xml;
pub mod gen9;
pub mod gen9_convert;
pub mod gen9_shader;
pub mod gen9_vertex;
pub mod particle;
pub mod pose;
pub mod reader;
pub mod shader;
pub mod shader_write;
pub mod texture;
pub mod texture_write;
pub mod texture_xml;
pub mod vertex;
pub mod vertex_write;
pub mod xml;

pub use base::*;
pub use reader::{ResCursor, ResRead, ResourceReader};
