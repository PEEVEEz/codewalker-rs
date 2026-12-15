//! Key set (`GTA5Keys`): AES key, NG keys, NG decrypt tables, hash LUT and AWC key.

use std::io::Read;
use std::path::Path;
use std::sync::{Arc, RwLock};

use cw_core::error::ResultExt;
use cw_core::{Error, Result, joaat_bytes};
use flate2::read::DeflateDecoder;

use crate::dotnet_random::DotNetRandom;
use crate::hash_search::{search_hash, search_hashes};
use crate::key_hashes;
use crate::ng::{self, NG_KEY_COUNT, NG_KEY_LEN, NgTables};
use crate::{decrypt_aes, encrypt_aes};

/// The embedded, whitened and AES encrypted key blob from CodeWalker (`Resources.magic`).
pub static MAGIC_DAT: &[u8] = include_bytes!("../../../data/magic.dat");

/// Sizes of the pieces inside the inflated magic data.
const MAGIC_NG_KEYS: usize = 27472; // 101 * 272
const MAGIC_NG_TABLES: usize = 278528; // 17 * 16 * 256 * 4
const MAGIC_LUT: usize = 256;
const MAGIC_AWC: usize = 16;

const CACHE_MAGIC: &[u8; 8] = b"CWKEYS\x01\x00";

/// All key material needed to read GTA V archives.
#[derive(Clone)]
pub struct GtaKeys {
    /// AES-256 key (`PC_AES_KEY`).
    pub aes_key: [u8; 32],
    /// 101 expanded NG keys of 272 bytes (`PC_NG_KEYS`).
    pub ng_keys: Vec<[u8; NG_KEY_LEN]>,
    /// NG decrypt tables, `[round 17][table 16][entry 256]` (`PC_NG_DECRYPT_TABLES`).
    pub ng_decrypt_tables: Box<NgTables>,
    /// Lookup table used by the archive name hash (`PC_LUT`).
    pub hash_lut: [u8; 256],
    /// AWC audio key (`PC_AWC_KEY`).
    pub awc_key: [u32; 4],
}

impl std::fmt::Debug for GtaKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GtaKeys")
            .field("ng_keys", &self.ng_keys.len())
            .finish_non_exhaustive()
    }
}

static GLOBAL: RwLock<Option<Arc<GtaKeys>>> = RwLock::new(None);

/// Install `keys` as the process wide key set.
pub fn set_global(keys: GtaKeys) -> Arc<GtaKeys> {
    let a = Arc::new(keys);
    *GLOBAL.write().unwrap() = Some(a.clone());
    a
}

/// Install an already shared key set as the process wide key set.
pub fn set_global_arc(keys: Arc<GtaKeys>) {
    *GLOBAL.write().unwrap() = Some(keys);
}

/// The process wide key set, if loaded.
pub fn global() -> Option<Arc<GtaKeys>> {
    GLOBAL.read().unwrap().clone()
}

/// The process wide key set or [`Error::NoKeys`].
pub fn global_or_err() -> Result<Arc<GtaKeys>> {
    global().ok_or(Error::NoKeys)
}

/// Executable name inside the game folder.
pub fn exe_name(gen9: bool) -> &'static str {
    if gen9 {
        "gta5_enhanced.exe"
    } else {
        "gta5.exe"
    }
}

impl GtaKeys {
    /// `GTA5Hash.CalculateHash`: the archive name hash used to select an NG key.
    pub fn name_hash(&self, text: &str) -> u32 {
        name_hash(&self.hash_lut, text)
    }

    /// `GTACrypto.GetNGKey`: key index `(hash + length + 61) % 101`.
    pub fn ng_key_index(&self, name: &str, length: u32) -> usize {
        let hash = self.name_hash(name);
        (hash.wrapping_add(length).wrapping_add(101 - 40) % 0x65) as usize
    }

    /// `GTACrypto.GetNGKey`.
    pub fn ng_key(&self, name: &str, length: u32) -> &[u8; NG_KEY_LEN] {
        &self.ng_keys[self.ng_key_index(name, length)]
    }

    /// Decrypt `data` (whole 16 byte blocks) in place with the NG key selected by `name` / `length`.
    pub fn decrypt_ng(&self, data: &mut [u8], name: &str, length: u32) {
        ng::decrypt(data, self.ng_key(name, length), &self.ng_decrypt_tables);
    }

    /// Decrypt `data` in place with an explicit NG key.
    pub fn decrypt_ng_with_key(&self, data: &mut [u8], key: &[u8; NG_KEY_LEN]) {
        ng::decrypt(data, key, &self.ng_decrypt_tables);
    }

    /// Decrypt `data` in place with the AES key.
    pub fn decrypt_aes(&self, data: &mut [u8]) {
        decrypt_aes(data, &self.aes_key);
    }

    /// Port of `GTA5Keys.UseMagicData` with an explicit AES key, using the embedded `magic.dat`.
    pub fn from_aes_key(aes_key: &[u8; 32]) -> Result<GtaKeys> {
        Self::from_magic(aes_key, MAGIC_DAT)
    }

    /// Like [`GtaKeys::from_aes_key`] with a base64 encoded AES key (`key` argument of `LoadFromPath`).
    pub fn from_base64_key(key: &str) -> Result<GtaKeys> {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(key.trim())
            .map_err(|e| Error::invalid(format!("bad base64 AES key: {e}")))?;
        let k: [u8; 32] = bytes
            .try_into()
            .map_err(|_| Error::invalid("AES key must be 32 bytes"))?;
        Self::from_aes_key(&k)
    }

    /// `GenerateV2`: find the AES key in the executable bytes, then decode the embedded magic data.
    pub fn from_exe_bytes(exe: &[u8]) -> Result<GtaKeys> {
        let key = search_hash(exe, &key_hashes::PC_AES_KEY_HASH, 0x20)
            .ok_or_else(|| Error::invalid("AES key not found in executable"))?;
        let key: [u8; 32] = key.try_into().map_err(|_| Error::invalid("AES key size"))?;
        Self::from_aes_key(&key)
    }

    /// Read the executable at `exe_path` and call [`GtaKeys::from_exe_bytes`].
    pub fn from_exe(exe_path: impl AsRef<Path>) -> Result<GtaKeys> {
        let p = exe_path.as_ref();
        let data = std::fs::read(p)
            .map_err(Error::from)
            .context(format!("reading {}", p.display()))?;
        Self::from_exe_bytes(&data)
    }

    /// Load from a game folder: `gta5.exe` (or `gta5_enhanced.exe` for gen9).
    pub fn from_game_folder(folder: impl AsRef<Path>, gen9: bool) -> Result<GtaKeys> {
        Self::from_exe(folder.as_ref().join(exe_name(gen9)))
    }

    /// Decode a magic blob (whitening streams, AES, inflate) with the given AES key.
    pub fn from_magic(aes_key: &[u8; 32], magic: &[u8]) -> Result<GtaKeys> {
        let seed = joaat_bytes(aes_key) as i32;
        let mut rnd = DotNetRandom::new(seed);
        let dbl = magic.len();
        let mut rb = [
            vec![0u8; dbl],
            vec![0u8; dbl],
            vec![0u8; dbl],
            vec![0u8; dbl],
        ];
        for r in rb.iter_mut() {
            rnd.next_bytes(r);
        }
        let mut db: Vec<u8> = (0..dbl)
            .map(|i| {
                magic[i]
                    .wrapping_sub(rb[0][i])
                    .wrapping_sub(rb[1][i])
                    .wrapping_sub(rb[2][i])
                    .wrapping_sub(rb[3][i])
            })
            .collect();
        decrypt_aes(&mut db, aes_key);

        let mut b = Vec::new();
        DeflateDecoder::new(&db[..])
            .read_to_end(&mut b)
            .map_err(|e| Error::invalid(format!("error inflating magic data: {e}")))?;
        let total = MAGIC_NG_KEYS + MAGIC_NG_TABLES + MAGIC_LUT + MAGIC_AWC;
        if b.len() < total {
            return Err(Error::invalid(format!(
                "magic data too short after inflate: {} < {total} (wrong AES key?)",
                b.len()
            )));
        }
        let mut pos = 0;
        let ng_keys = read_ng_keys(&b[pos..pos + MAGIC_NG_KEYS]);
        pos += MAGIC_NG_KEYS;
        let ng_decrypt_tables = read_ng_tables(&b[pos..pos + MAGIC_NG_TABLES]);
        pos += MAGIC_NG_TABLES;
        let mut hash_lut = [0u8; 256];
        hash_lut.copy_from_slice(&b[pos..pos + MAGIC_LUT]);
        pos += MAGIC_LUT;
        let mut awc_key = [0u32; 4];
        for (i, c) in b[pos..pos + MAGIC_AWC]
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
        {
            awc_key[i] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        }
        Ok(GtaKeys {
            aes_key: *aes_key,
            ng_keys,
            ng_decrypt_tables,
            hash_lut,
            awc_key,
        })
    }

    /// Build a magic blob from a key set (port of `GenerateMagicData`). Used by tests and tools.
    pub fn build_magic(&self) -> Result<Vec<u8>> {
        use flate2::{Compression, write::DeflateEncoder};
        use std::io::Write;
        let mut raw = Vec::with_capacity(MAGIC_NG_KEYS + MAGIC_NG_TABLES + 272);
        for k in &self.ng_keys {
            raw.extend_from_slice(k);
        }
        for r in self.ng_decrypt_tables.iter() {
            for t in r {
                for v in t {
                    raw.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        raw.extend_from_slice(&self.hash_lut);
        for v in self.awc_key {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw)?;
        let mut db = enc.finish()?;
        encrypt_aes(&mut db, &self.aes_key);
        let mut rnd = DotNetRandom::new(joaat_bytes(&self.aes_key) as i32);
        let dbl = db.len();
        let mut rb = [
            vec![0u8; dbl],
            vec![0u8; dbl],
            vec![0u8; dbl],
            vec![0u8; dbl],
        ];
        for r in rb.iter_mut() {
            rnd.next_bytes(r);
        }
        for i in 0..dbl {
            db[i] = db[i]
                .wrapping_add(rb[0][i])
                .wrapping_add(rb[1][i])
                .wrapping_add(rb[2][i])
                .wrapping_add(rb[3][i]);
        }
        Ok(db)
    }

    /// Port of the full `GTA5Keys.Generate`: search the executable for the AES key, the 101 NG
    /// keys, the NG decrypt tables and the hash LUT by their SHA-1 hashes.
    ///
    /// Encrypt tables / look-up tables (`RandomGauss`, `LookUpTableGenerator`) are not computed.
    /// TODO: port NG encryption (needed only for writing archives).
    /// The AWC key is not stored in the executable; it is taken from the embedded magic data.
    pub fn extract_full_from_exe(exe: &[u8]) -> Result<GtaKeys> {
        let aes = search_hash(exe, &key_hashes::PC_AES_KEY_HASH, 0x20)
            .ok_or_else(|| Error::invalid("AES key not found in executable"))?;
        let aes_key: [u8; 32] = aes.try_into().map_err(|_| Error::invalid("AES key size"))?;

        let ng = search_hashes(exe, &key_hashes::PC_NG_KEY_HASHES, NG_KEY_LEN);
        let mut ng_keys = Vec::with_capacity(NG_KEY_COUNT);
        for (i, k) in ng.into_iter().enumerate() {
            let k =
                k.ok_or_else(|| Error::invalid(format!("NG key {i} not found in executable")))?;
            ng_keys
                .push(<[u8; NG_KEY_LEN]>::try_from(k).map_err(|_| Error::invalid("NG key size"))?);
        }

        let tabs = search_hashes(exe, &key_hashes::PC_NG_DECRYPT_TABLE_HASHES, 0x400);
        let mut tables: Box<NgTables> = vec![[[0u32; 256]; 16]; 17]
            .into_boxed_slice()
            .try_into()
            .map_err(|_| Error::invalid("table alloc"))?;
        for (idx, t) in tabs.into_iter().enumerate() {
            let t = t.ok_or_else(|| {
                Error::invalid(format!("NG decrypt table {idx} not found in executable"))
            })?;
            let (i, j) = (idx / 16, idx % 16);
            for (k, c) in t.as_chunks::<4>().0.iter().enumerate() {
                tables[i][j][k] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            }
        }

        let lut = search_hash(exe, &key_hashes::PC_LUT_HASH, 0x100)
            .ok_or_else(|| Error::invalid("hash LUT not found in executable"))?;
        let hash_lut: [u8; 256] = lut.try_into().map_err(|_| Error::invalid("LUT size"))?;

        let awc_key = Self::from_aes_key(&aes_key)
            .map(|k| k.awc_key)
            .unwrap_or_default();
        Ok(GtaKeys {
            aes_key,
            ng_keys,
            ng_decrypt_tables: tables,
            hash_lut,
            awc_key,
        })
    }

    /// Save to a simple binary cache file so the executable search runs only once.
    pub fn save_cache(&self, path: impl AsRef<Path>) -> Result<()> {
        let mut out = Vec::with_capacity(8 + 32 + MAGIC_NG_KEYS + MAGIC_NG_TABLES + 256 + 16);
        out.extend_from_slice(CACHE_MAGIC);
        out.extend_from_slice(&self.aes_key);
        for k in &self.ng_keys {
            out.extend_from_slice(k);
        }
        for r in self.ng_decrypt_tables.iter() {
            for t in r {
                for v in t {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        out.extend_from_slice(&self.hash_lut);
        for v in self.awc_key {
            out.extend_from_slice(&v.to_le_bytes());
        }
        if let Some(dir) = path.as_ref().parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, out)?;
        Ok(())
    }

    /// Load a file written by [`GtaKeys::save_cache`].
    pub fn load_cache(path: impl AsRef<Path>) -> Result<GtaKeys> {
        let data = std::fs::read(path.as_ref())?;
        Self::from_cache_bytes(&data)
    }

    /// Parse the cache format from memory.
    pub fn from_cache_bytes(data: &[u8]) -> Result<GtaKeys> {
        let total = 8 + 32 + MAGIC_NG_KEYS + MAGIC_NG_TABLES + 256 + 16;
        if data.len() != total || &data[..8] != CACHE_MAGIC {
            return Err(Error::invalid("not a valid key cache file"));
        }
        let mut pos = 8;
        let mut aes_key = [0u8; 32];
        aes_key.copy_from_slice(&data[pos..pos + 32]);
        pos += 32;
        let ng_keys = read_ng_keys(&data[pos..pos + MAGIC_NG_KEYS]);
        pos += MAGIC_NG_KEYS;
        let ng_decrypt_tables = read_ng_tables(&data[pos..pos + MAGIC_NG_TABLES]);
        pos += MAGIC_NG_TABLES;
        let mut hash_lut = [0u8; 256];
        hash_lut.copy_from_slice(&data[pos..pos + 256]);
        pos += 256;
        let mut awc_key = [0u32; 4];
        for (i, c) in data[pos..pos + 16].as_chunks::<4>().0.iter().enumerate() {
            awc_key[i] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        }
        Ok(GtaKeys {
            aes_key,
            ng_keys,
            ng_decrypt_tables,
            hash_lut,
            awc_key,
        })
    }

    /// Convenience: use the cache file if it exists, otherwise extract keys from the game
    /// executable in `folder` and write the cache. Installs the result as the global key set.
    pub fn load_for_game(
        folder: impl AsRef<Path>,
        gen9: bool,
        cache: Option<&Path>,
    ) -> Result<Arc<GtaKeys>> {
        if let Some(k) = global() {
            return Ok(k);
        }
        if let Some(c) = cache
            && c.exists()
        {
            match Self::load_cache(c) {
                Ok(k) => return Ok(set_global(k)),
                Err(e) => log::warn!("ignoring bad key cache {}: {e}", c.display()),
            }
        }
        let keys = Self::from_game_folder(folder, gen9)?;
        if let Some(c) = cache
            && let Err(e) = keys.save_cache(c)
        {
            log::warn!("could not write key cache {}: {e}", c.display());
        }
        Ok(set_global(keys))
    }
}

/// `GTA5Hash.CalculateHash` with an explicit lookup table.
///
/// Characters are used as table indices (`& 0xFF`; the C# would throw above 255).
pub fn name_hash(lut: &[u8; 256], text: &str) -> u32 {
    let mut result: u32 = 0;
    for c in text.chars() {
        let temp =
            1025u32.wrapping_mul((lut[(c as u32 & 0xFF) as usize] as u32).wrapping_add(result));
        result = (temp >> 6) ^ temp;
    }
    let n = result.wrapping_mul(9);
    32769u32.wrapping_mul((n >> 11) ^ n)
}

fn read_ng_keys(b: &[u8]) -> Vec<[u8; NG_KEY_LEN]> {
    b.as_chunks::<NG_KEY_LEN>()
        .0
        .iter()
        .take(NG_KEY_COUNT)
        .map(|c| {
            let mut k = [0u8; NG_KEY_LEN];
            k.copy_from_slice(c);
            k
        })
        .collect()
}

fn read_ng_tables(b: &[u8]) -> Box<NgTables> {
    let mut t: Box<NgTables> = vec![[[0u32; 256]; 16]; 17]
        .into_boxed_slice()
        .try_into()
        .expect("fixed size");
    for (i, c) in b.as_chunks::<4>().0.iter().enumerate() {
        let v = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        t[i / 4096][(i / 256) % 16][i % 256] = v;
    }
    t
}
