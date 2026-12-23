//! The game file cache (`GameFileCache`): index of the installed game plus a size bounded LRU of
//! parsed files with a background loader.

use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender};
use cw_core::{Error, Result, joaat};
use cw_formats::cachedat::MapDataStoreNode;
use cw_formats::{YndFile, YnvFile};
use cw_meta::YmapFile;
use cw_resource::bounds::Bounds;
use cw_resource::drawable::{Drawable, DrawableDictionary};
use cw_resource::frag::FragType;
use cw_resource::texture::TextureDictionary;
use cw_rpf::{EntryRef, RpfManager};
use parking_lot::{Condvar, Mutex, RwLock};

use crate::archetype::Archetype;
use crate::index::{
    GameIndex, GlobalIndex, RESIDENT_TXDS, build_game_index, build_global, read_raw_resource,
    read_ymap,
};
use crate::lru::SizedLru;
use crate::types::*;
use crate::util::estimate_size;

type Completed = (u64, FileKey, Result<(CachedFile, usize)>);

struct Store {
    lru: SizedLru<FileKey, CachedFile>,
    /// Requested but not yet completed keys with the frame of the latest request.
    pending: HashMap<FileKey, u64>,
    failed: HashMap<FileKey, Arc<str>>,
    frame: u64,
}

struct Shared {
    rpf: Arc<RpfManager>,
    options: RwLock<CacheOptions>,
    /// Generation counter + the current index.
    index: RwLock<(u64, Arc<GameIndex>)>,
    store: Mutex<Store>,
    queue: Mutex<VecDeque<FileKey>>,
    cv: Condvar,
    done_tx: Sender<Completed>,
    done_rx: Receiver<Completed>,
    shutdown: AtomicBool,
}

/// Counters of the cache state.
#[derive(Clone, Copy, Debug, Default)]
pub struct CacheStats {
    /// Parsed files held.
    pub files: usize,
    /// Estimated bytes used.
    pub used_bytes: usize,
    /// Budget in bytes.
    pub budget_bytes: usize,
    /// Requests waiting or in flight.
    pub pending: usize,
    /// Files that failed to load.
    pub failed: usize,
}

/// Parsed game file cache with DLC aware indexing (C# `GameFileCache`). Cheap to share by reference
/// (`Send + Sync`).
pub struct GameFileCache {
    shared: Arc<Shared>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    /// Archetypes of the project's ytyp files (`GameFileCache.projectArchetypes`): they win over
    /// the game's archetypes of the same hash.
    project_archetypes: RwLock<HashMap<u32, Arc<Archetype>>>,
    /// Model and texture files of the project (`GameFileCache.AddProjectFile`): they win over the
    /// game's files of the same name.
    project_files: RwLock<HashMap<FileKey, CachedFile>>,
}

fn size_factor(kind: FileKind) -> f32 {
    match kind {
        FileKind::Ydr | FileKind::Ydd | FileKind::Yft | FileKind::Ybn => 2.0,
        FileKind::Ytd => 1.2,
        FileKind::Ymap | FileKind::Ynd | FileKind::Ynv => 3.0,
    }
}

/// Read and parse the entry as `kind`; returns the file and its estimated memory size.
fn load_entry(kind: FileKind, e: &EntryRef) -> Result<(CachedFile, usize)> {
    if matches!(kind, FileKind::Ymap) {
        // ymaps may be PSO files (not RSC7 resources)
        let size = estimate_size(
            e.entry()
                .uncompressed_size()
                .unwrap_or(e.entry().get_file_size()),
            size_factor(kind),
        );
        return Ok((CachedFile::Ymap(Arc::new(read_ymap(e)?)), size));
    }
    let raw = read_raw_resource(e)?;
    let size = estimate_size(
        e.entry()
            .uncompressed_size()
            .unwrap_or(e.entry().get_file_size()),
        size_factor(kind),
    );
    let file = match kind {
        FileKind::Ydr => CachedFile::Ydr(Arc::new(Drawable::from_resource(&raw)?)),
        FileKind::Ydd => CachedFile::Ydd(Arc::new(DrawableDictionary::from_resource(&raw)?)),
        FileKind::Ytd => CachedFile::Ytd(Arc::new(TextureDictionary::from_resource(&raw)?)),
        FileKind::Yft => CachedFile::Yft(Arc::new(FragType::from_resource(&raw)?)),
        FileKind::Ybn => CachedFile::Ybn(Arc::new(Bounds::from_resource(&raw)?)),
        FileKind::Ymap => CachedFile::Ymap(Arc::new(YmapFile::from_resource(&raw)?)),
        FileKind::Ynd => CachedFile::Ynd(Arc::new(YndFile::from_resource_named(
            &raw,
            &e.entry().name,
        )?)),
        FileKind::Ynv => CachedFile::Ynv(Arc::new(YnvFile::from_resource(&raw)?)),
    };
    Ok((file, size))
}

fn load_entry_guarded(kind: FileKind, e: &EntryRef) -> Result<(CachedFile, usize)> {
    match catch_unwind(AssertUnwindSafe(|| load_entry(kind, e))) {
        Ok(r) => r,
        Err(_) => Err(Error::invalid(format!("panic while parsing {}", e.path()))),
    }
}

impl Shared {
    fn drain(&self) {
        let cur_gen = self.index.read().0;
        let mut st = None;
        while let Ok((generation, key, res)) = self.done_rx.try_recv() {
            let st = st.get_or_insert_with(|| self.store.lock());
            if generation != cur_gen {
                continue;
            }
            st.pending.remove(&key);
            match res {
                Ok((file, size)) => {
                    st.lru.insert(key, file, size);
                }
                Err(e) => {
                    log::warn!("failed to load {:?} {:08x}: {e}", key.kind, key.hash);
                    st.failed.insert(key, Arc::from(e.to_string()));
                }
            }
        }
    }

    fn index(&self) -> Arc<GameIndex> {
        self.index.read().1.clone()
    }
}

fn worker(shared: Arc<Shared>) {
    loop {
        let key = {
            let mut q = shared.queue.lock();
            loop {
                if shared.shutdown.load(Ordering::Acquire) {
                    return;
                }
                if let Some(k) = q.pop_back() {
                    break k;
                }
                shared.cv.wait(&mut q);
            }
        };
        let stale = shared.options.read().stale_request_frames;
        {
            let mut st = shared.store.lock();
            match st.pending.get(&key) {
                Some(&f) if st.frame <= f + stale => {}
                Some(_) => {
                    st.pending.remove(&key);
                    continue;
                }
                None => continue,
            }
        }
        let (generation, idx) = {
            let g = shared.index.read();
            (g.0, g.1.clone())
        };
        let res = match idx.entry(key.kind, key.hash) {
            Some(e) => load_entry_guarded(key.kind, e),
            None => Err(Error::invalid("file not found")),
        };
        let _ = shared.done_tx.send((generation, key, res));
    }
}

macro_rules! typed_access {
    ($($req:ident, $load:ident, $entry:ident, $kind:ident, $into:ident, $ty:ty;)*) => {
        impl GameFileCache {
            $(
                /// Non-blocking request: starts loading when the file is not cached yet.
                pub fn $req(&self, hash: u32) -> LoadState<Arc<$ty>> {
                    self.request(FileKind::$kind, hash).and_then(|f| match f.$into() {
                        Some(v) => LoadState::Loaded(v),
                        None => LoadState::Missing,
                    })
                }
                /// Blocking load on the calling thread (cached afterwards).
                pub fn $load(&self, hash: u32) -> LoadState<Arc<$ty>> {
                    self.load(FileKind::$kind, hash).and_then(|f| match f.$into() {
                        Some(v) => LoadState::Loaded(v),
                        None => LoadState::Missing,
                    })
                }
                /// Archive entry of the file with this short name hash.
                pub fn $entry(&self, hash: u32) -> Option<EntryRef> {
                    self.shared.index().entry(FileKind::$kind, hash).cloned()
                }
            )*
        }
    };
}

typed_access! {
    request_ydr, load_ydr, ydr_entry, Ydr, into_ydr, Drawable;
    request_ydd, load_ydd, ydd_entry, Ydd, into_ydd, DrawableDictionary;
    request_ytd, load_ytd, ytd_entry, Ytd, into_ytd, TextureDictionary;
    request_yft, load_yft, yft_entry, Yft, into_yft, FragType;
    request_ybn, load_ybn, ybn_entry, Ybn, into_ybn, Bounds;
    request_ymap, load_ymap, ymap_entry, Ymap, into_ymap, YmapFile;
    request_ynd, load_ynd, ynd_entry, Ynd, into_ynd, YndFile;
    request_ynv, load_ynv, ynv_entry, Ynv, into_ynv, YnvFile;
}

impl GameFileCache {
    /// Create the cache. Call [`Self::init`] before using it.
    pub fn new(rpf_manager: Arc<RpfManager>, options: CacheOptions) -> Self {
        let (done_tx, done_rx) = crossbeam_channel::unbounded();
        let budget = options.memory_budget_bytes;
        let shared = Arc::new(Shared {
            rpf: rpf_manager,
            options: RwLock::new(options),
            index: RwLock::new((0, Arc::new(GameIndex::default()))),
            store: Mutex::new(Store {
                lru: SizedLru::new(budget),
                pending: HashMap::new(),
                failed: HashMap::new(),
                frame: 0,
            }),
            queue: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
            done_tx,
            done_rx,
            shutdown: AtomicBool::new(false),
        });
        let n = {
            let o = shared.options.read().loader_threads;
            if o > 0 {
                o
            } else {
                std::thread::available_parallelism()
                    .map(|n| n.get().saturating_sub(1).clamp(2, 6))
                    .unwrap_or(2)
            }
        };
        let workers = (0..n)
            .filter_map(|i| {
                let s = shared.clone();
                std::thread::Builder::new()
                    .name(format!("cw-loader-{i}"))
                    .spawn(move || worker(s))
                    .ok()
            })
            .collect();
        Self {
            shared,
            workers: Mutex::new(workers),
            project_archetypes: RwLock::new(HashMap::new()),
            project_files: RwLock::new(HashMap::new()),
        }
    }

    /// The RPF manager this cache reads from.
    pub fn rpf(&self) -> &Arc<RpfManager> {
        &self.shared.rpf
    }

    /// Current options.
    pub fn options(&self) -> CacheOptions {
        self.shared.options.read().clone()
    }

    /// Snapshot of the game index (all dictionaries); cheap to clone and keep.
    pub fn index(&self) -> Arc<GameIndex> {
        self.shared.index()
    }

    /// `Init`: InitGlobal, InitDlc, InitMapDicts, InitManifestDicts, InitGtxds, InitMapCaches,
    /// InitArchetypeDicts and InitStringDicts. `progress` receives status messages.
    pub fn init(&self, progress: impl Fn(&str)) {
        let opts = self.options();
        progress("Scanning archives...");
        let old = self.shared.index();
        let global: Arc<GlobalIndex> =
            if old.global.all_rpfs.is_empty() || old.global.enable_mods != opts.enable_mods {
                Arc::new(build_global(&self.shared.rpf, opts.enable_mods))
            } else {
                old.global.clone()
            };
        let mut idx = build_game_index(&self.shared.rpf, global, &opts, &progress);
        progress("Loading resident texture dictionaries...");
        for name in RESIDENT_TXDS {
            let h = joaat(name);
            let Some(e) = idx.global.ytd.get(&h) else {
                continue;
            };
            match load_entry_guarded(FileKind::Ytd, e) {
                Ok((CachedFile::Ytd(t), _)) => {
                    for th in &t.hashes {
                        idx.texture_lookup.entry(*th).or_insert(h);
                    }
                }
                Ok(_) => {}
                Err(err) => idx.errors.push(format!("{name}.ytd: {err}")),
            }
        }
        let mut st = self.shared.store.lock();
        let mut q = self.shared.queue.lock();
        let mut ix = self.shared.index.write();
        ix.0 += 1;
        ix.1 = Arc::new(idx);
        st.lru.clear();
        st.lru.set_budget(opts.memory_budget_bytes);
        st.pending.clear();
        st.failed.clear();
        q.clear();
        progress("Done.");
    }

    /// `SetDlcLevel`: change the selected DLC pack (`None` = newest) and rebuild everything that
    /// depends on it. Cached files are dropped.
    pub fn set_dlc_level(&self, dlc_level: Option<String>, enable_dlc: bool) {
        {
            let mut o = self.shared.options.write();
            if o.dlc_level == dlc_level && o.enable_dlc == enable_dlc {
                return;
            }
            o.dlc_level = dlc_level;
            o.enable_dlc = enable_dlc;
        }
        self.init(|_| {});
    }

    /// Names of the DLC packs in load order.
    pub fn dlc_names(&self) -> Vec<String> {
        self.index().dlc_name_list.clone()
    }

    /// The selected DLC level.
    pub fn selected_dlc(&self) -> String {
        self.index().selected_dlc.clone()
    }

    /// `GetArchetype`: the project's archetype first, then the game's.
    pub fn archetype(&self, hash: u32) -> Option<Arc<Archetype>> {
        if let Some(a) = self.project_archetypes.read().get(&hash) {
            return Some(a.clone());
        }
        self.index().archetype(hash).cloned()
    }

    /// The archetype of the project's ytyp files with this hash, if there is one.
    pub fn project_archetype(&self, hash: u32) -> Option<Arc<Archetype>> {
        self.project_archetypes.read().get(&hash).cloned()
    }

    /// Replace the archetypes of the project's ytyp files (`AddProjectArchetype` /
    /// `ClearProjectArchetypes`). Returns true when something changed.
    pub fn set_project_archetypes(&self, list: Vec<Arc<Archetype>>) -> bool {
        let map: HashMap<u32, Arc<Archetype>> = list
            .into_iter()
            .filter(|a| a.hash != 0)
            .map(|a| (a.hash, a))
            .collect();
        let mut cur = self.project_archetypes.write();
        let same = cur.len() == map.len()
            && map
                .iter()
                .all(|(h, a)| cur.get(h).is_some_and(|b| Arc::ptr_eq(a, b)));
        if same {
            return false;
        }
        *cur = map;
        true
    }

    /// `GetMapNode`.
    /// Replace the project's model and texture files (ydr, ydd, yft, ytd by name hash). Returns
    /// true if the set changed (the same `Arc`s keep it unchanged).
    pub fn set_project_files(&self, files: Vec<(FileKind, u32, CachedFile)>) -> bool {
        let next: HashMap<FileKey, CachedFile> = files
            .into_iter()
            .map(|(k, h, f)| (FileKey::new(k, h), f))
            .collect();
        let mut cur = self.project_files.write();
        let same = cur.len() == next.len()
            && next
                .iter()
                .all(|(k, f)| cur.get(k).is_some_and(|c| c.same_file(f)));
        if same {
            return false;
        }
        *cur = next;
        true
    }

    /// The project's file of this kind and name, if it has one.
    pub fn project_file(&self, kind: FileKind, hash: u32) -> Option<CachedFile> {
        let files = self.project_files.read();
        if files.is_empty() {
            return None;
        }
        files.get(&FileKey::new(kind, hash)).cloned()
    }

    /// True if the project or the game has this file.
    pub fn has_file(&self, kind: FileKind, hash: u32) -> bool {
        self.project_file(kind, hash).is_some() || self.index().entry(kind, hash).is_some()
    }

    pub fn map_node(&self, hash: u32) -> Option<Arc<MapDataStoreNode>> {
        self.index().map_node(hash).cloned()
    }

    /// Per frame hook: advances the frame counter (used to drop requests nobody asks for any more),
    /// stores completed loads and evicts old files from the cache.
    pub fn begin_frame(&self) {
        self.shared.store.lock().frame += 1;
        self.shared.drain();
    }

    /// Cache counters.
    pub fn stats(&self) -> CacheStats {
        self.shared.drain();
        let st = self.shared.store.lock();
        CacheStats {
            files: st.lru.len(),
            used_bytes: st.lru.used(),
            budget_bytes: st.lru.budget(),
            pending: st.pending.len(),
            failed: st.failed.len(),
        }
    }

    /// Change the memory budget (evicts immediately when shrinking).
    pub fn set_memory_budget(&self, bytes: usize) {
        self.shared.options.write().memory_budget_bytes = bytes;
        self.shared.store.lock().lru.set_budget(bytes);
    }

    /// Non-blocking request of any file kind.
    pub fn request(&self, kind: FileKind, hash: u32) -> LoadState<CachedFile> {
        if let Some(f) = self.project_file(kind, hash) {
            return LoadState::Loaded(f);
        }
        self.shared.drain();
        let key = FileKey::new(kind, hash);
        let mut st = self.shared.store.lock();
        if let Some(f) = st.lru.get(&key) {
            return LoadState::Loaded(f.clone());
        }
        if let Some(e) = st.failed.get(&key) {
            return LoadState::Error(e.clone());
        }
        let frame = st.frame;
        if let Some(f) = st.pending.get_mut(&key) {
            *f = frame;
            return LoadState::Pending;
        }
        if self.shared.index().entry(kind, hash).is_none() {
            return LoadState::Missing;
        }
        st.pending.insert(key, frame);
        drop(st);
        self.shared.queue.lock().push_back(key);
        self.shared.cv.notify_one();
        LoadState::Pending
    }

    /// Blocking load of any file kind on the calling thread; the result is cached.
    pub fn load(&self, kind: FileKind, hash: u32) -> LoadState<CachedFile> {
        if let Some(f) = self.project_file(kind, hash) {
            return LoadState::Loaded(f);
        }
        self.shared.drain();
        let key = FileKey::new(kind, hash);
        {
            let mut st = self.shared.store.lock();
            if let Some(f) = st.lru.get(&key) {
                return LoadState::Loaded(f.clone());
            }
            if let Some(e) = st.failed.get(&key) {
                return LoadState::Error(e.clone());
            }
        }
        let (generation, idx) = {
            let g = self.shared.index.read();
            (g.0, g.1.clone())
        };
        let Some(e) = idx.entry(kind, hash) else {
            return LoadState::Missing;
        };
        match load_entry_guarded(kind, e) {
            Ok((file, size)) => {
                if self.shared.index.read().0 == generation {
                    let mut st = self.shared.store.lock();
                    st.pending.remove(&key);
                    st.lru.insert(key, file.clone(), size);
                }
                LoadState::Loaded(file)
            }
            Err(err) => {
                let msg: Arc<str> = Arc::from(err.to_string());
                self.shared.store.lock().failed.insert(key, msg.clone());
                LoadState::Error(msg)
            }
        }
    }

    /// `TryGetDrawable`: resolve the drawable of an archetype (ydd + name, ydr, or yft).
    pub fn try_get_drawable(&self, arch: &Archetype) -> LoadState<DrawableRef> {
        let hash = arch.hash;
        let dict = arch.drawable_dict();
        if dict != 0 {
            match self.request_ydd(dict) {
                LoadState::Loaded(d) => {
                    return match d.hashes.iter().position(|h| *h == hash) {
                        Some(i) if i < d.drawables.len() => {
                            LoadState::Loaded(DrawableRef::Dict(d, i))
                        }
                        _ => LoadState::Missing,
                    };
                }
                LoadState::Pending => return LoadState::Pending,
                LoadState::Missing | LoadState::Error(_) => {}
            }
        }
        let idx = self.index();
        if self.project_file(FileKind::Ydr, hash).is_some() || idx.global.ydr.contains_key(&hash) {
            return self.request_ydr(hash).map(DrawableRef::Drawable);
        }
        if self.project_file(FileKind::Yft, hash).is_some() || idx.global.yft.contains_key(&hash) {
            return self.request_yft(hash).and_then(|f| {
                if f.drawable.is_some() {
                    LoadState::Loaded(DrawableRef::Frag(f))
                } else {
                    LoadState::Missing
                }
            });
        }
        LoadState::Missing
    }

    // -----------------------------------------------------------------------------------------
    // textures
    // -----------------------------------------------------------------------------------------

    /// Parent texture dictionary of `txd` (gtxd relationships).
    pub fn parent_txd_hash(&self, txd: u32) -> Option<u32> {
        self.index().texture_parents.get(&txd).copied()
    }

    /// HD texture dictionary registered for an asset / dictionary name hash.
    pub fn hd_txd_hash(&self, asset: u32) -> Option<u32> {
        self.index().hd_txd_lookup.get(&asset).copied()
    }

    /// `txd` followed by its parents (cycle safe).
    pub fn texture_chain(&self, txd: u32) -> Vec<u32> {
        texture_chain(&self.index(), txd)
    }

    /// Find a texture by name hash in `txd_hash` or its parents (`TryFindTextureInParent`), also
    /// checking the resident dictionaries. Non blocking: dictionaries that are still loading are
    /// skipped; use [`Self::find_texture_ex`] to learn that.
    pub fn find_texture(
        &self,
        tex_hash: u32,
        txd_hash: u32,
    ) -> Option<(Arc<TextureDictionary>, usize)> {
        self.find_texture_ex(tex_hash, txd_hash, None, false)
            .found()
    }

    /// Texture lookup with pending detection. With `use_hd`, HD dictionaries of `asset_hash` (when
    /// given), the dictionary and its parents are searched first.
    pub fn find_texture_ex(
        &self,
        tex_hash: u32,
        txd_hash: u32,
        asset_hash: Option<u32>,
        use_hd: bool,
    ) -> TextureLookup {
        let idx = self.index();
        let sd = texture_chain(&idx, txd_hash);
        let mut pending = false;
        if use_hd {
            let mut hd: Vec<u32> = Vec::new();
            let mut push = |orig: u32| {
                if let Some(h) = idx.hd_txd_lookup.get(&orig)
                    && *h != orig
                    && !hd.contains(h)
                {
                    hd.push(*h);
                }
            };
            if let Some(a) = asset_hash {
                push(a);
            }
            for t in &sd {
                push(*t);
            }
            for h in hd {
                match self.search_txd(&idx, h, tex_hash) {
                    TextureLookup::Found(d, i) => return TextureLookup::Found(d, i),
                    TextureLookup::Pending => pending = true,
                    TextureLookup::NotFound => {}
                }
            }
            if pending {
                return TextureLookup::Pending;
            }
        }
        for t in sd {
            match self.search_txd(&idx, t, tex_hash) {
                TextureLookup::Found(d, i) => return TextureLookup::Found(d, i),
                TextureLookup::Pending => pending = true,
                TextureLookup::NotFound => {}
            }
        }
        if pending {
            return TextureLookup::Pending;
        }
        if let Some(&g) = idx.texture_lookup.get(&tex_hash) {
            return self.search_txd(&idx, g, tex_hash);
        }
        TextureLookup::NotFound
    }

    fn search_txd(&self, idx: &GameIndex, txd: u32, tex: u32) -> TextureLookup {
        if !idx.global.ytd.contains_key(&txd) && self.project_file(FileKind::Ytd, txd).is_none() {
            return TextureLookup::NotFound;
        }
        match self.request_ytd(txd) {
            LoadState::Loaded(d) => match d.hashes.iter().position(|h| *h == tex) {
                Some(i) if i < d.textures.len() => TextureLookup::Found(d, i),
                _ => TextureLookup::NotFound,
            },
            LoadState::Pending => TextureLookup::Pending,
            _ => TextureLookup::NotFound,
        }
    }
}

fn texture_chain(idx: &GameIndex, txd: u32) -> Vec<u32> {
    let mut out = vec![txd];
    let mut cur = txd;
    while let Some(&p) = idx.texture_parents.get(&cur) {
        if out.contains(&p) || out.len() > 16 {
            break;
        }
        out.push(p);
        cur = p;
    }
    out
}

impl Drop for GameFileCache {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.shared.cv.notify_all();
        for h in self.workers.lock().drain(..) {
            let _ = h.join();
        }
    }
}
