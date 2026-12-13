//! RPF7 archive reading, extraction and game folder scanning.
//!
//! * [`RpfFile`] – an opened archive (lazy, seek based reads; nested archives are parsed recursively).
//! * [`EntryRef`] – `Arc<RpfFile>` + entry index handle for browsing and extraction.
//! * [`RpfManager`] – scans a game folder, opens all archives and offers path / hash lookups.
//! * [`parse_rsc7`] – loose resource files (RSC7 header + deflated data).
//! * [`RpfResourcePageFlags`] – page flag decoding and resource sizes.
//!
//! Writing or editing archives is not supported.
// TODO: archive writing (WriteHeader, AddFile, EnsureSpace, CreateDirectory, ...) is out of scope.

pub mod entry;
pub mod file;
pub mod flags;
pub mod manager;
pub mod rsc7;
pub mod synthetic;
pub mod write;

pub use entry::{RpfBinaryFile, RpfDirectory, RpfEntry, RpfEntryKind, RpfResourceFile};
pub use file::{EntryRef, ReadSeek, RpfCounts, RpfEncryption, RpfFile, RpfSource};
pub use flags::{
    RpfResourcePage, RpfResourcePageFlags, get_flags_from_blocks, get_flags_from_size,
    get_size_from_flags, get_version_from_flags,
};
pub use manager::{RpfManager, RpfManagerOptions};
pub use rsc7::{
    RSC7_MAGIC, Rsc7Header, build_rsc7, has_rsc7_header, inflate, parse_rsc7, read_rsc7_header,
    rsc7_header,
};
pub use write::{RpfWriter, WriterEntry, edit_archive, inner_path};
