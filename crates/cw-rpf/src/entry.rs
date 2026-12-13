//! Archive entries (`RpfEntry`, `RpfDirectoryEntry`, `RpfBinaryFileEntry`, `RpfResourceFileEntry`).

use cw_core::{DataReader, Error, Result};

use crate::flags::{RpfResourcePageFlags, get_version_from_flags};

/// Directory entry payload.
#[derive(Clone, Debug, Default)]
pub struct RpfDirectory {
    /// Index of the first child entry in the archive's entry table.
    pub entries_index: u32,
    /// Number of child entries.
    pub entries_count: u32,
    /// Indices of child directories (filled when the tree is built).
    pub directories: Vec<u32>,
    /// Indices of child files (filled when the tree is built).
    pub files: Vec<u32>,
}

/// Binary (non-resource) file entry payload.
#[derive(Clone, Debug, Default)]
pub struct RpfBinaryFile {
    /// Offset in 512 byte blocks, relative to the archive start.
    pub file_offset: u32,
    /// Stored (compressed) size; 0 means the file is stored uncompressed.
    pub file_size: u32,
    /// Uncompressed size.
    pub file_uncompressed_size: u32,
    /// Encryption flag (`EncryptionType` 0 or 1).
    pub is_encrypted: bool,
    /// Raw encryption type value.
    pub encryption_type: u32,
}

/// Resource file entry payload.
#[derive(Clone, Debug, Default)]
pub struct RpfResourceFile {
    /// Offset in 512 byte blocks, relative to the archive start.
    pub file_offset: u32,
    /// Stored size including the 16 byte RSC header (the 0xFFFFFF case is resolved on read).
    pub file_size: u32,
    /// System segment flags.
    pub system_flags: RpfResourcePageFlags,
    /// Graphics segment flags.
    pub graphics_flags: RpfResourcePageFlags,
    /// True for entries whose data is encrypted (`.ysc`).
    pub is_encrypted: bool,
}

impl RpfResourceFile {
    /// Resource version `(systemVersion << 4) + graphicsVersion`.
    pub fn version(&self) -> u32 {
        get_version_from_flags(self.system_flags.0, self.graphics_flags.0)
    }
    /// Size of the system segment according to the flags.
    pub fn system_size(&self) -> u32 {
        self.system_flags.size()
    }
    /// Size of the graphics segment according to the flags.
    pub fn graphics_size(&self) -> u32 {
        self.graphics_flags.size()
    }
}

/// The three entry kinds.
#[derive(Clone, Debug)]
pub enum RpfEntryKind {
    /// A directory.
    Directory(RpfDirectory),
    /// A binary file (may be compressed and/or encrypted).
    Binary(RpfBinaryFile),
    /// A resource file (`.ydr`, `.ytd`, ...).
    Resource(RpfResourceFile),
}

/// One entry of an archive's table of contents.
#[derive(Clone, Debug)]
pub struct RpfEntry {
    /// Name with original case.
    pub name: String,
    /// Lowercase name.
    pub name_lower: String,
    /// Full path in lowercase with `\` separators, starting with the archive path.
    pub path: String,
    /// Jenkins hash of the lowercase name.
    pub name_hash: u32,
    /// Jenkins hash of the lowercase name without extension.
    pub short_name_hash: u32,
    /// Offset of the name in the names table.
    pub name_offset: u32,
    /// First header dword.
    pub h1: u32,
    /// Second header dword.
    pub h2: u32,
    /// Parent directory entry index (None for the root).
    pub parent: Option<u32>,
    /// Kind specific data.
    pub kind: RpfEntryKind,
}

impl RpfEntry {
    /// True for directories.
    pub fn is_directory(&self) -> bool {
        matches!(self.kind, RpfEntryKind::Directory(_))
    }
    /// True for binary or resource files.
    pub fn is_file(&self) -> bool {
        !self.is_directory()
    }
    /// True for resource files.
    pub fn is_resource(&self) -> bool {
        matches!(self.kind, RpfEntryKind::Resource(_))
    }
    /// True for binary files.
    pub fn is_binary(&self) -> bool {
        matches!(self.kind, RpfEntryKind::Binary(_))
    }
    /// Directory payload.
    pub fn as_directory(&self) -> Option<&RpfDirectory> {
        match &self.kind {
            RpfEntryKind::Directory(d) => Some(d),
            _ => None,
        }
    }
    /// Binary file payload.
    pub fn as_binary(&self) -> Option<&RpfBinaryFile> {
        match &self.kind {
            RpfEntryKind::Binary(b) => Some(b),
            _ => None,
        }
    }
    /// Resource file payload.
    pub fn as_resource(&self) -> Option<&RpfResourceFile> {
        match &self.kind {
            RpfEntryKind::Resource(r) => Some(r),
            _ => None,
        }
    }
    /// `FileOffset` in 512 byte blocks (files only).
    pub fn file_offset(&self) -> Option<u32> {
        match &self.kind {
            RpfEntryKind::Binary(b) => Some(b.file_offset),
            RpfEntryKind::Resource(r) => Some(r.file_offset),
            RpfEntryKind::Directory(_) => None,
        }
    }
    /// `RpfFileEntry.GetFileSize()`: the stored size, or for size 0 the uncompressed size
    /// (binary) / the size from the page flags (resource).
    pub fn get_file_size(&self) -> u64 {
        match &self.kind {
            RpfEntryKind::Binary(b) => {
                if b.file_size == 0 {
                    b.file_uncompressed_size as u64
                } else {
                    b.file_size as u64
                }
            }
            RpfEntryKind::Resource(r) => {
                if r.file_size == 0 {
                    r.system_size() as u64 + r.graphics_size() as u64
                } else {
                    r.file_size as u64
                }
            }
            RpfEntryKind::Directory(_) => 0,
        }
    }
    /// Uncompressed size where known (binary: stored field; resource: system + graphics size).
    pub fn uncompressed_size(&self) -> Option<u64> {
        match &self.kind {
            RpfEntryKind::Binary(b) => Some(b.file_uncompressed_size as u64),
            RpfEntryKind::Resource(r) => Some(r.system_size() as u64 + r.graphics_size() as u64),
            RpfEntryKind::Directory(_) => None,
        }
    }
    /// `GetShortName`: name without the last extension.
    pub fn short_name(&self) -> &str {
        match self.name.rfind('.') {
            Some(i) if i > 0 => &self.name[..i],
            _ => &self.name,
        }
    }
    /// `GetShortNameLower`.
    pub fn short_name_lower(&self) -> &str {
        match self.name_lower.rfind('.') {
            Some(i) if i > 0 => &self.name_lower[..i],
            _ => &self.name_lower,
        }
    }
    /// Lowercase extension including the dot (e.g. `.ydr`), or empty.
    pub fn extension(&self) -> &str {
        match self.name_lower.rfind('.') {
            Some(i) => &self.name_lower[i..],
            None => "",
        }
    }
}

/// Raw directory fields read from the table of contents.
pub(crate) struct RawDir {
    pub name_offset: u32,
    pub entries_index: u32,
    pub entries_count: u32,
}

/// `RpfDirectoryEntry.Read`.
pub(crate) fn read_directory(r: &mut DataReader) -> Result<RawDir> {
    let name_offset = r.u32()?;
    let ident = r.u32()?;
    if ident != 0x7FFF_FF00 {
        return Err(Error::invalid("Error in RPF7 directory entry."));
    }
    Ok(RawDir {
        name_offset,
        entries_index: r.u32()?,
        entries_count: r.u32()?,
    })
}

/// `RpfBinaryFileEntry.Read`: returns (name offset, payload).
pub(crate) fn read_binary(r: &mut DataReader) -> Result<(u32, RpfBinaryFile)> {
    let buf = r.u64()?;
    let name_offset = (buf as u32) & 0xFFFF;
    let file_size = ((buf >> 16) as u32) & 0xFF_FFFF;
    let file_offset = ((buf >> 40) as u32) & 0xFF_FFFF;
    let file_uncompressed_size = r.u32()?;
    let encryption_type = r.u32()?;
    let is_encrypted = match encryption_type {
        0 => false,
        1 => true,
        _ => return Err(Error::invalid("Error in RPF7 file entry.")),
    };
    Ok((
        name_offset,
        RpfBinaryFile {
            file_offset,
            file_size,
            file_uncompressed_size,
            is_encrypted,
            encryption_type,
        },
    ))
}

/// `RpfResourceFileEntry.Read` (without the 0xFFFFFF size fix-up, done by the caller):
/// returns (name offset, payload).
pub(crate) fn read_resource(r: &mut DataReader) -> Result<(u32, RpfResourceFile)> {
    let name_offset = r.u16()? as u32;
    let b1 = r.array::<3>()?;
    let file_size = b1[0] as u32 + ((b1[1] as u32) << 8) + ((b1[2] as u32) << 16);
    let b2 = r.array::<3>()?;
    let file_offset = (b2[0] as u32 + ((b2[1] as u32) << 8) + ((b2[2] as u32) << 16)) & 0x7F_FFFF;
    let system_flags = RpfResourcePageFlags(r.u32()?);
    let graphics_flags = RpfResourcePageFlags(r.u32()?);
    Ok((
        name_offset,
        RpfResourceFile {
            file_offset,
            file_size,
            system_flags,
            graphics_flags,
            is_encrypted: false,
        },
    ))
}
