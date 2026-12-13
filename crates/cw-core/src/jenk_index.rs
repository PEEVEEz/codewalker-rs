use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::RwLock;

use crate::hash::{joaat, joaat_lower};

/// Thread-safe dictionary mapping hashes back to strings.
///
/// Filled as files are loaded (archive entry names, archetype names, texture
/// names, meta names, user string lists) so hashes can be displayed by name.
#[derive(Default)]
pub struct JenkIndex {
    map: RwLock<HashMap<u32, String>>,
}

static GLOBAL: OnceLock<JenkIndex> = OnceLock::new();

impl JenkIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// The process-wide index.
    pub fn global() -> &'static JenkIndex {
        GLOBAL.get_or_init(JenkIndex::new)
    }

    pub fn insert(&self, hash: u32, s: &str) {
        let mut m = self.map.write();
        m.entry(hash).or_insert_with(|| s.to_string());
    }

    /// Add a string hashed both as-is and lowercased. Returns the lowercase hash.
    pub fn ensure(&self, s: &str) -> u32 {
        let hl = joaat_lower(s);
        let h = joaat(s);
        let mut m = self.map.write();
        m.entry(hl).or_insert_with(|| s.to_string());
        if h != hl {
            m.entry(h).or_insert_with(|| s.to_string());
        }
        hl
    }

    /// Add many strings at once (one lock acquisition).
    pub fn ensure_many<'a>(&self, items: impl IntoIterator<Item = &'a str>) {
        let mut m = self.map.write();
        for s in items {
            let s = s.trim();
            if s.is_empty() {
                continue;
            }
            m.entry(joaat_lower(s)).or_insert_with(|| s.to_string());
            let h = joaat(s);
            m.entry(h).or_insert_with(|| s.to_string());
        }
    }

    pub fn get(&self, hash: u32) -> Option<String> {
        self.map.read().get(&hash).cloned()
    }

    /// Known string or `hash_XXXXXXXX`.
    pub fn name_or_hex(&self, hash: u32) -> String {
        self.get(hash).unwrap_or_else(|| format!("hash_{hash:08X}"))
    }

    pub fn len(&self) -> usize {
        self.map.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Snapshot of all entries (for search tools).
    pub fn entries(&self) -> Vec<(u32, String)> {
        self.map
            .read()
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect()
    }
}

/// Parse `hash_XXXXXXXX`, `0xXXXXXXXX` or a plain name into a hash.
pub fn parse_hash(text: &str) -> u32 {
    let t = text.trim();
    if let Some(hex) = t.strip_prefix("hash_").or_else(|| t.strip_prefix("0x"))
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        return v;
    }
    if t.is_empty() {
        return 0;
    }
    JenkIndex::global().ensure(t)
}
