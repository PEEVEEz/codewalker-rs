//! Expression dictionaries (YED). Port of the read side of CodeWalker's `Expression.cs`:
//! `ExpressionDictionary`, `Expression` (tracks, variables, streams) and the bone track
//! remapping used when animating ped faces.
//!
//! The instruction streams are kept as raw buffers ([`ExpressionStream::data1`] ..); the
//! instruction decoder is not ported (CodeWalker itself only uses the bone tracks for playback).

use std::collections::HashMap;

use cw_core::{JenkIndex, RawResource, Result};

use crate::base::{ListHeader, PgDictionaryHeader};
use crate::reader::{ResCursor, ResRead, ResourceReader};

/// `ExpressionTrack` (4 bytes): bone id, track and format flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ExpressionTrack {
    /// Bone tag.
    pub bone_id: u16,
    /// Animation track.
    pub track: u8,
    /// Format (low 7 bits: 0 vector3, 1 quaternion, 2 float) and the 0x80 "unk" flag.
    pub flags: u8,
}

impl ExpressionTrack {
    /// Value format.
    pub fn format(&self) -> u8 {
        self.flags & 0x7F
    }
    /// The 0x80 flag.
    pub fn unk_flag(&self) -> bool {
        self.flags & 0x80 != 0
    }
}

impl ResRead for ExpressionTrack {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            bone_id: c.u16()?,
            track: c.u8()?,
            flags: c.u8()?,
        })
    }
}

/// `ExpressionStream`: a block of expression instructions (raw).
#[derive(Clone, Debug, Default)]
pub struct ExpressionStream {
    /// Name hash.
    pub name_hash: u32,
    /// Stack depth.
    pub depth: u16,
    /// Instruction data 1.
    pub data1: Vec<u8>,
    /// Instruction data 2.
    pub data2: Vec<u8>,
    /// Instruction data 3.
    pub data3: Vec<u8>,
}

impl ResRead for ExpressionStream {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let name_hash = c.u32()?;
        let l1 = c.u32()? as usize;
        let l2 = c.u32()? as usize;
        let l3 = c.u16()? as usize;
        let depth = c.u16()?;
        Ok(Self {
            name_hash,
            depth,
            data1: c.bytes(l1)?.to_vec(),
            data2: c.bytes(l2)?.to_vec(),
            data3: c.bytes(l3)?.to_vec(),
        })
    }
}

/// An `Expression`.
#[derive(Clone, Debug, Default)]
pub struct Expression {
    /// Streams.
    pub streams: Vec<ExpressionStream>,
    /// Bone tracks (`flags & 128 == 0` entries are mapping targets of the following ones).
    pub tracks: Vec<ExpressionTrack>,
    /// Number of spring descriptions (not decoded).
    pub spring_count: usize,
    /// Variable name hashes.
    pub variables: Vec<u32>,
    /// Name.
    pub name: String,
    /// Signature.
    pub signature: u32,
    /// Maximum stream size.
    pub max_stream_size: u32,
    /// Name hash (set by the dictionary).
    pub name_hash: u32,
    /// `BoneTracksDict`: (bone, track, flags without 0x80) -> mapped track.
    pub bone_tracks: HashMap<(u16, u8, u8), ExpressionTrack>,
}

impl Expression {
    /// `GetShortName()`: file name without extension, lower case.
    pub fn short_name(&self) -> String {
        let n = self.name.replace('\\', "/");
        let n = n.rsplit('/').next().unwrap_or("");
        let n = n.rsplit_once('.').map(|(a, _)| a).unwrap_or(n);
        n.to_ascii_lowercase()
    }

    /// `BuildBoneTracksDict()`.
    fn build_bone_tracks(&mut self) {
        self.bone_tracks.clear();
        let mut mapto = ExpressionTrack::default();
        for bt in &self.tracks {
            if bt.flags & 128 == 0 {
                mapto = *bt;
            } else if bt.bone_id != 0 {
                self.bone_tracks
                    .insert((bt.bone_id, bt.track, bt.flags & 0x7F), mapto);
            }
        }
    }

    /// Map an animation bone id (`boneId`, `track`, `unk0` flags) as `Renderable.UpdateAnim` does.
    pub fn map_track(&self, bone_id: u16, track: u8, flags: u8) -> Option<ExpressionTrack> {
        self.bone_tracks.get(&(bone_id, track, flags)).copied()
    }
}

impl ResRead for Expression {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        c.skip(0x20);
        let streams_h: ListHeader = c.read()?;
        let tracks_h: ListHeader = c.read()?;
        let springs_h: ListHeader = c.read()?;
        let vars_h: ListHeader = c.read()?;
        let name_ptr = c.u64()?;
        let _name_len = c.u16()?;
        let _name_cap = c.u16()?;
        let _u6c = c.u32()?;
        let _u70 = c.u32()?;
        let signature = c.u32()?;
        let max_stream_size = c.u32()?;
        let r = c.r;
        let name = r.string_at(name_ptr)?;
        let mut e = Self {
            streams: streams_h.pointers(&r)?,
            tracks: tracks_h.items(&r)?,
            spring_count: springs_h.len(),
            variables: vars_h.u32s(&r)?,
            name,
            signature,
            max_stream_size,
            ..Default::default()
        };
        JenkIndex::global().ensure(&e.short_name());
        e.build_bone_tracks();
        Ok(e)
    }
}

/// `ExpressionDictionary` (the content of a `.yed`).
#[derive(Clone, Debug, Default)]
pub struct ExpressionDictionary {
    /// Expression name hashes.
    pub expression_name_hashes: Vec<u32>,
    /// Expressions (same order as the hashes).
    pub expressions: Vec<Expression>,
    /// Lookup by name hash.
    pub expr_map: HashMap<u32, usize>,
}

impl ExpressionDictionary {
    /// Parse a YED resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        let h = PgDictionaryHeader::read(&mut r.root())?;
        let hashes = h.hashes.u32s(&r)?;
        let mut expressions = h.items.pointers_opt::<Expression>(&r)?;
        let mut out = Vec::new();
        let mut map = HashMap::new();
        for (i, e) in expressions.drain(..).enumerate() {
            let Some(mut e) = e else { continue };
            let name = hashes
                .get(i)
                .copied()
                .unwrap_or_else(|| cw_core::joaat_lower(&e.short_name()));
            e.name_hash = name;
            map.insert(name, out.len());
            out.push(e);
        }
        Ok(Self {
            expression_name_hashes: hashes,
            expressions: out,
            expr_map: map,
        })
    }

    /// Expression by name hash.
    pub fn get(&self, hash: u32) -> Option<&Expression> {
        self.expr_map.get(&hash).map(|&i| &self.expressions[i])
    }
}
