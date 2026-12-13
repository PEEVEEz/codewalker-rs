//! Built-in structure / enum schemas (`MetaTypes.GetStructureInfo`, `MetaTypes.GetEnumInfo`,
//! `PsoTypes.GetStructureInfo`, `PsoTypes.GetEnumInfo`), generated from CodeWalker's C# tables by
//! `tools/gen_schema.py` into `data/meta_schema.txt` and `data/pso_schema.txt`.
//!
//! The XML importers ([`crate::xml_import`]) use them to lay out structures, exactly like
//! CodeWalker's `XmlMeta` / `XmlPso`.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::meta::{MetaEnumEntryInfo, MetaEnumInfo, MetaStructureEntryInfo, MetaStructureInfo};
use crate::pso::{
    PsoElementIndexInfo, PsoEnumEntryInfo, PsoEnumInfo, PsoStructureEntryInfo, PsoStructureInfo,
};

static META_TXT: &str = include_str!("../data/meta_schema.txt");
static PSO_TXT: &str = include_str!("../data/pso_schema.txt");

/// Both schema tables (Meta flavoured and PSO flavoured).
struct Tables {
    meta_structs: HashMap<u32, MetaStructureInfo>,
    meta_enums: HashMap<u32, MetaEnumInfo>,
    pso_structs: HashMap<u32, PsoStructureInfo>,
    pso_enums: HashMap<u32, PsoEnumInfo>,
}

fn nums(line: &str) -> Vec<i64> {
    line.split_ascii_whitespace()
        .skip(1)
        .filter_map(|s| s.parse::<i64>().ok())
        .collect()
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Tables {
            meta_structs: HashMap::new(),
            meta_enums: HashMap::new(),
            pso_structs: HashMap::new(),
            pso_enums: HashMap::new(),
        };
        // Meta
        let mut cur_s: Option<MetaStructureInfo> = None;
        let mut cur_e: Option<MetaEnumInfo> = None;
        fn flush_meta(
            t: &mut Tables,
            s: &mut Option<MetaStructureInfo>,
            e: &mut Option<MetaEnumInfo>,
        ) {
            if let Some(mut s) = s.take() {
                s.entries_count = s.entries.len() as i16;
                t.meta_structs.entry(s.structure_name_hash).or_insert(s);
            }
            if let Some(mut e) = e.take() {
                e.entries_count = e.entries.len() as i32;
                t.meta_enums.entry(e.enum_name_hash).or_insert(e);
            }
        }
        for line in META_TXT.lines() {
            let n = nums(line);
            match line.as_bytes().first() {
                Some(b'S') if n.len() >= 4 => {
                    flush_meta(&mut t, &mut cur_s, &mut cur_e);
                    cur_s = Some(MetaStructureInfo {
                        structure_name_hash: n[0] as u32,
                        structure_key: n[1] as u32,
                        unknown_8h: n[2] as u32,
                        structure_size: n[3] as i32,
                        ..Default::default()
                    });
                }
                Some(b'F') if n.len() >= 6 => {
                    if let Some(s) = cur_s.as_mut() {
                        s.entries.push(MetaStructureEntryInfo {
                            entry_name_hash: n[0] as u32,
                            data_offset: n[1] as i32,
                            data_type: n[2] as u8,
                            unknown_9h: n[3] as u8,
                            reference_type_index: n[4] as i16,
                            reference_key: n[5] as u32,
                        });
                    }
                }
                Some(b'N') if n.len() >= 2 => {
                    flush_meta(&mut t, &mut cur_s, &mut cur_e);
                    cur_e = Some(MetaEnumInfo {
                        enum_name_hash: n[0] as u32,
                        enum_key: n[1] as u32,
                        ..Default::default()
                    });
                }
                Some(b'V') if n.len() >= 2 => {
                    if let Some(e) = cur_e.as_mut() {
                        e.entries.push(MetaEnumEntryInfo {
                            entry_name_hash: n[0] as u32,
                            entry_value: n[1] as i32,
                        });
                    }
                }
                _ => {}
            }
        }
        flush_meta(&mut t, &mut cur_s, &mut cur_e);

        // PSO
        let mut cur_s: Option<PsoStructureInfo> = None;
        let mut cur_e: Option<PsoEnumInfo> = None;
        fn flush_pso(
            t: &mut Tables,
            s: &mut Option<PsoStructureInfo>,
            e: &mut Option<PsoEnumInfo>,
        ) {
            if let Some(mut s) = s.take() {
                s.entries_count = s.entries.len() as i16;
                t.pso_structs.entry(s.index_info.name_hash).or_insert(s);
            }
            if let Some(mut e) = e.take() {
                e.entries_count = e.entries.len() as i32;
                t.pso_enums.entry(e.index_info.name_hash).or_insert(e);
            }
        }
        for line in PSO_TXT.lines() {
            let n = nums(line);
            match line.as_bytes().first() {
                Some(b'S') if n.len() >= 4 => {
                    flush_pso(&mut t, &mut cur_s, &mut cur_e);
                    cur_s = Some(PsoStructureInfo {
                        index_info: PsoElementIndexInfo {
                            name_hash: n[0] as u32,
                            offset: 0,
                        },
                        type_: n[1] as u8,
                        unk: n[2] as u8,
                        structure_length: n[3] as i32,
                        ..Default::default()
                    });
                }
                Some(b'F') if n.len() >= 5 => {
                    if let Some(s) = cur_s.as_mut() {
                        s.entries.push(PsoStructureEntryInfo {
                            entry_name_hash: n[0] as u32,
                            type_: n[1] as u8,
                            unk_5h: n[3] as u8,
                            data_offset: n[2] as u16,
                            reference_key: n[4] as u32,
                        });
                    }
                }
                Some(b'N') if n.len() >= 2 => {
                    flush_pso(&mut t, &mut cur_s, &mut cur_e);
                    cur_e = Some(PsoEnumInfo {
                        index_info: PsoElementIndexInfo {
                            name_hash: n[0] as u32,
                            offset: 0,
                        },
                        type_: 0,
                        ..Default::default()
                    });
                }
                Some(b'V') if n.len() >= 2 => {
                    if let Some(e) = cur_e.as_mut() {
                        e.entries.push(PsoEnumEntryInfo {
                            entry_name_hash: n[0] as u32,
                            entry_key: n[1] as i32,
                        });
                    }
                }
                _ => {}
            }
        }
        flush_pso(&mut t, &mut cur_s, &mut cur_e);
        t
    })
}

/// `MetaTypes.GetStructureInfo(name)`.
pub fn meta_structure_info(name: u32) -> Option<&'static MetaStructureInfo> {
    tables().meta_structs.get(&name)
}

/// `MetaTypes.GetEnumInfo(name)`.
pub fn meta_enum_info(name: u32) -> Option<&'static MetaEnumInfo> {
    tables().meta_enums.get(&name)
}

/// `PsoTypes.GetStructureInfo(name)`.
pub fn pso_structure_info(name: u32) -> Option<&'static PsoStructureInfo> {
    tables().pso_structs.get(&name)
}

/// `PsoTypes.GetEnumInfo(name)`.
pub fn pso_enum_info(name: u32) -> Option<&'static PsoEnumInfo> {
    tables().pso_enums.get(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::mn;

    #[test]
    fn tables_load() {
        let s = meta_structure_info(mn("CMapData")).expect("CMapData");
        assert_eq!(s.structure_size, 512);
        assert_eq!(s.structure_key, 3448101671);
        let e = meta_structure_info(mn("CEntityDef")).expect("CEntityDef");
        assert_eq!(e.structure_size, 128);
        assert!(meta_enum_info(mn("rage__eLodType")).is_some());
        let p = pso_structure_info(mn("CMapData")).expect("pso CMapData");
        assert_eq!(p.structure_length, 304);
        assert!(pso_structure_info(mn("CMapTypes")).is_some());
    }
}
