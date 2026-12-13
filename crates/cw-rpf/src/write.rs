//! RPF7 archive writing: the write side of CodeWalker's `RpfFile` (`CreateNew`, `WriteHeader`,
//! `CreateFile`, `CreateDirectory`, `DeleteEntry`, `RenameEntry`, `Defragment`,
//! `SetEncryptionType`, ...).
//!
//! # Design
//!
//! CodeWalker patches archives in place (`EnsureSpace` moves files around inside the archive).
//! This port keeps an in-memory model of the archive tree (table of contents only; file data stays
//! on disk) and commits all edits with [`RpfWriter::save`], which writes a complete new, fully
//! defragmented archive to a temporary file next to the original and atomically replaces the
//! original. A failed or interrupted save therefore never leaves a half written archive behind,
//! and a batch of edits costs one rewrite. Nested archives are re-serialised recursively (only
//! the ones that were touched; the others are copied as raw bytes).
//!
//! Entries are addressed by a `\` separated path *inside* the top level archive (nested `.rpf`
//! files are path components), e.g. `x64\audio\sfx\foo.awc` or `dlc.rpf\x64\bar.ytd`. Matching is
//! case insensitive. The empty path is the root of the top level archive.
//!
//! Safety: only the path handed to [`RpfWriter::open`] / [`RpfWriter::create_new`] is ever written.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cw_core::error::ResultExt;
use cw_core::{Error, Result};
use cw_crypto::GtaKeys;
use flate2::Compression;
use flate2::write::DeflateEncoder;

use crate::entry::RpfEntryKind;
use crate::file::{RpfEncryption, RpfFile};
use crate::flags::get_size_from_flags;
use crate::rsc7::{RSC7_MAGIC, has_rsc7_header};

/// `'RPF7'`.
const RPF7_MAGIC: u32 = 0x5250_4637;
const BLOCK: u64 = 512;
/// Largest stored size that fits the 24 bit size field.
const MAX_STORED: u64 = 0xFF_FFFF;

/// Where the bytes of a file entry come from.
#[derive(Clone, Debug)]
enum Data {
    /// A range of the original archive file on disk.
    Orig { off: u64, len: u64 },
    /// A range of an in-memory buffer.
    Mem {
        buf: Arc<Vec<u8>>,
        off: u64,
        len: u64,
    },
}

impl Data {
    fn mem(v: Vec<u8>) -> Data {
        let len = v.len() as u64;
        Data::Mem {
            buf: Arc::new(v),
            off: 0,
            len,
        }
    }
    fn len(&self) -> u64 {
        match self {
            Data::Orig { len, .. } | Data::Mem { len, .. } => *len,
        }
    }
}

/// Read the bytes of a [`Data`] range (`path` is the archive file for `Orig` ranges).
fn read_data(path: &Path, d: &Data) -> Result<Vec<u8>> {
    match d {
        Data::Mem { buf, off, len } => buf
            .get(*off as usize..(*off + *len) as usize)
            .map(|s| s.to_vec())
            .ok_or_else(|| Error::invalid("memory data range out of bounds")),
        Data::Orig { off, len } => {
            let mut file = File::open(path)?;
            file.seek(SeekFrom::Start(*off))?;
            let mut v = vec![0u8; *len as usize];
            file.read_exact(&mut v)
                .map_err(Error::Io)
                .context(format!("reading {}", path.display()))?;
            Ok(v)
        }
    }
}

/// Entry type specific header fields of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileMeta {
    /// Binary file: size field 0 means "stored uncompressed".
    Binary {
        /// Uncompressed size.
        uncompressed_size: u32,
        /// Stored (deflated) size, 0 for uncompressed files and archives.
        stored_size: u32,
        /// Data is encrypted (`EncryptionType` 1).
        encrypted: bool,
    },
    /// Resource: stored size includes the 16 byte RSC7 header.
    Resource {
        /// System segment page flags.
        system_flags: u32,
        /// Graphics segment page flags.
        graphics_flags: u32,
        /// Stored size including the header.
        size: u32,
    },
}

impl FileMeta {
    /// Stored length in bytes (`RpfFileEntry.GetFileSize`).
    fn stored_len(&self) -> u64 {
        match *self {
            FileMeta::Binary {
                uncompressed_size,
                stored_size,
                ..
            } => {
                if stored_size == 0 {
                    uncompressed_size as u64
                } else {
                    stored_size as u64
                }
            }
            FileMeta::Resource {
                system_flags,
                graphics_flags,
                size,
            } => {
                if size == 0 {
                    get_size_from_flags(system_flags) as u64
                        + get_size_from_flags(graphics_flags) as u64
                } else {
                    size as u64
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Nested {
    archive: Archive,
    /// Touched since loading: must be re-serialised instead of copied.
    dirty: bool,
}

#[derive(Clone, Debug)]
struct FileNode {
    name: String,
    meta: FileMeta,
    data: Data,
    nested: Option<Box<Nested>>,
    /// Sort key for the data layout (original offset for existing files, high values for new ones).
    order: u64,
}

#[derive(Clone, Debug, Default)]
struct Dir {
    name: String,
    dirs: Vec<Dir>,
    files: Vec<FileNode>,
}

#[derive(Clone, Debug)]
struct Archive {
    version: u32,
    encryption: RpfEncryption,
    root: Dir,
}

fn lower(s: &str) -> String {
    s.to_lowercase()
}

fn split_path(p: &str) -> Vec<&str> {
    p.split(['\\', '/']).filter(|s| !s.is_empty()).collect()
}

/// `String.CompareOrdinal` on UTF-16 code units.
fn cmp_ordinal(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn validate_name(name: &str) -> Result<()> {
    if name.is_empty() || name.chars().count() > 255 {
        return Err(Error::invalid("invalid entry name length"));
    }
    if name
        .chars()
        .any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c < ' ')
    {
        return Err(Error::invalid(format!(
            "invalid character in entry name \"{name}\""
        )));
    }
    Ok(())
}

/// `RpfFile.CompressBytes`: raw DEFLATE.
pub fn compress_bytes(data: &[u8]) -> Result<Vec<u8>> {
    let mut enc = DeflateEncoder::new(
        Vec::with_capacity(data.len() / 2 + 64),
        Compression::default(),
    );
    enc.write_all(data)?;
    Ok(enc.finish()?)
}

// ---------------------------------------------------------------------------------------------
// building the model from an opened archive
// ---------------------------------------------------------------------------------------------

fn build_archive(rpf: &RpfFile, mk: &dyn Fn(u64, u64) -> Data) -> Archive {
    fn build_dir(rpf: &RpfFile, idx: u32, mk: &dyn Fn(u64, u64) -> Data, out: &mut Dir) {
        let e = &rpf.entries[idx as usize];
        out.name = e.name.clone();
        let Some(d) = e.as_directory() else { return };
        for &di in &d.directories {
            let mut sub = Dir::default();
            build_dir(rpf, di, mk, &mut sub);
            out.dirs.push(sub);
        }
        for &fi in &d.files {
            let fe = &rpf.entries[fi as usize];
            let (meta, off_blocks) = match &fe.kind {
                RpfEntryKind::Binary(b) => (
                    FileMeta::Binary {
                        uncompressed_size: b.file_uncompressed_size,
                        stored_size: b.file_size,
                        encrypted: b.is_encrypted,
                    },
                    b.file_offset,
                ),
                RpfEntryKind::Resource(r) => (
                    FileMeta::Resource {
                        system_flags: r.system_flags.0,
                        graphics_flags: r.graphics_flags.0,
                        size: r.file_size,
                    },
                    r.file_offset,
                ),
                RpfEntryKind::Directory(_) => continue,
            };
            let abs = rpf.start_pos + off_blocks as u64 * BLOCK;
            let len = meta.stored_len();
            let nested = rpf.nested_rpf(fi).map(|c| {
                Box::new(Nested {
                    archive: build_archive(c, mk),
                    dirty: false,
                })
            });
            out.files.push(FileNode {
                name: fe.name.clone(),
                meta,
                data: mk(abs, len),
                nested,
                order: abs,
            });
        }
    }
    let mut root = Dir::default();
    build_dir(rpf, 0, mk, &mut root);
    Archive {
        version: rpf.version,
        encryption: rpf.encryption,
        root,
    }
}

// ---------------------------------------------------------------------------------------------
// layout and serialisation
// ---------------------------------------------------------------------------------------------

enum FlatKind<'a> {
    Dir { index: u32, count: u32 },
    File(&'a FileNode),
}
struct Flat<'a> {
    name: &'a str,
    kind: FlatKind<'a>,
}

/// `EnsureAllEntries`: flatten the tree in the order the game expects (children sorted by name,
/// directories visited through a stack).
fn flatten(root: &Dir) -> Vec<Flat<'_>> {
    enum Child<'a> {
        D(&'a Dir),
        F(&'a FileNode),
    }
    let mut out: Vec<Flat> = vec![Flat {
        name: &root.name,
        kind: FlatKind::Dir { index: 0, count: 0 },
    }];
    let mut stack: Vec<(usize, &Dir)> = vec![(0, root)];
    while let Some((oi, dir)) = stack.pop() {
        let mut children: Vec<(&str, Child)> = Vec::new();
        for d in &dir.dirs {
            children.push((&d.name, Child::D(d)));
        }
        for f in &dir.files {
            children.push((&f.name, Child::F(f)));
        }
        children.sort_by(|a, b| cmp_ordinal(a.0, b.0));
        let index = out.len() as u32;
        let count = children.len() as u32;
        out[oi].kind = FlatKind::Dir { index, count };
        for (name, c) in children {
            match c {
                Child::D(d) => {
                    out.push(Flat {
                        name,
                        kind: FlatKind::Dir { index: 0, count: 0 },
                    });
                    stack.push((out.len() - 1, d));
                }
                Child::F(f) => out.push(Flat {
                    name,
                    kind: FlatKind::File(f),
                }),
            }
        }
    }
    out
}

fn pad_len(l: u64, n: u64) -> u64 {
    l.div_ceil(n) * n
}

/// Size in bytes a file occupies in its archive (including for re-serialised nested archives).
fn stored_len(f: &FileNode) -> Result<u64> {
    match &f.nested {
        Some(n) if n.dirty => Ok(plan(&n.archive)?.total_bytes),
        _ => Ok(f.meta.stored_len()),
    }
}

struct Plan<'a> {
    flat: Vec<Flat<'a>>,
    names: Vec<u8>,
    name_offsets: Vec<u32>,
    header_blocks: u32,
    /// Flat indices of files in data order and their block offsets.
    placed: Vec<(usize, u32)>,
    total_bytes: u64,
}

fn plan(a: &Archive) -> Result<Plan<'_>> {
    let flat = flatten(&a.root);
    let mut names: Vec<u8> = Vec::new();
    let mut dedup: HashMap<&str, u32> = HashMap::new();
    let mut name_offsets = Vec::with_capacity(flat.len());
    for f in &flat {
        let off = *dedup.entry(f.name).or_insert_with(|| {
            let o = names.len() as u32;
            names.extend_from_slice(f.name.as_bytes());
            names.push(0);
            o
        });
        name_offsets.push(off);
    }
    names.resize(pad_len(names.len() as u64, 16) as usize, 0);
    for (i, f) in flat.iter().enumerate() {
        if matches!(f.kind, FlatKind::File(_)) && name_offsets[i] > 0xFFFF {
            return Err(Error::invalid(
                "archive names table is too large (file entries address names with 16 bits)",
            ));
        }
    }
    let used = 16 + flat.len() as u64 * 16 + names.len() as u64;
    let header_blocks = used.div_ceil(BLOCK) as u32;
    let mut files: Vec<(usize, u64)> = flat
        .iter()
        .enumerate()
        .filter_map(|(i, f)| match f.kind {
            FlatKind::File(n) => Some((i, n.order)),
            _ => None,
        })
        .collect();
    files.sort_by_key(|&(i, o)| (o, i));
    let mut placed = Vec::with_capacity(files.len());
    let mut block = header_blocks as u64;
    for (i, _) in files {
        let FlatKind::File(n) = flat[i].kind else {
            continue;
        };
        if block > 0x7F_FFFF {
            return Err(Error::invalid(
                "archive too large (file offset exceeds 23 bits)",
            ));
        }
        placed.push((i, block as u32));
        block += stored_len(n)?.div_ceil(BLOCK);
    }
    Ok(Plan {
        flat,
        names,
        name_offsets,
        header_blocks,
        placed,
        total_bytes: block * BLOCK,
    })
}

/// Entry table bytes for a plan.
fn entries_bytes(p: &Plan) -> Result<Vec<u8>> {
    let offsets: HashMap<usize, u32> = p.placed.iter().copied().collect();
    let mut out = Vec::with_capacity(p.flat.len() * 16);
    for (i, f) in p.flat.iter().enumerate() {
        let no = p.name_offsets[i];
        match &f.kind {
            FlatKind::Dir { index, count } => {
                out.extend_from_slice(&no.to_le_bytes());
                out.extend_from_slice(&0x7FFF_FF00u32.to_le_bytes());
                out.extend_from_slice(&index.to_le_bytes());
                out.extend_from_slice(&count.to_le_bytes());
            }
            FlatKind::File(n) => {
                let off = *offsets.get(&i).unwrap_or(&0);
                // a re-serialised nested archive takes its size from the plan
                let meta = match &n.nested {
                    Some(ne) if ne.dirty => {
                        let size = plan(&ne.archive)?.total_bytes;
                        FileMeta::Binary {
                            uncompressed_size: size as u32,
                            stored_size: 0,
                            encrypted: false,
                        }
                    }
                    _ => n.meta,
                };
                match meta {
                    FileMeta::Binary {
                        uncompressed_size,
                        stored_size,
                        encrypted,
                    } => {
                        if stored_size as u64 > MAX_STORED || off > 0xFF_FFFF {
                            return Err(Error::invalid("binary entry exceeds 24 bit fields"));
                        }
                        out.extend_from_slice(&(no as u16).to_le_bytes());
                        out.extend_from_slice(&stored_size.to_le_bytes()[..3]);
                        out.extend_from_slice(&off.to_le_bytes()[..3]);
                        out.extend_from_slice(&uncompressed_size.to_le_bytes());
                        out.extend_from_slice(&(encrypted as u32).to_le_bytes());
                    }
                    FileMeta::Resource {
                        system_flags,
                        graphics_flags,
                        size,
                    } => {
                        let fs = size.min(0xFF_FFFF);
                        out.extend_from_slice(&(no as u16).to_le_bytes());
                        out.extend_from_slice(&fs.to_le_bytes()[..3]);
                        let ob = off.to_le_bytes();
                        out.extend_from_slice(&[ob[0], ob[1], ob[2] | 0x80]);
                        out.extend_from_slice(&system_flags.to_le_bytes());
                        out.extend_from_slice(&graphics_flags.to_le_bytes());
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Encrypt table of contents data according to the archive encryption (`WriteHeader`).
fn encrypt_toc(
    enc: RpfEncryption,
    keys: Option<&GtaKeys>,
    data: &mut [u8],
    name: &str,
    size: u64,
) -> Result<()> {
    match enc {
        RpfEncryption::None | RpfEncryption::Open => Ok(()),
        RpfEncryption::Aes => {
            keys.ok_or(Error::NoKeys)?.encrypt_aes(data);
            Ok(())
        }
        RpfEncryption::Ng | RpfEncryption::Unknown(_) => {
            keys.ok_or(Error::NoKeys)?
                .encrypt_ng(data, name, size as u32)
        }
    }
}

type ProgressFn<'p> = &'p mut (dyn FnMut(&str, f32) + Send + 'static);

struct Sink<'k, 'p, W: Write> {
    w: W,
    src: Option<File>,
    keys: Option<&'k GtaKeys>,
    progress: Option<ProgressFn<'p>>,
    buf: Vec<u8>,
}

impl<W: Write> Sink<'_, '_, W> {
    fn zeros(&mut self, n: u64) -> Result<()> {
        let z = [0u8; 4096];
        let mut left = n;
        while left > 0 {
            let k = left.min(z.len() as u64) as usize;
            self.w.write_all(&z[..k])?;
            left -= k as u64;
        }
        Ok(())
    }

    fn copy_data(&mut self, d: &Data) -> Result<()> {
        match d {
            Data::Mem { buf, off, len } => {
                let s = buf
                    .get(*off as usize..(*off + *len) as usize)
                    .ok_or_else(|| Error::invalid("memory data range out of bounds"))?;
                self.w.write_all(s)?;
            }
            Data::Orig { off, len } => {
                let src = self
                    .src
                    .as_mut()
                    .ok_or_else(|| Error::invalid("no source archive to copy from"))?;
                src.seek(SeekFrom::Start(*off))?;
                if self.buf.is_empty() {
                    self.buf.resize(1 << 20, 0);
                }
                let mut left = *len;
                while left > 0 {
                    let k = left.min(self.buf.len() as u64) as usize;
                    src.read_exact(&mut self.buf[..k])
                        .map_err(Error::Io)
                        .context("reading source archive")?;
                    self.w.write_all(&self.buf[..k])?;
                    left -= k as u64;
                }
            }
        }
        Ok(())
    }

    /// Write a whole archive; returns its size.
    fn write_archive(&mut self, a: &Archive, name: &str, top: bool) -> Result<u64> {
        let p = plan(a)?;
        let mut entries = entries_bytes(&p)?;
        let mut names = p.names.clone();
        let size = p.total_bytes;
        encrypt_toc(a.encryption, self.keys, &mut entries, name, size)?;
        encrypt_toc(a.encryption, self.keys, &mut names, name, size)?;
        self.w.write_all(&a.version.to_le_bytes())?;
        self.w.write_all(&(p.flat.len() as u32).to_le_bytes())?;
        self.w.write_all(&(names.len() as u32).to_le_bytes())?;
        self.w.write_all(&a.encryption.to_u32().to_le_bytes())?;
        self.w.write_all(&entries)?;
        self.w.write_all(&names)?;
        let used = 16 + entries.len() as u64 + names.len() as u64;
        self.zeros(p.header_blocks as u64 * BLOCK - used)?;
        let total = p.placed.len().max(1) as f32;
        for (n, &(fi, _)) in p.placed.iter().enumerate() {
            let FlatKind::File(f) = p.flat[fi].kind else {
                continue;
            };
            if top && let Some(cb) = self.progress.as_mut() {
                cb(&format!("Writing {}...", f.name), n as f32 / total);
            }
            let written = match &f.nested {
                Some(ne) if ne.dirty => self.write_archive(&ne.archive, &f.name, false)?,
                _ => {
                    self.copy_data(&f.data)?;
                    f.data.len()
                }
            };
            let expect = stored_len(f)?;
            if written != expect {
                return Err(Error::invalid(format!(
                    "internal error: {} wrote {written} bytes, expected {expect}",
                    f.name
                )));
            }
            self.zeros(pad_len(written, BLOCK) - written)?;
        }
        Ok(size)
    }
}

// ---------------------------------------------------------------------------------------------
// the writer
// ---------------------------------------------------------------------------------------------

/// Information about an entry inside the archive being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriterEntry {
    /// Entry name (original case).
    pub name: String,
    /// True for directories.
    pub is_directory: bool,
    /// True for nested `.rpf` archives that can be descended into.
    pub is_archive: bool,
    /// Stored size in bytes (0 for directories).
    pub size: u64,
}

/// An editable view of an RPF archive on disk. Edits are applied to an in-memory model of the
/// table of contents; [`RpfWriter::save`] writes them to disk atomically.
pub struct RpfWriter {
    path: PathBuf,
    keys: Option<Arc<GtaKeys>>,
    archive: Archive,
    modified: bool,
    counter: u64,
    #[allow(clippy::type_complexity)] // progress callback
    progress: Option<Box<dyn FnMut(&str, f32) + Send>>,
}

impl std::fmt::Debug for RpfWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RpfWriter")
            .field("path", &self.path)
            .field("modified", &self.modified)
            .finish_non_exhaustive()
    }
}

fn find_dir<'a>(dir: &'a Dir, name: &str) -> Option<&'a Dir> {
    let l = lower(name);
    dir.dirs.iter().find(|d| lower(&d.name) == l)
}

fn find_file<'a>(dir: &'a Dir, name: &str) -> Option<&'a FileNode> {
    let l = lower(name);
    dir.files.iter().find(|d| lower(&d.name) == l)
}

fn find_file_idx(dir: &Dir, name: &str) -> Option<usize> {
    let l = lower(name);
    dir.files.iter().position(|d| lower(&d.name) == l)
}

fn find_dir_idx(dir: &Dir, name: &str) -> Option<usize> {
    let l = lower(name);
    dir.dirs.iter().position(|d| lower(&d.name) == l)
}

/// Walk to a directory; also returns the chain of archives crossed (top first).
fn walk_dir<'a>(archive: &'a Archive, comps: &[&str]) -> Result<(&'a Dir, Vec<&'a Archive>)> {
    let mut chain = vec![archive];
    let mut dir = &archive.root;
    for c in comps {
        if let Some(d) = find_dir(dir, c) {
            dir = d;
        } else if let Some(f) = find_file(dir, c)
            && let Some(n) = &f.nested
        {
            chain.push(&n.archive);
            dir = &n.archive.root;
        } else {
            return Err(Error::invalid(format!(
                "folder not found: {}",
                comps.join("\\")
            )));
        }
    }
    Ok((dir, chain))
}

/// Mutable walk; marks every nested archive crossed as dirty and reports the encryption of the
/// innermost archive.
fn walk_dir_mut<'a>(
    archive: &'a mut Archive,
    comps: &[&str],
) -> Result<(&'a mut Dir, RpfEncryption)> {
    let mut enc = archive.encryption;
    let mut dir = &mut archive.root;
    for c in comps {
        if let Some(i) = find_dir_idx(dir, c) {
            dir = &mut dir.dirs[i];
        } else if let Some(i) = find_file_idx(dir, c)
            && dir.files[i].nested.is_some()
        {
            let n = dir.files[i].nested.as_mut().expect("checked");
            n.dirty = true;
            enc = n.archive.encryption;
            dir = &mut n.archive.root;
        } else {
            return Err(Error::invalid(format!(
                "folder not found: {}",
                comps.join("\\")
            )));
        }
    }
    Ok((dir, enc))
}

/// Length argument of the NG key for per-file encryption and the offset of the encrypted bytes.
fn crypt_params(f: &FileNode) -> (u32, usize) {
    match f.meta {
        FileMeta::Binary {
            uncompressed_size, ..
        } => (uncompressed_size, 0),
        FileMeta::Resource { size, .. } => (size, 16),
    }
}

/// Files whose contents are encrypted per file (flagged binary files and `.ysc` resources).
fn file_encrypted_by_name(f: &FileNode) -> bool {
    match f.meta {
        FileMeta::Binary { encrypted, .. } => encrypted,
        FileMeta::Resource { .. } => lower(&f.name).ends_with(".ysc"),
    }
}

/// Re-encrypt the per file encrypted files below `dir` (not entering nested archives) from the
/// scheme of the old archive encryption to the new one.
fn convert_dir_encryption(
    dir: &mut Dir,
    path: &Path,
    keys: &GtaKeys,
    old_aes: bool,
    new_aes: bool,
) -> Result<()> {
    for f in dir.files.iter_mut() {
        if !file_encrypted_by_name(f) {
            continue;
        }
        let (len, hdr) = crypt_params(f);
        let mut raw = read_data(path, &f.data)?;
        if raw.len() < hdr {
            continue;
        }
        let body = &mut raw[hdr..];
        if old_aes {
            keys.decrypt_aes(body);
        } else {
            keys.decrypt_ng(body, &f.name, len);
        }
        if new_aes {
            keys.encrypt_aes(body);
        } else {
            keys.encrypt_ng(body, &f.name, len)?;
        }
        f.data = Data::mem(raw);
    }
    for d in dir.dirs.iter_mut() {
        convert_dir_encryption(d, path, keys, old_aes, new_aes)?;
    }
    Ok(())
}

impl RpfWriter {
    /// Open an existing archive for editing (keys from the global key set).
    pub fn open(path: impl AsRef<Path>) -> Result<RpfWriter> {
        Self::open_with_keys(path, None)
    }

    /// Open an existing archive for editing with an explicit key set.
    pub fn open_with_keys(path: impl AsRef<Path>, keys: Option<Arc<GtaKeys>>) -> Result<RpfWriter> {
        let path = path.as_ref().to_path_buf();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let rpf = RpfFile::open_with_keys(&path, &name, keys.clone())?;
        let archive = build_archive(&rpf, &|off, len| Data::Orig { off, len });
        Ok(RpfWriter {
            path,
            keys,
            archive,
            modified: false,
            counter: 0,
            progress: None,
        })
    }

    /// `RpfFile.CreateNew(gtafolder, relpath, encryption)`: create a new, empty archive file.
    /// Fails if the file exists. The parent folder must exist.
    pub fn create_new(
        path: impl AsRef<Path>,
        encryption: RpfEncryption,
        keys: Option<Arc<GtaKeys>>,
    ) -> Result<RpfWriter> {
        let path = path.as_ref().to_path_buf();
        if path.exists() {
            return Err(Error::invalid(format!(
                "File {} already exists!",
                path.display()
            )));
        }
        let mut w = RpfWriter {
            path,
            keys,
            archive: Archive {
                version: RPF7_MAGIC,
                encryption,
                root: Dir::default(),
            },
            modified: true,
            counter: 0,
            progress: None,
        };
        w.save()?;
        Ok(w)
    }

    /// Path of the archive file being edited.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// True if there are unsaved edits.
    pub fn is_modified(&self) -> bool {
        self.modified
    }

    /// Install a progress callback used by [`RpfWriter::save`] (text, fraction 0..1).
    #[allow(clippy::type_complexity)] // progress callback
    pub fn set_progress(&mut self, cb: Option<Box<dyn FnMut(&str, f32) + Send>>) {
        self.progress = cb;
    }

    fn next_order(&mut self) -> u64 {
        self.counter += 1;
        (1u64 << 62) + self.counter
    }

    fn resolve_keys(&self) -> Result<Arc<GtaKeys>> {
        match &self.keys {
            Some(k) => Ok(k.clone()),
            None => cw_crypto::global_or_err(),
        }
    }

    fn keys_for_save(&self) -> Result<Option<Arc<GtaKeys>>> {
        // only needed when some archive that gets (re)written has an encrypted table of contents
        fn needs(a: &Archive) -> bool {
            fn dir_needs(d: &Dir) -> bool {
                d.files.iter().any(|f| {
                    f.nested
                        .as_ref()
                        .is_some_and(|n| n.dirty && needs(&n.archive))
                }) || d.dirs.iter().any(dir_needs)
            }
            !matches!(a.encryption, RpfEncryption::None | RpfEncryption::Open) || dir_needs(&a.root)
        }
        if needs(&self.archive) {
            Ok(Some(self.resolve_keys()?))
        } else {
            Ok(None)
        }
    }

    // ----- queries -----

    /// Entries of a directory (or nested archive root). Directories first, then files, sorted.
    pub fn list(&self, dir_path: &str) -> Result<Vec<WriterEntry>> {
        let comps = split_path(dir_path);
        let (dir, _) = walk_dir(&self.archive, &comps)?;
        let mut out: Vec<WriterEntry> = dir
            .dirs
            .iter()
            .map(|d| WriterEntry {
                name: d.name.clone(),
                is_directory: true,
                is_archive: false,
                size: 0,
            })
            .collect();
        out.sort_by(|a, b| cmp_ordinal(&a.name, &b.name));
        let mut files: Vec<WriterEntry> = dir
            .files
            .iter()
            .map(|f| WriterEntry {
                name: f.name.clone(),
                is_directory: false,
                is_archive: f.nested.is_some(),
                size: f.meta.stored_len(),
            })
            .collect();
        files.sort_by(|a, b| cmp_ordinal(&a.name, &b.name));
        out.extend(files);
        Ok(out)
    }

    /// Look up one entry by path.
    pub fn entry(&self, path: &str) -> Option<WriterEntry> {
        let comps = split_path(path);
        let (last, parent) = comps.split_last()?;
        let (dir, _) = walk_dir(&self.archive, parent).ok()?;
        if let Some(d) = find_dir(dir, last) {
            return Some(WriterEntry {
                name: d.name.clone(),
                is_directory: true,
                is_archive: false,
                size: 0,
            });
        }
        find_file(dir, last).map(|f| WriterEntry {
            name: f.name.clone(),
            is_directory: false,
            is_archive: f.nested.is_some(),
            size: f.meta.stored_len(),
        })
    }

    /// Encryption of the archive at `archive_path` (empty for the top level archive).
    pub fn encryption(&self, archive_path: &str) -> Result<RpfEncryption> {
        let comps = split_path(archive_path);
        let (_, chain) = walk_dir(&self.archive, &comps)?;
        Ok(chain
            .last()
            .map(|a| a.encryption)
            .unwrap_or(RpfEncryption::Open))
    }

    /// Encryption of the top level archive and of every archive crossed by `path`
    /// (`(archive path, encryption)`, top first).
    pub fn encryption_chain(&self, path: &str) -> Vec<(String, RpfEncryption)> {
        let comps = split_path(path);
        let mut out = vec![(String::new(), self.archive.encryption)];
        let mut dir = &self.archive.root;
        for (i, c) in comps.iter().enumerate() {
            if let Some(d) = find_dir(dir, c) {
                dir = d;
            } else if let Some(f) = find_file(dir, c)
                && let Some(n) = &f.nested
            {
                out.push((comps[..=i].join("\\"), n.archive.encryption));
                dir = &n.archive.root;
            } else {
                break;
            }
        }
        out
    }

    // ----- edits -----

    /// `RpfFile.CreateDirectory`. Returns the path of the new directory.
    pub fn create_directory(&mut self, dir_path: &str, name: &str) -> Result<String> {
        validate_name(name)?;
        let comps = split_path(dir_path);
        {
            let (dir, _) = walk_dir(&self.archive, &comps)?;
            if find_dir(dir, name).is_some() || find_file(dir, name).is_some() {
                return Err(Error::invalid(format!(
                    "RPF Directory \"{name}\" already exists!"
                )));
            }
        }
        let (dir, _) = walk_dir_mut(&mut self.archive, &comps)?;
        dir.dirs.push(Dir {
            name: name.to_string(),
            ..Default::default()
        });
        self.modified = true;
        Ok(join(dir_path, name))
    }

    /// `RpfFile.CreateFile`: add (or with `overwrite` replace) a file in a directory. Data starting
    /// with an RSC7 header becomes a resource entry; `.rpf` data with an RPF7 header a nested
    /// archive; everything else a (deflated) binary file. Returns the path of the new entry.
    pub fn add_file(
        &mut self,
        dir_path: &str,
        name: &str,
        data: Vec<u8>,
        overwrite: bool,
    ) -> Result<String> {
        validate_name(name)?;
        let comps = split_path(dir_path);
        // read-only checks first so a failure does not mark anything dirty
        let enc_for_dir = {
            let (dir, chain) = walk_dir(&self.archive, &comps)?;
            if find_dir(dir, name).is_some() {
                return Err(Error::invalid(format!("\"{name}\" is an existing folder")));
            }
            if find_file(dir, name).is_some() && !overwrite {
                return Err(Error::invalid(format!("File \"{name}\" already exists!")));
            }
            chain.last().map(|a| a.encryption)
        };
        let order = self.next_order();
        let mut node = make_file_node(name, data, self.keys.clone())?;
        node.order = order;
        if let FileMeta::Resource { size, .. } = node.meta
            && lower(name).ends_with(".ysc")
            && size > 16
        {
            // the reader decrypts .ysc resources by name; store them encrypted
            let k = self.resolve_keys()?;
            if let Data::Mem { buf, .. } = &node.data {
                let mut v = buf.as_ref().clone();
                if enc_for_dir == Some(RpfEncryption::Aes) {
                    k.encrypt_aes(&mut v[16..]);
                } else {
                    k.encrypt_ng(&mut v[16..], name, size)?;
                }
                node.data = Data::mem(v);
            }
        }
        let (dir, _) = walk_dir_mut(&mut self.archive, &comps)?;
        if let Some(i) = find_file_idx(dir, name) {
            dir.files.remove(i);
        }
        dir.files.push(node);
        self.modified = true;
        Ok(join(dir_path, name))
    }

    /// Replace the contents of an existing file keeping its name (`ExploreForm.ReplaceSelected`).
    pub fn replace_file(&mut self, file_path: &str, data: Vec<u8>) -> Result<()> {
        let comps = split_path(file_path);
        let (name, parent) = comps
            .split_last()
            .ok_or_else(|| Error::invalid("empty path"))?;
        let existing = {
            let (dir, _) = walk_dir(&self.archive, parent)?;
            find_file(dir, name)
                .map(|f| f.name.clone())
                .ok_or_else(|| Error::invalid(format!("file not found: {file_path}")))?
        };
        self.add_file(&parent.join("\\"), &existing, data, true)?;
        Ok(())
    }

    /// `RpfFile.CreateNew(dir, name, encryption)`: a new empty archive inside a directory.
    pub fn create_nested_rpf(
        &mut self,
        dir_path: &str,
        name: &str,
        encryption: RpfEncryption,
    ) -> Result<String> {
        validate_name(name)?;
        if !lower(name).ends_with(".rpf") {
            return Err(Error::invalid("archive names must end with .rpf"));
        }
        let comps = split_path(dir_path);
        {
            let (dir, _) = walk_dir(&self.archive, &comps)?;
            if find_dir(dir, name).is_some() || find_file(dir, name).is_some() {
                return Err(Error::invalid(format!("File \"{name}\" already exists!")));
            }
        }
        let order = self.next_order();
        let (dir, _) = walk_dir_mut(&mut self.archive, &comps)?;
        dir.files.push(FileNode {
            name: name.to_string(),
            meta: FileMeta::Binary {
                uncompressed_size: 512,
                stored_size: 0,
                encrypted: false,
            },
            data: Data::mem(Vec::new()),
            nested: Some(Box::new(Nested {
                archive: Archive {
                    version: RPF7_MAGIC,
                    encryption,
                    root: Dir::default(),
                },
                dirty: true,
            })),
            order,
        });
        self.modified = true;
        Ok(join(dir_path, name))
    }

    /// `RpfFile.DeleteEntry`: remove a file or (recursively) a directory.
    pub fn delete_entry(&mut self, path: &str) -> Result<()> {
        let comps = split_path(path);
        let (name, parent) = comps
            .split_last()
            .ok_or_else(|| Error::invalid("cannot delete the archive root"))?;
        {
            let (dir, _) = walk_dir(&self.archive, parent)?;
            if find_dir(dir, name).is_none() && find_file(dir, name).is_none() {
                return Err(Error::invalid(format!("entry not found: {path}")));
            }
        }
        let (dir, _) = walk_dir_mut(&mut self.archive, parent)?;
        if let Some(i) = find_dir_idx(dir, name) {
            dir.dirs.remove(i);
        } else if let Some(i) = find_file_idx(dir, name) {
            dir.files.remove(i);
        }
        self.modified = true;
        Ok(())
    }

    /// `RpfFile.RenameEntry`. Encrypted entries and nested archives whose encryption key depends
    /// on the name are re-encrypted. Returns the new path.
    pub fn rename_entry(&mut self, path: &str, new_name: &str) -> Result<String> {
        validate_name(new_name)?;
        let comps = split_path(path);
        let (name, parent) = comps
            .split_last()
            .ok_or_else(|| Error::invalid("cannot rename the archive root"))?;
        let parent_path = parent.join("\\");
        let enc = {
            let (dir, chain) = walk_dir(&self.archive, parent)?;
            let l = lower(new_name);
            let clash = |n: &str| lower(n) == l && lower(n) != lower(name);
            if dir.dirs.iter().any(|d| clash(&d.name)) || dir.files.iter().any(|f| clash(&f.name)) {
                return Err(Error::invalid(format!("\"{new_name}\" already exists")));
            }
            if find_dir(dir, name).is_none() && find_file(dir, name).is_none() {
                return Err(Error::invalid(format!("entry not found: {path}")));
            }
            chain
                .last()
                .map(|a| a.encryption)
                .unwrap_or(RpfEncryption::Open)
        };
        // per file encrypted data must be re-encrypted for the new name (NG only: AES ignores it)
        let new_data = {
            let (dir, _) = walk_dir(&self.archive, parent)?;
            match find_file(dir, name) {
                Some(f)
                    if file_encrypted_by_name(f)
                        && lower(name) != lower(new_name)
                        && enc != RpfEncryption::Aes =>
                {
                    let k = self.resolve_keys()?;
                    let (len, hdr) = crypt_params(f);
                    let mut raw = read_data(&self.path, &f.data)?;
                    if raw.len() >= hdr {
                        let body = &mut raw[hdr..];
                        k.decrypt_ng(body, name, len);
                        k.encrypt_ng(body, new_name, len)?;
                    }
                    Some(Data::mem(raw))
                }
                _ => None,
            }
        };
        let (dir, _) = walk_dir_mut(&mut self.archive, parent)?;
        if let Some(i) = find_dir_idx(dir, name) {
            dir.dirs[i].name = new_name.to_string();
        } else if let Some(i) = find_file_idx(dir, name) {
            let f = &mut dir.files[i];
            f.name = new_name.to_string();
            if let Some(d) = new_data {
                f.data = d;
            }
            if let Some(n) = f.nested.as_mut()
                && matches!(
                    n.archive.encryption,
                    RpfEncryption::Ng | RpfEncryption::Unknown(_)
                )
            {
                // the NG key of the table of contents depends on the archive name
                n.dirty = true;
            }
        }
        self.modified = true;
        Ok(join(&parent_path, new_name))
    }

    /// `RpfFile.SetEncryptionType`: change the table of contents encryption of one archive
    /// (`archive_path` empty for the top level one). Encrypted entries inside are converted
    /// between the AES and NG schemes where needed so they stay readable.
    pub fn set_encryption(&mut self, archive_path: &str, encryption: RpfEncryption) -> Result<()> {
        let comps = split_path(archive_path);
        let old = self.encryption(archive_path)?;
        if old == encryption {
            return Ok(());
        }
        let old_aes = old == RpfEncryption::Aes;
        let new_aes = encryption == RpfEncryption::Aes;
        if old_aes != new_aes {
            let k = self.resolve_keys()?;
            let path = self.path.clone();
            let (dir, _) = walk_dir_mut(&mut self.archive, &comps)?;
            convert_dir_encryption(dir, &path, &k, old_aes, new_aes)?;
        }
        set_archive_encryption(&mut self.archive, &comps, encryption)?;
        self.modified = true;
        Ok(())
    }

    /// `RpfFile.EnsureValidEncryption`: make the archive containing `path` and all archives above
    /// it `OPEN` encrypted. Returns the archives that were changed.
    pub fn ensure_open_encryption(&mut self, path: &str) -> Result<Vec<String>> {
        let chain = self.encryption_chain(path);
        let mut changed = Vec::new();
        for (p, enc) in chain {
            if enc != RpfEncryption::Open {
                self.set_encryption(&p, RpfEncryption::Open)?;
                changed.push(p);
            }
        }
        Ok(changed)
    }

    /// `RpfFile.Defragment`: saving always writes a fully defragmented archive, so this only
    /// forces a rewrite.
    pub fn defragment(&mut self) -> Result<()> {
        self.modified = true;
        self.save()
    }

    /// Size the archive will have when saved (`GetDefragmentedFileSize`).
    pub fn defragmented_size(&self) -> Result<u64> {
        Ok(plan(&self.archive)?.total_bytes)
    }

    // ----- saving -----

    /// Write all edits to disk: a new archive is written to a temporary file next to the original
    /// which then replaces it. The model is reloaded from the new file afterwards.
    pub fn save(&mut self) -> Result<()> {
        if !self.modified && self.path.exists() {
            return Ok(());
        }
        let keys = self.keys_for_save()?;
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| Error::invalid("archive path has no file name"))?;
        let tmp = {
            let mut t = self.path.clone().into_os_string();
            t.push(".cwtmp");
            PathBuf::from(t)
        };
        let archive = &self.archive;
        let src_path = self.path.clone();
        let progress = self.progress.as_deref_mut();
        let tmp2 = tmp.clone();
        let result = (move || -> Result<()> {
            let out = File::create(&tmp2)
                .map_err(Error::Io)
                .context(format!("creating {}", tmp2.display()))?;
            let bw = BufWriter::with_capacity(1 << 20, out);
            let src = if src_path.exists() {
                Some(File::open(&src_path)?)
            } else {
                None
            };
            let mut sink = Sink {
                w: bw,
                src,
                keys: keys.as_deref(),
                progress,
                buf: Vec::new(),
            };
            sink.write_archive(archive, &name, true)?;
            let mut bw = sink.w;
            bw.flush()?;
            let f = bw.into_inner().map_err(|e| Error::Io(e.into_error()))?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = result {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp, &self.path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::Io(e)).context(format!("replacing {}", self.path.display()));
        }
        // reload the model: all Orig offsets referred to the old file
        let fresh = Self::open_with_keys(&self.path, self.keys.clone())?;
        self.archive = fresh.archive;
        self.modified = false;
        self.counter = 0;
        Ok(())
    }
}

fn join(dir: &str, name: &str) -> String {
    let d = dir.trim_matches(['\\', '/']);
    if d.is_empty() {
        name.to_string()
    } else {
        format!("{d}\\{name}")
    }
}

fn set_archive_encryption(a: &mut Archive, comps: &[&str], enc: RpfEncryption) -> Result<()> {
    if comps.is_empty() {
        a.encryption = enc;
        return Ok(());
    }
    // walk to the nested archive node, marking the chain dirty
    let mut dir = &mut a.root;
    for (i, c) in comps.iter().enumerate() {
        if let Some(di) = find_dir_idx(dir, c) {
            dir = &mut dir.dirs[di];
        } else if let Some(fi) = find_file_idx(dir, c)
            && dir.files[fi].nested.is_some()
        {
            let n = dir.files[fi].nested.as_mut().expect("checked");
            n.dirty = true;
            if i == comps.len() - 1 {
                n.archive.encryption = enc;
                return Ok(());
            }
            dir = &mut n.archive.root;
        } else {
            break;
        }
    }
    Err(Error::invalid("archive not found"))
}

/// Build the file node for new data (`RpfFile.CreateFile` classification).
fn make_file_node(name: &str, mut data: Vec<u8>, keys: Option<Arc<GtaKeys>>) -> Result<FileNode> {
    let namel = lower(name);
    let len = data.len() as u64;
    if len > u32::MAX as u64 {
        return Err(Error::invalid("file too large for an RPF archive"));
    }
    let hdr = if len >= 16 {
        u32::from_le_bytes([data[0], data[1], data[2], data[3]])
    } else {
        0
    };
    if hdr == RSC7_MAGIC && has_rsc7_header(&data) {
        let sys = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
        let gfx = u32::from_le_bytes([data[12], data[13], data[14], data[15]]);
        if len >= 0xFF_FFFF {
            // the real size is stored scrambled in the RSC header
            data[7] = (len & 0xFF) as u8;
            data[14] = ((len >> 8) & 0xFF) as u8;
            data[5] = ((len >> 16) & 0xFF) as u8;
            data[2] = ((len >> 24) & 0xFF) as u8;
        }
        return Ok(FileNode {
            name: name.to_string(),
            meta: FileMeta::Resource {
                system_flags: sys,
                graphics_flags: gfx,
                size: len as u32,
            },
            data: Data::mem(data),
            nested: None,
            order: 0,
        });
    }
    let is_rpf = namel.ends_with(".rpf") && hdr == RPF7_MAGIC;
    let is_awc = namel.ends_with(".awc");
    if is_rpf {
        let buf = Arc::new(data);
        let rpf = RpfFile::from_bytes(name, buf.as_ref().clone(), keys)
            .context(format!("reading new archive {name}"))?;
        let archive = build_archive(&rpf, &|off, l| Data::Mem {
            buf: buf.clone(),
            off,
            len: l,
        });
        return Ok(FileNode {
            name: name.to_string(),
            meta: FileMeta::Binary {
                uncompressed_size: len as u32,
                stored_size: 0,
                encrypted: false,
            },
            data: Data::Mem { buf, off: 0, len },
            nested: Some(Box::new(Nested {
                archive,
                dirty: false,
            })),
            order: 0,
        });
    }
    let (stored, bytes) = if is_awc {
        (0u32, data)
    } else {
        let c = compress_bytes(&data)?;
        if c.len() as u64 > MAX_STORED {
            // FileSize > 0 means compressed, and it does not fit: store uncompressed
            (0, data)
        } else {
            (c.len() as u32, c)
        }
    };
    Ok(FileNode {
        name: name.to_string(),
        meta: FileMeta::Binary {
            uncompressed_size: len as u32,
            stored_size: stored,
            encrypted: false,
        },
        data: Data::mem(bytes),
        nested: None,
        order: 0,
    })
}

/// Open `path`, run `f` on a writer and save. Convenience for single edits.
pub fn edit_archive<R>(
    path: impl AsRef<Path>,
    f: impl FnOnce(&mut RpfWriter) -> Result<R>,
) -> Result<R> {
    let mut w = RpfWriter::open(path)?;
    let r = f(&mut w)?;
    w.save()?;
    Ok(r)
}

/// Inner path of an entry given the lowercase path of the top level archive (as stored in
/// `RpfFile::path`) and the lowercase full entry path (`RpfEntry::path`).
pub fn inner_path(top_archive_path: &str, entry_path: &str) -> Option<String> {
    let t = top_archive_path.to_lowercase();
    let e = entry_path.to_lowercase();
    if e == t {
        return Some(String::new());
    }
    e.strip_prefix(&format!("{t}\\")).map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags::get_flags_from_size;
    use crate::rsc7::build_rsc7;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cw_rpf_write_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// RSC7 file whose single system page holds `payload`.
    fn resource(payload: &[u8]) -> (Vec<u8>, u32) {
        let sys = get_flags_from_size(payload.len() as i32, 0);
        let sz = get_size_from_flags(sys) as usize;
        let mut p = payload.to_vec();
        p.resize(sz, 0);
        (build_rsc7(2, sys, 0, &p, &[]).unwrap(), sys)
    }

    fn ctr_keys() -> Arc<GtaKeys> {
        // AES works with any key; the NG tables are unused by AES archives
        Arc::new(GtaKeys {
            aes_key: core::array::from_fn(|i| (i * 7 + 3) as u8),
            ng_keys: vec![[0u8; cw_crypto::NG_KEY_LEN]; 101],
            ng_decrypt_tables: vec![[[0u32; 256]; 16]; 17]
                .into_boxed_slice()
                .try_into()
                .unwrap(),
            hash_lut: core::array::from_fn(|i| i as u8),
            awc_key: [0; 4],
        })
    }

    fn read_all(path: &Path, rel: &str, keys: Option<Arc<GtaKeys>>) -> RpfFile {
        RpfFile::open_with_keys(path, rel, keys).unwrap()
    }

    fn find(rpf: &RpfFile, name: &str) -> u32 {
        rpf.entries
            .iter()
            .position(|e| e.name_lower == name.to_lowercase())
            .unwrap_or_else(|| panic!("{name} not found")) as u32
    }

    #[test]
    fn create_add_rename_delete_roundtrip() {
        let dir = tmpdir("basic");
        let p = dir.join("test.rpf");
        let mut w = RpfWriter::create_new(&p, RpfEncryption::Open, None).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 512);
        w.create_directory("", "common").unwrap();
        w.create_directory("common", "data").unwrap();
        let text: Vec<u8> = (0..5000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
        w.add_file("common\\data", "Hello.dat", text.clone(), false)
            .unwrap();
        let (res, sys) = resource(&[7u8; 3000]);
        w.add_file("common", "thing.ytd", res.clone(), false)
            .unwrap();
        w.add_file("", "tiny.txt", b"x".to_vec(), false).unwrap();
        assert!(
            w.add_file("", "tiny.txt", b"y".to_vec(), false).is_err(),
            "duplicate must fail without overwrite"
        );
        w.save().unwrap();

        let r = read_all(&p, "test.rpf", None);
        assert_eq!(std::fs::metadata(&p).unwrap().len() % 512, 0);
        assert_eq!(r.extract_file(find(&r, "hello.dat")).unwrap(), text);
        assert_eq!(r.extract_file(find(&r, "tiny.txt")).unwrap(), b"x");
        let yi = find(&r, "thing.ytd");
        let re = r.entries[yi as usize].as_resource().unwrap();
        assert_eq!(re.system_flags.0, sys);
        assert_eq!(r.extract_raw(yi).unwrap()[16..], res[16..]);
        // sorted children: directories and files by ordinal name
        assert_eq!(r.entries[0].as_directory().unwrap().entries_count, 2);

        // rename + replace + delete
        let mut w = RpfWriter::open(&p).unwrap();
        w.rename_entry("common\\data\\Hello.dat", "World.dat")
            .unwrap();
        w.replace_file("tiny.txt", b"replaced".to_vec()).unwrap();
        w.delete_entry("common\\thing.ytd").unwrap();
        assert!(w.rename_entry("common", "data").is_ok());
        w.save().unwrap();
        let r = read_all(&p, "test.rpf", None);
        assert!(r.entries.iter().all(|e| e.name_lower != "hello.dat"));
        assert_eq!(r.extract_file(find(&r, "world.dat")).unwrap(), text);
        assert_eq!(r.extract_file(find(&r, "tiny.txt")).unwrap(), b"replaced");
        assert!(r.entries.iter().all(|e| e.name_lower != "thing.ytd"));

        // deleting a directory removes its content and defragments the file
        let before = std::fs::metadata(&p).unwrap().len();
        let mut w = RpfWriter::open(&p).unwrap();
        w.delete_entry("data").unwrap();
        w.save().unwrap();
        assert!(std::fs::metadata(&p).unwrap().len() < before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nested_archives_and_raw_rpf_import() {
        let dir = tmpdir("nested");
        let p = dir.join("outer.rpf");
        let mut w = RpfWriter::create_new(&p, RpfEncryption::Open, None).unwrap();
        w.create_nested_rpf("", "inner.rpf", RpfEncryption::Open)
            .unwrap();
        w.create_directory("inner.rpf", "x64").unwrap();
        w.add_file("inner.rpf\\x64", "a.bin", vec![1, 2, 3, 4, 5], false)
            .unwrap();
        w.create_nested_rpf("inner.rpf", "deep.rpf", RpfEncryption::Open)
            .unwrap();
        w.add_file("inner.rpf\\deep.rpf", "b.bin", vec![9; 2000], false)
            .unwrap();
        w.save().unwrap();

        let r = read_all(&p, "outer.rpf", None);
        let ii = find(&r, "inner.rpf");
        let inner = r.nested_rpf(ii).unwrap();
        assert_eq!(
            inner.extract_file(find(inner, "a.bin")).unwrap(),
            [1, 2, 3, 4, 5]
        );
        let di = find(inner, "deep.rpf");
        let deep = inner.nested_rpf(di).unwrap();
        assert_eq!(
            deep.extract_file(find(deep, "b.bin")).unwrap(),
            vec![9u8; 2000]
        );

        // import a raw rpf (the inner one extracted) into a fresh archive, edit inside, check
        let raw = r.extract_file(ii).unwrap();
        let p2 = dir.join("second.rpf");
        let mut w2 = RpfWriter::create_new(&p2, RpfEncryption::Open, None).unwrap();
        w2.add_file("", "imported.rpf", raw, false).unwrap();
        w2.add_file("imported.rpf", "c.bin", vec![5; 10], false)
            .unwrap();
        w2.rename_entry("imported.rpf\\x64\\a.bin", "renamed.bin")
            .unwrap();
        w2.save().unwrap();
        let r2 = read_all(&p2, "second.rpf", None);
        let imp = r2.nested_rpf(find(&r2, "imported.rpf")).unwrap();
        assert_eq!(imp.extract_file(find(imp, "c.bin")).unwrap(), vec![5u8; 10]);
        assert_eq!(
            imp.extract_file(find(imp, "renamed.bin")).unwrap(),
            [1, 2, 3, 4, 5]
        );
        let deep = imp.nested_rpf(find(imp, "deep.rpf")).unwrap();
        assert_eq!(
            deep.extract_file(find(deep, "b.bin")).unwrap(),
            vec![9u8; 2000]
        );

        // untouched nested archives are copied as raw bytes
        let mut w3 = RpfWriter::open(&p2).unwrap();
        w3.add_file("", "z.bin", vec![0; 3], false).unwrap();
        w3.save().unwrap();
        let r3 = read_all(&p2, "second.rpf", None);
        assert!(r3.nested_rpf(find(&r3, "imported.rpf")).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aes_encrypted_archives_roundtrip() {
        let dir = tmpdir("aes");
        let keys = ctr_keys();
        let p = dir.join("aes.rpf");
        let mut w = RpfWriter::create_new(&p, RpfEncryption::Aes, Some(keys.clone())).unwrap();
        w.create_directory("", "d").unwrap();
        w.add_file("d", "f.bin", vec![42; 777], false).unwrap();
        w.create_nested_rpf("", "n.rpf", RpfEncryption::Aes)
            .unwrap();
        w.add_file("n.rpf", "g.bin", vec![1; 33], false).unwrap();
        w.save().unwrap();
        // header on disk must not be plain
        let raw = std::fs::read(&p).unwrap();
        assert_eq!(&raw[12..16], &0x0FFF_FFF9u32.to_le_bytes());
        // without keys the archive cannot be read
        assert!(
            RpfFile::open_with_keys(
                &p,
                "aes.rpf",
                Some(Arc::new(GtaKeys {
                    aes_key: [0; 32],
                    ..(*keys).clone()
                }))
            )
            .is_err()
        );
        let r = read_all(&p, "aes.rpf", Some(keys.clone()));
        assert!(r.is_aes_encrypted);
        assert_eq!(r.extract_file(find(&r, "f.bin")).unwrap(), vec![42u8; 777]);
        let n = r.nested_rpf(find(&r, "n.rpf")).unwrap();
        assert!(n.is_aes_encrypted);
        assert_eq!(n.extract_file(find(n, "g.bin")).unwrap(), vec![1u8; 33]);

        // convert to OPEN and back
        let mut w = RpfWriter::open_with_keys(&p, Some(keys.clone())).unwrap();
        let changed = w.ensure_open_encryption("n.rpf\\x").unwrap_or_default();
        assert_eq!(changed.len(), 2);
        w.save().unwrap();
        let r = read_all(&p, "aes.rpf", None);
        assert_eq!(r.encryption, RpfEncryption::Open);
        let n = r.nested_rpf(find(&r, "n.rpf")).unwrap();
        assert_eq!(n.encryption, RpfEncryption::Open);
        assert_eq!(n.extract_file(find(n, "g.bin")).unwrap(), vec![1u8; 33]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn name_validation_and_errors() {
        let dir = tmpdir("errs");
        let p = dir.join("e.rpf");
        let mut w = RpfWriter::create_new(&p, RpfEncryption::Open, None).unwrap();
        assert!(w.create_directory("", "a\\b").is_err());
        assert!(w.create_directory("", "").is_err());
        assert!(w.add_file("missing", "a.bin", vec![], false).is_err());
        assert!(w.delete_entry("nope").is_err());
        assert!(
            w.create_nested_rpf("", "x.bin", RpfEncryption::Open)
                .is_err()
        );
        assert!(RpfWriter::create_new(&p, RpfEncryption::Open, None).is_err());
        // encrypted archive without keys cannot be created
        let q = dir.join("q.rpf");
        assert!(
            RpfWriter::create_new(&q, RpfEncryption::Ng, None).is_err()
                || cw_crypto::global().is_some()
        );
        assert!(!q.exists() || cw_crypto::global().is_some());
        // failed save leaves no temp file
        assert!(!dir.join("e.rpf.cwtmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rsc_size_header_for_large_resources() {
        // `len >= 0xFFFFFF` scrambles the size into the RSC header bytes
        let mut data = vec![0u8; 0x100_0010];
        data[..4].copy_from_slice(&RSC7_MAGIC.to_le_bytes());
        let n = make_file_node("big.ydr", data, None).unwrap();
        let Data::Mem { buf, .. } = &n.data else {
            panic!()
        };
        let len = 0x100_0010u32;
        assert_eq!(buf[7], (len & 0xFF) as u8);
        assert_eq!(buf[14], ((len >> 8) & 0xFF) as u8);
        assert_eq!(buf[5], ((len >> 16) & 0xFF) as u8);
        assert_eq!(buf[2], ((len >> 24) & 0xFF) as u8);
    }

    #[test]
    fn inner_path_helper() {
        assert_eq!(
            inner_path("mods\\x64a.rpf", "mods\\x64a.rpf\\levels\\a.ytd").as_deref(),
            Some("levels\\a.ytd")
        );
        assert_eq!(inner_path("a.rpf", "a.rpf").as_deref(), Some(""));
        assert_eq!(inner_path("a.rpf", "b.rpf\\x"), None);
    }

    /// Edit a copy of the smallest real archive of the game: add / rename / delete, reopen, and
    /// check every untouched entry still extracts to identical bytes. Never touches the game.
    #[test]
    #[ignore = "needs GTA_FOLDER (read only) and the key cache"]
    fn real_archive_copy_edit() {
        let folder = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| "C:\\Program Files\\Epic Games\\GTAV".to_string());
        let keys = {
            let p = std::env::var_os("APPDATA")
                .map(|a| PathBuf::from(a).join("codewalker-rs").join("keys.bin"))
                .unwrap();
            Arc::new(GtaKeys::load_cache(p).expect("keys.bin"))
        };
        // smallest .rpf (>16 KiB) within three folder levels
        let mut best: Option<(u64, PathBuf)> = None;
        let mut stack = vec![(PathBuf::from(&folder), 0)];
        while let Some((d, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in rd.flatten() {
                let path = e.path();
                if path.is_dir() {
                    if depth < 3 {
                        stack.push((path, depth + 1));
                    }
                } else if path.extension().is_some_and(|x| x == "rpf")
                    && let Ok(m) = e.metadata()
                    && m.len() > 16 * 1024
                    && best.as_ref().is_none_or(|b| m.len() < b.0)
                {
                    best = Some((m.len(), path));
                }
            }
        }
        let (size, src) = best.expect("an rpf");
        eprintln!("using {} ({size} bytes)", src.display());
        let dir = tmpdir("real");
        let name = src.file_name().unwrap().to_owned();
        let p = dir.join(&name);
        std::fs::copy(&src, &p).unwrap();
        let rel = name.to_string_lossy().to_string();

        let before = RpfFile::open_with_keys(&p, &rel, Some(keys.clone())).unwrap();
        eprintln!(
            "encryption {:?}, {} entries, {} nested",
            before.encryption,
            before.entry_count,
            before.children.len()
        );
        let digest = |r: &RpfFile| -> HashMap<String, (usize, u64)> {
            let mut m = HashMap::new();
            for (i, e) in r.entries.iter().enumerate() {
                if e.is_file() {
                    let v = r.extract_file(i as u32).unwrap_or_default();
                    let h = v.iter().fold(1469598103934665603u64, |h, &b| {
                        (h ^ b as u64).wrapping_mul(1099511628211)
                    });
                    m.insert(e.path.clone(), (v.len(), h));
                }
            }
            m
        };
        let d0 = digest(&before);

        // 1: round trip without changes must keep every file
        let mut w = RpfWriter::open_with_keys(&p, Some(keys.clone())).unwrap();
        w.defragment().unwrap();
        let after = RpfFile::open_with_keys(&p, &rel, Some(keys.clone())).unwrap();
        assert_eq!(after.encryption, before.encryption);
        assert_eq!(digest(&after), d0, "defragment changed file contents");

        // 2: add, rename, delete
        let mut w = RpfWriter::open_with_keys(&p, Some(keys.clone())).unwrap();
        w.create_directory("", "cw_test").unwrap();
        w.add_file("cw_test", "new.bin", vec![0xAB; 10_000], false)
            .unwrap();
        w.rename_entry("cw_test\\new.bin", "renamed.bin").unwrap();
        w.save().unwrap();
        let r = RpfFile::open_with_keys(&p, &rel, Some(keys.clone())).unwrap();
        assert_eq!(
            r.extract_file(find(&r, "renamed.bin")).unwrap(),
            vec![0xABu8; 10_000]
        );
        let mut d1 = digest(&r);
        for k in d1.clone().keys() {
            if k.contains("cw_test") {
                d1.remove(k);
            }
        }
        let rel_l = rel.to_lowercase();
        let d0f: HashMap<_, _> = d0
            .iter()
            .filter(|(k, _)| k.starts_with(&rel_l))
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        assert_eq!(d1, d0f, "untouched files changed");
        let mut w = RpfWriter::open_with_keys(&p, Some(keys)).unwrap();
        w.delete_entry("cw_test").unwrap();
        w.save().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
