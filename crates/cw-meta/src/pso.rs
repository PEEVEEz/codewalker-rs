//! PSO files (`Pso.cs`): big-endian "PSIN/PMAP/PSCH/STRF/STRS/STRE/PSIG/CHKS" sections with an
//! embedded schema.

use cw_core::{DataReader, Endian, Error, JenkIndex, Result};

use crate::meta::MetaArray;
use crate::util::*;

/// Section identifiers (`PsoSection`).
pub mod section {
    pub const PSIN: u32 = 0x5053494E;
    pub const PMAP: u32 = 0x504D4150;
    pub const PSCH: u32 = 0x50534348;
    pub const PSIG: u32 = 0x50534947;
    pub const STRF: u32 = 0x53545246;
    pub const STRS: u32 = 0x53545253;
    pub const STRE: u32 = 0x53545245;
    pub const CHKS: u32 = 0x43484B53;
}

/// `PsoDataType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PsoDataType {
    Bool = 0x00,
    SByte = 0x01,
    UByte = 0x02,
    SShort = 0x03,
    UShort = 0x04,
    SInt = 0x05,
    UInt = 0x06,
    Float = 0x07,
    Float2 = 0x08,
    Float3 = 0x09,
    Float4 = 0x0a,
    String = 0x0b,
    Structure = 0x0c,
    Array = 0x0d,
    Enum = 0x0e,
    Flags = 0x0f,
    Map = 0x10,
    Float3a = 0x14,
    Float4a = 0x15,
    HFloat = 0x1e,
    Long = 0x20,
}

impl PsoDataType {
    /// Convert a raw type byte.
    pub fn from_u8(v: u8) -> Option<Self> {
        use PsoDataType::*;
        Some(match v {
            0x00 => Bool,
            0x01 => SByte,
            0x02 => UByte,
            0x03 => SShort,
            0x04 => UShort,
            0x05 => SInt,
            0x06 => UInt,
            0x07 => Float,
            0x08 => Float2,
            0x09 => Float3,
            0x0a => Float4,
            0x0b => String,
            0x0c => Structure,
            0x0d => Array,
            0x0e => Enum,
            0x0f => Flags,
            0x10 => Map,
            0x14 => Float3a,
            0x15 => Float4a,
            0x1e => HFloat,
            0x20 => Long,
            _ => return None,
        })
    }
}

/// `PsoDataSection` (PSIN). `data` holds the whole section including its 8-byte header; all
/// offsets in the data map are relative to it.
#[derive(Clone, Debug, Default)]
pub struct PsoDataSection {
    pub ident: u32,
    pub length: i32,
    pub data: Vec<u8>,
}

/// `PsoDataMappingEntry` (16 bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct PsoDataMappingEntry {
    pub name_hash: u32,
    pub offset: i32,
    pub unknown_8h: i32,
    pub length: i32,
}

/// `PsoDataMapSection` (PMAP).
#[derive(Clone, Debug, Default)]
pub struct PsoDataMapSection {
    pub ident: i32,
    pub length: i32,
    /// 1-based id of the root block.
    pub root_id: i32,
    pub entries_count: i16,
    pub unknown_eh: i16,
    pub entries: Vec<PsoDataMappingEntry>,
}

/// `PsoElementIndexInfo`: schema index entry.
#[derive(Clone, Copy, Debug, Default)]
pub struct PsoElementIndexInfo {
    pub name_hash: u32,
    pub offset: i32,
}

/// `PsoStructureEntryInfo` (12 bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct PsoStructureEntryInfo {
    pub entry_name_hash: u32,
    /// Raw data type, see [`PsoDataType`].
    pub type_: u8,
    /// Sub type (`Unk_5h`).
    pub unk_5h: u8,
    pub data_offset: u16,
    /// For arrays: entry index with type; for structures/enums: name hash.
    pub reference_key: u32,
}

impl PsoStructureEntryInfo {
    /// Typed data type, if known.
    pub fn data_type(&self) -> Option<PsoDataType> {
        PsoDataType::from_u8(self.type_)
    }
}

/// `PsoStructureInfo`.
#[derive(Clone, Debug, Default)]
pub struct PsoStructureInfo {
    pub index_info: PsoElementIndexInfo,
    pub type_: u8,
    pub entries_count: i16,
    pub unk: u8,
    pub structure_length: i32,
    pub unk_ch: u32,
    pub entries: Vec<PsoStructureEntryInfo>,
}

impl PsoStructureInfo {
    /// Entry by name hash.
    pub fn find_entry(&self, name: u32) -> Option<&PsoStructureEntryInfo> {
        self.entries.iter().find(|e| e.entry_name_hash == name)
    }
    /// Entry by index.
    pub fn entry(&self, id: i32) -> Option<&PsoStructureEntryInfo> {
        if id < 0 {
            None
        } else {
            self.entries.get(id as usize)
        }
    }
}

/// `PsoEnumEntryInfo`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PsoEnumEntryInfo {
    pub entry_name_hash: u32,
    pub entry_key: i32,
}

/// `PsoEnumInfo`.
#[derive(Clone, Debug, Default)]
pub struct PsoEnumInfo {
    pub index_info: PsoElementIndexInfo,
    pub type_: u8,
    pub entries_count: i32,
    pub entries: Vec<PsoEnumEntryInfo>,
}

impl PsoEnumInfo {
    /// Entry by value.
    pub fn find_entry(&self, val: i32) -> Option<&PsoEnumEntryInfo> {
        self.entries.iter().find(|e| e.entry_key == val)
    }
    /// Entry by name hash.
    pub fn find_entry_by_name(&self, name: u32) -> Option<&PsoEnumEntryInfo> {
        self.entries.iter().find(|e| e.entry_name_hash == name)
    }
}

/// A schema element: structure or enum.
#[derive(Clone, Debug)]
pub enum PsoElementInfo {
    Structure(PsoStructureInfo),
    Enum(PsoEnumInfo),
}

/// `PsoSchemaSection` (PSCH).
#[derive(Clone, Debug, Default)]
pub struct PsoSchemaSection {
    pub ident: i32,
    pub length: i32,
    pub count: u32,
    pub entries_idx: Vec<PsoElementIndexInfo>,
    pub entries: Vec<PsoElementInfo>,
}

/// STRF / STRS string table section.
#[derive(Clone, Debug, Default)]
pub struct PsoStringsSection {
    pub ident: i32,
    pub length: i32,
    pub strings: Vec<String>,
}

/// STRE / PSIG raw sections.
#[derive(Clone, Debug, Default)]
pub struct PsoRawSection {
    pub ident: i32,
    pub length: i32,
    pub data: Vec<u8>,
}

/// CHKS section.
#[derive(Clone, Debug, Default)]
pub struct PsoChksSection {
    pub ident: i32,
    pub length: i32,
    pub file_size: u32,
    pub checksum: u32,
    pub unk0: u32,
}

/// A parsed PSO file.
#[derive(Clone, Debug, Default)]
pub struct PsoFile {
    pub data_section: Option<PsoDataSection>,
    pub data_map_section: Option<PsoDataMapSection>,
    pub schema_section: Option<PsoSchemaSection>,
    pub strf_section: Option<PsoStringsSection>,
    pub strs_section: Option<PsoStringsSection>,
    pub psig_section: Option<PsoRawSection>,
    pub stre_section: Option<PsoRawSection>,
    pub chks_section: Option<PsoChksSection>,
}

/// `PsoPOINTER`: block id (12 bits, 1-based) + byte offset (20 bits).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PsoPointer {
    pub pointer: u64,
}

impl PsoPointer {
    /// 1-based block id.
    pub fn block_id(&self) -> u16 {
        (self.pointer & 0xFFF) as u16
    }
    /// Byte offset inside the block.
    pub fn item_offset(&self) -> u32 {
        ((self.pointer >> 12) & 0xFFFFF) as u32
    }
    /// Read from big-endian data: each 32-bit half is swapped in place.
    pub fn read_be(data: &[u8], off: i64) -> Result<Self> {
        let lo = be_u32(data, off)? as u64;
        let hi = be_u32(data, off + 4)? as u64;
        Ok(Self {
            pointer: lo | (hi << 32),
        })
    }
}

impl PsoFile {
    /// True when `data` starts with the `PSIN` identifier.
    pub fn is_pso(data: &[u8]) -> bool {
        data.len() >= 4 && u32::from_be_bytes([data[0], data[1], data[2], data[3]]) == section::PSIN
    }

    /// Parse a PSO file from its bytes.
    pub fn from_bytes(data: &[u8]) -> Result<PsoFile> {
        let mut pso = PsoFile::default();
        let mut r = DataReader::with_endian(data, Endian::Big);
        while r.position() < r.len() {
            let ident = r.u32()?;
            let length = r.i32()?;
            r.set_position(r.position() - 8);
            if length < 8 {
                return Err(Error::invalid(format!(
                    "PSO section {ident:#x} has invalid length {length}"
                )));
            }
            let sec = r.bytes(length as usize)?;
            let mut sr = DataReader::with_endian(sec, Endian::Big);
            match ident {
                section::PSIN => {
                    pso.data_section = Some(PsoDataSection {
                        ident,
                        length,
                        data: sec.to_vec(),
                    })
                }
                section::PMAP => pso.data_map_section = Some(read_data_map(&mut sr)?),
                section::PSCH => pso.schema_section = Some(read_schema(&mut sr)?),
                section::STRF => pso.strf_section = Some(read_strings(&mut sr)?),
                section::STRS => pso.strs_section = Some(read_strings(&mut sr)?),
                section::STRE => pso.stre_section = Some(read_raw(&mut sr)?),
                section::PSIG => pso.psig_section = Some(read_raw(&mut sr)?),
                section::CHKS => {
                    let mut c = PsoChksSection {
                        ident: sr.i32()?,
                        length: sr.i32()?,
                        unk0: 0x79707070,
                        ..Default::default()
                    };
                    if c.length == 20 {
                        c.file_size = sr.u32()?;
                        c.checksum = sr.u32()?;
                        c.unk0 = sr.u32()?;
                    }
                    pso.chks_section = Some(c);
                }
                _ => {}
            }
        }
        Ok(pso)
    }

    /// Data map entry by 1-based block id (`GetBlock`).
    pub fn block(&self, id: i32) -> Option<&PsoDataMappingEntry> {
        let map = self.data_map_section.as_ref()?;
        let ind = id.checked_sub(1)?;
        if ind < 0 {
            return None;
        }
        map.entries.get(ind as usize)
    }

    /// The raw data section bytes (offsets in the data map index into this).
    pub fn data(&self) -> &[u8] {
        self.data_section
            .as_ref()
            .map(|d| d.data.as_slice())
            .unwrap_or(&[])
    }

    /// Root block entry (`RootId`).
    pub fn root_block(&self) -> Option<&PsoDataMappingEntry> {
        self.block(self.data_map_section.as_ref()?.root_id)
    }

    /// Absolute data offset for an array/pointer (`entries[PointerDataIndex].Offset + PointerDataOffset`).
    pub fn array_data_offset(&self, arr: &MetaArray) -> Option<usize> {
        if arr.count1 == 0 || arr.pointer == 0 {
            return None;
        }
        let entry = self.block(arr.data_id() as i32)?;
        Some(entry.offset as usize + arr.data_offset() as usize)
    }

    fn array_data_offset_checked(&self, arr: &MetaArray) -> Option<usize> {
        let id = arr.data_id();
        let map = self.data_map_section.as_ref()?;
        if id == 0 || id as i32 > map.entries_count as i32 {
            return None;
        }
        Some(map.entries.get(id as usize - 1)?.offset as usize + arr.data_offset() as usize)
    }

    /// `PsoTypes.GetUintArray` (byte-swapped).
    pub fn uint_array(&self, arr: &MetaArray) -> Option<Vec<u32>> {
        let off = self.array_data_offset_checked(arr)?;
        let data = self.data();
        (0..arr.count1 as usize)
            .map(|i| be_u32(data, (off + i * 4) as i64).ok())
            .collect()
    }

    /// `PsoTypes.GetHashArray` (byte-swapped hash values).
    pub fn hash_array(&self, arr: &MetaArray) -> Option<Vec<u32>> {
        self.uint_array(arr)
    }

    /// `PsoTypes.GetFloatArray` (byte-swapped).
    pub fn float_array(&self, arr: &MetaArray) -> Option<Vec<f32>> {
        let off = self.array_data_offset_checked(arr)?;
        let data = self.data();
        (0..arr.count1 as usize)
            .map(|i| be_f32(data, (off + i * 4) as i64).ok())
            .collect()
    }

    /// `PsoTypes.GetUShortArray` (byte-swapped).
    pub fn ushort_array(&self, arr: &MetaArray) -> Option<Vec<u16>> {
        let off = self.array_data_offset_checked(arr)?;
        let data = self.data();
        (0..arr.count1 as usize)
            .map(|i| be_u16(data, (off + i * 2) as i64).ok())
            .collect()
    }

    /// `PsoTypes.GetPointerArray`: pointers of an `Array_StructurePointer`.
    pub fn pointer_array(&self, arr: &MetaArray) -> Option<Vec<PsoPointer>> {
        let count = arr.count1 as usize;
        if count == 0 {
            return None;
        }
        let map = self.data_map_section.as_ref()?;
        let idx = arr.data_index() as usize;
        let block = map.entries.get(idx)?;
        if idx >= map.entries_count.max(0) as usize
            || block.name_hash != crate::meta::type_name::PSO_POINTER
        {
            return None;
        }
        let off = block.offset as i64 + arr.data_offset() as i64;
        let data = self.data();
        (0..count)
            .map(|i| PsoPointer::read_be(data, off + i as i64 * 8).ok())
            .collect()
    }

    /// `PsoTypes.GetString(pso, CharPointer)`.
    pub fn string_char_pointer(&self, ptr: &MetaArray) -> Option<String> {
        if ptr.count1 == 0 {
            return None;
        }
        let block = self.block(ptr.data_id() as i32)?;
        let mut length = ptr.count1 as usize;
        if ptr.count2 != 0 {
            length = length.min(ptr.count2 as usize);
        }
        let offset = ptr.data_offset() as usize;
        if offset + length >= block.length.max(0) as usize {
            return None;
        }
        let o = block.offset as usize + offset;
        let b = self.data().get(o..o + length)?;
        Some(b.iter().map(|&c| c as char).collect())
    }

    /// `PsoTypes.GetString(pso, DataBlockPointer)`: null-terminated string at the pointer.
    pub fn string_data_pointer(&self, pointer: u64) -> Option<String> {
        let id = (pointer & 0xFFF) as i32;
        let offset = ((pointer >> 12) & 0xFFFFF) as usize;
        let block = self.block(id)?;
        let data = self.data();
        let start = block.offset as usize + offset;
        let rest = data.get(start..)?;
        let end = rest.iter().position(|&b| b == 0)?;
        Some(rest[..end].iter().map(|&c| c as char).collect())
    }
}

fn read_data_map(r: &mut DataReader<'_>) -> Result<PsoDataMapSection> {
    let mut m = PsoDataMapSection {
        ident: r.i32()?,
        length: r.i32()?,
        root_id: r.i32()?,
        entries_count: r.i16()?,
        unknown_eh: r.i16()?,
        entries: Vec::new(),
    };
    if m.entries_count <= 0 {
        m.entries_count = r.i16()?;
        r.skip(6); // three unknown shorts
    }
    for _ in 0..m.entries_count.max(0) {
        m.entries.push(PsoDataMappingEntry {
            name_hash: r.u32()?,
            offset: r.i32()?,
            unknown_8h: r.i32()?,
            length: r.i32()?,
        });
    }
    Ok(m)
}

fn read_schema(r: &mut DataReader<'_>) -> Result<PsoSchemaSection> {
    let mut s = PsoSchemaSection {
        ident: r.i32()?,
        length: r.i32()?,
        count: r.u32()?,
        ..Default::default()
    };
    if s.count as usize > r.remaining() / 8 {
        return Err(Error::invalid("PSO schema count exceeds section size"));
    }
    for _ in 0..s.count {
        s.entries_idx.push(PsoElementIndexInfo {
            name_hash: r.u32()?,
            offset: r.i32()?,
        });
    }
    for i in 0..s.count as usize {
        let idx = s.entries_idx[i];
        if idx.offset < 0 {
            return Err(Error::invalid("PSO schema entry offset is negative"));
        }
        r.set_position(idx.offset as usize);
        let ty = r.u8()?;
        r.set_position(idx.offset as usize);
        let x = r.u32()?;
        match ty {
            0 => {
                let mut si = PsoStructureInfo {
                    index_info: idx,
                    type_: ((x & 0xFF00_0000) >> 24) as u8,
                    entries_count: (x & 0xFFFF) as i16,
                    unk: ((x & 0x00FF_0000) >> 16) as u8,
                    structure_length: r.i32()?,
                    unk_ch: r.u32()?,
                    entries: Vec::new(),
                };
                for _ in 0..si.entries_count.max(0) {
                    si.entries.push(PsoStructureEntryInfo {
                        entry_name_hash: r.u32()?,
                        type_: r.u8()?,
                        unk_5h: r.u8()?,
                        data_offset: r.u16()?,
                        reference_key: r.u32()?,
                    });
                }
                s.entries.push(PsoElementInfo::Structure(si));
            }
            1 => {
                let mut ei = PsoEnumInfo {
                    index_info: idx,
                    type_: ((x & 0xFF00_0000) >> 24) as u8,
                    entries_count: (x & 0x00FF_FFFF) as i32,
                    entries: Vec::new(),
                };
                for _ in 0..ei.entries_count {
                    ei.entries.push(PsoEnumEntryInfo {
                        entry_name_hash: r.u32()?,
                        entry_key: r.i32()?,
                    });
                }
                s.entries.push(PsoElementInfo::Enum(ei));
            }
            _ => return Err(Error::invalid("unknown PSO schema element type")),
        }
    }
    Ok(s)
}

fn read_strings(r: &mut DataReader<'_>) -> Result<PsoStringsSection> {
    let mut s = PsoStringsSection {
        ident: r.i32()?,
        length: r.i32()?,
        strings: Vec::new(),
    };
    while r.position() < r.len() {
        s.strings.push(r.cstring()?);
    }
    let idx = JenkIndex::global();
    for str in &s.strings {
        idx.ensure(str);
    }
    Ok(s)
}

fn read_raw(r: &mut DataReader<'_>) -> Result<PsoRawSection> {
    let mut s = PsoRawSection {
        ident: r.i32()?,
        length: r.i32()?,
        data: Vec::new(),
    };
    if s.length > 8 {
        s.data = r.bytes(s.length as usize - 8)?.to_vec();
    }
    Ok(s)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use cw_core::DataWriter;

    /// Build a tiny PSO: one structure `TestStruct` with a uint and a float, root block holding one instance.
    pub(crate) fn build_test_pso() -> Vec<u8> {
        let name_struct = crate::names::mn("CMapData");
        let name_a = crate::names::mn("flags");
        let name_b = crate::names::mn("lodDist");
        let mut out = DataWriter::with_endian(Endian::Big);

        // PSIN: header (8) + 16 bytes of data.
        out.u32(section::PSIN);
        out.u32(8 + 8);
        out.u32(0xDEADBEEF);
        out.f32(2.5);

        // PMAP
        out.u32(section::PMAP);
        out.u32(16 + 16);
        out.i32(1);
        out.i16(1);
        out.i16(0x7070);
        out.u32(name_struct);
        out.i32(8); // offset in PSIN section (after header)
        out.i32(0);
        out.i32(8);

        // PSCH: header 12 + index 8 + struct (12 + 2*12)
        out.u32(section::PSCH);
        out.u32(12 + 8 + 12 + 24);
        out.u32(1);
        out.u32(name_struct);
        out.i32(12 + 8);
        out.u32(2); // type 0, unk 0, 2 entries
        out.i32(8); // structure length
        out.u32(0); // unk_ch
        out.u32(name_a);
        out.u8(PsoDataType::UInt as u8);
        out.u8(1);
        out.u16(0);
        out.u32(0);
        out.u32(name_b);
        out.u8(PsoDataType::Float as u8);
        out.u8(0);
        out.u16(4);
        out.u32(0);

        // STRS with two strings.
        out.u32(section::STRS);
        out.u32(8 + 8);
        out.bytes(b"abc\0de\0");
        out.u8(0);
        out.into_inner()
    }

    #[test]
    fn parses_sections() {
        let data = build_test_pso();
        let pso = PsoFile::from_bytes(&data).unwrap();
        let ds = pso.data_section.as_ref().unwrap();
        assert_eq!(ds.length, 16);
        assert_eq!(&ds.data[8..12], &0xDEADBEEFu32.to_be_bytes());
        let map = pso.data_map_section.as_ref().unwrap();
        assert_eq!(map.root_id, 1);
        assert_eq!(map.entries.len(), 1);
        assert_eq!(map.entries[0].name_hash, crate::names::mn("CMapData"));
        assert_eq!(pso.block(1).unwrap().length, 8);
        assert!(pso.block(0).is_none());
        let schema = pso.schema_section.as_ref().unwrap();
        assert_eq!(schema.entries.len(), 1);
        match &schema.entries[0] {
            PsoElementInfo::Structure(s) => {
                assert_eq!(s.entries.len(), 2);
                assert_eq!(s.structure_length, 8);
                assert_eq!(s.entries[0].data_type(), Some(PsoDataType::UInt));
                assert_eq!(s.entries[1].data_offset, 4);
            }
            _ => panic!("expected structure"),
        }
        let strs = pso.strs_section.as_ref().unwrap();
        assert_eq!(
            strs.strings,
            vec!["abc".to_string(), "de".to_string(), "".to_string()]
        );
        assert!(PsoFile::is_pso(&data));
    }

    #[test]
    fn rejects_bad_section_length() {
        let mut w = DataWriter::with_endian(Endian::Big);
        w.u32(section::PSIN);
        w.u32(2);
        assert!(PsoFile::from_bytes(&w.into_inner()).is_err());
    }
}
