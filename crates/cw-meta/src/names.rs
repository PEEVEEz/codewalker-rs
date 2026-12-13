//! Meta name table (`MetaNames.cs`): hash -> name for the ~20000 names CodeWalker knows.

use std::collections::HashMap;
use std::sync::OnceLock;

use cw_core::JenkIndex;

static NAMES_TXT: &str = include_str!("../../../data/metanames.txt");
static TABLE: OnceLock<HashMap<u32, &'static str>> = OnceLock::new();

fn table() -> &'static HashMap<u32, &'static str> {
    TABLE.get_or_init(|| {
        let mut m = HashMap::with_capacity(21000);
        for line in NAMES_TXT.lines() {
            let line = line.trim();
            if let Some((h, name)) = line.split_once(' ')
                && let Ok(h) = h.parse::<u32>()
            {
                let name = name.trim();
                let name = name.strip_prefix('@').unwrap_or(name);
                m.entry(h).or_insert(name);
            }
        }
        m
    })
}

/// Look up a name in the embedded meta names table (`MetaNames.TryGetString`).
pub fn meta_name(hash: u32) -> Option<&'static str> {
    table().get(&hash).copied()
}

/// Insert every known meta name into the global [`JenkIndex`] so that hashes display by name.
/// Returns the number of names registered.
pub fn register_meta_names() -> usize {
    let idx = JenkIndex::global();
    let t = table();
    for (h, n) in t.iter() {
        idx.insert(*h, n);
    }
    t.len()
}

/// `MetaXmlBase.HashString(MetaName)`: meta names first, then the global index, else `hash_XXXXXXXX`.
/// A zero hash gives an empty string.
pub fn hash_string_name(h: u32) -> String {
    if h == 0 {
        return String::new();
    }
    if let Some(s) = meta_name(h) {
        return s.to_string();
    }
    if let Some(s) = JenkIndex::global().get(h)
        && !s.is_empty()
    {
        return s;
    }
    format!("hash_{h:08X}")
}

/// `MetaXmlBase.HashString(MetaHash)`: global index first, then meta names, else `hash_XXXXXXXX`.
pub fn hash_string(h: u32) -> String {
    if h == 0 {
        return String::new();
    }
    if let Some(s) = JenkIndex::global().get(h)
        && !s.is_empty()
    {
        return s;
    }
    if let Some(s) = meta_name(h) {
        return s.to_string();
    }
    format!("hash_{h:08X}")
}

/// Hash a CodeWalker `MetaName` identifier (case-sensitive joaat), usable in `const` context.
pub const fn mn(name: &str) -> u32 {
    cw_core::joaat(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_load_and_match_joaat() {
        assert_eq!(meta_name(mn("CMapData")), Some("CMapData"));
        assert_eq!(meta_name(mn("color")), Some("color"));
        assert!(register_meta_names() > 10000);
        assert_eq!(hash_string_name(0), "");
        assert_eq!(
            hash_string_name(0x12345678 ^ 0x1),
            format!("hash_{:08X}", 0x12345678u32 ^ 1)
        );
    }
}
