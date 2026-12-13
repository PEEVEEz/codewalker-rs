//! Map manifests (`_manifest.ymf`, `YmfFile.cs`): HD texture bindings, timed / weather map data
//! groups and interior bounds.

use cw_core::Result;
use cw_meta::meta::MetaArray;
use cw_meta::{PsoFile, RbfFile};

/// `CMapDataGroup`: a group of ymaps / bounds that is toggled by hour or weather.
#[derive(Clone, Debug, Default)]
pub struct YmfMapDataGroup {
    /// Name hash (the ymap name for timed ymaps).
    pub name: u32,
    /// Bounds (ybn) name hashes.
    pub bounds: Vec<u32>,
    /// Weather type hashes; empty means every weather.
    pub weather_types: Vec<u32>,
    /// Flags.
    pub flags: u16,
    /// Bit mask of the hours (bit `h`) in which the group is active; 0 means always.
    pub hours_on_off: u32,
}

/// `CInteriorBoundsFiles`: the ybn files that belong to an interior.
#[derive(Clone, Debug, Default)]
pub struct YmfInterior {
    /// Interior name hash.
    pub name: u32,
    /// Bounds name hashes.
    pub bounds: Vec<u32>,
}

/// `CImapDependency`.
#[derive(Clone, Copy, Debug, Default)]
pub struct YmfImapDependency {
    /// ymap name hash.
    pub imap_name: u32,
    /// ytyp name hash.
    pub ityp_name: u32,
    /// Pack file name hash.
    pub pack_file_name: u32,
}

/// `CImapDependencies` / `CItypDependencies`: a file and the ytyp (or ybn) files it needs.
#[derive(Clone, Debug, Default)]
pub struct YmfDependencies {
    /// ymap or ytyp name hash.
    pub name: u32,
    /// Manifest flags.
    pub manifest_flags: u16,
    /// Dependency name hashes.
    pub deps: Vec<u32>,
}

/// `CHDTxdAssetBinding`: asset (drawable dictionary / archetype) to HD texture dictionary.
#[derive(Clone, Debug, Default)]
pub struct HdTxdBinding {
    /// Asset type (enum value).
    pub asset_type: u8,
    /// Target asset name.
    pub target_asset: String,
    /// HD texture dictionary name.
    pub hd_txd: String,
}

/// A parsed manifest. Only PSO manifests carry data; RBF ones are accepted but empty (as in C#).
#[derive(Clone, Debug, Default)]
pub struct YmfFile {
    /// Map data groups (timed / weather ymaps).
    pub map_data_groups: Vec<YmfMapDataGroup>,
    /// `imapDependencies`.
    pub imap_dependencies: Vec<YmfImapDependency>,
    /// `imapDependencies_2`.
    pub imap_dependencies2: Vec<YmfDependencies>,
    /// `itypDependencies_2`.
    pub ityp_dependencies2: Vec<YmfDependencies>,
    /// `HDTxdBindingArray`.
    pub hd_txd_bindings: Vec<HdTxdBinding>,
    /// Interiors.
    pub interiors: Vec<YmfInterior>,
}

fn be32(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn be16(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn char_array(d: &[u8], o: usize, len: usize) -> String {
    d.get(o..o + len)
        .map(|b| {
            b.iter()
                .take_while(|&&c| c != 0)
                .map(|&c| c as char)
                .collect()
        })
        .unwrap_or_default()
}

/// Item offsets (`stride` bytes each) of an `Array_Structure` read big-endian at `root + field_off`.
fn items(pso: &PsoFile, root: usize, field_off: usize, stride: usize) -> Vec<usize> {
    let Ok(arr) = MetaArray::read_be(pso.data(), (root + field_off) as i64) else {
        return Vec::new();
    };
    if arr.count1 == 0 || arr.pointer == 0 {
        return Vec::new();
    }
    match pso.array_data_offset(&arr) {
        Some(base) => (0..arr.count1 as usize)
            .map(|i| base + i * stride)
            .collect(),
        None => Vec::new(),
    }
}

fn hash_arr(pso: &PsoFile, at: usize) -> Vec<u32> {
    MetaArray::read_be(pso.data(), at as i64)
        .ok()
        .and_then(|a| pso.hash_array(&a))
        .unwrap_or_default()
}

impl YmfFile {
    /// Parse a manifest from file bytes (`YmfFile.Load` for non-resource entries): PSO files are
    /// decoded, RBF and anything else gives an empty manifest.
    pub fn from_bytes(data: &[u8]) -> Result<YmfFile> {
        let mut f = YmfFile::default();
        if RbfFile::is_rbf(data) || !PsoFile::is_pso(data) {
            return Ok(f);
        }
        let pso = PsoFile::from_bytes(data)?;
        let Some(root_block) = pso.root_block() else {
            return Ok(f);
        };
        let root = root_block.offset as usize;
        let d = pso.data();

        // CPackFileMetaData (96 bytes): MapDataGroups@0, HDTxdBindingArray@16, imapDependencies@32,
        // imapDependencies_2@48, itypDependencies_2@64, Interiors@80
        for o in items(&pso, root, 0, 56) {
            f.map_data_groups.push(YmfMapDataGroup {
                name: be32(d, o).unwrap_or(0),
                bounds: hash_arr(&pso, o + 8),
                flags: be16(d, o + 24).unwrap_or(0),
                weather_types: hash_arr(&pso, o + 32),
                hours_on_off: be32(d, o + 48).unwrap_or(0),
            });
        }
        for o in items(&pso, root, 16, 132) {
            f.hd_txd_bindings.push(HdTxdBinding {
                asset_type: d.get(o).copied().unwrap_or(0),
                target_asset: char_array(d, o + 4, 64),
                hd_txd: char_array(d, o + 68, 64),
            });
        }
        for o in items(&pso, root, 32, 12) {
            f.imap_dependencies.push(YmfImapDependency {
                imap_name: be32(d, o).unwrap_or(0),
                ityp_name: be32(d, o + 4).unwrap_or(0),
                pack_file_name: be32(d, o + 8).unwrap_or(0),
            });
        }
        let deps = |off: usize| -> Vec<YmfDependencies> {
            items(&pso, root, off, 24)
                .into_iter()
                .map(|o| YmfDependencies {
                    name: be32(d, o).unwrap_or(0),
                    manifest_flags: be16(d, o + 4).unwrap_or(0),
                    deps: hash_arr(&pso, o + 8),
                })
                .collect()
        };
        f.imap_dependencies2 = deps(48);
        f.ityp_dependencies2 = deps(64);
        for o in items(&pso, root, 80, 24) {
            f.interiors.push(YmfInterior {
                name: be32(d, o).unwrap_or(0),
                bounds: hash_arr(&pso, o + 8),
            });
        }
        Ok(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_pso_is_empty() {
        let f = YmfFile::from_bytes(b"RBF0....").unwrap();
        assert!(f.hd_txd_bindings.is_empty());
        let f = YmfFile::from_bytes(b"junk").unwrap();
        assert!(f.map_data_groups.is_empty());
    }
}
