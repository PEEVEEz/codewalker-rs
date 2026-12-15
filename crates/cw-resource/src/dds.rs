//! DDS export/import and pixel decoding (port of `DDSIO.cs`).
//!
//! * [`to_dds`] – write a [`Texture`] as a DDS file (legacy header when possible, DX10 header otherwise,
//!   exactly the choices CodeWalker makes).
//! * [`from_dds`] – parse a DDS file into a [`Texture`] (no name, `data` = all mips).
//! * [`decode_rgba8`] – decode one mip level to RGBA8 for display.
//! * [`compute_pitch`], [`mip_layout`] – DirectXTex style pitch helpers.

use cw_core::{DataReader, DataWriter, Error, Result};

use crate::texture::{Texture, TextureBase, TextureFormat};

/// A DXGI format value (`DXGI_FORMAT`). Only the values CodeWalker deals with have named constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct DxgiFormat(pub u32);

#[allow(missing_docs)]
impl DxgiFormat {
    pub const UNKNOWN: Self = Self(0);
    pub const R32G32B32A32_FLOAT: Self = Self(2);
    pub const R16G16B16A16_FLOAT: Self = Self(10);
    pub const R16G16B16A16_UNORM: Self = Self(11);
    pub const R16G16B16A16_SNORM: Self = Self(13);
    pub const R32G32_FLOAT: Self = Self(16);
    pub const R10G10B10A2_UNORM: Self = Self(24);
    pub const R8G8B8A8_UNORM: Self = Self(28);
    pub const R16G16_FLOAT: Self = Self(34);
    pub const R16G16_UNORM: Self = Self(35);
    pub const R32_FLOAT: Self = Self(41);
    pub const R8G8_UNORM: Self = Self(49);
    pub const R16_FLOAT: Self = Self(54);
    pub const R16_UNORM: Self = Self(56);
    pub const R8_UNORM: Self = Self(61);
    pub const A8_UNORM: Self = Self(65);
    pub const R8G8_B8G8_UNORM: Self = Self(68);
    pub const G8R8_G8B8_UNORM: Self = Self(69);
    pub const BC1_UNORM: Self = Self(71);
    pub const BC2_UNORM: Self = Self(74);
    pub const BC3_UNORM: Self = Self(77);
    pub const BC4_UNORM: Self = Self(80);
    pub const BC4_SNORM: Self = Self(81);
    pub const BC5_UNORM: Self = Self(83);
    pub const BC5_SNORM: Self = Self(84);
    pub const B5G6R5_UNORM: Self = Self(85);
    pub const B5G5R5A1_UNORM: Self = Self(86);
    pub const B8G8R8A8_UNORM: Self = Self(87);
    pub const B8G8R8X8_UNORM: Self = Self(88);
    pub const BC6H_UF16: Self = Self(95);
    pub const BC6H_SF16: Self = Self(96);
    pub const BC7_UNORM: Self = Self(98);
    pub const YUY2: Self = Self(107);
    pub const B4G4R4A4_UNORM: Self = Self(115);
}

/// `DXTex.IsCompressed`: BC1..BC7 families (typeless, unorm, sRGB, snorm variants).
pub fn is_compressed(f: DxgiFormat) -> bool {
    matches!(f.0, 70..=84 | 94..=99)
}

/// `DXTex.BitsPerPixel` (0 for unsupported formats). For BC formats this is bits per pixel (4 or 8).
pub fn bits_per_pixel(f: DxgiFormat) -> u32 {
    match f.0 {
        1..=4 => 128,
        5..=8 => 96,
        9..=22 | 102 | 108 | 109 => 64,
        23..=48 | 67..=69 | 87..=93 | 100 | 101 | 107 => 32,
        49..=59 | 85 | 86 | 114 | 115 => 16,
        60..=65 | 111..=113 => 8,
        66 => 1,
        70..=72 | 79..=81 => 4,
        73..=78 | 82..=84 | 94..=99 => 8,
        _ => 0, // planar (NV12, P010 ...) and unknown formats are unsupported
    }
}

/// `DXTex.ComputePitch` with default flags: `(row_pitch, slice_pitch)` in bytes.
/// For block compressed formats the row pitch is one row of blocks.
pub fn compute_pitch(f: DxgiFormat, width: u32, height: u32) -> (u32, u32) {
    match f.0 {
        70..=72 | 79..=81 => {
            let nbw = width.div_ceil(4).max(1);
            let nbh = height.div_ceil(4).max(1);
            (nbw * 8, nbw * 8 * nbh)
        }
        73..=78 | 82..=84 | 94..=99 => {
            let nbw = width.div_ceil(4).max(1);
            let nbh = height.div_ceil(4).max(1);
            (nbw * 16, nbw * 16 * nbh)
        }
        68 | 69 | 107 => {
            let row = ((width + 1) >> 1) * 4;
            (row, row * height)
        }
        _ => {
            let bpp = bits_per_pixel(f);
            let row = (width * bpp).div_ceil(8);
            (row, row * height)
        }
    }
}

/// `DXTex.ComputeScanlines`: number of rows stored (block rows for compressed formats).
pub fn compute_scanlines(f: DxgiFormat, height: u32) -> u32 {
    if is_compressed(f) {
        height.div_ceil(4).max(1)
    } else {
        height
    }
}

/// `(offset, length)` of every mip level in tightly packed DDS order (as `GetMipmapImages`).
pub fn mip_layout(
    format: TextureFormat,
    width: u32,
    height: u32,
    levels: u32,
) -> Vec<(usize, usize)> {
    let dxgi = texture_format_to_dxgi(format);
    let mut out = Vec::with_capacity(levels as usize);
    let mut off = 0usize;
    for i in 0..levels.min(32) {
        let w = (width >> i).max(1);
        let h = (height >> i).max(1);
        let (_, slice) = compute_pitch(dxgi, w, h);
        out.push((off, slice as usize));
        off += slice as usize;
    }
    out
}

/// `GetDXGIFormat`: CodeWalker's mapping from [`TextureFormat`] to DXGI.
pub fn texture_format_to_dxgi(f: TextureFormat) -> DxgiFormat {
    match f {
        TextureFormat::Dxt1 => DxgiFormat::BC1_UNORM,
        TextureFormat::Dxt3 => DxgiFormat::BC2_UNORM,
        TextureFormat::Dxt5 => DxgiFormat::BC3_UNORM,
        TextureFormat::Ati1 => DxgiFormat::BC4_UNORM,
        TextureFormat::Ati2 => DxgiFormat::BC5_UNORM,
        TextureFormat::Bc7 => DxgiFormat::BC7_UNORM,
        TextureFormat::A1R5G5B5 => DxgiFormat::B5G5R5A1_UNORM,
        TextureFormat::A8 => DxgiFormat::A8_UNORM,
        TextureFormat::A8B8G8R8 => DxgiFormat::R8G8B8A8_UNORM,
        TextureFormat::L8 => DxgiFormat::R8_UNORM,
        TextureFormat::A8R8G8B8 => DxgiFormat::B8G8R8A8_UNORM,
        TextureFormat::X8R8G8B8 => DxgiFormat::B8G8R8X8_UNORM,
        _ => DxgiFormat::UNKNOWN,
    }
}

/// `GetTextureFormat`: DXGI to [`TextureFormat`] ([`TextureFormat::Unknown`] if unsupported).
pub fn dxgi_to_texture_format(f: DxgiFormat) -> TextureFormat {
    match f {
        DxgiFormat::BC1_UNORM => TextureFormat::Dxt1,
        DxgiFormat::BC2_UNORM => TextureFormat::Dxt3,
        DxgiFormat::BC3_UNORM => TextureFormat::Dxt5,
        DxgiFormat::BC4_UNORM => TextureFormat::Ati1,
        DxgiFormat::BC5_UNORM => TextureFormat::Ati2,
        DxgiFormat::BC7_UNORM => TextureFormat::Bc7,
        DxgiFormat::B5G5R5A1_UNORM => TextureFormat::A1R5G5B5,
        DxgiFormat::A8_UNORM => TextureFormat::A8,
        DxgiFormat::R8G8B8A8_UNORM => TextureFormat::A8B8G8R8,
        DxgiFormat::R8_UNORM => TextureFormat::L8,
        DxgiFormat::B8G8R8A8_UNORM => TextureFormat::A8R8G8B8,
        DxgiFormat::B8G8R8X8_UNORM => TextureFormat::X8R8G8B8,
        _ => TextureFormat::Unknown,
    }
}

// ---- DDS constants ----
const DDS_MAGIC: u32 = 0x2053_4444;
const HEADER_FLAGS_TEXTURE: u32 = 0x0000_1007;
const HEADER_FLAGS_MIPMAP: u32 = 0x0002_0000;
const HEADER_FLAGS_VOLUME: u32 = 0x0080_0000;
const HEADER_FLAGS_PITCH: u32 = 0x0000_0008;
const HEADER_FLAGS_LINEARSIZE: u32 = 0x0008_0000;
const SURFACE_FLAGS_TEXTURE: u32 = 0x0000_1000;
const SURFACE_FLAGS_MIPMAP: u32 = 0x0040_0008;
const CUBEMAP: u32 = 0x0000_0200;
const CUBEMAP_ALLFACES: u32 = 0x0000_fe00;

const PF_FOURCC: u32 = 0x4;
const PF_RGB: u32 = 0x40;
const PF_RGBA: u32 = 0x41;
const PF_LUMINANCE: u32 = 0x20000;
const PF_LUMINANCEA: u32 = 0x20001;
const PF_ALPHA: u32 = 0x2;

const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
    (a as u32) | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24)
}

/// `DDS_PIXELFORMAT`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PixelFormat {
    size: u32,
    flags: u32,
    four_cc: u32,
    bit_count: u32,
    r: u32,
    g: u32,
    b: u32,
    a: u32,
}

const fn pf(flags: u32, four_cc: u32, bits: u32, r: u32, g: u32, b: u32, a: u32) -> PixelFormat {
    PixelFormat {
        size: 32,
        flags,
        four_cc,
        bit_count: bits,
        r,
        g,
        b,
        a,
    }
}

impl PixelFormat {
    /// `DDSPF_*` for the formats written with a legacy header (`size == 0` = needs DX10 header).
    fn for_dxgi(f: DxgiFormat) -> PixelFormat {
        match f {
            DxgiFormat::R8G8B8A8_UNORM => pf(PF_RGBA, 0, 32, 0xff, 0xff00, 0xff0000, 0xff00_0000),
            DxgiFormat::R16G16_UNORM => pf(PF_RGB, 0, 32, 0xffff, 0xffff_0000, 0, 0),
            DxgiFormat::R8G8_UNORM => pf(PF_LUMINANCEA, 0, 16, 0xff, 0, 0, 0xff00),
            DxgiFormat::R16_UNORM => pf(PF_LUMINANCE, 0, 16, 0xffff, 0, 0, 0),
            DxgiFormat::R8_UNORM => pf(PF_LUMINANCE, 0, 8, 0xff, 0, 0, 0),
            DxgiFormat::A8_UNORM => pf(PF_ALPHA, 0, 8, 0, 0, 0, 0xff),
            DxgiFormat::R8G8_B8G8_UNORM => {
                pf(PF_FOURCC, fourcc(b'R', b'G', b'B', b'G'), 0, 0, 0, 0, 0)
            }
            DxgiFormat::G8R8_G8B8_UNORM => {
                pf(PF_FOURCC, fourcc(b'G', b'R', b'G', b'B'), 0, 0, 0, 0, 0)
            }
            DxgiFormat::BC1_UNORM => pf(PF_FOURCC, fourcc(b'D', b'X', b'T', b'1'), 0, 0, 0, 0, 0),
            DxgiFormat::BC2_UNORM => pf(PF_FOURCC, fourcc(b'D', b'X', b'T', b'3'), 0, 0, 0, 0, 0),
            DxgiFormat::BC3_UNORM => pf(PF_FOURCC, fourcc(b'D', b'X', b'T', b'5'), 0, 0, 0, 0, 0),
            DxgiFormat::BC4_UNORM => pf(PF_FOURCC, fourcc(b'B', b'C', b'4', b'U'), 0, 0, 0, 0, 0),
            DxgiFormat::BC4_SNORM => pf(PF_FOURCC, fourcc(b'B', b'C', b'4', b'S'), 0, 0, 0, 0, 0),
            DxgiFormat::BC5_UNORM => pf(PF_FOURCC, fourcc(b'B', b'C', b'5', b'U'), 0, 0, 0, 0, 0),
            DxgiFormat::BC5_SNORM => pf(PF_FOURCC, fourcc(b'B', b'C', b'5', b'S'), 0, 0, 0, 0, 0),
            DxgiFormat::B5G6R5_UNORM => pf(PF_RGB, 0, 16, 0xf800, 0x07e0, 0x001f, 0),
            DxgiFormat::B5G5R5A1_UNORM => pf(PF_RGBA, 0, 16, 0x7c00, 0x03e0, 0x001f, 0x8000),
            DxgiFormat::B8G8R8A8_UNORM => pf(PF_RGBA, 0, 32, 0xff0000, 0xff00, 0xff, 0xff00_0000),
            DxgiFormat::B8G8R8X8_UNORM => pf(PF_RGB, 0, 32, 0xff0000, 0xff00, 0xff, 0),
            DxgiFormat::B4G4R4A4_UNORM => pf(PF_RGBA, 0, 16, 0x0f00, 0x00f0, 0x000f, 0xf000),
            DxgiFormat::YUY2 => pf(PF_FOURCC, fourcc(b'Y', b'U', b'Y', b'2'), 0, 0, 0, 0, 0),
            DxgiFormat::R32G32B32A32_FLOAT => pf(PF_FOURCC, 116, 0, 0, 0, 0, 0),
            DxgiFormat::R16G16B16A16_FLOAT => pf(PF_FOURCC, 113, 0, 0, 0, 0, 0),
            DxgiFormat::R16G16B16A16_UNORM => pf(PF_FOURCC, 36, 0, 0, 0, 0, 0),
            DxgiFormat::R16G16B16A16_SNORM => pf(PF_FOURCC, 110, 0, 0, 0, 0, 0),
            DxgiFormat::R32G32_FLOAT => pf(PF_FOURCC, 115, 0, 0, 0, 0, 0),
            DxgiFormat::R16G16_FLOAT => pf(PF_FOURCC, 112, 0, 0, 0, 0, 0),
            DxgiFormat::R32_FLOAT => pf(PF_FOURCC, 114, 0, 0, 0, 0, 0),
            DxgiFormat::R16_FLOAT => pf(PF_FOURCC, 111, 0, 0, 0, 0, 0),
            _ => PixelFormat::default(),
        }
    }

    fn is_mask(&self, r: u32, g: u32, b: u32, a: u32) -> bool {
        self.r == r && self.g == g && self.b == b && self.a == a
    }

    /// `DDS_PIXELFORMAT.GetDXGIFormat`.
    fn to_dxgi(self) -> DxgiFormat {
        if self.flags & PF_RGB != 0 {
            match self.bit_count {
                32 => {
                    if self.is_mask(0xff, 0xff00, 0xff0000, 0xff00_0000) {
                        return DxgiFormat::R8G8B8A8_UNORM;
                    }
                    if self.is_mask(0xff0000, 0xff00, 0xff, 0xff00_0000) {
                        return DxgiFormat::B8G8R8A8_UNORM;
                    }
                    if self.is_mask(0xff0000, 0xff00, 0xff, 0) {
                        return DxgiFormat::B8G8R8X8_UNORM;
                    }
                    if self.is_mask(0x3ff0_0000, 0x000f_fc00, 0x0000_03ff, 0xc000_0000) {
                        return DxgiFormat::R10G10B10A2_UNORM;
                    }
                    if self.is_mask(0xffff, 0xffff_0000, 0, 0) {
                        return DxgiFormat::R16G16_UNORM;
                    }
                    if self.is_mask(0xffff_ffff, 0, 0, 0) {
                        return DxgiFormat::R32_FLOAT;
                    }
                }
                16 => {
                    if self.is_mask(0x7c00, 0x03e0, 0x001f, 0x8000) {
                        return DxgiFormat::B5G5R5A1_UNORM;
                    }
                    if self.is_mask(0xf800, 0x07e0, 0x001f, 0) {
                        return DxgiFormat::B5G6R5_UNORM;
                    }
                    if self.is_mask(0x0f00, 0x00f0, 0x000f, 0xf000) {
                        return DxgiFormat::B4G4R4A4_UNORM;
                    }
                }
                _ => {}
            }
        } else if self.flags & PF_LUMINANCE != 0 {
            if self.bit_count == 8 && self.is_mask(0xff, 0, 0, 0) {
                return DxgiFormat::R8_UNORM;
            }
            if self.bit_count == 16 {
                if self.is_mask(0xffff, 0, 0, 0) {
                    return DxgiFormat::R16_UNORM;
                }
                if self.is_mask(0xff, 0, 0, 0xff00) {
                    return DxgiFormat::R8G8_UNORM;
                }
            }
        } else if self.flags & PF_ALPHA != 0 {
            if self.bit_count == 8 {
                return DxgiFormat::A8_UNORM;
            }
        } else if self.flags & PF_FOURCC != 0 {
            let cc = self.four_cc;
            let t = |a, b, c, d| cc == fourcc(a, b, c, d);
            if t(b'D', b'X', b'T', b'1') {
                return DxgiFormat::BC1_UNORM;
            }
            if t(b'D', b'X', b'T', b'3') || t(b'D', b'X', b'T', b'2') {
                return DxgiFormat::BC2_UNORM;
            }
            if t(b'D', b'X', b'T', b'5') || t(b'D', b'X', b'T', b'4') {
                return DxgiFormat::BC3_UNORM;
            }
            if t(b'A', b'T', b'I', b'1') || t(b'B', b'C', b'4', b'U') {
                return DxgiFormat::BC4_UNORM;
            }
            if t(b'B', b'C', b'4', b'S') {
                return DxgiFormat::BC4_SNORM;
            }
            if t(b'A', b'T', b'I', b'2') || t(b'B', b'C', b'5', b'U') {
                return DxgiFormat::BC5_UNORM;
            }
            if t(b'B', b'C', b'5', b'S') {
                return DxgiFormat::BC5_SNORM;
            }
            if t(b'R', b'G', b'B', b'G') {
                return DxgiFormat::R8G8_B8G8_UNORM;
            }
            if t(b'G', b'R', b'G', b'B') {
                return DxgiFormat::G8R8_G8B8_UNORM;
            }
            if t(b'Y', b'U', b'Y', b'2') {
                return DxgiFormat::YUY2;
            }
            match cc {
                36 => return DxgiFormat::R16G16B16A16_UNORM,
                110 => return DxgiFormat::R16G16B16A16_SNORM,
                111 => return DxgiFormat::R16_FLOAT,
                112 => return DxgiFormat::R16G16_FLOAT,
                113 => return DxgiFormat::R16G16B16A16_FLOAT,
                114 => return DxgiFormat::R32_FLOAT,
                115 => return DxgiFormat::R32G32_FLOAT,
                116 => return DxgiFormat::R32G32B32A32_FLOAT,
                _ => {}
            }
        }
        DxgiFormat::UNKNOWN
    }
}

/// Serialise `texture` as a DDS file (`DDSIO.GetDDSFile`).
///
/// Uses a legacy header for formats with a `DDSPF_*` definition (BC1-BC5, A8R8G8B8, A8, L8 ...) and a
/// DX10 header otherwise (BC7). Mip data is written packed; missing data is truncated like CodeWalker does.
pub fn to_dds(tex: &Texture) -> Result<Vec<u8>> {
    let dxgi = tex.format.to_dxgi();
    if dxgi == DxgiFormat::UNKNOWN {
        return Err(Error::unsupported(format!(
            "couldn't make DDS header for format {}",
            tex.format.name()
        )));
    }
    let width = tex.width as u32;
    let height = tex.height as u32;
    let levels = tex.levels as u32;
    let ddpf = PixelFormat::for_dxgi(dxgi);

    let mut flags = HEADER_FLAGS_TEXTURE;
    let mut caps = SURFACE_FLAGS_TEXTURE;
    let mut mip_count = 0;
    if levels > 0 {
        flags |= HEADER_FLAGS_MIPMAP;
        mip_count = levels;
        if levels > 1 {
            caps |= SURFACE_FLAGS_MIPMAP;
        }
    }
    let (row, slice) = compute_pitch(dxgi, width, height);
    let pitch_or_linear = if is_compressed(dxgi) {
        flags |= HEADER_FLAGS_LINEARSIZE;
        slice
    } else {
        flags |= HEADER_FLAGS_PITCH;
        row
    };

    let mut w = DataWriter::new();
    w.u32(DDS_MAGIC);
    w.u32(31 * 4);
    w.u32(flags);
    w.u32(height);
    w.u32(width);
    w.u32(pitch_or_linear);
    w.u32(1); // depth
    w.u32(mip_count);
    for _ in 0..11 {
        w.u32(0);
    }
    let use_dx10 = ddpf.size == 0;
    let hpf = if use_dx10 {
        pf(PF_FOURCC, fourcc(b'D', b'X', b'1', b'0'), 0, 0, 0, 0, 0)
    } else {
        ddpf
    };
    w.u32(hpf.size);
    w.u32(hpf.flags);
    w.u32(hpf.four_cc);
    w.u32(hpf.bit_count);
    w.u32(hpf.r);
    w.u32(hpf.g);
    w.u32(hpf.b);
    w.u32(hpf.a);
    w.u32(caps);
    w.u32(0); // caps2
    w.u32(0);
    w.u32(0);
    w.u32(0);
    if use_dx10 {
        w.u32(dxgi.0);
        w.u32(3); // TEX_DIMENSION_TEXTURE2D
        w.u32(0); // misc flag
        w.u32(1); // array size
        w.u32(0); // misc flags 2
    }

    for (off, len) in mip_layout(tex.format, width, height, levels) {
        let start = off.min(tex.data.len());
        let end = (off + len).min(tex.data.len());
        w.bytes(&tex.data[start..end]);
    }
    Ok(w.into_inner())
}

/// Parse a DDS file into a [`Texture`] (`DDSIO.GetTexture`): width/height/depth/levels/format/stride and
/// `data` (everything after the header) are set; name and all game specific fields are left default.
pub fn from_dds(bytes: &[u8]) -> Result<Texture> {
    let mut r = DataReader::new(bytes);
    if r.u32()? != DDS_MAGIC {
        return Err(Error::BadMagic {
            expected: "DDS ",
            found: bytes
                .get(..4)
                .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        });
    }
    let size = r.u32()?;
    let hflags = r.u32()?;
    let mut height = r.u32()?;
    let width = r.u32()?;
    let _pitch = r.u32()?;
    let mut depth = r.u32()?;
    let mut mip_count = r.u32()?;
    r.skip(11 * 4);
    let ppf = PixelFormat {
        size: r.u32()?,
        flags: r.u32()?,
        four_cc: r.u32()?,
        bit_count: r.u32()?,
        r: r.u32()?,
        g: r.u32()?,
        b: r.u32()?,
        a: r.u32()?,
    };
    let _caps = r.u32()?;
    let caps2 = r.u32()?;
    r.skip(3 * 4);
    if size != 31 * 4 || ppf.size != 32 {
        return Err(Error::invalid("invalid DDS header size"));
    }
    if mip_count == 0 {
        mip_count = 1;
    }

    let dxgi;
    if ppf.flags & PF_FOURCC != 0 && ppf.four_cc == fourcc(b'D', b'X', b'1', b'0') {
        dxgi = DxgiFormat(r.u32()?);
        let res_dim = r.u32()?;
        let misc = r.u32()?;
        let array_size = r.u32()?;
        let _misc2 = r.u32()?;
        if array_size == 0 {
            return Err(Error::unsupported("DDS array size 0"));
        }
        if bits_per_pixel(dxgi) == 0 {
            return Err(Error::unsupported(format!(
                "DXGI format {} is not supported",
                dxgi.0
            )));
        }
        match res_dim {
            2 => {
                height = 1;
                depth = 1;
            }
            3 => {
                if misc & 4 != 0 || array_size > 1 {
                    log::warn!(
                        "DDS cubemaps/arrays are not supported, only the first image is used"
                    );
                }
                depth = 1;
            }
            4 => {
                if hflags & HEADER_FLAGS_VOLUME == 0 {
                    return Err(Error::invalid("3D texture without volume flag"));
                }
            }
            _ => return Err(Error::invalid("unknown DDS resource dimension")),
        }
    } else {
        dxgi = ppf.to_dxgi();
        if dxgi == DxgiFormat::UNKNOWN {
            return Err(Error::unsupported("unknown DDS format"));
        }
        if hflags & HEADER_FLAGS_VOLUME == 0 {
            if caps2 & CUBEMAP != 0 {
                if caps2 & CUBEMAP_ALLFACES != CUBEMAP_ALLFACES {
                    return Err(Error::invalid("not all faces in DDS cubemap exist"));
                }
                log::warn!("DDS cubemaps are not supported, only the first face is used");
            }
            depth = 1;
        }
        if bits_per_pixel(dxgi) == 0 {
            return Err(Error::unsupported(format!(
                "DXGI format {} is not supported",
                dxgi.0
            )));
        }
    }

    if width > u16::MAX as u32
        || height > u16::MAX as u32
        || depth > u16::MAX as u32
        || mip_count > u8::MAX as u32
    {
        return Err(Error::invalid("DDS dimensions out of range"));
    }
    let (_, slice) = compute_pitch(dxgi, width, height);
    let stride = slice.checked_div(height).unwrap_or(0);
    let data = r.bytes(r.remaining())?.to_vec();

    let tex = Texture {
        base: TextureBase {
            width: width as u16,
            height: height as u16,
            depth: depth.max(1) as u16,
            levels: mip_count as u8,
            format: dxgi_to_texture_format(dxgi),
            stride: stride as u16,
            data,
            ..Default::default()
        },
    };
    Ok(tex)
}

type Bcn = fn(&[u8], usize, usize, &mut [u32]) -> std::result::Result<(), &'static str>;

/// Decode mip level `mip` of `tex` to RGBA8: `(width, height, pixels)` with 4 bytes per pixel (R,G,B,A).
///
/// Supports BC1/BC2/BC3/BC4/BC5/BC7, A8R8G8B8, X8R8G8B8, A8B8G8R8, A1R5G5B5, L8 (grey) and A8 (alpha shown
/// as grey, opaque, like CodeWalker). `mip` is clamped to the last level. BC5 yields (R,G,0,255)
/// as produced by the decoder library.
pub fn decode_rgba8(tex: &Texture, mip: usize) -> Result<(u32, u32, Vec<u8>)> {
    let layout = tex.mip_layout();
    if layout.is_empty() {
        return Err(Error::invalid("texture has no mip levels"));
    }
    let mip = mip.min(layout.len() - 1);
    let (off, len) = layout[mip];
    let w = tex.mip_width(mip);
    let h = tex.mip_height(mip);
    let end = off
        .checked_add(len)
        .ok_or_else(|| Error::invalid("mip size overflow"))?;
    let src = tex
        .data
        .get(off..end)
        .ok_or_else(|| Error::invalid("mipmap not in texture data"))?;
    let npx = (w as usize) * (h as usize);
    let mut out = vec![0u8; npx * 4];

    let bcn = |f: Bcn| -> Result<Vec<u8>> {
        let mut px = vec![0u32; npx];
        f(src, w as usize, h as usize, &mut px).map_err(Error::invalid)?;
        let mut o = Vec::with_capacity(npx * 4);
        for p in px {
            let [b, g, r, a] = p.to_le_bytes();
            o.extend_from_slice(&[r, g, b, a]);
        }
        Ok(o)
    };

    match tex.format {
        TextureFormat::Dxt1 => out = bcn(texture2ddecoder::decode_bc1)?,
        TextureFormat::Dxt3 => out = bcn(texture2ddecoder::decode_bc2)?,
        TextureFormat::Dxt5 => out = bcn(texture2ddecoder::decode_bc3)?,
        TextureFormat::Ati1 => out = bcn(texture2ddecoder::decode_bc4)?,
        TextureFormat::Ati2 => out = bcn(texture2ddecoder::decode_bc5)?,
        TextureFormat::Bc7 => out = bcn(texture2ddecoder::decode_bc7)?,
        TextureFormat::A8R8G8B8 | TextureFormat::X8R8G8B8 => {
            let opaque = tex.format == TextureFormat::X8R8G8B8;
            check_len(src, npx * 4)?;
            for (o, s) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<4>().0.iter())
            {
                o.copy_from_slice(&[s[2], s[1], s[0], if opaque { 255 } else { s[3] }]);
            }
        }
        TextureFormat::A8B8G8R8 => {
            check_len(src, npx * 4)?;
            out.copy_from_slice(&src[..npx * 4]);
        }
        TextureFormat::A1R5G5B5 => {
            check_len(src, npx * 2)?;
            let ex = |v: u16| ((v as u32 * 255 + 15) / 31) as u8;
            for (o, s) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<2>().0.iter())
            {
                let v = u16::from_le_bytes([s[0], s[1]]);
                o.copy_from_slice(&[
                    ex((v >> 10) & 31),
                    ex((v >> 5) & 31),
                    ex(v & 31),
                    if v & 0x8000 != 0 { 255 } else { 0 },
                ]);
            }
        }
        TextureFormat::L8 => {
            check_len(src, npx)?;
            for (o, &s) in out.as_chunks_mut::<4>().0.iter_mut().zip(src) {
                o.copy_from_slice(&[s, s, s, 255]);
            }
        }
        TextureFormat::A8 => {
            check_len(src, npx)?;
            for (o, &s) in out.as_chunks_mut::<4>().0.iter_mut().zip(src) {
                o.copy_from_slice(&[s, s, s, 255]);
            }
        }
        f => {
            return Err(Error::unsupported(format!(
                "cannot decode texture format {}",
                f.name()
            )));
        }
    }
    Ok((w, h, out))
}

fn check_len(src: &[u8], need: usize) -> Result<()> {
    if src.len() < need {
        Err(Error::Eof {
            offset: 0,
            needed: need,
            len: src.len(),
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::field_reassign_with_default)] // fields live on the deref target
    fn tex(format: TextureFormat, w: u16, h: u16, levels: u8, data: Vec<u8>) -> Texture {
        let mut t = Texture::default();
        t.width = w;
        t.height = h;
        t.levels = levels;
        t.format = format;
        t.data = data;
        t
    }

    #[test]
    fn pitch() {
        assert_eq!(compute_pitch(DxgiFormat::BC1_UNORM, 256, 256), (512, 32768));
        assert_eq!(compute_pitch(DxgiFormat::BC1_UNORM, 1, 1), (8, 8));
        assert_eq!(compute_pitch(DxgiFormat::BC7_UNORM, 8, 4), (32, 32));
        assert_eq!(compute_pitch(DxgiFormat::B8G8R8A8_UNORM, 5, 3), (20, 60));
        assert_eq!(compute_pitch(DxgiFormat::A8_UNORM, 5, 3), (5, 15));
        let l = mip_layout(TextureFormat::Dxt1, 8, 8, 4);
        assert_eq!(l, vec![(0, 32), (32, 8), (40, 8), (48, 8)]);
    }

    #[test]
    fn dds_roundtrip_bc1_mips() {
        // 8x8 DXT1 with 4 mips: 32 + 8 + 8 + 8 bytes
        let data: Vec<u8> = (0..56u8).collect();
        let t = tex(TextureFormat::Dxt1, 8, 8, 4, data.clone());
        let dds = to_dds(&t).unwrap();
        assert_eq!(&dds[..4], b"DDS ");
        assert_eq!(dds.len(), 128 + 56);
        // legacy header with DXT1 fourcc
        assert_eq!(&dds[84..88], b"DXT1");
        let back = from_dds(&dds).unwrap();
        assert_eq!(back.width, 8);
        assert_eq!(back.height, 8);
        assert_eq!(back.levels, 4);
        assert_eq!(back.depth, 1);
        assert_eq!(back.format, TextureFormat::Dxt1);
        assert_eq!(back.stride, 4); // 32 / 8: bytes per pixel row
        assert_eq!(back.data, data);
    }

    #[test]
    fn dds_roundtrip_bc7_uses_dx10() {
        let data = vec![7u8; 16];
        let t = tex(TextureFormat::Bc7, 4, 4, 1, data.clone());
        let dds = to_dds(&t).unwrap();
        assert_eq!(&dds[84..88], b"DX10");
        assert_eq!(dds.len(), 4 + 124 + 20 + 16);
        let back = from_dds(&dds).unwrap();
        assert_eq!(back.format, TextureFormat::Bc7);
        assert_eq!(back.data, data);
    }

    #[test]
    fn dds_roundtrip_uncompressed() {
        for f in [
            TextureFormat::A8R8G8B8,
            TextureFormat::A8B8G8R8,
            TextureFormat::L8,
            TextureFormat::A8,
            TextureFormat::A1R5G5B5,
        ] {
            let bpp = f.bytes_per_pixel() as usize;
            let data: Vec<u8> = (0..(2 * 2 * bpp) as u8).collect();
            let t = tex(f, 2, 2, 1, data.clone());
            let back = from_dds(&to_dds(&t).unwrap()).unwrap();
            assert_eq!(back.format, f, "{f:?}");
            assert_eq!(back.data, data);
        }
    }

    #[test]
    fn from_dds_rejects_garbage() {
        assert!(from_dds(b"not a dds file at all").is_err());
        assert!(from_dds(&[]).is_err());
    }

    #[test]
    fn decode_bc1_red_block() {
        // color0 = 0xF800 (pure red in 565), color1 = 0, indices all 0 -> every pixel = color0
        let t = tex(
            TextureFormat::Dxt1,
            4,
            4,
            1,
            vec![0x00, 0xF8, 0x00, 0x00, 0, 0, 0, 0],
        );
        let (w, h, px) = decode_rgba8(&t, 0).unwrap();
        assert_eq!((w, h), (4, 4));
        assert_eq!(px.len(), 64);
        for p in px.chunks(4) {
            assert_eq!(p, [255, 0, 0, 255]);
        }
    }

    #[test]
    fn decode_a8r8g8b8_pixel() {
        // one BGRA pixel: B=10 G=20 R=30 A=40
        let t = tex(TextureFormat::A8R8G8B8, 1, 1, 1, vec![10, 20, 30, 40]);
        let (w, h, px) = decode_rgba8(&t, 0).unwrap();
        assert_eq!((w, h), (1, 1));
        assert_eq!(px, vec![30, 20, 10, 40]);
    }

    #[test]
    fn decode_small_formats_and_mips() {
        let t = tex(TextureFormat::L8, 2, 2, 2, vec![1, 2, 3, 4, 9]);
        let (w, h, px) = decode_rgba8(&t, 1).unwrap();
        assert_eq!((w, h), (1, 1));
        assert_eq!(px, vec![9, 9, 9, 255]);
        // A1R5G5B5: 0xFC00 = A1, R=31
        let t = tex(TextureFormat::A1R5G5B5, 1, 1, 1, vec![0x00, 0xFC]);
        assert_eq!(decode_rgba8(&t, 0).unwrap().2, vec![255, 0, 0, 255]);
        // too little data is an error, not a panic
        let t = tex(TextureFormat::Dxt5, 8, 8, 1, vec![0; 16]);
        assert!(decode_rgba8(&t, 0).is_err());
    }
}
