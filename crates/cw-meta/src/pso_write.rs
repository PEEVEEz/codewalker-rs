//! PSO writing: `PsoFile.Save`, `PsoBuilder.cs` and the XML importer `XmlPso.cs`.

use roxmltree::Node;

use cw_core::{Error, Result};

use crate::meta::{MetaArray, type_name};
use crate::names::mn;
use crate::pso::{
    PsoDataMapSection, PsoDataMappingEntry, PsoDataSection, PsoDataType, PsoElementIndexInfo,
    PsoElementInfo, PsoEnumInfo, PsoFile, PsoSchemaSection, PsoStringsSection,
    PsoStructureEntryInfo, PsoStructureInfo, section,
};
use crate::schema::{pso_enum_info, pso_structure_info};
use crate::xml_util::*;

// ---------------------------------------------------------------------------------------------
// PsoFile.Save
// ---------------------------------------------------------------------------------------------

fn be32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// Big-endian bytes of a pointer value (`MetaTypes.SwapBytes(ulong)` swaps each 32 bit half).
fn ptr_be(p: u64) -> [u8; 8] {
    let mut b = [0u8; 8];
    b[0..4].copy_from_slice(&(p as u32).to_be_bytes());
    b[4..8].copy_from_slice(&((p >> 32) as u32).to_be_bytes());
    b
}

/// Big-endian array header (`Array_Structure.SwapEnd`).
fn arr_be(a: &MetaArray) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&ptr_be(a.pointer));
    b[8..10].copy_from_slice(&a.count1.to_be_bytes());
    b[10..12].copy_from_slice(&a.count2.to_be_bytes());
    b[12..16].copy_from_slice(&a.unk1.to_be_bytes());
    b
}

fn write_strings(out: &mut Vec<u8>, ident: u32, s: &PsoStringsSection) {
    let mut body = Vec::new();
    for str in &s.strings {
        body.extend_from_slice(str.as_bytes());
        body.push(0);
    }
    be32(out, ident);
    be32(out, body.len() as u32 + 8);
    out.extend_from_slice(&body);
}

impl PsoFile {
    /// Serialise to PSO bytes (`PsoFile.Save`): sections in the order PSIN, PMAP, PSCH, STRF,
    /// STRS, STRE, PSIG, CHKS.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(d) = &self.data_section {
            let mut data = d.data.clone();
            if data.len() < 8 {
                data.resize(8, 0);
            }
            let len = data.len() as u32;
            data[0..4].copy_from_slice(&d.ident.max(section::PSIN).to_be_bytes());
            data[4..8].copy_from_slice(&len.to_be_bytes());
            out.extend_from_slice(&data);
        }
        if let Some(m) = &self.data_map_section {
            be32(&mut out, section::PMAP);
            be32(&mut out, 16 + m.entries.len() as u32 * 16);
            be32(&mut out, m.root_id as u32);
            out.extend_from_slice(&(m.entries.len() as i16).to_be_bytes());
            out.extend_from_slice(&m.unknown_eh.to_be_bytes());
            for e in &m.entries {
                be32(&mut out, e.name_hash);
                be32(&mut out, e.offset as u32);
                be32(&mut out, e.unknown_8h as u32);
                be32(&mut out, e.length as u32);
            }
        }
        if let Some(s) = &self.schema_section {
            let n = s.entries.len();
            let mut entries = Vec::new();
            let mut idx = Vec::new();
            for (i, e) in s.entries.iter().enumerate() {
                let name = s
                    .entries_idx
                    .get(i)
                    .map(|x| x.name_hash)
                    .unwrap_or_else(|| match e {
                        PsoElementInfo::Structure(si) => si.index_info.name_hash,
                        PsoElementInfo::Enum(ei) => ei.index_info.name_hash,
                    });
                be32(&mut idx, name);
                be32(&mut idx, (12 + 8 * n + entries.len()) as u32);
                match e {
                    PsoElementInfo::Structure(si) => {
                        let tc = ((si.unk as u32) << 16) | (si.entries.len() as u16 as u32);
                        be32(&mut entries, tc);
                        be32(&mut entries, si.structure_length as u32);
                        be32(&mut entries, si.unk_ch);
                        for en in &si.entries {
                            be32(&mut entries, en.entry_name_hash);
                            entries.push(en.type_);
                            entries.push(en.unk_5h);
                            entries.extend_from_slice(&en.data_offset.to_be_bytes());
                            be32(&mut entries, en.reference_key);
                        }
                    }
                    PsoElementInfo::Enum(ei) => {
                        be32(&mut entries, (1u32 << 24) | ei.entries.len() as u32);
                        for en in &ei.entries {
                            be32(&mut entries, en.entry_name_hash);
                            be32(&mut entries, en.entry_key as u32);
                        }
                    }
                }
            }
            be32(&mut out, section::PSCH);
            be32(&mut out, (12 + entries.len() + idx.len()) as u32);
            be32(&mut out, n as u32);
            out.extend_from_slice(&idx);
            out.extend_from_slice(&entries);
        }
        if let Some(s) = &self.strf_section {
            write_strings(&mut out, section::STRF, s);
        }
        if let Some(s) = &self.strs_section {
            write_strings(&mut out, section::STRS, s);
        }
        for (sec, ident) in [
            (&self.stre_section, section::STRE),
            (&self.psig_section, section::PSIG),
        ] {
            if let Some(s) = sec {
                be32(&mut out, ident);
                be32(&mut out, s.data.len() as u32 + 8);
                out.extend_from_slice(&s.data);
            }
        }
        if let Some(c) = &self.chks_section {
            be32(&mut out, section::CHKS);
            be32(&mut out, c.length as u32);
            if c.length == 20 {
                be32(&mut out, c.file_size);
                be32(&mut out, c.checksum);
                be32(&mut out, c.unk0);
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------------------------
// PsoBuilder
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct PBlock {
    name: u32,
    data: Vec<u8>,
}

/// Pointer produced by the builder.
#[derive(Clone, Copy, Default)]
struct PPtr {
    block_id: i32,
    offset: i32,
    length: i32,
}

impl PPtr {
    fn pointer(&self) -> u64 {
        let b = (self.block_id as u32 & 0xFFF) as u64;
        let o = ((self.offset as u32 & 0xFFFFF) as u64) << 12;
        b + o
    }
    fn array(&self) -> MetaArray {
        MetaArray {
            pointer: self.pointer(),
            count1: self.length as u16,
            count2: self.length as u16,
            unk1: 0,
        }
    }
}

/// Builds the data blocks and schema of a PSO (`PsoBuilder`).
#[derive(Default)]
struct PsoBuilder {
    blocks: Vec<PBlock>,
    strf: Vec<String>,
    structure_infos: Vec<PsoStructureInfo>,
    enum_infos: Vec<PsoEnumInfo>,
    root_block: i32,
}

const MAX_BLOCK_LENGTH: usize = 0x10_0000;

impl PsoBuilder {
    fn ensure_block(&mut self, name: u32) -> usize {
        if let Some(i) = self
            .blocks
            .iter()
            .position(|b| b.name == name && b.data.len() < MAX_BLOCK_LENGTH)
        {
            return i;
        }
        self.blocks.push(PBlock {
            name,
            data: Vec::new(),
        });
        self.blocks.len() - 1
    }

    fn add_item(&mut self, name: u32, data: &[u8]) -> PPtr {
        let bi = self.ensure_block(name);
        let b = &mut self.blocks[bi];
        let offset = b.data.len();
        b.data.extend_from_slice(data);
        PPtr {
            block_id: bi as i32 + 1,
            offset: offset as i32,
            length: data.len() as i32,
        }
    }

    fn add_item_array(&mut self, name: u32, data: &[u8], count: usize) -> PPtr {
        let mut p = self.add_item(name, data);
        p.length = count as i32;
        p
    }

    /// `AddItemPtr`: pointer value (not yet byte swapped).
    fn add_item_ptr(&mut self, name: u32, data: &[u8]) -> u64 {
        self.add_item(name, data).pointer()
    }

    fn add_item_array_ptr(&mut self, name: u32, items: &[Vec<u8>]) -> MetaArray {
        if items.is_empty() {
            return MetaArray::default();
        }
        let all: Vec<u8> = items.iter().flatten().copied().collect();
        self.add_item_array(name, &all, items.len()).array()
    }

    fn add_pointer_array(&mut self, ptrs: &[u64]) -> MetaArray {
        if ptrs.is_empty() {
            return MetaArray::default();
        }
        let d: Vec<u8> = ptrs.iter().flat_map(|p| ptr_be(*p)).collect();
        self.add_item_array(type_name::PSO_POINTER, &d, ptrs.len())
            .array()
    }

    fn add_string(&mut self, s: &str) -> PPtr {
        let mut d: Vec<u8> = s.bytes().collect();
        d.push(0);
        let mut p = self.add_item(1, &d);
        p.length = d.len() as i32;
        p
    }

    /// Typed raw array helper: `data` already big-endian; `len` items.
    fn add_raw_array(&mut self, block_type: u32, data: &[u8], len: usize) -> MetaArray {
        if len == 0 {
            return MetaArray::default();
        }
        self.add_item_array(block_type, data, len).array()
    }

    fn add_structure_info(&mut self, name: u32) {
        if self
            .structure_infos
            .iter()
            .any(|s| s.index_info.name_hash == name)
        {
            return;
        }
        if let Some(si) = pso_structure_info(name) {
            self.structure_infos.push(si.clone());
        }
    }

    fn add_enum_info(&mut self, name: u32) {
        if self
            .enum_infos
            .iter()
            .any(|s| s.index_info.name_hash == name)
        {
            return;
        }
        if let Some(ei) = pso_enum_info(name) {
            self.enum_infos.push(ei.clone());
        }
    }

    /// `AddMapNodeStructureInfo`.
    fn add_map_node_structure_info(&mut self, val_type: u32) -> Result<PsoStructureInfo> {
        if val_type == 0 {
            let inf = pso_structure_info(type_name::ARRAYINFO)
                .ok_or_else(|| Error::invalid("missing ARRAYINFO structure info"))?
                .clone();
            if !self
                .structure_infos
                .iter()
                .any(|s| s.index_info.name_hash == inf.index_info.name_hash)
            {
                self.structure_infos.push(inf.clone());
            }
            return Ok(inf);
        }
        let sinfo = pso_structure_info(val_type)
            .ok_or_else(|| Error::invalid("unknown map value structure"))?;
        let item = mn("Item");
        let mut x_name = type_name::ARRAYINFO + 1;
        loop {
            match self
                .structure_infos
                .iter()
                .find(|s| s.index_info.name_hash == x_name)
            {
                None => break,
                Some(ex) => {
                    if ex.find_entry(item).map(|e| e.reference_key) == Some(val_type) {
                        return Ok(ex.clone());
                    }
                    x_name += 1;
                }
            }
        }
        let inf = PsoStructureInfo {
            index_info: PsoElementIndexInfo {
                name_hash: x_name,
                offset: 0,
            },
            type_: 0,
            entries_count: 2,
            unk: 2,
            structure_length: 8 + sinfo.structure_length,
            unk_ch: 0,
            entries: vec![
                PsoStructureEntryInfo {
                    entry_name_hash: mn("Key"),
                    type_: PsoDataType::String as u8,
                    unk_5h: 7,
                    data_offset: 0,
                    reference_key: 0,
                },
                PsoStructureEntryInfo {
                    entry_name_hash: item,
                    type_: PsoDataType::Structure as u8,
                    unk_5h: 0,
                    data_offset: 8,
                    reference_key: val_type,
                },
            ],
        };
        self.structure_infos.push(inf.clone());
        Ok(inf)
    }

    fn into_pso(self) -> PsoFile {
        let mut entries: Vec<PsoElementInfo> = Vec::new();
        let mut idx = Vec::new();
        for s in self.structure_infos {
            idx.push(PsoElementIndexInfo {
                name_hash: s.index_info.name_hash,
                offset: 0,
            });
            entries.push(PsoElementInfo::Structure(s));
        }
        for e in self.enum_infos {
            idx.push(PsoElementIndexInfo {
                name_hash: e.index_info.name_hash,
                offset: 0,
            });
            entries.push(PsoElementInfo::Enum(e));
        }
        let mut pso = PsoFile {
            schema_section: Some(PsoSchemaSection {
                ident: section::PSCH as i32,
                length: 0,
                count: entries.len() as u32,
                entries_idx: idx,
                entries,
            }),
            ..Default::default()
        };
        if !self.strf.is_empty() {
            pso.strf_section = Some(PsoStringsSection {
                ident: section::STRF as i32,
                length: 0,
                strings: self.strf,
            });
        }
        let mut data = vec![0u8; 16];
        let mut map = Vec::new();
        for b in &self.blocks {
            map.push(PsoDataMappingEntry {
                name_hash: b.name,
                offset: data.len() as i32,
                unknown_8h: 0,
                length: b.data.len() as i32,
            });
            data.extend_from_slice(&b.data);
        }
        pso.data_section = Some(PsoDataSection {
            ident: section::PSIN,
            length: data.len() as i32,
            data,
        });
        pso.data_map_section = Some(PsoDataMapSection {
            ident: section::PMAP as i32,
            length: 0,
            root_id: self.root_block,
            entries_count: map.len() as i16,
            unknown_eh: 0x7070,
            entries: map,
        });
        pso
    }
}

// ---------------------------------------------------------------------------------------------
// XmlPso
// ---------------------------------------------------------------------------------------------

/// Pending array headers written after all entries of a structure (`PsoArrayResults`).
#[derive(Default)]
struct ArrayResults {
    writes: Vec<(usize, MetaArray)>,
}

fn put(data: &mut [u8], off: usize, b: &[u8]) -> Result<()> {
    data.get_mut(off..off + b.len())
        .ok_or_else(|| Error::invalid("PSO structure offset out of range"))?
        .copy_from_slice(b);
    Ok(())
}

fn tokens_of(n: Node<'_, '_>) -> Vec<String> {
    inner_text(n)
        .split_ascii_whitespace()
        .map(|s| s.to_string())
        .collect()
}

fn float_be(f: f32) -> [u8; 4] {
    f.to_bits().to_be_bytes()
}

fn vec_lines(n: Node<'_, '_>, comps: usize, pad_to: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for line in inner_text(n).split('\n') {
        let s = line.trim();
        if s.is_empty() {
            continue;
        }
        let mut v = [0f32; 4];
        let mut c = 0;
        for t in s.split([' ', '\t']) {
            let t = t.trim();
            let t = t.strip_suffix(',').unwrap_or(t);
            if t.is_empty() {
                continue;
            }
            let f = parse_float(t)?;
            if c < 3 {
                v[c] = f;
            }
            c += 1;
        }
        if c >= comps {
            for f in v.iter().take(pad_to / 4) {
                out.extend_from_slice(&float_be(*f));
            }
        }
    }
    Ok(out)
}

fn hash_array_raw(n: Node<'_, '_>) -> Vec<u32> {
    elements(n).map(|c| get_hash(&inner_text(c))).collect()
}

fn enum_int(type_: u32, text: &str, flags: bool) -> i32 {
    let Some(infos) = pso_enum_info(type_) else {
        return 0;
    };
    if flags {
        let mut v = 0i32;
        for part in text.split([',', ' ']).filter(|s| !s.is_empty()) {
            let h = get_hash(part.trim());
            if let Some(e) = infos.entries.iter().find(|e| e.entry_name_hash == h) {
                v = v.wrapping_add(1i32.wrapping_shl(e.entry_key as u32));
            }
        }
        v
    } else {
        let h = get_hash(text);
        infos
            .entries
            .iter()
            .find(|e| e.entry_name_hash == h)
            .map(|e| e.entry_key)
            .unwrap_or(-1)
    }
}

fn value_attr<'a>(n: Node<'a, '_>) -> Result<&'a str> {
    attr(n, "value")
}

fn traverse_string_raw(
    s: &str,
    pb: &mut PsoBuilder,
    entry: &PsoStructureEntryInfo,
    data: &mut [u8],
) -> Result<()> {
    let off = entry.data_offset as usize;
    match entry.unk_5h {
        0 => {
            if !s.is_empty() {
                let b: Vec<u8> = s.bytes().collect();
                put(data, off, &b)?;
            }
        }
        1 | 2 => {
            if !s.is_empty() {
                let p = pb.add_string(s);
                put(data, off, &ptr_be(p.pointer()))?;
            }
        }
        3 => {
            if !s.is_empty() {
                let p = pb.add_string(s);
                let a = MetaArray {
                    pointer: p.pointer(),
                    count1: s.chars().count() as u16,
                    count2: s.chars().count() as u16,
                    unk1: 0,
                };
                put(data, off, &arr_be(&a))?;
            }
        }
        7 | 8 => {
            let h = if s.is_empty() { 0 } else { get_hash(s) };
            put(data, off, &h.to_be_bytes())?;
            if entry.unk_5h == 8 {
                pb.strf.push(s.to_string());
            }
        }
        _ => {}
    }
    Ok(())
}

fn traverse_array_structure_raw(
    node: Node<'_, '_>,
    pb: &mut PsoBuilder,
    type_: u32,
) -> Result<Vec<Vec<u8>>> {
    let mut v = Vec::new();
    for c in elements(node) {
        if let Some(s) = traverse(c, pb, type_, false)? {
            v.push(s);
        }
    }
    Ok(v)
}

fn traverse_array_structure_pointer_raw(
    node: Node<'_, '_>,
    pb: &mut PsoBuilder,
) -> Result<Vec<u64>> {
    let mut ptrs = Vec::new();
    for c in elements(node) {
        let t = get_hash(c.attribute("type").unwrap_or(""));
        if t != 0 {
            if let Some(s) = traverse(c, pb, t, false)? {
                ptrs.push(pb.add_item_ptr(t, &s));
            }
        } else {
            ptrs.push(0);
        }
    }
    Ok(ptrs)
}

#[allow(clippy::too_many_arguments)]
fn traverse_array(
    node: Node<'_, '_>,
    pb: &mut PsoBuilder,
    entry: &PsoStructureEntryInfo,
    arr_entry: &PsoStructureEntryInfo,
    results: &mut ArrayResults,
    data: &mut [u8],
    sinfo: &PsoStructureInfo,
) -> Result<()> {
    let offset = entry.data_offset as usize;
    let mut a_count = (entry.reference_key >> 16) & 0xFFFF;
    let _ = &mut a_count;
    let mut adata: Option<Vec<u8>> = None;

    let embedded = match entry.unk_5h {
        0 => false,
        4 => arr_entry.unk_5h != 3,
        _ => true,
    };

    let Some(at) = arr_entry.data_type() else {
        return Ok(());
    };
    match at {
        PsoDataType::Structure => {
            if embedded {
                if arr_entry.reference_key != 0 {
                    let datas = traverse_array_structure_raw(node, pb, arr_entry.reference_key)?;
                    let mut ao = offset;
                    for d in &datas {
                        put(data, ao, d)?;
                        ao += d.len();
                    }
                } else {
                    let ptrs = traverse_array_structure_pointer_raw(node, pb)?;
                    adata = Some(ptrs.iter().flat_map(|p| ptr_be(*p)).collect());
                }
            } else if arr_entry.reference_key != 0 {
                let items = traverse_array_structure_raw(node, pb, arr_entry.reference_key)?;
                let a = pb.add_item_array_ptr(arr_entry.reference_key, &items);
                results.writes.push((offset, a));
            } else {
                let ptrs = traverse_array_structure_pointer_raw(node, pb)?;
                let a = pb.add_pointer_array(&ptrs);
                results.writes.push((offset, a));
            }
        }
        PsoDataType::Float2 => {
            let arr = vec_lines(node, 2, 8)?;
            if embedded {
                adata = Some(arr);
            } else {
                let n = arr.len() / 8;
                let a = pb.add_raw_array(1, &arr, n);
                results.writes.push((offset, a));
            }
        }
        PsoDataType::Float3 => {
            let arr = vec_lines(node, 3, 16)?;
            if embedded {
                adata = Some(arr);
            } else {
                let n = arr.len() / 16;
                let a = pb.add_raw_array(1, &arr, n);
                results.writes.push((offset, a));
            }
        }
        PsoDataType::UByte | PsoDataType::Bool => {
            let arr: Vec<u8> = tokens_of(node)
                .iter()
                .map(|t| parse_u8(t))
                .collect::<Result<_>>()?;
            if embedded {
                adata = Some(arr);
            } else {
                let n = arr.len();
                let a = pb.add_raw_array(2, &arr, n);
                results.writes.push((offset, a));
            }
        }
        PsoDataType::UInt => {
            let mut arr = Vec::new();
            for t in tokens_of(node) {
                arr.extend_from_slice(&parse_u32(&t)?.to_be_bytes());
            }
            if embedded {
                adata = Some(arr);
            } else {
                let n = arr.len() / 4;
                let a = pb.add_raw_array(6, &arr, n);
                results.writes.push((offset, a));
            }
        }
        PsoDataType::SInt => {
            let mut arr = Vec::new();
            for t in tokens_of(node) {
                arr.extend_from_slice(&parse_i32(&t)?.to_be_bytes());
            }
            if embedded {
                adata = Some(arr);
            } else {
                let n = arr.len() / 4;
                let a = pb.add_raw_array(5, &arr, n);
                results.writes.push((offset, a));
            }
        }
        PsoDataType::Float => {
            let mut arr = Vec::new();
            for t in tokens_of(node) {
                arr.extend_from_slice(&float_be(parse_float(&t)?));
            }
            if embedded {
                adata = Some(arr);
            } else {
                let n = arr.len() / 4;
                let a = pb.add_raw_array(7, &arr, n);
                results.writes.push((offset, a));
            }
        }
        PsoDataType::UShort => {
            let mut arr = Vec::new();
            for t in tokens_of(node) {
                arr.extend_from_slice(&parse_u16(&t)?.to_be_bytes());
            }
            if embedded {
                adata = Some(arr);
            } else {
                let n = arr.len() / 2;
                let a = pb.add_raw_array(4, &arr, n);
                results.writes.push((offset, a));
            }
        }
        PsoDataType::String => match arr_entry.unk_5h {
            7 | 8 => {
                let hashes = hash_array_raw(node);
                let bytes: Vec<u8> = hashes.iter().flat_map(|h| h.to_be_bytes()).collect();
                if embedded {
                    adata = Some(bytes);
                } else {
                    let a = pb.add_raw_array(6, &bytes, hashes.len());
                    results.writes.push((offset, a));
                }
            }
            2 => {
                let strs: Vec<String> = elements(node).map(inner_text).collect();
                let mut ptrs: Vec<u8> = Vec::new();
                for s in &strs {
                    if s.is_empty() {
                        ptrs.extend_from_slice(&[0u8; 8]);
                    } else {
                        let p = pb.add_string(s);
                        ptrs.extend_from_slice(&ptr_be(p.pointer()));
                    }
                }
                let a = if strs.is_empty() {
                    MetaArray::default()
                } else {
                    pb.add_item_array(type_name::PSO_POINTER, &ptrs, strs.len())
                        .array()
                };
                results.writes.push((offset, a));
            }
            3 => {
                let strs: Vec<String> = elements(node).map(inner_text).collect();
                let mut ptrs: Vec<u8> = Vec::new();
                for s in &strs {
                    if s.is_empty() {
                        ptrs.extend_from_slice(&[0u8; 16]);
                    } else {
                        let p = pb.add_string(s);
                        let n = s.chars().count() as u16;
                        let cp = MetaArray {
                            pointer: p.pointer(),
                            count1: n + 1,
                            count2: n,
                            unk1: 0,
                        };
                        ptrs.extend_from_slice(&arr_be(&cp));
                    }
                }
                let a = if strs.is_empty() {
                    MetaArray::default()
                } else {
                    pb.add_item_array(200, &ptrs, strs.len()).array()
                };
                results.writes.push((offset, a));
            }
            _ => {}
        },
        PsoDataType::Enum => {
            let hashes = hash_array_raw(node);
            if arr_entry.reference_key != 0 {
                let infos = pso_enum_info(arr_entry.reference_key)
                    .ok_or_else(|| Error::invalid("unknown enum info in array"))?;
                pb.add_enum_info(infos.index_info.name_hash);
                let mut bytes = Vec::new();
                for h in &hashes {
                    let key = infos
                        .entries
                        .iter()
                        .find(|e| e.entry_name_hash == *h)
                        .map(|e| e.entry_key as u32)
                        .unwrap_or(0);
                    bytes.extend_from_slice(&key.to_be_bytes());
                }
                if !embedded {
                    let a = pb.add_raw_array(6, &bytes, hashes.len());
                    results.writes.push((offset, a));
                }
            }
        }
        PsoDataType::Array => {
            // array of arrays
            let rk0 = (entry.reference_key >> 16) & 0xFFFF;
            let rk1 = arr_entry.reference_key & 0xFFFF;
            if rk0 > 0 {
                let sub = sinfo
                    .entry(rk1 as i32)
                    .copied()
                    .ok_or_else(|| Error::invalid("bad nested array entry"))?;
                let mut hacked = *arr_entry;
                hacked.data_offset = entry.data_offset;
                for c in elements(node) {
                    traverse_array(c, pb, &hacked, &sub, results, data, sinfo)?;
                    hacked.data_offset += 16;
                }
            }
        }
        _ => {}
    }

    if embedded
        && let Some(ad) = adata
        && !ad.is_empty()
    {
        put(data, offset, &ad)?;
    }
    Ok(())
}

fn traverse_map(
    node: Node<'_, '_>,
    pb: &mut PsoBuilder,
    entry: &PsoStructureEntryInfo,
    sinfo: &PsoStructureInfo,
    data: &mut [u8],
    results: &mut ArrayResults,
) -> Result<()> {
    let idx1 = (entry.reference_key & 0xFFFF) as usize;
    let ref2 = sinfo
        .entries
        .get(idx1)
        .ok_or_else(|| Error::invalid("bad map entry index"))?;
    let xs = pb.add_map_node_structure_info(ref2.reference_key)?;
    let x_name = xs.index_info.name_hash;
    let k_entry = *xs
        .find_entry(mn("Key"))
        .ok_or_else(|| Error::invalid("map node has no Key"))?;
    let i_entry = *xs
        .find_entry(mn("Item"))
        .ok_or_else(|| Error::invalid("map node has no Item"))?;

    let mut nodes: Vec<Vec<u8>> = Vec::new();
    for c in elements(node) {
        let kattr = attr(c, "key")?;
        let tattr = attr(c, "type")?;
        let thash = get_hash(tattr);
        let struc = traverse(c, pb, thash, false)?
            .ok_or_else(|| Error::invalid("map value structure not found"))?;
        let mut nb = vec![0u8; xs.structure_length.max(0) as usize];
        traverse_string_raw(kattr, pb, &k_entry, &mut nb)?;
        if x_name != type_name::ARRAYINFO {
            put(&mut nb, i_entry.data_offset as usize, &struc)?;
        } else {
            let p = pb.add_item_ptr(thash, &struc);
            put(&mut nb, i_entry.data_offset as usize, &ptr_be(p))?;
        }
        nodes.push(nb);
    }
    let off = entry.data_offset as usize;
    put(data, off, &0x0100_0000u32.to_be_bytes())?;
    put(data, off + 4, &0u32.to_be_bytes())?;
    let a = pb.add_item_array_ptr(x_name, &nodes);
    results.writes.push((off + 8, a));
    Ok(())
}

fn traverse(
    node: Node<'_, '_>,
    pb: &mut PsoBuilder,
    type_: u32,
    is_root: bool,
) -> Result<Option<Vec<u8>>> {
    let type_ = if type_ == 0 {
        get_hash(node.tag_name().name())
    } else {
        type_
    };
    let Some(infos) = pso_structure_info(type_) else {
        return Ok(None);
    };
    let mut data = vec![0u8; infos.structure_length.max(0) as usize];
    let mut results = ArrayResults::default();
    let mut arr_entry: Option<PsoStructureEntryInfo> = None;

    for entry in &infos.entries {
        let cnode = entry_node(node, entry.entry_name_hash);
        if entry.entry_name_hash == type_name::ARRAYINFO {
            arr_entry = Some(*entry);
            continue;
        }
        let Some(cnode) = cnode else { continue };
        let Some(dt) = entry.data_type() else {
            continue;
        };
        let off = entry.data_offset as usize;
        match dt {
            PsoDataType::Array => {
                let ae = arr_entry
                    .as_ref()
                    .ok_or_else(|| Error::invalid("array entry without ARRAYINFO"))?;
                traverse_array(cnode, pb, entry, ae, &mut results, &mut data, infos)?;
            }
            PsoDataType::Structure => {
                let mut stype = entry.reference_key;
                if stype == 0
                    && let Some(t) = cnode.attribute("type")
                    && !t.is_empty()
                {
                    stype = get_hash(t);
                }
                if let Some(struc) = traverse(cnode, pb, stype, false)? {
                    match entry.unk_5h {
                        0 => put(&mut data, off, &struc)?,
                        3 | 4 => {
                            let p = pb.add_item_ptr(stype, &struc);
                            put(&mut data, off, &ptr_be(p))?;
                        }
                        _ => {}
                    }
                }
            }
            PsoDataType::Map => traverse_map(cnode, pb, entry, infos, &mut data, &mut results)?,
            PsoDataType::Bool => {
                let v = if value_attr(cnode)? == "false" { 0 } else { 1 };
                put(&mut data, off, &[v])?;
            }
            PsoDataType::SByte => put(&mut data, off, &[parse_i8(value_attr(cnode)?)? as u8])?,
            PsoDataType::UByte => put(&mut data, off, &[parse_u8(value_attr(cnode)?)?])?,
            PsoDataType::SShort => put(
                &mut data,
                off,
                &parse_i16(value_attr(cnode)?)?.to_be_bytes(),
            )?,
            PsoDataType::UShort => put(
                &mut data,
                off,
                &parse_u16(value_attr(cnode)?)?.to_be_bytes(),
            )?,
            PsoDataType::SInt => put(
                &mut data,
                off,
                &parse_i32(value_attr(cnode)?)?.to_be_bytes(),
            )?,
            PsoDataType::UInt => match entry.unk_5h {
                0 => put(
                    &mut data,
                    off,
                    &parse_i32(value_attr(cnode)?)?.to_be_bytes(),
                )?,
                1 => {
                    let s = value_attr(cnode)?;
                    let v = if s.starts_with("0x") {
                        parse_hex_u32(s)?
                    } else {
                        parse_u32(s)?
                    };
                    put(&mut data, off, &v.to_be_bytes())?;
                }
                _ => {}
            },
            PsoDataType::Float => put(&mut data, off, &float_be(attr_f32(cnode, "value")?))?,
            PsoDataType::Float2 => {
                put(&mut data, off, &float_be(attr_f32(cnode, "x")?))?;
                put(&mut data, off + 4, &float_be(attr_f32(cnode, "y")?))?;
            }
            PsoDataType::Float3 | PsoDataType::Float3a | PsoDataType::Float4a => {
                put(&mut data, off, &float_be(attr_f32(cnode, "x")?))?;
                put(&mut data, off + 4, &float_be(attr_f32(cnode, "y")?))?;
                put(&mut data, off + 8, &float_be(attr_f32(cnode, "z")?))?;
            }
            PsoDataType::Float4 => {
                for (i, k) in ["x", "y", "z", "w"].iter().enumerate() {
                    put(&mut data, off + i * 4, &float_be(attr_f32(cnode, k)?))?;
                }
            }
            PsoDataType::String => traverse_string_raw(&inner_text(cnode), pb, entry, &mut data)?,
            PsoDataType::Enum => {
                pb.add_enum_info(entry.reference_key);
                let v = enum_int(entry.reference_key, &inner_text(cnode), false);
                match entry.unk_5h {
                    0 => put(&mut data, off, &v.to_be_bytes())?,
                    1 => put(&mut data, off, &(v as i16).to_be_bytes())?,
                    2 => put(&mut data, off, &[v as u8])?,
                    _ => {}
                }
            }
            PsoDataType::Flags => {
                let f_entry = entry.reference_key & 0xFFF;
                let f_ent = if f_entry != 0xFFF {
                    infos.entry(f_entry as i32)
                } else {
                    None
                };
                let f_enum = f_ent.map(|e| e.reference_key).unwrap_or(0);
                if let Some(fe) = f_ent
                    && fe.entry_name_hash == type_name::ARRAYINFO
                    && let Some(fi) = pso_enum_info(f_enum)
                {
                    pb.add_enum_info(fi.index_info.name_hash);
                }
                let v = enum_int(f_enum, &inner_text(cnode), true);
                match entry.unk_5h {
                    0 => put(&mut data, off, &v.to_be_bytes())?,
                    1 => put(&mut data, off, &(v as i16).to_be_bytes())?,
                    2 => put(&mut data, off, &[v as u8])?,
                    _ => {}
                }
            }
            PsoDataType::HFloat => put(
                &mut data,
                off,
                &parse_i16(value_attr(cnode)?)?.to_be_bytes(),
            )?,
            PsoDataType::Long => put(
                &mut data,
                off,
                &parse_u64(value_attr(cnode)?)?.to_be_bytes(),
            )?,
        }
    }

    for (off, a) in &results.writes {
        put(&mut data, *off, &arr_be(a))?;
    }
    pb.add_structure_info(infos.index_info.name_hash);
    if is_root {
        let p = pb.add_item(type_, &data);
        pb.root_block = p.block_id;
    }
    Ok(Some(data))
}

/// Parse PSO XML into a [`PsoFile`] (`XmlPso.GetPso`).
pub fn xml_to_pso(xml: &str) -> Result<PsoFile> {
    let doc = parse_doc(xml)?;
    let mut pb = PsoBuilder::default();
    if traverse(doc.root_element(), &mut pb, 0, true)?.is_none() {
        return Err(Error::invalid(
            "unknown PSO root structure in XML (no schema known for it)",
        ));
    }
    Ok(pb.into_pso())
}

/// PSO XML -> PSO file bytes (`XmlPso.GetPso` + `PsoFile.Save`).
pub fn xml_to_pso_bytes(xml: &str) -> Result<Vec<u8>> {
    Ok(xml_to_pso(xml)?.to_bytes())
}
