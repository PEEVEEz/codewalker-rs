//! Audio data files (`*.dat*.rel`, port of the structure of `RelFile.cs`).
//!
//! The generic container (header, data block, name table, index, hash and pack tables) is fully
//! ported. Items are typed for the sound types of `dat54` (all with known layouts), the
//! `audioconfig` values of `dat4` and `dat22` categories; everything else (`dat10`, `dat15`,
//! `dat16`, `dat149/150/151`, speech) is kept as raw bytes with the type name and the hashes
//! that refer to other items of the same file detected heuristically.

use std::collections::HashMap;

use cw_core::{DataReader, Error, JenkIndex, Result, joaat, joaat_lower};

use crate::rel_types::*;

/// File type of a REL file (`RelDatFileType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelDatFileType {
    /// 4: speech / audioconfig.
    Dat4,
    /// 10: modular synth.
    Dat10ModularSynth,
    /// 15: dynamic mixer.
    Dat15DynamicMixer,
    /// 16: curves.
    Dat16Curves,
    /// 22: categories.
    Dat22Categories,
    /// 54: sounds.
    Dat54DataEntries,
    /// 149.
    Dat149,
    /// 150.
    Dat150,
    /// 151: game audio objects.
    Dat151,
    /// Anything else.
    Unknown(u32),
}

impl RelDatFileType {
    fn from_u32(v: u32) -> Self {
        match v {
            4 => Self::Dat4,
            10 => Self::Dat10ModularSynth,
            15 => Self::Dat15DynamicMixer,
            16 => Self::Dat16Curves,
            22 => Self::Dat22Categories,
            54 => Self::Dat54DataEntries,
            149 => Self::Dat149,
            150 => Self::Dat150,
            151 => Self::Dat151,
            o => Self::Unknown(o),
        }
    }
    /// The numeric value.
    pub fn value(self) -> u32 {
        match self {
            Self::Dat4 => 4,
            Self::Dat10ModularSynth => 10,
            Self::Dat15DynamicMixer => 15,
            Self::Dat16Curves => 16,
            Self::Dat22Categories => 22,
            Self::Dat54DataEntries => 54,
            Self::Dat149 => 149,
            Self::Dat150 => 150,
            Self::Dat151 => 151,
            Self::Unknown(v) => v,
        }
    }
    /// Name as in CodeWalker.
    pub fn name(self) -> String {
        match self {
            Self::Dat4 => "Dat4".into(),
            Self::Dat10ModularSynth => "Dat10ModularSynth".into(),
            Self::Dat15DynamicMixer => "Dat15DynamicMixer".into(),
            Self::Dat16Curves => "Dat16Curves".into(),
            Self::Dat22Categories => "Dat22Categories".into(),
            Self::Dat54DataEntries => "Dat54DataEntries".into(),
            Self::Dat149 => "Dat149".into(),
            Self::Dat150 => "Dat150".into(),
            Self::Dat151 => "Dat151".into(),
            Self::Unknown(v) => format!("Unknown{v}"),
        }
    }
}

/// An entry of the hashed index (`RelIndexHash`).
#[derive(Clone, Debug, Default)]
pub struct RelIndexHash {
    /// Name hash.
    pub name: u32,
    /// Offset in the data block.
    pub offset: u32,
    /// Length in bytes.
    pub length: u32,
}

/// An entry of the string index (`RelIndexString`, audioconfig only).
#[derive(Clone, Debug, Default)]
pub struct RelIndexString {
    /// Name.
    pub name: String,
    /// Offset in the data block.
    pub offset: u32,
    /// Length in bytes.
    pub length: u32,
}

/// A displayed value of a typed item.
#[derive(Clone, Debug)]
pub enum RelValue {
    /// Integer.
    Int(i64),
    /// Float.
    Float(f32),
    /// A hash (name resolved on display).
    Hash(u32),
    /// Text.
    Text(String),
    /// Raw bytes.
    Bytes(Vec<u8>),
}

impl RelValue {
    /// Text shown in the details list.
    pub fn display(&self) -> String {
        match self {
            Self::Int(v) => v.to_string(),
            Self::Float(v) => format!("{v}"),
            Self::Hash(h) => hash_display(*h),
            Self::Text(s) => s.clone(),
            Self::Bytes(b) => b
                .iter()
                .map(|x| format!("{x:02X}"))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
}

/// `name` for a hash if known, else `0xHEX`; `0` stays `0`.
pub fn hash_display(h: u32) -> String {
    if h == 0 {
        return "0".into();
    }
    JenkIndex::global()
        .get(h)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("0x{h:08X}"))
}

/// A named field of a typed item.
#[derive(Clone, Debug)]
pub struct RelField {
    /// Field name (as in CodeWalker's classes).
    pub name: String,
    /// Value.
    pub value: RelValue,
}

/// Sound header of a `dat54` sound (`RelSoundHeader`).
#[derive(Clone, Debug, Default)]
pub struct RelSoundHeader {
    /// Header flags.
    pub flags: u32,
    /// Fields present according to the flags.
    pub fields: Vec<RelField>,
    /// Header length in bytes.
    pub header_length: u32,
}

impl RelSoundHeader {
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let start = r.position();
        let flags = r.u32()?;
        let mut h = Self {
            flags,
            ..Default::default()
        };
        let bit = |b: u32| flags & (1 << b) != 0;
        macro_rules! f {
            ($name:expr, i16) => {
                h.fields.push(RelField {
                    name: $name.into(),
                    value: RelValue::Int(r.i16()? as i64),
                })
            };
            ($name:expr, u16) => {
                h.fields.push(RelField {
                    name: $name.into(),
                    value: RelValue::Int(r.u16()? as i64),
                })
            };
            ($name:expr, i32) => {
                h.fields.push(RelField {
                    name: $name.into(),
                    value: RelValue::Int(r.i32()? as i64),
                })
            };
            ($name:expr, u32) => {
                h.fields.push(RelField {
                    name: $name.into(),
                    value: RelValue::Int(r.u32()? as i64),
                })
            };
            ($name:expr, u8) => {
                h.fields.push(RelField {
                    name: $name.into(),
                    value: RelValue::Int(r.u8()? as i64),
                })
            };
            ($name:expr, hash) => {
                h.fields.push(RelField {
                    name: $name.into(),
                    value: RelValue::Hash(r.u32()?),
                })
            };
        }
        if flags & 0xFF != 0xAA {
            if bit(0) {
                f!("Flags2", u32)
            }
            if bit(1) {
                f!("MaxHeaderSize", u16)
            }
            if bit(2) {
                f!("Volume", i16)
            }
            if bit(3) {
                f!("VolumeVariance", u16)
            }
            if bit(4) {
                f!("Pitch", i16)
            }
            if bit(5) {
                f!("PitchVariance", u16)
            }
            if bit(6) {
                f!("Pan", u16)
            }
            if bit(7) {
                f!("PanVariance", u16)
            }
        }
        if flags & 0xFF00 != 0xAA00 {
            if bit(8) {
                f!("PreDelay", i16)
            }
            if bit(9) {
                f!("PreDelayVariance", u16)
            }
            if bit(10) {
                f!("StartOffset", i32)
            }
            if bit(11) {
                f!("StartOffsetVariance", i32)
            }
            if bit(12) {
                f!("AttackTime", u16)
            }
            if bit(13) {
                f!("ReleaseTime", u16)
            }
            if bit(14) {
                f!("DopplerFactor", u16)
            }
            if bit(15) {
                f!("Category", hash)
            }
        }
        if flags & 0xFF0000 != 0xAA0000 {
            if bit(16) {
                f!("LPFCutoff", u16)
            }
            if bit(17) {
                f!("LPFCutoffVariance", u16)
            }
            if bit(18) {
                f!("HPFCutoff", u16)
            }
            if bit(19) {
                f!("HPFCutoffVariance", u16)
            }
            if bit(20) {
                f!("VolumeCurve", hash)
            }
            if bit(21) {
                f!("VolumeCurveScale", i16)
            }
            if bit(22) {
                f!("VolumeCurvePlateau", u8)
            }
            if bit(23) {
                f!("SpeakerMask", u8)
            }
        }
        if flags & 0xFF00_0000 != 0xAA00_0000 {
            if bit(24) {
                f!("EffectRoute", u8)
            }
            if bit(25) {
                f!("PreDelayVariable", hash)
            }
            if bit(26) {
                f!("StartOffsetVariable", hash)
            }
            if bit(27) {
                f!("SmallReverbSend", u16)
            }
            if bit(28) {
                f!("MediumReverbSend", u16)
            }
            if bit(29) {
                f!("LargeReverbSend", u16)
            }
            if bit(30) {
                f!("Unk25", u16)
            }
            if bit(31) {
                f!("Unk26", u16)
            }
        }
        h.header_length = (r.position() - start) as u32;
        Ok(h)
    }
}

/// A parsed `dat54` sound.
#[derive(Clone, Debug, Default)]
pub struct Dat54Sound {
    /// Sound header.
    pub header: RelSoundHeader,
    /// Type specific fields.
    pub fields: Vec<RelField>,
    /// Hashes of child sounds.
    pub child_sounds: Vec<u32>,
    /// Hashes of audio containers (AWC paths) used by this sound.
    pub audio_containers: Vec<u32>,
    /// Hash of the wave name inside the container (simple / automation sounds).
    pub file_name: Option<u32>,
    /// Bytes after the typed fields that were not understood.
    pub unparsed: Vec<u8>,
}

struct Body<'a, 'b> {
    r: &'b mut DataReader<'a>,
    s: &'b mut Dat54Sound,
}

impl Body<'_, '_> {
    fn push(&mut self, name: &str, value: RelValue) {
        self.s.fields.push(RelField {
            name: name.into(),
            value,
        });
    }
    fn i16(&mut self, n: &str) -> Result<()> {
        let v = self.r.i16()?;
        self.push(n, RelValue::Int(v as i64));
        Ok(())
    }
    fn u16(&mut self, n: &str) -> Result<()> {
        let v = self.r.u16()?;
        self.push(n, RelValue::Int(v as i64));
        Ok(())
    }
    fn i32(&mut self, n: &str) -> Result<()> {
        let v = self.r.i32()?;
        self.push(n, RelValue::Int(v as i64));
        Ok(())
    }
    fn u8(&mut self, n: &str) -> Result<u8> {
        let v = self.r.u8()?;
        self.push(n, RelValue::Int(v as i64));
        Ok(v)
    }
    fn f32(&mut self, n: &str) -> Result<()> {
        let v = self.r.f32()?;
        self.push(n, RelValue::Float(v));
        Ok(())
    }
    fn hash(&mut self, n: &str) -> Result<u32> {
        let v = self.r.u32()?;
        self.push(n, RelValue::Hash(v));
        Ok(v)
    }
    fn child(&mut self, n: &str) -> Result<()> {
        let v = self.hash(n)?;
        self.s.child_sounds.push(v);
        Ok(())
    }
    /// `ReadChildSoundsHashes`: count byte + hashes.
    fn child_list(&mut self) -> Result<()> {
        let n = self.r.u8()?;
        for i in 0..n {
            self.child(&format!("ChildSound{i}"))?;
        }
        Ok(())
    }
    fn string(&mut self, n: &str) -> Result<()> {
        let mut len = 0usize;
        let mut shift = 0;
        loop {
            let b = self.r.u8()?;
            len |= ((b & 0x7F) as usize) << shift;
            shift += 7;
            if b & 0x80 == 0 || shift > 28 {
                break;
            }
        }
        let bytes = self.r.bytes(len)?;
        self.push(
            n,
            RelValue::Text(String::from_utf8_lossy(bytes).into_owned()),
        );
        Ok(())
    }
}

fn read_dat54(ty: u8, r: &mut DataReader<'_>) -> Result<Dat54Sound> {
    let mut s = Dat54Sound {
        header: RelSoundHeader::read(r)?,
        ..Default::default()
    };
    let mut b = Body { r, s: &mut s };
    // A truncated body keeps what was read so far.
    let res: Result<()> = (|| {
        match ty {
            1 => {
                b.i16("LoopCount")?;
                b.i16("LoopCountVariance")?;
                b.i16("LoopPoint")?;
                b.child("ChildSound")?;
                b.hash("LoopCountVariable")?;
            }
            2 => {
                for n in ["Attack", "AttackVariance", "Decay", "DecayVariance"] {
                    b.u16(n)?;
                }
                b.u8("Sustain")?;
                b.u8("SustainVariance")?;
                b.i32("Hold")?;
                b.u16("HoldVariance")?;
                b.i32("Release")?;
                b.i32("ReleaseVariance")?;
                for n in ["AttackCurve", "DecayCurve", "ReleaseCurve"] {
                    b.hash(n)?;
                }
                for n in [
                    "AttackVariable",
                    "DecayVariable",
                    "SustainVariable",
                    "HoldVariable",
                    "ReleaseVariable",
                ] {
                    b.hash(n)?;
                }
                b.child("ChildSound")?;
                b.i32("Mode")?;
                b.hash("OutputVariable")?;
                b.f32("OutputRangeMin")?;
                b.f32("OutputRangeMax")?;
            }
            3 => {
                for n in [
                    "MinSwapTime",
                    "MaxSwapTime",
                    "MinCrossfadeTime",
                    "MaxCrossfadeTime",
                ] {
                    b.u16(n)?;
                }
                b.hash("CrossfadeCurve")?;
                for n in [
                    "MinSwapTimeVariable",
                    "MaxSwapTimeVariable",
                    "MinCrossfadeTimeVariable",
                    "MaxCrossfadeTimeVariable",
                ] {
                    b.hash(n)?;
                }
                b.child_list()?;
            }
            4 => {
                b.i32("LastVariation")?;
                b.hash("DynamicFieldName")?;
                b.hash("VoiceName")?;
                b.string("ContextName")?;
            }
            5 => {
                b.child("ChildSound")?;
                b.child("StopSound")?;
                b.child("FinishedSound")?;
            }
            6 => {
                b.child("ChildSound")?;
                b.i32("LastPlayTime")?;
                b.child("FallBackSound")?;
                b.i16("MinRepeatTime")?;
                let n = b.r.u8()?;
                b.push("VariableCount", RelValue::Int(n as i64));
                for i in 0..n {
                    b.hash(&format!("VariableName{i}"))?;
                    b.u8(&format!("VariableValue{i}"))?;
                }
            }
            7 | 13 => b.child_list()?,
            8 => {
                b.i32("Duration")?;
                b.child_list()?;
            }
            9 => {
                b.i16("LoopCount")?;
                b.u16("LoopCountVariance")?;
                b.u16("DelayTime")?;
                b.u16("DelayTimeVariance")?;
                b.hash("LoopCountVariable")?;
                b.hash("DelayTimeVariable")?;
                b.child("StartSound")?;
                b.child("RetriggerSound")?;
                b.child("StopSound")?;
            }
            10 => {
                b.child("NearSound")?;
                b.child("FarSound")?;
                b.u8("Mode")?;
                b.f32("MinDistance")?;
                b.f32("MaxDistance")?;
                b.i32("Hysteresis")?;
                b.hash("CrossfadeCurve")?;
                for n in [
                    "DistanceVariable",
                    "MinDistanceVariable",
                    "MaxDistanceVariable",
                    "HysteresisVariable",
                    "CrossfadeVariable",
                ] {
                    b.hash(n)?;
                }
            }
            11 => {
                b.child("LeftSound")?;
                b.child("RightSound")?;
                b.f32("MinDistance")?;
                b.f32("MaxDistance")?;
                for n in [
                    "MinDistanceVariable",
                    "MaxDistanceVariable",
                    "CrossfadeOverrideVariable",
                    "FrontendLeftPanVariable",
                    "FrontendRightPanVariable",
                ] {
                    b.hash(n)?;
                }
                b.f32("PositionRelativePanDamping")?;
                b.hash("PositionRelativePanDampingVariable")?;
                b.u8("Mode")?;
            }
            12 => {
                let c = b.hash("ContainerName")?;
                b.s.audio_containers.push(c);
                b.s.file_name = Some(b.hash("FileName")?);
                b.u8("WaveSlotIndex")?;
            }
            14 => {
                b.u8("HistoryIndex")?;
                let n = b.r.u8()?;
                let hist = b.r.bytes(n as usize)?.to_vec();
                b.push("HistorySpace", RelValue::Bytes(hist));
                let v = b.r.u8()?;
                for i in 0..v {
                    b.child(&format!("Variation{i}"))?;
                    b.f32(&format!("VariationValue{i}"))?;
                }
            }
            15 => {
                b.u8("ChannelID")?;
            }
            16 => {
                let n = b.r.u8()?;
                for i in 0..n {
                    b.hash(&format!("Entity{i}"))?;
                }
            }
            17 => {
                b.u16("DelayTime")?;
                b.hash("DelayTimeVariable")?;
                b.hash("SequenceDirection")?;
                b.child_list()?;
            }
            20 => {
                b.child("ChildSound")?;
                for n in [
                    "InnerAngle",
                    "OuterAngle",
                    "RearAttenuation",
                    "YawAngle",
                    "PitchAngle",
                ] {
                    b.f32(n)?;
                }
            }
            21 => {
                b.child("ChildSound")?;
                for n in ["Mass", "YawAngle", "PitchAngle"] {
                    b.f32(n)?;
                }
            }
            22 => {
                b.hash("Variable")?;
                b.child_list()?;
            }
            23 => {
                b.child("ChildSound")?;
                b.hash("InputVariable")?;
                b.hash("OutputVariable")?;
                b.hash("Curve")?;
            }
            24 => {
                b.hash("Variable")?;
                b.string("Value")?;
            }
            26 => {
                b.child("TrueSound")?;
                b.child("FalseSound")?;
                b.hash("ConditionVariable")?;
                b.u8("ConditionType")?;
                b.f32("ConditionValue")?;
                b.hash("RHS")?;
            }
            31 => {
                b.child_list()?;
                b.hash("EnvironmentSound1")?;
                b.hash("EnvironmentSound2")?;
                if b.s.child_sounds.is_empty() {
                    b.hash("EnvironmentSound3")?;
                    b.hash("EnvironmentSound4")?;
                }
            }
            34 => {
                let n = b.r.u32()?;
                b.push("SoundSetsCount", RelValue::Int(n as i64));
                for i in 0..n.min(1 << 16) {
                    b.hash(&format!("SoundSet{i}"))?;
                }
            }
            35 => {
                b.u16("UnkShort")?;
                let n = b.r.u32()?;
                b.push("SoundHashesCount", RelValue::Int(n as i64));
                for i in 0..n.min(1 << 16) {
                    b.child(&format!("SoundHash{i}"))?;
                }
            }
            _ => {}
        }
        Ok(())
    })();
    let consumed_ok = res.is_ok();
    #[allow(clippy::drop_non_drop)] // ends the borrow of the buffer explicitly
    drop(b);
    if !consumed_ok || r.remaining() > 0 {
        s.unparsed = r.bytes(r.remaining())?.to_vec();
    }
    Ok(s)
}

/// Typed content of an item.
#[derive(Clone, Debug)]
pub enum RelItem {
    /// Unparsed, only the raw bytes.
    Raw,
    /// A `dat54` sound.
    Sound(Box<Dat54Sound>),
    /// Named fields (dat4 audioconfig values, dat22 categories).
    Fields(Vec<RelField>),
}

/// One item of a REL file (`RelData`).
#[derive(Clone, Debug)]
pub struct RelData {
    /// Name when the file has a string index (audioconfig).
    pub name: Option<String>,
    /// Name hash.
    pub name_hash: u32,
    /// Offset in the data block.
    pub data_offset: u32,
    /// Length in bytes.
    pub data_length: u32,
    /// Raw bytes (including the type byte).
    pub data: Vec<u8>,
    /// Type id (first byte).
    pub type_id: u8,
    /// Typed content.
    pub item: RelItem,
    /// Hashes found in the raw data that are names of other items in the same file (untyped items).
    pub references: Vec<u32>,
}

impl RelData {
    /// Display name: string name or hash name.
    pub fn name_string(&self) -> String {
        match &self.name {
            Some(n) if !n.is_empty() => n.clone(),
            _ => hash_display(self.name_hash),
        }
    }
}

/// A REL file.
#[derive(Clone, Debug)]
pub struct RelFile {
    /// File name.
    pub name: String,
    /// Type.
    pub rel_type: RelDatFileType,
    /// Length of the data block.
    pub data_length: u32,
    /// First dword of the data block.
    pub data_unk_val: u32,
    /// Name table length field.
    pub name_table_length: u32,
    /// Name table offsets.
    pub name_table_offsets: Vec<u32>,
    /// Name table strings.
    pub name_table: Vec<String>,
    /// String flags (audioconfig).
    pub index_string_flags: u32,
    /// Index hashes.
    pub index_hashes: Vec<RelIndexHash>,
    /// Index strings.
    pub index_strings: Vec<RelIndexString>,
    /// Hash table offsets (file relative).
    pub hash_table_offsets: Vec<u32>,
    /// Hash table values.
    pub hash_table: Vec<u32>,
    /// Pack table offsets (file relative).
    pub pack_table_offsets: Vec<u32>,
    /// Pack table values.
    pub pack_table: Vec<u32>,
    /// `audioconfig.dat4.rel`.
    pub is_audio_config: bool,
    /// Items in index order.
    pub datas: Vec<RelData>,
    /// Item index by name hash.
    pub data_dict: HashMap<u32, usize>,
}

impl RelFile {
    /// Parse a REL file.
    pub fn from_bytes(data: &[u8], name: &str) -> Result<Self> {
        let mut r = DataReader::new(data);
        let rel_type = RelDatFileType::from_u32(r.u32()?);
        let data_length = r.u32()?;
        let block = r.bytes(data_length as usize)?;
        let name_table_length = r.u32()?;
        let name_table_count = r.u32()? as usize;
        if name_table_count > r.remaining() / 4 {
            return Err(Error::invalid("REL name table count exceeds file size"));
        }
        let mut name_table_offsets = Vec::new();
        let mut name_table = Vec::new();
        if name_table_count > 0 {
            for _ in 0..name_table_count {
                name_table_offsets.push(r.u32()?);
            }
            for _ in 0..name_table_count {
                let s = r.cstring()?;
                JenkIndex::global().ensure(&s.to_lowercase());
                name_table.push(s);
            }
        }
        let index_count = r.u32()? as usize;
        let mut f = RelFile {
            name: name.to_string(),
            rel_type,
            data_length,
            data_unk_val: 0,
            name_table_length,
            name_table_offsets,
            name_table,
            index_string_flags: 2524,
            index_hashes: Vec::new(),
            index_strings: Vec::new(),
            hash_table_offsets: Vec::new(),
            hash_table: Vec::new(),
            pack_table_offsets: Vec::new(),
            pack_table: Vec::new(),
            is_audio_config: false,
            datas: Vec::new(),
            data_dict: HashMap::new(),
        };
        if index_count > 0 {
            if index_count > r.remaining() / 4 {
                return Err(Error::invalid("REL index count exceeds file size"));
            }
            if rel_type == RelDatFileType::Dat4 && name_table_length == 4 {
                f.is_audio_config = true;
                f.index_string_flags = r.u32()?;
                for _ in 0..index_count {
                    let sl = r.u8()? as usize;
                    let raw = r.bytes(sl)?;
                    let n: String = raw
                        .iter()
                        .filter(|&&c| c != 0)
                        .map(|&c| c as char)
                        .collect();
                    JenkIndex::global().ensure(&n.to_lowercase());
                    f.index_strings.push(RelIndexString {
                        name: n,
                        offset: r.u32()?,
                        length: r.u32()?,
                    });
                }
            } else {
                for _ in 0..index_count {
                    f.index_hashes.push(RelIndexHash {
                        name: r.u32()?,
                        offset: r.u32()?,
                        length: r.u32()?,
                    });
                }
            }
        }
        let at = |off: u32| -> u32 {
            data.get(off as usize..off as usize + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .unwrap_or(0)
        };
        let htc = r.u32()? as usize;
        if htc > r.remaining() / 4 {
            return Err(Error::invalid("REL hash table count exceeds file size"));
        }
        for _ in 0..htc {
            let o = r.u32()?;
            f.hash_table_offsets.push(o);
            f.hash_table.push(at(o));
        }
        let ptc = r.u32()? as usize;
        if ptc > r.remaining() / 4 {
            return Err(Error::invalid("REL pack table count exceeds file size"));
        }
        for _ in 0..ptc {
            let o = r.u32()?;
            f.pack_table_offsets.push(o);
            f.pack_table.push(at(o));
        }
        f.parse_data_block(block)?;
        Ok(f)
    }

    fn parse_data_block(&mut self, block: &[u8]) -> Result<()> {
        let mut r = DataReader::new(block);
        self.data_unk_val = r.u32().unwrap_or(0);
        let entries: Vec<(Option<String>, u32, u32, u32)> = if !self.index_hashes.is_empty() {
            self.index_hashes
                .iter()
                .map(|h| (None, h.name, h.offset, h.length))
                .collect()
        } else {
            self.index_strings
                .iter()
                .map(|s| {
                    (
                        Some(s.name.clone()),
                        joaat_lower(&s.name),
                        s.offset,
                        s.length,
                    )
                })
                .collect()
        };
        for (name, hash, offset, length) in entries {
            let (o, l) = (offset as usize, length as usize);
            let bytes = block
                .get(o..o.saturating_add(l))
                .ok_or_else(|| Error::invalid("REL item outside the data block"))?
                .to_vec();
            let mut d = RelData {
                name_hash: if let Some(n) = &name {
                    JenkIndex::global().ensure(n);
                    joaat(n)
                } else {
                    hash
                },
                name,
                data_offset: offset,
                data_length: length,
                type_id: bytes.first().copied().unwrap_or(0),
                data: bytes,
                item: RelItem::Raw,
                references: Vec::new(),
            };
            d.item = self.read_item(&d);
            self.datas.push(d);
        }
        for (i, d) in self.datas.iter().enumerate() {
            self.data_dict.insert(d.name_hash, i);
        }
        // references between untyped items
        let dict = &self.data_dict;
        for d in &mut self.datas {
            if matches!(d.item, RelItem::Raw) {
                let mut refs = Vec::new();
                for c in d.data.windows(4) {
                    let h = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    if h != 0 && dict.contains_key(&h) && !refs.contains(&h) {
                        refs.push(h);
                    }
                    if refs.len() >= 64 {
                        break;
                    }
                }
                d.references = refs;
            }
        }
        Ok(())
    }

    fn read_item(&self, d: &RelData) -> RelItem {
        let mut r = DataReader::new(&d.data);
        let _ = r.u8();
        match self.rel_type {
            RelDatFileType::Dat54DataEntries => match read_dat54(d.type_id, &mut r) {
                Ok(s) => RelItem::Sound(Box::new(s)),
                Err(_) => RelItem::Raw,
            },
            RelDatFileType::Dat4 if self.is_audio_config => {
                read_dat4_config(d.type_id, &mut r).unwrap_or(RelItem::Raw)
            }
            RelDatFileType::Dat22Categories if d.type_id == 0 => {
                read_dat22(&mut r).unwrap_or(RelItem::Raw)
            }
            _ => RelItem::Raw,
        }
    }

    /// Item by name hash.
    pub fn get(&self, hash: u32) -> Option<&RelData> {
        self.data_dict.get(&hash).and_then(|&i| self.datas.get(i))
    }

    /// Type name of an item as CodeWalker's enums show it.
    pub fn type_name(&self, d: &RelData) -> String {
        let n = match self.rel_type {
            RelDatFileType::Dat54DataEntries => dat54_type_name(d.type_id),
            RelDatFileType::Dat151 | RelDatFileType::Dat149 | RelDatFileType::Dat150 => {
                dat151_type_name(d.type_id)
            }
            RelDatFileType::Dat4 if self.is_audio_config => dat4_config_type_name(d.type_id),
            RelDatFileType::Dat10ModularSynth => dat10_type_name(d.type_id),
            RelDatFileType::Dat15DynamicMixer => dat15_type_name(d.type_id),
            RelDatFileType::Dat16Curves => dat16_type_name(d.type_id),
            RelDatFileType::Dat22Categories => dat22_type_name(d.type_id),
            _ => None,
        };
        n.map(String::from)
            .unwrap_or_else(|| format!("Type{}", d.type_id))
    }

    /// Hashes of the AWC containers (paths such as `RESIDENT/animals`) used by `dat54` sounds.
    pub fn audio_containers(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self
            .datas
            .iter()
            .filter_map(|d| match &d.item {
                RelItem::Sound(s) => Some(s.audio_containers.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Export all items as XML in the spirit of CodeWalker's `RelXml` (type, name, header, fields,
    /// raw data for untyped items).
    pub fn to_xml(&self) -> String {
        let mut s = String::new();
        s.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let root = self.rel_type.name();
        s.push_str(&format!("<{root}>\n"));
        s.push_str(&format!("  <Version value=\"{}\" />\n", self.data_unk_val));
        if self.is_audio_config {
            s.push_str(&format!(
                "  <IndexStringFlags value=\"{}\" />\n",
                self.index_string_flags
            ));
        }
        s.push_str("  <Items>\n");
        for d in &self.datas {
            s.push_str(&format!(
                "    <Item type=\"{}\">\n      <Name>{}</Name>\n",
                esc(&self.type_name(d)),
                esc(&d.name_string())
            ));
            match &d.item {
                RelItem::Sound(snd) => {
                    s.push_str("      <Header>\n");
                    s.push_str(&format!(
                        "        <Flags value=\"0x{:08X}\" />\n",
                        snd.header.flags
                    ));
                    for f in &snd.header.fields {
                        field_xml(&mut s, 8, f);
                    }
                    s.push_str("      </Header>\n");
                    for f in &snd.fields {
                        field_xml(&mut s, 6, f);
                    }
                    if !snd.unparsed.is_empty() {
                        raw_xml(&mut s, 6, &snd.unparsed);
                    }
                }
                RelItem::Fields(fs) => {
                    for f in fs {
                        field_xml(&mut s, 6, f);
                    }
                }
                RelItem::Raw => raw_xml(&mut s, 6, &d.data[d.data.len().min(1)..]),
            }
            s.push_str("    </Item>\n");
        }
        s.push_str("  </Items>\n");
        s.push_str(&format!("</{root}>\n"));
        s
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn field_xml(out: &mut String, indent: usize, f: &RelField) {
    let pad = " ".repeat(indent);
    match &f.value {
        RelValue::Int(v) => out.push_str(&format!("{pad}<{} value=\"{v}\" />\n", f.name)),
        RelValue::Float(v) => out.push_str(&format!("{pad}<{} value=\"{v}\" />\n", f.name)),
        RelValue::Hash(h) => out.push_str(&format!(
            "{pad}<{0}>{1}</{0}>\n",
            f.name,
            esc(&hash_display(*h))
        )),
        RelValue::Text(t) => out.push_str(&format!("{pad}<{0}>{1}</{0}>\n", f.name, esc(t))),
        RelValue::Bytes(b) => out.push_str(&format!(
            "{pad}<{0}>{1}</{0}>\n",
            f.name,
            RelValue::Bytes(b.clone()).display()
        )),
    }
}

fn raw_xml(out: &mut String, indent: usize, data: &[u8]) {
    let pad = " ".repeat(indent);
    out.push_str(&format!("{pad}<RawData>\n"));
    for chunk in data.chunks(16) {
        let line = chunk
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!("{pad}  {line}\n"));
    }
    out.push_str(&format!("{pad}</RawData>\n"));
}

fn read_dat4_config(ty: u8, r: &mut DataReader<'_>) -> Result<RelItem> {
    let mut f = Vec::new();
    let mut add = |n: &str, v: RelValue| {
        f.push(RelField {
            name: n.into(),
            value: v,
        })
    };
    match ty {
        0 => add("Value", RelValue::Int(r.i32()? as i64)),
        1 => add("Value", RelValue::Int(r.u32()? as i64)),
        2 => add("Value", RelValue::Float(r.f32()?)),
        3 => {
            let b = r.bytes(64.min(r.remaining()))?;
            add(
                "Value",
                RelValue::Text(b.iter().filter(|&&c| c != 0).map(|&c| c as char).collect()),
            );
        }
        5 => {
            add("X", RelValue::Float(r.f32()?));
            add("Y", RelValue::Float(r.f32()?));
            add("Z", RelValue::Float(r.f32()?));
        }
        _ => return Ok(RelItem::Raw),
    }
    Ok(RelItem::Fields(f))
}

fn read_dat22(r: &mut DataReader<'_>) -> Result<RelItem> {
    let mut f = Vec::new();
    macro_rules! s16 {
        ($($n:expr),*) => {$( f.push(RelField{name:$n.into(), value:RelValue::Int(r.i16()? as i64)}); )*};
    }
    s16!("ParentOverrides", "Volume", "Pitch", "LPFCutoff");
    f.push(RelField {
        name: "LPFDistanceCurve".into(),
        value: RelValue::Hash(r.u32()?),
    });
    s16!("HPFCutoff");
    f.push(RelField {
        name: "HPFDistanceCurve".into(),
        value: RelValue::Hash(r.u32()?),
    });
    s16!(
        "DistanceRollOffScale",
        "PlateauRollOffScale",
        "OcclusionDamping",
        "EnvironmentalFilterDamping",
        "SourceReverbDamping",
        "DistanceReverbDamping",
        "InteriorReverbDamping",
        "EnvironmentalLoudness",
        "UnderwaterWetLevel",
        "StonedWetLevel"
    );
    f.push(RelField {
        name: "Timer".into(),
        value: RelValue::Int(r.u8()? as i64),
    });
    let n = r.u8()?;
    f.push(RelField {
        name: "SubCategoryCount".into(),
        value: RelValue::Int(n as i64),
    });
    for i in 0..n {
        f.push(RelField {
            name: format!("SubCategory{i}"),
            value: RelValue::Hash(r.u32()?),
        });
    }
    Ok(RelItem::Fields(f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;

    fn simple_sound_bytes() -> Vec<u8> {
        let mut w = DataWriter::new();
        w.u8(12); // SimpleSound
        w.u32(0xAAAA_AAAA); // header flags: nothing present
        w.u32(0x1111_1111); // container
        w.u32(0x2222_2222); // filename
        w.u8(7);
        w.into_inner()
    }

    fn wrapper_bytes(child: u32) -> Vec<u8> {
        let mut w = DataWriter::new();
        w.u8(6);
        w.u32(0xAAAA_AAAA);
        w.u32(child);
        w.u32(0); // last play time
        w.u32(0); // fallback
        w.u16(5);
        w.u8(0);
        w.into_inner()
    }

    fn build(items: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut block = DataWriter::new();
        block.u32(7); // unk val
        let mut index = Vec::new();
        for (h, d) in items {
            index.push((*h, block.len() as u32, d.len() as u32));
            block.bytes(d);
        }
        let block = block.into_inner();
        let mut w = DataWriter::new();
        w.u32(54);
        w.u32(block.len() as u32);
        w.bytes(&block);
        w.u32(0); // name table length
        w.u32(0); // name table count
        w.u32(items.len() as u32);
        for (h, o, l) in index {
            w.u32(h);
            w.u32(o);
            w.u32(l);
        }
        w.u32(0);
        w.u32(0);
        w.into_inner()
    }

    #[test]
    fn parses_dat54() {
        let bytes = build(&[(1, wrapper_bytes(2)), (2, simple_sound_bytes())]);
        let f = RelFile::from_bytes(&bytes, "test.dat54.rel").unwrap();
        assert_eq!(f.rel_type, RelDatFileType::Dat54DataEntries);
        assert_eq!(f.datas.len(), 2);
        let RelItem::Sound(w) = &f.datas[0].item else {
            panic!("wrapper not parsed")
        };
        assert_eq!(w.child_sounds, vec![2, 0]);
        let RelItem::Sound(s) = &f.datas[1].item else {
            panic!()
        };
        assert_eq!(s.audio_containers, vec![0x1111_1111]);
        assert_eq!(s.file_name, Some(0x2222_2222));
        assert!(s.unparsed.is_empty());
        assert_eq!(f.type_name(&f.datas[1]), "SimpleSound");
        assert!(f.to_xml().contains("<Item type=\"SimpleSound\">"));
        assert_eq!(f.audio_containers(), vec![0x1111_1111]);
    }

    #[test]
    fn rejects_truncated() {
        let bytes = build(&[(1, wrapper_bytes(2))]);
        assert!(RelFile::from_bytes(&bytes[..bytes.len() - 6], "x").is_err());
        assert!(RelFile::from_bytes(&[1, 2], "x").is_err());
    }
}
