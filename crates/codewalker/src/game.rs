//! Background work: a tiny job system ([`Pending`]) used by every viewer, and the game loader
//! (keys + [`RpfManager`] scan) that runs on its own thread with a status line.
//!
//! Every job body runs inside `catch_unwind`, so a panic in a parser becomes an error message
//! in the UI instead of taking the app down.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, TryRecvError, bounded};
use cw_crypto::GtaKeys;
use cw_render::egui;
use cw_rpf::{RpfManager, RpfManagerOptions};
use parking_lot::Mutex;

use crate::settings::{Settings, validate_game_folder};

/// Turn a panic payload into a message.
pub fn panic_message(p: Box<dyn Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        format!("internal error (panic): {s}")
    } else if let Some(s) = p.downcast_ref::<String>() {
        format!("internal error (panic): {s}")
    } else {
        "internal error (panic)".to_string()
    }
}

/// Run `f`, converting a panic into an `Err`.
pub fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => {
            let m = panic_message(p);
            log::error!("{m}");
            Err(m)
        }
    }
}

/// Where a job runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    /// Short CPU work on the rayon pool (parsing, decoding).
    Cpu,
    /// Long or blocking work (file dialogs, big exports) on its own thread.
    Thread,
}

/// The eventual result of a background job.
pub struct Pending<T> {
    rx: Receiver<Result<T, String>>,
    /// What the job is doing (for spinners).
    pub label: String,
}

impl<T: Send + 'static> Pending<T> {
    /// Start `f` on the rayon pool; the UI is repainted when it finishes.
    pub fn spawn(
        ctx: &egui::Context,
        label: impl Into<String>,
        f: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Self {
        Self::spawn_kind(ctx, JobKind::Cpu, label, f)
    }

    /// Start `f` on a dedicated thread (for blocking work such as native dialogs).
    pub fn spawn_thread(
        ctx: &egui::Context,
        label: impl Into<String>,
        f: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Self {
        Self::spawn_kind(ctx, JobKind::Thread, label, f)
    }

    fn spawn_kind(
        ctx: &egui::Context,
        kind: JobKind,
        label: impl Into<String>,
        f: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Self {
        let (tx, rx) = bounded(1);
        let ctx = ctx.clone();
        let run = move || {
            let r = guarded(f);
            let _ = tx.send(r);
            ctx.request_repaint();
        };
        match kind {
            JobKind::Cpu => rayon::spawn(run),
            JobKind::Thread => {
                if let Err(e) = std::thread::Builder::new().name("cw-job".into()).spawn(run) {
                    log::error!("could not start a worker thread: {e}");
                }
            }
        }
        Self {
            rx,
            label: label.into(),
        }
    }

    /// The result, once available (only returned once).
    pub fn poll(&mut self) -> Option<Result<T, String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(format!("{}: job was lost", self.label))),
        }
    }
}

/// Load state of the game archives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameStatus {
    /// No folder configured or loading not started.
    Idle,
    /// Keys / archives are being loaded.
    Loading,
    /// The manager is ready.
    Ready,
    /// Loading failed.
    Failed(String),
}

/// The game archives and their loader.
pub struct Game {
    /// The scanned archives, when ready.
    pub manager: Option<Arc<RpfManager>>,
    /// Current state.
    pub status: GameStatus,
    /// Progress text written by the loader thread.
    pub status_line: Arc<Mutex<String>>,
    /// Description of the loaded keys.
    pub keys_info: String,
    pending: Option<Pending<(Arc<RpfManager>, String)>>,
    /// Bumped every time a new manager is installed (views use it to reset).
    pub generation: u64,
}

impl Default for Game {
    fn default() -> Self {
        Self {
            manager: None,
            status: GameStatus::Idle,
            status_line: Arc::new(Mutex::new(String::new())),
            keys_info: "not loaded".into(),
            pending: None,
            generation: 0,
        }
    }
}

/// Load the keys for `folder` (cache, then extraction from the executable).
pub fn load_keys(
    folder: &std::path::Path,
    gen9: bool,
    cache: &std::path::Path,
) -> Result<Arc<GtaKeys>, String> {
    GtaKeys::load_for_game(folder, gen9, Some(cache)).map_err(|e| {
        format!(
            "could not load the decryption keys from {} ({}): {e}",
            folder.display(),
            cw_crypto::exe_name(gen9)
        )
    })
}

/// Force a fresh key extraction from the game executable and rewrite the cache.
pub fn reextract_keys(folder: PathBuf, gen9: bool, cache: PathBuf) -> Result<String, String> {
    let keys = GtaKeys::from_game_folder(&folder, gen9).map_err(|e| {
        format!(
            "key extraction from {} failed: {e}",
            folder.join(cw_crypto::exe_name(gen9)).display()
        )
    })?;
    keys.save_cache(&cache)
        .map_err(|e| format!("writing {}: {e}", cache.display()))?;
    cw_crypto::set_global(keys);
    Ok(format!("keys extracted and cached in {}", cache.display()))
}

impl Game {
    /// Is a load in progress?
    pub fn is_loading(&self) -> bool {
        self.status == GameStatus::Loading
    }

    /// Start loading the game folder from the settings (no-op without a folder).
    pub fn start(&mut self, ctx: &egui::Context, settings: &Settings) {
        let Some(folder) = settings.game_folder.clone() else {
            self.status = GameStatus::Idle;
            return;
        };
        let gen9 = settings.gen9;
        cw_resource::gen9::set_output_gen9(gen9);
        let enable_mods = settings.enable_mods;
        let cache = settings.key_cache_path();
        let status_line = self.status_line.clone();
        *status_line.lock() = "Checking game folder...".into();
        self.status = GameStatus::Loading;
        self.manager = None;
        let ctx2 = ctx.clone();
        self.pending = Some(Pending::spawn_thread(ctx, "loading game", move || {
            let set = |s: &str| {
                *status_line.lock() = s.to_string();
                ctx2.request_repaint();
            };
            validate_game_folder(&folder)?;
            set("Loading keys...");
            let keys = load_keys(&folder, gen9, &cache)?;
            let keys_info = format!(
                "keys loaded ({} NG keys) for {}, cache {}",
                keys.ng_keys.len(),
                cw_crypto::exe_name(gen9),
                cache.display()
            );
            let opts = RpfManagerOptions {
                gen9,
                enable_mods,
                keys: Some(keys),
                key_cache: Some(cache),
                build_jenk_index: true,
                extended_jenk_index: true,
                ..Default::default()
            };
            let status = |s: &str| set(s);
            let mgr = RpfManager::init_with_progress(&folder, &opts, &status)
                .map_err(|e| format!("scanning {}: {e}", folder.display()))?;
            if mgr.all_rpfs.is_empty() {
                return Err(format!(
                    "no archives could be opened in {} ({} errors)",
                    folder.display(),
                    mgr.errors.len()
                ));
            }
            set(&format!(
                "Loaded {} archives, {} entries ({} errors)",
                mgr.all_rpfs.len(),
                mgr.entry_count(),
                mgr.errors.len()
            ));
            Ok((Arc::new(mgr), keys_info))
        }));
    }

    /// Poll the loader; returns `Some` once when loading finishes.
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        let r = self.pending.as_mut()?.poll()?;
        self.pending = None;
        Some(match r {
            Ok((m, keys_info)) => {
                for e in m.errors.iter().take(20) {
                    log::warn!("archive error: {e}");
                }
                self.manager = Some(m);
                self.keys_info = keys_info;
                self.status = GameStatus::Ready;
                self.generation += 1;
                Ok(())
            }
            Err(e) => {
                log::error!("{e}");
                *self.status_line.lock() = format!("Failed: {e}");
                self.status = GameStatus::Failed(e.clone());
                Err(e)
            }
        })
    }
}
