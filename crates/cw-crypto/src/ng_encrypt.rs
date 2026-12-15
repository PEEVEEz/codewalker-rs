//! NG encryption (`GTACrypto.EncryptNG`, `EncryptBlock`, `EncryptRoundA`, `EncryptRoundB_LUT`)
//! and the encryption tables (`GTA5Keys.PC_NG_ENCRYPT_TABLES` / `PC_NG_ENCRYPT_LUTs`).
//!
//! CodeWalker computes those tables from the decrypt tables when it extracts the keys from the
//! executable (`GTA5Keys.Generate`: `RandomGauss.Solve` for rounds 1, 2 and 17 and
//! `LookUpTableGenerator.BuildLUTs2`, hours of CPU time for the 2^32 enumeration, for rounds 3
//! to 16). See [`crate::lut`] for how the same inverse is derived directly here. The tables are
//! generated on demand, cached in memory and can be stored next to the key cache
//! ([`NgEncryptTables::save_cache`], [`default_cache_path`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use cw_core::error::ResultExt;
use cw_core::{Error, Result};

use crate::keys::GtaKeys;
use crate::lut::InverseWordMap;
use crate::ng::{NG_KEY_LEN, NgTables, key_words};

const CACHE_MAGIC: &[u8; 8] = b"CWNGEN\x02\x00";
/// Bytes per word map in the cache: constant + 4x256 u32 + 4x256 u8.
const WORD_BYTES: usize = 4 + 4 * 256 * 4 + 4 * 256;
const CACHE_BODY: usize = 17 * 4 * WORD_BYTES;

/// Byte positions of the four words in a round A (rounds 1, 2, 17).
const POS_A: [[usize; 4]; 4] = [[0, 1, 2, 3], [4, 5, 6, 7], [8, 9, 10, 11], [12, 13, 14, 15]];
/// Byte positions of the four words in a round B (rounds 3 to 16).
const POS_B: [[usize; 4]; 4] = [[0, 7, 10, 13], [1, 4, 11, 14], [2, 5, 8, 15], [3, 6, 9, 12]];

fn positions(round: usize) -> &'static [[usize; 4]; 4] {
    if round == 0 || round == 1 || round == 16 {
        &POS_A
    } else {
        &POS_B
    }
}

/// Inverse round tables for all 17 rounds: for every round and output word the inverse of the
/// decrypt round's word function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NgEncryptTables {
    rounds: Vec<[InverseWordMap; 4]>,
}

impl NgEncryptTables {
    /// Derive the encryption tables from the decrypt tables (`GTA5Keys.Generate`).
    pub fn generate(decrypt: &NgTables) -> Result<Self> {
        let mut rounds = Vec::with_capacity(17);
        for (r, round) in decrypt.iter().enumerate() {
            let pos = positions(r);
            let mut words = Vec::with_capacity(4);
            for p in pos.iter() {
                let m = InverseWordMap::from_tables([
                    &round[p[0]],
                    &round[p[1]],
                    &round[p[2]],
                    &round[p[3]],
                ])
                .context(format!("NG round {r}"))?;
                words.push(m);
            }
            let words: [InverseWordMap; 4] = words
                .try_into()
                .map_err(|_| Error::invalid("NG word count"))?;
            rounds.push(words);
        }
        Ok(Self { rounds })
    }

    /// One inverse round on a 16 byte state: xor the key, invert the four words.
    #[inline]
    fn round(&self, r: usize, state: &[u8; 16], key: &[u32; 68]) -> [u8; 16] {
        let pos = positions(r);
        let mut out = [0u8; 16];
        for w in 0..4 {
            let kw = key[4 * r + w];
            let x = u32::from_le_bytes([
                state[4 * w],
                state[4 * w + 1],
                state[4 * w + 2],
                state[4 * w + 3],
            ]) ^ kw;
            let d = self.rounds[r][w].apply(x).to_le_bytes();
            for i in 0..4 {
                out[pos[w][i]] = d[i];
            }
        }
        out
    }

    /// `EncryptBlock`: encrypt one 16 byte block.
    pub fn encrypt_block(&self, block: &[u8; 16], key: &[u32; 68]) -> [u8; 16] {
        let mut b = self.round(16, block, key);
        for k in (2..=15).rev() {
            b = self.round(k, &b, key);
        }
        b = self.round(1, &b, key);
        self.round(0, &b, key)
    }

    /// `EncryptNG(data, key)`: encrypt all whole 16 byte blocks in place; a trailing partial block is untouched.
    pub fn encrypt(&self, data: &mut [u8], key: &[u8; NG_KEY_LEN]) {
        let words = key_words(key);
        for chunk in data.as_chunks_mut::<16>().0 {
            let mut b = [0u8; 16];
            b.copy_from_slice(chunk);
            chunk.copy_from_slice(&self.encrypt_block(&b, &words));
        }
    }

    /// Serialize to a cache file body.
    pub fn to_cache_bytes(&self, fingerprint: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + CACHE_BODY);
        out.extend_from_slice(CACHE_MAGIC);
        out.extend_from_slice(&fingerprint.to_le_bytes());
        for r in &self.rounds {
            for w in r {
                out.extend_from_slice(&w.constant.to_le_bytes());
                for t in &w.lin {
                    for v in t {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
                for t in &w.perm {
                    out.extend_from_slice(t);
                }
            }
        }
        out
    }

    /// Parse a cache file body; `fingerprint` must match the one it was stored with.
    pub fn from_cache_bytes(data: &[u8], fingerprint: u64) -> Result<Self> {
        let need = 16 + CACHE_BODY;
        if data.len() != need || &data[..8] != CACHE_MAGIC {
            return Err(Error::invalid("not a valid NG encrypt table cache"));
        }
        let fp = u64::from_le_bytes(data[8..16].try_into().expect("8 bytes"));
        if fp != fingerprint {
            return Err(Error::invalid(
                "NG encrypt table cache belongs to other keys",
            ));
        }
        let mut p = 16;
        let next = |p: &mut usize| {
            let v = u32::from_le_bytes(data[*p..*p + 4].try_into().expect("4 bytes"));
            *p += 4;
            v
        };
        let mut rounds = Vec::with_capacity(17);
        for _ in 0..17 {
            let mut words: Vec<InverseWordMap> = Vec::with_capacity(4);
            for _ in 0..4 {
                let constant = next(&mut p);
                let mut lin = [[0u32; 256]; 4];
                for t in lin.iter_mut() {
                    for v in t.iter_mut() {
                        *v = next(&mut p);
                    }
                }
                let mut perm = [[0u8; 256]; 4];
                for t in perm.iter_mut() {
                    t.copy_from_slice(&data[p..p + 256]);
                    p += 256;
                }
                words.push(InverseWordMap {
                    constant,
                    lin,
                    perm,
                });
            }
            rounds.push(
                words
                    .try_into()
                    .map_err(|_| Error::invalid("NG word count"))?,
            );
        }
        Ok(Self { rounds })
    }

    /// Write the cache file.
    pub fn save_cache(&self, path: impl AsRef<Path>, fingerprint: u64) -> Result<()> {
        std::fs::write(path.as_ref(), self.to_cache_bytes(fingerprint))?;
        Ok(())
    }

    /// Load the cache file written by [`NgEncryptTables::save_cache`].
    pub fn load_cache(path: impl AsRef<Path>, fingerprint: u64) -> Result<Self> {
        Self::from_cache_bytes(&std::fs::read(path.as_ref())?, fingerprint)
    }

    /// Load from the cache file if it matches, else generate and (best effort) write the cache.
    pub fn load_or_generate(
        decrypt: &NgTables,
        cache: Option<&Path>,
        fingerprint: u64,
    ) -> Result<Self> {
        if let Some(c) = cache
            && c.exists()
            && let Ok(t) = Self::load_cache(c, fingerprint)
        {
            return Ok(t);
        }
        let t = Self::generate(decrypt)?;
        if let Some(c) = cache
            && let Err(e) = t.save_cache(c, fingerprint)
        {
            log::warn!(
                "could not write NG encrypt table cache {}: {e}",
                c.display()
            );
        }
        Ok(t)
    }
}

/// Fingerprint of a key set's decrypt tables (cache validation).
pub fn tables_fingerprint(decrypt: &NgTables) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for v in decrypt.iter().flatten().flatten() {
        h ^= *v as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// `%APPDATA%\codewalker-rs\ng_encrypt.bin`, next to the key cache `keys.bin`.
pub fn default_cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    Some(base.join("codewalker-rs").join("ng_encrypt.bin"))
}

type CacheSlot = Mutex<Option<(u64, Arc<NgEncryptTables>)>>;
static GENERATED: CacheSlot = Mutex::new(None);

impl GtaKeys {
    /// The NG encryption tables for this key set, generated once per process (and stored in the
    /// on-disk cache next to the key cache when possible).
    pub fn ng_encrypt_tables(&self) -> Result<Arc<NgEncryptTables>> {
        let fp = tables_fingerprint(&self.ng_decrypt_tables);
        {
            let g = GENERATED.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((f, t)) = g.as_ref()
                && *f == fp
            {
                return Ok(t.clone());
            }
        }
        let t = Arc::new(NgEncryptTables::load_or_generate(
            &self.ng_decrypt_tables,
            default_cache_path().as_deref(),
            fp,
        )?);
        *GENERATED.lock().unwrap_or_else(|e| e.into_inner()) = Some((fp, t.clone()));
        Ok(t)
    }

    /// `GTACrypto.EncryptNG(data, key)`: encrypt whole 16 byte blocks in place with an explicit key.
    pub fn encrypt_ng_with_key(&self, data: &mut [u8], key: &[u8; NG_KEY_LEN]) -> Result<()> {
        self.ng_encrypt_tables()?.encrypt(data, key);
        Ok(())
    }

    /// `GTACrypto.EncryptNG(data, name, length)`: encrypt with the NG key selected by `name` / `length`.
    pub fn encrypt_ng(&self, data: &mut [u8], name: &str, length: u32) -> Result<()> {
        let key = *self.ng_key(name, length);
        self.encrypt_ng_with_key(data, &key)
    }

    /// `GTACrypto.EncryptAES`.
    pub fn encrypt_aes(&self, data: &mut [u8]) {
        crate::encrypt_aes(data, &self.aes_key);
    }
}

/// `GTACrypto.EncryptNG(data, name, length)` with the global key set.
pub fn encrypt_ng(data: &mut [u8], name: &str, length: u32) -> Result<()> {
    crate::keys::global_or_err()?.encrypt_ng(data, name, length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ng::decrypt;

    /// Decrypt tables with the real structure (see `lut::structured_tables`) for every word.
    fn synthetic_decrypt_tables() -> Box<NgTables> {
        let mut t: Box<NgTables> = vec![[[0u32; 256]; 16]; 17]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        for (r, round) in t.iter_mut().enumerate() {
            for (w, p) in positions(r).iter().enumerate() {
                let st = crate::lut::structured_tables(1 + (r * 4 + w) as u32);
                for (i, &pos) in p.iter().enumerate() {
                    round[pos] = st[i];
                }
            }
        }
        t
    }

    #[test]
    fn synthetic_encrypt_decrypt_roundtrip() {
        let dt = synthetic_decrypt_tables();
        let enc = NgEncryptTables::generate(&dt).unwrap();
        let mut key = [0u8; NG_KEY_LEN];
        for (i, k) in key.iter_mut().enumerate() {
            *k = (i * 13 + 5) as u8;
        }
        let orig: Vec<u8> = (0..100u32).map(|i| (i * 7 + 1) as u8).collect();
        let mut d = orig.clone();
        enc.encrypt(&mut d, &key);
        assert_ne!(&d[..96], &orig[..96]);
        assert_eq!(&d[96..], &orig[96..]);
        decrypt(&mut d, &key, &dt);
        assert_eq!(d, orig);

        // cache roundtrip
        let bytes = enc.to_cache_bytes(7);
        let back = NgEncryptTables::from_cache_bytes(&bytes, 7).unwrap();
        assert_eq!(back, enc);
        assert!(NgEncryptTables::from_cache_bytes(&bytes, 8).is_err());
    }

    /// With the real keys (`%APPDATA%\codewalker-rs\keys.bin`) NG encryption must invert the
    /// decryption for every key and several data patterns.
    #[test]
    #[ignore = "needs the key cache from a real game install"]
    fn real_keys_roundtrip() {
        let path = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join("codewalker-rs").join("keys.bin"))
            .expect("APPDATA");
        let keys = GtaKeys::load_cache(path).expect("keys.bin");
        let enc = keys.ng_encrypt_tables().expect("tables");
        for (ki, key) in keys.ng_keys.iter().enumerate() {
            let orig: Vec<u8> = (0..16 * 33 + 5)
                .map(|i| ((i * 31 + ki * 17) ^ (i >> 3)) as u8)
                .collect();
            let mut d = orig.clone();
            enc.encrypt(&mut d, key);
            assert_ne!(d, orig);
            decrypt(&mut d, key, &keys.ng_decrypt_tables);
            assert_eq!(d, orig, "key {ki}");
            // and the other direction
            let mut e = orig.clone();
            decrypt(&mut e, key, &keys.ng_decrypt_tables);
            enc.encrypt(&mut e, key);
            assert_eq!(e, orig, "key {ki} (decrypt first)");
        }
    }
}
