//! A least-recently-used map bounded by the summed (estimated) size of its values.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

struct Entry<V> {
    value: V,
    size: usize,
    tick: u64,
}

/// LRU map bounded by a byte budget. Inserting past the budget evicts least recently used entries
/// (never the entry just inserted).
pub struct SizedLru<K, V> {
    map: HashMap<K, Entry<V>>,
    order: BTreeMap<u64, K>,
    tick: u64,
    used: usize,
    budget: usize,
}

impl<K: Hash + Eq + Clone, V> SizedLru<K, V> {
    /// New empty map with a size budget in bytes.
    pub fn new(budget: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: BTreeMap::new(),
            tick: 0,
            used: 0,
            budget,
        }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// True when empty.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Sum of the entry sizes.
    pub fn used(&self) -> usize {
        self.used
    }

    /// The size budget.
    pub fn budget(&self) -> usize {
        self.budget
    }

    /// Change the budget; call [`Self::evict`] afterwards to apply it.
    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// True if `k` is present (does not touch).
    pub fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }

    /// Look up and mark as most recently used.
    pub fn get(&mut self, k: &K) -> Option<&V> {
        let t = self.next_tick();
        let e = self.map.get_mut(k)?;
        self.order.remove(&e.tick);
        e.tick = t;
        self.order.insert(t, k.clone());
        Some(&e.value)
    }

    /// Look up without changing the recency.
    pub fn peek(&self, k: &K) -> Option<&V> {
        self.map.get(k).map(|e| &e.value)
    }

    /// Remove an entry.
    pub fn remove(&mut self, k: &K) -> Option<V> {
        let e = self.map.remove(k)?;
        self.order.remove(&e.tick);
        self.used -= e.size;
        Some(e.value)
    }

    /// Remove everything.
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.used = 0;
    }

    /// Insert (replacing an existing value) as most recently used and evict old entries until the
    /// budget is met. Returns the evicted entries.
    pub fn insert(&mut self, k: K, v: V, size: usize) -> Vec<(K, V)> {
        self.remove(&k);
        let t = self.next_tick();
        self.order.insert(t, k.clone());
        self.map.insert(
            k,
            Entry {
                value: v,
                size,
                tick: t,
            },
        );
        self.used += size;
        self.evict()
    }

    /// Evict least recently used entries until `used <= budget`, keeping at least the most
    /// recently used entry.
    pub fn evict(&mut self) -> Vec<(K, V)> {
        let mut out = Vec::new();
        while self.used > self.budget && self.map.len() > 1 {
            let Some((&t, _)) = self.order.iter().next() else {
                break;
            };
            let k = self.order.remove(&t).expect("tick present");
            if let Some(e) = self.map.remove(&k) {
                self.used -= e.size;
                out.push((k, e.value));
            }
        }
        out
    }

    /// Keys from least to most recently used.
    pub fn keys_lru(&self) -> impl Iterator<Item = &K> {
        self.order.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used_by_size() {
        let mut c: SizedLru<u32, &str> = SizedLru::new(100);
        assert!(c.insert(1, "a", 40).is_empty());
        assert!(c.insert(2, "b", 40).is_empty());
        // touch 1 so that 2 is the oldest
        assert_eq!(c.get(&1), Some(&"a"));
        let ev = c.insert(3, "c", 40);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].0, 2);
        assert_eq!(c.used(), 80);
        assert!(c.contains(&1) && c.contains(&3) && !c.contains(&2));
    }

    #[test]
    fn large_item_evicts_many_but_survives() {
        let mut c: SizedLru<u32, u32> = SizedLru::new(100);
        for i in 0..5 {
            c.insert(i, i, 20);
        }
        assert_eq!(c.used(), 100);
        let ev = c.insert(10, 10, 90);
        // 80 bytes must go: the four oldest 20 byte items and one more
        assert_eq!(
            ev.iter().map(|e| e.0).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 4]
        );
        assert_eq!(c.len(), 1);
        // an item bigger than the whole budget is kept alone
        let ev = c.insert(11, 11, 500);
        assert_eq!(ev.len(), 1);
        assert_eq!(c.len(), 1);
        assert_eq!(c.used(), 500);
    }

    #[test]
    fn replace_and_remove_adjust_size() {
        let mut c: SizedLru<&str, u8> = SizedLru::new(50);
        c.insert("a", 1, 30);
        c.insert("a", 2, 10);
        assert_eq!(c.used(), 10);
        assert_eq!(c.peek(&"a"), Some(&2));
        assert_eq!(c.remove(&"a"), Some(2));
        assert_eq!(c.used(), 0);
        assert!(c.is_empty());
    }

    #[test]
    fn shrinking_budget_evicts() {
        let mut c: SizedLru<u32, u32> = SizedLru::new(1000);
        for i in 0..10 {
            c.insert(i, i, 100);
        }
        c.set_budget(300);
        let ev = c.evict();
        assert_eq!(ev.len(), 7);
        assert_eq!(c.used(), 300);
        assert_eq!(c.keys_lru().copied().collect::<Vec<_>>(), vec![7, 8, 9]);
    }
}
