//! Small helpers.

use std::collections::HashMap;
use std::hash::Hash;

/// A dictionary that iterates like a .NET `Dictionary<K, V>`: insertion order, replacing a value
/// keeps the position and a removed slot is reused by the next insertion. The order matters when
/// later entries override earlier ones (DLC override order).
#[derive(Clone, Debug)]
pub struct CsDict<K, V> {
    entries: Vec<Option<(K, V)>>,
    map: HashMap<K, usize>,
    free: Vec<usize>,
}

impl<K, V> Default for CsDict<K, V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            map: HashMap::new(),
            free: Vec::new(),
        }
    }
}

impl<K: Hash + Eq + Clone, V> CsDict<K, V> {
    /// Empty dictionary.
    pub fn new() -> Self {
        Self::default()
    }

    /// Remove all entries.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.map.clear();
        self.free.clear();
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// True when empty.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `dict[key] = value`.
    pub fn insert(&mut self, key: K, value: V) {
        if let Some(&i) = self.map.get(&key) {
            if let Some(e) = self.entries[i].as_mut() {
                e.1 = value;
            }
            return;
        }
        let i = match self.free.pop() {
            Some(i) => i,
            None => {
                self.entries.push(None);
                self.entries.len() - 1
            }
        };
        self.entries[i] = Some((key.clone(), value));
        self.map.insert(key, i);
    }

    /// `dict.Remove(key)`.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let i = self.map.remove(key)?;
        let e = self.entries[i].take();
        self.free.push(i);
        e.map(|(_, v)| v)
    }

    /// Lookup.
    pub fn get(&self, key: &K) -> Option<&V> {
        let i = *self.map.get(key)?;
        self.entries[i].as_ref().map(|e| &e.1)
    }

    /// True if present.
    pub fn contains_key(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Iterate `(key, value)` in .NET order.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries
            .iter()
            .filter_map(|e| e.as_ref().map(|(k, v)| (k, v)))
    }

    /// Iterate values in .NET order.
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, v)| v)
    }
}

/// Estimated parsed size of a file in the cache, derived from the archive entry size.
pub fn estimate_size(entry_size: u64, factor: f32) -> usize {
    ((entry_size as f32 * factor) as usize).max(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotnet_dictionary_order() {
        let mut d: CsDict<&str, i32> = CsDict::new();
        d.insert("a", 1);
        d.insert("b", 2);
        d.insert("c", 3);
        d.insert("a", 10); // replace keeps position
        assert_eq!(
            d.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(d.remove(&"b"), Some(2));
        d.insert("d", 4); // reuses the freed slot
        assert_eq!(
            d.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            ["a", "d", "c"]
        );
        assert_eq!(d.get(&"a"), Some(&10));
        assert_eq!(d.len(), 3);
    }
}
