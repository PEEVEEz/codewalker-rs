//! Audio wave containers (port of `AwcFile.cs`): streams, chunks, RSXXTEA decryption,
//! multichannel stream blocks, ADPCM decoding and WAV export.

use cw_core::{DataReader, Endian, Error, JenkIndex, Result};

/// `"ADAT"` as a little-endian u32.
pub const AWC_MAGIC_LE: u32 = 0x5441_4441;
/// `"ADAT"` as a big-endian u32.
pub const AWC_MAGIC_BE: u32 = 0x4144_4154;

/// Rockstar's modified XXTEA, decrypting in place (trailing bytes beyond a multiple of 4 are left).
pub fn decrypt_rsxxtea(data: &mut [u8], key: &[u32; 4]) {
    let n = data.len() / 4;
    if n == 0 {
        return;
    }
    let mut blocks: Vec<u32> = data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let mut b = blocks[0];
    let mut i = 0x9E37_79B9u32.wrapping_mul((6 + 52 / n) as u32);
    loop {
        for bi in (0..n).rev() {
            let a = blocks[if bi > 0 { bi } else { n } - 1];
            let t1 = ((a >> 5) ^ (b << 2)).wrapping_add((b >> 3) ^ (a << 4));
            let t2 =
                (i ^ b).wrapping_add(key[(bi & 3) ^ ((i >> 2) as usize & 3)] ^ a ^ 0x7B3A_207F);
            b = blocks[bi].wrapping_sub(t1 ^ t2);
            blocks[bi] = b;
        }
        i = i.wrapping_sub(0x9E37_79B9);
        if i == 0 {
            break;
        }
    }
    for (c, v) in data.as_chunks_mut::<4>().0.iter_mut().zip(blocks) {
        c.copy_from_slice(&v.to_le_bytes());
    }
}

/// Inverse of [`decrypt_rsxxtea`].
pub fn encrypt_rsxxtea(data: &mut [u8], key: &[u32; 4]) {
    let n = data.len() / 4;
    if n == 0 {
        return;
    }
    let mut blocks: Vec<u32> = data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let mut rounds = 6 + 52 / n;
    let mut sum = 0u32;
    let mut z = blocks[n - 1];
    loop {
        sum = sum.wrapping_add(0x9E37_79B9);
        let e = ((sum >> 2) & 3) as usize;
        for p in 0..n {
            let y = blocks[(p + 1) % n];
            let t1 = ((z >> 5) ^ (y << 2)).wrapping_add((y >> 3) ^ (z << 4));
            let t2 = (sum ^ y).wrapping_add(key[(p & 3) ^ e] ^ z ^ 0x7B3A_207F);
            z = blocks[p].wrapping_add(t1 ^ t2);
            blocks[p] = z;
        }
        rounds -= 1;
        if rounds == 0 {
            break;
        }
    }
    for (c, v) in data.as_chunks_mut::<4>().0.iter_mut().zip(blocks) {
        c.copy_from_slice(&v.to_le_bytes());
    }
}

/// Audio codec of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwcCodec {
    /// 16 bit PCM.
    Pcm,
    /// IMA ADPCM (2048 byte blocks).
    Adpcm,
    /// Anything else.
    Other(u8),
}

impl AwcCodec {
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Pcm,
            4 => Self::Adpcm,
            o => Self::Other(o),
        }
    }
    /// Name as shown by CodeWalker.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pcm => "PCM",
            Self::Adpcm => "ADPCM",
            Self::Other(_) => "Unknown",
        }
    }
}

/// Chunk type (last byte of the hash of the chunk name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwcChunkType {
    /// 0x55
    Data,
    /// 0xFA
    Format,
    /// 0x5C
    Animation,
    /// 0x36
    Peak,
    /// 0x68
    Mid,
    /// 0x2B
    Gesture,
    /// 0x5A
    GranularGrains,
    /// 0xD9
    GranularLoops,
    /// 0xBD
    Markers,
    /// 0x48
    StreamFormat,
    /// 0xA3
    SeekTable,
    /// Unrecognised type byte.
    Unknown(u8),
}

impl AwcChunkType {
    fn from_u8(v: u8) -> Self {
        match v {
            0x55 => Self::Data,
            0xFA => Self::Format,
            0x5C => Self::Animation,
            0x36 => Self::Peak,
            0x68 => Self::Mid,
            0x2B => Self::Gesture,
            0x5A => Self::GranularGrains,
            0xD9 => Self::GranularLoops,
            0xBD => Self::Markers,
            0x48 => Self::StreamFormat,
            0xA3 => Self::SeekTable,
            o => Self::Unknown(o),
        }
    }
    /// Name as in CodeWalker's enum.
    pub fn name(self) -> String {
        match self {
            Self::Data => "data".into(),
            Self::Format => "format".into(),
            Self::Animation => "animation".into(),
            Self::Peak => "peak".into(),
            Self::Mid => "mid".into(),
            Self::Gesture => "gesture".into(),
            Self::GranularGrains => "granulargrains".into(),
            Self::GranularLoops => "granularloops".into(),
            Self::Markers => "markers".into(),
            Self::StreamFormat => "streamformat".into(),
            Self::SeekTable => "seektable".into(),
            Self::Unknown(v) => format!("unknown_{v:02X}"),
        }
    }
}

/// Chunk table entry (`AwcChunkInfo`).
#[derive(Clone, Debug)]
pub struct AwcChunkInfo {
    /// Raw 64 bit value.
    pub raw: u64,
    /// Chunk type.
    pub ty: AwcChunkType,
    /// Size in bytes.
    pub size: u32,
    /// Offset in the file.
    pub offset: u32,
}

/// `AwcFormatChunk`: single channel stream format.
#[derive(Clone, Debug, Default)]
pub struct AwcFormatChunk {
    /// Sample count.
    pub samples: u32,
    /// Loop point.
    pub loop_point: i32,
    /// Sample rate.
    pub samples_per_second: u16,
    /// Headroom.
    pub headroom: i16,
    /// Loop begin.
    pub loop_begin: u16,
    /// Loop end.
    pub loop_end: u16,
    /// Play end.
    pub play_end: u16,
    /// Play begin.
    pub play_begin: u8,
    /// Codec byte.
    pub codec: u8,
    /// Optional peak value (24 byte form).
    pub peak: Option<u32>,
}

impl AwcFormatChunk {
    /// Decoded codec.
    pub fn codec(&self) -> AwcCodec {
        AwcCodec::from_u8(self.codec)
    }
}

/// `AwcStreamFormat`: one channel of a multichannel stream.
#[derive(Clone, Debug, Default)]
pub struct AwcStreamFormat {
    /// Stream id (hash).
    pub id: u32,
    /// Sample count.
    pub samples: u32,
    /// Headroom.
    pub headroom: i16,
    /// Sample rate.
    pub samples_per_second: u16,
    /// Codec byte.
    pub codec: u8,
    /// Unused.
    pub unused1: u8,
    /// Unused.
    pub unused2: u16,
}

impl AwcStreamFormat {
    /// Decoded codec.
    pub fn codec(&self) -> AwcCodec {
        AwcCodec::from_u8(self.codec)
    }
}

/// `AwcStreamFormatChunk`.
#[derive(Clone, Debug, Default)]
pub struct AwcStreamFormatChunk {
    /// Number of large blocks.
    pub block_count: u32,
    /// Size of a large block.
    pub block_size: u32,
    /// Channel count.
    pub channel_count: u32,
    /// Channels.
    pub channels: Vec<AwcStreamFormat>,
}

/// A gesture entry.
#[derive(Clone, Debug, Default)]
pub struct AwcGesture {
    /// Name hash.
    pub name: u32,
    /// Unknown.
    pub unk_uint1: u32,
    /// Unknown floats.
    pub unk_floats: [f32; 6],
    /// Unknown.
    pub unk_uint2: u32,
}

/// A granular grain.
#[derive(Clone, Debug, Default)]
pub struct AwcGranularGrain {
    /// Unknown (sample offset?).
    pub unk_uint1: u32,
    /// Unknown float.
    pub unk_float1: f32,
    /// Unknown.
    pub unk_ushort1: u16,
    /// Unknown.
    pub unk_ushort2: u16,
}

/// A granular loop.
#[derive(Clone, Debug, Default)]
pub struct AwcGranularLoop {
    /// Unknown (style).
    pub unk_uint1: u32,
    /// Identifier hash.
    pub identifier: u32,
    /// Grain indices.
    pub grains: Vec<u32>,
}

/// A marker.
#[derive(Clone, Debug, Default)]
pub struct AwcMarker {
    /// Name hash.
    pub name: u32,
    /// Value (float or hash).
    pub value: u32,
    /// Sample offset.
    pub sample_offset: u32,
    /// Unused.
    pub unused: u32,
}

/// A parsed chunk.
#[derive(Clone, Debug)]
pub enum AwcChunk {
    /// Raw audio data.
    Data(Vec<u8>),
    /// Single channel format.
    Format(AwcFormatChunk),
    /// Animation (embedded YCD resource, raw bytes).
    Animation(Vec<u8>),
    /// Peak values.
    Peak(Vec<u16>),
    /// MIDI data.
    Mid(Vec<u8>),
    /// Gestures.
    Gesture(Vec<AwcGesture>),
    /// Granular grains + trailing float.
    GranularGrains(Vec<AwcGranularGrain>, f32),
    /// Granular loops.
    GranularLoops(Vec<AwcGranularLoop>),
    /// Markers.
    Markers(Vec<AwcMarker>),
    /// Multichannel format.
    StreamFormat(AwcStreamFormatChunk),
    /// Seek table.
    SeekTable(Vec<u32>),
    /// Unknown chunk type, raw bytes.
    Unknown(u8, Vec<u8>),
}

impl AwcChunk {
    /// One line description like CodeWalker's `ToString`.
    pub fn describe(&self) -> String {
        match self {
            Self::Data(d) => format!("data: {} bytes", d.len()),
            Self::Format(f) => format!(
                "format: {}: {} samples, {} samples/sec, headroom: {}",
                f.codec().name(),
                f.samples,
                f.samples_per_second,
                f.headroom
            ),
            Self::Animation(d) => format!("animation: {} bytes", d.len()),
            Self::Peak(p) => format!("peak: {} values", p.len()),
            Self::Mid(d) => format!("mid: {} bytes", d.len()),
            Self::Gesture(g) => format!("gesture: {} items", g.len()),
            Self::GranularGrains(g, _) => format!("granulargrains: {} items", g.len()),
            Self::GranularLoops(g) => format!("granularloops: {} items", g.len()),
            Self::Markers(m) => format!("markers: {} items", m.len()),
            Self::StreamFormat(s) => format!(
                "streamformat: {} channels, {} blocks, {} bytes per block",
                s.channel_count, s.block_count, s.block_size
            ),
            Self::SeekTable(s) => format!("seektable: {} items", s.len()),
            Self::Unknown(t, d) => format!("unknown {t:02X}: {} bytes", d.len()),
        }
    }
}

/// One channel of a multichannel stream block.
#[derive(Clone, Debug, Default)]
pub struct AwcStreamDataChannel {
    /// Start block.
    pub start_block: i32,
    /// Number of 2048 byte blocks.
    pub block_count: i32,
    /// Sample count.
    pub sample_count: i32,
    /// Per block sample offsets.
    pub sample_offsets: Vec<i32>,
    /// Channel data (`block_count * 2048` bytes).
    pub data: Vec<u8>,
}

/// A large block of a multichannel stream.
#[derive(Clone, Debug, Default)]
pub struct AwcStreamDataBlock {
    /// Block length in bytes.
    pub data_length: usize,
    /// Sample offset (from the seek table).
    pub sample_offset: u32,
    /// Channels.
    pub channels: Vec<AwcStreamDataChannel>,
}

impl AwcStreamDataBlock {
    fn read(data: &[u8], channel_count: u32, endian: Endian, sample_offset: u32) -> Result<Self> {
        let mut r = DataReader::with_endian(data, endian);
        let mut channels = Vec::new();
        for _ in 0..channel_count {
            let start_block = r.i32()?;
            let block_count = r.i32()?;
            r.skip(4);
            let sample_count = r.i32()?;
            r.skip(8);
            channels.push(AwcStreamDataChannel {
                start_block,
                block_count,
                sample_count,
                ..Default::default()
            });
        }
        for c in &mut channels {
            let n = (c.block_count.max(0) as usize).min(r.remaining() / 4);
            for _ in 0..n {
                c.sample_offsets.push(r.i32()?);
            }
        }
        let pos = r.position();
        r.skip((0x800 - (pos % 0x800)) % 0x800);
        for c in &mut channels {
            let n = (c.block_count.max(0) as usize).saturating_mul(2048);
            let n = n.min(r.remaining());
            c.data = r.bytes(n)?.to_vec();
        }
        Ok(Self {
            data_length: data.len(),
            sample_offset,
            channels,
        })
    }
}

/// A stream (one sound) of the container.
#[derive(Clone, Debug, Default)]
pub struct AwcStream {
    /// Raw stream info value.
    pub raw: u32,
    /// Stream id (29 bit hash).
    pub id: u32,
    /// Chunk table entries.
    pub chunk_infos: Vec<AwcChunkInfo>,
    /// Parsed chunks.
    pub chunks: Vec<AwcChunk>,
    /// Index of the multichannel source stream, for channel streams.
    pub stream_source: Option<usize>,
    /// Channel format taken from the source.
    pub stream_format: Option<AwcStreamFormat>,
    /// Channel index within the source.
    pub stream_channel_index: usize,
    /// Decoded large blocks (multichannel source only).
    pub stream_blocks: Vec<AwcStreamDataBlock>,
}

impl AwcStream {
    /// The format chunk.
    pub fn format_chunk(&self) -> Option<&AwcFormatChunk> {
        self.chunks.iter().find_map(|c| match c {
            AwcChunk::Format(f) => Some(f),
            _ => None,
        })
    }
    /// The multichannel format chunk.
    pub fn stream_format_chunk(&self) -> Option<&AwcStreamFormatChunk> {
        self.chunks.iter().find_map(|c| match c {
            AwcChunk::StreamFormat(f) => Some(f),
            _ => None,
        })
    }
    /// The data chunk bytes.
    pub fn data_chunk(&self) -> Option<&[u8]> {
        self.chunks.iter().find_map(|c| match c {
            AwcChunk::Data(d) => Some(d.as_slice()),
            _ => None,
        })
    }
    /// The MIDI chunk bytes.
    pub fn midi(&self) -> Option<&[u8]> {
        self.chunks.iter().find_map(|c| match c {
            AwcChunk::Mid(d) => Some(d.as_slice()),
            _ => None,
        })
    }
    /// Markers.
    pub fn markers(&self) -> Option<&[AwcMarker]> {
        self.chunks.iter().find_map(|c| match c {
            AwcChunk::Markers(d) => Some(d.as_slice()),
            _ => None,
        })
    }
    /// Sample rate.
    pub fn samples_per_second(&self) -> u32 {
        self.format_chunk()
            .map(|f| f.samples_per_second as u32)
            .or(self
                .stream_format
                .as_ref()
                .map(|f| f.samples_per_second as u32))
            .unwrap_or(0)
    }
    /// Sample count.
    pub fn sample_count(&self) -> u32 {
        self.format_chunk()
            .map(|f| f.samples)
            .or(self.stream_format.as_ref().map(|f| f.samples))
            .unwrap_or(0)
    }
    /// Codec.
    pub fn codec(&self) -> AwcCodec {
        if let Some(f) = &self.stream_format {
            return f.codec();
        }
        self.format_chunk()
            .map(|f| f.codec())
            .unwrap_or(AwcCodec::Pcm)
    }
    /// Length in seconds.
    pub fn length_seconds(&self) -> f32 {
        if let Some(f) = self.format_chunk() {
            return f.samples as f32 / f.samples_per_second.max(1) as f32;
        }
        if let Some(f) = &self.stream_format {
            return f.samples as f32 / f.samples_per_second.max(1) as f32;
        }
        if let Some(c) = self.stream_format_chunk().and_then(|s| s.channels.first()) {
            return c.samples as f32 / c.samples_per_second.max(1) as f32;
        }
        0.0
    }
    /// "PCM, 44100 Hz" style type description.
    pub fn type_string(&self) -> String {
        if self.midi().is_some() {
            return "MIDI".into();
        }
        let hz = self.samples_per_second();
        let c = self.codec().name();
        if hz > 0 {
            format!("{c}, {hz} Hz")
        } else {
            c.into()
        }
    }
    /// Size of the audio data in bytes.
    pub fn byte_length(&self, awc: &AwcFile) -> usize {
        if let Some(m) = self.midi() {
            return m.len();
        }
        if let Some(d) = self.data_chunk() {
            return d.len();
        }
        if let Some(src) = self.stream_source.and_then(|s| awc.streams.get(s)) {
            return src
                .stream_blocks
                .iter()
                .filter_map(|b| b.channels.get(self.stream_channel_index))
                .map(|c| c.data.len())
                .sum();
        }
        0
    }
}

/// An audio wave container.
#[derive(Clone, Debug, Default)]
pub struct AwcFile {
    /// File name.
    pub name: String,
    /// Magic.
    pub magic: u32,
    /// Version.
    pub version: u16,
    /// Flags.
    pub flags: u16,
    /// Stream count.
    pub stream_count: u32,
    /// Offset of the chunk data.
    pub data_offset: u32,
    /// Index of the first chunk per stream (when the flag is set).
    pub chunk_indices: Vec<u16>,
    /// The whole file was RSXXTEA encrypted.
    pub whole_file_encrypted: bool,
    /// Streams.
    pub streams: Vec<AwcStream>,
    /// Index of the multichannel source stream.
    pub multi_channel_source: Option<usize>,
}

impl AwcFile {
    /// `ChunkIndicesFlag`.
    pub fn chunk_indices_flag(&self) -> bool {
        self.flags & 1 != 0
    }
    /// `SingleChannelEncryptFlag`.
    pub fn single_channel_encrypt_flag(&self) -> bool {
        self.flags & 2 != 0
    }
    /// `MultiChannelFlag`.
    pub fn multi_channel_flag(&self) -> bool {
        self.flags & 4 != 0
    }
    /// `MultiChannelEncryptFlag`.
    pub fn multi_channel_encrypt_flag(&self) -> bool {
        self.flags & 8 != 0
    }

    /// Parse with the global `PC_AWC_KEY` (needed only for encrypted files).
    pub fn from_bytes(data: &[u8], name: &str) -> Result<Self> {
        let key = cw_crypto::global().map(|k| k.awc_key);
        Self::from_bytes_with_key(data, name, key.as_ref())
    }

    /// Parse with an explicit AWC key.
    pub fn from_bytes_with_key(data: &[u8], name: &str, key: Option<&[u32; 4]>) -> Result<Self> {
        if !name.is_empty() {
            let stem = name
                .rsplit_once('.')
                .map(|(s, _)| s)
                .unwrap_or(name)
                .to_lowercase();
            JenkIndex::global().ensure(&format!("{stem}_left"));
            JenkIndex::global().ensure(&format!("{stem}_right"));
        }
        if data.len() < 8 {
            return Err(Error::invalid("AWC data null or too short"));
        }
        let mut buf = data.to_vec();
        let mut whole = false;
        let mut magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if magic != AWC_MAGIC_LE && magic != AWC_MAGIC_BE {
            if buf.len().is_multiple_of(4) {
                let key = key.ok_or(Error::NoKeys)?;
                decrypt_rsxxtea(&mut buf, key);
                magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                whole = true;
            } else {
                return Err(Error::invalid("AWC corrupted data"));
            }
        }
        let endian = match magic {
            AWC_MAGIC_LE => Endian::Little,
            AWC_MAGIC_BE => Endian::Big,
            m => return Err(Error::invalid(format!("unexpected AWC magic 0x{m:X}"))),
        };
        let mut awc = AwcFile {
            name: name.to_string(),
            whole_file_encrypted: whole,
            ..Default::default()
        };
        awc.read(&buf, endian, key)?;
        Ok(awc)
    }

    fn read(&mut self, data: &[u8], endian: Endian, key: Option<&[u32; 4]>) -> Result<()> {
        let mut r = DataReader::with_endian(data, endian);
        self.magic = r.u32()?;
        self.version = r.u16()?;
        self.flags = r.u16()?;
        self.stream_count = r.u32()?;
        self.data_offset = r.u32()?;
        let count = self.stream_count as usize;
        if count > data.len() / 4 {
            return Err(Error::invalid("AWC stream count exceeds file size"));
        }
        if self.chunk_indices_flag() {
            for _ in 0..count {
                self.chunk_indices.push(r.u16()?);
            }
        }
        let mut streams: Vec<AwcStream> = Vec::with_capacity(count);
        let mut counts = Vec::with_capacity(count);
        for _ in 0..count {
            let raw = r.u32()?;
            counts.push((raw >> 29) as usize);
            streams.push(AwcStream {
                raw,
                id: raw & 0x1FFF_FFFF,
                ..Default::default()
            });
        }
        for (s, n) in streams.iter_mut().zip(counts) {
            for _ in 0..n {
                let raw = r.u64()?;
                s.chunk_infos.push(AwcChunkInfo {
                    raw,
                    ty: AwcChunkType::from_u8((raw >> 56) as u8),
                    size: ((raw >> 28) & 0x0FFF_FFFF) as u32,
                    offset: (raw & 0x0FFF_FFFF) as u32,
                });
            }
        }
        let multi = self.multi_channel_flag();
        let mut source = None;
        for (si, s) in streams.iter_mut().enumerate() {
            for ci in s.chunk_infos.clone() {
                let off = ci.offset as usize;
                let size = ci.size as usize;
                if off > data.len() || size > data.len() - off {
                    return Err(Error::invalid(format!(
                        "AWC chunk {} out of range",
                        ci.ty.name()
                    )));
                }
                let mut cr = DataReader::with_endian(&data[off..off + size], endian);
                s.chunks.push(read_chunk(ci.ty, &mut cr, size)?);
            }
            self.decode_stream_data(s, endian, key)?;
            if multi && s.data_chunk().is_some() {
                source = Some(si);
            }
        }
        self.streams = streams;
        self.multi_channel_source = source;
        if let Some(src) = source {
            self.assign_multichannel_sources(src);
        }
        Ok(())
    }

    /// Decrypts data chunks and builds multichannel blocks (`AwcStream.DecodeData`).
    fn decode_stream_data(
        &self,
        s: &mut AwcStream,
        endian: Endian,
        key: Option<&[u32; 4]>,
    ) -> Result<()> {
        if s.data_chunk().is_none() {
            return Ok(());
        }
        if self.multi_channel_flag() {
            let seek: Vec<u32> = s
                .chunks
                .iter()
                .find_map(|c| match c {
                    AwcChunk::SeekTable(t) => Some(t.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let Some(sf) = s.stream_format_chunk().cloned() else {
                return Ok(());
            };
            let bsize = sf.block_size as usize;
            #[allow(clippy::manual_checked_ops)] // keeps the +1 only for the non-zero case
            let bcount = (sf.block_count as usize).min(if bsize > 0 {
                s.data_chunk().map_or(0, |d| d.len()) / bsize + 1
            } else {
                0
            });
            let decrypt = self.multi_channel_encrypt_flag() && !self.whole_file_encrypted;
            let mut blocks = Vec::new();
            let data = s.data_chunk().unwrap_or(&[]);
            for b in 0..bcount {
                let srcoff = b * bsize;
                let blen = bsize.min(data.len().saturating_sub(srcoff));
                let mut bdat = data[srcoff.min(data.len())..srcoff.min(data.len()) + blen].to_vec();
                if decrypt {
                    decrypt_rsxxtea(&mut bdat, key.ok_or(Error::NoKeys)?);
                }
                let mcsoff = seek.get(b).copied().unwrap_or(0);
                blocks.push(AwcStreamDataBlock::read(
                    &bdat,
                    sf.channel_count,
                    endian,
                    mcsoff,
                )?);
            }
            s.stream_blocks = blocks;
        } else if self.single_channel_encrypt_flag() && !self.whole_file_encrypted {
            let key = key.ok_or(Error::NoKeys)?;
            for c in &mut s.chunks {
                if let AwcChunk::Data(d) = c {
                    decrypt_rsxxtea(d, key);
                }
            }
        }
        Ok(())
    }

    fn assign_multichannel_sources(&mut self, src: usize) {
        let chans = self.streams[src]
            .stream_format_chunk()
            .map(|c| c.channels.clone())
            .unwrap_or_default();
        for (i, s) in self.streams.iter_mut().enumerate() {
            if i == src {
                continue;
            }
            let idx = chans.iter().position(|c| c.id == s.id).unwrap_or(0);
            s.stream_source = Some(src);
            s.stream_format = chans.get(idx).cloned();
            s.stream_channel_index = idx;
        }
    }

    /// Display name of a stream: `JenkIndex` string (trying the 3 high bits), else hex.
    pub fn stream_name(&self, idx: usize) -> String {
        self.streams
            .get(idx)
            .map(|s| stream_name_for(s.id))
            .unwrap_or_default()
    }

    /// Raw (possibly ADPCM) data of a stream (`GetRawData`).
    pub fn raw_data(&self, idx: usize) -> Vec<u8> {
        let Some(s) = self.streams.get(idx) else {
            return Vec::new();
        };
        if s.stream_format.is_some()
            && s.data_chunk().is_none()
            && let Some(src) = s.stream_source.and_then(|i| self.streams.get(i))
        {
            let mut out = Vec::new();
            for b in &src.stream_blocks {
                if let Some(c) = b.channels.get(s.stream_channel_index) {
                    out.extend_from_slice(&c.data);
                }
            }
            return out;
        }
        s.data_chunk().map(|d| d.to_vec()).unwrap_or_default()
    }

    /// 16 bit little endian PCM bytes of a stream (`GetPcmData`), ADPCM is decoded.
    pub fn pcm_data(&self, idx: usize) -> Vec<u8> {
        let Some(s) = self.streams.get(idx) else {
            return Vec::new();
        };
        let data = self.raw_data(idx);
        match s.codec() {
            AwcCodec::Adpcm => decode_adpcm(&data, s.sample_count() as usize),
            _ => data,
        }
    }

    /// PCM samples (mono, i16) of a stream.
    pub fn pcm_samples(&self, idx: usize) -> Vec<i16> {
        self.pcm_data(idx)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect()
    }

    /// A mono 16 bit WAV file for a stream (`GetWavFile`), or the MIDI bytes for MIDI streams.
    pub fn wav_file(&self, idx: usize) -> Vec<u8> {
        let Some(s) = self.streams.get(idx) else {
            return Vec::new();
        };
        make_wav(&self.pcm_data(idx), s.samples_per_second(), 1)
    }

    /// Indices of the channel streams of a multichannel source stream, ordered by channel index.
    pub fn channel_streams(&self, source: usize) -> Vec<usize> {
        let mut v: Vec<usize> = self
            .streams
            .iter()
            .enumerate()
            .filter(|(i, s)| *i != source && s.stream_source == Some(source))
            .map(|(i, _)| i)
            .collect();
        v.sort_by_key(|&i| self.streams[i].stream_channel_index);
        v
    }

    /// Interleaved 16 bit PCM of a multichannel source stream: `(samples, channels, sample rate)`.
    pub fn interleaved_pcm(&self, source: usize) -> (Vec<i16>, u16, u32) {
        let chans = self.channel_streams(source);
        let pcm: Vec<Vec<i16>> = chans.iter().map(|&i| self.pcm_samples(i)).collect();
        let n = pcm.iter().map(|p| p.len()).min().unwrap_or(0);
        let mut out = Vec::with_capacity(n * pcm.len());
        for i in 0..n {
            for p in &pcm {
                out.push(p[i]);
            }
        }
        let rate = chans
            .first()
            .map(|&i| self.streams[i].samples_per_second())
            .unwrap_or(0);
        (out, pcm.len() as u16, rate)
    }

    /// Whether a stream can be played (has audio data and is not a multichannel container).
    pub fn is_playable(&self, idx: usize) -> bool {
        self.streams.get(idx).is_some_and(|s| {
            s.midi().is_none()
                && s.id != 0
                && (s.format_chunk().is_some() || s.stream_format.is_some())
                && s.samples_per_second() > 0
        })
    }
}

/// Resolve a stream hash like `AwcStream.HashAdjusted` / `Name`.
pub fn stream_name_for(id: u32) -> String {
    if id == 0 {
        return "0x0".into();
    }
    for i in 0..8u32 {
        let th = id.wrapping_add(i << 29);
        if let Some(n) = JenkIndex::global().get(th)
            && !n.is_empty()
        {
            return n;
        }
    }
    format!("0x{id:X}")
}

fn read_chunk(ty: AwcChunkType, r: &mut DataReader<'_>, size: usize) -> Result<AwcChunk> {
    Ok(match ty {
        AwcChunkType::Data => AwcChunk::Data(r.bytes(size)?.to_vec()),
        AwcChunkType::Mid => AwcChunk::Mid(r.bytes(size)?.to_vec()),
        AwcChunkType::Animation => AwcChunk::Animation(r.bytes(size)?.to_vec()),
        AwcChunkType::Format => {
            let mut f = AwcFormatChunk {
                samples: r.u32()?,
                loop_point: r.i32()?,
                samples_per_second: r.u16()?,
                headroom: r.i16()?,
                loop_begin: r.u16()?,
                loop_end: r.u16()?,
                play_end: r.u16()?,
                play_begin: r.u8()?,
                codec: r.u8()?,
                peak: None,
            };
            if size >= 24 {
                f.peak = Some(r.u32()?);
            }
            AwcChunk::Format(f)
        }
        AwcChunkType::Peak => {
            let mut v = Vec::with_capacity(size / 2);
            for _ in 0..size / 2 {
                v.push(r.u16()?);
            }
            AwcChunk::Peak(v)
        }
        AwcChunkType::Gesture => {
            let mut v = Vec::new();
            for _ in 0..size / 36 {
                let name = r.u32()?;
                let unk_uint1 = r.u32()?;
                let mut unk_floats = [0.0; 6];
                for f in &mut unk_floats {
                    *f = r.f32()?;
                }
                v.push(AwcGesture {
                    name,
                    unk_uint1,
                    unk_floats,
                    unk_uint2: r.u32()?,
                });
            }
            AwcChunk::Gesture(v)
        }
        AwcChunkType::GranularGrains => {
            let mut v = Vec::new();
            for _ in 0..size.saturating_sub(4) / 12 {
                v.push(AwcGranularGrain {
                    unk_uint1: r.u32()?,
                    unk_float1: r.f32()?,
                    unk_ushort1: r.u16()?,
                    unk_ushort2: r.u16()?,
                });
            }
            AwcChunk::GranularGrains(v, r.f32()?)
        }
        AwcChunkType::GranularLoops => {
            let n = r.u32()? as usize;
            let mut v = Vec::new();
            for _ in 0..n.min(size) {
                let unk_uint1 = r.u32()?;
                let gc = r.u32()? as usize;
                let identifier = r.u32()?;
                if gc > r.remaining() / 4 {
                    return Err(Error::invalid("AWC granular loop grain count"));
                }
                let mut grains = Vec::with_capacity(gc);
                for _ in 0..gc {
                    grains.push(r.u32()?);
                }
                v.push(AwcGranularLoop {
                    unk_uint1,
                    identifier,
                    grains,
                });
            }
            AwcChunk::GranularLoops(v)
        }
        AwcChunkType::Markers => {
            let mut v = Vec::new();
            for _ in 0..size / 16 {
                v.push(AwcMarker {
                    name: r.u32()?,
                    value: r.u32()?,
                    sample_offset: r.u32()?,
                    unused: r.u32()?,
                });
            }
            AwcChunk::Markers(v)
        }
        AwcChunkType::StreamFormat => {
            let block_count = r.u32()?;
            let block_size = r.u32()?;
            let channel_count = r.u32()?;
            if channel_count as usize > size / 16 + 1 {
                return Err(Error::invalid("AWC stream format channel count"));
            }
            let mut channels = Vec::new();
            for _ in 0..channel_count {
                let id = r.u32()?;
                let samples = r.u32()?;
                let headroom = r.i16()?;
                let samples_per_second = r.u16()?;
                let codec = r.u8()?;
                let unused1 = r.u8()?;
                let unused2 = r.u16()?;
                channels.push(AwcStreamFormat {
                    id,
                    samples,
                    headroom,
                    samples_per_second,
                    codec,
                    unused1,
                    unused2,
                });
            }
            AwcChunk::StreamFormat(AwcStreamFormatChunk {
                block_count,
                block_size,
                channel_count,
                channels,
            })
        }
        AwcChunkType::SeekTable => {
            let mut v = Vec::new();
            for _ in 0..size / 4 {
                v.push(r.u32()?);
            }
            AwcChunk::SeekTable(v)
        }
        AwcChunkType::Unknown(t) => AwcChunk::Unknown(t, r.bytes(size)?.to_vec()),
    })
}

const IMA_INDEX: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
const IMA_STEP: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// Decode Rockstar IMA ADPCM (2048 byte blocks: 4 byte header + 2044 data bytes) to 16 bit PCM.
pub fn decode_adpcm(data: &[u8], mut sample_count: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len() * 4);
    let (mut predictor, mut step_index) = (0i32, 0i32);
    let (mut rd, mut in_block) = (0usize, 0usize);
    let nibble = |n: u8, out: &mut Vec<u8>, p: &mut i32, si: &mut i32| {
        let step = IMA_STEP[*si as usize];
        let mut diff = (((((n & 7) as i32) << 1) + 1) * step) >> 3;
        if n & 8 != 0 {
            diff = -diff;
        }
        *p += diff;
        *si = (*si + IMA_INDEX[n as usize]).clamp(0, 88);
        out.extend_from_slice(&(((*p).clamp(-32768, 32767)) as i16).to_le_bytes());
    };
    while rd < data.len() && sample_count > 0 {
        if in_block == 0 {
            if rd + 4 > data.len() {
                break;
            }
            step_index = (data[rd] as i32).clamp(0, 88);
            predictor = i16::from_le_bytes([data[rd + 2], data[rd + 3]]) as i32;
            in_block = 2044;
            rd += 4;
        } else {
            let b = data[rd];
            nibble(b & 0x0F, &mut out, &mut predictor, &mut step_index);
            nibble(b >> 4, &mut out, &mut predictor, &mut step_index);
            in_block -= 1;
            sample_count = sample_count.saturating_sub(2);
            rd += 1;
        }
    }
    out
}

/// Build a PCM WAV file (16 bit) from little endian sample bytes.
pub fn make_wav(pcm: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let mut w = Vec::with_capacity(44 + pcm.len());
    let byte_rate = sample_rate * channels as u32 * 2;
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&((36 + pcm.len()) as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&channels.to_le_bytes());
    w.extend_from_slice(&sample_rate.to_le_bytes());
    w.extend_from_slice(&byte_rate.to_le_bytes());
    w.extend_from_slice(&(channels * 2).to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    w.extend_from_slice(pcm);
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u32; 4] = [1, 2, 3, 0xDEADBEEF];

    #[test]
    fn rsxxtea_roundtrip() {
        let orig: Vec<u8> = (0..64u8).collect();
        let mut d = orig.clone();
        encrypt_rsxxtea(&mut d, &KEY);
        assert_ne!(d, orig);
        decrypt_rsxxtea(&mut d, &KEY);
        assert_eq!(d, orig);
    }

    fn build_awc(pcm: &[i16], encrypt: bool) -> Vec<u8> {
        // one stream, chunks: format (20) + data
        let mut data: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        if encrypt {
            encrypt_rsxxtea(&mut data, &KEY);
        }
        let flags: u16 = if encrypt { 0xFF02 } else { 0xFF00 };
        let mut f = Vec::new();
        f.extend_from_slice(&AWC_MAGIC_LE.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&flags.to_le_bytes());
        f.extend_from_slice(&1u32.to_le_bytes());
        let data_off = 16 + 4 + 16;
        f.extend_from_slice(&(data_off as u32).to_le_bytes());
        f.extend_from_slice(&((0x1234_5678u32 & 0x1FFF_FFFF) | (2 << 29)).to_le_bytes());
        let fmt_off = data_off as u64;
        let dat_off = fmt_off + 20;
        let c1 = fmt_off | (20u64 << 28) | (0xFAu64 << 56);
        let c2 = dat_off | ((data.len() as u64) << 28) | (0x55u64 << 56);
        f.extend_from_slice(&c1.to_le_bytes());
        f.extend_from_slice(&c2.to_le_bytes());
        f.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        f.extend_from_slice(&0i32.to_le_bytes());
        f.extend_from_slice(&22050u16.to_le_bytes());
        f.extend_from_slice(&0i16.to_le_bytes());
        f.extend_from_slice(&[0; 6]);
        f.push(0);
        f.push(0); // codec PCM
        f.extend_from_slice(&data);
        f
    }

    #[test]
    fn parse_pcm_stream() {
        let pcm = [1i16, -2, 300, 4000, -5000, 6, 7, 8];
        for enc in [false, true] {
            let bytes = build_awc(&pcm, enc);
            let awc = AwcFile::from_bytes_with_key(&bytes, "x.awc", Some(&KEY)).unwrap();
            assert_eq!(awc.streams.len(), 1);
            assert_eq!(awc.streams[0].id, 0x1234_5678);
            assert_eq!(awc.streams[0].samples_per_second(), 22050);
            assert_eq!(awc.pcm_samples(0), pcm);
            assert!(awc.is_playable(0));
            let wav = awc.wav_file(0);
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(wav.len(), 44 + pcm.len() * 2);
        }
    }

    #[test]
    fn whole_file_encrypted() {
        let mut bytes = build_awc(&[1, 2, 3, 4], false);
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        encrypt_rsxxtea(&mut bytes, &KEY);
        let awc = AwcFile::from_bytes_with_key(&bytes, "x.awc", Some(&KEY)).unwrap();
        assert!(awc.whole_file_encrypted);
        assert_eq!(awc.pcm_samples(0), [1, 2, 3, 4]);
    }

    #[test]
    fn adpcm_block() {
        // header: step index 0, predictor 100, then nibbles 0 -> small positive steps
        let mut d = vec![0u8, 0, 100, 0];
        d.extend_from_slice(&[0x00; 4]);
        let pcm = decode_adpcm(&d, 8);
        assert_eq!(pcm.len(), 16);
        let s0 = i16::from_le_bytes([pcm[0], pcm[1]]);
        assert!(s0 >= 100);
    }

    #[test]
    fn rejects_garbage() {
        assert!(AwcFile::from_bytes_with_key(&[1, 2, 3], "a", None).is_err());
        assert!(AwcFile::from_bytes_with_key(b"ADATxxxxxxxxxxxxxxxx", "a", None).is_err());
    }
}
