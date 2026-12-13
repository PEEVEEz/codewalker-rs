//! SHA-1 search for key material inside an executable (port of `HashSearch`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;
use sha1::{Digest, Sha1};

/// Block size of one parallel work item (as in CodeWalker).
const BLOCK_LENGTH: usize = 1_048_576;
/// CodeWalker only tests candidates at 8 byte alignment.
const ALIGN_LENGTH: usize = 8;

/// Search `data` for blocks of `length` bytes (8-byte aligned) whose SHA-1 equals one of
/// `hashes`. Returns, for every hash, the matching bytes (or `None`).
///
/// Unlike the C# version the final partial 1 MiB block is scanned as well.
pub fn search_hashes(data: &[u8], hashes: &[[u8; 20]], length: usize) -> Vec<Option<Vec<u8>>> {
    let lookup: HashMap<[u8; 20], Vec<usize>> = {
        let mut m: HashMap<[u8; 20], Vec<usize>> = HashMap::new();
        for (i, h) in hashes.iter().enumerate() {
            m.entry(*h).or_default().push(i);
        }
        m
    };
    let result: Mutex<Vec<Option<Vec<u8>>>> = Mutex::new(vec![None; hashes.len()]);
    let found = AtomicUsize::new(0);
    let block_count = data.len().div_ceil(BLOCK_LENGTH);

    (0..block_count).into_par_iter().for_each(|k| {
        if found.load(Ordering::Relaxed) >= hashes.len() {
            return;
        }
        let start = k * BLOCK_LENGTH;
        let end = (start + BLOCK_LENGTH).min(data.len());
        let mut pos = start;
        while pos < end {
            if pos + length > data.len() {
                break;
            }
            let digest: [u8; 20] = Sha1::digest(&data[pos..pos + length]).into();
            if let Some(idxs) = lookup.get(&digest) {
                let mut res = result.lock().unwrap();
                for &i in idxs {
                    if res[i].is_none() {
                        res[i] = Some(data[pos..pos + length].to_vec());
                        found.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            pos += ALIGN_LENGTH;
        }
    });
    result.into_inner().unwrap()
}

/// Single-hash convenience wrapper.
pub fn search_hash(data: &[u8], hash: &[u8; 20], length: usize) -> Option<Vec<u8>> {
    search_hashes(data, std::slice::from_ref(hash), length)
        .pop()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_aligned_block() {
        let mut data = vec![0x11u8; 3 * BLOCK_LENGTH + 100];
        let needle: Vec<u8> = (0..32u8).collect();
        let pos = 2 * BLOCK_LENGTH + 4096 + 8;
        data[pos..pos + 32].copy_from_slice(&needle);
        let hash: [u8; 20] = Sha1::digest(&needle).into();
        let other = [0u8; 20];
        let r = search_hashes(&data, &[hash, other], 32);
        assert_eq!(r[0].as_deref(), Some(&needle[..]));
        assert!(r[1].is_none());
        // unaligned position is not found
        let mut data2 = vec![0x11u8; BLOCK_LENGTH];
        data2[13..45].copy_from_slice(&needle);
        assert!(search_hash(&data2, &hash, 32).is_none());
    }
}
