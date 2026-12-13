//! RPF7 archive reading (`RpfFile`): header, entry tree, nested archives and file extraction.

use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cw_core::error::ResultExt;
use cw_core::{DataReader, Error, RawResource, Result, joaat_lower};
use cw_crypto::GtaKeys;

use crate::entry::{
    RpfBinaryFile, RpfDirectory, RpfEntry, RpfEntryKind, RpfResourceFile, read_binary,
    read_directory, read_resource,
};
use crate::rsc7::{inflate, rsc7_header};

/// `Read + Seek + Send` object used to read archive data.
pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

struct SharedBytes(Arc<Vec<u8>>);
impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Where the bytes of an archive tree come from. Shared by an archive and all its nested archives.
#[derive(Clone, Debug)]
pub enum RpfSource {
    /// A file on disk, opened per operation (archives can be gigabytes).
    Path(Arc<PathBuf>),
    /// An archive held in memory (tests, tools).
    Memory(Arc<Vec<u8>>),
}

impl RpfSource {
    /// Open a fresh reader.
    pub fn open(&self) -> std::io::Result<Box<dyn ReadSeek>> {
        match self {
            RpfSource::Path(p) => Ok(Box::new(std::fs::File::open(p.as_path())?)),
            RpfSource::Memory(b) => Ok(Box::new(Cursor::new(SharedBytes(b.clone())))),
        }
    }
}

/// Archive table of contents encryption (`RpfEncryption`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RpfEncryption {
    /// 0: no encryption (some modded archives).
    None,
    /// `"OPEN"` (0x4E45504F): OpenIV style, unencrypted table of contents.
    Open,
    /// 0x0FFFFFF9: AES.
    Aes,
    /// 0x0FEFFFFF: NG.
    Ng,
    /// Any other value; treated as NG like CodeWalker.
    Unknown(u32),
}

impl RpfEncryption {
    /// Decode the header value.
    pub fn from_u32(v: u32) -> Self {
        match v {
            0 => Self::None,
            0x4E45504F => Self::Open,
            0x0FFF_FFF9 => Self::Aes,
            0x0FEF_FFFF => Self::Ng,
            o => Self::Unknown(o),
        }
    }
    /// The header value.
    pub fn to_u32(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Open => 0x4E45504F,
            Self::Aes => 0x0FFF_FFF9,
            Self::Ng => 0x0FEF_FFFF,
            Self::Unknown(o) => o,
        }
    }
}

/// File/folder statistics (`TotalFileCount` ... `GrandTotal*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RpfCounts {
    /// Files (binary + resource) in this archive only.
    pub total_files: u32,
    /// Folders in this archive only.
    pub total_folders: u32,
    /// Resources in this archive only.
    pub total_resources: u32,
    /// Binary files in this archive only.
    pub total_binary_files: u32,
    /// Archives including nested ones (counting this one).
    pub grand_total_rpfs: u32,
    /// Files including nested archives (counts each nested archive as a file too).
    pub grand_total_files: u32,
    /// Folders including nested archives.
    pub grand_total_folders: u32,
    /// Resources including nested archives.
    pub grand_total_resources: u32,
    /// Binary files including nested archives.
    pub grand_total_binary_files: u32,
}

/// An opened RPF7 archive (header and entry table parsed, file data read lazily).
#[derive(Debug)]
pub struct RpfFile {
    /// Archive file name, original case.
    pub name: String,
    /// Lowercase name.
    pub name_lower: String,
    /// Lowercase path within the game folder / parent archive, `\` separated.
    pub path: String,
    /// File size of the archive (NG key input); for nested archives the stored size.
    pub file_size: u64,
    /// Offset of the archive inside the physical file.
    pub start_pos: u64,
    /// Header version, 0x52504637.
    pub version: u32,
    /// Number of entries.
    pub entry_count: u32,
    /// Size of the names table.
    pub names_length: u32,
    /// TOC encryption.
    pub encryption: RpfEncryption,
    /// Table of contents was AES encrypted (file data uses AES).
    pub is_aes_encrypted: bool,
    /// Table of contents was NG encrypted.
    pub is_ng_encrypted: bool,
    /// All entries; index 0 is the root directory.
    pub entries: Vec<RpfEntry>,
    /// Nested archives.
    pub children: Vec<Arc<RpfFile>>,
    /// Path of the parent archive, if nested.
    pub parent_path: Option<String>,
    /// Index of the entry in the parent archive, if nested.
    pub parent_entry: Option<u32>,
    /// File counts.
    pub counts: RpfCounts,
    /// Errors from nested archives that could not be read.
    pub errors: Vec<String>,
    source: RpfSource,
    keys: Option<Arc<GtaKeys>>,
    child_by_entry: HashMap<u32, usize>,
}

/// `RpfFile.IsValidPath`.
fn is_valid_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 500 {
        return false;
    }
    let mut dirc = 0;
    for c in path.chars() {
        if c == ':' || c == ';' {
            return false;
        }
        if c == '/' || c == '\\' {
            dirc += 1;
        }
    }
    dirc <= 20
}

fn io_err(e: std::io::Error) -> Error {
    Error::Io(e)
}

fn read_exact_at(r: &mut dyn ReadSeek, pos: u64, len: usize) -> Result<Vec<u8>> {
    r.seek(SeekFrom::Start(pos)).map_err(io_err)?;
    let mut v = Vec::new();
    (&mut *r)
        .take(len as u64)
        .read_to_end(&mut v)
        .map_err(io_err)?;
    if v.len() != len {
        return Err(Error::Eof {
            offset: pos,
            needed: len,
            len: v.len(),
        });
    }
    Ok(v)
}

struct ScanParams {
    name: String,
    path: String,
    file_size: u64,
    start_pos: u64,
    source: RpfSource,
    keys: Option<Arc<GtaKeys>>,
    parent_path: Option<String>,
    parent_entry: Option<u32>,
}

impl RpfFile {
    /// Open a root archive from the file system. `rel_path` is the path relative to the game
    /// folder (used for [`RpfFile::path`]); keys come from the global key set.
    pub fn open(path: impl AsRef<Path>, rel_path: &str) -> Result<RpfFile> {
        Self::open_with_keys(path, rel_path, None)
    }

    /// Like [`RpfFile::open`] with an explicit key set.
    pub fn open_with_keys(
        path: impl AsRef<Path>,
        rel_path: &str,
        keys: Option<Arc<GtaKeys>>,
    ) -> Result<RpfFile> {
        let p = path.as_ref();
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let meta = std::fs::metadata(p)
            .map_err(io_err)
            .context(format!("opening {}", p.display()))?;
        let source = RpfSource::Path(Arc::new(p.to_path_buf()));
        let mut r = source.open().map_err(io_err)?;
        Self::scan(
            &mut *r,
            ScanParams {
                name,
                path: rel_path.to_lowercase(),
                file_size: meta.len(),
                start_pos: 0,
                source,
                keys,
                parent_path: None,
                parent_entry: None,
            },
        )
        .context(p.display())
    }

    /// Open an archive held in memory. `name` is the archive file name (NG key input).
    pub fn from_bytes(name: &str, data: Vec<u8>, keys: Option<Arc<GtaKeys>>) -> Result<RpfFile> {
        let len = data.len() as u64;
        let source = RpfSource::Memory(Arc::new(data));
        let mut r = source.open().map_err(io_err)?;
        Self::scan(
            &mut *r,
            ScanParams {
                name: name.to_string(),
                path: name.to_lowercase(),
                file_size: len,
                start_pos: 0,
                source,
                keys,
                parent_path: None,
                parent_entry: None,
            },
        )
    }

    fn resolve_keys(&self) -> Result<Arc<GtaKeys>> {
        match &self.keys {
            Some(k) => Ok(k.clone()),
            None => cw_crypto::global_or_err(),
        }
    }

    /// `RpfFile.ReadHeader` + `ScanStructure`.
    fn scan(r: &mut dyn ReadSeek, p: ScanParams) -> Result<RpfFile> {
        let total_len = r.seek(SeekFrom::End(0)).map_err(io_err)?;
        let hdr = read_exact_at(r, p.start_pos, 16)?;
        let mut h = DataReader::new(&hdr);
        let version = h.u32()?;
        let entry_count = h.u32()?;
        let names_length = h.u32()?;
        let encryption = RpfEncryption::from_u32(h.u32()?);
        if version != 0x5250_4637 {
            return Err(Error::BadMagic {
                expected: "RPF7",
                found: version,
            });
        }
        let table_bytes = entry_count as u64 * 16 + names_length as u64;
        if entry_count == 0 || p.start_pos + 16 + table_bytes > total_len {
            return Err(Error::invalid(format!(
                "RPF header out of range: {entry_count} entries, {names_length} name bytes, file length {total_len}"
            )));
        }
        let mut entriesdata = read_exact_at(r, p.start_pos + 16, entry_count as usize * 16)?;
        let mut namesdata = read_exact_at(
            r,
            p.start_pos + 16 + entry_count as u64 * 16,
            names_length as usize,
        )?;

        let keys_for = |keys: &Option<Arc<GtaKeys>>| -> Result<Arc<GtaKeys>> {
            match keys {
                Some(k) => Ok(k.clone()),
                None => cw_crypto::global_or_err(),
            }
        };
        let (mut is_aes, mut is_ng) = (false, false);
        match encryption {
            RpfEncryption::None | RpfEncryption::Open => {}
            RpfEncryption::Aes => {
                let k = keys_for(&p.keys)?;
                k.decrypt_aes(&mut entriesdata);
                k.decrypt_aes(&mut namesdata);
                is_aes = true;
            }
            RpfEncryption::Ng => {
                let k = keys_for(&p.keys)?;
                k.decrypt_ng(&mut entriesdata, &p.name, p.file_size as u32);
                k.decrypt_ng(&mut namesdata, &p.name, p.file_size as u32);
                is_ng = true;
            }
            RpfEncryption::Unknown(_) => {
                let k = keys_for(&p.keys)?;
                k.decrypt_ng(&mut entriesdata, &p.name, p.file_size as u32);
                k.decrypt_ng(&mut namesdata, &p.name, p.file_size as u32);
            }
        }

        let mut counts = RpfCounts::default();
        let mut entries: Vec<RpfEntry> = Vec::with_capacity(entry_count as usize);
        let mut er = DataReader::new(&entriesdata);
        for _ in 0..entry_count {
            let pos = er.position();
            let y = er.u32()?;
            let x = er.u32()?;
            er.set_position(pos);

            let (name_offset, kind) = if x == 0x7FFF_FF00 {
                counts.total_folders += 1;
                let d = read_directory(&mut er)?;
                (
                    d.name_offset,
                    RpfEntryKind::Directory(RpfDirectory {
                        entries_index: d.entries_index,
                        entries_count: d.entries_count,
                        ..Default::default()
                    }),
                )
            } else if x & 0x8000_0000 == 0 {
                counts.total_binary_files += 1;
                counts.total_files += 1;
                let (no, b) = read_binary(&mut er)?;
                (no, RpfEntryKind::Binary(b))
            } else {
                counts.total_resources += 1;
                counts.total_files += 1;
                let (no, mut res) = read_resource(&mut er)?;
                // resources with size 0xFFFFFF really mean >= 0xFFFFFF: the real size is in the RSC header
                if res.file_size == 0xFF_FFFF {
                    let b = read_exact_at(r, p.start_pos + res.file_offset as u64 * 512, 16)?;
                    res.file_size = (b[7] as u32)
                        | ((b[14] as u32) << 8)
                        | ((b[5] as u32) << 16)
                        | ((b[2] as u32) << 24);
                }
                (no, RpfEntryKind::Resource(res))
            };

            let mut name = read_name(&namesdata, name_offset as usize)?;
            if name.chars().count() > 256 {
                name = name.chars().take(256).collect();
            }
            let name_lower = name.to_lowercase();
            let mut kind = kind;
            if let RpfEntryKind::Resource(res) = &mut kind {
                res.is_encrypted = name_lower.ends_with(".ysc");
            }
            let name_hash = joaat_lower(&name_lower);
            let short_name_hash = match name_lower.rfind('.') {
                Some(i) if i > 0 => joaat_lower(&name_lower[..i]),
                _ => name_hash,
            };
            entries.push(RpfEntry {
                name,
                name_lower,
                path: String::new(),
                name_hash,
                short_name_hash,
                name_offset,
                h1: y,
                h2: x,
                parent: None,
                kind,
            });
        }

        // build the directory tree
        if !entries[0].is_directory() {
            return Err(Error::invalid("RPF root entry is not a directory"));
        }
        entries[0].path = p.path.to_lowercase();
        let mut visited = vec![false; entries.len()];
        visited[0] = true;
        let mut stack = vec![0usize];
        while let Some(di) = stack.pop() {
            let (start, count) = {
                let d = entries[di].as_directory().expect("directory");
                (d.entries_index as usize, d.entries_count as usize)
            };
            let end = start
                .checked_add(count)
                .filter(|&e| e <= entries.len())
                .ok_or_else(|| Error::invalid("RPF directory entry range out of bounds"))?;
            let dir_path = entries[di].path.clone();
            for i in start..end {
                if visited[i] {
                    return Err(Error::invalid("RPF directory structure contains a cycle"));
                }
                visited[i] = true;
                entries[i].parent = Some(di as u32);
                entries[i].path = format!("{}\\{}", dir_path, entries[i].name_lower);
                let is_dir = entries[i].is_directory();
                if let RpfEntryKind::Directory(d) = &mut entries[di].kind {
                    if is_dir {
                        d.directories.push(i as u32);
                    } else {
                        d.files.push(i as u32);
                    }
                }
                if is_dir {
                    stack.push(i);
                }
            }
        }

        // nested archives
        counts.grand_total_rpfs = 1;
        counts.grand_total_files = 1;
        let mut children = Vec::new();
        let mut child_by_entry = HashMap::new();
        let mut errors = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            match &e.kind {
                RpfEntryKind::Binary(b) => {
                    if e.name_lower.ends_with(".rpf") && is_valid_path(&e.path) {
                        let start_pos = p.start_pos + b.file_offset as u64 * 512;
                        let size = e.get_file_size();
                        let res = Self::scan(
                            r,
                            ScanParams {
                                name: e.name.clone(),
                                path: e.path.clone(),
                                file_size: size,
                                start_pos,
                                source: p.source.clone(),
                                keys: p.keys.clone(),
                                parent_path: Some(p.path.to_lowercase()),
                                parent_entry: Some(i as u32),
                            },
                        );
                        match res {
                            Ok(sub) => {
                                counts.grand_total_rpfs += sub.counts.grand_total_rpfs;
                                counts.grand_total_files += sub.counts.grand_total_files;
                                counts.grand_total_folders += sub.counts.grand_total_folders;
                                counts.grand_total_resources += sub.counts.grand_total_resources;
                                counts.grand_total_binary_files +=
                                    sub.counts.grand_total_binary_files;
                                child_by_entry.insert(i as u32, children.len());
                                children.push(Arc::new(sub));
                            }
                            Err(err) => {
                                let msg = format!("{}: {err}", e.path);
                                log::warn!("{msg}");
                                errors.push(msg);
                            }
                        }
                    } else {
                        counts.grand_total_binary_files += 1;
                        counts.grand_total_files += 1;
                    }
                }
                RpfEntryKind::Resource(_) => {
                    counts.grand_total_resources += 1;
                    counts.grand_total_files += 1;
                }
                RpfEntryKind::Directory(_) => counts.grand_total_folders += 1,
            }
        }

        Ok(RpfFile {
            name_lower: p.name.to_lowercase(),
            name: p.name,
            path: p.path.to_lowercase(),
            file_size: p.file_size,
            start_pos: p.start_pos,
            version,
            entry_count,
            names_length,
            encryption,
            is_aes_encrypted: is_aes,
            is_ng_encrypted: is_ng,
            entries,
            children,
            parent_path: p.parent_path,
            parent_entry: p.parent_entry,
            counts,
            errors,
            source: p.source,
            keys: p.keys,
            child_by_entry,
        })
    }

    // ----- navigation -----

    /// Index of the root directory (always 0).
    pub fn root_index(&self) -> u32 {
        0
    }

    /// The root directory entry.
    pub fn root(&self) -> &RpfEntry {
        &self.entries[0]
    }

    /// Entry by index.
    pub fn entry(&self, index: u32) -> Option<&RpfEntry> {
        self.entries.get(index as usize)
    }

    /// Child entry indices of a directory: sub-directories first, then files (as CodeWalker lists them).
    pub fn children(&self, dir: u32) -> Vec<u32> {
        match self.entry(dir).and_then(|e| e.as_directory()) {
            Some(d) => d
                .directories
                .iter()
                .chain(d.files.iter())
                .copied()
                .collect(),
            None => Vec::new(),
        }
    }

    /// The nested archive stored in entry `index`, if it is a `.rpf` that was opened.
    pub fn nested_rpf(&self, index: u32) -> Option<&Arc<RpfFile>> {
        self.child_by_entry.get(&index).map(|&i| &self.children[i])
    }

    /// Physical file on disk (None for in-memory archives).
    pub fn physical_path(&self) -> Option<&Path> {
        match &self.source {
            RpfSource::Path(p) => Some(p.as_path()),
            RpfSource::Memory(_) => None,
        }
    }

    /// True if this archive lives inside the `mods\` folder.
    pub fn is_in_mods_folder(&self) -> bool {
        self.path.starts_with("mods\\")
    }

    /// `GetFiles(folder, recurse)`: files below a `\` separated folder path of this archive.
    pub fn get_files(&self, folder: &str, recurse: bool) -> Vec<u32> {
        let mut dir = 0u32;
        for part in folder.to_lowercase().split('\\').filter(|s| !s.is_empty()) {
            let sub = self
                .entry(dir)
                .and_then(|e| e.as_directory())
                .and_then(|d| {
                    d.directories
                        .iter()
                        .copied()
                        .find(|&i| self.entries[i as usize].name_lower == part)
                });
            match sub {
                Some(s) => dir = s,
                None => return Vec::new(),
            }
        }
        let mut out = Vec::new();
        self.collect_files(dir, recurse, &mut out);
        out
    }

    fn collect_files(&self, dir: u32, recurse: bool, out: &mut Vec<u32>) {
        if let Some(d) = self.entry(dir).and_then(|e| e.as_directory()) {
            out.extend_from_slice(&d.files);
            if recurse {
                for &s in &d.directories {
                    self.collect_files(s, recurse, out);
                }
            }
        }
    }

    // ----- extraction -----

    /// Open a reader on the physical data of this archive tree (for bulk extraction with the `_with` methods).
    pub fn open_reader(&self) -> Result<Box<dyn ReadSeek>> {
        self.source.open().map_err(io_err)
    }

    /// `ExtractFile`: the fully decrypted and decompressed contents of a file entry. Resources are
    /// returned as the concatenated system + graphics data without the 16 byte RSC7 header.
    /// Files of stored size 0 give an empty vector; directories are an error.
    pub fn extract_file(&self, index: u32) -> Result<Vec<u8>> {
        let mut r = self.open_reader()?;
        self.extract_file_with(&mut *r, index)
    }

    /// [`RpfFile::extract_file`] over an existing reader.
    pub fn extract_file_with(&self, r: &mut dyn ReadSeek, index: u32) -> Result<Vec<u8>> {
        let e = self
            .entry(index)
            .ok_or_else(|| Error::invalid("entry index out of range"))?;
        match &e.kind {
            RpfEntryKind::Binary(b) => self.extract_binary(r, e, b),
            RpfEntryKind::Resource(res) => self.extract_resource_data(r, e, res),
            RpfEntryKind::Directory(_) => Err(Error::unsupported("cannot extract a directory")),
        }
    }

    fn decrypt_data(&self, data: &mut [u8], name: &str, ng_length: u32) -> Result<()> {
        let k = self.resolve_keys()?;
        if self.is_aes_encrypted {
            k.decrypt_aes(data);
        } else {
            // assume the archive is NG if not AES (fix for OpenIV modded files)
            k.decrypt_ng(data, name, ng_length);
        }
        Ok(())
    }

    /// `ExtractFileBinary`.
    fn extract_binary(
        &self,
        r: &mut dyn ReadSeek,
        e: &RpfEntry,
        b: &RpfBinaryFile,
    ) -> Result<Vec<u8>> {
        let l = e.get_file_size() as usize;
        if l == 0 {
            return Ok(Vec::new());
        }
        let mut data = read_exact_at(r, self.start_pos + b.file_offset as u64 * 512, l)
            .context(format!("reading {}", e.path))?;
        if b.is_encrypted {
            self.decrypt_data(&mut data, &e.name, b.file_uncompressed_size)?;
        }
        if b.file_size > 0 {
            // apparently this means it's compressed
            data = inflate(&data, b.file_uncompressed_size as usize)
                .context(format!("decompressing {}", e.path))?;
        }
        Ok(data)
    }

    /// Stored (compressed, decrypted) bytes of a resource, without the 16 byte header.
    fn read_resource_stored(
        &self,
        r: &mut dyn ReadSeek,
        e: &RpfEntry,
        res: &RpfResourceFile,
    ) -> Result<Vec<u8>> {
        if res.file_size == 0 {
            return Ok(Vec::new());
        }
        let totlen = res
            .file_size
            .checked_sub(0x10)
            .ok_or_else(|| Error::invalid("resource entry smaller than its header"))?
            as usize;
        let mut data = read_exact_at(
            r,
            self.start_pos + res.file_offset as u64 * 512 + 0x10,
            totlen,
        )
        .context(format!("reading {}", e.path))?;
        if res.is_encrypted {
            self.decrypt_data(&mut data, &e.name, res.file_size)?;
        }
        Ok(data)
    }

    /// `ExtractFileResource`.
    fn extract_resource_data(
        &self,
        r: &mut dyn ReadSeek,
        e: &RpfEntry,
        res: &RpfResourceFile,
    ) -> Result<Vec<u8>> {
        let stored = self.read_resource_stored(r, e, res)?;
        if stored.is_empty() {
            return Ok(stored);
        }
        match inflate(
            &stored,
            res.system_size() as usize + res.graphics_size() as usize,
        ) {
            Ok(d) => Ok(d),
            Err(err) => {
                // CodeWalker falls back to the undecompressed data
                log::debug!(
                    "{}: could not decompress resource ({err}); returning stored data",
                    e.path
                );
                Ok(stored)
            }
        }
    }

    /// Extract a resource entry and split it into system and graphics segments using the page flags.
    pub fn extract_resource(&self, index: u32) -> Result<RawResource> {
        let mut r = self.open_reader()?;
        self.extract_resource_with(&mut *r, index)
    }

    /// [`RpfFile::extract_resource`] over an existing reader.
    pub fn extract_resource_with(&self, r: &mut dyn ReadSeek, index: u32) -> Result<RawResource> {
        let e = self
            .entry(index)
            .ok_or_else(|| Error::invalid("entry index out of range"))?;
        let res = e
            .as_resource()
            .ok_or_else(|| Error::unsupported(format!("{} is not a resource entry", e.path)))?;
        let data = self.extract_resource_data(r, e, res)?;
        Ok(RawResource::from_combined(
            res.version(),
            data,
            res.system_size() as usize,
        ))
    }

    /// Raw export: for a resource the stored (still compressed, but decrypted) data with a
    /// reconstructed RSC7 header (`ResourceBuilder.AddResourceHeader`) so it can be re-opened as a
    /// loose file with [`crate::parse_rsc7`]; for a binary file the same as [`RpfFile::extract_file`].
    pub fn extract_raw(&self, index: u32) -> Result<Vec<u8>> {
        let mut r = self.open_reader()?;
        self.extract_raw_with(&mut *r, index)
    }

    /// [`RpfFile::extract_raw`] over an existing reader.
    pub fn extract_raw_with(&self, r: &mut dyn ReadSeek, index: u32) -> Result<Vec<u8>> {
        let e = self
            .entry(index)
            .ok_or_else(|| Error::invalid("entry index out of range"))?;
        match &e.kind {
            RpfEntryKind::Resource(res) => {
                let stored = self.read_resource_stored(r, e, res)?;
                let mut out = Vec::with_capacity(stored.len() + 16);
                out.extend_from_slice(&rsc7_header(
                    res.version(),
                    res.system_flags.0,
                    res.graphics_flags.0,
                ));
                out.extend_from_slice(&stored);
                Ok(out)
            }
            _ => self.extract_file_with(r, index),
        }
    }
}

/// Read a NUL terminated UTF-8 name at `offset`.
fn read_name(names: &[u8], offset: usize) -> Result<String> {
    let rest = names
        .get(offset..)
        .ok_or_else(|| Error::invalid(format!("entry name offset {offset:#x} out of range")))?;
    let end = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| Error::invalid("unterminated entry name"))?;
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// A handle to one entry of an opened archive: `Arc<RpfFile>` + entry index.
///
/// Cheap to clone, `Send + Sync`; suitable for GUI tree nodes.
#[derive(Clone, Debug)]
pub struct EntryRef {
    /// The archive holding the entry.
    pub file: Arc<RpfFile>,
    /// Index into [`RpfFile::entries`].
    pub index: u32,
}

impl EntryRef {
    /// Handle for the root directory of `file`.
    pub fn root(file: &Arc<RpfFile>) -> EntryRef {
        EntryRef {
            file: file.clone(),
            index: 0,
        }
    }

    /// The entry data.
    pub fn entry(&self) -> &RpfEntry {
        &self.file.entries[self.index as usize]
    }

    /// Entry name (original case; archive name for an archive root).
    pub fn name(&self) -> &str {
        &self.entry().name
    }

    /// Lowercase full path.
    pub fn path(&self) -> &str {
        &self.entry().path
    }

    /// Children (directories first), empty for files.
    pub fn children(&self) -> Vec<EntryRef> {
        self.file
            .children(self.index)
            .into_iter()
            .map(|i| EntryRef {
                file: self.file.clone(),
                index: i,
            })
            .collect()
    }

    /// Parent directory in the same archive.
    pub fn parent(&self) -> Option<EntryRef> {
        self.entry().parent.map(|i| EntryRef {
            file: self.file.clone(),
            index: i,
        })
    }

    /// If this entry is a nested `.rpf`, the opened archive.
    pub fn nested_rpf(&self) -> Option<Arc<RpfFile>> {
        self.file.nested_rpf(self.index).cloned()
    }

    /// See [`RpfFile::extract_file`].
    pub fn extract_file(&self) -> Result<Vec<u8>> {
        self.file.extract_file(self.index)
    }

    /// See [`RpfFile::extract_resource`].
    pub fn extract_resource(&self) -> Result<RawResource> {
        self.file.extract_resource(self.index)
    }

    /// See [`RpfFile::extract_raw`].
    pub fn extract_raw(&self) -> Result<Vec<u8>> {
        self.file.extract_raw(self.index)
    }
}
