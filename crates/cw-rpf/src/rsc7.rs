//! RSC7 resource headers and raw DEFLATE helpers.

use std::io::Read;

use cw_core::{Error, RawResource, Result};
use flate2::read::DeflateDecoder;

use crate::flags::RpfResourcePageFlags;

/// `RSC7` magic as little endian u32.
pub const RSC7_MAGIC: u32 = 0x3743_5352;

/// Inflate a raw DEFLATE stream (`DeflateStream` in .NET). `size_hint` pre-sizes the output.
pub fn inflate(data: &[u8], size_hint: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(size_hint.min(1 << 30));
    DeflateDecoder::new(data)
        .read_to_end(&mut out)
        .map_err(|e| Error::invalid(format!("could not decompress: {e}")))?;
    Ok(out)
}

/// Build a 16 byte RSC7 header (`ResourceBuilder.AddResourceHeader`).
pub fn rsc7_header(version: u32, system_flags: u32, graphics_flags: u32) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[0..4].copy_from_slice(&RSC7_MAGIC.to_le_bytes());
    h[4..8].copy_from_slice(&version.to_le_bytes());
    h[8..12].copy_from_slice(&system_flags.to_le_bytes());
    h[12..16].copy_from_slice(&graphics_flags.to_le_bytes());
    h
}

/// Parsed RSC7 header of a loose resource file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rsc7Header {
    /// Resource version stored in the header.
    pub version: u32,
    /// System segment flags.
    pub system_flags: RpfResourcePageFlags,
    /// Graphics segment flags.
    pub graphics_flags: RpfResourcePageFlags,
}

/// Parse the first 16 bytes of a loose resource file.
pub fn read_rsc7_header(bytes: &[u8]) -> Result<Rsc7Header> {
    if bytes.len() < 16 {
        return Err(Error::Eof {
            offset: 0,
            needed: 16,
            len: bytes.len(),
        });
    }
    let u = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    if u(0) != RSC7_MAGIC {
        return Err(Error::BadMagic {
            expected: "RSC7",
            found: u(0),
        });
    }
    Ok(Rsc7Header {
        version: u(4),
        system_flags: RpfResourcePageFlags(u(8)),
        graphics_flags: RpfResourcePageFlags(u(12)),
    })
}

/// True if `bytes` start with an RSC7 header.
pub fn has_rsc7_header(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == RSC7_MAGIC
}

/// Parse a loose resource file (OpenIV format: RSC7 header followed by the deflated data) into a
/// [`RawResource`] split into system and graphics segments by the header's page flags
/// (`RpfFile.CreateResourceFileEntry` + `ResourceBuilder.Decompress`).
pub fn parse_rsc7(bytes: &[u8]) -> Result<RawResource> {
    let h = read_rsc7_header(bytes)?;
    let data = inflate(
        &bytes[16..],
        h.system_flags.size() as usize + h.graphics_flags.size() as usize,
    )?;
    Ok(RawResource::from_combined(
        h.version,
        data,
        h.system_flags.size() as usize,
    ))
}

/// Build a loose resource file from segment data: header + deflated(system + graphics).
/// Useful for tests and tools; the page flags must describe the segment sizes.
pub fn build_rsc7(
    version: u32,
    system_flags: u32,
    graphics_flags: u32,
    system: &[u8],
    graphics: &[u8],
) -> Result<Vec<u8>> {
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(system)?;
    enc.write_all(graphics)?;
    let body = enc.finish()?;
    let mut out = rsc7_header(version, system_flags, graphics_flags).to_vec();
    out.extend_from_slice(&body);
    Ok(out)
}
