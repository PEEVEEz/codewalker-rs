//! Animation clip dictionaries (YCD). Port of the read side of CodeWalker's `Clip.cs` and
//! `YcdFile.cs`: `ClipDictionary`, `AnimationMap`, `Animation` with its sequences and all
//! channel types (static / raw / quantize / indirect quantize / linear / cached quaternion),
//! `ClipAnimation` / `ClipAnimationList`, bone ids and frame evaluation.
//!
//! Clip tags and clip properties (`ClipTagList`, `ClipPropertyMap`) are not decoded; their
//! pointers are kept in [`Clip::tags_pointer`] / [`Clip::properties_pointer`].

use std::collections::HashMap;
use std::sync::Arc;

use cw_core::glam::{Quat, Vec3, Vec4};
use cw_core::{Error, JenkIndex, RawResource, Result};

use crate::base::ListHeader;
use crate::reader::{ResCursor, ResRead, ResourceReader};

/// `AnimChannelType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AnimChannelType {
    /// Quaternion stored as xyz (w reconstructed).
    StaticQuaternion = 0,
    /// Constant vector.
    StaticVector3 = 1,
    /// Constant float.
    StaticFloat = 2,
    /// One raw 32 bit float per frame.
    RawFloat = 3,
    /// One quantized value per frame.
    QuantizeFloat = 4,
    /// Palette of quantized values, indexed per frame.
    IndirectQuantizeFloat = 5,
    /// Chunked delta coded values.
    LinearFloat = 6,
    /// Quaternion w component derived from the other three (type 1).
    CachedQuaternion1 = 7,
    /// Quaternion w component derived from the other three (type 2).
    CachedQuaternion2 = 8,
}

impl AnimChannelType {
    /// Convert from the channel-list index (0..9).
    pub fn from_index(i: usize) -> Option<Self> {
        use AnimChannelType::*;
        Some(match i {
            0 => StaticQuaternion,
            1 => StaticVector3,
            2 => StaticFloat,
            3 => RawFloat,
            4 => QuantizeFloat,
            5 => IndirectQuantizeFloat,
            6 => LinearFloat,
            7 => CachedQuaternion1,
            8 => CachedQuaternion2,
            _ => return None,
        })
    }
}

/// The decoded data of a channel.
#[derive(Clone, Debug)]
pub enum ChannelKind {
    /// `AnimChannelStaticQuaternion`.
    StaticQuaternion(Quat),
    /// `AnimChannelStaticVector3`.
    StaticVector3(Vec3),
    /// `AnimChannelStaticFloat`.
    StaticFloat(f32),
    /// `AnimChannelRawFloat`.
    RawFloat(Vec<f32>),
    /// `AnimChannelQuantizeFloat`.
    QuantizeFloat {
        /// Bits per frame value.
        value_bits: i32,
        /// Quantum.
        quantum: f32,
        /// Offset.
        offset: f32,
        /// Decoded per-frame values.
        values: Vec<f32>,
        /// Raw per-frame quantized values.
        value_list: Vec<u32>,
    },
    /// `AnimChannelIndirectQuantizeFloat`.
    IndirectQuantizeFloat {
        /// Bits per frame index.
        frame_bits: i32,
        /// Bits per palette value.
        value_bits: i32,
        /// Number of 32 bit words of the palette.
        num_ints: i32,
        /// Quantum.
        quantum: f32,
        /// Offset.
        offset: f32,
        /// Decoded palette.
        values: Vec<f32>,
        /// Raw palette.
        value_list: Vec<u32>,
        /// Palette index per frame.
        frames: Vec<u32>,
    },
    /// `AnimChannelLinearFloat`.
    LinearFloat {
        /// Words used by the channel (including its header).
        num_ints: i32,
        /// Packed bit counts.
        counts: i32,
        /// Quantum.
        quantum: f32,
        /// Offset.
        offset: f32,
        /// Decoded per-frame values.
        values: Vec<f32>,
        /// Raw per-frame quantized values.
        value_list: Vec<i32>,
    },
    /// `AnimChannelCachedQuaternion`.
    CachedQuaternion {
        /// Which quaternion component is the derived one.
        quat_index: i32,
        /// Derived component per frame (`sqrt(1 - x² - y² - z²)`).
        values: Vec<f32>,
    },
}

/// One animation channel (`AnimChannel`).
#[derive(Clone, Debug)]
pub struct AnimChannel {
    /// Channel type.
    pub ty: AnimChannelType,
    /// Decoded data.
    pub kind: ChannelKind,
    /// Sequence (bone track) this channel belongs to.
    pub sequence: i32,
    /// Index of the channel within its sequence.
    pub index: i32,
    /// Offset of the channel data in 32 bit words.
    pub data_offset: i32,
    /// Offset of the channel's frame data in bits.
    pub frame_offset: i32,
}

impl AnimChannel {
    /// `GetFrameBits()`.
    pub fn frame_bits(&self) -> i32 {
        match &self.kind {
            ChannelKind::IndirectQuantizeFloat { frame_bits, .. } => *frame_bits,
            ChannelKind::QuantizeFloat { value_bits, .. } => *value_bits,
            ChannelKind::RawFloat(_) => 32,
            _ => 0,
        }
    }

    /// `EvaluateFloat(frame)`.
    pub fn evaluate_float(&self, frame: i32) -> f32 {
        fn wrap(len: usize, frame: i32) -> usize {
            (frame.rem_euclid(len.max(1) as i32)) as usize
        }
        match &self.kind {
            ChannelKind::StaticFloat(v) => *v,
            ChannelKind::RawFloat(v) => {
                if v.is_empty() {
                    0.0
                } else {
                    v[wrap(v.len(), frame)]
                }
            }
            ChannelKind::QuantizeFloat { values, offset, .. }
            | ChannelKind::LinearFloat { values, offset, .. } => {
                if values.is_empty() {
                    *offset
                } else {
                    values[wrap(values.len(), frame)]
                }
            }
            ChannelKind::IndirectQuantizeFloat {
                values,
                frames,
                offset,
                ..
            } => {
                if frames.is_empty() {
                    *offset
                } else {
                    let i = frames[wrap(frames.len(), frame)] as usize;
                    values.get(i).copied().unwrap_or(*offset)
                }
            }
            ChannelKind::CachedQuaternion { values, .. } => {
                if values.is_empty() {
                    0.0
                } else {
                    values[wrap(values.len(), frame)]
                }
            }
            ChannelKind::StaticVector3(_) | ChannelKind::StaticQuaternion(_) => 0.0,
        }
    }
}

/// `AnimationBoneId` (4 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnimationBoneId {
    /// Bone tag.
    pub bone_id: u16,
    /// Unknown byte.
    pub unk0: u8,
    /// Track (0 position, 1 rotation, 2 scale, 5/6 root motion, 17/18 UV, 24-26 face...).
    pub track: u8,
}

impl ResRead for AnimationBoneId {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            bone_id: c.u16()?,
            unk0: c.u8()?,
            track: c.u8()?,
        })
    }
}

/// `SequenceRootChannelRef`: 6 bytes referring to a root motion channel.
#[derive(Clone, Debug, Default)]
pub struct SequenceRootChannelRef {
    /// Raw bytes.
    pub bytes: [u8; 6],
}

impl SequenceRootChannelRef {
    /// Channel type byte.
    pub fn channel_type(&self) -> u8 {
        self.bytes[0]
    }
    /// Channel index byte.
    pub fn channel_index(&self) -> u8 {
        self.bytes[1]
    }
    /// Offset of the channel data in 32 bit words.
    pub fn data_int_offset(&self) -> u16 {
        u16::from_le_bytes([self.bytes[2], self.bytes[3]])
    }
    /// Offset of the frame data in bits.
    pub fn frame_bit_offset(&self) -> u16 {
        u16::from_le_bytes([self.bytes[4], self.bytes[5]])
    }
}

/// `AnimSequence`: the channels of one bone track.
#[derive(Clone, Debug, Default)]
pub struct AnimSequence {
    /// Channels by index (`None` where the file had a gap).
    pub channels: Vec<Option<AnimChannel>>,
    /// Whether the channels hold a type-7 (cached) quaternion.
    pub is_type7_quat: bool,
    /// The bone id of this track (filled in by [`Animation`]).
    pub bone_id: AnimationBoneId,
}

impl AnimSequence {
    fn ch(&self, i: usize) -> Option<&AnimChannel> {
        self.channels.get(i).and_then(|c| c.as_ref())
    }

    fn ch_f(&self, i: usize, frame: i32) -> f32 {
        self.ch(i).map(|c| c.evaluate_float(frame)).unwrap_or(0.0)
    }

    /// `EvaluateQuaternionType7`.
    pub fn evaluate_quaternion_type7(&self, frame: i32) -> Quat {
        if !self.is_type7_quat {
            return Quat::from_xyzw(
                self.ch_f(0, frame),
                self.ch_f(1, frame),
                self.ch_f(2, frame),
                self.ch_f(3, frame),
            );
        }
        let t7 = [3usize, 4].iter().find_map(|&i| {
            self.ch(i).and_then(|c| match &c.kind {
                ChannelKind::CachedQuaternion { quat_index, .. } => Some((c, *quat_index)),
                _ => None,
            })
        });
        let Some((t7c, qi)) = t7 else {
            return Quat::IDENTITY;
        };
        let x = self.ch_f(0, frame);
        let y = self.ch_f(1, frame);
        let z = self.ch_f(2, frame);
        let n = t7c.evaluate_float(frame);
        match qi {
            0 => Quat::from_xyzw(n, x, y, z),
            1 => Quat::from_xyzw(x, n, y, z),
            2 => Quat::from_xyzw(x, y, n, z),
            3 => Quat::from_xyzw(x, y, z, n),
            _ => Quat::IDENTITY,
        }
    }

    /// `EvaluateQuaternion`.
    pub fn evaluate_quaternion(&self, frame: i32) -> Quat {
        if self.is_type7_quat {
            return self.evaluate_quaternion_type7(frame);
        }
        let v = self.evaluate_vector(frame);
        Quat::from_xyzw(v.x, v.y, v.z, v.w)
    }

    /// `EvaluateVector`.
    pub fn evaluate_vector(&self, frame: i32) -> Vec4 {
        if self.channels.is_empty() {
            return Vec4::ZERO;
        }
        if self.is_type7_quat {
            let q = self.evaluate_quaternion_type7(frame);
            let q = if q.length_squared() > 0.0 {
                q.normalize()
            } else {
                q
            };
            return Vec4::new(q.x, q.y, q.z, q.w);
        }
        let mut v = [0f32; 4];
        let mut c = 0usize;
        for ch in &self.channels {
            if c >= 4 {
                break;
            }
            let Some(ch) = ch else {
                // a gap in the channel list; the C# would throw. Skip a component.
                c += 1;
                continue;
            };
            match &ch.kind {
                ChannelKind::StaticVector3(val) => {
                    for (n, x) in val.to_array().iter().enumerate() {
                        if c + n >= 4 {
                            break;
                        }
                        v[c + n] = *x;
                    }
                    c += 3;
                }
                ChannelKind::StaticQuaternion(val) => {
                    for (n, x) in val.to_array().iter().enumerate() {
                        if c + n >= 4 {
                            break;
                        }
                        v[c + n] = *x;
                    }
                    c += 4;
                }
                _ => {
                    v[c] = ch.evaluate_float(frame);
                    c += 1;
                }
            }
        }
        Vec4::from_array(v)
    }
}

/// A `Sequence` block: a chunk of frames for all bone tracks of an animation.
#[derive(Clone, Debug, Default)]
pub struct Sequence {
    /// Identifier hash.
    pub unknown_00h: u32,
    /// Length of the data in bytes.
    pub data_length: u32,
    /// Offset of the frame data.
    pub frame_offset: u32,
    /// Offset of the root motion refs.
    pub root_motion_refs_offset: u32,
    /// Number of frames in this chunk.
    pub num_frames: u16,
    /// Stride of one frame's data in bytes.
    pub frame_length: u16,
    /// Total ints of the indirect quantize channels.
    pub indirect_quantize_float_num_ints: u16,
    /// Total value bits of the quantize channels per frame.
    pub quantize_float_value_bits: u16,
    /// 64 or 255.
    pub chunk_size: u8,
    /// Root motion ref counts (position in the high nibble, rotation in the low).
    pub root_motion_ref_counts: u8,
    /// Raw data.
    pub data: Vec<u8>,
    /// The parsed bone tracks.
    pub sequences: Vec<AnimSequence>,
    /// Root position refs.
    pub root_position_refs: Vec<SequenceRootChannelRef>,
    /// Root rotation refs.
    pub root_rotation_refs: Vec<SequenceRootChannelRef>,
}

/// Bit/byte reader over a sequence's data (`AnimChannelDataReader`).
struct DataReader<'a> {
    data: &'a [u8],
    num_frames: u16,
    chunk_size: u8,
    position: usize,
    frame: i32,
    frame_offset: u32,
    frame_length: u16,
    channel_list_offset: usize,
    channel_data_offset: usize,
    channel_frame_offset: i64,
    bit_position: i64,
}

fn eof(offset: usize, needed: usize, len: usize) -> Error {
    Error::Eof {
        offset: offset as u64,
        needed,
        len,
    }
}

impl<'a> DataReader<'a> {
    fn new(
        data: &'a [u8],
        num_frames: u16,
        chunk_size: u8,
        frame_offset: u32,
        frame_length: u16,
    ) -> Self {
        let channel_list_offset =
            frame_offset as usize + frame_length as usize * num_frames as usize;
        Self {
            data,
            num_frames,
            chunk_size,
            position: 0,
            frame: 0,
            frame_offset,
            frame_length,
            channel_list_offset,
            channel_data_offset: channel_list_offset + 18,
            channel_frame_offset: 0,
            bit_position: 0,
        }
    }

    fn take(&self, at: usize, n: usize) -> Result<&'a [u8]> {
        at.checked_add(n)
            .and_then(|e| self.data.get(at..e))
            .ok_or_else(|| eof(at, n, self.data.len()))
    }

    fn read_i32(&mut self) -> Result<i32> {
        let b = self.take(self.position, 4)?;
        self.position += 4;
        Ok(i32::from_le_bytes(b.try_into().unwrap()))
    }

    fn read_f32(&mut self) -> Result<f32> {
        let b = self.take(self.position, 4)?;
        self.position += 4;
        Ok(f32::from_le_bytes(b.try_into().unwrap()))
    }

    fn read_vec3(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(
            self.read_f32()?,
            self.read_f32()?,
            self.read_f32()?,
        ))
    }

    fn get_bits(&self, start_bit: i64, length: i32) -> u32 {
        if start_bit < 0 {
            return 0;
        }
        let start_byte = (start_bit / 8) as usize;
        let bit_offset = (start_bit % 8) as i32;
        let mut result = 0u32;
        let mut shift = -bit_offset;
        let mut cur = start_byte;
        let mut remaining = length.clamp(0, 64);
        while remaining > 0 {
            let b = if cur < self.data.len() {
                let v = self.data[cur] as u32;
                cur += 1;
                v
            } else {
                0
            };
            let sb = if shift < 0 {
                b.wrapping_shr((-shift) as u32)
            } else {
                b.wrapping_shl(shift as u32)
            };
            let bm = (1u32.wrapping_shl(remaining.min(8) as u32).wrapping_sub(1))
                .wrapping_shl(shift.max(0) as u32);
            result = result.wrapping_add(sb & bm);
            remaining -= 8 + shift.min(0);
            shift += 8;
        }
        result
    }

    fn read_bits(&mut self, length: i32) -> u32 {
        let b = self.get_bits(self.bit_position, length);
        self.bit_position += length as i64;
        b
    }

    fn read_channel_count(&mut self) -> Result<u16> {
        let b = self.take(self.channel_list_offset, 2)?;
        self.channel_list_offset += 2;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_channel_data_bits(&mut self) -> Result<u16> {
        let b = self.take(self.channel_data_offset, 2)?;
        self.channel_data_offset += 2;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_channel_data_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        let b = self.take(self.channel_data_offset, n)?;
        self.channel_data_offset += n;
        Ok(b.to_vec())
    }

    fn align_channel_data_offset(&mut self, channel_count: usize) {
        let rem = channel_count % 4;
        if rem > 0 {
            self.channel_data_offset += (4 - rem) * 2;
        }
    }

    fn begin_frame(&mut self, f: i32) {
        self.frame = f;
        self.channel_frame_offset =
            (self.frame_offset as i64 + self.frame_length as i64 * f as i64) * 8;
    }

    fn read_frame_bits(&mut self, n: i32) -> u32 {
        let b = self.get_bits(self.channel_frame_offset, n);
        self.channel_frame_offset += n as i64;
        b
    }
}

impl AnimChannel {
    fn new(ty: AnimChannelType, kind: ChannelKind) -> Self {
        Self {
            ty,
            kind,
            sequence: 0,
            index: 0,
            data_offset: 0,
            frame_offset: 0,
        }
    }

    /// `AnimChannel.Read(reader)`.
    fn read(ty: AnimChannelType, r: &mut DataReader<'_>) -> Result<Self> {
        let nf = r.num_frames as usize;
        let kind = match ty {
            AnimChannelType::StaticFloat => ChannelKind::StaticFloat(r.read_f32()?),
            AnimChannelType::StaticVector3 => ChannelKind::StaticVector3(r.read_vec3()?),
            AnimChannelType::StaticQuaternion => {
                let v = r.read_vec3()?;
                let w = (1.0 - v.length_squared()).max(0.0).sqrt();
                ChannelKind::StaticQuaternion(Quat::from_xyzw(v.x, v.y, v.z, w))
            }
            AnimChannelType::RawFloat => ChannelKind::RawFloat(vec![0.0; nf]),
            AnimChannelType::QuantizeFloat => {
                let value_bits = r.read_i32()?;
                let quantum = r.read_f32()?;
                let offset = r.read_f32()?;
                ChannelKind::QuantizeFloat {
                    value_bits,
                    quantum,
                    offset,
                    values: vec![0.0; nf],
                    value_list: vec![0; nf],
                }
            }
            AnimChannelType::IndirectQuantizeFloat => {
                let frame_bits = r.read_i32()?;
                let value_bits = r.read_i32()?;
                let num_ints = r.read_i32()?;
                let quantum = r.read_f32()?;
                let offset = r.read_f32()?;
                if value_bits <= 0 {
                    return Err(Error::invalid(
                        "indirect quantize channel with no value bits",
                    ));
                }
                let n0 = (num_ints as i64 * 32) / value_bits as i64;
                let n1 = (1u64 << (frame_bits.clamp(0, 31) as u32)) as i64 - 1;
                let n = n0.min(n1).clamp(0, 1 << 22) as usize;
                let mut values = Vec::with_capacity(n);
                let mut value_list = Vec::with_capacity(n);
                r.bit_position = r.position as i64 * 8;
                for _ in 0..n {
                    let bits = r.read_bits(value_bits);
                    values.push(bits as f32 * quantum + offset);
                    value_list.push(bits);
                }
                r.position = (r.position as i64 + num_ints as i64 * 4).max(0) as usize;
                ChannelKind::IndirectQuantizeFloat {
                    frame_bits,
                    value_bits,
                    num_ints,
                    quantum,
                    offset,
                    values,
                    value_list,
                    frames: vec![0; nf],
                }
            }
            AnimChannelType::LinearFloat => Self::read_linear(r)?,
            AnimChannelType::CachedQuaternion1 | AnimChannelType::CachedQuaternion2 => {
                ChannelKind::CachedQuaternion {
                    quat_index: 0,
                    values: Vec::new(),
                }
            }
        };
        Ok(Self::new(ty, kind))
    }

    fn read_linear(r: &mut DataReader<'_>) -> Result<ChannelKind> {
        let num_ints = r.read_i32()?;
        let counts = r.read_i32()?;
        let quantum = r.read_f32()?;
        let offset = r.read_f32()?;
        let bit = r.position as i64 * 8;
        let count1 = counts & 0xFF;
        let count2 = (counts >> 8) & 0xFF;
        let count3 = (counts >> 16) & 0xFF;
        let stream_length = r.data.len() as i64 * 8;
        let num_frames = r.num_frames as i64;
        let chunk_size = r.chunk_size as i64;
        if chunk_size == 0 {
            return Err(Error::invalid("linear channel with zero chunk size"));
        }
        let num_chunks = ((chunk_size + num_frames - 1) / chunk_size) as u16 as i64;
        let delta_offset = bit + num_chunks * (count1 + count2) as i64;
        r.bit_position = bit;
        let mut chunk_offsets = vec![0i64; num_chunks as usize];
        let mut chunk_values = vec![0i32; num_chunks as usize];
        let mut frame_values = vec![0f32; num_frames as usize];
        let mut frame_bits = vec![0i32; num_frames as usize];
        for c in &mut chunk_offsets {
            *c = if count1 > 0 {
                r.read_bits(count1) as i32 as i64
            } else {
                0
            };
        }
        for c in &mut chunk_values {
            *c = if count2 > 0 {
                r.read_bits(count2) as i32
            } else {
                0
            };
        }
        for i in 0..num_chunks as usize {
            let doffs = chunk_offsets[i] + delta_offset;
            let mut value = chunk_values[i];
            let cframe = i as i64 * chunk_size;
            r.bit_position = doffs;
            let mut inc = 0i32;
            for j in 0..chunk_size {
                let frame = cframe + j;
                if frame >= num_frames {
                    break;
                }
                frame_values[frame as usize] = value as f32 * quantum + offset;
                frame_bits[frame as usize] = value;
                if j + 1 >= chunk_size {
                    break;
                }
                let mut delta = if count3 != 0 {
                    r.read_bits(count3) as i32
                } else {
                    0
                };
                let so = r.bit_position;
                let maxso = stream_length;
                let mut b = 0u32;
                while b == 0 {
                    b = r.read_bits(1);
                    if r.bit_position >= maxso {
                        break;
                    }
                }
                delta |= ((r.bit_position - so - 1) as i32).wrapping_shl(count3 as u32);
                if delta != 0 {
                    let sign = r.read_bits(1);
                    if sign == 1 {
                        delta = delta.wrapping_neg();
                    }
                }
                inc = inc.wrapping_add(delta);
                value = value.wrapping_add(inc);
            }
        }
        // the C# does `Position -= 16; Position += NumInts * 4;`
        r.position = (r.position as i64 - 16 + num_ints as i64 * 4).max(0) as usize;
        Ok(ChannelKind::LinearFloat {
            num_ints,
            counts,
            quantum,
            offset,
            values: frame_values,
            value_list: frame_bits,
        })
    }

    /// `AnimChannel.ReadFrame(reader)`.
    fn read_frame(&mut self, r: &mut DataReader<'_>) {
        let f = r.frame.max(0) as usize;
        match &mut self.kind {
            ChannelKind::IndirectQuantizeFloat {
                frame_bits, frames, ..
            } => {
                let b = r.read_frame_bits(*frame_bits);
                if let Some(x) = frames.get_mut(f) {
                    *x = b;
                }
            }
            ChannelKind::QuantizeFloat {
                value_bits,
                quantum,
                offset,
                values,
                value_list,
            } => {
                let bits = r.read_frame_bits(*value_bits);
                if let Some(x) = values.get_mut(f) {
                    *x = bits as f32 * *quantum + *offset;
                }
                if let Some(x) = value_list.get_mut(f) {
                    *x = bits;
                }
            }
            ChannelKind::RawFloat(values) => {
                let bits = r.read_frame_bits(32);
                if let Some(x) = values.get_mut(f) {
                    *x = f32::from_bits(bits);
                }
            }
            _ => {}
        }
    }
}

impl Sequence {
    /// Number of root position refs.
    pub fn root_position_ref_count(&self) -> usize {
        ((self.root_motion_ref_counts >> 4) & 0xF) as usize
    }

    /// Number of root rotation refs.
    pub fn root_rotation_ref_count(&self) -> usize {
        (self.root_motion_ref_counts & 0xF) as usize
    }

    /// Read a `Sequence` block (header followed by `data_length` bytes) and parse its channels.
    pub fn read_block(c: &mut ResCursor<'_>) -> Result<Self> {
        let unknown_00h = c.u32()?;
        let data_length = c.u32()?;
        let _unused_08h = c.u32()?;
        let frame_offset = c.u32()?;
        let root_motion_refs_offset = c.u32()?;
        let _unused_14h = c.u16()?;
        let num_frames = c.u16()?;
        let frame_length = c.u16()?;
        let indirect_quantize_float_num_ints = c.u16()?;
        let quantize_float_value_bits = c.u16()?;
        let chunk_size = c.u8()?;
        let root_motion_ref_counts = c.u8()?;
        let data = c.bytes(data_length as usize)?.to_vec();
        let mut s = Self {
            unknown_00h,
            data_length,
            frame_offset,
            root_motion_refs_offset,
            num_frames,
            frame_length,
            indirect_quantize_float_num_ints,
            quantize_float_value_bits,
            chunk_size,
            root_motion_ref_counts,
            data,
            ..Default::default()
        };
        s.parse_data()?;
        Ok(s)
    }

    /// `ParseData()`.
    fn parse_data(&mut self) -> Result<()> {
        let data = std::mem::take(&mut self.data);
        let res = self.parse_data_inner(&data);
        self.data = data;
        res
    }

    fn parse_data_inner(&mut self, data: &[u8]) -> Result<()> {
        let mut reader = DataReader::new(
            data,
            self.num_frames,
            self.chunk_size,
            self.frame_offset,
            self.frame_length,
        );
        let mut channel_lists: Vec<Vec<AnimChannel>> = Vec::with_capacity(9);
        let mut frame_offset = 0i32;
        for i in 0..9 {
            let ty = AnimChannelType::from_index(i).unwrap();
            let channel_count = reader.read_channel_count()? as usize;
            let mut channels = Vec::with_capacity(channel_count);
            for _ in 0..channel_count {
                let channel_data_bit = reader.read_channel_data_bits()?;
                let data_offset = (reader.position / 4) as i32;
                let mut channel = AnimChannel::read(ty, &mut reader)?;
                channel.data_offset = data_offset;
                let sequence = (channel_data_bit >> 2) as i32;
                let mut index = (channel_data_bit & 3) as i32;
                if let ChannelKind::CachedQuaternion { quat_index, .. } = &mut channel.kind {
                    *quat_index = index;
                    index = if ty == AnimChannelType::CachedQuaternion1 {
                        3
                    } else {
                        4
                    };
                }
                channel.sequence = sequence;
                channel.index = index;
                channel.frame_offset = frame_offset;
                frame_offset += channel.frame_bits();
                channels.push(channel);
            }
            reader.align_channel_data_offset(channel_count);
            channel_lists.push(channels);
        }
        for f in 0..self.num_frames as i32 {
            reader.begin_frame(f);
            for list in &mut channel_lists {
                for ch in list.iter_mut() {
                    ch.read_frame(&mut reader);
                }
            }
        }
        // assign channels to sequences according to the read indices
        let max_seq = channel_lists.iter().flatten().map(|c| c.sequence).max();
        let mut sequences: Vec<AnimSequence> = Vec::new();
        if let Some(max_seq) = max_seq {
            let max_seq = max_seq as usize;
            if max_seq > 0x4000 {
                return Err(Error::invalid(format!(
                    "sequence count {max_seq} too large"
                )));
            }
            sequences.resize_with(max_seq + 1, AnimSequence::default);
            for ch in channel_lists.into_iter().flatten() {
                let s = &mut sequences[ch.sequence as usize];
                let idx = ch.index as usize;
                if s.channels.len() <= idx {
                    s.channels.resize(idx + 1, None);
                }
                if ch.ty == AnimChannelType::CachedQuaternion1 {
                    s.is_type7_quat = true;
                }
                // FirstOrDefault: keep the first channel with this index
                if s.channels[idx].is_none() {
                    s.channels[idx] = Some(ch);
                }
            }
        }
        // cached quaternion values (derived from channels 0..3 of the same sequence)
        let nf = self.num_frames as usize;
        for s in &mut sequences {
            let has_cached = s
                .channels
                .iter()
                .flatten()
                .any(|c| matches!(c.kind, ChannelKind::CachedQuaternion { .. }));
            if !has_cached {
                continue;
            }
            let vals: Vec<f32> = (0..nf as i32)
                .map(|f| {
                    let v = Vec3::new(s.ch_f(0, f), s.ch_f(1, f), s.ch_f(2, f));
                    (1.0 - v.length_squared()).max(0.0).sqrt()
                })
                .collect();
            for ch in s.channels.iter_mut().flatten() {
                if let ChannelKind::CachedQuaternion { values, .. } = &mut ch.kind {
                    *values = vals.clone();
                }
            }
        }
        self.sequences = sequences;
        let num_pos = self.root_position_ref_count();
        let num_rot = self.root_rotation_ref_count();
        for _ in 0..num_pos {
            let b = reader.read_channel_data_bytes(6)?;
            self.root_position_refs.push(SequenceRootChannelRef {
                bytes: b.try_into().unwrap(),
            });
        }
        for _ in 0..num_rot {
            let b = reader.read_channel_data_bytes(6)?;
            self.root_rotation_refs.push(SequenceRootChannelRef {
                bytes: b.try_into().unwrap(),
            });
        }
        Ok(())
    }
}

/// Position within an animation (`Animation.FramePosition`).
#[derive(Clone, Copy, Debug, Default)]
pub struct FramePosition {
    /// First frame.
    pub frame0: i32,
    /// Second frame.
    pub frame1: i32,
    /// Weight of frame 0.
    pub alpha0: f32,
    /// Weight of frame 1.
    pub alpha1: f32,
}

/// An `Animation` block.
#[derive(Clone, Debug, Default)]
pub struct Animation {
    /// Flags byte (0x10).
    pub unknown_10h: u8,
    /// Total frame count.
    pub frames: u16,
    /// Frames per sequence chunk.
    pub sequence_frame_limit: u16,
    /// Duration in seconds.
    pub duration: f32,
    /// Unknown hash at 0x1C.
    pub unknown_1ch: u32,
    /// Maximum sequence block length.
    pub max_seq_block_length: u32,
    /// Usage count.
    pub usage_count: u32,
    /// Sequence chunks (each holds the bone tracks for `sequence_frame_limit` frames).
    pub sequences: Vec<Sequence>,
    /// Bone ids, one per track.
    pub bone_ids: Vec<AnimationBoneId>,
    /// Name hash (from the map entry).
    pub hash: u32,
}

impl Animation {
    fn read_arc(r: &ResourceReader<'_>, addr: u64) -> Result<Self> {
        let mut c = r.at(addr);
        let _vft = c.u32()?;
        let _u04 = c.u32()?;
        let _u08 = c.u32()?;
        let _u0c = c.u32()?;
        let unknown_10h = c.u8()?;
        let _unknown_11h = c.u8()?;
        let _unused_12h = c.u16()?;
        let frames = c.u16()?;
        let sequence_frame_limit = c.u16()?;
        let duration = c.f32()?;
        let unknown_1ch = c.u32()?;
        c.skip(24);
        let max_seq_block_length = c.u32()?;
        let usage_count = c.u32()?;
        let seq_header: ListHeader = c.read()?;
        let bone_header: ListHeader = c.read()?;
        let mut sequences = Vec::with_capacity(seq_header.len());
        for p in r.u64s(seq_header.ptr, seq_header.len())? {
            if p == 0 {
                continue;
            }
            let mut sc = r.at(p);
            sequences.push(Sequence::read_block(&mut sc)?);
        }
        let bone_ids: Vec<AnimationBoneId> = bone_header.items(r)?;
        let mut a = Self {
            unknown_10h,
            frames,
            sequence_frame_limit,
            duration,
            unknown_1ch,
            max_seq_block_length,
            usage_count,
            sequences,
            bone_ids,
            hash: 0,
        };
        a.assign_sequence_bone_ids();
        Ok(a)
    }

    /// `AssignSequenceBoneIds()`.
    pub fn assign_sequence_bone_ids(&mut self) {
        for seq in &mut self.sequences {
            for (i, s) in seq.sequences.iter_mut().enumerate() {
                if let Some(b) = self.bone_ids.get(i) {
                    s.bone_id = *b;
                }
            }
        }
    }

    /// `GetFramePosition(t)`.
    pub fn frame_position(&self, t: f32) -> FramePosition {
        let frames = self.frames.max(1) as f32;
        let nframes = (self.frames as f32 - 1.0).max(0.0);
        let dur = if self.duration > 0.0 {
            self.duration
        } else {
            1.0
        };
        let cur = (t / dur) * nframes;
        let cur = if cur.is_finite() { cur } else { 0.0 };
        let f0 = (cur as u16 as i32) % (frames as i32);
        FramePosition {
            frame0: f0,
            frame1: f0 + 1,
            alpha1: cur - cur.floor(),
            alpha0: 1.0 - (cur - cur.floor()),
        }
    }

    fn track(&self, frame: &FramePosition, bone_index: usize) -> Option<(&AnimSequence, i32)> {
        let limit = self.sequence_frame_limit.max(1) as i32;
        let s = (frame.frame0 / limit) as usize;
        let f0 = frame.frame0 % limit;
        let seq = self.sequences.get(s)?;
        seq.sequences.get(bone_index).map(|a| (a, f0))
    }

    /// `EvaluateVector4(frame, boneIndex, interpolate)`.
    pub fn evaluate_vector4(
        &self,
        frame: &FramePosition,
        bone_index: usize,
        interpolate: bool,
    ) -> Vec4 {
        let Some((a, f0)) = self.track(frame, bone_index) else {
            return Vec4::ZERO;
        };
        let v0 = a.evaluate_vector(f0);
        if !interpolate {
            return v0;
        }
        let v1 = a.evaluate_vector(f0 + 1);
        v0 * frame.alpha0 + v1 * frame.alpha1
    }

    /// `EvaluateQuaternion(frame, boneIndex, interpolate)`.
    pub fn evaluate_quaternion(
        &self,
        frame: &FramePosition,
        bone_index: usize,
        interpolate: bool,
    ) -> Quat {
        let Some((a, f0)) = self.track(frame, bone_index) else {
            return Quat::IDENTITY;
        };
        let q0 = a.evaluate_quaternion(f0);
        if !interpolate {
            return q0;
        }
        let q1 = a.evaluate_quaternion(f0 + 1);
        let v = frame.alpha1;
        let vi = 1.0 - v;
        let r = Quat::from_xyzw(
            vi * q0.x + v * q1.x,
            vi * q0.y + v * q1.y,
            vi * q0.z + v * q1.z,
            vi * q0.w + v * q1.w,
        );
        if r.length_squared() > 0.0 {
            r.normalize()
        } else {
            Quat::IDENTITY
        }
    }

    /// `FindBoneIndex(boneTag, track)`.
    pub fn find_bone_index(&self, bone_tag: u16, track: u8) -> Option<usize> {
        self.bone_ids
            .iter()
            .position(|b| b.bone_id == bone_tag && b.track == track)
    }
}

/// `ClipType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipType {
    /// `ClipAnimation`.
    Animation = 1,
    /// `ClipAnimationList`.
    AnimationList = 2,
}

/// An entry of a `ClipAnimationList` (`ClipAnimationsEntry`).
#[derive(Clone, Debug, Default)]
pub struct ClipAnimationEntry {
    /// Start time.
    pub start_time: f32,
    /// End time.
    pub end_time: f32,
    /// Rate.
    pub rate: f32,
    /// The animation.
    pub animation: Option<Arc<Animation>>,
}

impl ClipAnimationEntry {
    /// `GetPlaybackTime(currentTime)`.
    pub fn playback_time(&self, current_time: f64) -> f32 {
        playback(self.start_time, self.end_time, self.rate, current_time)
    }
}

fn playback(start: f32, end: f32, rate: f32, current: f64) -> f32 {
    let scaled = current * rate as f64;
    let duration = (end - start) as f64;
    if duration <= 0.0 || !duration.is_finite() {
        return start;
    }
    let pos = scaled % duration;
    start + pos as f32
}

/// Type specific data of a clip.
#[derive(Clone, Debug)]
pub enum ClipData {
    /// `ClipAnimation`.
    Animation {
        /// Start time.
        start_time: f32,
        /// End time.
        end_time: f32,
        /// Rate.
        rate: f32,
        /// The animation.
        animation: Option<Arc<Animation>>,
    },
    /// `ClipAnimationList`.
    AnimationList {
        /// Total duration.
        duration: f32,
        /// The animations.
        animations: Vec<ClipAnimationEntry>,
    },
}

/// `ClipBase` and its two subclasses.
#[derive(Clone, Debug)]
pub struct Clip {
    /// Name hash (from the clip map entry).
    pub hash: u32,
    /// Raw type value (1 animation, 2 animation list).
    pub clip_type: u32,
    /// Clip name (usually a path ending in `.clip`).
    pub name: String,
    /// Pointer to the tag list (not decoded).
    pub tags_pointer: u64,
    /// Pointer to the property map (not decoded).
    pub properties_pointer: u64,
    /// Type specific data.
    pub data: ClipData,
}

impl Clip {
    /// `ShortName`: file name without folders and extension, lower case.
    pub fn short_name(&self) -> String {
        let name = self.name.replace('\\', "/");
        let name = match name.rfind('/') {
            Some(i) if i + 1 < name.len() => &name[i + 1..],
            _ => &name[..],
        };
        let name = match name.find('.') {
            Some(i) if i > 0 => &name[..i],
            _ => name,
        };
        name.to_ascii_lowercase()
    }

    /// Duration of the clip in seconds.
    pub fn duration(&self) -> f32 {
        match &self.data {
            ClipData::Animation {
                start_time,
                end_time,
                rate,
                ..
            } => {
                let r = if *rate > 0.0 { *rate } else { 1.0 };
                (end_time - start_time) / r
            }
            ClipData::AnimationList { duration, .. } => *duration,
        }
    }

    /// All animations with their playback time at `current_time` (the C# `UpdateAnim(cme)`).
    pub fn animations_at(&self, current_time: f64) -> Vec<(&Arc<Animation>, f32)> {
        match &self.data {
            ClipData::Animation {
                start_time,
                end_time,
                rate,
                animation,
            } => animation
                .iter()
                .map(|a| (a, playback(*start_time, *end_time, *rate, current_time)))
                .collect(),
            ClipData::AnimationList {
                duration,
                animations,
            } => {
                let _ = duration;
                animations
                    .iter()
                    .filter_map(|e| {
                        e.animation
                            .as_ref()
                            .map(|a| (a, e.playback_time(current_time)))
                    })
                    .collect()
            }
        }
    }

    /// Playback time of a `ClipAnimationList` (`GetPlaybackTime`): `time % duration`.
    pub fn list_playback_time(&self, current_time: f64) -> f32 {
        match &self.data {
            ClipData::AnimationList { duration, .. } if *duration > 0.0 => {
                (current_time % *duration as f64) as f32
            }
            _ => 0.0,
        }
    }
}

/// An entry of the clip map.
#[derive(Clone, Debug)]
pub struct ClipMapEntry {
    /// Name hash.
    pub hash: u32,
    /// The clip (`None` when the pointer was null or the type unknown).
    pub clip: Option<Arc<Clip>>,
}

/// An entry of the animation map.
#[derive(Clone, Debug)]
pub struct AnimationMapEntry {
    /// Name hash.
    pub hash: u32,
    /// The animation.
    pub animation: Option<Arc<Animation>>,
}

/// `ClipDictionary` (the content of a `.ycd`).
#[derive(Clone, Debug, Default)]
pub struct ClipDictionary {
    /// Capacity of the clip hash table.
    pub clips_map_capacity: u16,
    /// Number of clips.
    pub clips_map_entries: u16,
    /// All clips (hash chains flattened).
    pub clips: Vec<ClipMapEntry>,
    /// All animations (hash chains flattened).
    pub animations: Vec<AnimationMapEntry>,
    /// Clip lookup by name hash.
    pub clip_map: HashMap<u32, usize>,
    /// Animation lookup by name hash.
    pub anim_map: HashMap<u32, usize>,
}

impl ClipDictionary {
    /// Parse a YCD resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        let mut c = r.root();
        c.skip(16); // pgBase
        let _u10 = c.u32()?;
        let _u14 = c.u32()?;
        let animations_pointer = c.u64()?;
        let _u20 = c.u32()?;
        let _u24 = c.u32()?;
        let clips_pointer = c.u64()?;
        let clips_map_capacity = c.u16()?;
        let clips_map_entries = c.u16()?;

        let mut anim_cache: HashMap<u64, Arc<Animation>> = HashMap::new();
        let mut get_anim = |ptr: u64| -> Result<Option<Arc<Animation>>> {
            if ptr == 0 {
                return Ok(None);
            }
            if let Some(a) = anim_cache.get(&ptr) {
                return Ok(Some(a.clone()));
            }
            let a = Arc::new(Animation::read_arc(&r, ptr)?);
            anim_cache.insert(ptr, a.clone());
            Ok(Some(a))
        };

        // animation map
        let mut animations = Vec::new();
        if animations_pointer != 0 {
            let mut ac = r.at(animations_pointer);
            ac.skip(24);
            let table_ptr = ac.u64()?;
            let capacity = ac.u16()? as usize;
            for head in r.u64s(table_ptr, capacity)? {
                let mut next = head;
                let mut guard = 0;
                while next != 0 && guard < 100_000 {
                    guard += 1;
                    let mut ec = r.at(next);
                    let hash = ec.u32()?;
                    let _u04 = ec.u32()?;
                    let anim_ptr = ec.u64()?;
                    let next_ptr = ec.u64()?;
                    let animation = get_anim(anim_ptr)?;
                    animations.push(AnimationMapEntry { hash, animation });
                    next = next_ptr;
                }
            }
        }

        // clip map
        let mut clips = Vec::new();
        for head in r.u64s(clips_pointer, clips_map_capacity as usize)? {
            let mut next = head;
            let mut guard = 0;
            while next != 0 && guard < 100_000 {
                guard += 1;
                let mut ec = r.at(next);
                let hash = ec.u32()?;
                let _u04 = ec.u32()?;
                let clip_ptr = ec.u64()?;
                let next_ptr = ec.u64()?;
                let clip = if clip_ptr != 0 {
                    read_clip(&r, clip_ptr, hash, &mut get_anim)?.map(Arc::new)
                } else {
                    None
                };
                clips.push(ClipMapEntry { hash, clip });
                next = next_ptr;
            }
        }

        let clip_map = clips.iter().enumerate().map(|(i, c)| (c.hash, i)).collect();
        let anim_map = animations
            .iter()
            .enumerate()
            .map(|(i, a)| (a.hash, i))
            .collect();
        let d = Self {
            clips_map_capacity,
            clips_map_entries,
            clips,
            animations,
            clip_map,
            anim_map,
        };
        for c in d.clips.iter().filter_map(|c| c.clip.as_ref()) {
            JenkIndex::global().ensure(&c.short_name());
        }
        Ok(d)
    }

    /// Look up a clip by name hash.
    pub fn clip(&self, hash: u32) -> Option<&Arc<Clip>> {
        self.clip_map
            .get(&hash)
            .and_then(|&i| self.clips[i].clip.as_ref())
    }

    /// Look up an animation by name hash.
    pub fn animation(&self, hash: u32) -> Option<&Arc<Animation>> {
        self.anim_map
            .get(&hash)
            .and_then(|&i| self.animations[i].animation.as_ref())
    }

    /// `BuildCutsceneMap(cutIndex)`: clips by hash of their short name with the `-N` and `_dual`
    /// suffixes removed.
    pub fn cutscene_map(&self, cut_index: i32) -> HashMap<u32, Arc<Clip>> {
        let suffix = format!("-{cut_index}");
        let mut m = HashMap::new();
        for c in self.clips.iter().filter_map(|c| c.clip.as_ref()) {
            let mut sn = c.short_name();
            if let Some(s) = sn.strip_suffix(&suffix) {
                sn = s.to_string();
            }
            if let Some(s) = sn.strip_suffix("_dual") {
                sn = s.to_string();
            }
            let h = JenkIndex::global().ensure(&sn);
            m.insert(h, c.clone());
        }
        m
    }
}

fn read_clip(
    r: &ResourceReader<'_>,
    addr: u64,
    hash: u32,
    get_anim: &mut dyn FnMut(u64) -> Result<Option<Arc<Animation>>>,
) -> Result<Option<Clip>> {
    let mut c = r.at(addr);
    let _vft = c.u32()?;
    c.skip(12);
    let clip_type = c.u32()?;
    let _u14 = c.u32()?;
    let name_ptr = c.u64()?;
    let _name_len = c.u16()?;
    let _name_cap = c.u16()?;
    let _u24 = c.u32()?;
    let _u28 = c.u64()?;
    let _u30 = c.u32()?;
    let _u34 = c.u32()?;
    let tags_pointer = c.u64()?;
    let properties_pointer = c.u64()?;
    let _u48 = c.u32()?;
    let _u4c = c.u32()?;
    let name = r.string_at(name_ptr)?;
    let data = match clip_type {
        1 => {
            let anim_ptr = c.u64()?;
            let start_time = c.f32()?;
            let end_time = c.f32()?;
            let rate = c.f32()?;
            ClipData::Animation {
                start_time,
                end_time,
                rate,
                animation: get_anim(anim_ptr)?,
            }
        }
        2 => {
            let animations_ptr = c.u64()?;
            let count1 = c.u16()? as usize;
            let _count2 = c.u16()?;
            let _u5c = c.u32()?;
            let duration = c.f32()?;
            let mut animations = Vec::with_capacity(count1);
            if animations_ptr != 0 {
                let mut ec = r.at(animations_ptr);
                for _ in 0..count1 {
                    let start_time = ec.f32()?;
                    let end_time = ec.f32()?;
                    let rate = ec.f32()?;
                    let _u0c = ec.u32()?;
                    let anim_ptr = ec.u64()?;
                    animations.push(ClipAnimationEntry {
                        start_time,
                        end_time,
                        rate,
                        animation: get_anim(anim_ptr)?,
                    });
                }
            }
            ClipData::AnimationList {
                duration,
                animations,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(Clip {
        hash,
        clip_type,
        name,
        tags_pointer,
        properties_pointer,
        data,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits() {
        let data = [0b1010_1100u8, 0b0000_0011, 0xff, 0x01];
        let r = DataReader::new(&data, 1, 64, 0, 0);
        assert_eq!(r.get_bits(0, 4), 0b1100);
        assert_eq!(r.get_bits(4, 4), 0b1010);
        assert_eq!(r.get_bits(4, 8), 0b0011_1010);
        assert_eq!(r.get_bits(8, 10), 0x303);
        assert_eq!(r.get_bits(-1, 4), 0);
        assert_eq!(r.get_bits(100, 4), 0);
    }

    #[test]
    fn clip_short_name() {
        let c = Clip {
            hash: 0,
            clip_type: 1,
            name: "pack:/Foo\\Bar_Idle.clip".into(),
            tags_pointer: 0,
            properties_pointer: 0,
            data: ClipData::AnimationList {
                duration: 1.0,
                animations: vec![],
            },
        };
        assert_eq!(c.short_name(), "bar_idle");
    }

    #[test]
    fn static_channels_evaluate() {
        let mk = |kind| AnimChannel::new(AnimChannelType::StaticFloat, kind);
        let seq = AnimSequence {
            channels: vec![Some(AnimChannel::new(
                AnimChannelType::StaticVector3,
                ChannelKind::StaticVector3(Vec3::new(1.0, 2.0, 3.0)),
            ))],
            ..Default::default()
        };
        assert_eq!(seq.evaluate_vector(5), Vec4::new(1.0, 2.0, 3.0, 0.0));
        let seq2 = AnimSequence {
            channels: vec![
                Some(mk(ChannelKind::StaticFloat(0.5))),
                Some(mk(ChannelKind::RawFloat(vec![1.0, 2.0]))),
            ],
            ..Default::default()
        };
        assert_eq!(seq2.evaluate_vector(3), Vec4::new(0.5, 2.0, 0.0, 0.0));
    }

    #[test]
    fn playback_wraps() {
        assert!((playback(1.0, 3.0, 1.0, 5.0) - 2.0).abs() < 1e-6);
        assert_eq!(playback(1.0, 1.0, 1.0, 5.0), 1.0);
    }
}
