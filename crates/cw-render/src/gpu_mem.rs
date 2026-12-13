//! GPU memory management of the renderer: byte accounting of models and textures, the texture
//! cache budget and out of memory handling (CodeWalker `RenderableCache`).
//!
//! Textures shared between models (those with a cache key) live in an LRU cache ([`TexCache`])
//! next to the models that use them. A model holds an `Arc` of every texture it draws, so a
//! texture is only ever evicted when no model uses it and no model can bind a freed texture.
//! The app evicts models by byte budget ([`Renderer::gpu_memory`]), which releases their textures.
//! Allocations run inside `OutOfMemory` error scopes: a model that does not fit is not created
//! (its id is not in the renderer, so instances are skipped) instead of panicking inside wgpu.

use eframe::wgpu;

use super::*;
use crate::gpu_cache::{GpuMemory, pop_scope};

/// Drop `item` on a background thread. Destroying GPU resources is slow (driver calls, memory
/// frees): an eviction of a few hundred models and textures at once took 100-200 ms of a frame.
/// Only resources no submitted frame still needs go here (wgpu keeps those alive anyway).
pub(crate) fn retire<T: Send + 'static>(item: T) {
    use std::sync::OnceLock;
    use std::sync::mpsc::{Sender, channel};
    type Item = Box<dyn Send>;
    static TX: OnceLock<Option<Sender<Item>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel::<Item>();
        std::thread::Builder::new()
            .name("cw-render drop".into())
            .spawn(move || {
                for item in rx {
                    drop(item);
                }
            })
            .ok()
            .map(|_| tx)
    });
    let item: Item = Box::new(item);
    // without the thread (or after it ended) drop here
    if let Some(tx) = tx {
        let _ = tx.send(item);
    }
}

/// The wgpu error handler of the device: log instead of wgpu's default (panic). Validation
/// errors stay visible as errors.
pub(super) fn install_error_handler(device: &wgpu::Device) {
    device.on_uncaptured_error(Arc::new(|e: wgpu::Error| match e {
        wgpu::Error::OutOfMemory { .. } => {
            log::error!("wgpu: out of GPU memory: {e}");
        }
        wgpu::Error::Validation { .. } => log::error!("wgpu validation error: {e}"),
        _ => log::error!("wgpu error: {e}"),
    }));
}

impl Renderer {
    /// Upload a model and return its handle. Invalid triangles (out of range indices) are dropped,
    /// missing normals are generated.
    ///
    /// If the GPU runs out of memory the idle cached textures are dropped and the upload is
    /// tried once more; if that fails too the returned id is not valid
    /// ([`Renderer::has_model`] is false, instances using it are skipped) and
    /// [`GpuMemory::oom_events`] counts it.
    pub fn upload_model(&mut self, input: &ModelInput) -> ModelId {
        self.upload_model_with(input, None)
    }

    /// [`Renderer::upload_model`] of a model whose geometry and textures a worker thread
    /// created with [`Uploader::prepare`](super::Uploader::prepare) (`extras`: the render mode
    /// streams it was prepared with, used again if the worker's allocations failed).
    pub fn upload_prepared(
        &mut self,
        input: &ModelInput,
        prepared: super::PreparedModel,
        extras: Vec<crate::input::MeshExtras>,
    ) -> ModelId {
        self.rm.upload_extras = extras;
        let id = self.upload_model_with(input, Some(prepared));
        self.rm.upload_extras = Vec::new();
        id
    }

    fn upload_model_with(
        &mut self,
        input: &ModelInput,
        prepared: Option<super::PreparedModel>,
    ) -> ModelId {
        let mut geo = prepared.filter(|p| !p.failed).map(|p| {
            self.pending_textures = p.textures;
            p.geo
        });
        let id = self.upload_model_attempts(input, &mut geo);
        self.pending_textures.clear();
        id
    }

    fn upload_model_attempts(
        &mut self,
        input: &ModelInput,
        geo: &mut Option<super::PreparedGeometry>,
    ) -> ModelId {
        let mut attempt = 0;
        let mut reordered = false;
        loop {
            self.gpu.oom_flag = false;
            let missing_before = self.gpu.missing.len();
            let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let g = match geo.take() {
                Some(g) => g,
                None => self.uploader().geometry(input, &self.rm.upload_extras),
            };
            let id = self.upload_model_inner(input, &g);
            let err = pop_scope(scope);
            if err.is_none() && !self.gpu.oom_flag {
                // the converter sends a texture's pixels with the first use it meets and a cached
                // reference with the later ones, but the meshes resolve their textures in another
                // order: a reference can come before the pixels. Once the whole model is up those
                // textures are cached, so upload it again and every mesh gets them (otherwise the
                // model is dropped and converted again, the same way, every frame)
                let new_missing = &self.gpu.missing[missing_before..];
                if !reordered
                    && !new_missing.is_empty()
                    && new_missing.iter().all(|k| self.textures.has_key(*k))
                {
                    reordered = true;
                    self.gpu.missing.truncate(missing_before);
                    self.remove_model(id);
                    *geo = Some(g);
                    continue;
                }
                if self.textures.bytes() > self.gpu.texture_budget {
                    self.textures.trim(self.gpu.texture_budget);
                    retire(self.textures.take_retired());
                }
                return id;
            }
            self.gpu.oom_flag = false;
            self.gpu.oom_events += 1;
            self.remove_model(id);
            // a shared uniform may be one of the failed allocations
            self.material_bufs.clear();
            let freed = self.textures.trim_idle();
            log::warn!(
                "cw-render: out of GPU memory uploading a model ({} meshes){}; freed {} MB of idle textures",
                input.meshes.len(),
                err.map(|e| format!(": {e}")).unwrap_or_default(),
                freed >> 20
            );
            attempt += 1;
            if attempt >= 2 || freed == 0 {
                return id;
            }
            // let wgpu release the freed resources before trying again
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
    }

    /// GPU bytes of a model: the distinct buffers of its meshes, the material uniforms, the
    /// shadow copy and the textures only this model has.
    pub(super) fn measure_model(&self, meshes: &[GpuMesh], shadow: Option<&ShadowMesh>) -> u64 {
        let mut seen: Vec<wgpu::Buffer> = Vec::new();
        let mut bytes = 0u64;
        let add = |seen: &mut Vec<wgpu::Buffer>, b: &wgpu::Buffer| {
            if !seen.contains(b) {
                seen.push(b.clone());
                b.size()
            } else {
                0
            }
        };
        for m in meshes {
            bytes += add(&mut seen, &m.vertex_buf);
            bytes += add(&mut seen, &m.index_buf);
            bytes += add(&mut seen, &m.material_buf);
            if let Some((b, _)) = &m.edges {
                bytes += add(&mut seen, b);
            }
            if let Some(b) = &m.extra_vb {
                bytes += add(&mut seen, b);
            }
            if let Some(v) = &m.variant
                && let Some(b) = &v.extra_vb
            {
                bytes += add(&mut seen, b);
            }
            if let Some(s) = &m.skin {
                bytes += s.gpu_bytes();
            }
            let variant_tex = m.variant.iter().flat_map(|v| v._textures.iter());
            for t in m._textures.iter().chain(variant_tex) {
                // not in the cache and not a placeholder: private to this model
                if Arc::strong_count(t) == 1 {
                    bytes += t.bytes;
                }
            }
        }
        if let Some(s) = shadow {
            bytes += add(&mut seen, &s.vertex_buf);
            bytes += add(&mut seen, &s.index_buf);
        }
        bytes
    }

    /// GPU bytes of one model.
    pub fn model_bytes(&self, id: ModelId) -> Option<u64> {
        self.models.get(&id).map(|m| m.bytes)
    }

    /// The GPU memory the renderer counted (models, textures, evictions, out of memory errors).
    pub fn gpu_memory(&self) -> GpuMemory {
        let t = self.textures.stats();
        GpuMemory {
            models: self.models.len(),
            model_bytes: self.gpu.model_bytes,
            textures: t.count,
            texture_bytes: t.bytes,
            idle_textures: t.idle_count,
            idle_texture_bytes: t.idle_bytes,
            textures_evicted: t.evicted,
            texture_bytes_evicted: t.evicted_bytes,
            oom_events: self.gpu.oom_events,
        }
    }

    /// Byte budget of the shared texture cache (CodeWalker `GPUTextureCacheSize`).
    pub fn set_texture_budget(&mut self, bytes: u64) {
        self.gpu.texture_budget = bytes;
    }

    /// The byte budget of the shared texture cache.
    pub fn texture_budget(&self) -> u64 {
        self.gpu.texture_budget
    }

    /// Evict idle cached textures (least recently used first) until the cache is within its
    /// budget. Returns the keys evicted since the last call, so the caller can forget it
    /// uploaded them. Textures a model uses are never evicted.
    pub fn trim_textures(&mut self) -> Vec<u64> {
        self.textures.trim(self.gpu.texture_budget);
        retire(self.textures.take_retired());
        self.textures.take_evicted()
    }

    /// The keys of the textures evicted since the last call (by [`Renderer::trim_textures`] or
    /// while uploading), so the caller can forget it uploaded them.
    pub fn take_evicted_textures(&mut self) -> Vec<u64> {
        self.textures.take_evicted()
    }

    /// Keys models asked for as cached references (`TextureInput::cached`) that were no longer
    /// cached when the model was uploaded: those models drew a placeholder, convert them again
    /// with the pixel data of these textures.
    pub fn take_missing_textures(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.gpu.missing)
    }
}
