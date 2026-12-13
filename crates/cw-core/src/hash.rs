use std::fmt;

/// Jenkins one-at-a-time hash of raw bytes (what GTA V calls `joaat`).
#[inline]
pub const fn joaat_bytes(data: &[u8]) -> u32 {
    let mut h: u32 = 0;
    let mut i = 0;
    while i < data.len() {
        h = h.wrapping_add(data[i] as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h = h.wrapping_add(h << 15);
    h
}

/// Hash of a string as-is (UTF-8 bytes). Matches CodeWalker `JenkHash.GenHash(text)`
/// for ASCII input.
#[inline]
pub const fn joaat(text: &str) -> u32 {
    joaat_bytes(text.as_bytes())
}

/// Hash of the ASCII-lowercased string. Most game names (models, textures,
/// archetypes) are hashed lowercase.
#[inline]
pub fn joaat_lower(text: &str) -> u32 {
    let mut h: u32 = 0;
    for &b in text.as_bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h = h.wrapping_add(h << 15);
    h
}

/// A 32-bit name hash. Displays as the known string (via [`crate::JenkIndex`])
/// or as `hash_XXXXXXXX` like CodeWalker does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
#[repr(transparent)]
pub struct MetaHash(pub u32);

impl MetaHash {
    pub const NONE: MetaHash = MetaHash(0);

    pub fn from_str_lower(s: &str) -> Self {
        let h = joaat_lower(s);
        crate::JenkIndex::global().insert(h, s);
        MetaHash(h)
    }

    /// Known string for this hash, if any.
    pub fn name(&self) -> Option<String> {
        crate::JenkIndex::global().get(self.0)
    }

    pub fn is_zero(&self) -> bool {
        self.0 == 0
    }
}

impl From<u32> for MetaHash {
    fn from(v: u32) -> Self {
        MetaHash(v)
    }
}

impl fmt::Display for MetaHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 == 0 {
            return f.write_str("");
        }
        match self.name() {
            Some(s) => f.write_str(&s),
            None => write!(f, "hash_{:08X}", self.0),
        }
    }
}

impl fmt::Debug for MetaHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MetaHash({:#010x} \"{}\")", self.0, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_hashes() {
        // Well-known GTA V hashes.
        assert_eq!(joaat("adder"), 0xB779A091);
        assert_eq!(joaat_lower("ADDER"), 0xB779A091);
        assert_eq!(joaat(""), 0);
    }
}
