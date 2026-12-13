//! The game index: everything `GameFileCache.Init` builds (DLC list, active map archives, entry
//! dictionaries, manifests, parent texture dictionaries, map caches, archetypes, strings).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_core::{Error, RawResource, Result, joaat, joaat_lower};
use cw_formats::cachedat::MapDataStoreNode;
use cw_formats::dlc::{
    DlcContentDataFile, DlcContentFile, DlcExtraFolderMountFile, DlcExtraTitleUpdateFile,
    DlcSetupFile,
};
use cw_formats::{CacheDatFile, Gxt2File};
use cw_meta::YtypFile;
use cw_rpf::{EntryRef, RpfFile, RpfManager, parse_rsc7};
use indexmap::IndexMap;
use rayon::prelude::*;

use crate::archetype::Archetype;
use crate::gtxd::{self, TxdRelationships};
use crate::manifest::YmfFile;
use crate::paths::{
    DlcPaths, dlc_name_from_path, dlc_overlay_path, dlc_platform_path, dlc_rpf_virtual_path,
};
use crate::types::{CacheOptions, FileKind};
use crate::util::CsDict;

/// Entry dictionary: short name hash -> archive entry.
pub type EntryDict = HashMap<u32, EntryRef>;

/// One DLC pack with its parsed `setup2.xml` / `content.xml` (`DlcSetupFile` + `LoadDicts`).
#[derive(Clone, Debug)]
pub struct DlcInfo {
    /// Pack folder name (`mpheist`).
    pub name: String,
    /// Parsed `setup2.xml` (`device_name` is `update` for the update pack).
    pub setup: DlcSetupFile,
    /// Parsed `content.xml`.
    pub content: DlcContentFile,
    /// The pack's `dlc.rpf`.
    pub rpf: Arc<RpfFile>,
    /// `dlc1.rpf` ... sub packs that exist.
    pub subpacks: Vec<Arc<RpfFile>>,
    /// `EXTRA_FOLDER_MOUNT_DATA` files, by platform path of their `content.xml` filename.
    pub extra_mounts: IndexMap<String, DlcExtraFolderMountFile>,
    /// `RPF_FILE` data files, by platform path.
    pub rpf_data_files: IndexMap<String, DlcContentDataFile>,
    /// `EXTRA_TITLE_UPDATE_DATA` file.
    pub extra_title_updates: Option<DlcExtraTitleUpdateFile>,
}

/// Information on a ytyp file (the archetypes themselves live in [`GameIndex::archetypes`]).
#[derive(Clone, Debug, Default)]
pub struct YtypInfo {
    /// Name hash.
    pub name_hash: u32,
    /// Name (as far as it is known).
    pub name: String,
    /// Archive path of the file.
    pub path: String,
    /// ytyp dependencies.
    pub dependencies: Vec<u32>,
    /// Hashes of the archetypes defined in the file.
    pub archetype_hashes: Vec<u32>,
}

/// The part of the index that only depends on the mods setting (`InitGlobal` +
/// `InitGlobalDicts`); reused when only the DLC level changes.
#[derive(Default)]
pub struct GlobalIndex {
    /// Mods are preferred.
    pub enable_mods: bool,
    /// `BaseRpfs` (after mod filtering).
    pub base_rpfs: Vec<Arc<RpfFile>>,
    /// `AllRpfs`.
    pub all_rpfs: Vec<Arc<RpfFile>>,
    /// `DlcRpfs`.
    pub dlc_rpfs: Vec<Arc<RpfFile>>,
    /// `YdrDict`.
    pub ydr: EntryDict,
    /// `YddDict`.
    pub ydd: EntryDict,
    /// `YtdDict`.
    pub ytd: EntryDict,
    /// `YftDict`.
    pub yft: EntryDict,
    /// `YcdDict`.
    pub ycd: EntryDict,
    /// `YedDict`.
    pub yed: EntryDict,
}

/// Everything the cache knows about the installed game (immutable once built).
#[derive(Default)]
pub struct GameIndex {
    /// Mod-independent part.
    pub global: Arc<GlobalIndex>,
    /// DLC content is enabled.
    pub enable_dlc: bool,
    /// Selected DLC level (pack folder name).
    pub selected_dlc: String,
    /// `DlcPaths` from `dlclist.xml`.
    pub dlc_paths: Vec<String>,
    /// DLC packs in load order (`DlcSetupFiles`).
    pub dlc_setup_files: Vec<DlcInfo>,
    /// Archives of the packs that are active up to the selected level (`DlcActiveRpfs`).
    pub dlc_active_rpfs: Vec<Arc<RpfFile>>,
    /// Cache files of the active DLC packs (`DlcCacheFileList`).
    pub dlc_cache_file_list: Vec<String>,
    /// Names of all packs in load order (`DlcNameList`).
    pub dlc_name_list: Vec<String>,
    /// Patched path / mount tables.
    pub dlc_paths_info: DlcPaths,
    /// `ActiveMapRpfFiles`.
    pub active_map_rpf_files: CsDict<String, Arc<RpfFile>>,
    /// `YmapDict` (active map archives).
    pub ymap: EntryDict,
    /// `YbnDict` (active map archives).
    pub ybn: EntryDict,
    /// `YnvDict`, extended with the navmeshes the nav grid uses.
    pub ynv: EntryDict,
    /// Path node files by short name hash (`nodes123`), as `Space.InitNodeGrid` collects them.
    pub ynd: EntryDict,
    /// `AllYmapsDict`.
    pub all_ymaps: EntryDict,
    /// `Gxt2Dict`.
    pub gxt2: EntryDict,
    /// `AllManifests`.
    pub manifests: Vec<YmfFile>,
    /// `hdtexturelookup`: asset name hash -> HD texture dictionary hash.
    pub hd_txd_lookup: HashMap<u32, u32>,
    /// `textureParents`: texture dictionary hash -> parent dictionary hash.
    pub texture_parents: HashMap<u32, u32>,
    /// `textureLookup`: texture name hash -> short name hash of a resident dictionary holding it.
    pub texture_lookup: HashMap<u32, u32>,
    /// `AllCacheFiles`.
    pub cache_files: Vec<Arc<CacheDatFile>>,
    /// `YmapHierarchyDict`.
    pub ymap_hierarchy: HashMap<u32, Arc<MapDataStoreNode>>,
    /// Nodes generated from ymaps that are not in any cache file.
    pub uncached_nodes: Vec<Arc<MapDataStoreNode>>,
    /// `YtypDict`.
    pub ytyps: HashMap<u32, YtypInfo>,
    /// `archetypeDict`.
    pub archetypes: HashMap<u32, Arc<Archetype>>,
    /// GXT2 global text (`GlobalText`).
    pub global_text: HashMap<u32, String>,
    /// Non fatal problems found while initialising.
    pub errors: Vec<String>,
}

impl GameIndex {
    /// Entry of `kind` with the given short name hash.
    pub fn entry(&self, kind: FileKind, hash: u32) -> Option<&EntryRef> {
        match kind {
            FileKind::Ydr => self.global.ydr.get(&hash),
            FileKind::Ydd => self.global.ydd.get(&hash),
            FileKind::Ytd => self.global.ytd.get(&hash),
            FileKind::Yft => self.global.yft.get(&hash),
            FileKind::Ybn => self.ybn.get(&hash),
            FileKind::Ymap => self.ymap.get(&hash),
            FileKind::Ynd => self.ynd.get(&hash),
            FileKind::Ynv => self.ynv.get(&hash),
        }
    }

    /// `GetArchetype`.
    pub fn archetype(&self, hash: u32) -> Option<&Arc<Archetype>> {
        self.archetypes.get(&hash)
    }

    /// `GetMapNode`.
    pub fn map_node(&self, hash: u32) -> Option<&Arc<MapDataStoreNode>> {
        self.ymap_hierarchy.get(&hash)
    }
}

// ---------------------------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------------------------

/// Read a resource entry (or an RSC7 file stored as binary) as a [`RawResource`].
pub fn read_raw_resource(e: &EntryRef) -> Result<RawResource> {
    if e.entry().is_resource() {
        e.extract_resource()
    } else {
        let bytes = e.extract_file()?;
        parse_rsc7(&bytes)
    }
}

/// Load a ymap entry: an RSC7 meta resource, or a PSO / RSC7 file stored as a plain binary.
pub fn read_ymap(e: &EntryRef) -> Result<cw_meta::YmapFile> {
    if e.entry().is_resource() {
        cw_meta::YmapFile::from_resource(&e.extract_resource()?)
    } else {
        cw_meta::YmapFile::from_bytes(&e.extract_file()?)
    }
}

/// Load a ytyp entry: an RSC7 meta resource, or a PSO / RSC7 file stored as a plain binary.
pub fn read_ytyp(e: &EntryRef) -> Result<YtypFile> {
    if e.entry().is_resource() {
        YtypFile::from_resource(&e.extract_resource()?, Some(&e.entry().name))
    } else {
        YtypFile::from_bytes(&e.extract_file()?, &e.entry().name)
    }
}

/// `GetFileXml` as text: the contents of the file at `path`.
fn read_text(rpf: &RpfManager, path: &str) -> Option<String> {
    let e = rpf.find_entry(path)?;
    if e.entry().is_directory() {
        return None;
    }
    e.extract_file().ok().map(|d| gtxd::utf8_text(&d))
}

fn short_hash(e: &cw_rpf::RpfEntry) -> u32 {
    if e.short_name_hash != 0 {
        e.short_name_hash
    } else {
        joaat_lower(e.short_name_lower())
    }
}

/// `GetModdedRpfList`.
pub fn modded_rpf_list(
    rpf: &RpfManager,
    list: &[Arc<RpfFile>],
    enable_mods: bool,
) -> Vec<Arc<RpfFile>> {
    if !enable_mods {
        return list
            .iter()
            .filter(|f| !f.path.starts_with("mods"))
            .cloned()
            .collect();
    }
    let mut mod_dict: HashMap<&str, &Arc<RpfFile>> = HashMap::new();
    for f in &rpf.all_rpfs {
        if let Some(s) = f.path.strip_prefix("mods\\") {
            mod_dict.insert(s, f);
        }
    }
    let all_paths: HashSet<&str> = rpf.all_rpfs.iter().map(|f| f.path.as_str()).collect();
    let mut out = Vec::new();
    for f in list {
        if let Some(m) = mod_dict.get(f.path.as_str()) {
            out.push((*m).clone());
        } else if f.path.starts_with("mods") {
            // this file isn't overriding anything when the base path does not exist
            let base = f.path.get(5..).unwrap_or("");
            if !all_paths.contains(base) {
                out.push(f.clone());
            }
        } else {
            out.push(f.clone());
        }
    }
    out
}

/// `InitGlobal` + `InitGlobalDicts`.
pub fn build_global(rpf: &RpfManager, enable_mods: bool) -> GlobalIndex {
    let base_rpfs = modded_rpf_list(rpf, &rpf.base_rpfs, enable_mods);
    let all_rpfs = modded_rpf_list(rpf, &rpf.all_rpfs, enable_mods);
    let dlc_rpfs = modded_rpf_list(rpf, &rpf.dlc_rpfs, enable_mods);

    let per: Vec<Vec<(u8, u32, u32)>> = all_rpfs
        .par_iter()
        .map(|f| {
            let mut v = Vec::new();
            for (i, e) in f.entries.iter().enumerate() {
                if e.is_directory() {
                    continue;
                }
                let n = e.name_lower.as_str();
                let k = if n.ends_with(".ydr") {
                    0
                } else if n.ends_with(".ydd") {
                    1
                } else if n.ends_with(".ytd") {
                    2
                } else if n.ends_with(".yft") {
                    3
                } else if n.ends_with(".ycd") {
                    4
                } else if n.ends_with(".yed") {
                    5
                } else {
                    continue;
                };
                v.push((k, short_hash(e), i as u32));
            }
            v
        })
        .collect();
    let mut g = GlobalIndex {
        enable_mods,
        base_rpfs,
        all_rpfs,
        dlc_rpfs,
        ..Default::default()
    };
    for (ri, v) in per.into_iter().enumerate() {
        let file = g.all_rpfs[ri].clone();
        for (k, h, i) in v {
            let er = EntryRef {
                file: file.clone(),
                index: i,
            };
            let d = match k {
                0 => &mut g.ydr,
                1 => &mut g.ydd,
                2 => &mut g.ytd,
                3 => &mut g.yft,
                4 => &mut g.ycd,
                _ => &mut g.yed,
            };
            d.insert(h, er);
        }
    }
    g
}

// ---------------------------------------------------------------------------------------------
// DLC
// ---------------------------------------------------------------------------------------------

struct DlcCtx<'a> {
    rpf: &'a RpfManager,
    paths: DlcPaths,
    errors: Vec<String>,
}

type PackDicts = (
    IndexMap<String, DlcExtraFolderMountFile>,
    IndexMap<String, DlcContentDataFile>,
    Option<DlcExtraTitleUpdateFile>,
);

impl DlcCtx<'_> {
    fn err(&mut self, msg: String) {
        log::warn!("{msg}");
        self.errors.push(msg);
    }

    /// `contentfile.LoadDicts`.
    fn load_dicts(
        &mut self,
        setup: &DlcSetupFile,
        content: &DlcContentFile,
        dlc_path: &str,
    ) -> PackDicts {
        let mut mounts = IndexMap::new();
        let mut rpfs = IndexMap::new();
        let mut etu = None;
        for df in &content.data_files {
            let dfn = dlc_platform_path(&df.filename);
            let resolved = {
                let p = df
                    .filename
                    .replace(&format!("{}:", setup.device_name), dlc_path)
                    .replace('/', "\\");
                self.paths.patched_path(&p)
            };
            match df.file_type.as_str() {
                "EXTRA_FOLDER_MOUNT_DATA" => {
                    if let Some(xml) = read_text(self.rpf, &resolved) {
                        match DlcExtraFolderMountFile::from_xml(&xml) {
                            Ok(f) => {
                                mounts.insert(dfn, f);
                            }
                            Err(e) => self.err(format!("{resolved}: {e}")),
                        }
                    }
                }
                "EXTRA_TITLE_UPDATE_DATA" => {
                    if let Some(xml) = read_text(self.rpf, &resolved) {
                        match DlcExtraTitleUpdateFile::from_xml(&xml) {
                            Ok(f) => etu = Some(f),
                            Err(e) => self.err(format!("{resolved}: {e}")),
                        }
                    }
                }
                "RPF_FILE" => {
                    rpfs.insert(dfn, df.clone());
                }
                _ => {}
            }
        }
        (mounts, rpfs, etu)
    }

    /// Parse setup2.xml + content.xml of a pack archive.
    fn load_pack(
        &mut self,
        dlc: &Arc<RpfFile>,
        device_override: Option<&str>,
        patched: bool,
    ) -> Result<DlcInfo> {
        let setup_path = format!("{}\\setup2.xml", dlc.path);
        let setup_path = if patched {
            self.paths.patched_path(&setup_path)
        } else {
            setup_path
        };
        let xml = read_text(self.rpf, &setup_path)
            .ok_or_else(|| Error::invalid(format!("{setup_path} not found")))?;
        let mut setup = DlcSetupFile::from_xml(&xml)?;
        let content_path = format!("{}\\{}", dlc.path, setup.dat_file);
        let content_path = if patched {
            self.paths.patched_path(&content_path)
        } else {
            content_path
        };
        let xml = read_text(self.rpf, &content_path)
            .ok_or_else(|| Error::invalid(format!("{content_path} not found")))?;
        let content = DlcContentFile::from_xml(&xml)?;
        if let Some(d) = device_override {
            setup.device_name = d.to_string();
        }
        let (extra_mounts, rpf_data_files, extra_title_updates) =
            self.load_dicts(&setup, &content, &dlc.path);
        Ok(DlcInfo {
            name: dlc_name_from_path(&dlc.path),
            setup,
            content,
            rpf: dlc.clone(),
            subpacks: Vec::new(),
            extra_mounts,
            rpf_data_files,
            extra_title_updates,
        })
    }
}

type DlcListResult = (Vec<String>, Vec<DlcInfo>, DlcPaths, String);

/// `InitDlcList`: dlclist.xml, patched paths of update.rpf, pack setup / content files.
fn init_dlc_list(
    rpf: &RpfManager,
    global: &GlobalIndex,
    requested: Option<&str>,
    errors: &mut Vec<String>,
) -> DlcListResult {
    let mut ctx = DlcCtx {
        rpf,
        paths: DlcPaths::default(),
        errors: Vec::new(),
    };
    let mut dlc_paths = Vec::new();

    let dlclistpath = "update\\update.rpf\\common\\data\\dlclist.xml";
    match read_text(rpf, dlclistpath) {
        None => ctx.err(format!("InitDlcList: Couldn't load {dlclistpath}.")),
        Some(xml) => match roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')) {
            Err(e) => ctx.err(format!("InitDlcList: {dlclistpath}: {e}")),
            Ok(doc) => {
                for pathsnode in doc.root_element().children() {
                    for item in pathsnode.children().filter(|c| c.is_element()) {
                        let text: String = item
                            .descendants()
                            .filter(|n| n.is_text())
                            .filter_map(|n| n.text())
                            .collect();
                        dlc_paths.push(
                            text.trim()
                                .to_lowercase()
                                .replace('\\', "/")
                                .replace("platform:", "x64"),
                        );
                    }
                }
            }
        },
    }

    // dlc path names in the format dlclist.xml uses
    let mut dlc_dict: HashMap<String, Arc<RpfFile>> = HashMap::new();
    let mut dlc_dict2: HashMap<String, Arc<RpfFile>> = HashMap::new();
    for dlcrpf in &global.dlc_rpfs {
        if dlcrpf.name_lower == "dlc.rpf" {
            dlc_dict.insert(dlc_rpf_virtual_path(&dlcrpf.path), dlcrpf.clone());
            dlc_dict2.insert(dlc_name_from_path(&dlcrpf.path), dlcrpf.clone());
        }
    }

    // patched file paths from update.rpf
    let updrpfpath = "update\\update.rpf";
    match rpf.find_rpf_file(updrpfpath) {
        Some(updrpf) => match ctx.load_pack(&updrpf, Some("update"), false) {
            Ok(info) => {
                if let Some(etu) = &info.extra_title_updates {
                    for tumount in &etu.mounts {
                        let lpath = tumount.path.to_lowercase();
                        let relpath = lpath.replace('/', "\\").replace("update:\\", "");
                        let dlcname = dlc_name_from_path(&relpath);
                        let Some(dlcfile) = dlc_dict2.get(&dlcname) else {
                            continue;
                        };
                        let dlcpath = format!("{}\\", dlcfile.path);
                        for fi in updrpf.get_files(&relpath, true) {
                            let Some(file) = updrpf.entry(fi) else {
                                continue;
                            };
                            let fpath = &file.path;
                            let mut frelpath = fpath
                                .replace(updrpfpath, "update:")
                                .replace('\\', "/")
                                .replace(&lpath, &dlcpath)
                                .replace('/', "\\");
                            if let Some(s) = frelpath.strip_prefix("mods\\") {
                                frelpath = s.to_string();
                            }
                            ctx.paths.patched.insert(frelpath, fpath.clone());
                        }
                    }
                }
            }
            Err(e) => ctx.err(format!("InitDlcList: update.rpf setup: {e}")),
        },
        None => ctx.err("InitDlcList: update.rpf not found!".to_string()),
    }

    let mut setups: Vec<DlcInfo> = Vec::new();
    let mut folder_mounts = Vec::new();
    for path in &dlc_paths {
        let Some(dlcfile) = dlc_dict.get(path) else {
            continue;
        };
        match ctx.load_pack(dlcfile, None, true) {
            Ok(info) => {
                for m in info.extra_mounts.values() {
                    folder_mounts.extend(m.folder_mounts.iter().cloned());
                }
                setups.push(info);
            }
            Err(e) => ctx.err(format!("InitDlcList: Error processing DLC {path}\n{e}")),
        }
    }
    ctx.paths.folder_mounts = folder_mounts;

    // load the DLC in the correct order
    setups.sort_by_key(|s| s.setup.order);

    let mut selected = requested.unwrap_or("").to_string();
    if selected.is_empty()
        && let Some(last) = setups.last()
    {
        selected = last.name.clone();
    }
    errors.append(&mut ctx.errors);
    (dlc_paths, setups, ctx.paths, selected)
}

struct ActiveMap<'a> {
    rpf: &'a RpfManager,
    paths: &'a DlcPaths,
    active: CsDict<String, Arc<RpfFile>>,
    overlays: HashMap<String, Vec<String>>,
}

impl ActiveMap<'_> {
    /// `AddDlcActiveMapRpfFile`.
    fn add_active(&mut self, vpath: &str, phpath: &str) {
        let vpath = vpath.to_lowercase();
        let phpath = phpath.to_lowercase();
        if phpath.ends_with(".rpf")
            && let Some(f) = self.rpf.find_rpf_file(&phpath)
        {
            self.active.insert(vpath, f);
        }
    }

    /// `AddDlcOverlayRpf`.
    fn add_overlay(&mut self, path: &str, umpath: &str, device: &str) {
        let opath = dlc_overlay_path(umpath, device);
        if opath == path {
            return;
        }
        self.overlays
            .entry(opath)
            .or_default()
            .push(path.to_string());
    }

    /// `RemoveDlcActiveMapRpfFile`.
    fn remove_active(&mut self, vpath: &str) {
        if let Some(list) = self.overlays.remove(vpath) {
            for o in list {
                self.active.remove(&o);
            }
        }
        self.active.remove(&vpath.to_string());
    }

    /// `GetDlcRpfPhysicalPath`.
    fn physical(&self, path: &str, setup: &DlcInfo) -> String {
        let subs: Vec<String> = setup.subpacks.iter().map(|s| s.path.clone()).collect();
        let rpf = self.rpf;
        self.paths.rpf_physical_path(
            path,
            &setup.setup.device_name,
            &setup.rpf.path,
            &subs,
            &|p| rpf.find_rpf_file(p).is_some(),
        )
    }
}

type ActiveMapResult = (CsDict<String, Arc<RpfFile>>, Vec<Arc<RpfFile>>, Vec<String>);

/// `InitActiveMapRpfFiles`.
fn init_active_map_rpf_files(
    rpf: &RpfManager,
    global: &GlobalIndex,
    paths: &DlcPaths,
    setups: &mut [DlcInfo],
    enable_dlc: bool,
    selected_dlc: &str,
) -> ActiveMapResult {
    let mut am = ActiveMap {
        rpf,
        paths,
        active: CsDict::new(),
        overlays: HashMap::new(),
    };
    for baserpf in &global.base_rpfs {
        let path = baserpf.path.replace('\\', "/");
        if path == "common.rpf" {
            am.active.insert("common".to_string(), baserpf.clone());
        } else {
            match path.find('/') {
                Some(bsind) if bsind > 0 && bsind < path.len() => {
                    am.active
                        .insert(format!("x64{}", &path[bsind..]), baserpf.clone());
                }
                _ => am.active.insert(path, baserpf.clone()),
            }
        }
    }

    let mut dlc_active = Vec::new();
    let mut cache_files = Vec::new();
    if !enable_dlc {
        return (am.active, dlc_active, cache_files);
    }

    // include update.rpf so that files not in child rpfs can be used
    if let Some(upd) = global
        .dlc_rpfs
        .iter()
        .find(|r| r.name_lower == "update.rpf")
    {
        am.active.insert(upd.path.replace('\\', "/"), upd.clone());
    }

    #[allow(clippy::needless_range_loop)]
    for si in 0..setups.len() {
        let dlcfile = setups[si].rpf.clone();
        dlc_active.push(dlcfile.clone());

        for i in 1..=setups[si].setup.sub_pack_count.max(0) {
            let subpath = dlcfile.path.replace("\\dlc.rpf", &format!("\\dlc{i}.rpf"));
            if let Some(sub) = rpf.find_rpf_file(&subpath) {
                dlc_active.push(sub.clone());
                setups[si].subpacks.push(sub);
            }
        }

        let dlcname = dlc_name_from_path(&dlcfile.path);
        if dlcname == "patchday27ng" && selected_dlc != dlcname {
            continue; // hack: this DLC completely breaks the map
        }

        let device = setups[si].setup.device_name.clone();
        let rpf_data: Vec<(String, DlcContentDataFile)> = setups[si]
            .rpf_data_files
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, df) in &rpf_data {
            let umpath = paths.unmounted_path(&df.filename);
            let phpath = am.physical(&umpath, &setups[si]);
            am.add_overlay(key, &umpath, &device);
            am.add_active(key, &phpath);
        }

        let content = setups[si].content.clone();
        for changeset in &content.content_change_sets {
            if changeset.use_cache_loader
                && let Some(csname) = &changeset.change_set_name
            {
                let cachehash = joaat(&csname.to_lowercase());
                let cachefilename = format!("{dlcname}_{cachehash}_cache_y.dat");
                let cachefilepath = format!(
                    "{}\\x64\\data\\cacheloaderdata_dlc\\{cachefilename}",
                    dlcfile.path
                );
                cache_files.push(paths.patched_path(&cachefilepath));
            }
            if let Some(files) = &changeset.files_to_enable {
                for file in files {
                    let dfn = dlc_platform_path(file);
                    if setups[si].extra_mounts.contains_key(&dfn) {
                        // folder mount: nothing to do
                    } else if let Some(df) = setups[si].rpf_data_files.get(&dfn).cloned() {
                        let phpath = am.physical(&df.filename, &setups[si]);
                        am.add_overlay(&dfn, &df.filename, &device);
                        am.add_active(&dfn, &phpath);
                    }
                }
            }
            if let Some(mapcs_list) = &changeset.map_change_set_data {
                for mapcs in mapcs_list {
                    if let Some(files) = &mapcs.files_to_invalidate {
                        for file in files {
                            let upath = paths.mounted_path(file);
                            let fpath = dlc_platform_path(&upath);
                            if fpath.ends_with(".rpf") {
                                am.remove_active(&fpath);
                            }
                        }
                    }
                    if let Some(files) = &mapcs.files_to_enable {
                        for file in files {
                            let fpath = dlc_platform_path(file);
                            let umpath = paths.unmounted_path(&fpath);
                            let phpath = am.physical(&umpath, &setups[si]);
                            am.add_overlay(&fpath, &umpath, &device);
                            am.add_active(&fpath, &phpath);
                        }
                    }
                }
            }
        }

        if dlcname == selected_dlc {
            break; // everything is loaded up to the selected DLC
        }
    }
    (am.active, dlc_active, cache_files)
}

// ---------------------------------------------------------------------------------------------
// the rest of Init
// ---------------------------------------------------------------------------------------------

fn collect_entries(
    rpfs: impl IntoIterator<Item = Arc<RpfFile>>,
    pred: impl Fn(&cw_rpf::RpfEntry) -> bool,
) -> Vec<EntryRef> {
    let mut out = Vec::new();
    for f in rpfs {
        for (i, e) in f.entries.iter().enumerate() {
            if !e.is_directory() && pred(e) {
                out.push(EntryRef {
                    file: f.clone(),
                    index: i as u32,
                });
            }
        }
    }
    out
}

fn dict_of(rpfs: impl IntoIterator<Item = Arc<RpfFile>>, ext: &str) -> EntryDict {
    let mut d = EntryDict::new();
    for e in collect_entries(rpfs, |e| e.name_lower.ends_with(ext)) {
        d.insert(short_hash(e.entry()), e);
    }
    d
}

/// `InitMapDicts`, plus the path node / navmesh dictionaries of `Space.InitNodeGrid` /
/// `InitNavGrid`.
fn init_map_dicts(idx: &mut GameIndex, rpf: &RpfManager) {
    let active: Vec<Arc<RpfFile>> = idx.active_map_rpf_files.values().cloned().collect();
    idx.ymap = dict_of(active.clone(), ".ymap");
    idx.ybn = dict_of(active.clone(), ".ybn");
    idx.ynv = dict_of(active, ".ynv");
    idx.all_ymaps = dict_of(idx.global.all_rpfs.iter().cloned(), ".ymap");

    // paths and navmeshes: base rpfs, update.rpf children, active DLC pack children
    let mut ynd_src: Vec<Arc<RpfFile>> = idx.global.base_rpfs.clone();
    let mut ynv_src = ynd_src.clone();
    if idx.enable_dlc {
        if let Some(upd) = rpf.find_rpf_file("update\\update.rpf") {
            for c in &upd.children {
                ynd_src.push(c.clone());
                ynv_src.push(c.clone());
            }
        }
        for dlcrpf in &idx.dlc_active_rpfs {
            for c in &dlcrpf.children {
                ynv_src.push(c.clone());
                // "don't override update.rpf YNDs with x64 ones!"
                if !dlcrpf.path.starts_with("x64") {
                    ynd_src.push(c.clone());
                }
            }
        }
    }
    idx.ynd = dict_of(ynd_src, ".ynd");
    for (k, v) in dict_of(ynv_src, ".ynv") {
        idx.ynv.insert(k, v);
    }
}

/// `InitManifestDicts`.
fn init_manifests(idx: &mut GameIndex) {
    let active: Vec<Arc<RpfFile>> = idx.active_map_rpf_files.values().cloned().collect();
    let entries = collect_entries(active, |e| e.name_lower.ends_with(".ymf"));
    let results: Vec<(String, Result<YmfFile>)> = entries
        .par_iter()
        .map(|e| {
            (
                e.path().to_string(),
                e.extract_file().and_then(|d| YmfFile::from_bytes(&d)),
            )
        })
        .collect();
    for (path, r) in results {
        match r {
            Ok(ymf) => {
                for b in &ymf.hd_txd_bindings {
                    let target = joaat_lower(&b.target_asset);
                    let hd = joaat_lower(&b.hd_txd);
                    idx.hd_txd_lookup.insert(target, hd);
                }
                idx.manifests.push(ymf);
            }
            Err(e) => idx.errors.push(format!("{path}: {e}")),
        }
    }
}

/// `InitGtxds` (the relationships; the resident dictionaries are scanned by the cache).
fn init_gtxds(idx: &mut GameIndex) {
    let mut rpfs: Vec<Arc<RpfFile>> = idx.active_map_rpf_files.values().cloned().collect();
    if idx.enable_dlc {
        rpfs.extend(idx.dlc_active_rpfs.iter().cloned());
    }
    let entries = collect_entries(rpfs, |e| {
        matches!(
            e.name_lower.as_str(),
            "gtxd.ymt" | "gtxd.meta" | "mph4_gtxd.ymt" | "vehicles.meta"
        )
    });
    let results: Vec<(String, Result<TxdRelationships>)> = entries
        .par_iter()
        .map(|e| {
            let name = e.entry().name_lower.clone();
            let r = e.extract_file().and_then(|d| {
                if name == "vehicles.meta" {
                    gtxd::parse_vehicles_txd_relationships(&d)
                } else {
                    gtxd::parse_gtxd(&name, &d)
                }
            });
            (e.path().to_string(), r)
        })
        .collect();
    let mut parents: HashMap<u32, u32> = HashMap::new();
    for (path, r) in results {
        match r {
            Ok(rels) => {
                for (child, parent) in rels {
                    parents
                        .entry(joaat_lower(&child))
                        .or_insert_with(|| joaat_lower(&parent));
                }
            }
            Err(e) => idx.errors.push(format!("{path}: {e}")),
        }
    }
    idx.texture_parents = parents;
}

/// Load one cache file (`loadCacheFile`) and register its map nodes.
fn load_cache_file(
    idx: &mut GameIndex,
    rpf: &RpfManager,
    path: &str,
    final_attempt: bool,
) -> Option<Arc<CacheDatFile>> {
    let res = rpf
        .find_entry(path)
        .map(|e| e.extract_file().and_then(|d| CacheDatFile::from_bytes(&d)));
    match res {
        Some(Ok(cache)) => {
            let cache = Arc::new(cache);
            for node in &cache.all_map_nodes {
                if idx.ymap.contains_key(&node.name.0) {
                    idx.ymap_hierarchy
                        .insert(node.name.0, Arc::new(node.clone()));
                }
            }
            idx.cache_files.push(cache.clone());
            Some(cache)
        }
        Some(Err(e)) => {
            idx.errors.push(format!("{path}: {e}"));
            None
        }
        None => {
            if final_attempt {
                idx.errors.push(format!(
                    "{path}: main cachefile not loaded! Possibly an unsupported GTAV installation version."
                ));
            }
            None
        }
    }
}

/// `InitMapCaches`.
fn init_map_caches(idx: &mut GameIndex, rpf: &RpfManager) {
    if idx.enable_dlc {
        let main = load_cache_file(
            idx,
            rpf,
            "update\\update.rpf\\common\\data\\gta5_cache_y.dat",
            false,
        );
        if main.is_none() {
            load_cache_file(
                idx,
                rpf,
                "update\\update2.rpf\\common\\data\\gta5_cache_y.dat",
                true,
            );
        }
        for p in idx.dlc_cache_file_list.clone() {
            load_cache_file(idx, rpf, &p, false);
        }
    } else {
        load_cache_file(idx, rpf, "common.rpf\\data\\gta5_cache_y.dat", true);
    }
}

/// Scan ymaps that no cache file knows to generate map data store nodes (`Space.InitCacheData`).
fn scan_uncached_ymaps(idx: &mut GameIndex) {
    let mut known: HashSet<u32> = HashSet::new();
    for c in &idx.cache_files {
        for n in &c.all_map_nodes {
            known.insert(n.name.0);
        }
    }
    let active: Vec<Arc<RpfFile>> = idx.active_map_rpf_files.values().cloned().collect();
    let entries = collect_entries(active, |e| {
        e.name_lower.ends_with(".ymap") && !known.contains(&short_hash(e))
    });
    let nodes: Vec<Option<MapDataStoreNode>> = entries
        .par_iter()
        .map(|e| {
            let y = read_ymap(e).ok()?;
            let d = &y.cmap_data;
            if d.name == 0 {
                return None;
            }
            Some(MapDataStoreNode {
                name: d.name.into(),
                parent_name: d.parent.into(),
                content_flags: d.content_flags,
                streaming_extents_min: d.streaming_extents_min,
                streaming_extents_max: d.streaming_extents_max,
                entities_extents_min: d.entities_extents_min,
                entities_extents_max: d.entities_extents_max,
                ..Default::default()
            })
        })
        .collect();
    for n in nodes.into_iter().flatten() {
        idx.uncached_nodes.push(Arc::new(n));
    }
}

struct YtypResult {
    info: YtypInfo,
    archetypes: Vec<Archetype>,
}

fn load_ytyp(e: &EntryRef) -> Result<YtypResult> {
    let ytyp = read_ytyp(e)?;
    let YtypFile {
        name_hash,
        name,
        archetypes,
        dependencies,
        ..
    } = ytyp;
    let archetypes: Vec<Archetype> = archetypes
        .into_iter()
        .filter(|a| a.hash() != 0)
        .map(|a| Archetype::new(a, name_hash))
        .collect();
    Ok(YtypResult {
        info: YtypInfo {
            name_hash,
            name,
            path: e.path().to_string(),
            dependencies,
            archetype_hashes: archetypes.iter().map(|a| a.hash).collect(),
        },
        archetypes,
    })
}

/// `InitArchetypeDicts`.
fn init_archetypes(idx: &mut GameIndex) {
    let rpfs: Vec<Arc<RpfFile>> = if idx.enable_dlc {
        idx.global.all_rpfs.clone()
    } else {
        idx.global.base_rpfs.clone()
    };
    let enable_dlc = idx.enable_dlc;
    let entries: Vec<EntryRef> = collect_entries(rpfs, |e| e.name_lower.ends_with(".ytyp"))
        .into_iter()
        .filter(|e| enable_dlc || !e.file.path.starts_with("update"))
        .collect();
    let results: Vec<(String, Result<YtypResult>)> = entries
        .par_iter()
        .map(|e| (e.path().to_string(), load_ytyp(e)))
        .collect();
    for (path, r) in results {
        match r {
            Ok(r) => {
                if r.archetypes.is_empty() {
                    idx.errors.push(format!("{path}: no archetypes found"));
                }
                idx.ytyps.insert(r.info.name_hash, r.info);
                for a in r.archetypes {
                    idx.archetypes.insert(a.hash, Arc::new(a));
                }
            }
            Err(e) => idx.errors.push(format!("{path}: {e}")),
        }
    }
}

/// `InitStringDicts`: the GXT2 files of the language and the global text table.
fn init_strings(idx: &mut GameIndex, rpf: &RpfManager, language: &str) {
    let langstr = format!("{language}_rel");
    let langstr2 = format!("{language}dlc.rpf");
    let langstr3 = format!("{language}.rpf");
    let rpfs = idx.global.all_rpfs.clone();
    for e in collect_entries(rpfs, |e| {
        e.name_lower.ends_with(".gxt2")
            && (e.path.contains(&langstr)
                || e.path.contains(&langstr2)
                || e.path.contains(&langstr3))
    }) {
        idx.gxt2.insert(short_hash(e.entry()), e);
    }
    let globalpath = format!("x64b.rpf\\data\\lang\\{langstr}.rpf\\global.gxt2");
    if let Some(e) = rpf.find_entry(&globalpath) {
        match e.extract_file().and_then(|d| Gxt2File::from_bytes(&d)) {
            Ok(g) => {
                for t in g.text_entries {
                    idx.global_text.insert(t.hash, t.text);
                }
            }
            Err(err) => idx.errors.push(format!("{globalpath}: {err}")),
        }
    }
}

/// Texture dictionaries that stay resident in the game: their textures are found by name alone.
pub const RESIDENT_TXDS: [&str; 2] = ["mapdetail", "vehshare"];

/// Build the complete index (`Init` after the RPF scan): `InitDlc` and everything after it.
pub fn build_game_index(
    rpf: &RpfManager,
    global: Arc<GlobalIndex>,
    opts: &CacheOptions,
    progress: &dyn Fn(&str),
) -> GameIndex {
    let mut idx = GameIndex {
        global: global.clone(),
        enable_dlc: opts.enable_dlc,
        ..Default::default()
    };

    progress("Building DLC List...");
    let mut errors = Vec::new();
    let (dlc_paths, mut setups, paths, selected) =
        init_dlc_list(rpf, &global, opts.dlc_level.as_deref(), &mut errors);
    idx.dlc_paths = dlc_paths;
    idx.selected_dlc = selected;
    idx.dlc_name_list = setups.iter().map(|s| s.name.clone()).collect();
    idx.dlc_paths_info = paths;

    progress("Building active RPF dictionary...");
    let (active, dlc_active, cache_files) = init_active_map_rpf_files(
        rpf,
        &global,
        &idx.dlc_paths_info,
        &mut setups,
        idx.enable_dlc,
        &idx.selected_dlc,
    );
    idx.active_map_rpf_files = active;
    idx.dlc_active_rpfs = dlc_active;
    idx.dlc_cache_file_list = cache_files;
    idx.dlc_setup_files = setups;
    idx.errors = errors;

    progress("Building map dictionaries...");
    init_map_dicts(&mut idx, rpf);

    progress("Loading manifests...");
    init_manifests(&mut idx);

    progress("Loading global texture list...");
    init_gtxds(&mut idx);

    progress("Loading cache...");
    init_map_caches(&mut idx, rpf);
    if opts.scan_uncached_ymaps {
        progress("Scanning uncached ymaps...");
        scan_uncached_ymaps(&mut idx);
    }

    if opts.load_archetypes {
        progress("Loading archetypes...");
        init_archetypes(&mut idx);
    }

    if opts.load_strings {
        progress("Loading strings...");
        init_strings(&mut idx, rpf, &opts.language);
    }
    for e in &idx.errors {
        log::warn!("{e}");
    }
    idx
}
