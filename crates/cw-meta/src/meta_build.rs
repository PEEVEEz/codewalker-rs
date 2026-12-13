//! Writing Meta resources: `MetaBuilder.cs` plus a small self-contained RSC7 writer for [`Meta`]
//! (`Meta.Write`, `ResourceBuilder.Build(meta, 2)` with the naive `AssignPositionsForMeta`
//! packing used by CodeWalker for meta resources).

use std::io::Write as _;

use cw_core::{Error, Result};
use cw_rpf::flags::get_flags_from_blocks;

use crate::meta::{Meta, MetaArray, MetaDataBlock, MetaEnumInfo, MetaStructureInfo, type_name};
use crate::schema;

/// Pointer produced by the builder (`MetaBuilderPointer`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MbPtr {
    /// 1-based block id.
    pub block_id: i32,
    /// Byte offset inside the block.
    pub offset: i32,
    /// Item count (or string length).
    pub length: i32,
}

impl MbPtr {
    /// The packed 12-bit block id / 20-bit offset pointer value.
    pub fn pointer(&self) -> u64 {
        let bidx = (self.block_id as u32 & 0xFFF) as u64;
        let offs = ((self.offset as u32 & 0xFFFFF) as u64) << 12;
        bidx + offs
    }
    /// `Array_Structure(MetaBuilderPointer)`: 16-byte array header.
    pub fn array(&self) -> MetaArray {
        MetaArray {
            pointer: self.pointer(),
            count1: self.length as u16,
            count2: self.length as u16,
            unk1: 0,
        }
    }
}

#[derive(Debug, Default)]
struct MbBlock {
    name: u32,
    data: Vec<u8>,
}

/// Builds the data blocks of a Meta (`MetaBuilder`).
#[derive(Debug)]
pub struct MetaBuilder {
    blocks: Vec<MbBlock>,
    structure_infos: Vec<MetaStructureInfo>,
    enum_infos: Vec<MetaEnumInfo>,
    max_block_length: usize,
}

impl Default for MetaBuilder {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            structure_infos: Vec::new(),
            enum_infos: Vec::new(),
            max_block_length: 0x4000,
        }
    }
}

impl MetaBuilder {
    /// New empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// `EnsureBlock`: the first block of this type that still has room, or a new one. Returns the
    /// 0-based block index.
    pub fn ensure_block(&mut self, name: u32) -> usize {
        for (i, b) in self.blocks.iter().enumerate() {
            if b.name == name && b.data.len() < self.max_block_length {
                return i;
            }
        }
        self.add_block(name)
    }

    /// `AddBlock`: always add a new block. Returns its 0-based index.
    pub fn add_block(&mut self, name: u32) -> usize {
        self.blocks.push(MbBlock {
            name,
            data: Vec::new(),
        });
        self.blocks.len() - 1
    }

    /// `AddItem(type, bytes)`: the item is padded to a multiple of 16 bytes.
    pub fn add_item(&mut self, name: u32, data: &[u8]) -> MbPtr {
        let bi = self.ensure_block(name);
        let mut d = data.to_vec();
        let rem = d.len() % 16;
        if rem > 0 {
            d.resize(d.len() - rem + 16, 0);
        }
        let b = &mut self.blocks[bi];
        let offset = b.data.len();
        let len = d.len();
        b.data.extend_from_slice(&d);
        MbPtr {
            block_id: bi as i32 + 1,
            offset: offset as i32,
            length: len as i32,
        }
    }

    /// `AddItemArray(type, bytes, count)`: the data is padded to a multiple of 16 bytes.
    pub fn add_item_array(&mut self, name: u32, data: &[u8], count: usize) -> MbPtr {
        let bi = self.ensure_block(name);
        let b = &mut self.blocks[bi];
        let offset = b.data.len();
        b.data.extend_from_slice(data);
        let rem = data.len() % 16;
        if rem != 0 {
            b.data.resize(b.data.len() + 16 - rem, 0);
        }
        MbPtr {
            block_id: bi as i32 + 1,
            offset: offset as i32,
            length: count as i32,
        }
    }

    /// `AddString`: null terminated, `length` is the string length without the terminator.
    pub fn add_string(&mut self, s: &str) -> MbPtr {
        let bi = self.ensure_block(type_name::STRING);
        let b = &mut self.blocks[bi];
        let offset = b.data.len();
        b.data.extend(
            s.chars()
                .map(|c| if (c as u32) < 256 { c as u8 } else { b'?' }),
        );
        b.data.push(0);
        MbPtr {
            block_id: bi as i32 + 1,
            offset: offset as i32,
            length: s.chars().count() as i32,
        }
    }

    /// `AddStringPtr`: a `CharPointer` header for the string.
    pub fn add_string_ptr(&mut self, s: &str) -> MetaArray {
        self.add_string(s).array()
    }

    /// `AddItemPtr`: pointer value to a newly added item (`MetaPOINTER`).
    pub fn add_item_ptr(&mut self, name: u32, data: &[u8]) -> u64 {
        let p = self.add_item(name, data);
        MetaPointerValue::new(p.block_id, p.offset)
    }

    /// `AddItemArrayPtr`: array of equally typed structures (concatenated item bytes).
    pub fn add_item_array_ptr(&mut self, name: u32, items: &[Vec<u8>]) -> MetaArray {
        if items.is_empty() {
            return MetaArray::default();
        }
        let all: Vec<u8> = items.iter().flat_map(|i| i.iter().copied()).collect();
        self.add_item_array(name, &all, items.len()).array()
    }

    /// Like [`Self::add_item_array_ptr`] with the items already concatenated.
    pub fn add_item_array_raw(&mut self, name: u32, data: &[u8], count: usize) -> MetaArray {
        if count == 0 {
            return MetaArray::default();
        }
        self.add_item_array(name, data, count).array()
    }

    /// `AddPaddedVector3ArrayPtr` (items are Vector4).
    pub fn add_padded_vector3_array_ptr(&mut self, items: &[[f32; 4]]) -> MetaArray {
        if items.is_empty() {
            return MetaArray::default();
        }
        let mut d = Vec::with_capacity(items.len() * 16);
        for v in items {
            for f in v {
                d.extend_from_slice(&f.to_le_bytes());
            }
        }
        self.add_item_array(type_name::VECTOR4, &d, items.len())
            .array()
    }

    /// `AddHashArrayPtr`.
    pub fn add_hash_array_ptr(&mut self, items: &[u32]) -> MetaArray {
        self.add_u32_array(type_name::HASH, items)
    }

    /// `AddUintArrayPtr`.
    pub fn add_uint_array_ptr(&mut self, items: &[u32]) -> MetaArray {
        self.add_u32_array(type_name::UINT, items)
    }

    fn add_u32_array(&mut self, name: u32, items: &[u32]) -> MetaArray {
        if items.is_empty() {
            return MetaArray::default();
        }
        let d: Vec<u8> = items.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.add_item_array(name, &d, items.len()).array()
    }

    /// `AddUshortArrayPtr`.
    pub fn add_ushort_array_ptr(&mut self, items: &[u16]) -> MetaArray {
        if items.is_empty() {
            return MetaArray::default();
        }
        let d: Vec<u8> = items.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.add_item_array(type_name::USHORT, &d, items.len())
            .array()
    }

    /// `AddByteArrayPtr`.
    pub fn add_byte_array_ptr(&mut self, items: &[u8]) -> MetaArray {
        if items.is_empty() {
            return MetaArray::default();
        }
        self.add_item_array(type_name::BYTE, items, items.len())
            .array()
    }

    /// `AddFloatArrayPtr`.
    pub fn add_float_array_ptr(&mut self, items: &[f32]) -> MetaArray {
        if items.is_empty() {
            return MetaArray::default();
        }
        let d: Vec<u8> = items.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.add_item_array(type_name::FLOAT, &d, items.len())
            .array()
    }

    /// `AddDataBlockPtr`: a new block that holds exactly `data`; returns the 8-byte pointer value.
    pub fn add_data_block_ptr(&mut self, data: &[u8], name: u32) -> u64 {
        let bi = self.add_block(name);
        self.blocks[bi].data.extend_from_slice(data);
        MetaPointerValue::new(bi as i32 + 1, 0)
    }

    /// `AddPointerArray`: array of `MetaPOINTER` values as an `Array_StructurePointer`.
    pub fn add_pointer_array(&mut self, ptrs: &[u64]) -> MetaArray {
        if ptrs.is_empty() {
            return MetaArray::default();
        }
        let d: Vec<u8> = ptrs.iter().flat_map(|v| v.to_le_bytes()).collect();
        let p = self.add_item_array(type_name::POINTER, &d, ptrs.len());
        MetaArray {
            pointer: p.pointer(),
            count1: ptrs.len() as u16,
            count2: ptrs.len() as u16,
            unk1: 0,
        }
    }

    /// `AddItemPointerArrayPtr`: each item becomes its own item, referenced through a pointer array.
    pub fn add_item_pointer_array_ptr(&mut self, name: u32, items: &[Vec<u8>]) -> MetaArray {
        let ptrs: Vec<u64> = items.iter().map(|i| self.add_item_ptr(name, i)).collect();
        self.add_pointer_array(&ptrs)
    }

    /// `AddStructureInfo`: registers a schema from the built-in table (if known).
    pub fn add_structure_info(&mut self, name: u32) {
        if self
            .structure_infos
            .iter()
            .any(|s| s.structure_name_hash == name)
        {
            return;
        }
        if let Some(si) = schema::meta_structure_info(name) {
            self.structure_infos.push(si.clone());
        }
    }

    /// `AddEnumInfo`.
    pub fn add_enum_info(&mut self, name: u32) {
        if self.enum_infos.iter().any(|s| s.enum_name_hash == name) {
            return;
        }
        if let Some(ei) = schema::meta_enum_info(name) {
            self.enum_infos.push(ei.clone());
        }
    }

    /// Register a structure schema taken from elsewhere (a loaded meta), unless one with that
    /// name is already present.
    pub fn add_structure_info_raw(&mut self, si: &MetaStructureInfo) {
        if !self
            .structure_infos
            .iter()
            .any(|s| s.structure_name_hash == si.structure_name_hash)
        {
            self.structure_infos.push(si.clone());
        }
    }

    /// Register an enum schema taken from elsewhere, unless already present.
    pub fn add_enum_info_raw(&mut self, ei: &MetaEnumInfo) {
        if !self
            .enum_infos
            .iter()
            .any(|e| e.enum_name_hash == ei.enum_name_hash)
        {
            self.enum_infos.push(ei.clone());
        }
    }

    /// Number of blocks added so far.
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// `GetMeta`: assemble the [`Meta`] (root block is block 1).
    pub fn get_meta(self, meta_name: &str) -> Meta {
        let data_blocks: Vec<MetaDataBlock> = self
            .blocks
            .into_iter()
            .map(|b| MetaDataBlock {
                structure_name_hash: b.name,
                data_length: b.data.len() as i32,
                data_pointer: 0,
                data: b.data,
            })
            .collect();
        let mut m = Meta::from_parts(
            1,
            self.structure_infos,
            self.enum_infos,
            data_blocks,
            meta_name.to_string(),
        );
        m.unknown_10h = 0x5052_4430;
        m.unknown_14h = 0x0079;
        m
    }
}

/// `MetaPOINTER` value helpers.
pub struct MetaPointerValue;

impl MetaPointerValue {
    /// `MetaPOINTER(blockID, itemOffset)`.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(block_id: i32, offset: i32) -> u64 {
        (((offset as u32) << 12) & 0xFFFF_F000) as u64 + (block_id as u32 & 0xFFF) as u64
    }
}

// ---------------------------------------------------------------------------------------------
// Resource writer
// ---------------------------------------------------------------------------------------------

const BASE: u64 = 0x5000_0000;
const SKIP_SIZE: u64 = 16;
const ALIGN_SIZE: u64 = 16;

struct Blk {
    len: usize,
    pos: u64,
}

fn put(buf: &mut [u8], at: usize, bytes: &[u8]) -> Result<()> {
    let end = at + bytes.len();
    if end > buf.len() {
        return Err(Error::invalid("meta writer: block outside of the buffer"));
    }
    buf[at..end].copy_from_slice(bytes);
    Ok(())
}

/// Serialise a [`Meta`] as a complete RSC7 file (`ResourceBuilder.Build(meta, 2)`): 16 byte
/// header followed by the deflated system data.
pub fn meta_to_resource_bytes(meta: &Meta) -> Result<Vec<u8>> {
    if meta.data_blocks.is_empty() {
        return Err(Error::invalid("meta has no data blocks"));
    }
    // Block list in CodeWalker's traversal order.
    let mut lens: Vec<usize> = Vec::new();
    lens.push(112); // Meta
    let pages_info_idx = lens.len();
    lens.push(16 + 8 * 128); // ResourcePagesInfo, default capacity of 128 pages
    let si_n = meta.structure_infos.len();
    let ei_n = meta.enum_infos.len();
    let db_n = meta.data_blocks.len();
    let si_idx = if si_n > 0 {
        lens.push(si_n * 32);
        Some(lens.len() - 1)
    } else {
        None
    };
    let mut si_entry_idx = Vec::new();
    if si_n > 0 {
        for s in &meta.structure_infos {
            lens.push(s.entries.len() * 16);
            si_entry_idx.push(lens.len() - 1);
        }
    }
    let ei_idx = if ei_n > 0 {
        lens.push(ei_n * 24);
        Some(lens.len() - 1)
    } else {
        None
    };
    let mut ei_entry_idx = Vec::new();
    if ei_n > 0 {
        for e in &meta.enum_infos {
            lens.push(e.entries.len() * 8);
            ei_entry_idx.push(lens.len() - 1);
        }
    }
    lens.push(db_n * 16);
    let db_idx = lens.len() - 1;
    let mut db_data_idx = Vec::new();
    for b in &meta.data_blocks {
        lens.push(b.data.len());
        db_data_idx.push(lens.len() - 1);
    }
    let name_idx = if meta.name.is_empty() {
        None
    } else {
        lens.push(meta.name.len() + 1);
        Some(lens.len() - 1)
    };

    // Naive packing (`AssignPositionsForMeta`).
    let largest = lens.iter().copied().max().unwrap_or(0) as u64;
    let mut page_size: u64 = 0x2000;
    while page_size < largest {
        page_size *= 2;
    }
    let mut blks: Vec<Blk>;
    let page_count;
    loop {
        blks = lens.iter().map(|&len| Blk { len, pos: 0 }).collect();
        let mut pc: u64 = 0;
        let mut cur: u64 = 0;
        for b in blks.iter_mut() {
            let max_space = (pc * page_size).saturating_sub(cur);
            if pc * page_size < cur || max_space < b.len as u64 + SKIP_SIZE {
                pc += 1;
                cur = page_size * (pc - 1);
            }
            b.pos = BASE + cur;
            cur += b.len as u64;
            if !cur.is_multiple_of(ALIGN_SIZE) {
                cur += ALIGN_SIZE - cur % ALIGN_SIZE;
            }
        }
        if pc < 128 {
            page_count = pc;
            break;
        }
        page_size *= 2;
    }
    let sys_flags_val = get_flags_from_blocks(page_count as u32, page_size as u32, 0);
    let sys_size = cw_rpf::flags::get_size_from_flags(sys_flags_val) as usize;
    let mut sys = vec![0u8; sys_size];
    let off = |b: &Blk| (b.pos - BASE) as usize;

    // Meta root block.
    {
        let b = &blks[0];
        let o = off(b);
        let mut hdr = Vec::with_capacity(112);
        hdr.extend_from_slice(&0x405b_c808u32.to_le_bytes()); // FileVFT
        hdr.extend_from_slice(&1u32.to_le_bytes()); // FileUnknown
        hdr.extend_from_slice(&blks[pages_info_idx].pos.to_le_bytes());
        hdr.extend_from_slice(&meta.unknown_10h.to_le_bytes());
        hdr.extend_from_slice(&meta.unknown_14h.to_le_bytes());
        hdr.push(meta.has_encrypted_strings);
        hdr.push(meta.unknown_17h);
        hdr.extend_from_slice(&meta.unknown_18h.to_le_bytes());
        hdr.extend_from_slice(&meta.root_block_index.to_le_bytes());
        hdr.extend_from_slice(&si_idx.map(|i| blks[i].pos).unwrap_or(0).to_le_bytes());
        hdr.extend_from_slice(&ei_idx.map(|i| blks[i].pos).unwrap_or(0).to_le_bytes());
        hdr.extend_from_slice(&blks[db_idx].pos.to_le_bytes());
        hdr.extend_from_slice(&name_idx.map(|i| blks[i].pos).unwrap_or(0).to_le_bytes());
        hdr.extend_from_slice(&0u64.to_le_bytes()); // EncryptedStringsPointer
        hdr.extend_from_slice(&(si_n as i16).to_le_bytes());
        hdr.extend_from_slice(&(ei_n as i16).to_le_bytes());
        hdr.extend_from_slice(&(db_n as i16).to_le_bytes());
        hdr.extend_from_slice(&meta.unknown_4eh.to_le_bytes());
        for v in meta.unknown_50h {
            hdr.extend_from_slice(&v.to_le_bytes());
        }
        debug_assert_eq!(hdr.len(), 112);
        put(&mut sys, o, &hdr)?;
    }
    // Pages info.
    {
        let o = off(&blks[pages_info_idx]);
        let mut p = vec![0u8; 16];
        p[8] = page_count as u8; // SystemPagesCount (graphics pages: 0)
        put(&mut sys, o, &p)?;
    }
    if let Some(i) = si_idx {
        let o = off(&blks[i]);
        for (k, s) in meta.structure_infos.iter().enumerate() {
            let mut d = Vec::with_capacity(32);
            d.extend_from_slice(&s.structure_name_hash.to_le_bytes());
            d.extend_from_slice(&s.structure_key.to_le_bytes());
            d.extend_from_slice(&s.unknown_8h.to_le_bytes());
            d.extend_from_slice(&s.unknown_ch.to_le_bytes());
            d.extend_from_slice(&blks[si_entry_idx[k]].pos.to_le_bytes());
            d.extend_from_slice(&s.structure_size.to_le_bytes());
            d.extend_from_slice(&s.unknown_1ch.to_le_bytes());
            d.extend_from_slice(&(s.entries.len() as i16).to_le_bytes());
            put(&mut sys, o + k * 32, &d)?;
            let eo = off(&blks[si_entry_idx[k]]);
            for (j, e) in s.entries.iter().enumerate() {
                let mut d = Vec::with_capacity(16);
                d.extend_from_slice(&e.entry_name_hash.to_le_bytes());
                d.extend_from_slice(&e.data_offset.to_le_bytes());
                d.push(e.data_type);
                d.push(e.unknown_9h);
                d.extend_from_slice(&e.reference_type_index.to_le_bytes());
                d.extend_from_slice(&e.reference_key.to_le_bytes());
                put(&mut sys, eo + j * 16, &d)?;
            }
        }
    }
    if let Some(i) = ei_idx {
        let o = off(&blks[i]);
        for (k, e) in meta.enum_infos.iter().enumerate() {
            let mut d = Vec::with_capacity(24);
            d.extend_from_slice(&e.enum_name_hash.to_le_bytes());
            d.extend_from_slice(&e.enum_key.to_le_bytes());
            d.extend_from_slice(&blks[ei_entry_idx[k]].pos.to_le_bytes());
            d.extend_from_slice(&(e.entries.len() as i32).to_le_bytes());
            d.extend_from_slice(&e.unknown_14h.to_le_bytes());
            put(&mut sys, o + k * 24, &d)?;
            let eo = off(&blks[ei_entry_idx[k]]);
            for (j, en) in e.entries.iter().enumerate() {
                let mut d = Vec::with_capacity(8);
                d.extend_from_slice(&en.entry_name_hash.to_le_bytes());
                d.extend_from_slice(&en.entry_value.to_le_bytes());
                put(&mut sys, eo + j * 8, &d)?;
            }
        }
    }
    {
        let o = off(&blks[db_idx]);
        for (k, b) in meta.data_blocks.iter().enumerate() {
            let mut d = Vec::with_capacity(16);
            d.extend_from_slice(&b.structure_name_hash.to_le_bytes());
            d.extend_from_slice(&(b.data.len() as i32).to_le_bytes());
            d.extend_from_slice(&blks[db_data_idx[k]].pos.to_le_bytes());
            put(&mut sys, o + k * 16, &d)?;
            put(&mut sys, off(&blks[db_data_idx[k]]), &b.data)?;
        }
    }
    if let Some(i) = name_idx {
        let mut n: Vec<u8> = meta.name.chars().map(|c| c as u32 as u8).collect();
        n.push(0);
        put(&mut sys, off(&blks[i]), &n)?;
    }

    // Header + deflated data (version 2: system version 0, graphics version 2, no graphics pages).
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(&sys)
        .map_err(|e| Error::invalid(format!("deflate failed: {e}")))?;
    let cdata = enc
        .finish()
        .map_err(|e| Error::invalid(format!("deflate failed: {e}")))?;
    let mut out = Vec::with_capacity(16 + cdata.len());
    out.extend_from_slice(&0x3743_5352u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&sys_flags_val.to_le_bytes());
    out.extend_from_slice(&(2u32 << 28).to_le_bytes());
    out.extend_from_slice(&cdata);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::mn;

    #[test]
    fn builder_blocks_and_pointers() {
        let mut mb = MetaBuilder::new();
        mb.ensure_block(mn("CMapData"));
        let s = mb.add_string("hello");
        assert_eq!((s.block_id, s.offset, s.length), (2, 0, 5));
        let s2 = mb.add_string("ab");
        assert_eq!(s2.offset, 6);
        let a = mb.add_hash_array_ptr(&[1, 2, 3]);
        assert_eq!(a.count1, 3);
        assert_eq!(a.data_offset(), 0);
        let it = mb.add_item(mn("CMapData"), &[1u8; 20]);
        assert_eq!((it.block_id, it.offset, it.length), (1, 0, 32));
        mb.add_structure_info(mn("CMapData"));
        let m = mb.get_meta("t");
        assert_eq!(m.data_blocks.len(), 3);
        assert_eq!(m.structure_infos.len(), 1);
        assert_eq!(m.root_block_index, 1);
    }
}
