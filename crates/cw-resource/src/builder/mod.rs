//! RSC7 resource writing (port of CodeWalker's `ResourceBuilder.cs` and the writer side of
//! `ResourceData.cs`).
//!
//! CodeWalker builds resources from a graph of `IResourceBlock` objects: every block knows its
//! length, writes its own structure data and lists the blocks it references. The builder then
//! collects all blocks, packs them into pages ([`assign_positions`], a port of
//! `ResourceBuilder.AssignPositions2`), writes every block at its position and finally deflates
//! the two segments behind an RSC7 header.
//!
//! In Rust the graph is an arena: a [`ResourceBuilder`] owns all blocks, each block is a byte
//! buffer written with a [`BlockWriter`] plus a list of pointer fixups (`offset in block` →
//! [`BlockId`] + offset in the target block). A block is created by writing its fields in the C#
//! `Write` order; pointers to child blocks are written with [`BlockWriter::ptr`] after the child
//! was added to the builder. Types implement [`ResWrite`] (the `IResourceBlock.Write`
//! equivalent) to write their structure data inline.
//!
//! ```ignore
//! let mut b = ResourceBuilder::new();
//! let root = dict.write_root(&mut b)?;          // returns the root BlockId
//! let rsc7 = build_rsc7(b, root, 13)?;          // complete .ytd file bytes
//! ```

use cw_core::glam::{Mat4, Vec2, Vec3, Vec4};
use cw_core::{Error, RawResource, Result};

use crate::base::{ListHeader, ResourceFileBase};

/// Virtual base address of the system segment.
pub const SYSTEM_BASE: u64 = 0x5000_0000;
/// Virtual base address of the graphics segment.
pub const GRAPHICS_BASE: u64 = 0x6000_0000;
/// `RSC7` magic.
pub const RSC7_MAGIC: u32 = 0x3743_5352;

const ALIGN_SIZE: u64 = 16;

/// Handle of a block inside a [`ResourceBuilder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(u32);

impl BlockId {
    /// Index of the block in creation order.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Which memory segment a block lives in (`IResourceSystemBlock` / `IResourceGraphicsBlock`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Segment {
    /// Virtual memory (structures), base `0x50000000`.
    #[default]
    System,
    /// Physical memory (vertex/index/texture data), base `0x60000000`.
    Graphics,
}

/// Packing strategy for [`ResourceBuilder::build_resource`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LayoutMode {
    /// `AssignPositions2`: page-size classes with best-fit packing (all non-Meta resources).
    #[default]
    Standard,
    /// `AssignPositionsForMeta`: naive sequential packing used for Meta (`.ymap`, `.ytyp`, `.ymt`).
    Meta,
}

#[derive(Clone, Copy, Debug)]
struct Fixup {
    at: usize,
    target: BlockId,
    offset: u64,
}

/// Writes the structure data of one block (the `ResourceDataWriter` of a single block).
///
/// All values are little endian. Pointers are recorded as fixups and resolved when the resource
/// is built.
#[derive(Clone, Debug, Default)]
pub struct BlockWriter {
    data: Vec<u8>,
    fixups: Vec<Fixup>,
}

macro_rules! bw_prim {
    ($($name:ident: $t:ty),*) => {$(
        #[doc = concat!("Write a little endian `", stringify!($t), "`.")]
        #[inline]
        pub fn $name(&mut self, v: $t) {
            self.data.extend_from_slice(&v.to_le_bytes());
        }
    )*};
}

impl BlockWriter {
    /// Empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Empty writer with preallocated capacity.
    pub fn with_capacity(n: usize) -> Self {
        Self {
            data: Vec::with_capacity(n),
            fixups: Vec::new(),
        }
    }

    /// Current length (= offset of the next byte written).
    pub fn pos(&self) -> usize {
        self.data.len()
    }

    /// The bytes written so far.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    bw_prim!(u16: u16, i16: i16, u32: u32, i32: i32, u64: u64, i64: i64, f32: f32);

    /// Write a byte.
    #[inline]
    pub fn u8(&mut self, v: u8) {
        self.data.push(v);
    }
    /// Write a signed byte.
    #[inline]
    pub fn i8(&mut self, v: i8) {
        self.data.push(v as u8);
    }
    /// Write raw bytes.
    pub fn bytes(&mut self, b: &[u8]) {
        self.data.extend_from_slice(b);
    }
    /// Write `n` zero bytes.
    pub fn zeros(&mut self, n: usize) {
        self.data.resize(self.data.len() + n, 0);
    }
    /// Pad with zeros to a multiple of `align` (`WritePadding`).
    pub fn align(&mut self, align: usize) {
        let rem = self.data.len() % align;
        if rem != 0 {
            self.zeros(align - rem);
        }
    }
    /// Write two floats.
    pub fn vec2(&mut self, v: Vec2) {
        self.f32(v.x);
        self.f32(v.y);
    }
    /// Write three floats.
    pub fn vec3(&mut self, v: Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }
    /// Write four floats.
    pub fn vec4(&mut self, v: Vec4) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
        self.f32(v.w);
    }
    /// Write a 4x4 matrix in SharpDX memory order (same as reading with `ResCursor::mat4`).
    pub fn mat4(&mut self, m: &Mat4) {
        for v in m.to_cols_array() {
            self.f32(v);
        }
    }
    /// Write a null-terminated string inline.
    pub fn cstring(&mut self, s: &str) {
        self.data.extend_from_slice(s.as_bytes());
        self.data.push(0);
    }

    /// Write a 64-bit pointer to `target` (0 if `None`).
    pub fn ptr(&mut self, target: Option<BlockId>) {
        match target {
            Some(t) => self.ptr_off(t, 0),
            None => self.u64(0),
        }
    }

    /// Write a 64-bit pointer to `offset` bytes inside block `target`.
    pub fn ptr_off(&mut self, target: BlockId, offset: u64) {
        self.fixups.push(Fixup {
            at: self.data.len(),
            target,
            offset,
        });
        self.u64(0);
    }

    /// Record a pointer at an earlier position `at` (the 8 bytes there are overwritten at build).
    pub fn patch_ptr(&mut self, at: usize, target: BlockId, offset: u64) {
        self.fixups.push(Fixup { at, target, offset });
    }

    /// Overwrite a u16 at an earlier offset.
    pub fn patch_u16(&mut self, at: usize, v: u16) {
        self.data[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    /// Overwrite a u32 at an earlier offset.
    pub fn patch_u32(&mut self, at: usize, v: u32) {
        self.data[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    /// Overwrite a u64 at an earlier offset.
    pub fn patch_u64(&mut self, at: usize, v: u64) {
        self.data[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// `ResourceSimpleList64` / `ResourcePointerList64` header: pointer, count, capacity (= count),
    /// 4 bytes padding.
    pub fn list(&mut self, ptr: Option<BlockId>, count: usize) {
        self.list_cap(ptr, count, count);
    }

    /// List header with an explicit capacity.
    pub fn list_cap(&mut self, ptr: Option<BlockId>, count: usize, capacity: usize) {
        self.ptr(ptr);
        self.u16(count as u16);
        self.u16(capacity as u16);
        self.u32(0);
    }

    /// Write a nested block inline (`writer.WriteBlock(x)` for parts).
    pub fn write<T: ResWrite + ?Sized>(&mut self, b: &mut ResourceBuilder, v: &T) -> Result<()> {
        v.write(self, b)
    }

    /// `ResourceFileBase.Write`: VFT, unknown, pointer to the builder's pages-info block.
    pub fn file_base(&mut self, b: &mut ResourceBuilder, base: &ResourceFileBase) {
        self.u32(base.vft);
        self.u32(base.unknown);
        let pi = b.pages_info();
        self.ptr(Some(pi));
    }

    /// Check the block has the expected length (the `BlockLength` check of `ResourceBuilder.Build`).
    pub fn expect_len(&self, len: usize, what: &str) -> Result<()> {
        if self.data.len() != len {
            return Err(Error::invalid(format!(
                "{what}: wrote {} bytes, expected {len}",
                self.data.len()
            )));
        }
        Ok(())
    }
}

/// `IResourceBlock.Write`: write a block's structure data inline into `w`, adding any referenced
/// blocks to `b` first (their ids are then written with [`BlockWriter::ptr`]).
pub trait ResWrite {
    /// Write the structure data.
    fn write(&self, w: &mut BlockWriter, b: &mut ResourceBuilder) -> Result<()>;
}

macro_rules! prim_reswrite {
    ($($t:ty => $m:ident),*) => {$(
        impl ResWrite for $t {
            fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
                w.$m(*self);
                Ok(())
            }
        }
    )*};
}
prim_reswrite!(u8 => u8, u16 => u16, i16 => i16, u32 => u32, i32 => i32, u64 => u64, f32 => f32,
    Vec2 => vec2, Vec3 => vec3, Vec4 => vec4);

impl ResWrite for Mat4 {
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.mat4(self);
        Ok(())
    }
}

impl ResWrite for ListHeader {
    /// Writes the header as is (raw pointer value; only useful for null lists).
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u64(self.ptr);
        w.u16(self.count);
        w.u16(self.capacity);
        w.u32(0);
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
struct BlockData {
    segment: Segment,
    data: Vec<u8>,
    fixups: Vec<Fixup>,
    filled: bool,
}

/// Arena of resource blocks; see the module docs.
#[derive(Clone, Debug, Default)]
pub struct ResourceBuilder {
    blocks: Vec<BlockData>,
    pages_info: Option<BlockId>,
    /// Write gen9 (Enhanced) layouts where block writers support it (`ResourceDataWriter.IsGen9`).
    pub gen9: bool,
}

/// Result of [`ResourceBuilder::build_resource`]: the uncompressed segments and their page flags.
#[derive(Clone, Debug)]
pub struct BuiltResource {
    /// System and graphics segments (sized to the page flags).
    pub raw: RawResource,
    /// System page flags including the version nibble.
    pub system_flags: u32,
    /// Graphics page flags including the version nibble.
    pub graphics_flags: u32,
}

impl BuiltResource {
    /// Deflate and prepend the RSC7 header (complete loose resource file).
    pub fn to_rsc7(&self) -> Result<Vec<u8>> {
        compress_rsc7(
            self.raw.version,
            self.system_flags,
            self.graphics_flags,
            &self.raw.system,
            &self.raw.graphics,
        )
    }
}

impl ResourceBuilder {
    /// Empty builder (legacy layout).
    pub fn new() -> Self {
        Self::default()
    }

    /// Empty builder writing gen9 layouts.
    pub fn new_gen9() -> Self {
        Self {
            gen9: true,
            ..Self::default()
        }
    }

    /// Number of blocks.
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// True if no block was added.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Reserve a block id to [`Self::fill`] later (for blocks that point to themselves or must be
    /// referenced before they are written).
    pub fn reserve(&mut self, segment: Segment) -> BlockId {
        let id = BlockId(self.blocks.len() as u32);
        self.blocks.push(BlockData {
            segment,
            ..Default::default()
        });
        id
    }

    /// Target `(block, offset)` of the pointer written at byte offset `at` of block `id`, if
    /// there is one (used to look up the ids of blocks a writer created internally).
    pub fn pointer_at(&self, id: BlockId, at: usize) -> Option<(BlockId, u64)> {
        let blk = self.blocks.get(id.index())?;
        blk.fixups
            .iter()
            .rev()
            .find(|f| f.at == at)
            .map(|f| (f.target, f.offset))
    }

    /// Store the contents of a reserved block.
    pub fn fill(&mut self, id: BlockId, w: BlockWriter) {
        let b = &mut self.blocks[id.index()];
        b.data = w.data;
        b.fixups = w.fixups;
        b.filled = true;
    }

    /// Add a finished block.
    pub fn add(&mut self, segment: Segment, w: BlockWriter) -> BlockId {
        let id = self.reserve(segment);
        self.fill(id, w);
        id
    }

    /// Add a block of raw bytes without pointers (`ResourceSystemDataBlock`, `TextureData`, ...).
    pub fn add_bytes(&mut self, segment: Segment, data: Vec<u8>) -> BlockId {
        self.add(
            segment,
            BlockWriter {
                data,
                fixups: Vec::new(),
            },
        )
    }

    /// Add raw bytes, `None` if empty.
    pub fn opt_bytes(&mut self, segment: Segment, data: Vec<u8>) -> Option<BlockId> {
        (!data.is_empty()).then(|| self.add_bytes(segment, data))
    }

    /// Add a null-terminated string block (`string_r`).
    pub fn add_string(&mut self, s: &str) -> BlockId {
        let mut d = Vec::with_capacity(s.len() + 1);
        d.extend_from_slice(s.as_bytes());
        d.push(0);
        self.add_bytes(Segment::System, d)
    }

    /// Add a string block, `None` if the string is empty (CodeWalker skips empty names).
    pub fn opt_string(&mut self, s: &str) -> Option<BlockId> {
        (!s.is_empty()).then(|| self.add_string(s))
    }

    /// Add a system block written by `v`.
    pub fn add_block<T: ResWrite + ?Sized>(&mut self, v: &T) -> Result<BlockId> {
        let mut w = BlockWriter::new();
        v.write(&mut w, self)?;
        Ok(self.add(Segment::System, w))
    }

    /// Add a system block written by a closure.
    pub fn add_with(
        &mut self,
        segment: Segment,
        f: impl FnOnce(&mut BlockWriter, &mut ResourceBuilder) -> Result<()>,
    ) -> Result<BlockId> {
        let mut w = BlockWriter::new();
        f(&mut w, self)?;
        Ok(self.add(segment, w))
    }

    /// `ResourceSimpleArray<T>`: all items written inline into one system block; `None` if empty.
    pub fn add_array<T: ResWrite>(&mut self, items: &[T]) -> Result<Option<BlockId>> {
        if items.is_empty() {
            return Ok(None);
        }
        let mut w = BlockWriter::new();
        for it in items {
            it.write(&mut w, self)?;
        }
        Ok(Some(self.add(Segment::System, w)))
    }

    /// `ResourcePointerArray64`: a block of u64 pointers; `None` if empty.
    pub fn add_pointer_array(&mut self, ptrs: &[Option<BlockId>]) -> Option<BlockId> {
        if ptrs.is_empty() {
            return None;
        }
        let mut w = BlockWriter::with_capacity(ptrs.len() * 8);
        for p in ptrs {
            w.ptr(*p);
        }
        Some(self.add(Segment::System, w))
    }

    /// Add each item as its own block and a pointer array to them (`ResourcePointerList64` data).
    /// Returns the pointer array block (`None` if empty).
    pub fn add_pointer_list<T: ResWrite>(&mut self, items: &[T]) -> Result<Option<BlockId>> {
        let mut ptrs = Vec::with_capacity(items.len());
        for it in items {
            ptrs.push(Some(self.add_block(it)?));
        }
        Ok(self.add_pointer_array(&ptrs))
    }

    /// Block of u16 values (`ResourceSystemStructBlock<ushort>`); `None` if empty.
    pub fn add_u16s(&mut self, v: &[u16]) -> Option<BlockId> {
        self.add_prims(
            Segment::System,
            v.iter().flat_map(|x| x.to_le_bytes()),
            v.len(),
        )
    }
    /// Block of u32 values; `None` if empty.
    pub fn add_u32s(&mut self, v: &[u32]) -> Option<BlockId> {
        self.add_prims(
            Segment::System,
            v.iter().flat_map(|x| x.to_le_bytes()),
            v.len(),
        )
    }
    /// Block of u64 values; `None` if empty.
    pub fn add_u64s(&mut self, v: &[u64]) -> Option<BlockId> {
        self.add_prims(
            Segment::System,
            v.iter().flat_map(|x| x.to_le_bytes()),
            v.len(),
        )
    }
    /// Block of f32 values; `None` if empty.
    pub fn add_f32s(&mut self, v: &[f32]) -> Option<BlockId> {
        self.add_prims(
            Segment::System,
            v.iter().flat_map(|x| x.to_le_bytes()),
            v.len(),
        )
    }
    /// Block of Vec4 values; `None` if empty.
    pub fn add_vec4s(&mut self, v: &[Vec4]) -> Option<BlockId> {
        self.add_prims(
            Segment::System,
            v.iter()
                .flat_map(|x| x.to_array())
                .flat_map(|f| f.to_le_bytes()),
            v.len(),
        )
    }

    fn add_prims(
        &mut self,
        seg: Segment,
        it: impl Iterator<Item = u8>,
        n: usize,
    ) -> Option<BlockId> {
        if n == 0 {
            return None;
        }
        Some(self.add_bytes(seg, it.collect()))
    }

    /// The shared `ResourcePagesInfo` block (created on first use, filled in at build time).
    pub fn pages_info(&mut self) -> BlockId {
        if let Some(id) = self.pages_info {
            return id;
        }
        // SystemPagesCount defaults to 128 so enough space is reserved before layout.
        let id = self.add_bytes(Segment::System, vec![0u8; 16 + 8 * 128]);
        self.pages_info = Some(id);
        id
    }

    /// Lay out all blocks, resolve pointers and return the uncompressed segments (`Build` without
    /// compression). `root` is placed at offset 0 of the system segment.
    pub fn build_resource(mut self, root: BlockId, version: u32) -> Result<BuiltResource> {
        self.build_resource_with(root, version, LayoutMode::Standard)
    }

    /// [`Self::build_resource`] with an explicit packing strategy.
    pub fn build_resource_with(
        &mut self,
        root: BlockId,
        version: u32,
        mode: LayoutMode,
    ) -> Result<BuiltResource> {
        if root.index() >= self.blocks.len() || self.blocks[root.index()].segment != Segment::System
        {
            return Err(Error::invalid("resource root must be a system block"));
        }
        for (i, b) in self.blocks.iter().enumerate() {
            if !b.filled {
                return Err(Error::invalid(format!(
                    "block {i} was reserved but never filled"
                )));
            }
        }

        // GetBlocks: only blocks reachable from the root are written.
        let reachable = self.reachable(root);
        let mut sys: Vec<(usize, u64)> =
            vec![(root.index(), self.blocks[root.index()].data.len() as u64)];
        let mut gfx: Vec<(usize, u64)> = Vec::new();
        for (i, b) in self.blocks.iter().enumerate() {
            if i == root.index() || !reachable[i] {
                continue;
            }
            let e = (i, b.data.len() as u64);
            match b.segment {
                Segment::System => sys.push(e),
                Segment::Graphics => gfx.push(e),
            }
        }

        let mut positions = vec![u64::MAX; self.blocks.len()];
        let sys_flags = match mode {
            LayoutMode::Standard => assign_positions(&sys, true, 128, &mut positions)?,
            LayoutMode::Meta => assign_positions_meta(&sys, &mut positions),
        };
        let sys_count = page_count(sys_flags);
        let gfx_flags = match mode {
            LayoutMode::Standard => assign_positions(
                &gfx,
                false,
                128u32.saturating_sub(sys_count),
                &mut positions,
            )?,
            LayoutMode::Meta => assign_positions_meta(&gfx, &mut positions),
        };
        let gfx_count = page_count(gfx_flags);

        if let Some(pi) = self.pages_info {
            let d = &mut self.blocks[pi.index()].data;
            d[8] = sys_count as u8;
            d[9] = gfx_count as u8;
        }

        let mut system = vec![0u8; size_from_flags(sys_flags) as usize];
        let mut graphics = vec![0u8; size_from_flags(gfx_flags) as usize];
        for (i, b) in self.blocks.iter().enumerate() {
            if !reachable[i] {
                continue;
            }
            let pos = positions[i] as usize;
            let seg = match b.segment {
                Segment::System => &mut system,
                Segment::Graphics => &mut graphics,
            };
            let end = pos + b.data.len();
            if end > seg.len() {
                return Err(Error::invalid(format!(
                    "block {i} at {pos:#x}+{:#x} exceeds segment size {:#x}",
                    b.data.len(),
                    seg.len()
                )));
            }
            seg[pos..end].copy_from_slice(&b.data);
            for f in &b.fixups {
                let t = f.target.index();
                if t >= self.blocks.len() || positions[t] == u64::MAX {
                    return Err(Error::invalid(format!(
                        "block {i} points to unplaced block {t}"
                    )));
                }
                let base = match self.blocks[t].segment {
                    Segment::System => SYSTEM_BASE,
                    Segment::Graphics => GRAPHICS_BASE,
                };
                let v = base + positions[t] + f.offset;
                let at = pos + f.at;
                seg[at..at + 8].copy_from_slice(&v.to_le_bytes());
            }
        }

        let sv = (version >> 4) & 0xF;
        let gv = version & 0xF;
        Ok(BuiltResource {
            raw: RawResource {
                version,
                system,
                graphics,
            },
            system_flags: sys_flags + (sv << 28),
            graphics_flags: gfx_flags + (gv << 28),
        })
    }

    fn reachable(&self, root: BlockId) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        let mut stack = vec![root.index()];
        seen[root.index()] = true;
        while let Some(i) = stack.pop() {
            for f in &self.blocks[i].fixups {
                let t = f.target.index();
                if t < seen.len() && !seen[t] {
                    seen[t] = true;
                    stack.push(t);
                }
            }
        }
        seen
    }
}

/// Build a complete RSC7 file (header + deflated segments) from a builder and its root block
/// (`ResourceBuilder.Build(fileBase, version)`).
pub fn build_rsc7(b: ResourceBuilder, root: BlockId, version: u32) -> Result<Vec<u8>> {
    b.build_resource(root, version)?.to_rsc7()
}

/// Deflate `system + graphics` and prepend an RSC7 header (`ResourceBuilder.Compress` +
/// `AddResourceHeader`). The flags must already contain the version nibbles.
pub fn compress_rsc7(
    version: u32,
    system_flags: u32,
    graphics_flags: u32,
    system: &[u8],
    graphics: &[u8],
) -> Result<Vec<u8>> {
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;
    let mut out = Vec::with_capacity(16 + (system.len() + graphics.len()) / 2);
    out.extend_from_slice(&RSC7_MAGIC.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&system_flags.to_le_bytes());
    out.extend_from_slice(&graphics_flags.to_le_bytes());
    let mut enc = DeflateEncoder::new(out, Compression::default());
    enc.write_all(system)?;
    enc.write_all(graphics)?;
    Ok(enc.finish()?)
}

/// Parse a loose RSC7 file into a [`RawResource`] (header + inflate), the inverse of
/// [`build_rsc7`]. Also accepts already-decompressed data with `version`.
pub fn parse_rsc7(bytes: &[u8]) -> Result<RawResource> {
    use flate2::read::DeflateDecoder;
    use std::io::Read;
    if bytes.len() < 16 {
        return Err(Error::Eof {
            offset: 0,
            needed: 16,
            len: bytes.len(),
        });
    }
    let u = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    if u(0) != RSC7_MAGIC {
        return Err(Error::BadMagic {
            expected: "RSC7",
            found: u(0),
        });
    }
    let (version, sf, gf) = (u(4), u(8), u(12));
    let ss = size_from_flags(sf) as usize;
    let gs = size_from_flags(gf) as usize;
    let mut data = Vec::with_capacity(ss + gs);
    DeflateDecoder::new(&bytes[16..])
        .read_to_end(&mut data)
        .map_err(|e| Error::invalid(format!("could not decompress: {e}")))?;
    Ok(RawResource::from_combined(version, data, ss))
}

/// Total size of a page flags value (`RpfResourceFileEntry.GetSizeFromFlags`).
pub fn size_from_flags(flags: u32) -> u32 {
    let s0 = (flags >> 27) & 0x1;
    let s1 = ((flags >> 26) & 0x1) << 1;
    let s2 = ((flags >> 25) & 0x1) << 2;
    let s3 = ((flags >> 24) & 0x1) << 3;
    let s4 = ((flags >> 17) & 0x7F) << 4;
    let s5 = ((flags >> 11) & 0x3F) << 5;
    let s6 = ((flags >> 7) & 0xF) << 6;
    let s7 = ((flags >> 5) & 0x3) << 7;
    let s8 = ((flags >> 4) & 0x1) << 8;
    let ss = flags & 0xF;
    (0x200u32 << ss).wrapping_mul(s0 + s1 + s2 + s3 + s4 + s5 + s6 + s7 + s8)
}

/// Number of pages described by a page flags value (`RpfResourcePageFlags.Count`).
pub fn page_count(flags: u32) -> u32 {
    let v = flags;
    ((v >> 4) & 0x1)
        + ((v >> 5) & 0x3)
        + ((v >> 7) & 0xF)
        + ((v >> 11) & 0x3F)
        + ((v >> 17) & 0x7F)
        + ((v >> 24) & 0x1)
        + ((v >> 25) & 0x1)
        + ((v >> 26) & 0x1)
        + ((v >> 27) & 0x1)
}

/// `RpfResourceFileEntry.GetFlagsFromBlocks`.
pub fn flags_from_blocks(block_count: u32, block_size: u32, version: u32) -> u32 {
    let mut ss = 0u32;
    let mut bst = block_size;
    if block_count > 0 {
        while bst > 0x200 {
            ss += 1;
            bst >>= 1;
        }
    }
    let s0 = block_count & 0x1;
    let s1 = (block_count >> 1) & 0x1;
    let s2 = (block_count >> 2) & 0x1;
    let s3 = (block_count >> 3) & 0x1;
    let s4 = (block_count >> 4) & 0x7F;
    let mut f = 0u32;
    f |= (version & 0xF) << 28;
    f |= s0 << 27;
    f |= s1 << 26;
    f |= s2 << 25;
    f |= s3 << 24;
    f |= s4 << 17;
    f |= ss & 0xF;
    f
}

fn pad16(p: u64) -> u64 {
    (ALIGN_SIZE - (p % ALIGN_SIZE)) % ALIGN_SIZE
}

/// `ResourceBuilder.AssignPositions2`: pack `blocks` (`(index, length)`, the root first when
/// `sys`) into pages and store each block's offset in `positions[index]`. Returns the page flags
/// (without version nibble).
pub fn assign_positions(
    blocks: &[(usize, u64)],
    sys: bool,
    max_page_count: u32,
    positions: &mut [u64],
) -> Result<u32> {
    const MAX_PAGE_SIZE_MULT: u64 = 16;
    let max_block = blocks.iter().map(|b| b.1).max().unwrap_or(0);
    let min_block = if blocks.is_empty() {
        0
    } else {
        blocks.iter().map(|b| b.1).min().unwrap_or(0)
    };

    let mut base_shift = 0u32;
    let mut base_size = 0x2000u64;
    while (base_size < min_block || base_size * MAX_PAGE_SIZE_MULT < max_block) && base_shift < 0xF
    {
        base_shift += 1;
        base_size = 0x2000u64 << base_shift;
    }
    if base_size * MAX_PAGE_SIZE_MULT < max_block {
        return Err(Error::invalid("unable to fit largest block"));
    }

    // root first, then by length descending
    let mut sorted: Vec<(usize, u64)> = Vec::with_capacity(blocks.len());
    let root = if sys { blocks.first().copied() } else { None };
    let mut rest: Vec<(usize, u64)> = blocks
        .iter()
        .copied()
        .skip(if root.is_some() { 1 } else { 0 })
        .collect();
    rest.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    if let Some(r) = root {
        sorted.push(r);
    }
    sorted.extend(rest);

    let mut page_counts = [0u32; 5];
    let mut block_pages: Vec<(usize, usize, u64)> = vec![(0, 0, 0); sorted.len()];
    loop {
        let mut page_sizes: [Vec<u64>; 5] = Default::default();
        let mut largest_i = 0usize;
        let mut largest_size = base_size;
        while largest_size < max_block {
            largest_i += 1;
            largest_size *= 2;
        }
        if largest_i > 4 {
            return Err(Error::invalid("block larger than the largest page"));
        }

        for (i, &(_, size)) in sorted.iter().enumerate() {
            if i == 0 {
                page_sizes[largest_i].push(size);
                block_pages[i] = (largest_i, 0, 0);
                continue;
            }
            let mut psi = 0usize;
            let mut ps = base_size;
            while size > ps && psi < largest_i {
                psi += 1;
                ps *= 2;
            }
            let mut found = false;
            let mut ti = psi;
            let mut tsize = ps;
            while !found && ti <= largest_i {
                for (p, s) in page_sizes[ti].iter_mut().enumerate() {
                    let o = *s + pad16(*s);
                    if o + size <= tsize {
                        *s = o + size;
                        found = true;
                        block_pages[i] = (ti, p, o);
                        break;
                    }
                }
                ti += 1;
                tsize *= 2;
            }
            if !found {
                let list = &mut page_sizes[psi];
                block_pages[i] = (psi, list.len(), 0);
                list.push(size);
            }
        }

        let mut total = 0u32;
        for i in 0..5 {
            page_counts[i] = page_sizes[i].len() as u32;
            total += page_counts[i];
        }
        let ok = total <= max_page_count
            && page_counts[0] <= 0x7F
            && page_counts[1] <= 0x3F
            && page_counts[2] <= 0xF
            && page_counts[3] <= 0x3
            && page_counts[4] <= 0x1;
        if ok {
            break;
        }
        if base_shift >= 0xF {
            return Err(Error::invalid(
                "unable to pack blocks with largest possible base",
            ));
        }
        base_shift += 1;
        base_size = 0x2000u64 << base_shift;
    }

    let mut page_offsets = [0u64; 5];
    let mut off = 0u64;
    for i in (0..5).rev() {
        page_offsets[i] = off;
        off += (base_size << i) * page_counts[i] as u64;
    }
    for (i, &(idx, _)) in sorted.iter().enumerate() {
        let (psi, pi, o) = block_pages[i];
        positions[idx] = page_offsets[psi] + (base_size << psi) * pi as u64 + o;
    }

    let mut v = base_shift & 0xF;
    v += (page_counts[4] & 0x1) << 4;
    v += (page_counts[3] & 0x3) << 5;
    v += (page_counts[2] & 0xF) << 7;
    v += (page_counts[1] & 0x3F) << 11;
    v += (page_counts[0] & 0x7F) << 17;
    Ok(v)
}

/// `ResourceBuilder.AssignPositionsForMeta`: sequential packing into equal pages.
pub fn assign_positions_meta(blocks: &[(usize, u64)], positions: &mut [u64]) -> u32 {
    const SKIP_SIZE: u64 = 16;
    let largest = blocks.iter().map(|b| b.1).max().unwrap_or(0);
    let mut page_size = 0x2000u64;
    while page_size < largest {
        page_size *= 2;
    }
    loop {
        let mut page_count = 0u64;
        let mut pos = 0u64;
        for &(idx, len) in blocks {
            let max_space = page_count * page_size - pos;
            if max_space < len + SKIP_SIZE {
                page_count += 1;
                pos = page_size * (page_count - 1);
            }
            positions[idx] = pos;
            pos += len;
            pos += pad16(pos);
        }
        if page_count < 128 {
            return flags_from_blocks(page_count as u32, page_size as u32, 0);
        }
        page_size *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::ResourceReader;

    #[test]
    fn flags_roundtrip_sizes() {
        // one 0x2000 page
        assert_eq!(size_from_flags(1 << 17), 0x2000);
        assert_eq!(page_count(1 << 17), 1);
        assert_eq!(size_from_flags(flags_from_blocks(3, 0x2000, 0)), 3 * 0x2000);
    }

    #[test]
    fn build_and_read_back() {
        let mut b = ResourceBuilder::new();
        let s = b.add_string("hello");
        let arr = b.add_u32s(&[1, 2, 3]).unwrap();
        let big = b.add_bytes(Segment::Graphics, vec![7u8; 0x3000]);
        let mut w = BlockWriter::new();
        w.file_base(&mut b, &ResourceFileBase::default());
        w.ptr(Some(s));
        w.list(Some(arr), 3);
        w.ptr(Some(big));
        w.ptr_off(arr, 4);
        let root = b.add(Segment::System, w);
        let built = b.build_resource(root, 13).unwrap();
        assert_eq!(built.system_flags >> 28, 0);
        assert_eq!(built.graphics_flags >> 28, 13);
        let file = built.to_rsc7().unwrap();
        let raw = parse_rsc7(&file).unwrap();
        assert_eq!(raw.version, 13);
        let r = ResourceReader::new(&raw);
        let mut c = r.root();
        c.skip(8);
        let pi = c.u64().unwrap();
        assert_eq!(r.slice(pi + 8, 2).unwrap(), &[1, 1]);
        assert_eq!(c.read_string_ptr().unwrap(), "hello");
        let l: ListHeader = c.read().unwrap();
        assert_eq!(l.u32s(&r).unwrap(), vec![1, 2, 3]);
        let g = c.u64().unwrap();
        assert_eq!(g & GRAPHICS_BASE, GRAPHICS_BASE);
        assert_eq!(r.bytes(g, 0x3000).unwrap(), vec![7u8; 0x3000]);
        let p = c.u64().unwrap();
        assert_eq!(p, l.ptr + 4);
    }

    #[test]
    fn many_blocks_pack() {
        let mut b = ResourceBuilder::new();
        let mut ptrs = Vec::new();
        for i in 0..2000u32 {
            ptrs.push(Some(b.add_bytes(
                Segment::System,
                vec![(i & 0xFF) as u8; 100 + (i as usize % 300)],
            )));
        }
        let pa = b.add_pointer_array(&ptrs);
        let mut w = BlockWriter::new();
        w.list(pa, ptrs.len());
        let root = b.add(Segment::System, w);
        let built = b.build_resource(root, 1).unwrap();
        let r = ResourceReader::new(&built.raw);
        let l: ListHeader = r.root().read().unwrap();
        let all = l.u64s(&r).unwrap();
        for (i, p) in all.iter().enumerate() {
            let len = 100 + (i % 300);
            assert_eq!(r.bytes(*p, len).unwrap(), vec![(i & 0xFF) as u8; len]);
        }
    }

    #[test]
    fn meta_layout() {
        let mut b = ResourceBuilder::new();
        let x = b.add_bytes(Segment::System, vec![1u8; 0x1FF0]);
        let mut w = BlockWriter::new();
        w.ptr(Some(x));
        let root = b.add(Segment::System, w);
        let built = b.build_resource_with(root, 2, LayoutMode::Meta).unwrap();
        assert_eq!(built.raw.system.len(), 0x4000);
        assert_eq!(
            u64::from_le_bytes(built.raw.system[0..8].try_into().unwrap()),
            SYSTEM_BASE + 0x2000
        );
    }
}
