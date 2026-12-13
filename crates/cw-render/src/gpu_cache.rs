//! GPU memory bookkeeping: an LRU cache of shared textures with a byte budget, and the memory
//! numbers the app shows (CodeWalker `RenderableCache`: separate geometry and texture caches with
//! byte limits, least recently used items go first).
//!
//! The cache holds one [`Arc`] of every shared texture; models hold their own. A texture is *idle*
//! when the cache holds the only reference ([`Arc::strong_count`] is 1): no model can draw it, so
//! it can be freed without any model ever binding a freed texture. Only idle entries are evicted
//! (least recently used first); a texture a model still uses is never touched.

use std::collections::HashMap;
use std::sync::Arc;

/// Cache key: texture key and whether it was uploaded as sRGB.
pub type TexKey = (u64, bool);

struct Entry<V> {
    tex: Arc<V>,
    bytes: u64,
    /// Tick of the last use (lookup, insert, or seen in use by a model at a [`TexCache::trim`]).
    last_used: u64,
}

/// Counters of a [`TexCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TexCacheStats {
    /// Textures in the cache.
    pub count: usize,
    /// Bytes of all cached textures (in use and idle).
    pub bytes: u64,
    /// Textures only the cache holds.
    pub idle_count: usize,
    /// Bytes of the idle textures.
    pub idle_bytes: u64,
    /// Textures evicted so far.
    pub evicted: u64,
    /// Bytes of the evicted textures so far.
    pub evicted_bytes: u64,
}

/// Shared textures by key with LRU eviction of the idle ones.
pub struct TexCache<V> {
    map: HashMap<TexKey, Entry<V>>,
    bytes: u64,
    tick: u64,
    evicted: u64,
    evicted_bytes: u64,
    /// Keys evicted since the last [`TexCache::take_evicted`] (capped).
    evicted_keys: Vec<u64>,
    /// Textures [`TexCache::trim`] evicted, until [`TexCache::take_retired`] (the renderer
    /// frees them on a background thread).
    retired: Vec<Arc<V>>,
}

/// Evicted keys remembered for [`TexCache::take_evicted`].
const MAX_EVICTED_KEYS: usize = 1 << 17;

impl<V> Default for TexCache<V> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            bytes: 0,
            tick: 0,
            evicted: 0,
            evicted_bytes: 0,
            evicted_keys: Vec::new(),
            retired: Vec::new(),
        }
    }
}

impl<V> TexCache<V> {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of cached textures.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// True if nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Bytes of all cached textures.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// True if this key is cached with either sRGB variant.
    pub fn has_key(&self, key: u64) -> bool {
        self.map.contains_key(&(key, true)) || self.map.contains_key(&(key, false))
    }

    /// Look a texture up and mark it as used.
    pub fn get(&mut self, key: TexKey) -> Option<Arc<V>> {
        self.tick += 1;
        let t = self.tick;
        self.map.get_mut(&key).map(|e| {
            e.last_used = t;
            e.tex.clone()
        })
    }

    /// Add a texture of `bytes` bytes (replaces and un-counts an entry with the same key).
    pub fn insert(&mut self, key: TexKey, tex: Arc<V>, bytes: u64) {
        self.tick += 1;
        if let Some(old) = self.map.insert(
            key,
            Entry {
                tex,
                bytes,
                last_used: self.tick,
            },
        ) {
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
    }

    /// Drop both variants of a key (models using them keep their references).
    pub fn remove_key(&mut self, key: u64) {
        for srgb in [true, false] {
            if let Some(e) = self.map.remove(&(key, srgb)) {
                self.bytes -= e.bytes;
            }
        }
    }

    /// Drop everything (models using textures keep their references).
    pub fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }

    /// Counters, including how many bytes only the cache holds.
    pub fn stats(&self) -> TexCacheStats {
        let (mut idle_count, mut idle_bytes) = (0, 0);
        for e in self.map.values() {
            if Arc::strong_count(&e.tex) == 1 {
                idle_count += 1;
                idle_bytes += e.bytes;
            }
        }
        TexCacheStats {
            count: self.map.len(),
            bytes: self.bytes,
            idle_count,
            idle_bytes,
            evicted: self.evicted,
            evicted_bytes: self.evicted_bytes,
        }
    }

    /// Bring the cache within `budget` bytes by dropping idle textures, least recently used
    /// first. Textures a model uses are never dropped, so the cache may stay above the budget
    /// (the caller then has to drop models). Entries seen in use are marked as used now, so
    /// "least recently used" means "longest unused by any model". When over budget it evicts
    /// down to 90 % of the budget so it does not run on every frame. Returns the bytes freed.
    pub fn trim(&mut self, budget: u64) -> u64 {
        self.tick += 1;
        let tick = self.tick;
        for e in self.map.values_mut() {
            if Arc::strong_count(&e.tex) > 1 {
                e.last_used = tick;
            }
        }
        if self.bytes <= budget {
            return 0;
        }
        let target = budget - budget / 10;
        let mut idle: Vec<(u64, TexKey)> = self
            .map
            .iter()
            .filter(|(_, e)| Arc::strong_count(&e.tex) == 1)
            .map(|(k, e)| (e.last_used, *k))
            .collect();
        idle.sort_unstable();
        let mut freed = 0;
        for (_, k) in idle {
            if self.bytes <= target {
                break;
            }
            if let Some(e) = self.map.remove(&k) {
                self.bytes -= e.bytes;
                freed += e.bytes;
                self.evicted += 1;
                self.evicted_bytes += e.bytes;
                if self.evicted_keys.len() < MAX_EVICTED_KEYS {
                    self.evicted_keys.push(k.0);
                }
                self.retired.push(e.tex);
            }
        }
        freed
    }

    /// The textures [`TexCache::trim`] evicted since the last call (to be dropped by the
    /// caller, which can do it on another thread).
    pub fn take_retired(&mut self) -> Vec<Arc<V>> {
        std::mem::take(&mut self.retired)
    }

    /// Drop every idle texture (low memory), returns the bytes freed.
    pub fn trim_idle(&mut self) -> u64 {
        let idle: Vec<TexKey> = self
            .map
            .iter()
            .filter(|(_, e)| Arc::strong_count(&e.tex) == 1)
            .map(|(k, _)| *k)
            .collect();
        let mut freed = 0;
        for k in idle {
            if let Some(e) = self.map.remove(&k) {
                self.bytes -= e.bytes;
                freed += e.bytes;
                self.evicted += 1;
                self.evicted_bytes += e.bytes;
                if self.evicted_keys.len() < MAX_EVICTED_KEYS {
                    self.evicted_keys.push(k.0);
                }
            }
        }
        freed
    }

    /// The keys evicted since the last call (so the caller can forget it uploaded them).
    pub fn take_evicted(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.evicted_keys)
    }
}

/// Default byte budget of the shared texture cache (CodeWalker `GPUTextureCacheSize`, 1 GB).
pub const DEFAULT_TEXTURE_BUDGET: u64 = 1 << 30;

/// The renderer's byte accounting and out of memory bookkeeping.
pub(crate) struct Acct {
    /// Bytes of all uploaded models.
    pub model_bytes: u64,
    /// Budget of the shared texture cache, see [`TexCache::trim`].
    pub texture_budget: u64,
    /// Out of memory errors met.
    pub oom_events: u64,
    /// Set while an upload runs when one of its allocations ran out of memory.
    pub oom_flag: bool,
    /// Keys a model asked for as cached references (no pixel data) that were not cached any more.
    pub missing: Vec<u64>,
}

impl Default for Acct {
    fn default() -> Self {
        Self {
            model_bytes: 0,
            texture_budget: DEFAULT_TEXTURE_BUDGET,
            oom_events: 0,
            oom_flag: false,
            missing: Vec::new(),
        }
    }
}

/// Pop an error scope. wgpu's native backends resolve the future at once; if it were not ready
/// there is no error to report yet and `None` is returned.
pub(crate) fn pop_scope(guard: eframe::wgpu::ErrorScopeGuard) -> Option<eframe::wgpu::Error> {
    let mut fut = std::pin::pin!(guard.pop());
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match fut.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(e) => e,
        std::task::Poll::Pending => None,
    }
}

/// GPU memory in use, as counted by the renderer (buffers and textures it created for models;
/// not the render targets, not the effect batches such as grass).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuMemory {
    /// Models uploaded.
    pub models: usize,
    /// Bytes of the models: vertex / index / shadow / extra buffers, material uniforms and the
    /// textures private to a model.
    pub model_bytes: u64,
    /// Shared textures cached.
    pub textures: usize,
    /// Bytes of the shared textures (in use and idle).
    pub texture_bytes: u64,
    /// Shared textures no model uses (kept for reuse, evicted first).
    pub idle_textures: usize,
    /// Bytes of the idle textures.
    pub idle_texture_bytes: u64,
    /// Textures evicted from the cache so far.
    pub textures_evicted: u64,
    /// Bytes of the evicted textures so far.
    pub texture_bytes_evicted: u64,
    /// Out of memory errors met while uploading (those uploads were dropped).
    pub oom_events: u64,
}

impl GpuMemory {
    /// All bytes counted.
    pub fn total(&self) -> u64 {
        self.model_bytes + self.texture_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex(c: &mut TexCache<u32>, key: u64, bytes: u64) -> Arc<u32> {
        let t = Arc::new(key as u32);
        c.insert((key, true), t.clone(), bytes);
        t
    }

    #[test]
    fn counts_bytes() {
        let mut c = TexCache::new();
        let a = tex(&mut c, 1, 100);
        tex(&mut c, 2, 50);
        assert_eq!(c.bytes(), 150);
        assert_eq!(c.len(), 2);
        // replacing a key does not count twice
        c.insert((1, true), a, 120);
        assert_eq!(c.bytes(), 170);
        c.remove_key(1);
        assert_eq!(c.bytes(), 50);
        assert!(c.has_key(2) && !c.has_key(1));
        c.clear();
        assert_eq!((c.bytes(), c.len()), (0, 0));
    }

    #[test]
    fn idle_means_only_the_cache_holds_it() {
        let mut c = TexCache::new();
        let held = tex(&mut c, 1, 100);
        tex(&mut c, 2, 60);
        let s = c.stats();
        assert_eq!((s.count, s.idle_count, s.idle_bytes), (2, 1, 60));
        drop(held);
        assert_eq!(c.stats().idle_count, 2);
    }

    #[test]
    fn trim_evicts_idle_lru_first_and_never_a_used_texture() {
        let mut c = TexCache::new();
        let used = tex(&mut c, 1, 100); // oldest, but a model holds it
        tex(&mut c, 2, 100); // idle, older
        tex(&mut c, 3, 100); // idle, newer
        // looking 2 up makes 3 the least recently used idle texture
        drop(c.get((2, true)));
        let freed = c.trim(250);
        // 300 > 250: down to 225, so one idle texture goes: 3
        assert_eq!(freed, 100);
        assert!(!c.has_key(3) && c.has_key(2) && c.has_key(1));
        assert_eq!(c.take_evicted(), vec![3]);
        assert!(c.take_evicted().is_empty());
        // everything left is in use or needed: shrinking to 10 frees only the idle one
        c.trim(10);
        assert!(c.has_key(1) && !c.has_key(2));
        assert_eq!(c.bytes(), 100);
        assert_eq!(Arc::strong_count(&used), 2);
        let s = c.stats();
        assert_eq!((s.evicted, s.evicted_bytes), (2, 200));
    }

    #[test]
    fn released_texture_counts_as_recently_used() {
        let mut c = TexCache::new();
        let a = tex(&mut c, 1, 100);
        tex(&mut c, 2, 100);
        tex(&mut c, 3, 100);
        // a model holds 1 during a trim ...
        c.trim(1000);
        // ... then lets go: 1 was seen in use after 2 and 3 were inserted, so 2 goes first
        drop(a);
        c.trim(250);
        assert!(c.has_key(1) && c.has_key(3) && !c.has_key(2));
    }

    #[test]
    fn under_budget_nothing_is_evicted() {
        let mut c = TexCache::new();
        tex(&mut c, 1, 100);
        assert_eq!(c.trim(100), 0);
        assert_eq!(c.trim(u64::MAX), 0);
        assert!(c.has_key(1));
        assert_eq!(c.trim_idle(), 100);
        assert!(c.is_empty());
    }

    #[test]
    fn both_variants_are_separate_entries() {
        let mut c = TexCache::new();
        c.insert((7, true), Arc::new(0u32), 10);
        c.insert((7, false), Arc::new(0u32), 20);
        assert_eq!(c.len(), 2);
        assert!(c.get((7, true)).is_some() && c.get((7, false)).is_some());
        c.remove_key(7);
        assert_eq!(c.bytes(), 0);
    }
}
