//! Shared context: game folder, key loading, lazy [`RpfManager`] and input file loading.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use cw_core::RawResource;
use cw_crypto::GtaKeys;
use cw_rpf::{EntryRef, RpfManager, RpfManagerOptions, has_rsc7_header, parse_rsc7};

/// Global command line settings.
#[derive(Clone, Debug)]
pub struct Ctx {
    /// GTA V installation folder.
    pub game: Option<PathBuf>,
    /// Game is GTA V Enhanced.
    pub gen9: bool,
    /// Key cache file.
    pub keys_cache: PathBuf,
}

/// Default key cache location (`<config dir>/codewalker-rs/keys.bin`).
pub fn default_keys_cache() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("codewalker-rs")
        .join("keys.bin")
}

impl Ctx {
    /// A context without a game folder.
    pub fn new(game: Option<PathBuf>, gen9: bool, keys_cache: Option<PathBuf>) -> Self {
        Self {
            game,
            gen9,
            keys_cache: keys_cache.unwrap_or_else(default_keys_cache),
        }
    }

    /// The game folder or an error.
    pub fn require_game(&self) -> Result<&Path> {
        self.game.as_deref().ok_or_else(|| {
            anyhow!("this command needs the game folder: pass --game <folder> or set GTA_FOLDER")
        })
    }

    /// Load keys (global, then cache file, then extraction from the game executable) and install
    /// them globally. `Ok(None)` when no keys are available and no game folder is given.
    pub fn load_keys(&self) -> Result<Option<Arc<GtaKeys>>> {
        if let Some(k) = cw_crypto::global() {
            return Ok(Some(k));
        }
        if let Some(game) = &self.game {
            let k = GtaKeys::load_for_game(game, self.gen9, Some(&self.keys_cache))
                .with_context(|| format!("loading keys for {}", game.display()))?;
            return Ok(Some(k));
        }
        if self.keys_cache.exists() {
            let k = GtaKeys::load_cache(&self.keys_cache)
                .with_context(|| format!("reading key cache {}", self.keys_cache.display()))?;
            return Ok(Some(cw_crypto::set_global(k)));
        }
        Ok(None)
    }

    /// Like [`Ctx::load_keys`] but never fails: problems are logged and give `None`.
    pub fn try_keys(&self) -> Option<Arc<GtaKeys>> {
        match self.load_keys() {
            Ok(k) => k,
            Err(e) => {
                log::warn!("keys unavailable: {e:#}");
                None
            }
        }
    }

    /// Open every archive of the game folder.
    pub fn open_manager(
        &self,
        build_jenk: bool,
        status: &(dyn Fn(&str) + Sync),
    ) -> Result<RpfManager> {
        let game = self.require_game()?;
        let keys = self.load_keys()?;
        let opts = RpfManagerOptions {
            gen9: self.gen9,
            keys,
            key_cache: Some(self.keys_cache.clone()),
            build_jenk_index: build_jenk,
            extended_jenk_index: build_jenk,
            ..Default::default()
        };
        RpfManager::init_with_progress(game, &opts, status)
            .map_err(|e| anyhow!("{e}"))
            .with_context(|| format!("scanning {}", game.display()))
    }
}

/// A command session: settings plus a lazily opened game manager.
pub struct Session {
    /// Settings.
    pub ctx: Ctx,
    mgr: Option<Arc<RpfManager>>,
}

impl Session {
    /// New session.
    pub fn new(ctx: Ctx) -> Self {
        Self { ctx, mgr: None }
    }

    /// Session around an existing manager (tests).
    pub fn with_manager(ctx: Ctx, mgr: RpfManager) -> Self {
        Self {
            ctx,
            mgr: Some(Arc::new(mgr)),
        }
    }

    /// The game manager, opened on first use (with a spinner).
    pub fn manager(&mut self) -> Result<Arc<RpfManager>> {
        if let Some(m) = &self.mgr {
            return Ok(m.clone());
        }
        let pb = indicatif::ProgressBar::new_spinner();
        pb.enable_steady_tick(std::time::Duration::from_millis(100));
        pb.set_message("scanning game archives");
        let m = self
            .ctx
            .open_manager(true, &|s| pb.set_message(s.to_string()))?;
        pb.finish_and_clear();
        for e in m.errors.iter().take(5) {
            log::warn!("archive error: {e}");
        }
        let m = Arc::new(m);
        self.mgr = Some(m.clone());
        Ok(m)
    }

    /// True if a game folder is configured.
    pub fn has_game(&self) -> bool {
        self.ctx.game.is_some() || self.mgr.is_some()
    }
}

/// File contents after RSC7 detection.
pub enum Payload {
    /// A decompressed resource.
    Resource(RawResource),
    /// A plain file.
    Bytes(Vec<u8>),
}

/// A file opened from disk or from the game archives.
pub struct Input {
    /// File name (last path component).
    pub name: String,
    /// Lowercase extension without dot.
    pub ext: String,
    /// Contents.
    pub payload: Payload,
    /// Full path on disk, if loaded from disk.
    pub disk_path: Option<PathBuf>,
    /// Archive path, if loaded from the game.
    pub game_path: Option<String>,
}

impl Input {
    /// Build from in-memory file bytes (detects RSC7).
    pub fn from_bytes(name: &str, bytes: Vec<u8>) -> Result<Input> {
        let payload = if has_rsc7_header(&bytes) {
            Payload::Resource(
                parse_rsc7(&bytes)
                    .map_err(|e| anyhow!("{e}"))
                    .with_context(|| format!("parsing RSC7 {name}"))?,
            )
        } else {
            Payload::Bytes(bytes)
        };
        Ok(Input {
            name: name.to_string(),
            ext: ext_of(name),
            payload,
            disk_path: None,
            game_path: None,
        })
    }

    /// The resource, or an error for plain files.
    pub fn resource(&self) -> Result<&RawResource> {
        match &self.payload {
            Payload::Resource(r) => Ok(r),
            Payload::Bytes(_) => bail!("{} is not an RSC7 resource", self.name),
        }
    }

    /// Plain bytes, or an error for resources.
    pub fn bytes(&self) -> Result<&[u8]> {
        match &self.payload {
            Payload::Bytes(b) => Ok(b),
            Payload::Resource(_) => bail!("{} is a resource, not a plain file", self.name),
        }
    }

    /// File name without extension.
    pub fn stem(&self) -> &str {
        self.name
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(&self.name)
    }
}

/// Lowercase extension of a file name without the dot.
pub fn ext_of(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default()
}

/// Load `spec`: an existing file on disk, otherwise a path inside the game archives.
pub fn load_input(sess: &mut Session, spec: &str) -> Result<Input> {
    let p = Path::new(spec);
    if p.is_file() {
        return load_disk_input(p);
    }
    if !sess.has_game() {
        bail!("{spec}: no such file (and no --game folder given to look it up in the archives)");
    }
    let mgr = sess.manager()?;
    load_game_input(&mgr, spec)
}

/// Load a path inside the game archives of an open manager.
pub fn load_game_input(mgr: &RpfManager, spec: &str) -> Result<Input> {
    let e = mgr
        .find_entry(spec)
        .ok_or_else(|| anyhow!("{spec}: not found on disk or in the game archives"))?;
    input_from_entry(&e)
}

/// Load an archive entry (decrypted / decompressed) as an [`Input`].
pub fn input_from_entry(e: &EntryRef) -> Result<Input> {
    if e.entry().is_directory() {
        bail!("{} is a directory", e.path());
    }
    let payload = if e.entry().is_resource() {
        Payload::Resource(e.extract_resource().map_err(|e| anyhow!("{e}"))?)
    } else {
        Payload::Bytes(e.extract_file().map_err(|e| anyhow!("{e}"))?)
    };
    Ok(Input {
        name: e.name().to_string(),
        ext: ext_of(e.name()),
        payload,
        disk_path: None,
        game_path: Some(e.path().to_string()),
    })
}

/// Load a file from disk.
pub fn load_disk_input(p: &Path) -> Result<Input> {
    let bytes = std::fs::read(p).with_context(|| format!("reading {}", p.display()))?;
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut i = Input::from_bytes(&name, bytes)?;
    i.disk_path = Some(p.to_path_buf());
    Ok(i)
}

/// Find a resource with another extension next to `input` (same stem), on disk or in the game.
pub fn find_sibling(
    sess: &mut Session,
    input: &Input,
    ext: &str,
    stem: Option<&str>,
) -> Option<RawResource> {
    let stem = stem.unwrap_or_else(|| input.stem()).to_string();
    let fname = format!("{stem}.{ext}");
    if let Some(p) = &input.disk_path {
        let cand = p.with_file_name(&fname);
        if let Ok(bytes) = std::fs::read(&cand)
            && let Ok(r) = parse_rsc7(&bytes)
        {
            return Some(r);
        }
    }
    if !sess.has_game() {
        return None;
    }
    let mgr = sess.manager().ok()?;
    if let Some(gp) = &input.game_path
        && let Some((dir, _)) = gp.rsplit_once('\\')
        && let Some(e) = mgr.find_entry(&format!("{dir}\\{fname}"))
        && e.entry().is_resource()
        && let Ok(r) = e.extract_resource()
    {
        return Some(r);
    }
    let hits = mgr.entries_by_name_hash(cw_core::joaat_lower(&fname));
    hits.into_iter()
        .find(|e| e.entry().is_resource())
        .and_then(|e| e.extract_resource().ok())
}
