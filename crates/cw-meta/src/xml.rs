//! XML export (`MetaXml.cs`): [`meta_to_xml`], [`pso_to_xml`] and [`rbf_to_xml`].
//!
//! The output follows CodeWalker's format: 1-space indentation, `hash_XXXXXXXX` for unknown hashes,
//! `<Item>` arrays, enum / flags names. Lines end with `\n`.

use std::collections::HashMap;
use std::fmt::Write as _;

use cw_core::glam::Vec4;
use cw_core::{Error, Result};

use crate::meta::{
    Meta, MetaArray, MetaStructureEntryDataType as MT, MetaStructureEntryInfo, type_name,
};
use crate::names::{hash_string, hash_string_name, mn};
use crate::pso::*;
use crate::rbf::{RbfFile, RbfNode, RbfStructure};
use crate::util::*;

/// XML declaration line.
pub const XML_HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>";

/// How a structure node is wrapped (`XmlTagMode`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TagMode {
    None,
    Structure,
    Item,
    ItemAndType,
}

// ---------------------------------------------------------------------------------------------
// MetaXmlBase helpers
// ---------------------------------------------------------------------------------------------

fn indent(sb: &mut String, n: usize) {
    for _ in 0..n {
        sb.push(' ');
    }
}

fn error_xml(sb: &mut String, ind: usize, msg: &str) {
    indent(sb, ind);
    sb.push_str("<error>");
    sb.push_str(msg);
    sb.push_str("</error>\n");
}

fn open_tag(sb: &mut String, ind: usize, name: &str, append_line: bool, meta_name: &str) {
    indent(sb, ind);
    sb.push('<');
    sb.push_str(name);
    if meta_name.trim().is_empty() {
        sb.push('>');
    } else {
        let _ = write!(sb, " name=\"{meta_name}\">");
    }
    if append_line {
        sb.push('\n');
    }
}

fn close_tag(sb: &mut String, ind: usize, name: &str, append_line: bool) {
    indent(sb, ind);
    sb.push_str("</");
    sb.push_str(name);
    sb.push('>');
    if append_line {
        sb.push('\n');
    }
}

fn value_tag(sb: &mut String, ind: usize, name: &str, val: &str) {
    indent(sb, ind);
    let _ = writeln!(sb, "<{name} value=\"{val}\" />");
}

fn one_line_tag(sb: &mut String, ind: usize, name: &str, text: &str) {
    indent(sb, ind);
    let _ = writeln!(sb, "<{name}>{text}</{name}>");
}

fn self_closing_tag(sb: &mut String, ind: usize, val: &str) {
    indent(sb, ind);
    let _ = writeln!(sb, "<{val} />");
}

fn string_tag(sb: &mut String, ind: usize, name: &str, text: &str) {
    if !text.is_empty() {
        one_line_tag(sb, ind, name, text);
    } else {
        self_closing_tag(sb, ind, name);
    }
}

/// `WriteRawArray`: values separated by spaces, `row` values per line.
fn write_raw_array<T>(
    sb: &mut String,
    arr: &[T],
    ind: usize,
    name: &str,
    fmt: impl Fn(&T) -> String,
    row: usize,
) {
    let count = arr.len();
    let aind = ind + 1;
    if count == 0 {
        self_closing_tag(sb, ind, name);
    } else if count <= row {
        open_tag(sb, ind, name, false, "");
        for (n, v) in arr.iter().enumerate() {
            if n > 0 {
                sb.push(' ');
            }
            sb.push_str(&fmt(v));
        }
        close_tag(sb, 0, name, true);
    } else {
        open_tag(sb, ind, name, true, "");
        for (n, v) in arr.iter().enumerate() {
            let col = n % row;
            if col == 0 {
                indent(sb, aind);
            }
            if col > 0 {
                sb.push(' ');
            }
            sb.push_str(&fmt(v));
            if col == row - 1 || n == count - 1 {
                sb.push('\n');
            }
        }
        close_tag(sb, ind, name, true);
    }
}

/// `WriteItemArray` with a formatter: one `<Item>` per value.
fn write_item_array<T>(
    sb: &mut String,
    arr: &[T],
    ind: usize,
    name: &str,
    fmt: impl Fn(&T) -> String,
) {
    if arr.is_empty() {
        self_closing_tag(sb, ind, name);
        return;
    }
    open_tag(sb, ind, name, true, "");
    for v in arr {
        indent(sb, ind + 1);
        sb.push_str("<Item>");
        sb.push_str(&fmt(v));
        sb.push_str("</Item>\n");
    }
    close_tag(sb, ind, name, true);
}

fn write_string_item_array(sb: &mut String, arr: &[String], ind: usize, name: &str) {
    if arr.is_empty() {
        self_closing_tag(sb, ind, name);
        return;
    }
    open_tag(sb, ind, name, true, "");
    for s in arr {
        indent(sb, ind + 1);
        sb.push_str("<Item>");
        sb.push_str(&xml_escape(s));
        sb.push_str("</Item>\n");
    }
    close_tag(sb, ind, name, true);
}

fn fmt_vec4(v: &Vec4) -> String {
    format!(
        "{}, {}, {}, {}",
        float_to_string(v.x),
        float_to_string(v.y),
        float_to_string(v.z),
        float_to_string(v.w)
    )
}

fn hex_byte(b: &u8) -> String {
    format!("{b:02X}")
}

// ---------------------------------------------------------------------------------------------
// Meta -> XML
// ---------------------------------------------------------------------------------------------

/// Convert a [`Meta`] resource to CodeWalker-style XML.
pub fn meta_to_xml(meta: &Meta) -> String {
    let mut sb = String::new();
    sb.push_str(XML_HEADER);
    sb.push('\n');
    meta_write_node(
        &mut sb,
        0,
        meta,
        meta.root_block_index,
        0,
        TagMode::Structure,
        0,
        &meta.name,
    );
    sb
}

#[allow(clippy::too_many_arguments)]
fn meta_write_node(
    sb: &mut String,
    ind: usize,
    meta: &Meta,
    block_id: i32,
    offset: i64,
    tag_mode: TagMode,
    struct_name: u32,
    meta_name: &str,
) {
    let Some(block) = meta.block(block_id) else {
        error_xml(sb, ind, &format!("Couldn't find block {block_id}!"));
        return;
    };
    let struct_name = if struct_name == 0 {
        block.structure_name_hash
    } else {
        struct_name
    };
    let name = hash_string_name(struct_name);
    let data = &block.data[..];

    let Some(info) = meta.structure_info(struct_name) else {
        error_xml(sb, ind, &format!("Couldn't find structure info {name}!"));
        return;
    };

    match tag_mode {
        TagMode::Structure => open_tag(sb, ind, &name, true, meta_name),
        TagMode::Item => open_tag(sb, ind, "Item", true, ""),
        TagMode::ItemAndType => open_tag(sb, ind, &format!("Item type=\"{name}\""), true, ""),
        TagMode::None => {}
    }

    let cind = ind + 1;
    let mut arr_entry = MetaStructureEntryInfo::default();
    for entry in &info.entries {
        if entry.entry_name_hash == type_name::ARRAYINFO {
            arr_entry = *entry;
            continue;
        }
        let ename = hash_string_name(entry.entry_name_hash);
        let eoffset = offset + entry.data_offset as i64;
        if let Err(e) = meta_write_entry(
            sb, cind, meta, block_id, data, entry, &arr_entry, &ename, eoffset,
        ) {
            error_xml(sb, cind, &format!("{ename}: {e}"));
        }
    }

    match tag_mode {
        TagMode::Structure => close_tag(sb, ind, &name, true),
        TagMode::Item | TagMode::ItemAndType => close_tag(sb, ind, "Item", true),
        TagMode::None => {}
    }
}

fn enum_string(meta: &Meta, entry: &MetaStructureEntryInfo, value: i32) -> String {
    let Some(ei) = meta.enum_info(entry.reference_key) else {
        return value.to_string();
    };
    let is_flags = matches!(entry.data_type(), Some(MT::IntFlags1) | Some(MT::IntFlags2));
    if is_flags {
        let mut s = String::new();
        for ev in &ei.entries {
            let m = 1i32.wrapping_shl(ev.entry_value as u32);
            if (value & m) > 0 {
                if !s.is_empty() {
                    s.push_str(", ");
                }
                s.push_str(&hash_string_name(ev.entry_name_hash));
            }
        }
        s
    } else {
        for ev in &ei.entries {
            if ev.entry_value == value {
                return hash_string_name(ev.entry_name_hash);
            }
        }
        value.to_string()
    }
}

#[allow(clippy::too_many_arguments)]
fn meta_write_entry(
    sb: &mut String,
    cind: usize,
    meta: &Meta,
    block_id: i32,
    data: &[u8],
    entry: &MetaStructureEntryInfo,
    arr_entry: &MetaStructureEntryInfo,
    ename: &str,
    eoffset: i64,
) -> Result<()> {
    let Some(t) = entry.data_type() else {
        error_xml(
            sb,
            cind,
            &format!("{ename}: Unexpected entry DataType: {}", entry.data_type),
        );
        return Ok(());
    };
    match t {
        MT::Array => meta_write_array_node(sb, cind, meta, data, arr_entry, ename, eoffset)?,
        MT::ArrayOfBytes => {
            meta_write_parsed_array_of_bytes(sb, cind, data, ename, eoffset, entry, arr_entry)
        }
        MT::ArrayOfChars => {
            open_tag(sb, cind, ename, false, "");
            for n in 0..entry.reference_key as i64 {
                if let Ok(b) = byte_at(data, eoffset + n) {
                    if b == 0 {
                        break;
                    }
                    sb.push(b as char);
                }
            }
            close_tag(sb, 0, ename, true);
        }
        MT::Boolean => {
            let v = byte_at(data, eoffset)? != 0;
            value_tag(sb, cind, ename, if v { "true" } else { "false" });
        }
        MT::ByteEnum => value_tag(sb, cind, ename, &byte_at(data, eoffset)?.to_string()),
        MT::CharPointer => {
            let cp = MetaArray::read(&mut cw_core::DataReader::new(slice_at(data, eoffset, 16)?))?;
            let s = meta.string(&cp).unwrap_or_default();
            one_line_tag(sb, cind, ename, &xml_escape(&s));
        }
        MT::DataBlockPointer => {
            let ptr = le_u64(data, eoffset)?;
            let id = (ptr & 0xFFF) as i32;
            let blk = meta
                .block(id)
                .ok_or_else(|| Error::invalid(format!("couldn't find block {id}")))?;
            write_raw_array(sb, &blk.data, cind, ename, hex_byte, 32);
        }
        MT::Float => value_tag(sb, cind, ename, &float_to_string(le_f32(data, eoffset)?)),
        MT::FloatXyz => {
            let (x, y, z) = (
                le_f32(data, eoffset)?,
                le_f32(data, eoffset + 4)?,
                le_f32(data, eoffset + 8)?,
            );
            self_closing_tag(sb, cind, &format!("{ename} {}", xyz_attrs(x, y, z)));
        }
        MT::FloatXyzw => {
            let (x, y, z, w) = (
                le_f32(data, eoffset)?,
                le_f32(data, eoffset + 4)?,
                le_f32(data, eoffset + 8)?,
                le_f32(data, eoffset + 12)?,
            );
            self_closing_tag(
                sb,
                cind,
                &format!(
                    "{ename} x=\"{}\" y=\"{}\" z=\"{}\" w=\"{}\"",
                    float_to_string(x),
                    float_to_string(y),
                    float_to_string(z),
                    float_to_string(w)
                ),
            );
        }
        MT::Hash => string_tag(sb, cind, ename, &hash_string(le_u32(data, eoffset)?)),
        MT::IntEnum | MT::IntFlags1 | MT::IntFlags2 => {
            let v = le_i32(data, eoffset)?;
            string_tag(sb, cind, ename, &enum_string(meta, entry, v));
        }
        MT::ShortFlags => {
            let v = le_i16(data, eoffset)? as i32;
            string_tag(sb, cind, ename, &enum_string(meta, entry, v));
        }
        MT::SignedByte => value_tag(
            sb,
            cind,
            ename,
            &(byte_at(data, eoffset)? as i8).to_string(),
        ),
        MT::SignedInt => value_tag(sb, cind, ename, &le_i32(data, eoffset)?.to_string()),
        MT::SignedShort => value_tag(sb, cind, ename, &le_i16(data, eoffset)?.to_string()),
        MT::Structure => {
            open_tag(sb, cind, ename, true, "");
            meta_write_node(
                sb,
                cind,
                meta,
                block_id,
                eoffset,
                TagMode::None,
                entry.reference_key,
                "",
            );
            close_tag(sb, cind, ename, true);
        }
        MT::StructurePointer => {
            open_tag(sb, cind, ename, true, "");
            error_xml(
                sb,
                cind + 1,
                "StructurePointer not supported here! Tell dexy!",
            );
            close_tag(sb, cind, ename, true);
        }
        MT::UnsignedByte => value_tag(sb, cind, ename, &byte_at(data, eoffset)?.to_string()),
        MT::UnsignedInt => {
            let v = le_u32(data, eoffset)?;
            if entry.entry_name_hash == mn("color") {
                value_tag(sb, cind, ename, &format!("0x{v:08X}"));
            } else {
                value_tag(sb, cind, ename, &v.to_string());
            }
        }
        MT::UnsignedShort => value_tag(sb, cind, ename, &le_u16(data, eoffset)?.to_string()),
    }
    Ok(())
}

fn meta_write_array_node(
    sb: &mut String,
    ind: usize,
    meta: &Meta,
    data: &[u8],
    arr_entry: &MetaStructureEntryInfo,
    ename: &str,
    eoffset: i64,
) -> Result<()> {
    let aind = ind + 1;
    let mut arr_tag = ename.to_string();
    let read_arr = || -> Result<MetaArray> {
        MetaArray::read(&mut cw_core::DataReader::new(slice_at(data, eoffset, 16)?))
    };
    let Some(t) = arr_entry.data_type() else {
        error_xml(
            sb,
            ind,
            &format!(
                "{ename}: Unexpected array entry DataType: {}",
                arr_entry.data_type
            ),
        );
        return Ok(());
    };
    match t {
        MT::Structure => {
            let arr = read_arr()?;
            let mut a_block_id = arr.data_id() as i32;
            let mut a_offset = arr.data_offset() as i64;
            let a_count = arr.count1 as usize;
            let _ = write!(
                arr_tag,
                " itemType=\"{}\"",
                hash_string_name(arr_entry.reference_key)
            );
            if a_count > 0 {
                open_tag(sb, ind, &arr_tag, true, "");
                let atyp = meta
                    .structure_info(arr_entry.reference_key)
                    .ok_or_else(|| Error::invalid("array item structure info not found"))?;
                for n in 0..a_count {
                    meta_write_node(
                        sb,
                        aind,
                        meta,
                        a_block_id,
                        a_offset,
                        TagMode::Item,
                        arr_entry.reference_key,
                        "",
                    );
                    a_offset += atyp.structure_size as i64;
                    if n + 1 < a_count
                        && let Some(b) = meta.block(a_block_id)
                        && a_offset >= b.data_length as i64
                    {
                        a_offset = 0;
                        a_block_id += 1;
                    }
                }
                close_tag(sb, ind, ename, true);
            } else {
                self_closing_tag(sb, ind, &arr_tag);
            }
        }
        MT::StructurePointer => {
            let arr = read_arr()?;
            let ptrs = meta.pointer_array(&arr).unwrap_or_default();
            if !ptrs.is_empty() {
                open_tag(sb, ind, &arr_tag, true, "");
                for p in ptrs {
                    meta_write_node(
                        sb,
                        aind,
                        meta,
                        p.block_id() as i32,
                        p.offset() as i64,
                        TagMode::ItemAndType,
                        0,
                        "",
                    );
                }
                close_tag(sb, ind, ename, true);
            } else {
                self_closing_tag(sb, ind, &arr_tag);
            }
        }
        MT::UnsignedInt => {
            let v = meta.uint_array(&read_arr()?).unwrap_or_default();
            write_raw_array(sb, &v, ind, ename, |x| x.to_string(), 10);
        }
        MT::UnsignedShort => {
            let v = meta.ushort_array(&read_arr()?).unwrap_or_default();
            write_raw_array(sb, &v, ind, ename, |x| x.to_string(), 10);
        }
        MT::UnsignedByte => {
            let v = meta.byte_array(&read_arr()?).unwrap_or_default();
            write_raw_array(sb, &v, ind, ename, |x| x.to_string(), 10);
        }
        MT::Float => {
            let v = meta.float_array(&read_arr()?).unwrap_or_default();
            write_raw_array(sb, &v, ind, ename, |x| float_to_string(*x), 10);
        }
        MT::FloatXyz => {
            let v = meta.padded_vector3_array(&read_arr()?).unwrap_or_default();
            write_item_array(sb, &v, ind, ename, fmt_vec4);
        }
        MT::CharPointer => error_xml(sb, ind, "CharPointer ARRAY not supported here! Tell dexy!"),
        MT::DataBlockPointer => error_xml(
            sb,
            ind,
            "DataBlockPointer ARRAY not supported here! Tell dexy!",
        ),
        MT::Hash => {
            let v = meta.hash_array(&read_arr()?).unwrap_or_default();
            write_item_array(sb, &v, ind, ename, |h| hash_string(*h));
        }
        _ => error_xml(
            sb,
            ind,
            &format!(
                "{ename}: Unexpected array entry DataType: {}",
                arr_entry.data_type
            ),
        ),
    }
    Ok(())
}

fn meta_write_parsed_array_of_bytes(
    sb: &mut String,
    ind: usize,
    data: &[u8],
    ename: &str,
    eoffset: i64,
    entry: &MetaStructureEntryInfo,
    arr_entry: &MetaStructureEntryInfo,
) {
    open_tag(sb, ind, ename, false, "");
    let n = entry.reference_key as i64;
    let sep = |sb: &mut String, i: i64| {
        if i < n - 1 {
            sb.push(' ');
        }
    };
    let get = |off: i64, size: usize| -> Option<&[u8]> { slice_at(data, off, size).ok() };
    match arr_entry.data_type() {
        Some(MT::SignedByte) => {
            for i in 0..n {
                let b = get(eoffset + i, 1).map(|s| s[0] as i8).unwrap_or(0);
                sb.push_str(&b.to_string());
                sep(sb, i);
            }
        }
        Some(MT::UnsignedByte) => {
            for i in 0..n {
                let b = get(eoffset + i, 1).map(|s| s[0]).unwrap_or(0);
                sb.push_str(&b.to_string());
                sep(sb, i);
            }
        }
        Some(MT::SignedShort) => {
            for i in 0..n {
                let b = le_i16(data, eoffset + i * 2).unwrap_or(0);
                sb.push_str(&b.to_string());
                sep(sb, i);
            }
        }
        Some(MT::UnsignedShort) => {
            for i in 0..n {
                let b = le_u16(data, eoffset + i * 2).unwrap_or(0);
                sb.push_str(&b.to_string());
                sep(sb, i);
            }
        }
        Some(MT::SignedInt) => {
            for i in 0..n {
                let b = le_i32(data, eoffset + i * 4).unwrap_or(0);
                sb.push_str(&b.to_string());
                sep(sb, i);
            }
        }
        Some(MT::UnsignedInt) => {
            for i in 0..n {
                let b = le_u32(data, eoffset + i * 4).unwrap_or(0);
                sb.push_str(&b.to_string());
                sep(sb, i);
            }
        }
        Some(MT::Float) => {
            for i in 0..n {
                let b = le_f32(data, eoffset + i * 4).unwrap_or(0.0);
                sb.push_str(&float_to_string(b));
                sep(sb, i);
            }
        }
        _ => {
            for i in 0..n {
                let b = get(eoffset + i, 1).map(|s| s[0]).unwrap_or(0);
                let _ = write!(sb, "{b:02X}");
            }
        }
    }
    close_tag(sb, 0, ename, true);
}

// ---------------------------------------------------------------------------------------------
// PSO -> XML
// ---------------------------------------------------------------------------------------------

struct PsoCont<'a> {
    pso: &'a PsoFile,
    structs: HashMap<u32, &'a PsoStructureInfo>,
    enums: HashMap<u32, &'a PsoEnumInfo>,
}

impl<'a> PsoCont<'a> {
    fn new(pso: &'a PsoFile) -> Self {
        let mut structs = HashMap::new();
        let mut enums = HashMap::new();
        if let Some(schema) = &pso.schema_section {
            for e in &schema.entries {
                match e {
                    PsoElementInfo::Enum(ei) => {
                        enums.entry(ei.index_info.name_hash).or_insert(ei);
                    }
                    PsoElementInfo::Structure(si) => {
                        structs.entry(si.index_info.name_hash).or_insert(si);
                    }
                }
            }
        }
        Self {
            pso,
            structs,
            enums,
        }
    }
}

/// Convert a [`PsoFile`] to CodeWalker-style XML.
pub fn pso_to_xml(pso: &PsoFile) -> String {
    let mut sb = String::new();
    sb.push_str(XML_HEADER);
    sb.push('\n');
    if let (Some(_), Some(map)) = (&pso.data_section, &pso.data_map_section) {
        let cont = PsoCont::new(pso);
        pso_write_node(&mut sb, 0, &cont, map.root_id, 0, TagMode::Structure, 0);
    }
    sb
}

/// `Array_Structure` pointer setters used by `WriteArrayNode`.
fn make_array(block_id: u32, offset: u32, count: u16) -> MetaArray {
    let mut p = (block_id & 0xFFF) as u64;
    p = (p & 0xFFFF_FFFF_FFFF_F000) + (block_id & 0xFFF) as u64;
    p = (p & 0xFFFF_FFFF_0000_0FFF) + (((offset << 12) & 0xFFFF_F000) as u64);
    MetaArray {
        pointer: p,
        count1: count,
        count2: count,
        unk1: 0,
    }
}

fn pso_write_node(
    sb: &mut String,
    ind: usize,
    cont: &PsoCont<'_>,
    block_id: i32,
    mut offset: i64,
    tag_mode: TagMode,
    struct_name: u32,
) {
    let pso = cont.pso;
    let Some(block) = pso.block(block_id) else {
        error_xml(sb, ind, &format!("Couldn't find block {block_id}!"));
        return;
    };
    if offset >= block.length as i64 {
        offset >>= 8; // "how to tell when to do this??"
    }
    let boffset = offset + block.offset as i64;
    let struct_name = if struct_name == 0 {
        block.name_hash
    } else {
        struct_name
    };
    let name = hash_string_name(struct_name);
    let Some(info) = cont.structs.get(&struct_name).copied() else {
        error_xml(sb, ind, &format!("Couldn't find structure info {name}!"));
        return;
    };

    match tag_mode {
        TagMode::Structure => open_tag(sb, ind, &name, true, ""),
        TagMode::Item => open_tag(sb, ind, "Item", true, ""),
        TagMode::ItemAndType => open_tag(sb, ind, &format!("Item type=\"{name}\""), true, ""),
        TagMode::None => {}
    }

    let cind = ind + 1;
    for entry in &info.entries {
        if entry.entry_name_hash == type_name::ARRAYINFO {
            continue;
        }
        let ename = hash_string_name(entry.entry_name_hash);
        let eoffset = boffset + entry.data_offset as i64;
        if let Err(e) = pso_write_entry(
            sb, ind, cind, cont, block_id, offset, info, entry, &ename, eoffset,
        ) {
            error_xml(sb, cind, &format!("{ename}: {e}"));
        }
    }

    match tag_mode {
        TagMode::Structure => close_tag(sb, ind, &name, true),
        TagMode::Item | TagMode::ItemAndType => close_tag(sb, ind, "Item", true),
        TagMode::None => {}
    }
}

/// 64-bit big-endian read that swaps each 32-bit half in place (C# `SwapBytes(ulong)`).
fn be_u64_halves(data: &[u8], off: i64) -> Result<u64> {
    Ok(be_u32(data, off)? as u64 | ((be_u32(data, off + 4)? as u64) << 32))
}

#[allow(clippy::too_many_arguments)]
fn pso_write_entry(
    sb: &mut String,
    ind: usize,
    cind: usize,
    cont: &PsoCont<'_>,
    block_id: i32,
    offset: i64,
    sinfo: &PsoStructureInfo,
    entry: &PsoStructureEntryInfo,
    ename: &str,
    eoffset: i64,
) -> Result<()> {
    let pso = cont.pso;
    let data = pso.data();
    let Some(t) = entry.data_type() else {
        error_xml(
            sb,
            cind,
            &format!("{ename}: Unexpected entry DataType: {}", entry.type_),
        );
        return Ok(());
    };
    match t {
        PsoDataType::Array => {
            pso_write_array_node(sb, cind, cont, block_id, offset, entry, sinfo, ename)?
        }
        PsoDataType::Bool => {
            let v = byte_at(data, eoffset)? != 0;
            value_tag(sb, cind, ename, if v { "true" } else { "false" });
        }
        PsoDataType::SByte => value_tag(
            sb,
            cind,
            ename,
            &(byte_at(data, eoffset)? as i8).to_string(),
        ),
        PsoDataType::UByte => value_tag(sb, cind, ename, &byte_at(data, eoffset)?.to_string()),
        PsoDataType::Enum => {
            let enum_info = cont.enums.get(&entry.reference_key).copied();
            match entry.unk_5h {
                0 => {
                    let v = be_i32(data, eoffset)?;
                    let h = enum_info
                        .and_then(|e| e.find_entry(v))
                        .map(|e| e.entry_name_hash)
                        .unwrap_or(0);
                    string_tag(sb, cind, ename, &hash_string_name(h));
                }
                2 => {
                    let v = byte_at(data, eoffset)? as i32;
                    let h = enum_info
                        .and_then(|e| e.find_entry(v))
                        .map(|e| e.entry_name_hash)
                        .unwrap_or(0);
                    string_tag(sb, cind, ename, &hash_string_name(h));
                }
                s => error_xml(sb, cind, &format!("{ename}: Unexpected Enum subtype: {s}")),
            }
        }
        PsoDataType::Flags => {
            let f_entry = entry.reference_key & 0xFFF;
            let f_ent = if f_entry != 0xFFF {
                sinfo.entry(f_entry as i32)
            } else {
                None
            };
            let flags_info = match f_ent {
                Some(fe) if fe.entry_name_hash == type_name::ARRAYINFO => {
                    cont.enums.get(&fe.reference_key).copied()
                }
                _ => None,
            };
            let flags_val: Option<u32> = match entry.unk_5h {
                0 => Some(be_u32(data, eoffset)?),
                1 => Some(be_u16(data, eoffset)? as u32),
                2 => Some(byte_at(data, eoffset)? as u32),
                s => {
                    error_xml(sb, cind, &format!("{ename}: Unexpected Flags subtype: {s}"));
                    None
                }
            };
            if let Some(fv) = flags_val {
                if let Some(fi) = flags_info {
                    let mut fstr = String::new();
                    for fe in &fi.entries {
                        let fmask = 1u32.wrapping_shl(fe.entry_key as u32);
                        if fv & fmask != 0 {
                            if !fstr.is_empty() {
                                fstr.push(' ');
                            }
                            fstr.push_str(&hash_string_name(fe.entry_name_hash));
                        }
                    }
                    string_tag(sb, cind, ename, &fstr);
                } else if fv != 0 {
                    value_tag(sb, cind, ename, &fv.to_string());
                } else {
                    self_closing_tag(sb, cind, ename);
                }
            }
        }
        PsoDataType::Float => value_tag(sb, cind, ename, &float_to_string(be_f32(data, eoffset)?)),
        PsoDataType::Float2 => {
            let (x, y) = (be_f32(data, eoffset)?, be_f32(data, eoffset + 4)?);
            self_closing_tag(
                sb,
                cind,
                &format!(
                    "{ename} x=\"{}\" y=\"{}\"",
                    float_to_string(x),
                    float_to_string(y)
                ),
            );
        }
        PsoDataType::Float3 | PsoDataType::Float3a | PsoDataType::Float4a => {
            let (x, y, z) = (
                be_f32(data, eoffset)?,
                be_f32(data, eoffset + 4)?,
                be_f32(data, eoffset + 8)?,
            );
            self_closing_tag(sb, cind, &format!("{ename} {}", xyz_attrs(x, y, z)));
        }
        PsoDataType::Float4 => {
            let v = [
                be_f32(data, eoffset)?,
                be_f32(data, eoffset + 4)?,
                be_f32(data, eoffset + 8)?,
                be_f32(data, eoffset + 12)?,
            ];
            self_closing_tag(
                sb,
                cind,
                &format!(
                    "{ename} x=\"{}\" y=\"{}\" z=\"{}\" w=\"{}\"",
                    float_to_string(v[0]),
                    float_to_string(v[1]),
                    float_to_string(v[2]),
                    float_to_string(v[3])
                ),
            );
        }
        PsoDataType::SInt => value_tag(sb, cind, ename, &be_i32(data, eoffset)?.to_string()),
        PsoDataType::UInt => match entry.unk_5h {
            0 => value_tag(sb, cind, ename, &be_i32(data, eoffset)?.to_string()),
            1 => value_tag(
                sb,
                cind,
                ename,
                &format!("0x{:08X}", be_u32(data, eoffset)?),
            ),
            s => error_xml(
                sb,
                cind,
                &format!("{ename}: Unexpected Integer subtype: {s}"),
            ),
        },
        PsoDataType::Long => value_tag(sb, cind, ename, &be_u64_halves(data, eoffset)?.to_string()),
        PsoDataType::Map => pso_write_map_node(sb, ind, cont, eoffset, entry, sinfo, ename)?,
        PsoDataType::SShort => value_tag(sb, cind, ename, &be_i16(data, eoffset)?.to_string()),
        PsoDataType::UShort => value_tag(sb, cind, ename, &be_u16(data, eoffset)?.to_string()),
        PsoDataType::HFloat => value_tag(sb, cind, ename, &be_i16(data, eoffset)?.to_string()),
        PsoDataType::String => {
            let s = pso_string_value(pso, entry, eoffset)?
                .map(|s| xml_escape(&s))
                .unwrap_or_default();
            string_tag(sb, cind, ename, &s);
        }
        PsoDataType::Structure => match entry.unk_5h {
            0 => {
                open_tag(sb, cind, ename, true, "");
                pso_write_node(
                    sb,
                    cind,
                    cont,
                    block_id,
                    offset + entry.data_offset as i64,
                    TagMode::None,
                    entry.reference_key,
                );
                close_tag(sb, cind, ename, true);
            }
            3 | 4 => {
                let ptr = PsoPointer::read_be(data, eoffset)?;
                let pbid = ptr.block_id() as i32;
                let map = pso.data_map_section.as_ref();
                let ok = pbid > 0 && map.map(|m| pbid <= m.entries_count as i32).unwrap_or(false);
                if ok {
                    let typename = pso
                        .block(pbid)
                        .map(|b| hash_string_name(b.name_hash))
                        .unwrap_or_default();
                    open_tag(sb, cind, &format!("{ename} type=\"{typename}\""), true, "");
                    pso_write_node(
                        sb,
                        cind,
                        cont,
                        ptr.block_id() as i32,
                        ptr.item_offset() as i64,
                        TagMode::None,
                        entry.reference_key,
                    );
                    close_tag(sb, cind, ename, true);
                } else {
                    self_closing_tag(sb, cind, ename);
                }
            }
            s => error_xml(
                sb,
                cind,
                &format!("{ename}: Unexpected Structure subtype: {s}"),
            ),
        },
    }
    Ok(())
}

/// `GetStringValue`: `Ok(None)` for unknown string subtypes.
fn pso_string_value(
    pso: &PsoFile,
    entry: &PsoStructureEntryInfo,
    eoffset: i64,
) -> Result<Option<String>> {
    let data = pso.data();
    Ok(match entry.unk_5h {
        0 => {
            let len = ((entry.reference_key >> 16) & 0xFFFF) as usize;
            let b = slice_at(data, eoffset, len)?;
            Some(
                b.iter()
                    .filter(|&&c| c != 0)
                    .map(|&c| if c < 128 { c as char } else { '?' })
                    .collect(),
            )
        }
        1 | 2 => {
            let p = be_u64_halves(data, eoffset)?;
            pso.string_data_pointer(p)
        }
        3 => {
            let cp = MetaArray::read_be(data, eoffset)?;
            Some(pso.string_char_pointer(&cp).unwrap_or_default())
        }
        7 | 8 => Some(hash_string(be_u32(data, eoffset)?)),
        _ => None,
    })
}

#[allow(clippy::too_many_arguments)]
fn pso_write_array_node(
    sb: &mut String,
    ind: usize,
    cont: &PsoCont<'_>,
    block_id: i32,
    offset: i64,
    entry: &PsoStructureEntryInfo,
    estruct: &PsoStructureInfo,
    ename: &str,
) -> Result<()> {
    let pso = cont.pso;
    let data = pso.data();
    let block = pso
        .block(block_id)
        .ok_or_else(|| Error::invalid("array block not found"))?;
    let boffset = offset + block.offset as i64;
    let eoffset = boffset + entry.data_offset as i64;
    let mut a_offset = offset + entry.data_offset as i64;
    let mut ab_offset = a_offset + block.offset as i64;
    let mut a_block_id = block_id;
    let mut a_count = (entry.reference_key >> 16) & 0xFFFF;
    let mut arr_struc = make_array(a_block_id as u32, a_offset as u32, a_count as u16);
    let aind = ind + 1;
    let mut arr_tag = ename.to_string();
    let mut arr_ent_ind = entry.reference_key & 0xFFFF;
    if arr_ent_ind >= estruct.entries_count.max(0) as u32 {
        arr_ent_ind = entry.reference_key & 0xFFF;
    }
    let Some(arr_entry) = estruct.entry(arr_ent_ind as i32) else {
        error_xml(sb, ind, &format!("ARRAYINFO not found for {ename}!"));
        return Ok(());
    };

    let mut embedded = true;
    let read_ptr_array = |sb_err: &mut String| -> Result<Option<MetaArray>> {
        let _ = sb_err;
        Ok(Some(MetaArray::read_be(data, eoffset)?))
    };
    let mut load_array = false;
    match entry.unk_5h {
        0 => load_array = true,
        1 | 2 | 129 => {}
        4 => {
            if arr_entry.unk_5h == 3 {
                load_array = true;
            }
        }
        s => error_xml(
            sb,
            ind,
            &format!("{ename}: WIP! Unsupported Array subtype: {s}"),
        ),
    }
    if load_array {
        if let Some(a) = read_ptr_array(sb)? {
            arr_struc = a;
        }
        a_block_id = arr_struc.data_id() as i32;
        a_offset = arr_struc.data_offset() as i64;
        a_count = arr_struc.count1 as u32;
        if let Some(ab) = pso.block(a_block_id) {
            ab_offset = a_offset + ab.offset as i64;
        }
        embedded = false;
    }
    let _ = embedded;

    match arr_entry.data_type() {
        Some(PsoDataType::Array) => {
            let rk0 = (entry.reference_key >> 16) & 0xFFFF;
            if rk0 > 0 {
                a_offset = offset + entry.data_offset as i64;
                open_tag(sb, ind, &arr_tag, true, "");
                for _ in 0..rk0 {
                    pso_write_array_node(
                        sb, aind, cont, block_id, a_offset, arr_entry, estruct, "Item",
                    )?;
                    a_offset += 16;
                }
                close_tag(sb, ind, ename, true);
            } else {
                self_closing_tag(sb, ind, &arr_tag);
            }
        }
        Some(PsoDataType::Structure) => {
            if arr_entry.unk_5h == 3 {
                let arr = MetaArray::read_be(data, eoffset)?;
                a_block_id = arr.data_id() as i32;
                a_offset = arr.data_offset() as i64;
                a_count = arr.count1 as u32;
                if a_count > 0 {
                    let ptrs = pso.pointer_array(&arr).unwrap_or_default();
                    open_tag(sb, ind, &arr_tag, true, "");
                    for p in ptrs {
                        if p.pointer == 0 {
                            self_closing_tag(sb, aind, "Item");
                        } else {
                            pso_write_node(
                                sb,
                                aind,
                                cont,
                                p.block_id() as i32,
                                p.item_offset() as i64,
                                TagMode::ItemAndType,
                                0,
                            );
                        }
                    }
                    close_tag(sb, ind, ename, true);
                }
            }
            let _ = write!(
                arr_tag,
                " itemType=\"{}\"",
                hash_string_name(arr_entry.reference_key)
            );
            if a_count > 0 {
                let a_block = pso.block(a_block_id);
                let atyp = cont.structs.get(&arr_entry.reference_key).copied();
                match a_block {
                    None => error_xml(
                        sb,
                        ind,
                        &format!("{ename}: Array block not found: {a_block_id}"),
                    ),
                    Some(ab) if ab.name_hash != type_name::PSO_POINTER => {
                        open_tag(sb, ind, &arr_tag, true, "");
                        match atyp {
                            None => error_xml(
                                sb,
                                ind,
                                &format!(
                                    "{ename}: Array type not found: {}",
                                    hash_string(arr_entry.reference_key)
                                ),
                            ),
                            Some(atyp) => {
                                for n in 0..a_count {
                                    pso_write_node(
                                        sb,
                                        aind,
                                        cont,
                                        a_block_id,
                                        a_offset,
                                        TagMode::Item,
                                        arr_entry.reference_key,
                                    );
                                    a_offset += atyp.structure_length as i64;
                                    if n + 1 < a_count && a_offset >= ab.length as i64 {
                                        break;
                                    }
                                }
                            }
                        }
                        close_tag(sb, ind, ename, true);
                    }
                    Some(_) => {} // pointer arrays are handled above
                }
            } else {
                self_closing_tag(sb, ind, &arr_tag);
            }
        }
        Some(PsoDataType::String) => match arr_entry.unk_5h {
            7 | 8 => {
                let arr = MetaArray::read_be(data, eoffset)?;
                let v = pso.hash_array(&arr).unwrap_or_default();
                write_item_array(sb, &v, ind, ename, |h| hash_string(*h));
            }
            2 => {
                let arr = MetaArray::read_be(data, eoffset)?;
                let mut strs = Vec::new();
                if arr.count1 > 0 && arr.pointer > 0 {
                    let off = pso
                        .array_data_offset(&arr)
                        .ok_or_else(|| Error::invalid("string array block not found"))?;
                    for i in 0..arr.count1 as i64 {
                        let p = be_u64_halves(data, off as i64 + i * 8)?;
                        strs.push(pso.string_data_pointer(p).unwrap_or_default());
                    }
                }
                write_string_item_array(sb, &strs, ind, ename);
            }
            3 => {
                let arr = MetaArray::read_be(data, eoffset)?;
                let mut strs = Vec::new();
                if arr.count1 > 0 && arr.pointer > 0 {
                    let off = pso
                        .array_data_offset(&arr)
                        .ok_or_else(|| Error::invalid("string array block not found"))?;
                    for i in 0..arr.count1 as i64 {
                        let cp = MetaArray::read_be(data, off as i64 + i * 16)?;
                        strs.push(pso.string_char_pointer(&cp).unwrap_or_default());
                    }
                }
                write_string_item_array(sb, &strs, ind, ename);
            }
            s => error_xml(
                sb,
                ind,
                &format!("{ename}: Unexpected String array subtype: {s}"),
            ),
        },
        Some(PsoDataType::Float2) => {
            a_count = (entry.reference_key >> 16) & 0xFFFF;
            let mut v = Vec::new();
            for i in 0..a_count as i64 {
                v.push((
                    be_f32(data, eoffset + i * 8)?,
                    be_f32(data, eoffset + i * 8 + 4)?,
                ));
            }
            write_raw_array(
                sb,
                &v,
                ind,
                ename,
                |(x, y)| format!("{}, {}", float_to_string(*x), float_to_string(*y)),
                1,
            );
        }
        Some(PsoDataType::Float3) => {
            // aligned as Vector4; only XYZ are output
            let mut v = Vec::new();
            for i in 0..a_count as i64 {
                v.push((
                    be_f32(data, eoffset + i * 16)?,
                    be_f32(data, eoffset + i * 16 + 4)?,
                    be_f32(data, eoffset + i * 16 + 8)?,
                ));
            }
            write_raw_array(sb, &v, ind, ename, |(x, y, z)| vec3_string(*x, *y, *z), 1);
        }
        Some(PsoDataType::UByte) | Some(PsoDataType::Bool) => {
            let b = if a_count > 0 {
                slice_at(data, ab_offset, a_count as usize)?.to_vec()
            } else {
                Vec::new()
            };
            write_raw_array(sb, &b, ind, ename, |x| x.to_string(), 10);
        }
        Some(PsoDataType::Float) => {
            let arr = MetaArray {
                pointer: arr_struc.pointer,
                count1: arr_struc.count1,
                count2: arr_struc.count1,
                unk1: 0,
            };
            let v = pso.float_array(&arr).unwrap_or_default();
            write_raw_array(sb, &v, ind, ename, |x| float_to_string(*x), 10);
        }
        Some(PsoDataType::UShort) => {
            let v = pso.ushort_array(&arr_struc).unwrap_or_default();
            write_raw_array(sb, &v, ind, ename, |x| x.to_string(), 10);
        }
        Some(PsoDataType::UInt) | Some(PsoDataType::SInt) => {
            let arr = MetaArray {
                pointer: arr_struc.pointer,
                count1: arr_struc.count1,
                count2: arr_struc.count1,
                unk1: 0,
            };
            let v = pso.uint_array(&arr).unwrap_or_default();
            write_raw_array(sb, &v, ind, ename, |x| x.to_string(), 10);
        }
        Some(PsoDataType::Enum) => {
            let arr = MetaArray::read_be(data, eoffset)?;
            let v = pso.uint_array(&arr).unwrap_or_default();
            let def = cont.enums.get(&arr_entry.reference_key).copied();
            write_item_array(sb, &v, ind, ename, |ie| {
                let h = def
                    .and_then(|d| d.find_entry(*ie as i32))
                    .map(|e| e.entry_name_hash)
                    .unwrap_or(0);
                hash_string_name(h)
            });
        }
        _ => error_xml(
            sb,
            ind,
            &format!(
                "{ename}: WIP! Unsupported array entry DataType: {}",
                arr_entry.type_
            ),
        ),
    }
    Ok(())
}

fn pso_write_map_node(
    sb: &mut String,
    ind: usize,
    cont: &PsoCont<'_>,
    eoffset: i64,
    entry: &PsoStructureEntryInfo,
    sinfo: &PsoStructureInfo,
    ename: &str,
) -> Result<()> {
    let cind = ind + 1;
    let pso = cont.pso;
    let data = pso.data();
    if entry.unk_5h != 1 {
        error_xml(
            sb,
            cind,
            &format!("{ename}: Unexpected Map subtype: {}", entry.unk_5h),
        );
        return Ok(());
    }
    let mapidx1 = (entry.reference_key & 0xFFFF) as usize;
    let mapidx2 = ((entry.reference_key >> 16) & 0xFFFF) as usize;
    if sinfo.entries.get(mapidx1).is_none() || sinfo.entries.get(mapidx2).is_none() {
        return Err(Error::invalid("map reference entries out of range"));
    }
    let x1 = be_i32(data, eoffset)?;
    let mut sptr = MetaArray::read_be(data, eoffset + 8)?;
    if x1 != 0x100_0000 {
        let c2 = be_u16(data, eoffset + 2)?;
        let ptr = be_u64_halves(data, eoffset + 16)?;
        sptr = MetaArray {
            pointer: ptr,
            count1: c2,
            count2: c2,
            unk1: 0,
        };
    }
    let x_block_id = sptr.data_id() as i32;
    let mut x_offset = sptr.data_offset() as i64;
    let x_count1 = sptr.count1 as i64;
    let x_block = pso.block(x_block_id);
    if x_block.is_none() && x_count1 > 0 {
        error_xml(
            sb,
            cind,
            &format!("{ename}: Couldn't find Map xBlock: {x_block_id}"),
        );
        return Ok(());
    }
    let (Some(x_block), true) = (x_block, x_count1 > 0) else {
        self_closing_tag(sb, cind, ename);
        return Ok(());
    };
    let x_struct = cont.structs.get(&x_block.name_hash).copied();
    let xind = ind + 1;
    let aind = ind + 2;
    let k_entry = x_struct.and_then(|s| s.find_entry(mn("Key")));
    let i_entry = x_struct.and_then(|s| s.find_entry(mn("Item")));
    if x_offset >= x_block.length as i64 {
        x_offset >>= 8;
    }
    let Some(x_struct) = x_struct else {
        if x_block.name_hash == 0 {
            self_closing_tag(sb, cind, ename);
        } else {
            error_xml(
                sb,
                aind,
                &format!(
                    "{ename}: Map struct type not found: {}",
                    hash_string_name(x_block.name_hash)
                ),
            );
        }
        return Ok(());
    };
    let (Some(k_entry), Some(i_entry)) = (k_entry, i_entry) else {
        error_xml(
            sb,
            aind,
            &format!("{ename}: Map Key/Item entries not found!"),
        );
        return Ok(());
    };
    if k_entry.data_type() != Some(PsoDataType::String) {
        error_xml(sb, aind, &format!("{ename}: Map Key was not a string!"));
        return Ok(());
    }
    if !matches!(
        i_entry.data_type(),
        Some(PsoDataType::Structure) | Some(PsoDataType::String)
    ) {
        error_xml(
            sb,
            aind,
            &format!("{ename}: Map Item was not a structure or string!"),
        );
        return Ok(());
    }
    open_tag(sb, xind, ename, true, "");
    for _ in 0..x_count1 {
        if x_offset >= x_block.length as i64 {
            error_xml(
                sb,
                aind,
                &format!("Offset out of range! Count is {x_count1}"),
            );
            break;
        }
        let s_offset = x_offset + x_block.offset as i64;
        let k_offset = s_offset + k_entry.data_offset as i64;
        let i_offset = s_offset + i_entry.data_offset as i64;
        let k_str = pso_string_value(pso, k_entry, k_offset)?.unwrap_or_default();
        if i_entry.data_type() == Some(PsoDataType::String) {
            let i_str = pso_string_value(pso, i_entry, i_offset)?.unwrap_or_default();
            open_tag(
                sb,
                aind,
                &format!("Item type=\"String\" key=\"{k_str}\""),
                false,
                "",
            );
            sb.push_str(&xml_escape(&i_str));
            close_tag(sb, 0, "Item", true);
        } else if i_entry.reference_key != 0 {
            let v_offset = x_offset + i_entry.data_offset as i64;
            open_tag(
                sb,
                aind,
                &format!(
                    "Item type=\"{}\" key=\"{k_str}\"",
                    hash_string_name(i_entry.reference_key)
                ),
                true,
                "",
            );
            pso_write_node(
                sb,
                aind,
                cont,
                x_block_id,
                v_offset,
                TagMode::None,
                i_entry.reference_key,
            );
            close_tag(sb, aind, "Item", true);
        } else {
            let iptr = PsoPointer::read_be(data, i_offset)?;
            match pso.block(iptr.block_id() as i32) {
                None => error_xml(
                    sb,
                    aind,
                    &format!("{ename}: Could not find iBlock for Map entry!"),
                ),
                Some(ib) => {
                    let istr = format!(
                        "Item type=\"{}\" key=\"{k_str}\"",
                        hash_string_name(ib.name_hash)
                    );
                    let istruc = cont.structs.get(&ib.name_hash).copied();
                    open_tag(sb, aind, &istr, true, "");
                    if istruc.map(|s| s.entries_count) != Some(0) {
                        pso_write_node(
                            sb,
                            aind,
                            cont,
                            iptr.block_id() as i32,
                            iptr.item_offset() as i64,
                            TagMode::None,
                            0,
                        );
                    }
                    close_tag(sb, aind, "Item", true);
                }
            }
        }
        x_offset += x_struct.structure_length as i64;
    }
    close_tag(sb, xind, ename, true);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// RBF -> XML
// ---------------------------------------------------------------------------------------------

/// Convert an [`RbfFile`] to CodeWalker-style XML.
pub fn rbf_to_xml(rbf: &RbfFile) -> String {
    let mut sb = String::new();
    sb.push_str(XML_HEADER);
    sb.push('\n');
    rbf_write_node(&mut sb, 0, &rbf.root);
    sb
}

fn rbf_write_node(sb: &mut String, ind: usize, rs: &RbfStructure) {
    let mut att_str = String::new();
    for attr in &rs.attributes {
        match attr {
            RbfNode::String { name, value } => {
                let _ = write!(att_str, " {name}=\"{}\"", xml_escape(value));
            }
            RbfNode::Float { name, value } => {
                let _ = write!(att_str, " {name}=\"{}\"", float_to_string(*value));
            }
            RbfNode::Uint32 { name, value } => {
                let _ = write!(att_str, " {name}=\"{value}\"");
            }
            RbfNode::Boolean { name, value } => {
                let _ = write!(
                    att_str,
                    " {name}=\"{}\"",
                    if *value { "True" } else { "False" }
                );
            }
            _ => {}
        }
    }

    if rs.children.is_empty() {
        self_closing_tag(sb, ind, &format!("{}{att_str}", rs.name));
        return;
    }

    let cind = ind + 1;
    let oneline =
        rs.children.len() == 1 && rs.children[0].name().is_none() && rs.attributes.is_empty();
    open_tag(sb, ind, &format!("{}{att_str}", rs.name), !oneline, "");

    for child in &rs.children {
        match child {
            RbfNode::Bytes(bytes) => {
                let content = match rs.find_attribute("content") {
                    Some(RbfNode::String { value, .. }) => Some(value.as_str()),
                    _ => None,
                };
                match content {
                    Some("char_array") => {
                        for k in bytes {
                            indent(sb, cind);
                            let _ = writeln!(sb, "{k}");
                        }
                    }
                    Some("short_array") => {
                        for c in bytes.as_chunks::<2>().0 {
                            indent(sb, cind);
                            let _ = writeln!(sb, "{}", u16::from_le_bytes([c[0], c[1]]));
                        }
                    }
                    Some(other) => {
                        error_xml(sb, cind, &format!("Unexpected content type: {other}"))
                    }
                    None => {
                        // ASCII text with the trailing null terminator removed
                        let n = bytes.len().saturating_sub(1);
                        let s: String = bytes[..n]
                            .iter()
                            .map(|&c| if c < 128 { c as char } else { '?' })
                            .collect();
                        sb.push_str(&xml_escape(&s));
                    }
                }
            }
            RbfNode::Float { name, value } => value_tag(sb, cind, name, &float_to_string(*value)),
            RbfNode::String { name, value } => string_tag(sb, cind, name, &xml_escape(value)),
            RbfNode::Structure(s) => rbf_write_node(sb, cind, s),
            RbfNode::Uint32 { name, value } => value_tag(sb, cind, name, &format!("0x{value:X}")),
            RbfNode::Boolean { name, value } => {
                value_tag(sb, cind, name, if *value { "True" } else { "False" })
            }
            RbfNode::Float3 { name, x, y, z } => {
                self_closing_tag(sb, cind, &format!("{name} {}", xyz_attrs(*x, *y, *z)))
            }
        }
    }

    close_tag(sb, if oneline { 0 } else { ind }, &rs.name, true);
}
