//! Water maps (`water.xml`'s binary sibling `waterheight.dat`, port of `WatermapFile.cs`).
//!
//! Big-endian `WMAP` file: a coarse grid whose cells reference rivers, lakes
//! and pools (water quads with flow vectors and colours).

use cw_core::glam::{Vec3, Vec4};
use cw_core::{DataReader, Endian, Error, Result};

/// `'WMAP'`.
pub const WMAP_MAGIC: u32 = 0x574D_4150;

/// Upper bound for `width * height` accepted while parsing.
const MAX_GRID_CELLS: usize = 1 << 26;

/// Per-row compression header (C# `CompHeader`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompHeader {
    /// First grid column of this row.
    pub start: u8,
    /// Number of grid cells stored for this row.
    pub count: u8,
    /// Offset of the row in `comp_watermap_inds`.
    pub offset: u16,
}

/// Kind of water item referenced by a grid cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WaterItemType {
    #[default]
    None = 0,
    River = 1,
    Lake = 2,
    Pool = 3,
}

impl WaterItemType {
    fn from_bits(v: u16) -> Self {
        match v & 3 {
            1 => Self::River,
            2 => Self::Lake,
            3 => Self::Pool,
            _ => Self::None,
        }
    }
}

/// Packed reference to a water item (C# `WaterItemRef`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaterItemRef {
    /// Raw packed value.
    pub raw_value: u16,
}

impl WaterItemRef {
    /// Highest bit: last reference of the list.
    pub fn end_of_list(self) -> bool {
        (self.raw_value >> 15) & 1 == 1
    }
    /// Item type (bits 13-14).
    pub fn ty(self) -> WaterItemType {
        WaterItemType::from_bits(self.raw_value >> 13)
    }
    /// Index into the river/lake/pool array.
    pub fn item_index(self) -> usize {
        match self.ty() {
            WaterItemType::River | WaterItemType::Lake => ((self.raw_value >> 7) & 0x3F) as usize,
            _ => (self.raw_value & 0x7FF) as usize,
        }
    }
    /// Index into the item's flow vectors (rivers and lakes only, else 0).
    pub fn vector_index(self) -> usize {
        match self.ty() {
            WaterItemType::River | WaterItemType::Lake => (self.raw_value & 0x7F) as usize,
            _ => 0,
        }
    }
}

/// A river, lake or pool (C# `WaterItem`/`WaterFlow`/`WaterPool`).
#[derive(Clone, Debug, Default)]
pub struct WaterItem {
    pub ty: WaterItemType,
    pub position: Vec3,
    pub unk04: u32,
    pub size: Vec3,
    pub unk09: u32,
    /// Number of flow vectors (rivers/lakes).
    pub vector_count: u8,
    pub unk11: u8,
    /// Offset into the river/lake vector array.
    pub vector_offset: u16,
    pub unk13: u32,
    pub unk14: u32,
    pub unk15: u32,
    /// Flow vectors of this item.
    pub vectors: Vec<Vec4>,
    /// Colour as RGBA bytes.
    pub colour: [u8; 4],
}

impl WaterItem {
    /// Common header: position, unk04, size, unk09 (32 bytes).
    fn read_base(r: &mut DataReader<'_>, ty: WaterItemType) -> Result<Self> {
        Ok(WaterItem {
            ty,
            position: r.vec3()?,
            unk04: r.u32()?,
            size: r.vec3()?,
            unk09: r.u32()?,
            ..Default::default()
        })
    }
}

/// A loaded watermap.
#[derive(Clone, Debug, Default)]
pub struct WatermapFile {
    pub magic: u32,
    pub version: u32,
    pub data_length: u32,
    /// Top-left X of the grid.
    pub corner_x: f32,
    /// Top-left Y of the grid.
    pub corner_y: f32,
    /// Tile size X.
    pub tile_x: f32,
    /// Tile size Y.
    pub tile_y: f32,
    /// Grid width.
    pub width: u16,
    /// Grid height.
    pub height: u16,
    pub watermap_inds_count: u32,
    pub watermap_refs_count: u32,
    pub river_vecs_count: u16,
    pub river_count: u16,
    pub lake_vecs_count: u16,
    pub lake_count: u16,
    pub pool_count: u16,
    pub colours_offset: u16,
    pub unks1: [u8; 8],
    pub comp_headers: Vec<CompHeader>,
    /// Indices into `comp_watermap_refs` (negative = no water).
    pub comp_watermap_inds: Vec<i16>,
    pub comp_watermap_refs: Vec<WaterItemRef>,
    pub zeros1: Vec<u8>,
    pub river_vecs: Vec<Vec4>,
    pub rivers: Vec<WaterItem>,
    pub lake_vecs: Vec<Vec4>,
    pub lakes: Vec<WaterItem>,
    pub pools: Vec<WaterItem>,
    /// RGBA colours (rivers, then lakes, then pools).
    pub colours: Vec<[u8; 4]>,
    pub colour_count: u32,
    /// Expanded grid (`width * height`) of indices into `comp_watermap_refs` (-1 if none).
    pub grid_watermap_inds: Vec<i16>,
    /// Expanded grid of reference lists (empty if none).
    pub grid_watermap_refs: Vec<Vec<WaterItemRef>>,
}

fn need(r: &DataReader<'_>, count: usize, size: usize) -> Result<()> {
    if count.saturating_mul(size) > r.remaining() {
        return Err(Error::invalid("watermap count exceeds file size"));
    }
    Ok(())
}

impl WatermapFile {
    /// Parse a big-endian watermap file.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut r = DataReader::with_endian(data, Endian::Big);
        let mut f = WatermapFile {
            magic: r.u32()?,
            version: r.u32()?,
            data_length: r.u32()?,
            corner_x: r.f32()?,
            corner_y: r.f32()?,
            tile_x: r.f32()?,
            tile_y: r.f32()?,
            width: r.u16()?,
            height: r.u16()?,
            watermap_inds_count: r.u32()?,
            watermap_refs_count: r.u32()?,
            river_vecs_count: r.u16()?,
            river_count: r.u16()?,
            lake_vecs_count: r.u16()?,
            lake_count: r.u16()?,
            pool_count: r.u16()?,
            colours_offset: r.u16()?,
            unks1: r.array()?,
            ..Default::default()
        };
        if f.magic != WMAP_MAGIC {
            return Err(Error::BadMagic {
                expected: "WMAP",
                found: f.magic,
            });
        }
        let (w, h) = (f.width as usize, f.height as usize);
        if w * h > MAX_GRID_CELLS {
            return Err(Error::invalid("watermap grid too large"));
        }

        let shortslen =
            (f.watermap_inds_count as usize + f.watermap_refs_count as usize) * 2 + h * 4;
        let padcount = (16 - shortslen % 16) % 16;

        need(&r, h, 4)?;
        for _ in 0..h {
            f.comp_headers.push(CompHeader {
                start: r.u8()?,
                count: r.u8()?,
                offset: r.u16()?,
            });
        }
        need(&r, f.watermap_inds_count as usize, 2)?;
        for _ in 0..f.watermap_inds_count {
            f.comp_watermap_inds.push(r.i16()?);
        }
        need(&r, f.watermap_refs_count as usize, 2)?;
        for _ in 0..f.watermap_refs_count {
            f.comp_watermap_refs.push(WaterItemRef {
                raw_value: r.u16()?,
            });
        }
        f.zeros1 = r.bytes(padcount)?.to_vec();

        for _ in 0..f.river_vecs_count {
            f.river_vecs.push(r.vec4()?);
        }
        for _ in 0..f.river_count {
            f.rivers.push(Self::read_flow(
                &mut r,
                WaterItemType::River,
                &f.river_vecs,
            )?);
        }
        for _ in 0..f.lake_vecs_count {
            f.lake_vecs.push(r.vec4()?);
        }
        for _ in 0..f.lake_count {
            f.lakes
                .push(Self::read_flow(&mut r, WaterItemType::Lake, &f.lake_vecs)?);
        }
        for _ in 0..f.pool_count {
            f.pools.push(Self::read_pool(&mut r)?);
        }

        f.colour_count = f.river_count as u32 + f.lake_count as u32 + f.pool_count as u32;
        for _ in 0..f.colour_count {
            // Color.FromAbgr: R in the low byte, A in the high byte.
            let v = r.u32()?;
            f.colours
                .push([v as u8, (v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8]);
        }
        for (item, colour) in f
            .rivers
            .iter_mut()
            .chain(f.lakes.iter_mut())
            .chain(f.pools.iter_mut())
            .zip(f.colours.iter())
        {
            item.colour = *colour;
        }

        // Expand the compressed grid.
        // C# leaves uncovered cells at 0 (ambiguous with index 0); we use -1 = no water.
        f.grid_watermap_inds = vec![-1; w * h];
        f.grid_watermap_refs = vec![Vec::new(); w * h];
        for (y, ch) in f.comp_headers.iter().enumerate() {
            for i in 0..ch.count as usize {
                let x = ch.start as usize + i;
                let n = *f
                    .comp_watermap_inds
                    .get(ch.offset as usize + i)
                    .ok_or_else(|| Error::invalid("watermap index out of range"))?;
                if x >= w {
                    log::warn!("watermap: cell x {x} outside width {w}");
                    continue;
                }
                let o = y * w + x;
                f.grid_watermap_inds[o] = n;
                if n >= 0 {
                    let mut list = Vec::new();
                    let mut cn = n as usize;
                    loop {
                        let Some(&rf) = f.comp_watermap_refs.get(cn) else {
                            return Err(Error::invalid("watermap reference list not terminated"));
                        };
                        list.push(rf);
                        if rf.end_of_list() {
                            break;
                        }
                        cn += 1;
                    }
                    f.grid_watermap_refs[o] = list;
                }
            }
        }
        Ok(f)
    }

    fn read_flow(r: &mut DataReader<'_>, ty: WaterItemType, vecs: &[Vec4]) -> Result<WaterItem> {
        let mut it = WaterItem::read_base(r, ty)?;
        it.vector_count = r.u8()?;
        it.unk11 = r.u8()?;
        it.vector_offset = r.u16()?;
        it.unk13 = r.u32()?;
        it.unk14 = r.u32()?;
        it.unk15 = r.u32()?;
        let start = it.vector_offset as usize;
        let end = start + it.vector_count as usize;
        it.vectors = vecs
            .get(start..end)
            .ok_or_else(|| Error::invalid("water flow vectors out of range"))?
            .to_vec();
        Ok(it)
    }

    fn read_pool(r: &mut DataReader<'_>) -> Result<WaterItem> {
        WaterItem::read_base(r, WaterItemType::Pool)
    }

    /// The river/lake/pool a reference points to.
    pub fn item(&self, r: WaterItemRef) -> Option<&WaterItem> {
        let i = r.item_index();
        match r.ty() {
            WaterItemType::River => self.rivers.get(i),
            WaterItemType::Lake => self.lakes.get(i),
            WaterItemType::Pool => self.pools.get(i),
            WaterItemType::None => None,
        }
    }

    /// Flow vector a reference points to (`Vec4::ZERO` if unavailable).
    pub fn vector(&self, r: WaterItemRef) -> Vec4 {
        self.item(r)
            .and_then(|it| it.vectors.get(r.vector_index()))
            .copied()
            .unwrap_or(Vec4::ZERO)
    }

    /// Grayscale water mask, `width * height` bytes in file order: 255 where a
    /// grid cell references water, 0 elsewhere.
    pub fn to_grayscale(&self) -> Vec<u8> {
        self.grid_watermap_inds
            .iter()
            .map(|&n| if n >= 0 { 255 } else { 0 })
            .collect()
    }

    /// ASCII PGM (P2, max 65535) of the grid indices, as C# `GetPGM`.
    pub fn to_pgm(&self) -> String {
        if self.grid_watermap_inds.is_empty() {
            return String::new();
        }
        let mut s = format!("P2\n{} {}\n65535\n", self.width, self.height);
        for row in self.grid_watermap_inds.chunks(self.width.max(1) as usize) {
            for v in row {
                s.push_str(&v.to_string());
                s.push(' ');
            }
            s.push('\n');
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;

    fn w_item(w: &mut DataWriter, pos: Vec3, size: Vec3) {
        w.vec3(pos);
        w.u32(0);
        w.vec3(size);
        w.u32(0);
    }

    /// 3x2 grid, one river (2 vectors), one pool. Row0: x=1,2 -> [river v1 (end)], none. Row1: x=0 -> pool.
    fn build() -> Vec<u8> {
        let mut w = DataWriter::with_endian(Endian::Big);
        w.u32(WMAP_MAGIC);
        w.u32(100);
        w.u32(0);
        for v in [-100.0f32, 200.0, 50.0, 50.0] {
            w.f32(v);
        }
        w.u16(3);
        w.u16(2);
        w.u32(3); // inds
        w.u32(2); // refs
        w.u16(2); // river vecs
        w.u16(1); // rivers
        w.u16(0); // lake vecs
        w.u16(0); // lakes
        w.u16(1); // pools
        w.u16(0);
        w.bytes(&[0; 8]);
        // comp headers
        w.u8(1);
        w.u8(2);
        w.u16(0);
        w.u8(0);
        w.u8(1);
        w.u16(2);
        // inds: row0: [0, -1], row1: [1]
        w.i16(0);
        w.i16(-1);
        w.i16(1);
        // refs: river idx0 vec1 end; pool idx0 end
        w.u16((1 << 15) | (1 << 13) | 1);
        w.u16((1 << 15) | (3 << 13));
        let shortslen = (3 + 2) * 2 + 2 * 4;
        for _ in 0..(16 - shortslen % 16) % 16 {
            w.u8(0);
        }
        w.vec4(Vec4::new(1.0, 0.0, 0.0, 0.0));
        w.vec4(Vec4::new(0.0, 1.0, 0.0, 0.0));
        // river
        w_item(&mut w, Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0));
        w.u8(2);
        w.u8(0);
        w.u16(0);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        // pool
        w_item(&mut w, Vec3::new(7.0, 8.0, 9.0), Vec3::new(1.0, 1.0, 1.0));
        // colours
        w.u32(0xFF00_00FF); // A=255,B=0,G=0,R=255
        w.u32(0x8000_FF00);
        w.into_inner()
    }

    #[test]
    fn parse_and_expand() {
        let f = WatermapFile::from_bytes(&build()).unwrap();
        assert_eq!((f.width, f.height), (3, 2));
        assert_eq!(f.corner_x, -100.0);
        assert_eq!(f.rivers.len(), 1);
        assert_eq!(f.rivers[0].vectors.len(), 2);
        assert_eq!(f.rivers[0].size, Vec3::new(4.0, 5.0, 6.0));
        assert_eq!(f.pools[0].position, Vec3::new(7.0, 8.0, 9.0));
        assert_eq!(f.rivers[0].colour, [255, 0, 0, 255]);
        assert_eq!(f.pools[0].colour, [0, 255, 0, 128]);
        assert_eq!(f.grid_watermap_inds, vec![-1, 0, -1, 1, -1, -1]);
        // Row 0, x=1 -> index 0; x=2 -> index -1 ; row1 x=0 -> index 1
        assert_eq!(f.grid_watermap_inds[1], 0);
        assert_eq!(f.grid_watermap_inds[2], -1);
        assert_eq!(f.grid_watermap_inds[3], 1);
        let r = f.grid_watermap_refs[1][0];
        assert_eq!(r.ty(), WaterItemType::River);
        assert_eq!(r.vector_index(), 1);
        assert_eq!(f.vector(r), Vec4::new(0.0, 1.0, 0.0, 0.0));
        let p = f.grid_watermap_refs[3][0];
        assert_eq!(f.item(p).unwrap().ty, WaterItemType::Pool);
        assert_eq!(f.to_grayscale(), vec![0, 255, 0, 255, 0, 0]);
        assert!(f.to_pgm().starts_with("P2\n3 2\n65535\n"));
    }

    #[test]
    fn bad_input() {
        let b = build();
        assert!(WatermapFile::from_bytes(&b[..b.len() - 3]).is_err());
        let mut bad = b.clone();
        bad[0] = 0;
        assert!(WatermapFile::from_bytes(&bad).is_err());
    }
}
