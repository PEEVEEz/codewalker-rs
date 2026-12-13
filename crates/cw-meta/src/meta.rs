//! RSC7 "meta" resources (resource version 2): `Meta.cs` and the pointer/array helper
//! structs from `MetaTypes.cs`.
//!
//! A [`Meta`] holds structure/enum schemas and a list of data blocks. Pointers inside the
//! data blocks use a 12-bit block id (1-based) and a 20-bit byte offset.

use std::collections::HashMap;

use cw_core::glam::{Vec3, Vec4};
use cw_core::{DataReader, Error, RawResource, Result};
use cw_resource::{ResCursor, ResRead, ResourceFileBase, ResourceReader};

use crate::util::*;

/// Fixed type ids used by CodeWalker for built-in data block types (`MetaTypeName`).
pub mod type_name {
    /// `VECTOR4` block type (padded Vector3 arrays).
    pub const VECTOR4: u32 = 0x33;
    /// `HASH` block type.
    pub const HASH: u32 = 0x4a;
    /// `STRING` block type (string data blocks).
    pub const STRING: u32 = 0x10;
    /// `POINTER` block type (pointer arrays).
    pub const POINTER: u32 = 0x7;
    /// `USHORT` block type.
    pub const USHORT: u32 = 0x13;
    /// `UINT` block type.
    pub const UINT: u32 = 0x15;
    /// Name hash of the entry that describes an array's item type.
    pub const ARRAYINFO: u32 = 0x100;
    /// `BYTE` block type.
    pub const BYTE: u32 = 17;
    /// `FLOAT` block type.
    pub const FLOAT: u32 = 33;
    /// `PsoPOINTER` block type.
    pub const PSO_POINTER: u32 = 12;
}

/// `MetaStructureEntryDataType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MetaStructureEntryDataType {
    Boolean = 0x01,
    SignedByte = 0x10,
    UnsignedByte = 0x11,
    SignedShort = 0x12,
    UnsignedShort = 0x13,
    SignedInt = 0x14,
    UnsignedInt = 0x15,
    Float = 0x21,
    FloatXyz = 0x33,
    FloatXyzw = 0x34,
    ByteEnum = 0x60,
    IntEnum = 0x62,
    ShortFlags = 0x64,
    IntFlags1 = 0x63,
    IntFlags2 = 0x65,
    Hash = 0x4A,
    Array = 0x52,
    ArrayOfChars = 0x40,
    ArrayOfBytes = 0x50,
    DataBlockPointer = 0x59,
    CharPointer = 0x44,
    StructurePointer = 0x07,
    Structure = 0x05,
}

impl MetaStructureEntryDataType {
    /// Convert a raw type byte.
    pub fn from_u8(v: u8) -> Option<Self> {
        use MetaStructureEntryDataType::*;
        Some(match v {
            0x01 => Boolean,
            0x10 => SignedByte,
            0x11 => UnsignedByte,
            0x12 => SignedShort,
            0x13 => UnsignedShort,
            0x14 => SignedInt,
            0x15 => UnsignedInt,
            0x21 => Float,
            0x33 => FloatXyz,
            0x34 => FloatXyzw,
            0x60 => ByteEnum,
            0x62 => IntEnum,
            0x64 => ShortFlags,
            0x63 => IntFlags1,
            0x65 => IntFlags2,
            0x4A => Hash,
            0x52 => Array,
            0x40 => ArrayOfChars,
            0x50 => ArrayOfBytes,
            0x59 => DataBlockPointer,
            0x44 => CharPointer,
            0x07 => StructurePointer,
            0x05 => Structure,
            _ => return None,
        })
    }
}

/// `MetaStructureEntryInfo_s` (16 bytes): one field of a structure.
#[derive(Clone, Copy, Debug, Default)]
pub struct MetaStructureEntryInfo {
    /// Field name hash (`0x100` for an ARRAYINFO helper entry).
    pub entry_name_hash: u32,
    /// Byte offset of the field inside the structure.
    pub data_offset: i32,
    /// Raw data type, see [`MetaStructureEntryDataType`].
    pub data_type: u8,
    pub unknown_9h: u8,
    /// For arrays: index of the ARRAYINFO entry.
    pub reference_type_index: i16,
    /// Structure/enum name hash or fixed array length.
    pub reference_key: u32,
}

impl MetaStructureEntryInfo {
    /// Typed data type, if known.
    pub fn data_type(&self) -> Option<MetaStructureEntryDataType> {
        MetaStructureEntryDataType::from_u8(self.data_type)
    }
}

impl ResRead for MetaStructureEntryInfo {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            entry_name_hash: c.u32()?,
            data_offset: c.i32()?,
            data_type: c.u8()?,
            unknown_9h: c.u8()?,
            reference_type_index: c.i16()?,
            reference_key: c.u32()?,
        })
    }
}

/// `MetaStructureInfo` (32 bytes): schema of one structure.
#[derive(Clone, Debug, Default)]
pub struct MetaStructureInfo {
    pub structure_name_hash: u32,
    pub structure_key: u32,
    pub unknown_8h: u32,
    pub unknown_ch: u32,
    pub entries_pointer: u64,
    pub structure_size: i32,
    pub unknown_1ch: i16,
    pub entries_count: i16,
    pub entries: Vec<MetaStructureEntryInfo>,
}

impl ResRead for MetaStructureInfo {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut s = Self {
            structure_name_hash: c.u32()?,
            structure_key: c.u32()?,
            unknown_8h: c.u32()?,
            unknown_ch: c.u32()?,
            entries_pointer: c.u64()?,
            structure_size: c.i32()?,
            unknown_1ch: c.i16()?,
            entries_count: c.i16()?,
            entries: Vec::new(),
        };
        s.entries =
            c.r.read_array(s.entries_pointer, s.entries_count.max(0) as usize)?;
        Ok(s)
    }
}

/// `MetaEnumEntryInfo_s` (8 bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct MetaEnumEntryInfo {
    pub entry_name_hash: u32,
    pub entry_value: i32,
}

impl ResRead for MetaEnumEntryInfo {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            entry_name_hash: c.u32()?,
            entry_value: c.i32()?,
        })
    }
}

/// `MetaEnumInfo` (24 bytes): schema of one enum / flags type.
#[derive(Clone, Debug, Default)]
pub struct MetaEnumInfo {
    pub enum_name_hash: u32,
    pub enum_key: u32,
    pub entries_pointer: u64,
    pub entries_count: i32,
    pub unknown_14h: i32,
    pub entries: Vec<MetaEnumEntryInfo>,
}

impl ResRead for MetaEnumInfo {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut e = Self {
            enum_name_hash: c.u32()?,
            enum_key: c.u32()?,
            entries_pointer: c.u64()?,
            entries_count: c.i32()?,
            unknown_14h: c.i32()?,
            entries: Vec::new(),
        };
        e.entries =
            c.r.read_array(e.entries_pointer, e.entries_count.max(0) as usize)?;
        Ok(e)
    }
}

/// `MetaDataBlock` (16 bytes) plus its data.
#[derive(Clone, Debug, Default)]
pub struct MetaDataBlock {
    /// Name hash of the structure stored in this block (or a built-in [`type_name`]).
    pub structure_name_hash: u32,
    pub data_length: i32,
    pub data_pointer: u64,
    pub data: Vec<u8>,
}

impl ResRead for MetaDataBlock {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let structure_name_hash = c.u32()?;
        let data_length = c.i32()?;
        let data_pointer = c.u64()?;
        let data = c.r.bytes(data_pointer, data_length.max(0) as usize)?;
        Ok(Self {
            structure_name_hash,
            data_length,
            data_pointer,
            data,
        })
    }
}

/// Pointer to a data item: block id (1-based, 12 bits) + byte offset (20 bits). `MetaPOINTER`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetaPointer {
    pub pointer: u64,
}

impl MetaPointer {
    /// Build from block id and offset.
    pub fn new(block_id: u32, offset: u32) -> Self {
        Self {
            pointer: (((offset as u64) << 12) & 0xFFFF_F000) + (block_id as u64 & 0xFFF),
        }
    }
    /// 1-based data block id.
    pub fn block_id(&self) -> u32 {
        (self.pointer & 0xFFF) as u32
    }
    /// 0-based data block index (`BlockID - 1`, may be negative for a zero id).
    pub fn block_index(&self) -> i32 {
        self.block_id() as i32 - 1
    }
    /// Byte offset inside the block.
    pub fn offset(&self) -> u32 {
        ((self.pointer >> 12) & 0xFFFFF) as u32
    }
}

/// The 16-byte array header used by `Array_Structure`, `Array_StructurePointer`, `Array_uint`,
/// `Array_ushort`, `Array_byte`, `Array_float`, `Array_Vector3` and `CharPointer`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetaArray {
    pub pointer: u64,
    pub count1: u16,
    pub count2: u16,
    pub unk1: u32,
}

/// `Array_Structure`.
pub type ArrayStructure = MetaArray;
/// `Array_StructurePointer`.
pub type ArrayStructurePointer = MetaArray;
/// `Array_uint`.
pub type ArrayUint = MetaArray;
/// `Array_ushort`.
pub type ArrayUshort = MetaArray;
/// `Array_byte`.
pub type ArrayByte = MetaArray;
/// `Array_float`.
pub type ArrayFloat = MetaArray;
/// `Array_Vector3`.
pub type ArrayVector3 = MetaArray;
/// `CharPointer` (pointer into a STRING block + length).
pub type CharPointer = MetaArray;

impl MetaArray {
    /// Read little-endian (Meta resources).
    pub fn read(r: &mut DataReader<'_>) -> Result<Self> {
        Ok(Self {
            pointer: r.u64()?,
            count1: r.u16()?,
            count2: r.u16()?,
            unk1: r.u32()?,
        })
    }
    /// Read a PSO (big-endian) array header: each 32-bit half of the pointer is swapped in place
    /// (`MetaTypes.SwapBytes(ulong)` does not swap the halves).
    pub fn read_be(data: &[u8], off: i64) -> Result<Self> {
        let lo = be_u32(data, off)? as u64;
        let hi = be_u32(data, off + 4)? as u64;
        Ok(Self {
            pointer: lo | (hi << 32),
            count1: be_u16(data, off + 8)?,
            count2: be_u16(data, off + 10)?,
            unk1: be_u32(data, off + 12)?,
        })
    }
    /// Serialise little-endian (16 bytes), as stored in Meta data blocks.
    pub fn to_bytes(&self) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0..8].copy_from_slice(&self.pointer.to_le_bytes());
        b[8..10].copy_from_slice(&self.count1.to_le_bytes());
        b[10..12].copy_from_slice(&self.count2.to_le_bytes());
        b[12..16].copy_from_slice(&self.unk1.to_le_bytes());
        b
    }
    /// Array header for `count` items at `(block_id, offset)` (`Array_Structure(MetaBuilderPointer)`).
    pub fn with_pointer(block_id: u32, offset: u32, count: usize) -> Self {
        Self {
            pointer: ((block_id & 0xFFF) as u64) + (((offset & 0xFFFFF) as u64) << 12),
            count1: count as u16,
            count2: count as u16,
            unk1: 0,
        }
    }
    /// 1-based block id.
    pub fn data_id(&self) -> u32 {
        (self.pointer & 0xFFF) as u32
    }
    /// 0-based block index (wraps for a zero id).
    pub fn data_index(&self) -> u32 {
        ((self.pointer & 0xFFF) as u32).wrapping_sub(1)
    }
    /// Byte offset inside the block.
    pub fn data_offset(&self) -> u32 {
        ((self.pointer >> 12) & 0xFFFFF) as u32
    }
}

impl MetaStruct for MetaArray {
    const SIZE: usize = 16;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        MetaArray::read(r)
    }
}

/// A fixed-layout structure that can be read from a Meta data block (little-endian).
pub trait MetaStruct: Sized {
    /// Structure size in bytes.
    const SIZE: usize;
    /// Read one instance; the reader is positioned at the structure start.
    fn read(r: &mut DataReader<'_>) -> Result<Self>;
}

/// Read a [`MetaStruct`] from `data` at `offset`.
pub fn convert_data<T: MetaStruct>(data: &[u8], offset: usize) -> Result<T> {
    let s = slice_at(data, offset as i64, T::SIZE)?;
    let mut r = DataReader::new(s);
    T::read(&mut r)
}

macro_rules! meta_prim {
    ($t:ty, $n:expr, $m:ident) => {
        impl MetaStruct for $t {
            const SIZE: usize = $n;
            fn read(r: &mut DataReader<'_>) -> Result<Self> {
                r.$m()
            }
        }
    };
}
meta_prim!(u32, 4, u32);
meta_prim!(u16, 2, u16);
meta_prim!(i16, 2, i16);
meta_prim!(f32, 4, f32);
meta_prim!(u8, 1, u8);
meta_prim!(Vec4, 16, vec4);

/// 12-byte Vector3 (`MetaVECTOR3`).
impl MetaStruct for Vec3 {
    const SIZE: usize = 12;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        r.vec3()
    }
}

/// A parsed meta resource: schemas + data blocks.
#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub base: ResourceFileBase,
    pub unknown_10h: i32,
    pub unknown_14h: i16,
    pub has_encrypted_strings: u8,
    pub unknown_17h: u8,
    pub unknown_18h: i32,
    /// 1-based index of the root data block.
    pub root_block_index: i32,
    pub structure_infos_pointer: u64,
    pub enum_infos_pointer: u64,
    pub data_blocks_pointer: u64,
    pub name_pointer: u64,
    pub encrypted_strings_pointer: u64,
    pub structure_infos_count: i16,
    pub enum_infos_count: i16,
    pub data_blocks_count: i16,
    pub unknown_4eh: i16,
    /// `Unknown_50h` .. `Unknown_6Ch`.
    pub unknown_50h: [u32; 8],
    pub structure_infos: Vec<MetaStructureInfo>,
    pub enum_infos: Vec<MetaEnumInfo>,
    pub data_blocks: Vec<MetaDataBlock>,
    pub name: String,
    /// Raw encrypted strings block (not decrypted), if present.
    pub encrypted_strings: Vec<u8>,
    struct_index: HashMap<u32, usize>,
    enum_index: HashMap<u32, usize>,
}

impl ResRead for Meta {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut m = Meta {
            base: c.read()?,
            ..Default::default()
        };
        m.unknown_10h = c.i32()?;
        m.unknown_14h = c.i16()?;
        m.has_encrypted_strings = c.u8()?;
        m.unknown_17h = c.u8()?;
        m.unknown_18h = c.i32()?;
        m.root_block_index = c.i32()?;
        m.structure_infos_pointer = c.u64()?;
        m.enum_infos_pointer = c.u64()?;
        m.data_blocks_pointer = c.u64()?;
        m.name_pointer = c.u64()?;
        m.encrypted_strings_pointer = c.u64()?;
        m.structure_infos_count = c.i16()?;
        m.enum_infos_count = c.i16()?;
        m.data_blocks_count = c.i16()?;
        m.unknown_4eh = c.i16()?;
        for v in &mut m.unknown_50h {
            *v = c.u32()?;
        }
        let r = c.r;
        m.structure_infos = r.read_array(
            m.structure_infos_pointer,
            m.structure_infos_count.max(0) as usize,
        )?;
        m.enum_infos = r.read_array(m.enum_infos_pointer, m.enum_infos_count.max(0) as usize)?;
        m.data_blocks = r.read_array(m.data_blocks_pointer, m.data_blocks_count.max(0) as usize)?;
        m.name = r.string_at(m.name_pointer)?;
        if m.encrypted_strings_pointer != 0 {
            // `MetaEncryptedStringsBlock`: big-endian length followed by the encrypted bytes.
            let mut ec = r.at(m.encrypted_strings_pointer);
            if let Ok(len) = ec.u32()
                && let Ok(b) = ec.bytes(len.swap_bytes() as usize)
            {
                m.encrypted_strings = b.to_vec();
            }
        }
        m.rebuild_index();
        Ok(m)
    }
}

impl Meta {
    /// Parse a meta resource (RSC7 version 2 root block).
    pub fn from_resource(res: &RawResource) -> Result<Meta> {
        let r = ResourceReader::new(res);
        let mut c = r.root();
        Meta::read(&mut c)
    }

    /// Build a Meta from already-parsed parts (rebuilds the lookup indices).
    pub fn from_parts(
        root_block_index: i32,
        structure_infos: Vec<MetaStructureInfo>,
        enum_infos: Vec<MetaEnumInfo>,
        data_blocks: Vec<MetaDataBlock>,
        name: String,
    ) -> Meta {
        let mut m = Meta {
            root_block_index,
            structure_infos,
            enum_infos,
            data_blocks,
            name,
            ..Default::default()
        };
        m.rebuild_index();
        m
    }

    fn rebuild_index(&mut self) {
        self.struct_index = self
            .structure_infos
            .iter()
            .enumerate()
            .map(|(i, s)| (s.structure_name_hash, i))
            .collect();
        self.enum_index = self
            .enum_infos
            .iter()
            .enumerate()
            .map(|(i, s)| (s.enum_name_hash, i))
            .collect();
    }

    /// First data block whose structure name matches (`Meta.FindBlock`).
    pub fn find_block(&self, name: u32) -> Option<&MetaDataBlock> {
        self.data_blocks
            .iter()
            .find(|b| b.structure_name_hash == name)
    }

    /// Root data block (`GetRootBlock`).
    pub fn root_block(&self) -> Option<&MetaDataBlock> {
        self.block(self.root_block_index)
    }

    /// Data block by 1-based id (`GetBlock`).
    pub fn block(&self, id: i32) -> Option<&MetaDataBlock> {
        let ind = id.checked_sub(1)?;
        if ind < 0 {
            return None;
        }
        self.data_blocks.get(ind as usize)
    }

    /// Structure schema by name hash.
    pub fn structure_info(&self, name: u32) -> Option<&MetaStructureInfo> {
        self.struct_index
            .get(&name)
            .map(|&i| &self.structure_infos[i])
    }

    /// Enum schema by name hash.
    pub fn enum_info(&self, name: u32) -> Option<&MetaEnumInfo> {
        self.enum_index.get(&name).map(|&i| &self.enum_infos[i])
    }

    /// First block with this structure name, read as `T` (`MetaTypes.GetTypedData`).
    pub fn typed_data<T: MetaStruct>(&self, name: u32) -> Result<T> {
        let b = self.find_block(name).ok_or_else(|| {
            Error::invalid(format!(
                "couldn't find {} block",
                crate::names::hash_string_name(name)
            ))
        })?;
        convert_data(&b.data, 0)
    }

    /// Read a `T` at a [`MetaPointer`] (`MetaTypes.GetData`); `None` if out of range.
    pub fn data_at<T: MetaStruct>(&self, ptr: MetaPointer) -> Option<T> {
        let block = self.block(ptr.block_id() as i32)?;
        convert_data(&block.data, ptr.offset() as usize).ok()
    }

    /// `MetaTypes.GetPointerArray`.
    pub fn pointer_array(&self, arr: &MetaArray) -> Option<Vec<MetaPointer>> {
        let count = arr.count1 as usize;
        if count == 0 {
            return None;
        }
        let ptroffset = arr.data_offset() as usize;
        let block = self.block(arr.data_id() as i32)?;
        if block.structure_name_hash != type_name::POINTER {
            return None;
        }
        let mut out = vec![MetaPointer::default(); count];
        for (i, o) in out.iter_mut().enumerate() {
            let off = ptroffset + i * 8;
            if off >= block.data.len() {
                break;
            }
            *o = MetaPointer {
                pointer: le_u64(&block.data, off as i64).ok()?,
            };
        }
        Some(out)
    }

    /// `MetaTypes.ConvertDataArray<T>(meta, name, array)`: read `count1` items starting at the
    /// array pointer, continuing into following blocks of the same type. `None` on mismatch.
    pub fn convert_data_array<T: MetaStruct>(&self, name: u32, arr: &MetaArray) -> Option<Vec<T>> {
        self.convert_data_array_raw(name, arr.pointer, arr.count1 as u32)
    }

    /// Same as [`Self::convert_data_array`] with an explicit pointer and count.
    pub fn convert_data_array_raw<T: MetaStruct>(
        &self,
        name: u32,
        pointer: u64,
        count: u32,
    ) -> Option<Vec<T>> {
        if count == 0 {
            return None;
        }
        let itemsize = T::SIZE;
        let mut ptrindex = ((pointer & 0xFFF) as u32).wrapping_sub(1) as usize;
        let ptroffset = ((pointer >> 12) & 0xFFFFF) as usize;
        let mut block = self.data_blocks.get(ptrindex)?;
        if block.structure_name_hash != name {
            return None;
        }
        let mut itemoffset = ptroffset / itemsize;
        let mut items = Vec::with_capacity(count as usize);
        let mut left = count as usize;
        loop {
            let blockcount = block.data_length.max(0) as usize / itemsize;
            let itemcount = blockcount.saturating_sub(itemoffset).min(left);
            for i in 0..itemcount {
                items.push(convert_data::<T>(&block.data, (itemoffset + i) * itemsize).ok()?);
            }
            itemoffset = 0;
            left -= itemcount;
            if left == 0 {
                return Some(items);
            }
            ptrindex += 1;
            block = self.data_blocks.get(ptrindex)?;
            if block.structure_name_hash != name {
                return None;
            }
        }
    }

    /// `MetaTypes.ConvertDataArray<T>(meta, name, Array_StructurePointer)`: read the items of a
    /// pointer array whose targets are all blocks of structure `name`. `None` on any type
    /// mismatch, a missing pointer block or too few pointers.
    pub fn convert_pointer_data_array<T: MetaStruct>(
        &self,
        name: u32,
        arr: &MetaArray,
    ) -> Option<Vec<T>> {
        let count = arr.count1 as usize;
        if count == 0 {
            return None;
        }
        let ptrs = self.pointer_array(arr)?;
        if ptrs.len() < count {
            return None;
        }
        let mut items = Vec::with_capacity(count);
        for p in ptrs.iter().take(count) {
            let Some(block) = self.block(p.block_id() as i32) else {
                items.push(T::read(&mut DataReader::new(&vec![0u8; T::SIZE])).ok()?);
                continue;
            };
            if block.structure_name_hash != name {
                return None;
            }
            let off = p.offset() as usize;
            if off >= block.data.len() {
                items.push(T::read(&mut DataReader::new(&vec![0u8; T::SIZE])).ok()?);
                continue;
            }
            items.push(convert_data::<T>(&block.data, off).ok()?);
        }
        Some(items)
    }

    /// `MetaTypes.GetTypedPointerArray`: read the items of a pointer array that point to blocks
    /// of structure `name`; other types are skipped.
    pub fn typed_pointer_array<T: MetaStruct>(&self, name: u32, ptrs: &[MetaPointer]) -> Vec<T> {
        let mut list = Vec::new();
        for p in ptrs {
            let bi = p.block_index();
            if bi < 0 {
                continue;
            }
            let Some(block) = self.data_blocks.get(bi as usize) else {
                continue;
            };
            if block.structure_name_hash != name {
                continue;
            }
            let off = p.offset() as usize;
            if off + T::SIZE > block.data.len() {
                continue;
            }
            if let Ok(v) = convert_data::<T>(&block.data, off) {
                list.push(v);
            }
        }
        list
    }

    /// `GetUintArray`.
    pub fn uint_array(&self, arr: &MetaArray) -> Option<Vec<u32>> {
        self.convert_data_array(type_name::UINT, arr)
    }
    /// `GetHashArray` (raw hash values).
    pub fn hash_array(&self, arr: &MetaArray) -> Option<Vec<u32>> {
        self.convert_data_array(type_name::HASH, arr)
    }
    /// `GetUshortArray`.
    pub fn ushort_array(&self, arr: &MetaArray) -> Option<Vec<u16>> {
        self.convert_data_array(type_name::USHORT, arr)
    }
    /// `GetFloatArray`.
    pub fn float_array(&self, arr: &MetaArray) -> Option<Vec<f32>> {
        self.convert_data_array(type_name::FLOAT, arr)
    }
    /// `GetPaddedVector3Array` (Vector4 items).
    pub fn padded_vector3_array(&self, arr: &MetaArray) -> Option<Vec<Vec4>> {
        self.convert_data_array(type_name::VECTOR4, arr)
    }
    /// `GetByteArray(Meta, Array_byte)`.
    pub fn byte_array(&self, arr: &MetaArray) -> Option<Vec<u8>> {
        self.byte_array_at(arr.data_index(), arr.data_offset(), arr.count1 as u32)
    }
    /// `GetByteArray(Meta, DataBlockPointer, count)`.
    pub fn byte_array_at(&self, block_index: u32, offset: u32, count: u32) -> Option<Vec<u8>> {
        let block = self.data_blocks.get(block_index as usize)?;
        let end = offset as usize + count as usize;
        if end > block.data.len() {
            return None;
        }
        Some(block.data[offset as usize..end].to_vec())
    }

    /// `MetaTypes.GetString(meta, CharPointer)`.
    pub fn string(&self, ptr: &CharPointer) -> Option<String> {
        let block = self.data_blocks.get(ptr.data_index() as usize)?;
        if block.structure_name_hash != type_name::STRING {
            return None;
        }
        let off = ptr.data_offset() as usize;
        let len = ptr.count1 as usize;
        if off + len >= block.data_length.max(0) as usize {
            return None;
        }
        let b = block.data.get(off..off + len)?;
        Some(b.iter().map(|&c| c as char).collect())
    }

    /// `MetaTypes.GetStrings`: split the consecutive STRING data blocks into strings.
    pub fn strings(&self) -> Option<Vec<String>> {
        let start = self
            .data_blocks
            .iter()
            .position(|b| b.structure_name_hash == type_name::STRING)?;
        let mut strings: Vec<String> = Vec::new();
        for block in &self.data_blocks[start..] {
            if block.structure_name_hash != type_name::STRING {
                break;
            }
            let data = &block.data;
            if data.is_empty() {
                continue;
            }
            let mut startindex;
            let mut endindex = 0usize;
            for (b, &v) in data.iter().enumerate() {
                if v == 0 {
                    startindex = endindex;
                    endindex = b;
                    if endindex > startindex {
                        strings.push(
                            data[startindex..endindex]
                                .iter()
                                .map(|&c| c as char)
                                .collect(),
                        );
                        endindex += 1;
                    }
                }
            }
            if endindex != data.len() - 1 {
                startindex = endindex;
                endindex = data.len() - 1;
                if endindex > startindex {
                    strings.push(
                        data[startindex..endindex]
                            .iter()
                            .map(|&c| c as char)
                            .collect(),
                    );
                }
            }
        }
        if strings.is_empty() {
            None
        } else {
            Some(strings)
        }
    }

    /// Name hashes and pointers of the extension structures referenced by an
    /// `Array_StructurePointer` (content is not decoded).
    pub fn extension_refs(&self, arr: &MetaArray) -> Vec<ExtensionRef> {
        let mut out = Vec::new();
        if let Some(ptrs) = self.pointer_array(arr) {
            for p in ptrs {
                let name = self
                    .block(p.block_id() as i32)
                    .map(|b| b.structure_name_hash)
                    .unwrap_or(0);
                out.push(ExtensionRef {
                    name_hash: name,
                    pointer: p,
                });
            }
        }
        out
    }
}

/// Reference to an extension structure (`CExtensionDef*`) inside a meta.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExtensionRef {
    /// Structure name hash of the extension (e.g. `CExtensionDefDoor`).
    pub name_hash: u32,
    /// Location of the extension data.
    pub pointer: MetaPointer,
}

// ---------------------------------------------------------------------------------------------
// Generic structure reader
// ---------------------------------------------------------------------------------------------

/// A decoded structure field value.
#[derive(Clone, Debug, PartialEq)]
pub enum MetaValue {
    Bool(bool),
    SByte(i8),
    UByte(u8),
    SShort(i16),
    UShort(u16),
    SInt(i32),
    UInt(u32),
    Float(f32),
    Float3(Vec3),
    Float4(Vec4),
    Hash(u32),
    /// Enum value with the resolved entry name hash, when known.
    Enum {
        value: i32,
        name_hash: Option<u32>,
    },
    /// Flags value with the name hashes of all set entries.
    Flags {
        value: i32,
        names: Vec<u32>,
    },
    /// `ArrayOfChars` / `CharPointer`.
    Text(String),
    /// `ArrayOfBytes` (raw) or `DataBlockPointer` data.
    Bytes(Vec<u8>),
    Structure(MetaStructureValue),
    /// Array of structures (inline or through pointers).
    StructureArray(Vec<MetaStructureValue>),
    UIntArray(Vec<u32>),
    UShortArray(Vec<u16>),
    ByteArray(Vec<u8>),
    FloatArray(Vec<f32>),
    /// Vector3 arrays (stored as padded Vector4).
    Float3Array(Vec<Vec4>),
    HashArray(Vec<u32>),
    /// Unsupported or unreadable entry (raw data type).
    Unsupported(u8),
}

/// A decoded structure instance.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MetaStructureValue {
    /// Structure name hash.
    pub name_hash: u32,
    /// Fields in schema order.
    pub fields: Vec<(u32, MetaValue)>,
}

impl MetaStructureValue {
    /// Field by name hash.
    pub fn get(&self, name_hash: u32) -> Option<&MetaValue> {
        self.fields
            .iter()
            .find(|(n, _)| *n == name_hash)
            .map(|(_, v)| v)
    }
}

impl Meta {
    /// Read a structure instance at `(block_id, offset)` following its [`MetaStructureInfo`].
    /// `struct_name` overrides the block's structure name (use `0` for the block's own).
    pub fn read_structure(
        &self,
        block_id: i32,
        offset: usize,
        struct_name: u32,
    ) -> Result<MetaStructureValue> {
        let block = self
            .block(block_id)
            .ok_or_else(|| Error::invalid(format!("couldn't find block {block_id}")))?;
        let name = if struct_name == 0 {
            block.structure_name_hash
        } else {
            struct_name
        };
        let info = self.structure_info(name).ok_or_else(|| {
            Error::invalid(format!(
                "couldn't find structure info {}",
                crate::names::hash_string_name(name)
            ))
        })?;
        let data = &block.data[..];
        let mut fields = Vec::new();
        let mut arr_entry = MetaStructureEntryInfo::default();
        for entry in &info.entries {
            if entry.entry_name_hash == type_name::ARRAYINFO {
                arr_entry = *entry;
                continue;
            }
            let eoff = offset as i64 + entry.data_offset as i64;
            let v = self
                .read_entry(block_id, data, eoff, entry, &arr_entry)
                .unwrap_or(MetaValue::Unsupported(entry.data_type));
            fields.push((entry.entry_name_hash, v));
        }
        Ok(MetaStructureValue {
            name_hash: name,
            fields,
        })
    }

    fn enum_value(&self, entry: &MetaStructureEntryInfo, value: i32, flags: bool) -> MetaValue {
        let info = self.enum_info(entry.reference_key);
        if flags {
            let mut names = Vec::new();
            if let Some(ei) = info {
                for ev in &ei.entries {
                    let m = 1i32.checked_shl(ev.entry_value as u32).unwrap_or(0);
                    if value & m > 0 {
                        names.push(ev.entry_name_hash);
                    }
                }
            }
            MetaValue::Flags { value, names }
        } else {
            let name_hash = info.and_then(|ei| {
                ei.entries
                    .iter()
                    .find(|e| e.entry_value == value)
                    .map(|e| e.entry_name_hash)
            });
            MetaValue::Enum { value, name_hash }
        }
    }

    fn read_entry(
        &self,
        block_id: i32,
        data: &[u8],
        eoff: i64,
        entry: &MetaStructureEntryInfo,
        arr_entry: &MetaStructureEntryInfo,
    ) -> Result<MetaValue> {
        use MetaStructureEntryDataType as T;
        let Some(t) = entry.data_type() else {
            return Ok(MetaValue::Unsupported(entry.data_type));
        };
        Ok(match t {
            T::Boolean => MetaValue::Bool(byte_at(data, eoff)? != 0),
            T::SignedByte => MetaValue::SByte(byte_at(data, eoff)? as i8),
            T::UnsignedByte => MetaValue::UByte(byte_at(data, eoff)?),
            T::SignedShort => MetaValue::SShort(le_i16(data, eoff)?),
            T::UnsignedShort => MetaValue::UShort(le_u16(data, eoff)?),
            T::SignedInt => MetaValue::SInt(le_i32(data, eoff)?),
            T::UnsignedInt => MetaValue::UInt(le_u32(data, eoff)?),
            T::Float => MetaValue::Float(le_f32(data, eoff)?),
            T::FloatXyz => MetaValue::Float3(Vec3::new(
                le_f32(data, eoff)?,
                le_f32(data, eoff + 4)?,
                le_f32(data, eoff + 8)?,
            )),
            T::FloatXyzw => MetaValue::Float4(Vec4::new(
                le_f32(data, eoff)?,
                le_f32(data, eoff + 4)?,
                le_f32(data, eoff + 8)?,
                le_f32(data, eoff + 12)?,
            )),
            T::Hash => MetaValue::Hash(le_u32(data, eoff)?),
            T::ByteEnum => MetaValue::UByte(byte_at(data, eoff)?),
            T::IntEnum => self.enum_value(entry, le_i32(data, eoff)?, false),
            T::IntFlags1 | T::IntFlags2 => self.enum_value(entry, le_i32(data, eoff)?, true),
            T::ShortFlags => self.enum_value(entry, le_i16(data, eoff)? as i32, false),
            T::ArrayOfChars => {
                let mut s = String::new();
                for n in 0..entry.reference_key as i64 {
                    match byte_at(data, eoff + n) {
                        Ok(0) | Err(_) => break,
                        Ok(b) => s.push(b as char),
                    }
                }
                MetaValue::Text(s)
            }
            T::ArrayOfBytes => {
                MetaValue::Bytes(slice_at(data, eoff, entry.reference_key as usize)?.to_vec())
            }
            T::CharPointer => {
                let cp = MetaArray::read(&mut DataReader::new(slice_at(data, eoff, 16)?))?;
                MetaValue::Text(self.string(&cp).unwrap_or_default())
            }
            T::DataBlockPointer => {
                let ptr = le_u64(data, eoff)?;
                let id = (ptr & 0xFFF) as i32;
                MetaValue::Bytes(self.block(id).map(|b| b.data.clone()).unwrap_or_default())
            }
            T::Structure => MetaValue::Structure(self.read_structure(
                block_id,
                eoff.max(0) as usize,
                entry.reference_key,
            )?),
            T::StructurePointer => MetaValue::Unsupported(entry.data_type),
            T::Array => self.read_array_entry(data, eoff, arr_entry)?,
        })
    }

    fn read_array_entry(
        &self,
        data: &[u8],
        eoff: i64,
        arr_entry: &MetaStructureEntryInfo,
    ) -> Result<MetaValue> {
        use MetaStructureEntryDataType as T;
        let arr = MetaArray::read(&mut DataReader::new(slice_at(data, eoff, 16)?))?;
        let Some(t) = arr_entry.data_type() else {
            return Ok(MetaValue::Unsupported(arr_entry.data_type));
        };
        Ok(match t {
            T::Structure => {
                let mut out = Vec::new();
                let size = self
                    .structure_info(arr_entry.reference_key)
                    .map(|a| a.structure_size.max(0) as usize);
                let mut bid = arr.data_id() as i32;
                let mut aoff = arr.data_offset() as usize;
                for n in 0..arr.count1 {
                    out.push(self.read_structure(bid, aoff, arr_entry.reference_key)?);
                    aoff += size.unwrap_or(0);
                    if n + 1 < arr.count1
                        && let Some(b) = self.block(bid)
                        && aoff >= b.data_length.max(0) as usize
                    {
                        aoff = 0;
                        bid += 1;
                    }
                }
                MetaValue::StructureArray(out)
            }
            T::StructurePointer => {
                let mut out = Vec::new();
                for p in self.pointer_array(&arr).unwrap_or_default() {
                    out.push(self.read_structure(p.block_id() as i32, p.offset() as usize, 0)?);
                }
                MetaValue::StructureArray(out)
            }
            T::UnsignedInt => MetaValue::UIntArray(self.uint_array(&arr).unwrap_or_default()),
            T::UnsignedShort => MetaValue::UShortArray(self.ushort_array(&arr).unwrap_or_default()),
            T::UnsignedByte => MetaValue::ByteArray(self.byte_array(&arr).unwrap_or_default()),
            T::Float => MetaValue::FloatArray(self.float_array(&arr).unwrap_or_default()),
            T::FloatXyz => {
                MetaValue::Float3Array(self.padded_vector3_array(&arr).unwrap_or_default())
            }
            T::Hash => MetaValue::HashArray(self.hash_array(&arr).unwrap_or_default()),
            _ => MetaValue::Unsupported(arr_entry.data_type),
        })
    }
}
