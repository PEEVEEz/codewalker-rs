//! NG (TFIT style) block cipher decryption, port of `GTACrypto.DecryptNG*`.

/// Decrypt tables: 17 rounds x 16 tables x 256 entries.
pub type NgTables = [[[u32; 256]; 16]; 17];

/// Number of expanded NG keys in the key set.
pub const NG_KEY_COUNT: usize = 101;
/// Size in bytes of an expanded NG key (17 rounds x 4 u32).
pub const NG_KEY_LEN: usize = 272;

#[inline]
fn put(out: &mut [u8; 16], i: usize, v: u32) {
    out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
}

/// Rounds 1, 2 and 17 (`DecryptNGRoundA`).
#[inline]
fn round_a(d: &[u8; 16], key: [u32; 4], t: &[[u32; 256]; 16]) -> [u8; 16] {
    let x1 = t[0][d[0] as usize]
        ^ t[1][d[1] as usize]
        ^ t[2][d[2] as usize]
        ^ t[3][d[3] as usize]
        ^ key[0];
    let x2 = t[4][d[4] as usize]
        ^ t[5][d[5] as usize]
        ^ t[6][d[6] as usize]
        ^ t[7][d[7] as usize]
        ^ key[1];
    let x3 = t[8][d[8] as usize]
        ^ t[9][d[9] as usize]
        ^ t[10][d[10] as usize]
        ^ t[11][d[11] as usize]
        ^ key[2];
    let x4 = t[12][d[12] as usize]
        ^ t[13][d[13] as usize]
        ^ t[14][d[14] as usize]
        ^ t[15][d[15] as usize]
        ^ key[3];
    let mut out = [0u8; 16];
    put(&mut out, 0, x1);
    put(&mut out, 1, x2);
    put(&mut out, 2, x3);
    put(&mut out, 3, x4);
    out
}

/// Rounds 3 to 16 (`DecryptNGRoundB`).
#[inline]
fn round_b(d: &[u8; 16], key: [u32; 4], t: &[[u32; 256]; 16]) -> [u8; 16] {
    let x1 = t[0][d[0] as usize]
        ^ t[7][d[7] as usize]
        ^ t[10][d[10] as usize]
        ^ t[13][d[13] as usize]
        ^ key[0];
    let x2 = t[1][d[1] as usize]
        ^ t[4][d[4] as usize]
        ^ t[11][d[11] as usize]
        ^ t[14][d[14] as usize]
        ^ key[1];
    let x3 = t[2][d[2] as usize]
        ^ t[5][d[5] as usize]
        ^ t[8][d[8] as usize]
        ^ t[15][d[15] as usize]
        ^ key[2];
    let x4 = t[3][d[3] as usize]
        ^ t[6][d[6] as usize]
        ^ t[9][d[9] as usize]
        ^ t[12][d[12] as usize]
        ^ key[3];
    let mut out = [0u8; 16];
    put(&mut out, 0, x1);
    put(&mut out, 1, x2);
    put(&mut out, 2, x3);
    put(&mut out, 3, x4);
    out
}

/// Decrypt a single 16 byte block with an expanded key given as 68 little endian u32.
pub fn decrypt_block(block: &[u8; 16], key: &[u32; 68], tables: &NgTables) -> [u8; 16] {
    let sub = |i: usize| [key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]];
    let mut b = round_a(block, sub(0), &tables[0]);
    b = round_a(&b, sub(1), &tables[1]);
    for (k, table) in tables.iter().enumerate().take(16).skip(2) {
        b = round_b(&b, sub(k), table);
    }
    round_a(&b, sub(16), &tables[16])
}

/// Convert a 272 byte key to 68 u32 (little endian, like `Buffer.BlockCopy`).
pub fn key_words(key: &[u8; NG_KEY_LEN]) -> [u32; 68] {
    let mut w = [0u32; 68];
    for (i, c) in key.as_chunks::<4>().0.iter().enumerate() {
        w[i] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    }
    w
}

/// Decrypt all whole 16 byte blocks of `data` in place; a trailing partial block is left as is.
pub fn decrypt(data: &mut [u8], key: &[u8; NG_KEY_LEN], tables: &NgTables) {
    let words = key_words(key);
    for chunk in data.as_chunks_mut::<16>().0 {
        let mut b = [0u8; 16];
        b.copy_from_slice(chunk);
        chunk.copy_from_slice(&decrypt_block(&b, &words, tables));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tables where table[j][b] = b << (8 * (j % 4)): round A becomes the identity (plus key xor)
    /// and round B becomes a pure byte permutation.
    fn synthetic_tables() -> Box<NgTables> {
        let mut t: Box<NgTables> = vec![[[0u32; 256]; 16]; 17]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        let tt: &mut NgTables = &mut t;
        for r in tt.iter_mut() {
            for (j, tab) in r.iter_mut().enumerate() {
                for (b, e) in tab.iter_mut().enumerate() {
                    *e = (b as u32) << (8 * (j % 4));
                }
            }
        }
        t
    }

    #[test]
    fn synthetic_block_roundtrip_reference() {
        let tables = synthetic_tables();
        let mut key = [0u8; NG_KEY_LEN];
        for (i, k) in key.iter_mut().enumerate() {
            *k = (i * 7 + 3) as u8;
        }
        let kw = key_words(&key);
        let input: [u8; 16] = core::array::from_fn(|i| (i as u8).wrapping_mul(17).wrapping_add(5));

        // Independent reference: A = xor with key bytes; B = permutation out[i] = in[src[i]] then xor key.
        let keybytes = |r: usize| -> [u8; 16] {
            let mut o = [0u8; 16];
            for w in 0..4 {
                o[w * 4..w * 4 + 4].copy_from_slice(&kw[4 * r + w].to_le_bytes());
            }
            o
        };
        // round B: x1 = d0 ^ d7<<24 ^ d10<<16 ^ d13<<8  => out bytes [d0, d13, d10, d7]
        let src: [usize; 16] = [0, 13, 10, 7, 4, 1, 14, 11, 8, 5, 2, 15, 12, 9, 6, 3];
        let mut s = input;
        for (x, k) in s.iter_mut().zip(keybytes(0)) {
            *x ^= k;
        }
        for (x, k) in s.iter_mut().zip(keybytes(1)) {
            *x ^= k;
        }
        for r in 2..=15 {
            let prev = s;
            for i in 0..16 {
                s[i] = prev[src[i]] ^ keybytes(r)[i];
            }
        }
        for (x, k) in s.iter_mut().zip(keybytes(16)) {
            *x ^= k;
        }
        assert_eq!(decrypt_block(&input, &kw, &tables), s);

        let mut data = Vec::new();
        data.extend_from_slice(&input);
        data.extend_from_slice(&[1, 2, 3]);
        decrypt(&mut data, &key, &tables);
        assert_eq!(&data[..16], &s);
        assert_eq!(&data[16..], &[1, 2, 3]); // partial block untouched
    }
}
