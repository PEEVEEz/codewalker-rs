//! Textures and texture dictionaries (port of `Texture.cs` and `YtdFile.cs`).
//!
//! * [`TextureDictionary`] – `pgDictionary<Texture>`, the root block of a YTD resource.
//! * [`TextureBase`] – the 80 byte header shared by textures and shader-parameter texture references.
//! * [`Texture`] – a full texture: header, pixel data (all mips) and (gen9) shader resource view.
//!
//! Pixel data is stored exactly as the game stores it: all mip levels back to back. See
//! [`Texture::mip_data`] and [`crate::dds`] for decoding and DDS export.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};

use cw_core::error::ResultExt;
use cw_core::{JenkIndex, RawResource, Result, joaat_lower};

use crate::base::PgDictionaryHeader;
use crate::dds;
use crate::reader::{ResCursor, ResRead, ResourceReader};

/// Resource version used by gen9 (GTA V Enhanced) texture dictionaries (`.ytd`).
pub const YTD_VERSION_GEN9: u32 = 5;

/// `TextureFormat`: the D3D9 format / fourCC stored in a texture header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum TextureFormat {
    /// `D3DFMT_A8R8G8B8` (21), bytes B,G,R,A.
    A8R8G8B8,
    /// `D3DFMT_X8R8G8B8` (22).
    X8R8G8B8,
    /// `D3DFMT_A1R5G5B5` (25).
    A1R5G5B5,
    /// `D3DFMT_A8` (28).
    A8,
    /// `D3DFMT_A8B8G8R8` (32), bytes R,G,B,A.
    A8B8G8R8,
    /// `D3DFMT_L8` (50).
    L8,
    /// `D3DFMT_DXT1` (BC1).
    Dxt1,
    /// `D3DFMT_DXT3` (BC2).
    Dxt3,
    /// `D3DFMT_DXT5` (BC3).
    Dxt5,
    /// `D3DFMT_ATI1` (BC4).
    Ati1,
    /// `D3DFMT_ATI2` (BC5).
    Ati2,
    /// `D3DFMT_BC7`.
    Bc7,
    /// Not set (0) or a value not known to CodeWalker.
    #[default]
    Unknown,
    /// Unrecognised non-zero value.
    Other(u32),
}

impl TextureFormat {
    /// Convert from the raw `u32` stored in the resource.
    pub fn from_u32(v: u32) -> Self {
        match v {
            21 => Self::A8R8G8B8,
            22 => Self::X8R8G8B8,
            25 => Self::A1R5G5B5,
            28 => Self::A8,
            32 => Self::A8B8G8R8,
            50 => Self::L8,
            0x3154_5844 => Self::Dxt1,
            0x3354_5844 => Self::Dxt3,
            0x3554_5844 => Self::Dxt5,
            0x3149_5441 => Self::Ati1,
            0x3249_5441 => Self::Ati2,
            0x2037_4342 => Self::Bc7,
            0 => Self::Unknown,
            o => Self::Other(o),
        }
    }

    /// The raw `u32` value as stored in the resource.
    pub fn to_u32(self) -> u32 {
        match self {
            Self::A8R8G8B8 => 21,
            Self::X8R8G8B8 => 22,
            Self::A1R5G5B5 => 25,
            Self::A8 => 28,
            Self::A8B8G8R8 => 32,
            Self::L8 => 50,
            Self::Dxt1 => 0x3154_5844,
            Self::Dxt3 => 0x3354_5844,
            Self::Dxt5 => 0x3554_5844,
            Self::Ati1 => 0x3149_5441,
            Self::Ati2 => 0x3249_5441,
            Self::Bc7 => 0x2037_4342,
            Self::Unknown => 0,
            Self::Other(o) => o,
        }
    }

    /// `true` for block compressed formats (BC1..BC5, BC7).
    pub fn is_compressed(self) -> bool {
        self.block_size() != 0
    }

    /// Bytes per 4x4 block for compressed formats, 0 for uncompressed ones.
    pub fn block_size(self) -> u32 {
        match self {
            Self::Dxt1 | Self::Ati1 => 8,
            Self::Dxt3 | Self::Dxt5 | Self::Ati2 | Self::Bc7 => 16,
            _ => 0,
        }
    }

    /// Bytes per pixel for uncompressed formats, 0 for compressed or unknown ones.
    pub fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::A8R8G8B8 | Self::X8R8G8B8 | Self::A8B8G8R8 => 4,
            Self::A1R5G5B5 => 2,
            Self::A8 | Self::L8 => 1,
            _ => 0,
        }
    }

    /// The DXGI format used by CodeWalker for this format ([`dds::DxgiFormat::UNKNOWN`] if none).
    pub fn to_dxgi(self) -> dds::DxgiFormat {
        dds::texture_format_to_dxgi(self)
    }

    /// Convert to the gen9 `rage::sga::BufferFormat` (`GetEnhancedFormat`).
    pub fn to_g9(self) -> TextureFormatG9 {
        match self {
            Self::Unknown => TextureFormatG9::UNKNOWN,
            Self::A8B8G8R8 => TextureFormatG9::R8G8B8A8_UNORM,
            Self::A8R8G8B8 => TextureFormatG9::B8G8R8A8_UNORM,
            Self::A8 => TextureFormatG9::A8_UNORM,
            Self::L8 => TextureFormatG9::R8_UNORM,
            Self::A1R5G5B5 => TextureFormatG9::B5G5R5A1_UNORM,
            Self::Dxt1 => TextureFormatG9::BC1_UNORM,
            Self::Dxt3 => TextureFormatG9::BC2_UNORM,
            Self::Dxt5 => TextureFormatG9::BC3_UNORM,
            Self::Ati1 => TextureFormatG9::BC4_UNORM,
            Self::Ati2 => TextureFormatG9::BC5_UNORM,
            Self::Bc7 => TextureFormatG9::BC7_UNORM,
            _ => TextureFormatG9::B8G8R8A8_UNORM,
        }
    }

    /// CodeWalker's C# enum name (`D3DFMT_DXT1` etc).
    pub fn name(self) -> String {
        match self {
            Self::A8R8G8B8 => "D3DFMT_A8R8G8B8".into(),
            Self::X8R8G8B8 => "D3DFMT_X8R8G8B8".into(),
            Self::A1R5G5B5 => "D3DFMT_A1R5G5B5".into(),
            Self::A8 => "D3DFMT_A8".into(),
            Self::A8B8G8R8 => "D3DFMT_A8B8G8R8".into(),
            Self::L8 => "D3DFMT_L8".into(),
            Self::Dxt1 => "D3DFMT_DXT1".into(),
            Self::Dxt3 => "D3DFMT_DXT3".into(),
            Self::Dxt5 => "D3DFMT_DXT5".into(),
            Self::Ati1 => "D3DFMT_ATI1".into(),
            Self::Ati2 => "D3DFMT_ATI2".into(),
            Self::Bc7 => "D3DFMT_BC7".into(),
            Self::Unknown => "0".into(),
            Self::Other(o) => o.to_string(),
        }
    }
}

macro_rules! g9_formats {
    ($($name:ident = $val:expr),* $(,)?) => {
        /// `TextureFormatG9`: gen9 `rage::sga::BufferFormat` (DXGI-like numbering).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
        pub struct TextureFormatG9(pub u32);
        #[allow(non_upper_case_globals)]
        impl TextureFormatG9 {
            $(pub const $name: TextureFormatG9 = TextureFormatG9($val);)*
        }
    };
}

g9_formats! {
    UNKNOWN = 0x0, R32G32B32A32_TYPELESS = 0x1, R32G32B32A32_FLOAT = 0x2, R32G32B32A32_UINT = 0x3,
    R32G32B32A32_SINT = 0x4, R32G32B32_TYPELESS = 0x5, R32G32B32_FLOAT = 0x6, R32G32B32_UINT = 0x7,
    R32G32B32_SINT = 0x8, R16G16B16A16_TYPELESS = 0x9, R16G16B16A16_FLOAT = 0xA, R16G16B16A16_UNORM = 0xB,
    R16G16B16A16_UINT = 0xC, R16G16B16A16_SNORM = 0xD, R16G16B16A16_SINT = 0xE, R32G32_TYPELESS = 0xF,
    R32G32_FLOAT = 0x10, R32G32_UINT = 0x11, R32G32_SINT = 0x12, D32_FLOAT_S8X24_UINT = 0x14,
    B10G10R10A2_UNORM = 0x15, R10G10B10A2_SNORM = 0x16, R10G10B10A2_TYPELESS = 0x17, R10G10B10A2_UNORM = 0x18,
    R10G10B10A2_UINT = 0x19, R11G11B10_FLOAT = 0x1A, R8G8B8A8_TYPELESS = 0x1B, R8G8B8A8_UNORM = 0x1C,
    R8G8B8A8_UNORM_SRGB = 0x1D, R8G8B8A8_UINT = 0x1E, R8G8B8A8_SNORM = 0x1F, R8G8B8A8_SINT = 0x20,
    R16G16_TYPELESS = 0x21, R16G16_FLOAT = 0x22, R16G16_UNORM = 0x23, R16G16_UINT = 0x24,
    R16G16_SNORM = 0x25, R16G16_SINT = 0x26, R32_TYPELESS = 0x27, D32_FLOAT = 0x28, R32_FLOAT = 0x29,
    R32_UINT = 0x2A, R32_SINT = 0x2B, R8G8_TYPELESS = 0x30, R8G8_UNORM = 0x31, R8G8_UINT = 0x32,
    R8G8_SNORM = 0x33, R8G8_SINT = 0x34, R16_TYPELESS = 0x35, R16_FLOAT = 0x36, D16_UNORM = 0x37,
    R16_UNORM = 0x38, R16_UINT = 0x39, R16_SNORM = 0x3A, R16_SINT = 0x3B, R8_TYPELESS = 0x3C,
    R8_UNORM = 0x3D, R8_UINT = 0x3E, R8_SNORM = 0x3F, R8_SINT = 0x40, A8_UNORM = 0x41,
    R9G9B9E5_SHAREDEXP = 0x43, BC1_TYPELESS = 0x46, BC1_UNORM = 0x47, BC1_UNORM_SRGB = 0x48,
    BC2_TYPELESS = 0x49, BC2_UNORM = 0x4A, BC2_UNORM_SRGB = 0x4B, BC3_TYPELESS = 0x4C, BC3_UNORM = 0x4D,
    BC3_UNORM_SRGB = 0x4E, BC4_TYPELESS = 0x4F, BC4_UNORM = 0x50, BC4_SNORM = 0x51, BC5_TYPELESS = 0x52,
    BC5_UNORM = 0x53, BC5_SNORM = 0x54, B5G6R5_UNORM = 0x55, B5G5R5A1_UNORM = 0x56, B8G8R8A8_UNORM = 0x57,
    B8G8R8A8_TYPELESS = 0x5A, B8G8R8A8_UNORM_SRGB = 0x5B, BC6H_TYPELESS = 0x5E, BC6H_UF16 = 0x5F,
    BC6H_SF16 = 0x60, BC7_TYPELESS = 0x61, BC7_UNORM = 0x62, BC7_UNORM_SRGB = 0x63, NV12 = 0x67,
    B4G4R4A4_UNORM = 0x73, D16_UNORM_S8_UINT = 0x76, R16_UNORM_X8_TYPELESS = 0x77,
    X16_TYPELESS_G8_UINT = 0x78, ETC1 = 0x79, ETC1_SRGB = 0x7A, ETC1A = 0x7B, ETC1A_SRGB = 0x7C,
    R4G4_UNORM = 0x7F,
}

impl TextureFormatG9 {
    /// `GetLegacyFormat`: map a gen9 format onto the legacy [`TextureFormat`].
    pub fn to_legacy(self) -> TextureFormat {
        match self {
            Self::UNKNOWN => TextureFormat::Unknown,
            Self::R8G8B8A8_UNORM => TextureFormat::A8B8G8R8,
            Self::B8G8R8A8_UNORM => TextureFormat::A8R8G8B8,
            Self::A8_UNORM => TextureFormat::A8,
            Self::R8_UNORM => TextureFormat::L8,
            Self::B5G5R5A1_UNORM => TextureFormat::A1R5G5B5,
            Self::BC1_UNORM => TextureFormat::Dxt1,
            Self::BC2_UNORM => TextureFormat::Dxt3,
            Self::BC3_UNORM | Self::BC3_UNORM_SRGB => TextureFormat::Dxt5,
            Self::BC4_UNORM => TextureFormat::Ati1,
            Self::BC5_UNORM => TextureFormat::Ati2,
            Self::BC7_UNORM | Self::BC7_UNORM_SRGB => TextureFormat::Bc7,
            Self::R16_UNORM => TextureFormat::A8, // TODO(gen9): C# also approximates
            _ => TextureFormat::A8R8G8B8,
        }
    }

    /// `GetBlockStride`: pixel size for uncompressed formats, block size for compressed ones.
    pub fn block_stride(self) -> u32 {
        match self {
            Self::UNKNOWN => 0,
            Self::BC1_UNORM | Self::BC4_UNORM | Self::BC1_UNORM_SRGB => 8,
            Self::BC2_UNORM
            | Self::BC3_UNORM
            | Self::BC5_UNORM
            | Self::BC6H_UF16
            | Self::BC7_UNORM
            | Self::BC2_UNORM_SRGB
            | Self::BC3_UNORM_SRGB
            | Self::BC7_UNORM_SRGB => 16,
            Self::R8G8B8A8_UNORM
            | Self::B8G8R8A8_UNORM
            | Self::R8G8B8A8_UNORM_SRGB
            | Self::B8G8R8A8_UNORM_SRGB
            | Self::R10G10B10A2_UNORM
            | Self::R32_FLOAT
            | Self::R11G11B10_FLOAT => 4,
            Self::B5G5R5A1_UNORM | Self::R16_UNORM | Self::R16_FLOAT => 2,
            Self::R8_UNORM | Self::A8_UNORM => 1,
            Self::R32G32B32A32_FLOAT => 16,
            _ => 8,
        }
    }

    /// `GetBlockPixelCount`: pixels per block edge (4 for block compressed formats).
    pub fn block_pixel_count(self) -> u32 {
        match self {
            Self::BC1_UNORM
            | Self::BC2_UNORM
            | Self::BC3_UNORM
            | Self::BC4_UNORM
            | Self::BC5_UNORM
            | Self::BC6H_UF16
            | Self::BC7_UNORM
            | Self::BC1_UNORM_SRGB
            | Self::BC2_UNORM_SRGB
            | Self::BC3_UNORM_SRGB
            | Self::BC7_UNORM_SRGB => 4,
            _ => 1,
        }
    }
}

/// `TextureUsage` (low 5 bits of the usage data).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
#[allow(missing_docs)]
pub enum TextureUsage {
    Unknown = 0,
    Default = 1,
    Terrain = 2,
    CloudDensity = 3,
    CloudNormal = 4,
    Cable = 5,
    Fence = 6,
    EnvEff = 7,
    Script = 8,
    WaterFlow = 9,
    WaterFoam = 10,
    WaterFog = 11,
    WaterOcean = 12,
    Water = 13,
    FoamOpacity = 14,
    Foam = 15,
    DiffuseMipSharpen = 16,
    DiffuseDetail = 17,
    DiffuseDark = 18,
    DiffuseAlphaOpaque = 19,
    Diffuse = 20,
    Detail = 21,
    Normal = 22,
    Specular = 23,
    Emissive = 24,
    TintPalette = 25,
    SkipProcessing = 26,
    DoNotOptimize = 27,
    Test = 28,
    Count = 29,
}

impl TextureUsage {
    /// Convert from the 5-bit value; `None` for values outside the C# enum.
    pub fn from_u8(v: u8) -> Option<Self> {
        use TextureUsage::*;
        const ALL: [TextureUsage; 30] = [
            Unknown,
            Default,
            Terrain,
            CloudDensity,
            CloudNormal,
            Cable,
            Fence,
            EnvEff,
            Script,
            WaterFlow,
            WaterFoam,
            WaterFog,
            WaterOcean,
            Water,
            FoamOpacity,
            Foam,
            DiffuseMipSharpen,
            DiffuseDetail,
            DiffuseDark,
            DiffuseAlphaOpaque,
            Diffuse,
            Detail,
            Normal,
            Specular,
            Emissive,
            TintPalette,
            SkipProcessing,
            DoNotOptimize,
            Test,
            Count,
        ];
        ALL.get(v as usize).copied()
    }
}

/// `TextureUsageFlags`: bit set stored in the upper 27 bits of the usage data.
pub mod usage_flags {
    pub const NOT_HALF: u32 = 1;
    pub const HD_SPLIT: u32 = 1 << 1;
    pub const X2: u32 = 1 << 2;
    pub const X4: u32 = 1 << 3;
    pub const Y4: u32 = 1 << 4;
    pub const X8: u32 = 1 << 5;
    pub const X16: u32 = 1 << 6;
    pub const X32: u32 = 1 << 7;
    pub const X64: u32 = 1 << 8;
    pub const Y64: u32 = 1 << 9;
    pub const X128: u32 = 1 << 10;
    pub const X256: u32 = 1 << 11;
    pub const X512: u32 = 1 << 12;
    pub const Y512: u32 = 1 << 13;
    pub const X1024: u32 = 1 << 14;
    pub const Y1024: u32 = 1 << 15;
    pub const X2048: u32 = 1 << 16;
    pub const Y2048: u32 = 1 << 17;
    pub const EMBEDDED_SCRIPT_RT: u32 = 1 << 18;
    pub const UNK19: u32 = 1 << 19;
    pub const UNK20: u32 = 1 << 20;
    pub const UNK21: u32 = 1 << 21;
    pub const FLAG_FULL: u32 = 1 << 22;
    pub const MAPS_HALF: u32 = 1 << 23;
    pub const UNK24: u32 = 1 << 24;
}

/// `TextureDimensionG9` values.
pub mod dimension_g9 {
    pub const TEXTURE_2D: u8 = 1;
    pub const TEXTURE_CUBE: u8 = 2;
    pub const TEXTURE_3D: u8 = 3;
}

/// `TextureTileModeG9` values.
pub mod tile_mode_g9 {
    pub const DEPTH: u8 = 4;
    pub const LINEAR: u8 = 8;
    pub const DISPLAY: u8 = 10;
    pub const STANDARD: u8 = 13;
    pub const RENDER_TARGET: u8 = 14;
    pub const VOLUME_STANDARD: u8 = 19;
    pub const VOLUME_RENDER_TARGET: u8 = 20;
    pub const AUTO: u8 = 255;
}

/// `ShaderResourceViewG9` (32 bytes), gen9 only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderResourceViewG9 {
    /// Runtime vtable pointer (`0x00000001406b77d8` for Texture2D).
    pub vft: u64,
    pub unknown_08h: u64,
    /// `ShaderResourceViewDimensionG9` (`0x41` Texture2D, `0x61` Texture2DArray, `0x82` Cube, `0xA3` 3D, `0x14` Buffer).
    pub dimension: u16,
    pub unknown_12h: u16,
    pub unknown_14h: u32,
    pub unknown_18h: u64,
}

impl Default for ShaderResourceViewG9 {
    fn default() -> Self {
        Self {
            vft: 0x0000_0001_406b_77d8,
            unknown_08h: 0,
            dimension: 0x41,
            unknown_12h: 0xFFFF,
            unknown_14h: 0xFFFF_FFFF,
            unknown_18h: 0,
        }
    }
}

impl ResRead for ShaderResourceViewG9 {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            vft: c.u64()?,
            unknown_08h: c.u64()?,
            dimension: c.u16()?,
            unknown_12h: c.u16()?,
            unknown_14h: c.u32()?,
            unknown_18h: c.u64()?,
        })
    }
}

/// `TextureBase` (80 bytes): the header shared by [`Texture`] and shader-parameter texture references.
///
/// For legacy resources only the first 0x50 bytes belong to the base block; `width` ... `data_pointer`
/// live in the [`Texture`] tail but are stored here as in the C# class hierarchy (CodeWalker moved them into
/// the base for gen9). A bare `TextureBase` read from a legacy resource has those left at defaults.
#[derive(Clone, Debug)]
pub struct TextureBase {
    pub vft: u32,
    pub unknown_4h: u32,
    pub unknown_8h: u32,
    pub unknown_ch: u32,
    pub unknown_10h: u32,
    pub unknown_14h: u32,
    pub unknown_18h: u32,
    pub unknown_1ch: u32,
    pub unknown_20h: u32,
    pub unknown_24h: u32,
    pub name_pointer: u64,
    pub unknown_30h: u16,
    pub unknown_32h: u16,
    pub unknown_34h: u32,
    pub unknown_38h: u32,
    pub unknown_3ch: u32,
    /// Low 5 bits: [`TextureUsage`], high bits: usage flags.
    pub usage_data: u32,
    pub unknown_44h: u32,
    pub extra_flags: u32,
    pub unknown_4ch: u32,

    // -- "Texture subclass" fields (moved into the base for gen9) --
    pub width: u16,
    pub height: u16,
    pub depth: u16,
    pub stride: u16,
    pub format: TextureFormat,
    pub unknown_5ch: u8,
    /// Number of mip levels.
    pub levels: u8,
    pub unknown_5eh: u16,
    pub unknown_60h: u32,
    pub unknown_64h: u32,
    pub unknown_68h: u32,
    pub unknown_6ch: u32,
    pub data_pointer: u64,
    pub unknown_78h: u32,
    pub unknown_7ch: u32,
    pub unknown_80h: u32,
    pub unknown_84h: u32,
    pub unknown_88h: u32,
    pub unknown_8ch: u32,

    // -- gen9 extra structure data --
    pub g9_block_count: u32,
    pub g9_block_stride: u32,
    pub g9_flags: u32,
    /// See [`dimension_g9`].
    pub g9_dimension: u8,
    pub g9_format: TextureFormatG9,
    /// See [`tile_mode_g9`].
    pub g9_tile_mode: u8,
    pub g9_anti_alias_type: u8,
    pub g9_unknown_23h: u8,
    pub g9_unknown_25h: u8,
    pub g9_usage_count: u16,
    pub g9_srv_pointer: u64,
    pub g9_usage_data: u32,
    pub g9_unknown_48h: u64,

    // -- reference data --
    /// Texture name (without extension).
    pub name: String,
    /// Lowercase joaat of [`Self::name`] (0 if unnamed).
    pub name_hash: u32,
    /// Pixel data, all mip levels back to back.
    pub data: Vec<u8>,
    /// Gen9 shader resource view.
    pub g9_srv: Option<ShaderResourceViewG9>,
}

impl Default for TextureBase {
    fn default() -> Self {
        Self {
            vft: 0,
            unknown_4h: 1,
            unknown_8h: 0,
            unknown_ch: 0,
            unknown_10h: 0,
            unknown_14h: 0,
            unknown_18h: 0,
            unknown_1ch: 0,
            unknown_20h: 0,
            unknown_24h: 0,
            name_pointer: 0,
            unknown_30h: 1,
            unknown_32h: 0,
            unknown_34h: 0,
            unknown_38h: 0,
            unknown_3ch: 0,
            usage_data: 0,
            unknown_44h: 0,
            extra_flags: 0,
            unknown_4ch: 0,
            width: 0,
            height: 0,
            depth: 1,
            stride: 0,
            format: TextureFormat::Unknown,
            unknown_5ch: 0,
            levels: 0,
            unknown_5eh: 0,
            unknown_60h: 0,
            unknown_64h: 0,
            unknown_68h: 0,
            unknown_6ch: 0,
            data_pointer: 0,
            unknown_78h: 0,
            unknown_7ch: 0,
            unknown_80h: 0,
            unknown_84h: 0,
            unknown_88h: 0,
            unknown_8ch: 0,
            g9_block_count: 0,
            g9_block_stride: 0,
            g9_flags: 0,
            g9_dimension: dimension_g9::TEXTURE_2D,
            g9_format: TextureFormatG9::UNKNOWN,
            g9_tile_mode: tile_mode_g9::AUTO,
            g9_anti_alias_type: 0,
            g9_unknown_23h: 0,
            g9_unknown_25h: 0,
            g9_usage_count: 1,
            g9_srv_pointer: 0,
            g9_usage_data: 0,
            g9_unknown_48h: 0,
            name: String::new(),
            name_hash: 0,
            data: Vec::new(),
            g9_srv: None,
        }
    }
}

impl TextureBase {
    /// Texture usage (low 5 bits of `usage_data`), `None` if outside the known enum.
    pub fn usage(&self) -> Option<TextureUsage> {
        TextureUsage::from_u8((self.usage_data & 0x1F) as u8)
    }

    /// Usage flags (`usage_data >> 5`), see [`usage_flags`].
    pub fn usage_flags(&self) -> u32 {
        self.usage_data >> 5
    }

    fn set_name(&mut self, name: String) {
        if !name.is_empty() {
            self.name_hash = JenkIndex::global().ensure(&name);
        }
        self.name = name;
    }

    /// Read the 80 byte base block. For gen9 this includes width/height/format/data pointers
    /// and loads the pixel data and SRV; for legacy only the first 0x50 bytes are read.
    fn read_base(c: &mut ResCursor<'_>, gen9: bool) -> Result<Self> {
        let r = c.reader();
        let mut t = Self::default();
        if gen9 {
            t.vft = c.u32()?;
            t.unknown_4h = c.u32()?;
            t.g9_block_count = c.u32()?;
            t.g9_block_stride = c.u32()?;
            t.g9_flags = c.u32()?;
            t.unknown_14h = c.u32()?;
            t.width = c.u16()?;
            t.height = c.u16()?;
            t.depth = c.u16()?;
            t.g9_dimension = c.u8()?;
            t.g9_format = TextureFormatG9(c.u8()? as u32);
            t.g9_tile_mode = c.u8()?;
            t.g9_anti_alias_type = c.u8()?;
            t.levels = c.u8()?;
            t.g9_unknown_23h = c.u8()?;
            t.unknown_24h = c.u8()? as u32;
            t.g9_unknown_25h = c.u8()?;
            t.g9_usage_count = c.u16()?;
            t.name_pointer = c.u64()?;
            t.g9_srv_pointer = c.u64()?;
            t.data_pointer = c.u64()?;
            t.g9_usage_data = c.u32()?;
            t.unknown_44h = c.u32()?;
            t.g9_unknown_48h = c.u64()?;

            t.format = t.g9_format.to_legacy();
            t.stride = t.calculate_stride();
            t.usage_data = t.g9_usage_data;
            let size = t.calc_data_size();
            t.data = r
                .bytes(t.data_pointer, size)
                .context("reading gen9 texture data")?;
            t.g9_srv = r.read_at::<ShaderResourceViewG9>(t.g9_srv_pointer)?;
            let name = r.string_at(t.name_pointer)?;
            t.set_name(name);
        } else {
            t.vft = c.u32()?;
            t.unknown_4h = c.u32()?;
            t.unknown_8h = c.u32()?;
            t.unknown_ch = c.u32()?;
            t.unknown_10h = c.u32()?;
            t.unknown_14h = c.u32()?;
            t.unknown_18h = c.u32()?;
            t.unknown_1ch = c.u32()?;
            t.unknown_20h = c.u32()?;
            t.unknown_24h = c.u32()?;
            t.name_pointer = c.u64()?;
            t.unknown_30h = c.u16()?;
            t.unknown_32h = c.u16()?;
            t.unknown_34h = c.u32()?;
            t.unknown_38h = c.u32()?;
            t.unknown_3ch = c.u32()?;
            t.usage_data = c.u32()?;
            t.unknown_44h = c.u32()?;
            t.extra_flags = c.u32()?;
            t.unknown_4ch = c.u32()?;
            let name = r.string_at(t.name_pointer)?;
            t.set_name(name);
        }
        Ok(t)
    }

    /// `CalculateStride`: row pitch of the top mip in bytes.
    pub fn calculate_stride(&self) -> u16 {
        if self.format == TextureFormat::Unknown {
            return 0;
        }
        let (row, _) =
            dds::compute_pitch(self.format.to_dxgi(), self.width as u32, self.height as u32);
        row as u16
    }

    /// `CalcDataSize`: total size of all mip levels (gen9 style, via DDS pitch rules).
    pub fn calc_data_size(&self) -> usize {
        if self.format == TextureFormat::Unknown {
            return 0;
        }
        let dxgi = self.format.to_dxgi();
        let mut len = 0usize;
        let mut div = 1u32;
        for _ in 0..self.levels {
            let w = self.width as u32 / div;
            let h = self.height as u32 / div;
            let (_, slice) = dds::compute_pitch(dxgi, w, h);
            len += slice as usize;
            div = div.saturating_mul(2);
        }
        len * self.depth.max(1) as usize
    }
}

impl ResRead for TextureBase {
    /// Reads a legacy 80 byte base block (shader parameter texture references).
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Self::read_base(c, false)
    }
}

/// `Texture`: a [`TextureBase`] plus (legacy) the 64 byte tail with size, format, levels and data pointer.
/// Derefs to [`TextureBase`] so `tex.width`, `tex.name` etc. work directly.
#[derive(Clone, Debug, Default)]
pub struct Texture {
    pub base: TextureBase,
}

impl Deref for Texture {
    type Target = TextureBase;
    fn deref(&self) -> &TextureBase {
        &self.base
    }
}
impl DerefMut for Texture {
    fn deref_mut(&mut self) -> &mut TextureBase {
        &mut self.base
    }
}

impl Texture {
    /// Read a texture, selecting the gen9 layout with `gen9`.
    pub fn read_ex(c: &mut ResCursor<'_>, gen9: bool) -> Result<Self> {
        let r = c.reader();
        let mut base = TextureBase::read_base(c, gen9)?;
        if gen9 {
            // unk50, srv58..srv70 (embedded SRV copy), unk78: 6 * u64, not needed
            c.skip(48);
        } else {
            base.width = c.u16()?;
            base.height = c.u16()?;
            base.depth = c.u16()?;
            base.stride = c.u16()?;
            base.format = TextureFormat::from_u32(c.u32()?);
            base.unknown_5ch = c.u8()?;
            base.levels = c.u8()?;
            base.unknown_5eh = c.u16()?;
            base.unknown_60h = c.u32()?;
            base.unknown_64h = c.u32()?;
            base.unknown_68h = c.u32()?;
            base.unknown_6ch = c.u32()?;
            base.data_pointer = c.u64()?;
            base.unknown_78h = c.u32()?;
            base.unknown_7ch = c.u32()?;
            base.unknown_80h = c.u32()?;
            base.unknown_84h = c.u32()?;
            base.unknown_88h = c.u32()?;
            base.unknown_8ch = c.u32()?;

            // TextureData: stride * height, divided by 4 per mip level
            let mut full = 0usize;
            let mut len = base.stride as usize * base.height as usize;
            for _ in 0..base.levels {
                full += len;
                len /= 4;
            }
            base.data = r
                .bytes(base.data_pointer, full)
                .context("reading texture data")?;
        }
        Ok(Self { base })
    }

    /// Size in bytes of the pixel data (`MemoryUsage`).
    pub fn memory_usage(&self) -> usize {
        self.data.len()
    }

    /// `(offset, length)` of each mip level in [`Self::data`], using DDS pitch rules (as CodeWalker's
    /// `GetMipmapImages`). Lengths are not clamped to the data size.
    pub fn mip_layout(&self) -> Vec<(usize, usize)> {
        dds::mip_layout(
            self.format,
            self.width as u32,
            self.height as u32,
            self.levels as u32,
        )
    }

    /// Raw bytes of mip `level` (clamped to the available data; empty if out of range).
    pub fn mip_data(&self, level: usize) -> &[u8] {
        match self.mip_layout().get(level) {
            Some(&(off, len)) => {
                let start = off.min(self.data.len());
                let end = off.saturating_add(len).min(self.data.len());
                &self.data[start..end]
            }
            None => &[],
        }
    }

    /// Width of mip `level` in pixels (at least 1).
    pub fn mip_width(&self, level: usize) -> u32 {
        (self.width as u32 >> level.min(31)).max(1)
    }

    /// Height of mip `level` in pixels (at least 1).
    pub fn mip_height(&self, level: usize) -> u32 {
        (self.height as u32 >> level.min(31)).max(1)
    }
}

impl ResRead for Texture {
    /// Uses the reader's gen9 flag to pick the layout.
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let gen9 = c.r.gen9;
        Self::read_ex(c, gen9)
    }
}

/// `TextureDictionary` (`pgDictionary<Texture>`), the root block of a YTD.
#[derive(Clone, Debug, Default)]
pub struct TextureDictionary {
    /// Raw dictionary header (VFT, unknowns, list headers).
    pub header: PgDictionaryHeader,
    /// Texture name hashes, parallel to [`Self::textures`] (sorted ascending in game files).
    pub hashes: Vec<u32>,
    /// The textures.
    pub textures: Vec<Texture>,
    /// `true` if read with the gen9 layout.
    pub gen9: bool,
}

impl TextureDictionary {
    /// Read the dictionary at the cursor; `gen9` selects the Enhanced texture layout.
    pub fn read_ex(c: &mut ResCursor<'_>, gen9: bool) -> Result<Self> {
        let r = c.reader();
        let header: PgDictionaryHeader = c.read()?;
        let all_hashes = header.hashes.u32s(&r)?;
        let ptrs = r.u64s(header.items.ptr, header.items.len())?;
        let mut hashes = Vec::with_capacity(ptrs.len());
        let mut textures = Vec::with_capacity(ptrs.len());
        for (i, p) in ptrs.into_iter().enumerate() {
            if p == 0 {
                continue;
            }
            let mut tc = r.at(p);
            let tex = Texture::read_ex(&mut tc, gen9).context("reading texture")?;
            hashes.push(all_hashes.get(i).copied().unwrap_or(tex.name_hash));
            textures.push(tex);
        }
        Ok(Self {
            header,
            hashes,
            textures,
            gen9,
        })
    }

    /// Parse a YTD resource (`YtdFile.Load`). Version 5 is treated as gen9, anything else as legacy.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        let mut c = r.root();
        Self::read_ex(&mut c, res.version == YTD_VERSION_GEN9).context("reading texture dictionary")
    }

    /// `Lookup`: texture by name hash (lowercase joaat of the name).
    pub fn find(&self, hash: u32) -> Option<&Texture> {
        self.hashes
            .iter()
            .position(|&h| h == hash)
            .and_then(|i| self.textures.get(i))
    }

    /// Texture by name (case-insensitive).
    pub fn find_by_name(&self, name: &str) -> Option<&Texture> {
        self.find(joaat_lower(name))
    }

    /// Hash -> texture map (`Dict`).
    pub fn to_map(&self) -> HashMap<u32, &Texture> {
        self.hashes
            .iter()
            .copied()
            .zip(self.textures.iter())
            .collect()
    }

    /// Total size of all pixel data in bytes (`MemoryUsage`).
    pub fn memory_usage(&self) -> usize {
        self.textures.iter().map(Texture::memory_usage).sum()
    }
}

impl ResRead for TextureDictionary {
    /// Uses the reader's gen9 flag to pick the layout (set it with
    /// [`crate::ResourceReader::with_gen9`]).
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let gen9 = c.r.gen9;
        Self::read_ex(c, gen9)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::test_resource;
    use cw_core::DataWriter;

    /// Build a legacy YTD with one 4x4 DXT1 texture named "tex_a".
    pub(crate) fn build_ytd(block: [u8; 8]) -> RawResource {
        // system layout:
        //  0x00 dictionary (64 bytes)
        //  0x40 hashes [u32]
        //  0x50 pointer list [u64]
        //  0x60 texture (144 bytes)
        //  0xF0 name
        let name = "tex_a";
        let hash = joaat_lower(name);
        let mut w = DataWriter::new();
        // ResourceFileBase
        w.u32(0);
        w.u32(1);
        w.u64(0);
        w.u32(0);
        w.u32(0);
        w.u32(1);
        w.u32(0);
        // hashes list header
        w.u64(0x5000_0040);
        w.u16(1);
        w.u16(1);
        w.u32(0);
        // textures list header
        w.u64(0x5000_0050);
        w.u16(1);
        w.u16(1);
        w.u32(0);
        assert_eq!(w.len(), 0x40);
        w.u32(hash);
        w.u32(0);
        w.u64(0);
        assert_eq!(w.len(), 0x50);
        w.u64(0x5000_0060);
        w.u64(0);
        assert_eq!(w.len(), 0x60);
        // TextureBase
        w.u32(0); // vft
        w.u32(1);
        for _ in 0..8 {
            w.u32(0);
        }
        w.u64(0x5000_00F0); // name pointer
        w.u16(1);
        w.u16(0x20);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u32(20 | (3 << 5)); // usage data: DIFFUSE + flags
        w.u32(0);
        w.u32(0);
        w.u32(0);
        assert_eq!(w.len(), 0x60 + 0x50);
        // Texture tail
        w.u16(4); // width
        w.u16(4); // height
        w.u16(1); // depth
        w.u16(2); // stride: slice 8 / height 4
        w.u32(0x3154_5844); // DXT1
        w.u8(0);
        w.u8(1); // levels
        w.u16(0);
        for _ in 0..4 {
            w.u32(0);
        }
        w.u64(0x6000_0000); // data pointer
        for _ in 0..6 {
            w.u32(0);
        }
        assert_eq!(w.len(), 0x60 + 144);
        w.cstring(name);
        w.align(16);
        test_resource(w.into_inner(), block.to_vec(), 13)
    }

    #[test]
    fn parse_synthetic_ytd() {
        // c0 = 0xF800 (red), c1 = 0, all indices 0
        let res = build_ytd([0x00, 0xF8, 0x00, 0x00, 0, 0, 0, 0]);
        let d = TextureDictionary::from_resource(&res).unwrap();
        assert_eq!(d.textures.len(), 1);
        assert_eq!(d.hashes, vec![joaat_lower("tex_a")]);
        let t = d.find_by_name("TEX_A").unwrap();
        assert_eq!(t.name, "tex_a");
        assert_eq!(t.width, 4);
        assert_eq!(t.height, 4);
        assert_eq!(t.levels, 1);
        assert_eq!(t.format, TextureFormat::Dxt1);
        assert_eq!(t.usage(), Some(TextureUsage::Diffuse));
        assert_eq!(t.usage_flags(), 3);
        assert_eq!(t.unknown_32h, 0x20);
        assert_eq!(t.data.len(), 8);
        assert_eq!(t.mip_data(0), &t.data[..]);
        assert!(t.mip_data(1).is_empty());
        assert!(d.find(1234).is_none());
        assert_eq!(
            JenkIndex::global().get(joaat_lower("tex_a")).as_deref(),
            Some("tex_a")
        );
    }

    #[test]
    fn format_roundtrip() {
        for f in [
            TextureFormat::A8R8G8B8,
            TextureFormat::Dxt1,
            TextureFormat::Ati2,
            TextureFormat::Bc7,
            TextureFormat::L8,
            TextureFormat::Other(77),
        ] {
            assert_eq!(TextureFormat::from_u32(f.to_u32()), f);
        }
        assert_eq!(TextureFormat::Dxt5.block_size(), 16);
        assert_eq!(TextureFormat::A1R5G5B5.bytes_per_pixel(), 2);
        assert!(TextureFormat::Bc7.is_compressed());
        assert!(!TextureFormat::A8.is_compressed());
    }
}
