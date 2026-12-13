//! Writing REL files (`RelFile.Save` with `BuildNameTable`, `BuildDataBlock`, `BuildIndex`,
//! `BuildHashTable` and `BuildPackTable`) and the item edit primitives the project window uses
//! (`AddRelData`, `RemoveRelData`).
//!
//! Items are written from their raw bytes ([`RelData::data`]). The hash and pack table entries
//! of an item are taken from the tables of the loaded file (the entries that fall inside the
//! item's original byte range), except for the typed `dat151` items of [`crate::rel_dat151`],
//! whose offsets are computed like CodeWalker's `GetHashTableOffsets`. Items keep their data
//! block order; new items are appended.

use cw_core::{DataWriter, Error, Result};

use crate::rel::{RelDatFileType, RelData, RelFile, RelItem};
use crate::rel_dat151::Dat151Item;

/// `data_offset` of an item that was not loaded from the file.
pub const NEW_ITEM_OFFSET: u32 = u32::MAX;

/// Alignment of an item in the data block (`BuildDataBlock`).
fn item_alignment(f: &RelFile, type_id: u8) -> usize {
    match f.rel_type {
        RelDatFileType::Dat10ModularSynth => 4,
        RelDatFileType::Dat15DynamicMixer => match type_id {
            0 | 5 | 6 | 7 | 8 => 4,
            _ => 1,
        },
        RelDatFileType::Dat149 | RelDatFileType::Dat150 | RelDatFileType::Dat151 => {
            match type_id {
                // AmbientRule, AmbientZone, AlarmSettings, ScannerSpecificLocation
                38 | 37 | 101 | 35 => 16,
                // InteractiveMusicMood, BarConstraint, PedRaceToPedVoiceGroup, SpeechParams,
                // TriggeredSpeechContext, AmbientBankMap, TrailerAudioSettings,
                // StaticEmitterList, WeaponSettings, CarAudioSettings, StopTrackAction
                62 | 70 | 29 | 14 | 11 | 41 | 2 | 32 | 17 | 3 | 64 => 4,
                _ => 1,
            }
        }
        RelDatFileType::Dat4 if f.is_audio_config && type_id == 5 => 16,
        _ => 1,
    }
}

fn is_dat151(f: &RelFile) -> bool {
    matches!(
        f.rel_type,
        RelDatFileType::Dat149 | RelDatFileType::Dat150 | RelDatFileType::Dat151
    )
}

/// Table offsets of an item relative to its first byte.
fn item_tables(f: &RelFile, d: &RelData) -> (Vec<u32>, Vec<u32>) {
    if is_dat151(f)
        && Dat151Item::is_supported(d.type_id)
        && let Ok(Some(it)) = Dat151Item::parse(&d.data)
    {
        return (it.hash_table_offsets(), Vec::new());
    }
    if d.data_offset == NEW_ITEM_OFFSET {
        return (Vec::new(), Vec::new());
    }
    // file offsets of the item's original bytes
    let start = d.data_offset as u64 + 8;
    let end = start + d.data_length as u64;
    let rel = |offs: &[u32]| -> Vec<u32> {
        offs.iter()
            .filter(|&&o| (o as u64) >= start && (o as u64) < end)
            .map(|&o| (o as u64 - start) as u32)
            .collect()
    };
    (rel(&f.hash_table_offsets), rel(&f.pack_table_offsets))
}

impl RelFile {
    /// Rebuild the name → index dictionary after items were added or removed.
    pub fn rebuild_dict(&mut self) {
        self.data_dict.clear();
        for (i, d) in self.datas.iter().enumerate() {
            self.data_dict.insert(d.name_hash, i);
        }
    }

    /// `AddRelData`: append a new item made of raw bytes (type byte first). Returns its index.
    pub fn add_item(&mut self, name: Option<String>, name_hash: u32, data: Vec<u8>) -> usize {
        let type_id = data.first().copied().unwrap_or(0);
        self.datas.push(RelData {
            name,
            name_hash,
            data_offset: NEW_ITEM_OFFSET,
            data_length: data.len() as u32,
            data,
            type_id,
            item: RelItem::Raw,
            references: Vec::new(),
        });
        self.rebuild_dict();
        self.datas.len() - 1
    }

    /// Insert an existing item (undo of a removal) at `index` (clamped).
    pub fn insert_item(&mut self, index: usize, d: RelData) -> usize {
        let i = index.min(self.datas.len());
        self.datas.insert(i, d);
        self.rebuild_dict();
        i
    }

    /// `RemoveRelData`.
    pub fn remove_item(&mut self, index: usize) -> Option<RelData> {
        if index >= self.datas.len() {
            return None;
        }
        let d = self.datas.remove(index);
        self.rebuild_dict();
        Some(d)
    }

    /// Replace the bytes of an item (an edited typed item).
    pub fn set_item_data(&mut self, index: usize, data: Vec<u8>) -> bool {
        let Some(d) = self.datas.get_mut(index) else {
            return false;
        };
        d.type_id = data.first().copied().unwrap_or(d.type_id);
        d.data = data;
        true
    }

    /// `RelFile.Save`: the complete file.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        // RelDatasSorted: data block order (loaded items by offset, new items after)
        let mut order: Vec<usize> = (0..self.datas.len()).collect();
        order.sort_by_key(|&i| (self.datas[i].data_offset, i));

        // BuildDataBlock
        let mut block = DataWriter::new();
        block.u32(self.data_unk_val);
        let mut offsets = vec![(0u32, 0u32); self.datas.len()];
        let mut hash_offs = Vec::new();
        let mut pack_offs = Vec::new();
        for &i in &order {
            let d = &self.datas[i];
            if d.data.is_empty() {
                return Err(Error::invalid(format!(
                    "REL item {} has no data",
                    d.name_string()
                )));
            }
            let a = item_alignment(self, d.type_id);
            while !block.len().is_multiple_of(a) {
                block.u8(0);
            }
            let off = block.len() as u32;
            block.bytes(&d.data);
            offsets[i] = (off, d.data.len() as u32);
            // BuildHashTable / BuildPackTable (file offsets: data block starts at 8)
            let (h, p) = item_tables(self, d);
            hash_offs.extend(h.into_iter().map(|o| off + 8 + o));
            pack_offs.extend(p.into_iter().map(|o| off + 8 + o));
        }
        let block = block.into_inner();

        // BuildIndex
        let mut index: Vec<usize> = (0..self.datas.len()).collect();
        let rotr = |h: u32| h.rotate_right(8);
        match self.rel_type {
            RelDatFileType::Dat15DynamicMixer
            | RelDatFileType::Dat149
            | RelDatFileType::Dat150
            | RelDatFileType::Dat151
            | RelDatFileType::Dat10ModularSynth
            | RelDatFileType::Dat22Categories
            | RelDatFileType::Dat16Curves
            | RelDatFileType::Dat54DataEntries => {
                index.sort_by_key(|&i| rotr(self.datas[i].name_hash));
            }
            _ if !self.is_audio_config => index.sort_by_key(|&i| self.datas[i].name_hash),
            _ => {}
        }

        let mut w = DataWriter::new();
        w.u32(self.rel_type.value());
        w.u32(block.len() as u32);
        w.bytes(&block);

        // BuildNameTable
        if self.name_table.is_empty() {
            w.u32(4);
            w.u32(0);
        } else {
            let len: usize = 4
                + 4 * self.name_table.len()
                + self.name_table.iter().map(|n| n.len() + 1).sum::<usize>();
            w.u32(len as u32);
            w.u32(self.name_table.len() as u32);
            let mut o = 0u32;
            for n in &self.name_table {
                w.u32(o);
                o += n.len() as u32 + 1;
            }
            for n in &self.name_table {
                w.bytes(n.as_bytes());
                w.u8(0);
            }
        }

        w.u32(index.len() as u32);
        if !index.is_empty() {
            if self.is_audio_config {
                w.u32(self.index_string_flags);
                for &i in &index {
                    let d = &self.datas[i];
                    let name = d.name.clone().unwrap_or_default();
                    if name.len() > 255 {
                        return Err(Error::invalid("audioconfig item name longer than 255"));
                    }
                    w.u8(name.len() as u8);
                    w.bytes(name.as_bytes());
                    w.u32(offsets[i].0);
                    w.u32(offsets[i].1);
                }
            } else {
                for &i in &index {
                    w.u32(self.datas[i].name_hash);
                    w.u32(offsets[i].0);
                    w.u32(offsets[i].1);
                }
            }
        }

        w.u32(hash_offs.len() as u32);
        for o in &hash_offs {
            w.u32(*o);
        }
        w.u32(pack_offs.len() as u32);
        for o in &pack_offs {
            w.u32(*o);
        }
        Ok(w.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rel_dat151::{Dat151Data, new_ambient_zone, new_interior_room};
    use cw_core::glam::Vec3;

    fn sample() -> RelFile {
        let mut w = DataWriter::new();
        w.u32(RelDatFileType::Dat151.value());
        w.u32(4);
        w.u32(0x1234); // data block: only the unk value
        w.u32(4);
        w.u32(0); // name table
        w.u32(0); // index
        w.u32(0); // hash table
        w.u32(0); // pack table
        RelFile::from_bytes(&w.into_inner(), "test.dat151.rel").unwrap()
    }

    #[test]
    fn add_items_write_and_reparse() {
        let mut f = sample();
        let zone = Dat151Item::new(Dat151Data::AmbientZone(Box::new(new_ambient_zone(
            Vec3::new(1.0, 2.0, 3.0),
        ))));
        let room = Dat151Item::new(Dat151Data::InteriorRoom(Box::new(new_interior_room())));
        let list = Dat151Item::new(Dat151Data::StaticEmitterList(vec![5, 6]));
        f.add_item(None, 100, list.to_bytes());
        f.add_item(None, 200, zone.to_bytes());
        f.add_item(None, 300, room.to_bytes());
        let bytes = f.to_bytes().unwrap();
        let g = RelFile::from_bytes(&bytes, "test.dat151.rel").unwrap();
        assert_eq!(g.datas.len(), 3);
        assert_eq!(g.data_unk_val, 0x1234);
        let z = g.get(200).unwrap();
        // zones are 16 byte aligned
        assert_eq!(z.data_offset % 16, 0);
        assert_eq!(Dat151Item::parse(&z.data).unwrap().unwrap(), zone);
        assert_eq!(
            Dat151Item::parse(&g.get(100).unwrap().data)
                .unwrap()
                .unwrap(),
            list
        );
        // room: one hash table entry pointing at its ambient zone field
        let r = g.get(300).unwrap();
        assert_eq!(g.hash_table_offsets, vec![r.data_offset + 8 + 12]);
        // a second save of the re-parsed file is identical
        assert_eq!(g.to_bytes().unwrap(), bytes);
        // removal
        let mut h = g.clone();
        let i = h.data_dict[&200];
        h.remove_item(i).unwrap();
        let k = RelFile::from_bytes(&h.to_bytes().unwrap(), "x").unwrap();
        assert_eq!(k.datas.len(), 2);
        assert!(k.get(200).is_none());
    }
}
