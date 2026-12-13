//! Inversion of the NG round word functions, the replacement for `RandomGauss.Solve` and
//! `LookUpTableGenerator.BuildLUTs2` from `GTAKeys.cs`.
//!
//! Every NG round maps four input bytes to one 32 bit word as an XOR of four table lookups,
//! `f(d) = t0[d0] ^ t1[d1] ^ t2[d2] ^ t3[d3]`. CodeWalker inverts that map by solving a boolean
//! system with random rows (`RandomGauss`, rounds 1, 2 and 17) or by enumerating all 2^32 inputs
//! and compressing the result into nested lookup tables (`LookUpTableGenerator`, rounds 3 to 16).
//! Both rely on the structure of the tables: `t_i[b] = c_i ^ M_i(S_i[b])` where `S_i` is a byte
//! permutation (identity for rounds 1, 2 and 17) and the images of the four tables span four
//! independent 8 dimensional subspaces of GF(2)^32.
//!
//! Here the inverse is derived directly from that structure: find a basis of each subspace,
//! invert the 32x32 basis matrix to split a word into its four per-table coordinates and undo the
//! byte permutation. The result equals what the enumeration yields for every word in the image
//! of `f` and takes microseconds instead of hours. Anything that does not have the expected
//! structure is rejected with an error instead of producing garbage.

use cw_core::{Error, Result};

/// Invert a 32x32 GF(2) matrix given by columns (`cols[j]` = image of unit vector `j`).
/// Returns the columns of the inverse, or `None` if the matrix is singular.
pub fn invert_columns(cols: &[u32; 32]) -> Option<[u32; 32]> {
    // rows of the matrix: bit j of row r = bit r of cols[j]
    let mut m = [0u32; 32];
    for (r, row) in m.iter_mut().enumerate() {
        for (j, c) in cols.iter().enumerate() {
            if c & (1 << r) != 0 {
                *row |= 1 << j;
            }
        }
    }
    let mut inv = [0u32; 32];
    for (r, row) in inv.iter_mut().enumerate() {
        *row = 1 << r;
    }
    for col in 0..32 {
        let p = (col..32).find(|&r| m[r] & (1 << col) != 0)?;
        m.swap(col, p);
        inv.swap(col, p);
        for r in 0..32 {
            if r != col && m[r] & (1 << col) != 0 {
                m[r] ^= m[col];
                inv[r] ^= inv[col];
            }
        }
    }
    // inv[r] bit j = Minv[r][j]; column j of Minv has bit r = Minv[r][j]
    let mut out = [0u32; 32];
    for (r, row) in inv.iter().enumerate() {
        for (j, o) in out.iter_mut().enumerate() {
            if row & (1 << j) != 0 {
                *o |= 1 << r;
            }
        }
    }
    Some(out)
}

/// Inverse of one round word function, ready for fast evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InverseWordMap {
    /// `Binv * f(0)` (XORed into the coordinates).
    pub constant: u32,
    /// Contribution of each byte of the output word to the coordinate vector (`Binv * (byte << 8k)`).
    pub lin: [[u32; 256]; 4],
    /// Per input byte: coordinate byte to input byte (undoes the byte permutation).
    pub perm: [[u8; 256]; 4],
}

impl InverseWordMap {
    /// Derive the inverse of `f(d) = t[0][d0] ^ t[1][d1] ^ t[2][d2] ^ t[3][d3]`.
    pub fn from_tables(t: [&[u32; 256]; 4]) -> Result<Self> {
        let constant = t[0][0] ^ t[1][0] ^ t[2][0] ^ t[3][0];
        // basis of every table's image (relative to its entry 0)
        let mut basis = [0u32; 32];
        for (i, tab) in t.iter().enumerate() {
            let mut echelon = [0u32; 32]; // xor basis indexed by leading bit
            let mut chosen: Vec<u32> = Vec::new(); // original vectors that extended the basis
            for &e in tab.iter() {
                let v = e ^ tab[0];
                let mut r = v;
                for bit in (0..32).rev() {
                    if r & (1 << bit) == 0 {
                        continue;
                    }
                    if echelon[bit] == 0 {
                        echelon[bit] = r;
                        chosen.push(v);
                        break;
                    }
                    r ^= echelon[bit];
                }
                if chosen.len() == 8 {
                    break;
                }
            }
            if chosen.len() != 8 {
                return Err(Error::unsupported(
                    "NG table image is not 8 dimensional; cannot derive the encryption table",
                ));
            }
            basis[i * 8..i * 8 + 8].copy_from_slice(&chosen);
        }
        let binv = invert_columns(&basis).ok_or_else(|| {
            Error::unsupported("NG word tables are not independent; cannot derive encryption table")
        })?;
        let apply_binv = |y: u32| -> u32 {
            let mut r = 0;
            for (j, c) in binv.iter().enumerate() {
                if y & (1 << j) != 0 {
                    r ^= c;
                }
            }
            r
        };
        // per table: coordinate byte of every entry, must live in this table's byte only
        let mut perm = [[0u8; 256]; 4];
        for (i, tab) in t.iter().enumerate() {
            let mut seen = [false; 256];
            for (b, &e) in tab.iter().enumerate() {
                let c = apply_binv(e ^ tab[0]);
                if c & !(0xFFu32 << (8 * i)) != 0 {
                    return Err(Error::unsupported(
                        "NG table image leaves its subspace; cannot derive the encryption table",
                    ));
                }
                let cb = ((c >> (8 * i)) & 0xFF) as usize;
                if seen[cb] {
                    return Err(Error::unsupported(
                        "NG table is not a byte permutation; cannot derive the encryption table",
                    ));
                }
                seen[cb] = true;
                perm[i][cb] = b as u8;
            }
        }
        let mut lin = [[0u32; 256]; 4];
        for (k, tab) in lin.iter_mut().enumerate() {
            for (b, e) in tab.iter_mut().enumerate() {
                *e = apply_binv((b as u32) << (8 * k));
            }
        }
        Ok(Self {
            constant: apply_binv(constant),
            lin,
            perm,
        })
    }

    /// Recover the packed input bytes `d` (byte `i` = input of table `i`) with `f(d) == x`.
    #[inline]
    pub fn apply(&self, x: u32) -> u32 {
        let c = self.constant
            ^ self.lin[0][(x & 0xFF) as usize]
            ^ self.lin[1][((x >> 8) & 0xFF) as usize]
            ^ self.lin[2][((x >> 16) & 0xFF) as usize]
            ^ self.lin[3][(x >> 24) as usize];
        (self.perm[0][(c & 0xFF) as usize] as u32)
            | ((self.perm[1][((c >> 8) & 0xFF) as usize] as u32) << 8)
            | ((self.perm[2][((c >> 16) & 0xFF) as usize] as u32) << 16)
            | ((self.perm[3][(c >> 24) as usize] as u32) << 24)
    }
}

/// Tables with the real structure: `t_i[b] = c_i ^ M(S_i[b] << 8i)` with random byte permutations.
#[cfg(test)]
pub(crate) fn structured_tables(seed: u32) -> [[u32; 256]; 4] {
    let mut s = seed;
    let mut next = move || {
        s = s.wrapping_mul(1664525).wrapping_add(1013904223);
        s ^ (s >> 13)
    };
    // random invertible M (columns), retry until invertible
    let m = loop {
        let cols: [u32; 32] = core::array::from_fn(|_| next());
        if invert_columns(&cols).is_some() {
            break cols;
        }
    };
    let mut t = [[0u32; 256]; 4];
    for (i, tab) in t.iter_mut().enumerate() {
        let c = next();
        // random byte permutation (Fisher-Yates)
        let mut p: Vec<u8> = (0..=255).collect();
        for k in (1..256).rev() {
            let j = (next() as usize) % (k + 1);
            p.swap(k, j);
        }
        for (b, e) in tab.iter_mut().enumerate() {
            let mut v = c;
            for bit in 0..8 {
                if p[b] & (1 << bit) != 0 {
                    v ^= m[i * 8 + bit];
                }
            }
            *e = v;
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(t: &[[u32; 256]; 4], d: u32) -> u32 {
        t[0][(d & 0xFF) as usize]
            ^ t[1][((d >> 8) & 0xFF) as usize]
            ^ t[2][((d >> 16) & 0xFF) as usize]
            ^ t[3][(d >> 24) as usize]
    }

    #[test]
    fn invert_roundtrip() {
        for seed in 1..20 {
            let t = structured_tables(seed);
            let inv = InverseWordMap::from_tables([&t[0], &t[1], &t[2], &t[3]]).unwrap();
            for d in [0u32, 1, 0xDEAD_BEEF, 0xFFFF_FFFF, 0x1234_5678, seed * 977] {
                assert_eq!(inv.apply(f(&t, d)), d, "seed {seed} d {d:#x}");
            }
        }
    }

    #[test]
    fn unstructured_is_rejected() {
        let mut t = structured_tables(7);
        t[1][37] ^= 0x1; // leaves the subspace or breaks the permutation
        assert!(InverseWordMap::from_tables([&t[0], &t[1], &t[2], &t[3]]).is_err());
    }

    #[test]
    fn matrix_inverse() {
        let cols: [u32; 32] = core::array::from_fn(|i| 1u32 << ((i + 1) % 32));
        let inv = invert_columns(&cols).unwrap();
        #[allow(clippy::needless_range_loop)] // index shared with other arrays
        for j in 0..32 {
            // inv(cols[j]) == e_j
            let mut r = 0;
            for (k, c) in inv.iter().enumerate() {
                if cols[j] & (1 << k) != 0 {
                    r ^= c;
                }
            }
            assert_eq!(r, 1 << j);
        }
        assert!(invert_columns(&[0; 32]).is_none());
    }
}
