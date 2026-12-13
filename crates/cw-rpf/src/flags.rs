//! Resource page flags (`RpfResourcePageFlags`) and the size computation from them.

/// One page of a resource (`RpfResourcePage`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RpfResourcePage {
    /// Page size in bytes.
    pub size: u32,
    /// Offset of the page inside the segment.
    pub offset: u32,
}

/// The 32 bit system / graphics flags of a resource entry or RSC7 header.
///
/// Layout (LSB first): `ss` 4 bits (base shift), `s8` 1 bit, `s7` 2 bits, `s6` 4 bits,
/// `s5` 6 bits, `s4` 7 bits, `s3`, `s2`, `s1`, `s0` 1 bit each, version in the top 4 bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RpfResourcePageFlags(pub u32);

impl RpfResourcePageFlags {
    /// Build from page counts (`[x256, x128, x64, x32, x16, x8, x4, x2, x1]` order of the
    /// C# `PageCounts` array) and the base shift.
    pub fn from_page_counts(page_counts: [u32; 9], base_shift: u32) -> Self {
        let mut v = base_shift & 0xF;
        v += (page_counts[0] & 0x1) << 4;
        v += (page_counts[1] & 0x3) << 5;
        v += (page_counts[2] & 0xF) << 7;
        v += (page_counts[3] & 0x3F) << 11;
        v += (page_counts[4] & 0x7F) << 17;
        v += (page_counts[5] & 0x1) << 24;
        v += (page_counts[6] & 0x1) << 25;
        v += (page_counts[7] & 0x1) << 26;
        v += (page_counts[8] & 0x1) << 27;
        Self(v)
    }

    /// Raw flag value.
    pub fn value(self) -> u32 {
        self.0
    }

    /// Top 4 bits: this segment's part of the resource version.
    pub fn type_val(self) -> u32 {
        (self.0 >> 28) & 0xF
    }

    /// Low 4 bits: shift applied to the 0x200 base page size.
    pub fn base_shift(self) -> u32 {
        self.0 & 0xF
    }

    /// Smallest page size: `0x200 << base_shift`.
    pub fn base_size(self) -> u32 {
        0x200u32 << self.base_shift()
    }

    /// Page sizes for each page class (`BaseSizes`): base << 8 down to base << 0.
    pub fn base_sizes(self) -> [u32; 9] {
        let b = self.base_size();
        [
            b << 8,
            b << 7,
            b << 6,
            b << 5,
            b << 4,
            b << 3,
            b << 2,
            b << 1,
            b,
        ]
    }

    /// Number of pages in each class (`PageCounts`).
    pub fn page_counts(self) -> [u32; 9] {
        let v = self.0;
        [
            (v >> 4) & 0x1,
            (v >> 5) & 0x3,
            (v >> 7) & 0xF,
            (v >> 11) & 0x3F,
            (v >> 17) & 0x7F,
            (v >> 24) & 0x1,
            (v >> 25) & 0x1,
            (v >> 26) & 0x1,
            (v >> 27) & 0x1,
        ]
    }

    /// Total bytes in each page class (`PageSizes`).
    pub fn page_sizes(self) -> [u32; 9] {
        let c = self.page_counts();
        let b = self.base_sizes();
        std::array::from_fn(|i| b[i].wrapping_mul(c[i]))
    }

    /// Total number of pages (`Count`).
    pub fn count(self) -> u32 {
        self.page_counts().iter().sum()
    }

    /// All pages with their offsets (`Pages`).
    pub fn pages(self) -> Vec<RpfResourcePage> {
        let counts = self.page_counts();
        let sizes = self.base_sizes();
        let mut pages = Vec::with_capacity(self.count() as usize);
        let mut o = 0u32;
        for (c, s) in counts.iter().zip(sizes) {
            for _ in 0..*c {
                pages.push(RpfResourcePage { size: s, offset: o });
                o = o.wrapping_add(s);
            }
        }
        pages
    }

    /// Total size in bytes (`Size`, same formula as `RpfResourceFileEntry.GetSizeFromFlags`).
    pub fn size(self) -> u32 {
        get_size_from_flags(self.0)
    }
}

impl From<u32> for RpfResourcePageFlags {
    fn from(v: u32) -> Self {
        Self(v)
    }
}

impl From<RpfResourcePageFlags> for u32 {
    fn from(f: RpfResourcePageFlags) -> u32 {
        f.0
    }
}

/// `RpfResourceFileEntry.GetSizeFromFlags` (dexyfex's simplified version), in `u32` wrapping arithmetic.
pub fn get_size_from_flags(flags: u32) -> u32 {
    let s0 = (flags >> 27) & 0x1;
    let s1 = ((flags >> 26) & 0x1) << 1;
    let s2 = ((flags >> 25) & 0x1) << 2;
    let s3 = ((flags >> 24) & 0x1) << 3;
    let s4 = ((flags >> 17) & 0x7F) << 4;
    let s5 = ((flags >> 11) & 0x3F) << 5;
    let s6 = ((flags >> 7) & 0xF) << 6;
    let s7 = ((flags >> 5) & 0x3) << 7;
    let s8 = ((flags >> 4) & 0x1) << 8;
    let ss = flags & 0xF;
    let base_size = 0x200u32 << ss;
    base_size.wrapping_mul(s0 + s1 + s2 + s3 + s4 + s5 + s6 + s7 + s8)
}

/// `RpfResourceFileEntry.GetFlagsFromSize` (WIP in CodeWalker, ported as is, including its quirks).
pub fn get_flags_from_size(size: i32, version: u32) -> u32 {
    let origsize = size;
    let mut size = size;
    let mut remainder = size & 0x1FF;
    let mut blocksize: i32 = 0x200;
    if remainder != 0 {
        size = (size - remainder) + blocksize;
    }
    let mut blockcount = (size as u32) >> 9;
    let mut ss: u32 = 0;
    while blockcount > 1024 {
        ss += 1;
        blockcount >>= 1;
    }
    if ss > 0 {
        size = origsize;
        blocksize <<= ss;
        remainder = size & blocksize;
        if remainder != 0 {
            size = (size - remainder) + blocksize;
        }
    }
    let _ = size;

    let s0 = blockcount & 0x1;
    let s1 = (blockcount >> 1) & 0x1;
    let s2 = (blockcount >> 2) & 0x1;
    let s3 = (blockcount >> 3) & 0x1;
    let s4 = (blockcount >> 4) & 0x7F;

    let mut f = 0u32;
    f |= (version & 0xF) << 28;
    f |= s0 << 27;
    f |= s1 << 26;
    f |= s2 << 25;
    f |= s3 << 24;
    f |= s4 << 17;
    f |= ss & 0xF;
    f
}

/// `RpfResourceFileEntry.GetFlagsFromBlocks`.
pub fn get_flags_from_blocks(block_count: u32, block_size: u32, version: u32) -> u32 {
    let mut ss = 0u32;
    let mut bst = block_size;
    if block_count > 0 {
        while bst > 0x200 {
            ss += 1;
            bst >>= 1;
        }
    }
    let s0 = block_count & 0x1;
    let s1 = (block_count >> 1) & 0x1;
    let s2 = (block_count >> 2) & 0x1;
    let s3 = (block_count >> 3) & 0x1;
    let s4 = (block_count >> 4) & 0x7F;
    let mut f = 0u32;
    f |= (version & 0xF) << 28;
    f |= s0 << 27;
    f |= s1 << 26;
    f |= s2 << 25;
    f |= s3 << 24;
    f |= s4 << 17;
    f |= ss & 0xF;
    f
}

/// `RpfResourceFileEntry.GetVersionFromFlags`: `(systemVersion << 4) + graphicsVersion`.
pub fn get_version_from_flags(sys_flags: u32, gfx_flags: u32) -> u32 {
    (((sys_flags >> 28) & 0xF) << 4) + ((gfx_flags >> 28) & 0xF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_from_csharp_examples() {
        // size:8192, ss:0, s4:1 (ytd)
        assert_eq!(get_size_from_flags(1 << 17), 8192);
        // size:16384, ss:0, s5:1
        assert_eq!(get_size_from_flags(1 << 11), 16384);
        // size:24576, ss:0, s4:1, s5:1
        assert_eq!(get_size_from_flags((1 << 17) | (1 << 11)), 24576);
        // size:237568, ss:0, s4:5, s7:1, s8:1  -> (80 + 128 + 256) * 512
        assert_eq!(
            get_size_from_flags((5 << 17) | (1 << 5) | (1 << 4)),
            237_568
        );
        // size:262144, ss:1, s8:1 -> 256 * 1024
        assert_eq!(get_size_from_flags((1 << 4) | 1), 262_144);
        // size:663552, ss:1, s3:1, s4:12, s6:1, s7:3 -> (8 + 192 + 64 + 384) * 1024
        assert_eq!(
            get_size_from_flags((1 << 24) | (12 << 17) | (1 << 7) | (3 << 5) | 1),
            663_552
        );
        // size:1695744, ss:2, s2:1, s3:1, s4:5, s5:3, s7:3, s8:1 -> (4+8+80+96+384+256)*2048
        let f = (1 << 25) | (1 << 24) | (5 << 17) | (3 << 11) | (3 << 5) | (1 << 4) | 2;
        assert_eq!(get_size_from_flags(f), 1_695_744);
        // top nibble (version) is ignored
        assert_eq!(get_size_from_flags(0xA000_0000 | (1 << 17)), 8192);
        assert_eq!(get_size_from_flags(0), 0);
    }

    #[test]
    fn pages_match_size() {
        let f = RpfResourcePageFlags((1 << 24) | (12 << 17) | (1 << 7) | (3 << 5) | 1);
        assert_eq!(f.size(), 663_552);
        assert_eq!(f.base_size(), 1024);
        assert_eq!(f.count(), 1 + 12 + 1 + 3);
        let pages = f.pages();
        assert_eq!(pages.len(), 17);
        let total: u32 = pages.iter().map(|p| p.size).sum();
        assert_eq!(total, f.size());
        assert_eq!(
            pages.iter().map(|p| p.size as u64).sum::<u64>(),
            f.page_sizes().iter().map(|&s| s as u64).sum::<u64>()
        );
        // offsets are cumulative
        assert_eq!(pages[0].offset, 0);
        assert_eq!(pages[1].offset, pages[0].size);
        // roundtrip through from_page_counts
        let g = RpfResourcePageFlags::from_page_counts(f.page_counts(), f.base_shift());
        assert_eq!(g.0, f.0 & 0x0FFF_FFFF);
    }

    #[test]
    fn flags_from_size() {
        // 8192 bytes = 16 blocks of 0x200 -> s4 = 1, no shift; version 5 in the top nibble.
        let f = get_flags_from_size(8192, 5);
        assert_eq!(f, (5 << 28) | (1 << 17));
        assert_eq!(get_size_from_flags(f), 8192);
        // 0x200 + 1 rounds up to 2 blocks -> s1
        let f = get_flags_from_size(0x201, 0);
        assert_eq!(f, 1 << 26);
        assert_eq!(get_size_from_flags(f), 1024);
        assert_eq!(
            get_flags_from_blocks(21, 0x2000, 3),
            (3 << 28) | (1 << 27) | (1 << 25) | (1 << 17) | 4
        );
    }

    #[test]
    fn version() {
        assert_eq!(get_version_from_flags(0xA000_0000, 0x2000_0000), 0xA2);
        assert_eq!(get_version_from_flags(0x5000_0000, 0x5000_0000), 0x55);
    }
}
