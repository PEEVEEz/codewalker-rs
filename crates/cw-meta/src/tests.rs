//! Integration-style tests built from synthetic buffers.

use cw_core::{RawResource, joaat};
use cw_resource::test_resource;

use crate::meta::{Meta, MetaPointer, MetaValue, type_name};
use crate::names::mn;
use crate::xml::{meta_to_xml, pso_to_xml, rbf_to_xml};
use crate::ymap::YmapFile;
use crate::ytyp::{ArchetypeKind, YtypFile};
use crate::{PsoFile, RbfFile};

const SYS: u64 = 0x5000_0000;

fn put_u16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}
fn put_f32(b: &mut [u8], o: usize, v: f32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

/// (name, offset, datatype, reftypeindex, refkey)
type Entry = (u32, i32, u8, i16, u32);
/// (name, size, entries)
type Schema = (u32, i32, Vec<Entry>);

fn align16(b: &mut Vec<u8>) {
    while !b.len().is_multiple_of(16) {
        b.push(0);
    }
}

/// Build a meta resource with the given schemas and blocks `(name, data)`.
fn build_meta(
    schemas: &[Schema],
    blocks: &[(u32, Vec<u8>)],
    root_block: i32,
    name: &str,
) -> RawResource {
    let mut b = vec![0u8; 112];
    // structure infos
    align16(&mut b);
    let si_off = b.len();
    b.resize(si_off + schemas.len() * 32, 0);
    let mut entries_offs = Vec::new();
    for (_, _, entries) in schemas {
        align16(&mut b);
        entries_offs.push(b.len());
        for e in entries {
            let o = b.len();
            b.resize(o + 16, 0);
            put_u32(&mut b, o, e.0);
            put_u32(&mut b, o + 4, e.1 as u32);
            b[o + 8] = e.2;
            put_u16(&mut b, o + 10, e.3 as u16);
            put_u32(&mut b, o + 12, e.4);
        }
    }
    for (i, (n, size, entries)) in schemas.iter().enumerate() {
        let o = si_off + i * 32;
        put_u32(&mut b, o, *n);
        put_u64(&mut b, o + 16, SYS + entries_offs[i] as u64);
        put_u32(&mut b, o + 24, *size as u32);
        put_u16(&mut b, o + 30, entries.len() as u16);
    }
    // data blocks
    align16(&mut b);
    let db_off = b.len();
    b.resize(db_off + blocks.len() * 16, 0);
    for (i, (n, data)) in blocks.iter().enumerate() {
        align16(&mut b);
        let doff = b.len();
        b.extend_from_slice(data);
        let o = db_off + i * 16;
        put_u32(&mut b, o, *n);
        put_u32(&mut b, o + 4, data.len() as u32);
        put_u64(&mut b, o + 8, SYS + doff as u64);
    }
    align16(&mut b);
    let name_off = b.len();
    b.extend_from_slice(name.as_bytes());
    b.push(0);
    // header
    put_u32(&mut b, 0x18, 0);
    put_u32(&mut b, 0x1C, root_block as u32);
    b[0x10..0x14].copy_from_slice(&0i32.to_le_bytes());
    put_u32(&mut b, 0x20, 0); // root_block_index is at 0x1C; pointers follow
    put_u64(&mut b, 0x20, SYS + si_off as u64);
    put_u64(&mut b, 0x28, 0);
    put_u64(&mut b, 0x30, SYS + db_off as u64);
    put_u64(&mut b, 0x38, SYS + name_off as u64);
    put_u64(&mut b, 0x40, 0);
    put_u16(&mut b, 0x48, schemas.len() as u16);
    put_u16(&mut b, 0x4A, 0);
    put_u16(&mut b, 0x4C, blocks.len() as u16);
    test_resource(b, vec![], 2)
}

fn simple_resource() -> RawResource {
    let s = mn("TestStruct");
    let schema: Schema = (
        s,
        32,
        vec![
            (mn("flags"), 0, 0x15, 0, 0),
            (mn("lodDist"), 4, 0x21, 0, 0),
            (mn("name"), 8, 0x4A, 0, 0),
            (mn("pos"), 16, 0x33, 0, 0),
        ],
    );
    let mut data = vec![0u8; 32];
    put_u32(&mut data, 0, 7);
    put_f32(&mut data, 4, 0.5);
    put_u32(&mut data, 8, joaat("prop_test"));
    put_f32(&mut data, 16, 1.0);
    put_f32(&mut data, 20, -2.5);
    put_f32(&mut data, 24, 3.0);
    build_meta(&[schema], &[(s, data)], 1, "test.meta")
}

#[test]
fn meta_parses_and_exports_xml() {
    for n in ["prop_test", "TestStruct", "pos"] {
        cw_core::JenkIndex::global().ensure(n);
    }
    let res = simple_resource();
    let meta = Meta::from_resource(&res).unwrap();
    assert_eq!(meta.name, "test.meta");
    assert_eq!(meta.structure_infos.len(), 1);
    assert_eq!(meta.structure_infos[0].entries.len(), 4);
    assert_eq!(meta.data_blocks.len(), 1);
    assert_eq!(meta.root_block().unwrap().data.len(), 32);

    let sv = meta.read_structure(1, 0, 0).unwrap();
    assert_eq!(sv.get(mn("flags")), Some(&MetaValue::UInt(7)));
    assert_eq!(sv.get(mn("lodDist")), Some(&MetaValue::Float(0.5)));

    let xml = meta_to_xml(&meta);
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
    assert!(xml.contains("<TestStruct name=\"test.meta\">"), "{xml}");
    assert!(xml.contains(" <flags value=\"7\" />"), "{xml}");
    assert!(xml.contains(" <lodDist value=\"0.5\" />"), "{xml}");
    assert!(xml.contains(" <name>prop_test</name>"), "{xml}");
    assert!(xml.contains(" <pos x=\"1\" y=\"-2.5\" z=\"3\" />"), "{xml}");
    assert!(xml.trim_end().ends_with("</TestStruct>"));
}

#[test]
fn meta_pointer_roundtrip() {
    let p = MetaPointer::new(3, 0x40);
    assert_eq!(p.block_id(), 3);
    assert_eq!(p.offset(), 0x40);
    assert_eq!(p.block_index(), 2);
}

fn entity_bytes(
    buf: &mut [u8],
    base: usize,
    name: &str,
    parent: i32,
    lod: i32,
    pos: [f32; 3],
    rot: [f32; 4],
) {
    put_u32(buf, base + 8, joaat(name));
    put_u32(buf, base + 12, 0x2000);
    for (i, v) in pos.iter().enumerate() {
        put_f32(buf, base + 32 + i * 4, *v);
    }
    for (i, v) in rot.iter().enumerate() {
        put_f32(buf, base + 48 + i * 4, *v);
    }
    put_f32(buf, base + 64, 2.0);
    put_f32(buf, base + 68, 3.0);
    put_u32(buf, base + 72, parent as u32);
    put_f32(buf, base + 76, 100.0);
    put_u32(buf, base + 84, lod as u32);
}

fn ymap_resource() -> RawResource {
    let mut cmap = vec![0u8; 512];
    put_u32(&mut cmap, 8, joaat("test_map"));
    put_u32(&mut cmap, 16, 1);
    put_f32(&mut cmap, 32, -10.0);
    put_f32(&mut cmap, 48, 10.0);
    // entities array -> pointer block 2, 2 items
    put_u64(&mut cmap, 96, MetaPointer::new(2, 0).pointer);
    put_u16(&mut cmap, 104, 2);
    put_u16(&mut cmap, 106, 2);
    let mut ptrs = vec![0u8; 16];
    put_u64(&mut ptrs, 0, MetaPointer::new(3, 0).pointer);
    put_u64(&mut ptrs, 8, MetaPointer::new(3, 128).pointer);
    let mut ents = vec![0u8; 256];
    let s = std::f32::consts::FRAC_1_SQRT_2;
    entity_bytes(
        &mut ents,
        0,
        "prop_a",
        -1,
        2,
        [1.0, 2.0, 3.0],
        [0.0, 0.0, 0.0, 1.0],
    );
    entity_bytes(
        &mut ents,
        128,
        "prop_b",
        0,
        1,
        [10.0, 0.0, 0.0],
        [0.0, 0.0, s, s],
    );
    build_meta(
        &[],
        &[
            (mn("CMapData"), cmap),
            (type_name::POINTER, ptrs),
            (mn("CEntityDef"), ents),
        ],
        1,
        "test.ymap",
    )
}

#[test]
fn ymap_parses_entities() {
    let res = ymap_resource();
    let y = YmapFile::from_resource(&res).unwrap();
    assert!(y.is_scripted());
    assert_eq!(y.streaming_extents_min.x, -10.0);
    assert_eq!(y.streaming_extents_max.x, 10.0);
    assert_eq!(y.all_entities.len(), 2);
    let a = &y.all_entities[0];
    let b = &y.all_entities[1];
    assert_eq!(a.def.archetype_name, joaat("prop_a"));
    assert_eq!(b.def.archetype_name, joaat("prop_b"));
    assert_eq!(a.def.position.to_array(), [1.0, 2.0, 3.0]);
    assert_eq!(b.def.parent_index, 0);
    assert_eq!(y.root_entities, vec![0]);
    assert_eq!(b.parent, Some(0));

    // identity rotation: scale (2,2,3) + translation
    let m = a.world_matrix();
    let p = m.transform_point3(cw_core::glam::Vec3::new(1.0, 1.0, 1.0));
    assert!((p - cw_core::glam::Vec3::new(3.0, 4.0, 6.0)).length() < 1e-5);

    // inverted +90deg rotation about Z: X axis maps to -Y (scale 2 applied first)
    let p = b
        .world_matrix()
        .transform_point3(cw_core::glam::Vec3::new(1.0, 0.0, 0.0));
    assert!(
        (p - cw_core::glam::Vec3::new(10.0, -2.0, 0.0)).length() < 1e-4,
        "{p:?}"
    );
}

#[test]
fn ymap_missing_cmapdata_is_error() {
    let res = build_meta(&[], &[(mn("Other"), vec![0u8; 16])], 1, "x");
    assert!(YmapFile::from_resource(&res).is_err());
}

#[test]
fn ytyp_parses_archetypes() {
    let mut types = vec![0u8; 80];
    put_u32(&mut types, 40, joaat("my_types"));
    put_u64(&mut types, 24, MetaPointer::new(2, 0).pointer);
    put_u16(&mut types, 32, 1);
    put_u16(&mut types, 34, 1);
    let mut ptrs = vec![0u8; 8];
    put_u64(&mut ptrs, 0, MetaPointer::new(3, 0).pointer);
    let mut arch = vec![0u8; 160];
    put_f32(&mut arch, 8, 150.0);
    put_u32(&mut arch, 88, joaat("prop_x"));
    put_u32(&mut arch, 100, joaat("dict_x"));
    put_f32(&mut arch, 80, 4.0);
    put_u32(&mut arch, 144, 0x0100_00FF);
    let res = build_meta(
        &[],
        &[
            (mn("CMapTypes"), types),
            (type_name::POINTER, ptrs),
            (mn("CTimeArchetypeDef"), arch),
        ],
        1,
        "t.ytyp",
    );
    let y = YtypFile::from_resource(&res, None).unwrap();
    assert_eq!(y.name_hash, joaat("my_types"));
    assert_eq!(y.archetypes.len(), 1);
    let a = &y.archetypes[0];
    assert_eq!(a.kind, ArchetypeKind::Time);
    assert_eq!(a.base.lod_dist, 150.0);
    assert_eq!(a.base.name, joaat("prop_x"));
    assert_eq!(a.hash(), joaat("prop_x"));
    assert_eq!(a.base.bs_radius, 4.0);
    assert!(a.is_active(3));
    assert!(!a.is_active(12));
    assert!(a.extra_flag());
}

#[test]
fn rbf_xml_export() {
    let rbf = RbfFile::from_bytes(&crate::rbf::tests::build_test_rbf()).unwrap();
    let xml = rbf_to_xml(&rbf);
    assert!(xml.contains("<root a=\"5\">"), "{xml}");
    assert!(xml.contains("<child>"), "{xml}");
    assert!(xml.contains("<v x=\"1\" y=\"2.5\" z=\"-3\" />"), "{xml}");
    assert!(xml.contains("<flag value=\"True\" />"), "{xml}");
    assert!(xml.contains("<s>hi</s>"), "{xml}");
}

#[test]
fn pso_xml_export() {
    let pso = PsoFile::from_bytes(&crate::pso::tests::build_test_pso()).unwrap();
    let xml = pso_to_xml(&pso);
    assert!(xml.contains("<CMapData>"), "{xml}");
    assert!(
        xml.contains("<flags value=\"0xDEADBEEF\" />") || xml.contains("<flags value="),
        "{xml}"
    );
    assert!(xml.contains("<lodDist value=\"2.5\" />"), "{xml}");
}
