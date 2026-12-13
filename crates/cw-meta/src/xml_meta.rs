//! XML -> Meta (`XmlMeta.cs`): rebuild a [`Meta`] from CodeWalker style XML using the built-in
//! structure schemas, then write it as an RSC7 resource.

use cw_core::{Error, Result};
use roxmltree::Node;

use crate::meta::{
    Meta, MetaEnumInfo, MetaStructureEntryDataType as T, MetaStructureEntryInfo, MetaStructureInfo,
    type_name,
};
use crate::meta_build::{MetaBuilder, meta_to_resource_bytes};
use crate::names::mn;
use crate::schema;
use crate::xml_util::*;

/// Parse Meta XML into a [`Meta`] (`XmlMeta.GetMeta`).
pub fn xml_to_meta(xml: &str) -> Result<Meta> {
    let doc = parse_doc(xml)?;
    let root = doc.root_element();
    let mut mb = MetaBuilder::new();
    traverse(root, &mut mb, 0, true)?;
    let name = root.attribute("name").unwrap_or("");
    Ok(mb.get_meta(name))
}

/// Meta XML -> complete RSC7 resource bytes (`XmlMeta.GetRSCData`, version 2).
pub fn xml_to_meta_bytes(xml: &str) -> Result<Vec<u8>> {
    let meta = xml_to_meta(xml)?;
    if meta.data_blocks.is_empty() {
        return Err(Error::invalid("XML produced no data"));
    }
    meta_to_resource_bytes(&meta)
}

/// Pending array headers written after all entries were traversed (`ArrayResults`).
#[derive(Default)]
struct ArrayResults {
    writes: Vec<(usize, [u8; 16])>,
}

fn put_bytes(data: &mut [u8], off: usize, b: &[u8]) -> Result<()> {
    let end = off.checked_add(b.len());
    match end {
        Some(e) if e <= data.len() => {
            data[off..e].copy_from_slice(b);
            Ok(())
        }
        _ => Err(Error::invalid(format!(
            "value at offset {off} exceeds structure size {}",
            data.len()
        ))),
    }
}

fn traverse(
    node: Node<'_, '_>,
    mb: &mut MetaBuilder,
    mut ty: u32,
    is_root: bool,
) -> Result<Option<Vec<u8>>> {
    if ty == 0 {
        ty = get_hash(node.tag_name().name());
    }
    let Some(infos) = schema::meta_structure_info(ty) else {
        return Ok(None);
    };
    let mut data = vec![0u8; infos.structure_size.max(0) as usize];
    let mut results = ArrayResults::default();
    let mut arr_entry = MetaStructureEntryInfo::default();
    if is_root {
        mb.ensure_block(ty);
    }
    for entry in &infos.entries {
        if entry.entry_name_hash == type_name::ARRAYINFO {
            arr_entry = *entry;
            continue;
        }
        let Some(cnode) = entry_node(node, entry.entry_name_hash) else {
            continue;
        };
        let off = entry.data_offset.max(0) as usize;
        let Some(dt) = entry.data_type() else {
            continue;
        };
        match dt {
            T::Array => traverse_array(cnode, mb, &arr_entry, off, &mut results)?,
            T::ArrayOfBytes => parsed_array_of_bytes(cnode, &mut data, entry, &arr_entry)?,
            T::ArrayOfChars => {
                let text = inner_text(cnode);
                for (i, c) in text.chars().enumerate() {
                    put_bytes(&mut data, off + i, &[c as u32 as u8])?;
                }
            }
            T::Boolean => {
                let v = attr(cnode, "value")?;
                data[off] = if v == "false" { 0 } else { 1 };
            }
            T::ByteEnum => put_bytes(&mut data, off, &[parse_u8(attr(cnode, "value")?)?])?,
            T::CharPointer => {
                let text = inner_text(cnode);
                if !text.is_empty() {
                    let ptr = mb.add_string_ptr(&text);
                    put_bytes(&mut data, off, &ptr.to_bytes())?;
                }
            }
            T::DataBlockPointer => {
                let text = inner_text(cnode);
                let mut bytes = Vec::new();
                for t in text.trim().split([' ', '\n']).filter(|s| !s.is_empty()) {
                    if let Ok(v) = u8::from_str_radix(t.trim(), 16) {
                        bytes.push(v);
                    }
                }
                let ptr = mb.add_data_block_ptr(&bytes, type_name::BYTE);
                put_bytes(&mut data, off, &ptr.to_le_bytes())?;
            }
            T::Float => put_bytes(&mut data, off, &attr_f32(cnode, "value")?.to_le_bytes())?,
            T::FloatXyz => {
                for (i, a) in ["x", "y", "z"].iter().enumerate() {
                    put_bytes(&mut data, off + i * 4, &attr_f32(cnode, a)?.to_le_bytes())?;
                }
            }
            T::FloatXyzw => {
                for (i, a) in ["x", "y", "z", "w"].iter().enumerate() {
                    put_bytes(&mut data, off + i * 4, &attr_f32(cnode, a)?.to_le_bytes())?;
                }
            }
            T::Hash => {
                let h = get_hash(&inner_text(cnode));
                put_bytes(&mut data, off, &h.to_le_bytes())?;
            }
            T::IntEnum | T::IntFlags1 | T::IntFlags2 | T::ShortFlags => {
                if entry.reference_key != 0
                    && let Some(ei) = schema::meta_enum_info(entry.reference_key)
                {
                    mb.add_enum_info(ei.enum_name_hash);
                }
                let v = get_enum_int(entry.reference_key, &inner_text(cnode), dt);
                if dt == T::ShortFlags {
                    put_bytes(&mut data, off, &(v as i16).to_le_bytes())?;
                } else {
                    put_bytes(&mut data, off, &v.to_le_bytes())?;
                }
            }
            T::SignedByte => put_bytes(&mut data, off, &[parse_i8(attr(cnode, "value")?)? as u8])?,
            T::SignedInt => put_bytes(
                &mut data,
                off,
                &parse_i32(attr(cnode, "value")?)?.to_le_bytes(),
            )?,
            T::SignedShort => put_bytes(
                &mut data,
                off,
                &parse_i16(attr(cnode, "value")?)?.to_le_bytes(),
            )?,
            T::Structure => {
                if let Some(s) = traverse(cnode, mb, entry.reference_key, false)? {
                    put_bytes(&mut data, off, &s)?;
                }
            }
            T::StructurePointer => {} // TODO (as in CodeWalker)
            T::UnsignedByte => put_bytes(&mut data, off, &[parse_u8(attr(cnode, "value")?)?])?,
            T::UnsignedInt => {
                let v = attr(cnode, "value")?;
                let val = if entry.entry_name_hash == mn("color") {
                    parse_hex_u32(v)?
                } else {
                    parse_u32(v)?
                };
                put_bytes(&mut data, off, &val.to_le_bytes())?;
            }
            T::UnsignedShort => put_bytes(
                &mut data,
                off,
                &parse_u16(attr(cnode, "value")?)?.to_le_bytes(),
            )?,
        }
    }
    for (o, b) in &results.writes {
        put_bytes(&mut data, *o, b)?;
    }
    mb.add_structure_info(infos.structure_name_hash);
    if is_root {
        mb.add_item(ty, &data);
    }
    Ok(Some(data))
}

fn parsed_array_of_bytes(
    node: Node<'_, '_>,
    data: &mut [u8],
    entry: &MetaStructureEntryInfo,
    arr_entry: &MetaStructureEntryInfo,
) -> Result<()> {
    let mut off = entry.data_offset.max(0) as usize;
    let text = inner_text(node);
    let split: Vec<&str> = tokens(&text).collect();
    match arr_entry.data_type() {
        Some(T::SignedByte) => {
            for s in split {
                if let Ok(v) = s.parse::<i8>() {
                    put_bytes(data, off, &[v as u8])?;
                    off += 1;
                }
            }
        }
        Some(T::UnsignedByte) => {
            for s in split {
                if let Ok(v) = s.parse::<u8>() {
                    put_bytes(data, off, &[v])?;
                    off += 1;
                }
            }
        }
        Some(T::SignedShort) => {
            for s in split {
                if let Ok(v) = s.parse::<i16>() {
                    put_bytes(data, off, &v.to_le_bytes())?;
                    off += 2;
                }
            }
        }
        Some(T::UnsignedShort) => {
            for s in split {
                if let Ok(v) = s.parse::<u16>() {
                    put_bytes(data, off, &v.to_le_bytes())?;
                    off += 2;
                }
            }
        }
        Some(T::SignedInt) => {
            for s in split {
                if let Ok(v) = s.parse::<i32>() {
                    put_bytes(data, off, &v.to_le_bytes())?;
                    off += 4;
                }
            }
        }
        Some(T::UnsignedInt) => {
            for s in split {
                if let Ok(v) = s.parse::<u32>() {
                    put_bytes(data, off, &v.to_le_bytes())?;
                    off += 4;
                }
            }
        }
        Some(T::Float) => {
            for s in split {
                if let Ok(v) = parse_float(s) {
                    put_bytes(data, off, &v.to_le_bytes())?;
                    off += 4;
                }
            }
        }
        _ => {
            // expecting a hex string
            let compact = text.trim().replace(' ', "");
            for c in chunks(&compact, 2) {
                let v = u8::from_str_radix(c, 16)
                    .map_err(|_| Error::invalid(format!("invalid hex byte '{c}'")))?;
                put_bytes(data, off, &[v])?;
                off += 1;
            }
        }
    }
    Ok(())
}

fn traverse_array(
    node: Node<'_, '_>,
    mb: &mut MetaBuilder,
    arr_entry: &MetaStructureEntryInfo,
    offset: usize,
    results: &mut ArrayResults,
) -> Result<()> {
    let arr = match arr_entry.data_type() {
        Some(T::Structure) => {
            let ty = arr_entry.reference_key;
            let mut strucs: Vec<Vec<u8>> = Vec::new();
            for c in elements(node) {
                if let Some(s) = traverse(c, mb, ty, false)? {
                    strucs.push(s);
                }
            }
            mb.add_item_array_ptr(ty, &strucs)
        }
        Some(T::StructurePointer) => {
            let mut ptrs = Vec::new();
            for c in elements(node) {
                let ty = get_hash(attr(c, "type")?);
                if let Some(s) = traverse(c, mb, ty, false)? {
                    ptrs.push(mb.add_item_ptr(ty, &s));
                }
            }
            mb.add_pointer_array(&ptrs)
        }
        Some(T::UnsignedInt) => {
            let v = split_ws(&inner_text(node))
                .map(parse_u32)
                .collect::<Result<Vec<_>>>()?;
            mb.add_uint_array_ptr(&v)
        }
        Some(T::UnsignedShort) => {
            let v = split_ws(&inner_text(node))
                .map(parse_u16)
                .collect::<Result<Vec<_>>>()?;
            mb.add_ushort_array_ptr(&v)
        }
        Some(T::UnsignedByte) => {
            let v = split_ws(&inner_text(node))
                .map(parse_u8)
                .collect::<Result<Vec<_>>>()?;
            mb.add_byte_array_ptr(&v)
        }
        Some(T::Float) => {
            let v = split_ws(&inner_text(node))
                .map(parse_float)
                .collect::<Result<Vec<_>>>()?;
            mb.add_float_array_ptr(&v)
        }
        Some(T::FloatXyz) => {
            let items = raw_vector3_array(node)?;
            mb.add_padded_vector3_array_ptr(&items)
        }
        Some(T::Hash) => {
            let v: Vec<u32> = elements(node).map(|c| get_hash(&inner_text(c))).collect();
            mb.add_hash_array_ptr(&v)
        }
        _ => return Ok(()), // CharPointer / DataBlockPointer arrays: TODO in CodeWalker
    };
    results.writes.push((offset, arr.to_bytes()));
    Ok(())
}

fn split_ws(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c.is_whitespace())
        .filter(|t| !t.is_empty())
}

fn raw_vector3_array(node: Node<'_, '_>) -> Result<Vec<[f32; 4]>> {
    let mut items = Vec::new();
    let mut w = 0f32;
    let item_nodes: Vec<Node<'_, '_>> = elements(node)
        .filter(|c| c.tag_name().name() == "Item")
        .collect();
    if !item_nodes.is_empty() {
        for c in item_nodes {
            let text = inner_text(c);
            let strs: Vec<&str> = text.split(',').collect();
            if strs.len() >= 3 {
                let x = parse_float(strs[0].trim())?;
                let y = parse_float(strs[1].trim())?;
                let z = parse_float(strs[2].trim())?;
                if strs.len() >= 4 {
                    w = parse_float(strs[3].trim())?;
                }
                items.push([x, y, z, w]);
            }
        }
    } else {
        let text = inner_text(node);
        for line in text.split('\n') {
            let s = line.trim();
            if s.is_empty() {
                continue;
            }
            let mut v = [0f32; 3];
            let mut c = 0;
            for t in s.split([' ', '\t']).filter(|t| !t.trim().is_empty()) {
                let f = parse_float(t.trim())?;
                if c < 3 {
                    v[c] = f;
                }
                c += 1;
            }
            if c >= 3 {
                items.push([v[0], v[1], v[2], w]);
            }
        }
    }
    Ok(items)
}

/// `GetEnumInt`: a number, an enum entry name, or comma separated flag names.
pub(crate) fn get_enum_int(ty: u32, s: &str, dt: T) -> i32 {
    if let Ok(v) = s.trim().parse::<i32>() {
        return v;
    }
    let Some(infos) = schema::meta_enum_info(ty) else {
        return 0;
    };
    enum_lookup(infos, s, matches!(dt, T::IntFlags1 | T::IntFlags2))
}

fn enum_lookup(infos: &MetaEnumInfo, s: &str, is_flags: bool) -> i32 {
    if is_flags {
        let mut val = 0i32;
        for part in s.split(',').filter(|p| !p.is_empty()) {
            let name = get_hash(part.trim());
            if let Some(e) = infos.entries.iter().find(|e| e.entry_name_hash == name) {
                val = val.wrapping_add(1i32.wrapping_shl(e.entry_value as u32));
            }
        }
        val
    } else {
        let name = get_hash(s);
        infos
            .entries
            .iter()
            .find(|e| e.entry_name_hash == name)
            .map(|e| e.entry_value)
            .unwrap_or(0)
    }
}

#[allow(dead_code)]
fn _unused(_: &MetaStructureInfo) {}
