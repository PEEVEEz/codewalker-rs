//! GTA V archive cryptography: AES, NG (TFIT) and key extraction from the game executable.
//!
//! * [`GtaKeys`] – the key set; loaded from `gta5.exe` + the embedded `magic.dat`
//!   ([`GtaKeys::from_exe`]), cached on disk ([`GtaKeys::save_cache`]) and installable as a
//!   process wide default ([`set_global`]).
//! * [`decrypt_aes`] / [`encrypt_aes`] – AES-256 ECB without padding over whole blocks.
//! * [`GtaKeys::decrypt_ng`] – NG decryption of archive headers / files.
//! * [`DotNetRandom`] – exact `System.Random(seed)` port used for the key blob whitening.

pub mod dotnet_random;
pub mod hash_search;
pub mod key_hashes;
pub mod keys;
pub mod lut;
pub mod ng;
pub mod ng_encrypt;

use aes::Aes256;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use cw_core::Result;

pub use dotnet_random::DotNetRandom;
pub use keys::{
    GtaKeys, MAGIC_DAT, exe_name, global, global_or_err, name_hash, set_global, set_global_arc,
};
pub use ng::{NG_KEY_COUNT, NG_KEY_LEN, NgTables};
pub use ng_encrypt::{NgEncryptTables, encrypt_ng};

/// `GTACrypto.DecryptAESData`: AES-256 ECB decrypt the whole 16 byte blocks of `data` in place.
/// A trailing partial block is left untouched.
pub fn decrypt_aes(data: &mut [u8], key: &[u8; 32]) {
    let cipher = Aes256::new(GenericArray::from_slice(key));
    for chunk in data.as_chunks_mut::<16>().0 {
        cipher.decrypt_block(GenericArray::from_mut_slice(chunk));
    }
}

/// `GTACrypto.EncryptAESData`: AES-256 ECB encrypt the whole 16 byte blocks of `data` in place.
pub fn encrypt_aes(data: &mut [u8], key: &[u8; 32]) {
    let cipher = Aes256::new(GenericArray::from_slice(key));
    for chunk in data.as_chunks_mut::<16>().0 {
        cipher.encrypt_block(GenericArray::from_mut_slice(chunk));
    }
}

/// `GTACrypto.DecryptAES` with the global key set.
pub fn decrypt_aes_global(data: &mut [u8]) -> Result<()> {
    let k = global_or_err()?;
    decrypt_aes(data, &k.aes_key);
    Ok(())
}

/// `GTACrypto.EncryptAES` with the global key set.
pub fn encrypt_aes_global(data: &mut [u8]) -> Result<()> {
    let k = global_or_err()?;
    encrypt_aes(data, &k.aes_key);
    Ok(())
}

/// `GTACrypto.DecryptNG(data, name, length)` with the global key set.
pub fn decrypt_ng(data: &mut [u8], name: &str, length: u32) -> Result<()> {
    let k = global_or_err()?;
    k.decrypt_ng(data, name, length);
    Ok(())
}

// TODO: NG encryption (`EncryptNG`, `RandomGauss.Solve`, `LookUpTableGenerator`) is only needed
// for writing archives and is not ported.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_roundtrip_and_partial_block() {
        let key: [u8; 32] = core::array::from_fn(|i| i as u8);
        let orig: Vec<u8> = (0..70u8).collect();
        let mut d = orig.clone();
        encrypt_aes(&mut d, &key);
        assert_ne!(&d[..64], &orig[..64]);
        assert_eq!(&d[64..], &orig[64..]); // 6 trailing bytes untouched
        decrypt_aes(&mut d, &key);
        assert_eq!(d, orig);
    }

    #[test]
    fn aes256_known_vector() {
        // FIPS-197 appendix C.3
        let key: [u8; 32] = core::array::from_fn(|i| i as u8);
        let mut block: [u8; 16] = core::array::from_fn(|i| (i * 0x11) as u8);
        encrypt_aes(&mut block, &key);
        assert_eq!(
            block,
            [
                0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90, 0x4b, 0x49,
                0x60, 0x89
            ]
        );
    }

    #[test]
    fn name_hash_matches_reference_formula() {
        let lut: [u8; 256] = core::array::from_fn(|i| (i as u8).to_ascii_lowercase());
        // reference: C# CalculateHash on "x64a.rpf"
        let mut result = 0u32;
        for c in "x64a.rpf".bytes() {
            let temp = 1025u32.wrapping_mul(lut[c as usize] as u32 + result);
            result = (temp >> 6) ^ temp;
        }
        let expect =
            32769u32.wrapping_mul(((9u32.wrapping_mul(result)) >> 11) ^ 9u32.wrapping_mul(result));
        assert_eq!(keys::name_hash(&lut, "x64a.rpf"), expect);
        assert_eq!(keys::name_hash(&lut, "X64A.RPF"), expect);
    }

    #[test]
    fn magic_roundtrip_synthetic() {
        let aes_key: [u8; 32] = core::array::from_fn(|i| (i * 3 + 1) as u8);
        let mut tables: Box<NgTables> = vec![[[0u32; 256]; 16]; 17]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        for (i, v) in tables.iter_mut().flatten().flatten().enumerate() {
            *v = (i as u32).wrapping_mul(2654435761);
        }
        let keys = GtaKeys {
            aes_key,
            ng_keys: (0..101)
                .map(|k| core::array::from_fn(|i| (k * 5 + i) as u8))
                .collect(),
            ng_decrypt_tables: tables,
            hash_lut: core::array::from_fn(|i| i as u8),
            awc_key: [1, 2, 3, 0xFFFF_FFFF],
        };
        let magic = keys.build_magic().unwrap();
        let back = GtaKeys::from_magic(&aes_key, &magic).unwrap();
        assert_eq!(back.ng_keys, keys.ng_keys);
        assert_eq!(*back.ng_decrypt_tables, *keys.ng_decrypt_tables);
        assert_eq!(back.hash_lut, keys.hash_lut);
        assert_eq!(back.awc_key, keys.awc_key);

        // cache roundtrip
        let dir = std::env::temp_dir().join("cw_crypto_test_cache.bin");
        keys.save_cache(&dir).unwrap();
        let c = GtaKeys::load_cache(&dir).unwrap();
        let _ = std::fs::remove_file(&dir);
        assert_eq!(c.aes_key, keys.aes_key);
        assert_eq!(c.ng_keys, keys.ng_keys);
        assert_eq!(*c.ng_decrypt_tables, *keys.ng_decrypt_tables);
    }

    /// With a real key (env `GTA_AES_KEY` base64, or `GTA_FOLDER`) the embedded magic.dat must decode.
    #[test]
    fn embedded_magic_structure() {
        let keys = if let Ok(k) = std::env::var("GTA_AES_KEY") {
            GtaKeys::from_base64_key(&k)
        } else if let Ok(f) = std::env::var("GTA_FOLDER") {
            GtaKeys::from_game_folder(f, false)
        } else {
            eprintln!("skipped: no GTA_AES_KEY / GTA_FOLDER");
            return;
        };
        let keys = keys.expect("magic.dat decode");
        assert_eq!(keys.ng_keys.len(), 101);
        assert_eq!(MAGIC_DAT.len(), 154069);
    }
}
