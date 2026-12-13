//! Core utilities shared by all codewalker-rs crates.
//!
//! * [`hash`] – Jenkins one-at-a-time ("joaat") hashing used everywhere in GTA V.
//! * [`jenk_index`] – global hash → string dictionary used to display names for hashes.
//! * [`reader`] – little/big-endian binary reader and writer over byte slices.
//! * [`RawResource`] – a decompressed RSC7 resource split into system and graphics pages.

pub mod error;
pub mod hash;
pub mod jenk_index;
pub mod reader;

pub use error::{Error, Result};
pub use glam;
pub use hash::{MetaHash, joaat, joaat_bytes, joaat_lower};
pub use jenk_index::JenkIndex;
pub use reader::{DataReader, DataWriter, Endian};

/// A decompressed RSC7 resource, as stored inside an RPF archive.
///
/// The data is split in two virtual memory segments. Pointers inside the
/// resource address the system segment at base `0x5000_0000` and the graphics
/// segment at base `0x6000_0000`.
#[derive(Clone, Debug, Default)]
pub struct RawResource {
    /// Resource version from the RSC7 header (e.g. 162 for YDR, 13 for YTD).
    pub version: u32,
    /// System (virtual) memory segment.
    pub system: Vec<u8>,
    /// Graphics (physical) memory segment.
    pub graphics: Vec<u8>,
}

impl RawResource {
    pub const SYSTEM_BASE: u64 = 0x5000_0000;
    pub const GRAPHICS_BASE: u64 = 0x6000_0000;

    /// Build from one decompressed buffer holding the system segment
    /// followed by the graphics segment.
    pub fn from_combined(version: u32, data: Vec<u8>, system_size: usize) -> Self {
        let mut system = data;
        let system_size = system_size.min(system.len());
        let graphics = system.split_off(system_size);
        Self {
            version,
            system,
            graphics,
        }
    }
}
