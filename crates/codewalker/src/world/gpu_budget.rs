//! GPU memory limits of the world view (CodeWalker `RenderableCache`): a geometry limit and a
//! texture limit in bytes (settings "Geometry cache" / "Texture cache"), a minimum time a model
//! stays loaded after it was last drawn ("GPU cache time") and a minimum time between unload
//! passes ("GPU flush time").
//!
//! CodeWalker refuses to load an item when its cache is full and unloads every item that was not
//! used for the cache time. Here a model is only unloaded when a limit is exceeded, least recently
//! used first and never one used within the cache time, so flying back and forth finds the
//! models still loaded. Textures are shared: the renderer keeps them in an LRU cache with its own
//! byte budget (`Renderer::trim_textures`) and frees the ones no model uses; evicting models
//! releases the textures only they use.

use std::time::{Duration, Instant};

use crate::settings::Settings;

/// Limits and bookkeeping of the world view's GPU memory.
pub struct GpuBudget {
    /// Geometry limit in bytes (all model buffers, shadow copies and uniforms).
    pub geometry: u64,
    /// Texture limit in bytes.
    pub texture: u64,
    /// A model used this recently is not evicted.
    pub cache_time: Duration,
    /// Minimum time between unload passes.
    pub flush: Duration,
    last_flush: Instant,
    /// `GpuMemory::oom_events` already answered.
    oom_seen: u64,
    /// The limits are multiplied by this after an out of memory error.
    pub scale: f32,
    /// Uploads wait until this frame.
    pub pause_until: u64,
    /// Ignore the settings and the limits (the behaviour before the limits existed, used by
    /// the memory benchmark to measure the difference).
    pub unlimited: bool,
    /// Models evicted because of the limits so far.
    pub models_evicted: u64,
    /// Bytes of the models evicted so far.
    pub model_bytes_evicted: u64,
}

impl Default for GpuBudget {
    fn default() -> Self {
        Self {
            geometry: u64::from(crate::settings::DEFAULT_GEOMETRY_CACHE_MB) << 20,
            texture: u64::from(crate::settings::DEFAULT_TEXTURE_CACHE_MB) << 20,
            cache_time: Duration::from_secs(1),
            flush: Duration::from_millis(100),
            last_flush: Instant::now(),
            oom_seen: 0,
            scale: 1.0,
            pause_until: 0,
            unlimited: false,
            models_evicted: 0,
            model_bytes_evicted: 0,
        }
    }
}

impl GpuBudget {
    /// Take the limits of the settings.
    pub fn apply(&mut self, s: &Settings) {
        if self.unlimited {
            self.geometry = u64::MAX / 4;
            self.texture = u64::MAX / 4;
            return;
        }
        self.geometry = u64::from(s.gpu_geometry_cache_mb.clamp(256, 4096)) << 20;
        self.texture = u64::from(s.gpu_texture_cache_mb.clamp(256, 8192)) << 20;
        self.cache_time = Duration::from_secs_f32(s.gpu_cache_time.clamp(0.1, 10.0));
        self.flush = Duration::from_secs_f32(s.gpu_flush_time.clamp(0.01, 10.0));
    }

    /// The geometry limit with the out of memory scale applied.
    pub fn geometry_limit(&self) -> u64 {
        (self.geometry as f64 * self.scale as f64) as u64
    }

    /// The texture limit with the out of memory scale applied.
    pub fn texture_limit(&self) -> u64 {
        (self.texture as f64 * self.scale as f64) as u64
    }

    /// True when it is time for an unload pass.
    pub fn flush_due(&mut self, now: Instant) -> bool {
        if now.duration_since(self.last_flush) >= self.flush {
            self.last_flush = now;
            true
        } else {
            false
        }
    }

    /// React to new out of memory errors of the renderer: smaller limits and a short pause of
    /// the uploads. Returns true when there were new ones.
    pub fn note_oom(&mut self, oom_events: u64, frame: u64) -> bool {
        if oom_events <= self.oom_seen {
            return false;
        }
        self.oom_seen = oom_events;
        self.scale = (self.scale * 0.8).max(0.3);
        self.pause_until = frame + 60;
        true
    }
}

/// The least recently used of `cands` (`(id, last use, bytes)`) that were not used within
/// `min_age`, oldest first, until their bytes reach `need_bytes` and there are at least
/// `min_count` of them (or no candidates are left).
pub fn pick_victims<K: Copy>(
    cands: &[(K, Instant, u64)],
    now: Instant,
    min_age: Duration,
    need_bytes: u64,
    min_count: usize,
) -> Vec<K> {
    let mut old: Vec<&(K, Instant, u64)> = cands
        .iter()
        .filter(|c| now.saturating_duration_since(c.1) >= min_age)
        .collect();
    old.sort_by_key(|c| c.1);
    let (mut bytes, mut out) = (0u64, Vec::new());
    for c in old {
        if bytes >= need_bytes && out.len() >= min_count {
            break;
        }
        bytes += c.2;
        out.push(c.0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn victims_are_the_oldest_unused_models() {
        let t0 = Instant::now();
        let now = t0 + Duration::from_secs(100);
        let at = |s: u64| t0 + Duration::from_secs(s);
        let cands = [
            (1u32, at(50), 100),
            (2, at(10), 100),
            (3, t0 + Duration::from_millis(99_500), 100), // used a moment ago
            (4, at(30), 100),
        ];
        // 150 bytes needed: the two oldest
        assert_eq!(
            pick_victims(&cands, now, Duration::from_secs(1), 150, 0),
            vec![2, 4]
        );
        // the recently used one is never picked, even if the need is not met
        let all = pick_victims(&cands, now, Duration::from_secs(1), 10_000, 0);
        assert_eq!(all, vec![2, 4, 1]);
        // a minimum count (texture pressure) with no byte need
        assert_eq!(
            pick_victims(&cands, now, Duration::from_secs(1), 0, 2),
            vec![2, 4]
        );
        assert!(pick_victims(&cands, now, Duration::from_secs(1), 0, 0).is_empty());
    }

    #[test]
    fn out_of_memory_shrinks_the_limits_and_pauses() {
        let mut b = GpuBudget::default();
        let g = b.geometry_limit();
        assert!(!b.note_oom(0, 10));
        assert!(b.note_oom(1, 10));
        assert!(b.geometry_limit() < g);
        assert_eq!(b.pause_until, 70);
        // the same error is not answered twice
        assert!(!b.note_oom(1, 20));
        for i in 2..30 {
            b.note_oom(i, 0);
        }
        assert!(b.scale >= 0.3);
    }

    #[test]
    fn settings_are_clamped() {
        let mut b = GpuBudget::default();
        let s = Settings {
            gpu_geometry_cache_mb: 1,
            gpu_texture_cache_mb: 999_999,
            gpu_cache_time: 0.0,
            gpu_flush_time: 100.0,
            ..Default::default()
        };
        b.apply(&s);
        assert_eq!(b.geometry, 256 << 20);
        assert_eq!(b.texture, 8192 << 20);
        assert_eq!(b.cache_time, Duration::from_secs_f32(0.1));
        assert_eq!(b.flush, Duration::from_secs(10));
    }
}
