//! Game folder scanning (`RpfManager`): opens every archive, builds path and hash lookups and
//! registers entry names in the global [`JenkIndex`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cw_core::{JenkIndex, RawResource, Result};
use cw_crypto::GtaKeys;
use rayon::prelude::*;

use crate::file::{EntryRef, RpfFile};

/// Names that CodeWalker pre-hashes from its `strings.txt`.
const STRINGS_TXT: &str = include_str!("../../../data/strings.txt");

/// Progress callback (`updateStatus`).
pub type StatusFn<'a> = &'a (dyn Fn(&str) + Sync);

/// Options for [`RpfManager::init`].
#[derive(Clone)]
pub struct RpfManagerOptions {
    /// Game is GTA V Enhanced (gen9): selects `gta5_enhanced.exe` for key extraction.
    pub gen9: bool,
    /// Archive paths (lowercase, relative to the game folder, `\` separated) that are skipped by prefix.
    pub exclude_paths: Vec<String>,
    /// Skip the whole `mods\` folder.
    pub skip_mods: bool,
    /// Prefer entries from `mods\` when resolving paths (`EnableMods`).
    pub enable_mods: bool,
    /// Only scan archives directly inside the game folder (`rootOnly`).
    pub root_only: bool,
    /// Register entry names in the global [`JenkIndex`] (`buildIndex`).
    pub build_jenk_index: bool,
    /// Also register derived names (`_lod` variants, audio paths, name tables).
    pub extended_jenk_index: bool,
    /// Explicit key set; otherwise the global one, otherwise it is extracted from the game executable.
    pub keys: Option<Arc<GtaKeys>>,
    /// Key cache file used when extracting keys from the executable.
    pub key_cache: Option<PathBuf>,
}

impl Default for RpfManagerOptions {
    fn default() -> Self {
        Self {
            gen9: false,
            exclude_paths: Vec::new(),
            skip_mods: false,
            enable_mods: false,
            root_only: false,
            build_jenk_index: true,
            extended_jenk_index: true,
            keys: None,
            key_cache: None,
        }
    }
}

/// All archives of a game installation with fast lookups.
#[derive(Default)]
pub struct RpfManager {
    /// Scanned game folder.
    pub folder: PathBuf,
    /// Gen9 install.
    pub gen9: bool,
    /// Prefer `mods\` entries in lookups.
    pub enable_mods: bool,
    /// Non-DLC, non-mod archives (including nested ones).
    pub base_rpfs: Vec<Arc<RpfFile>>,
    /// Archives from the `mods\` folder that are not DLC.
    pub mod_rpfs: Vec<Arc<RpfFile>>,
    /// `update.rpf` and `dlc*.rpf` archives (and everything nested in them).
    pub dlc_rpfs: Vec<Arc<RpfFile>>,
    /// Every archive including nested ones, in scan order.
    pub all_rpfs: Vec<Arc<RpfFile>>,
    /// DLC archives not coming from `mods\`.
    pub dlc_no_mod_rpfs: Vec<Arc<RpfFile>>,
    /// All archives not coming from `mods\`.
    pub all_no_mod_rpfs: Vec<Arc<RpfFile>>,
    /// Errors from archives that could not be read.
    pub errors: Vec<String>,

    rpf_dict: HashMap<String, usize>,
    mod_rpf_dict: HashMap<String, usize>,
    entry_dict: HashMap<String, (u32, u32)>,
    mod_entry_dict: HashMap<String, (u32, u32)>,
    /// (name hash, rpf index, entry index), sorted.
    name_index: Vec<(u32, u32, u32)>,
    /// (short name hash, rpf index, entry index), sorted.
    short_name_index: Vec<(u32, u32, u32)>,
    rpf_index: HashMap<String, usize>,
}

fn collect_rpf_paths(dir: &Path, recurse: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if recurse {
                collect_rpf_paths(&p, recurse, out);
            }
        } else if p
            .extension()
            .is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case("rpf"))
        {
            out.push(p);
        }
    }
}

fn relative_path(folder: &Path, p: &Path) -> String {
    let rel = p.strip_prefix(folder).unwrap_or(p);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\\")
}

impl RpfManager {
    /// Scan `folder` for `.rpf` files (recursively), open them all in parallel and build the lookups.
    pub fn init(folder: impl AsRef<Path>, opts: &RpfManagerOptions) -> Result<RpfManager> {
        Self::init_with_progress(folder, opts, &|_| {})
    }

    /// [`RpfManager::init`] with a status callback.
    pub fn init_with_progress(
        folder: impl AsRef<Path>,
        opts: &RpfManagerOptions,
        status: StatusFn,
    ) -> Result<RpfManager> {
        let folder = folder.as_ref().to_path_buf();

        // keys
        let keys = match &opts.keys {
            Some(k) => Some(k.clone()),
            None => match cw_crypto::global() {
                Some(k) => Some(k),
                None => {
                    status("Loading keys...");
                    match GtaKeys::load_for_game(&folder, opts.gen9, opts.key_cache.as_deref()) {
                        Ok(k) => Some(k),
                        Err(e) => {
                            log::warn!("could not load decryption keys: {e}");
                            None
                        }
                    }
                }
            },
        };

        let mut paths = Vec::new();
        collect_rpf_paths(&folder, !opts.root_only, &mut paths);
        paths.sort();
        let exclude: Vec<String> = opts
            .exclude_paths
            .iter()
            .map(|s| s.to_lowercase())
            .collect();

        status("Scanning archives...");
        let results: Vec<(String, Result<RpfFile>)> = paths
            .par_iter()
            .filter_map(|p| {
                let rel = relative_path(&folder, p);
                let rl = rel.to_lowercase();
                if opts.skip_mods && rl.starts_with("mods\\") {
                    return None;
                }
                if exclude.iter().any(|x| rl.starts_with(x.as_str())) {
                    return None;
                }
                Some((rel.clone(), RpfFile::open_with_keys(p, &rel, keys.clone())))
            })
            .collect();

        let mut m = RpfManager {
            folder,
            gen9: opts.gen9,
            enable_mods: opts.enable_mods,
            ..Default::default()
        };
        for (rel, res) in results {
            match res {
                Ok(rf) => {
                    for e in &rf.errors {
                        m.errors.push(e.clone());
                    }
                    m.add_rpf_file(Arc::new(rf), false, false);
                }
                Err(e) => {
                    let msg = format!("{rel}: {e}");
                    log::warn!("{msg}");
                    m.errors.push(msg);
                }
            }
        }
        m.finish_indices();

        if opts.build_jenk_index {
            status("Building jenkindex...");
            m.build_base_jenk_index(opts.extended_jenk_index);
        }
        status("Scan complete");
        Ok(m)
    }

    /// Build a manager from already opened archives (`Init(List<RpfFile>)`): nested archives
    /// must be included in the list or are added through [`RpfFile::children`].
    pub fn from_rpfs(rpfs: Vec<Arc<RpfFile>>, gen9: bool, build_jenk_index: bool) -> RpfManager {
        let mut m = RpfManager {
            gen9,
            ..Default::default()
        };
        for r in rpfs {
            m.add_rpf_file(r, false, false);
        }
        m.finish_indices();
        if build_jenk_index {
            m.build_base_jenk_index(true);
        }
        m
    }

    fn add_rpf_file(&mut self, file: Arc<RpfFile>, isdlc: bool, ismod: bool) {
        let isdlc = isdlc
            || file.name_lower == "update.rpf"
            || (file.name_lower.starts_with("dlc") && file.name_lower.ends_with(".rpf"));
        let ismod = ismod || file.path.starts_with("mods\\");

        let rpf_idx = self.all_rpfs.len();
        self.all_rpfs.push(file.clone());
        if !ismod {
            self.all_no_mod_rpfs.push(file.clone());
        }
        if isdlc {
            self.dlc_rpfs.push(file.clone());
            if !ismod {
                self.dlc_no_mod_rpfs.push(file.clone());
            }
        } else if ismod {
            self.mod_rpfs.push(file.clone());
        } else {
            self.base_rpfs.push(file.clone());
        }
        if ismod && let Some(s) = file.path.get(5..) {
            self.mod_rpf_dict.insert(s.to_string(), rpf_idx);
        }
        self.rpf_dict.insert(file.path.clone(), rpf_idx);
        self.rpf_index.insert(file.path.clone(), rpf_idx);

        for (i, e) in file.entries.iter().enumerate() {
            if e.name.is_empty() {
                continue;
            }
            let v = (rpf_idx as u32, i as u32);
            if ismod {
                self.mod_entry_dict.insert(e.path.clone(), v);
                if let Some(s) = e.path.get(5..) {
                    self.mod_entry_dict.insert(s.to_string(), v);
                }
            } else {
                self.entry_dict.insert(e.path.clone(), v);
            }
            if !e.is_directory() {
                self.name_index.push((e.name_hash, v.0, v.1));
                if e.short_name_hash != 0 {
                    self.short_name_index.push((e.short_name_hash, v.0, v.1));
                }
            }
        }

        for c in &file.children {
            self.add_rpf_file(c.clone(), isdlc, ismod);
        }
    }

    fn finish_indices(&mut self) {
        self.name_index.sort_unstable();
        self.short_name_index.sort_unstable();
    }

    fn entry_ref(&self, v: (u32, u32)) -> EntryRef {
        EntryRef {
            file: self.all_rpfs[v.0 as usize].clone(),
            index: v.1,
        }
    }

    /// `FindRpfFile(path)`.
    pub fn find_rpf_file(&self, path: &str) -> Option<Arc<RpfFile>> {
        self.find_rpf_file_ex(path, false)
    }

    /// `FindRpfFile(path, exactPathOnly)`.
    pub fn find_rpf_file_ex(&self, path: &str, exact_path_only: bool) -> Option<Arc<RpfFile>> {
        if self.enable_mods
            && let Some(&i) = self.mod_rpf_dict.get(path)
        {
            return Some(self.all_rpfs[i].clone());
        }
        if let Some(&i) = self.rpf_dict.get(path) {
            return Some(self.all_rpfs[i].clone());
        }
        let lpath = path.to_lowercase();
        self.all_rpfs
            .iter()
            .find(|f| (!exact_path_only && f.name_lower == lpath) || f.path == lpath)
            .cloned()
    }

    /// `GetEntry(path)`: case insensitive lookup by full path (`x64a.rpf\levels\...`). Accepts `/`
    /// separators and the `common:` prefix.
    pub fn find_entry(&self, path: &str) -> Option<EntryRef> {
        let pathl = path.to_lowercase();
        if let Some(v) = self.lookup_entry(&pathl) {
            return Some(self.entry_ref(v));
        }
        let pathl = pathl.replace('/', "\\").replace("common:", "common.rpf");
        self.lookup_entry(&pathl).map(|v| self.entry_ref(v))
    }

    fn lookup_entry(&self, pathl: &str) -> Option<(u32, u32)> {
        if self.enable_mods
            && let Some(v) = self.mod_entry_dict.get(pathl)
        {
            return Some(*v);
        }
        self.entry_dict.get(pathl).copied()
    }

    /// `GetFileData(path)`: extract a file by path.
    pub fn get_file_data(&self, path: &str) -> Option<Result<Vec<u8>>> {
        let e = self.find_entry(path)?;
        if e.entry().is_directory() {
            return None;
        }
        Some(e.extract_file())
    }

    /// `GetFileData` for resources, as [`RawResource`].
    pub fn get_resource(&self, path: &str) -> Option<Result<RawResource>> {
        let e = self.find_entry(path)?;
        if !e.entry().is_resource() {
            return None;
        }
        Some(e.extract_resource())
    }

    fn range_lookup(&self, index: &[(u32, u32, u32)], hash: u32) -> Vec<EntryRef> {
        let start = index.partition_point(|t| t.0 < hash);
        index[start..]
            .iter()
            .take_while(|t| t.0 == hash)
            .map(|t| self.entry_ref((t.1, t.2)))
            .collect()
    }

    /// All file entries whose lowercase full name (`foo.ydr`) hashes to `hash`.
    pub fn entries_by_name_hash(&self, hash: u32) -> Vec<EntryRef> {
        self.range_lookup(&self.name_index, hash)
    }

    /// All file entries whose lowercase name without extension (`foo`) hashes to `hash`.
    pub fn entries_by_short_name_hash(&self, hash: u32) -> Vec<EntryRef> {
        self.range_lookup(&self.short_name_index, hash)
    }

    /// Iterate over every entry of every archive (including directories).
    pub fn iter_entries(&self) -> impl Iterator<Item = EntryRef> + '_ {
        self.all_rpfs.iter().flat_map(|f| {
            (0..f.entries.len() as u32).map(move |i| EntryRef {
                file: f.clone(),
                index: i,
            })
        })
    }

    /// Total number of entries in all archives.
    pub fn entry_count(&self) -> usize {
        self.all_rpfs.iter().map(|f| f.entries.len()).sum()
    }

    /// Top-level archives only (those opened from disk), for a browsing tree.
    pub fn root_rpfs(&self) -> impl Iterator<Item = &Arc<RpfFile>> {
        self.all_rpfs.iter().filter(|f| f.parent_path.is_none())
    }

    /// `BuildBaseJenkIndex`: register all entry names (and derived names) in the global [`JenkIndex`].
    pub fn build_base_jenk_index(&self, extended: bool) {
        let per_rpf: Vec<Vec<String>> = self
            .all_rpfs
            .par_iter()
            .map(|f| rpf_jenk_strings(f, extended))
            .collect();
        let idx = JenkIndex::global();
        for strings in &per_rpf {
            idx.ensure_many(strings.iter().map(|s| s.as_str()));
        }
        let nums: Vec<String> = (0..100).map(|i| format!("{i:02}")).collect();
        idx.ensure_many(nums.iter().map(|s| s.as_str()));
        idx.ensure_many(
            STRINGS_TXT
                .lines()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty() && !l.starts_with("//")),
        );
    }
}

/// The strings `BuildBaseJenkIndex` registers for one archive.
fn rpf_jenk_strings(file: &RpfFile, extended: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen_prefixes: HashSet<String> = HashSet::new();
    out.push(file.name.clone());
    for (entry_index, entry) in file.entries.iter().enumerate() {
        let nlow = &entry.name_lower;
        if nlow.is_empty() {
            continue;
        }
        match nlow.rfind('.') {
            Some(ind) if ind > 0 => {
                out.push(entry.short_name().to_string());
                out.push(nlow[..ind].to_string());
            }
            _ => {
                out.push(entry.name.clone());
                out.push(nlow.clone());
            }
        }
        if !extended {
            continue;
        }
        if let Some(sname) = nlow.strip_suffix(".ydr") {
            out.push(format!("{sname}_lod"));
            out.push(format!("{sname}_loda"));
            out.push(format!("{sname}_lodb"));
        }
        if nlow.ends_with(".ydd") {
            if let Some(strn) = nlow.strip_suffix("_children.ydd") {
                out.push(strn.to_string());
                out.push(format!("{strn}_lod"));
                out.push(format!("{strn}_loda"));
                out.push(format!("{strn}_lodb"));
            }
            if let Some(idx) = nlow.rfind('_').filter(|&i| i > 0)
                && let Some(idx2) = nlow[..idx].rfind('_').filter(|&i| i > 0)
            {
                let str2 = &nlow[..idx][..idx2];
                if seen_prefixes.insert(str2.to_string()) {
                    out.push(format!("{str2}_lod"));
                    for i in 1..=100 {
                        out.push(format!("{str2}_{i:02}_lod"));
                    }
                }
            }
        }
        if nlow.ends_with(".sps") {
            out.push(nlow.clone());
        }
        if nlow.ends_with(".awc") {
            // audio container path hashes
            let parts: Vec<&str> = entry.path.split('\\').collect();
            let pl = parts.len();
            if pl > 2 {
                let f = parts[pl - 1];
                let mut fd = parts[pl - 2];
                let hpath = &f[..f.len().saturating_sub(4)];
                if let Some(s) = fd.strip_suffix(".rpf") {
                    fd = s;
                }
                out.push(format!("{fd}/{hpath}"));
            }
        }
        if nlow.ends_with(".nametable")
            && entry.is_binary()
            && let Ok(data) = file.extract_file(entry_index as u32)
        {
            let mut cur = String::new();
            for &c in &data {
                if c == 0 {
                    if !cur.is_empty() {
                        out.push(cur.to_lowercase());
                    }
                    cur.clear();
                } else {
                    cur.push(c as char);
                }
            }
        }
    }
    out
}
