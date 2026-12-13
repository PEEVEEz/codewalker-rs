//! Terrain heightmaps (`.hmap`, port of `HeightmapFile.cs`).
//!
//! The file is `HMAP` (big-endian on console/PC vanilla files, little-endian
//! if the first four bytes read as `0x484D4150` in little-endian order), a
//! header, optional per-row compression headers, and two height planes (max and
//! min heights, one byte per cell).

use cw_core::glam::Vec3;
use cw_core::{DataReader, Endian, Error, Result};

/// `'HMAP'`.
pub const HMAP_MAGIC: u32 = 0x484D_4150;

/// Per-row compression header (C# `CompHeader`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompHeader {
    /// First column stored for this row.
    pub start: u16,
    /// Number of columns stored.
    pub count: u16,
    /// Offset added to the column to find the data byte.
    pub data_offset: i32,
}

/// A loaded heightmap.
#[derive(Clone, Debug, Default)]
pub struct HeightmapFile {
    /// Endianness the file was stored in.
    pub big_endian: bool,
    pub magic: u32,
    pub version_major: u8,
    pub version_minor: u8,
    pub pad: u16,
    /// Non-zero if the planes are row-compressed.
    pub compressed: u32,
    /// Width in cells.
    pub width: u16,
    /// Height (rows).
    pub height: u16,
    /// World bounding box minimum.
    pub bb_min: Vec3,
    /// World bounding box maximum.
    pub bb_max: Vec3,
    /// Data length from the header.
    pub length: u32,
    /// Row headers (empty when uncompressed).
    pub comp_headers: Vec<CompHeader>,
    /// Maximum heights, `width * height`, row-major, row 0 = southmost (file order).
    pub max_heights: Vec<u8>,
    /// Minimum heights, same layout as `max_heights`.
    pub min_heights: Vec<u8>,
}

impl HeightmapFile {
    /// Parse a heightmap file.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        if data.len() < 4 {
            return Err(Error::Eof {
                offset: 0,
                needed: 4,
                len: data.len(),
            });
        }
        let le_magic = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        let endian = if le_magic == HMAP_MAGIC {
            Endian::Little
        } else {
            Endian::Big
        };
        let mut r = DataReader::with_endian(data, endian);

        let mut f = HeightmapFile {
            big_endian: endian == Endian::Big,
            magic: r.u32()?,
            version_major: r.u8()?,
            version_minor: r.u8()?,
            pad: r.u16()?,
            compressed: r.u32()?,
            width: r.u16()?,
            height: r.u16()?,
            bb_min: r.vec3()?,
            bb_max: r.vec3()?,
            length: r.u32()?,
            ..Default::default()
        };

        let (w, h) = (f.width as usize, f.height as usize);
        let mut dlen = f.length as i64;
        if f.compressed > 0 {
            for _ in 0..h {
                f.comp_headers.push(CompHeader {
                    start: r.u16()?,
                    count: r.u16()?,
                    data_offset: r.i32()?,
                });
            }
            dlen -= h as i64 * 8;
        }
        if dlen < 0 {
            return Err(Error::invalid(
                "heightmap data length smaller than its headers",
            ));
        }
        let d = r.bytes(dlen as usize)?;

        if f.compressed > 0 {
            f.max_heights = vec![0; w * h];
            f.min_heights = vec![0; w * h];
            let h2off = d.len() as i64 / 2;
            for (y, ch) in f.comp_headers.iter().enumerate() {
                for i in 0..ch.count as usize {
                    let x = ch.start as usize + i;
                    if x >= w {
                        return Err(Error::invalid("heightmap row exceeds width"));
                    }
                    let o = ch.data_offset as i64 + x as i64;
                    let (o1, o2) = (o, o + h2off);
                    if o1 < 0 || o2 < 0 || o1 as usize >= d.len() || o2 as usize >= d.len() {
                        return Err(Error::invalid("heightmap data offset out of range"));
                    }
                    f.max_heights[y * w + x] = d[o1 as usize];
                    f.min_heights[y * w + x] = d[o2 as usize];
                }
            }
        } else {
            f.max_heights = d.to_vec();
            f.min_heights = d.to_vec();
        }
        Ok(f)
    }

    /// Flip an image vertically (C# `InvertImage`).
    fn flipped(plane: &[u8], w: usize, h: usize) -> Vec<u8> {
        let mut out = vec![0u8; plane.len()];
        for y in 0..h {
            let (io, oo) = (y * w, (h - y - 1) * w);
            if io + w <= plane.len() && oo + w <= out.len() {
                out[oo..oo + w].copy_from_slice(&plane[io..io + w]);
            }
        }
        out
    }

    /// Max-height plane as a top-down grayscale image (`width * height` bytes,
    /// north at the top), the same orientation as C# `GetPGM`.
    pub fn to_grayscale(&self) -> Vec<u8> {
        Self::flipped(&self.max_heights, self.width as usize, self.height as usize)
    }

    /// Min-height plane as a top-down grayscale image.
    pub fn to_grayscale_min(&self) -> Vec<u8> {
        Self::flipped(&self.min_heights, self.width as usize, self.height as usize)
    }

    /// ASCII PGM (P2) of the max heights, as C# `GetPGM`.
    pub fn to_pgm(&self) -> String {
        if self.max_heights.is_empty() {
            return String::new();
        }
        let mut s = format!("P2\n{} {}\n255\n", self.width, self.height);
        for row in self.to_grayscale().chunks(self.width.max(1) as usize) {
            for v in row {
                s.push_str(&v.to_string());
                s.push(' ');
            }
            s.push('\n');
        }
        s
    }

    /// Height value of cell `(x, y)` in file order (max plane).
    pub fn max_at(&self, x: usize, y: usize) -> Option<u8> {
        if x < self.width as usize && y < self.height as usize {
            self.max_heights.get(y * self.width as usize + x).copied()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;

    /// 4x2 compressed map. Row0 covers x=1..3 (2 cells), row1 covers x=0..1 (1 cell).
    fn build(endian: Endian) -> Vec<u8> {
        let mut w = DataWriter::with_endian(endian);
        w.u32(HMAP_MAGIC);
        w.u8(1);
        w.u8(1);
        w.u16(0);
        w.u32(1);
        w.u16(4);
        w.u16(2);
        for v in [0.0f32, 0.0, 0.0, 4.0, 4.0, 255.0] {
            w.f32(v);
        }
        // data: max plane [10,20,30] min plane [1,2,3]; row0 offset so that x=1 -> idx0 => offset -1
        // row1 starts at idx 2, x=0 => offset 2
        w.u32(16 + 6);
        // headers
        w.u16(1);
        w.u16(2);
        w.i32(-1);
        w.u16(0);
        w.u16(1);
        w.i32(2);
        w.bytes(&[10, 20, 30, 1, 2, 3]);
        w.into_inner()
    }

    fn check(f: &HeightmapFile) {
        assert_eq!((f.width, f.height), (4, 2));
        assert_eq!(f.bb_max, Vec3::new(4.0, 4.0, 255.0));
        assert_eq!(f.max_heights, vec![0, 10, 20, 0, 30, 0, 0, 0]);
        assert_eq!(f.min_heights, vec![0, 1, 2, 0, 3, 0, 0, 0]);
        assert_eq!(f.max_at(2, 0), Some(20));
        assert_eq!(f.max_at(4, 0), None);
        // top-down image: row 1 first
        assert_eq!(f.to_grayscale(), vec![30, 0, 0, 0, 0, 10, 20, 0]);
        assert!(f.to_pgm().starts_with("P2\n4 2\n255\n30 0 0 0 \n"));
    }

    #[test]
    fn big_endian() {
        let f = HeightmapFile::from_bytes(&build(Endian::Big)).unwrap();
        assert!(f.big_endian);
        check(&f);
    }

    #[test]
    fn little_endian() {
        let f = HeightmapFile::from_bytes(&build(Endian::Little)).unwrap();
        assert!(!f.big_endian);
        check(&f);
    }

    #[test]
    fn bad_data() {
        let b = build(Endian::Big);
        assert!(HeightmapFile::from_bytes(&b[..b.len() - 2]).is_err());
        assert!(HeightmapFile::from_bytes(&[1, 2]).is_err());
    }
}
