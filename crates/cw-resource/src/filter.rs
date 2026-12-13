//! Frame filter dictionaries (YFD). Port of the read side of CodeWalker's `Filter.cs`:
//! `FrameFilterDictionary` and `FrameFilterMultiWeight` (the only type used in game files).

use std::collections::HashMap;

use cw_core::{RawResource, Result};

use crate::base::{ListHeader, PgDictionaryHeader};
use crate::reader::{ResCursor, ResRead, ResourceReader};

/// `FrameFilterType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFilterType {
    /// Bone.
    Bone = 1,
    /// BoneBasic.
    BoneBasic = 2,
    /// BoneMultiWeight.
    BoneMultiWeight = 3,
    /// MultiWeight (the only type in .yfd files).
    MultiWeight = 4,
    /// TrackMultiWeight.
    TrackMultiWeight = 5,
    /// Mover.
    Mover = 6,
}

/// `FrameFilterMultiWeight.TrackIdIndex`.
#[derive(Clone, Copy, Debug, Default)]
pub struct TrackIdIndex {
    /// Unknown byte.
    pub unknown_00h: u8,
    /// Track.
    pub track: u8,
    /// Bone id.
    pub bone_id: u16,
    /// Index into the weights.
    pub weight_index: u32,
}

impl TrackIdIndex {
    /// `GetSortKey()`.
    pub fn sort_key(&self) -> u32 {
        self.bone_id as u32 | ((self.track as u32) << 16)
    }
}

impl ResRead for TrackIdIndex {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            unknown_00h: c.u8()?,
            track: c.u8()?,
            bone_id: c.u16()?,
            weight_index: c.u32()?,
        })
    }
}

/// A frame filter (`FrameFilterBase` + `FrameFilterMultiWeight`).
#[derive(Clone, Debug, Default)]
pub struct FrameFilter {
    /// Signature.
    pub signature: u32,
    /// Raw type value.
    pub filter_type: u32,
    /// Name hash (set by the dictionary).
    pub name_hash: u32,
    /// (track, bone, weight index) entries sorted by key.
    pub entries: Vec<TrackIdIndex>,
    /// Weights.
    pub weights: Vec<f32>,
}

impl FrameFilter {
    /// Weight of a (bone, track) pair, if the filter has an entry for it.
    pub fn weight(&self, bone_id: u16, track: u8) -> Option<f32> {
        let key = bone_id as u32 | ((track as u32) << 16);
        let i = self
            .entries
            .binary_search_by_key(&key, |e| e.sort_key())
            .ok()?;
        self.weights
            .get(self.entries[i].weight_index as usize)
            .copied()
    }
}

impl ResRead for FrameFilter {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let _vft = c.u32()?;
        let _u04 = c.u32()?;
        let _ref_count = c.u32()?;
        let signature = c.u32()?;
        let filter_type = c.u32()?;
        let _u14 = c.u32()?;
        let mut f = Self {
            signature,
            filter_type,
            ..Default::default()
        };
        if filter_type == FrameFilterType::MultiWeight as u32 {
            let entries: ListHeader = c.read()?;
            let weights: ListHeader = c.read()?;
            f.entries = entries.items(&c.r)?;
            f.weights = weights.f32s(&c.r)?;
        }
        Ok(f)
    }
}

/// `FrameFilterDictionary` (the content of a `.yfd`).
#[derive(Clone, Debug, Default)]
pub struct FrameFilterDictionary {
    /// Filters.
    pub filters: Vec<FrameFilter>,
    /// Lookup by name hash.
    pub filter_map: HashMap<u32, usize>,
}

impl FrameFilterDictionary {
    /// Parse a YFD resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        let h = PgDictionaryHeader::read(&mut r.root())?;
        let hashes = h.hashes.u32s(&r)?;
        let mut filters = Vec::new();
        let mut map = HashMap::new();
        for (i, f) in h
            .items
            .pointers_opt::<FrameFilter>(&r)?
            .into_iter()
            .enumerate()
        {
            let Some(mut f) = f else { continue };
            f.name_hash = hashes.get(i).copied().unwrap_or(0);
            map.insert(f.name_hash, filters.len());
            filters.push(f);
        }
        Ok(Self {
            filters,
            filter_map: map,
        })
    }

    /// Filter by name hash.
    pub fn get(&self, hash: u32) -> Option<&FrameFilter> {
        self.filter_map.get(&hash).map(|&i| &self.filters[i])
    }
}
