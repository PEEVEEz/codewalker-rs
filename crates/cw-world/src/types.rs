//! Shared types: file kinds, load states, cached file variants, drawable references, options.

use std::sync::Arc;

use cw_formats::{YndFile, YnvFile};
use cw_meta::YmapFile;
use cw_resource::bounds::Bounds;
use cw_resource::drawable::{Drawable, DrawableBase, DrawableDictionary};
use cw_resource::frag::FragType;
use cw_resource::texture::TextureDictionary;

/// Kinds of files the cache can load and parse in the background.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileKind {
    /// Drawable (`.ydr`).
    Ydr,
    /// Drawable dictionary (`.ydd`).
    Ydd,
    /// Texture dictionary (`.ytd`).
    Ytd,
    /// Fragment (`.yft`).
    Yft,
    /// Collision bounds (`.ybn`).
    Ybn,
    /// Map data (`.ymap`).
    Ymap,
    /// Path nodes (`.ynd`).
    Ynd,
    /// Navigation mesh (`.ynv`).
    Ynv,
}

/// Key of a cached file: kind + lowercase short name hash (`GameFileCacheKey`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileKey {
    /// File kind.
    pub kind: FileKind,
    /// Joaat hash of the lowercase file name without extension.
    pub hash: u32,
}

impl FileKey {
    /// New key.
    pub fn new(kind: FileKind, hash: u32) -> Self {
        Self { kind, hash }
    }
}

/// Result of a non-blocking file request.
#[derive(Clone, Debug)]
pub enum LoadState<T> {
    /// The file is loaded (and cached).
    Loaded(T),
    /// The file is queued or being loaded; ask again later.
    Pending,
    /// No file with this name exists in the game data.
    Missing,
    /// Loading failed (the error is remembered and not retried).
    Error(Arc<str>),
}

impl<T> LoadState<T> {
    /// True for [`LoadState::Loaded`].
    pub fn is_loaded(&self) -> bool {
        matches!(self, LoadState::Loaded(_))
    }
    /// True for [`LoadState::Pending`].
    pub fn is_pending(&self) -> bool {
        matches!(self, LoadState::Pending)
    }
    /// The loaded value, if any.
    pub fn loaded(self) -> Option<T> {
        match self {
            LoadState::Loaded(v) => Some(v),
            _ => None,
        }
    }
    /// Borrow the loaded value.
    pub fn as_loaded(&self) -> Option<&T> {
        match self {
            LoadState::Loaded(v) => Some(v),
            _ => None,
        }
    }
    /// Map the loaded value.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> LoadState<U> {
        match self {
            LoadState::Loaded(v) => LoadState::Loaded(f(v)),
            LoadState::Pending => LoadState::Pending,
            LoadState::Missing => LoadState::Missing,
            LoadState::Error(e) => LoadState::Error(e),
        }
    }
    /// Chain a fallible conversion of the loaded value (`None` becomes `Missing`).
    pub fn and_then<U>(self, f: impl FnOnce(T) -> LoadState<U>) -> LoadState<U> {
        match self {
            LoadState::Loaded(v) => f(v),
            LoadState::Pending => LoadState::Pending,
            LoadState::Missing => LoadState::Missing,
            LoadState::Error(e) => LoadState::Error(e),
        }
    }
}

/// A parsed file as held by the cache.
#[derive(Clone)]
pub enum CachedFile {
    /// `.ydr`
    Ydr(Arc<Drawable>),
    /// `.ydd`
    Ydd(Arc<DrawableDictionary>),
    /// `.ytd`
    Ytd(Arc<TextureDictionary>),
    /// `.yft`
    Yft(Arc<FragType>),
    /// `.ybn`
    Ybn(Arc<Bounds>),
    /// `.ymap`
    Ymap(Arc<YmapFile>),
    /// `.ynd`
    Ynd(Arc<YndFile>),
    /// `.ynv`
    Ynv(Arc<YnvFile>),
}

impl std::fmt::Debug for CachedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self {
            CachedFile::Ydr(_) => "Ydr",
            CachedFile::Ydd(_) => "Ydd",
            CachedFile::Ytd(_) => "Ytd",
            CachedFile::Yft(_) => "Yft",
            CachedFile::Ybn(_) => "Ybn",
            CachedFile::Ymap(_) => "Ymap",
            CachedFile::Ynd(_) => "Ynd",
            CachedFile::Ynv(_) => "Ynv",
        };
        write!(f, "CachedFile::{kind}")
    }
}

impl CachedFile {
    /// True if both hold the same parsed file (the same allocation).
    pub fn same_file(&self, other: &CachedFile) -> bool {
        use CachedFile as C;
        match (self, other) {
            (C::Ydr(a), C::Ydr(b)) => Arc::ptr_eq(a, b),
            (C::Ydd(a), C::Ydd(b)) => Arc::ptr_eq(a, b),
            (C::Ytd(a), C::Ytd(b)) => Arc::ptr_eq(a, b),
            (C::Yft(a), C::Yft(b)) => Arc::ptr_eq(a, b),
            (C::Ybn(a), C::Ybn(b)) => Arc::ptr_eq(a, b),
            (C::Ymap(a), C::Ymap(b)) => Arc::ptr_eq(a, b),
            (C::Ynd(a), C::Ynd(b)) => Arc::ptr_eq(a, b),
            (C::Ynv(a), C::Ynv(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

macro_rules! into_variant {
    ($($fn:ident, $variant:ident, $ty:ty;)*) => {
        impl CachedFile {
            $(
                /// Extract the value if this is the matching variant.
                pub fn $fn(self) -> Option<Arc<$ty>> {
                    match self {
                        CachedFile::$variant(v) => Some(v),
                        _ => None,
                    }
                }
            )*
        }
    };
}

into_variant! {
    into_ydr, Ydr, Drawable;
    into_ydd, Ydd, DrawableDictionary;
    into_ytd, Ytd, TextureDictionary;
    into_yft, Yft, FragType;
    into_ybn, Ybn, Bounds;
    into_ymap, Ymap, YmapFile;
    into_ynd, Ynd, YndFile;
    into_ynv, Ynv, YnvFile;
}

impl CachedFile {
    /// The kind of this file.
    pub fn kind(&self) -> FileKind {
        match self {
            CachedFile::Ydr(_) => FileKind::Ydr,
            CachedFile::Ydd(_) => FileKind::Ydd,
            CachedFile::Ytd(_) => FileKind::Ytd,
            CachedFile::Yft(_) => FileKind::Yft,
            CachedFile::Ybn(_) => FileKind::Ybn,
            CachedFile::Ymap(_) => FileKind::Ymap,
            CachedFile::Ynd(_) => FileKind::Ynd,
            CachedFile::Ynv(_) => FileKind::Ynv,
        }
    }
}

/// A resolved drawable (`DrawableBase` in C#): where it lives decides what is kept alive.
#[derive(Clone)]
pub enum DrawableRef {
    /// A standalone `.ydr`.
    Drawable(Arc<Drawable>),
    /// One drawable (by index) of a `.ydd`.
    Dict(Arc<DrawableDictionary>, usize),
    /// The main drawable of a `.yft`.
    Frag(Arc<FragType>),
}

impl DrawableRef {
    /// The shared drawable data (models, shaders, skeleton). `None` only for a fragment without a
    /// main drawable.
    pub fn base(&self) -> Option<&DrawableBase> {
        match self {
            DrawableRef::Drawable(d) => Some(&d.base),
            DrawableRef::Dict(d, i) => d.drawables.get(*i).map(|x| &x.base),
            DrawableRef::Frag(f) => f.drawable.as_ref().map(|x| &x.base),
        }
    }

    /// The drawable when it is a `Drawable` (ydr or ydd item), not a fragment drawable.
    pub fn drawable(&self) -> Option<&Drawable> {
        match self {
            DrawableRef::Drawable(d) => Some(d),
            DrawableRef::Dict(d, i) => d.drawables.get(*i),
            DrawableRef::Frag(_) => None,
        }
    }

    /// Stable identity (address of the owning allocation + index) for renderer side caches.
    pub fn id(&self) -> (usize, usize) {
        match self {
            DrawableRef::Drawable(d) => (Arc::as_ptr(d) as usize, 0),
            DrawableRef::Dict(d, i) => (Arc::as_ptr(d) as usize, *i),
            DrawableRef::Frag(f) => (Arc::as_ptr(f) as usize, 0),
        }
    }
}

impl std::fmt::Debug for DrawableRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DrawableRef::Drawable(d) => write!(f, "DrawableRef::Drawable({})", d.name),
            DrawableRef::Dict(_, i) => write!(f, "DrawableRef::Dict(#{i})"),
            DrawableRef::Frag(fr) => write!(f, "DrawableRef::Frag({})", fr.name),
        }
    }
}

/// Options of the [`crate::GameFileCache`].
#[derive(Clone, Debug)]
pub struct CacheOptions {
    /// DLC pack (folder name such as `patchday27ng`) up to which DLC content is loaded; `None` selects
    /// the newest one. Ignored when [`Self::enable_dlc`] is false.
    pub dlc_level: Option<String>,
    /// Load DLC content at all (`EnableDlc`): update.rpf, DLC maps, DLC archetypes.
    pub enable_dlc: bool,
    /// Prefer files from the `mods` folder (`EnableMods`).
    pub enable_mods: bool,
    /// Upper bound of the estimated memory used by parsed files in the cache.
    pub memory_budget_bytes: usize,
    /// Number of background loader threads (0 = automatic).
    pub loader_threads: usize,
    /// Load all ytyp files into the archetype dictionary (`LoadArchetypes`).
    pub load_archetypes: bool,
    /// Load the GXT2 language strings (`InitStringDicts`).
    pub load_strings: bool,
    /// Language used for GXT2 strings (`american`).
    pub language: String,
    /// Also parse ymap files that are not in `gta5_cache_y.dat` to generate map data store nodes
    /// (needed for modded maps; slow).
    pub scan_uncached_ymaps: bool,
    /// Requests that are not asked for again within this many frames (see
    /// [`crate::GameFileCache::begin_frame`]) are dropped from the queue.
    pub stale_request_frames: u64,
}

impl Default for CacheOptions {
    fn default() -> Self {
        Self {
            dlc_level: None,
            enable_dlc: true,
            enable_mods: false,
            memory_budget_bytes: 2 << 30,
            loader_threads: 0,
            load_archetypes: true,
            load_strings: true,
            language: "american".to_string(),
            scan_uncached_ymaps: false,
            stale_request_frames: 3,
        }
    }
}

/// Result of a texture lookup that may still be waiting for texture dictionaries to load.
#[derive(Clone)]
pub enum TextureLookup {
    /// Found: the dictionary and the index into [`TextureDictionary::textures`].
    Found(Arc<TextureDictionary>, usize),
    /// A dictionary that has to be searched is still loading.
    Pending,
    /// Not found in any dictionary.
    NotFound,
}

impl TextureLookup {
    /// The found texture dictionary and index.
    pub fn found(self) -> Option<(Arc<TextureDictionary>, usize)> {
        match self {
            TextureLookup::Found(d, i) => Some((d, i)),
            _ => None,
        }
    }
}
