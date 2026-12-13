//! The open project: its `.cwproj` data plus the loaded files (`ProjectFile.YmapFiles`, ...).

use std::path::{Path, PathBuf};

use cw_core::JenkIndex;
use cw_formats::rel::RelFile;
use cw_formats::{YndFile, YnvFile};
use cw_meta::{YmapFile, YtypFile};
use cw_resource::bounds::Bounds;
use cw_world::scenarios::ScenarioYmt;

use super::cwproj::{ProjectFile, ProjectFileKind};
use super::trains::TrainTrack;

/// Stable identity of a file inside the open project.
pub type FileId = u64;

/// Parsed contents of a project file.
#[derive(Clone, Debug)]
pub enum FileData {
    /// A ymap.
    Ymap(Box<YmapFile>),
    /// A ytyp.
    Ytyp(Box<YtypFile>),
    /// Collision bounds.
    Ybn(Box<Bounds>),
    /// Path nodes.
    Ynd(Box<YndFile>),
    /// Nav mesh.
    Ynv(Box<YnvFile>),
    /// Train track.
    Trains(Box<TrainTrack>),
    /// Scenario region (`.ymt`).
    Scenario(Box<ScenarioYmt>),
    /// Audio data (`.rel`).
    AudioRel(Box<RelFile>),
    /// Kept as raw bytes (drawables, textures): saved back unchanged.
    Raw(Vec<u8>),
    /// Not loaded (missing on disk or failed to parse; see [`ProjectEntry::error`]).
    Unloaded,
}

impl FileData {
    /// The ymap, if this is one.
    pub fn ymap(&self) -> Option<&YmapFile> {
        match self {
            FileData::Ymap(y) => Some(y),
            _ => None,
        }
    }
    /// The ymap, mutable.
    pub fn ymap_mut(&mut self) -> Option<&mut YmapFile> {
        match self {
            FileData::Ymap(y) => Some(y),
            _ => None,
        }
    }
    /// The ytyp, if this is one.
    pub fn ytyp(&self) -> Option<&YtypFile> {
        match self {
            FileData::Ytyp(y) => Some(y),
            _ => None,
        }
    }
    /// The ytyp, mutable.
    pub fn ytyp_mut(&mut self) -> Option<&mut YtypFile> {
        match self {
            FileData::Ytyp(y) => Some(y),
            _ => None,
        }
    }
    /// The ynd, if this is one.
    pub fn ynd(&self) -> Option<&YndFile> {
        match self {
            FileData::Ynd(y) => Some(y),
            _ => None,
        }
    }
    /// The ynd, mutable.
    pub fn ynd_mut(&mut self) -> Option<&mut YndFile> {
        match self {
            FileData::Ynd(y) => Some(y),
            _ => None,
        }
    }
    /// The ynv, if this is one.
    pub fn ynv(&self) -> Option<&YnvFile> {
        match self {
            FileData::Ynv(y) => Some(y),
            _ => None,
        }
    }
    /// The ynv, mutable.
    pub fn ynv_mut(&mut self) -> Option<&mut YnvFile> {
        match self {
            FileData::Ynv(y) => Some(y),
            _ => None,
        }
    }
    /// The bounds, if this is a ybn.
    pub fn ybn(&self) -> Option<&Bounds> {
        match self {
            FileData::Ybn(y) => Some(y),
            _ => None,
        }
    }
    /// The bounds, mutable.
    pub fn ybn_mut(&mut self) -> Option<&mut Bounds> {
        match self {
            FileData::Ybn(y) => Some(y),
            _ => None,
        }
    }
    /// The train track, if this is one.
    pub fn trains(&self) -> Option<&TrainTrack> {
        match self {
            FileData::Trains(y) => Some(y),
            _ => None,
        }
    }
    /// The train track, mutable.
    pub fn trains_mut(&mut self) -> Option<&mut TrainTrack> {
        match self {
            FileData::Trains(y) => Some(y),
            _ => None,
        }
    }
    /// The scenario region, if this is one.
    pub fn scenario(&self) -> Option<&ScenarioYmt> {
        match self {
            FileData::Scenario(y) => Some(y),
            _ => None,
        }
    }
    /// The scenario region, mutable.
    pub fn scenario_mut(&mut self) -> Option<&mut ScenarioYmt> {
        match self {
            FileData::Scenario(y) => Some(y),
            _ => None,
        }
    }
    /// The audio rel file, if this is one.
    pub fn rel(&self) -> Option<&RelFile> {
        match self {
            FileData::AudioRel(y) => Some(y),
            _ => None,
        }
    }
    /// The audio rel file, mutable.
    pub fn rel_mut(&mut self) -> Option<&mut RelFile> {
        match self {
            FileData::AudioRel(y) => Some(y),
            _ => None,
        }
    }
}

/// One file of the project.
#[derive(Clone, Debug)]
pub struct ProjectEntry {
    /// Identity.
    pub id: FileId,
    /// Kind.
    pub kind: ProjectFileKind,
    /// File name with extension (`map1.ymap`).
    pub name: String,
    /// Full path on disk (may not exist yet for new files).
    pub path: PathBuf,
    /// Contents.
    pub data: FileData,
    /// Unsaved changes.
    pub has_changed: bool,
    /// Why the file could not be loaded.
    pub error: Option<String>,
}

impl ProjectEntry {
    /// Name shown in the tree: `*` prefix for unsaved files.
    pub fn display_name(&self) -> String {
        format!("{}{}", if self.has_changed { "*" } else { "" }, self.name)
    }

    /// Name without extension (`map1`).
    pub fn stem(&self) -> String {
        let n = self.name.to_ascii_lowercase();
        n.split('.').next().unwrap_or("").to_string()
    }
}

/// The open project.
#[derive(Clone, Debug, Default)]
pub struct Project {
    /// The `.cwproj` data (name, version, path). The file name lists are rebuilt from
    /// [`Self::files`] when saving.
    pub file: ProjectFile,
    /// The loaded files in project order.
    pub files: Vec<ProjectEntry>,
    /// Unsaved changes to the project itself.
    pub has_changed: bool,
    next_id: FileId,
}

/// Parse file bytes into [`FileData`] by kind.
pub fn parse_file(kind: ProjectFileKind, name: &str, bytes: Vec<u8>) -> Result<FileData, String> {
    let res = || -> Result<cw_core::RawResource, String> {
        if cw_rpf::has_rsc7_header(&bytes) {
            cw_rpf::parse_rsc7(&bytes).map_err(|e| e.to_string())
        } else {
            Err("not an RSC7 resource".into())
        }
    };
    Ok(match kind {
        // RSC7 meta, PSO or RBF (cw-meta's any-format loaders)
        ProjectFileKind::Ymap => FileData::Ymap(Box::new(
            YmapFile::from_bytes(&bytes).map_err(|e| e.to_string())?,
        )),
        ProjectFileKind::Ytyp => FileData::Ytyp(Box::new(
            YtypFile::from_bytes(&bytes, name).map_err(|e| e.to_string())?,
        )),
        ProjectFileKind::Ybn => FileData::Ybn(Box::new(
            Bounds::from_resource(&res()?).map_err(|e| e.to_string())?,
        )),
        ProjectFileKind::Ynd => FileData::Ynd(Box::new(
            YndFile::from_resource_named(&res()?, name).map_err(|e| e.to_string())?,
        )),
        ProjectFileKind::Ynv => FileData::Ynv(Box::new(
            YnvFile::from_resource(&res()?).map_err(|e| e.to_string())?,
        )),
        ProjectFileKind::Trains => {
            let mut t = TrainTrack::parse(&String::from_utf8_lossy(&bytes));
            t.filename = name.to_string();
            FileData::Trains(Box::new(t))
        }
        ProjectFileKind::Scenario => FileData::Scenario(Box::new(
            ScenarioYmt::from_bytes(&bytes).map_err(|e| e.to_string())?,
        )),
        ProjectFileKind::AudioRel => FileData::AudioRel(Box::new(
            RelFile::from_bytes(&bytes, name).map_err(|e| e.to_string())?,
        )),
        _ => FileData::Raw(bytes),
    })
}

impl Project {
    /// `NewProject`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Allocate a file id.
    pub fn alloc_id(&mut self) -> FileId {
        self.next_id += 1;
        self.next_id
    }

    /// Entry by id.
    pub fn entry(&self, id: FileId) -> Option<&ProjectEntry> {
        self.files.iter().find(|f| f.id == id)
    }

    /// Entry by id, mutable.
    pub fn entry_mut(&mut self, id: FileId) -> Option<&mut ProjectEntry> {
        self.files.iter_mut().find(|f| f.id == id)
    }

    /// Entries of one kind.
    pub fn entries_of(&self, kind: ProjectFileKind) -> impl Iterator<Item = &ProjectEntry> {
        self.files.iter().filter(move |f| f.kind == kind)
    }

    /// Relative path of an entry as stored in the `.cwproj` (`GetRelativePath`, falling back to
    /// the file name).
    pub fn entry_rel_path(&self, e: &ProjectEntry) -> String {
        if e.path.as_os_str().is_empty() {
            return e.name.to_lowercase();
        }
        let r = self.file.relative_path(&e.path);
        if r.is_empty() {
            e.name.to_lowercase()
        } else {
            r
        }
    }

    /// `ContainsYmap(filename)` etc.: is a file with this relative name already in the project?
    pub fn contains_name(&self, kind: ProjectFileKind, rel: &str) -> bool {
        let rel = rel.to_lowercase();
        self.entries_of(kind)
            .any(|e| self.entry_rel_path(e).to_lowercase() == rel)
    }

    /// Add an entry (`AddYmapFile(YmapFile)`): fails when the same relative path is present.
    pub fn add_entry(
        &mut self,
        kind: ProjectFileKind,
        name: String,
        path: PathBuf,
        data: FileData,
    ) -> Option<FileId> {
        let probe = ProjectEntry {
            id: 0,
            kind,
            name: name.clone(),
            path: path.clone(),
            data: FileData::Unloaded,
            has_changed: false,
            error: None,
        };
        let rel = self.entry_rel_path(&probe);
        if self.contains_name(kind, &rel) {
            return None;
        }
        let idx = JenkIndex::global();
        idx.ensure(&name);
        idx.ensure(name.split('.').next().unwrap_or(""));
        let id = self.alloc_id();
        self.files.push(ProjectEntry {
            id,
            kind,
            name,
            path,
            data,
            has_changed: false,
            error: None,
        });
        self.has_changed = true;
        Some(id)
    }

    /// `RemoveYmapFile` etc.
    pub fn remove_entry(&mut self, id: FileId) -> Option<ProjectEntry> {
        let i = self.files.iter().position(|f| f.id == id)?;
        self.has_changed = true;
        Some(self.files.remove(i))
    }

    /// Open a `.cwproj` and load all its files (`OpenProject`). Files that fail to load stay in
    /// the project as [`FileData::Unloaded`] with an error; the error list is returned.
    pub fn open(path: &Path) -> Result<(Project, Vec<String>), String> {
        let file = ProjectFile::load(path)?;
        let mut p = Project {
            file,
            ..Default::default()
        };
        let mut errors = Vec::new();
        let lists = p.file.filenames.clone();
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        for (kind, names) in lists {
            for rel in names {
                let mut full = p.file.full_path(&rel);
                if !full.exists() {
                    let alt = folder.join(&rel);
                    if alt.exists() {
                        full = alt;
                    }
                }
                let name = Path::new(&rel.replace('\\', "/"))
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| rel.clone());
                let (data, err) = match std::fs::read(&full) {
                    Ok(b) => match parse_file(kind, &name, b) {
                        Ok(d) => (d, None),
                        Err(e) => (FileData::Unloaded, Some(format!("{name}: {e}"))),
                    },
                    Err(_) => (
                        FileData::Unloaded,
                        Some(format!("Couldn't find file: {}", full.display())),
                    ),
                };
                if let Some(e) = &err {
                    errors.push(e.clone());
                }
                let id = p.alloc_id();
                JenkIndex::global().ensure(name.split('.').next().unwrap_or(""));
                p.files.push(ProjectEntry {
                    id,
                    kind,
                    name,
                    path: full,
                    data,
                    has_changed: false,
                    error: err,
                });
            }
        }
        p.has_changed = false;
        Ok((p, errors))
    }

    /// Rebuild the `.cwproj` file name lists from the entries.
    pub fn sync_filenames(&mut self) {
        let mut lists: Vec<(ProjectFileKind, Vec<String>)> = ProjectFileKind::ALL
            .iter()
            .map(|k| (*k, Vec::new()))
            .collect();
        for e in &self.files {
            let rel = self.entry_rel_path(e);
            if let Some((_, l)) = lists.iter_mut().find(|(k, _)| *k == e.kind)
                && !l.contains(&rel)
            {
                l.push(rel);
            }
        }
        self.file.filenames = lists;
    }

    /// Write the `.cwproj` (`SaveProject`). With `new_path` the project is moved there first
    /// (`Save Project As`); relative file names are recomputed.
    pub fn save_project(&mut self, new_path: Option<&Path>) -> Result<(), String> {
        if let Some(np) = new_path {
            self.file.filepath = np.to_path_buf();
        }
        self.sync_filenames();
        self.file.save()?;
        self.has_changed = false;
        Ok(())
    }

    /// First free `<prefix><n>.<ext>` name (`NewYmap`: `map1.ymap`, `map2.ymap`, ...).
    pub fn free_name(&self, kind: ProjectFileKind, prefix: &str, ext: &str) -> String {
        let mut i = 1;
        loop {
            let n = format!("{prefix}{i}.{ext}");
            if !self.contains_name(kind, &n) {
                return n;
            }
            i += 1;
        }
    }

    /// Mark a file as changed.
    pub fn set_changed(&mut self, id: FileId) {
        if let Some(e) = self.entry_mut(id) {
            e.has_changed = true;
        }
    }

    /// Any unsaved change in the project or its files.
    pub fn any_changes(&self) -> bool {
        self.has_changed || self.files.iter().any(|f| f.has_changed)
    }

    /// Project ymap files whose name matches a hash (for world overrides / selection lookup).
    pub fn ymap_by_name_hash(&self, hash: u32) -> Option<&ProjectEntry> {
        self.entries_of(ProjectFileKind::Ymap)
            .find(|e| cw_core::joaat_lower(&e.stem()) == hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_remove_entries_and_names() {
        let mut p = Project::new();
        let n1 = p.free_name(ProjectFileKind::Ymap, "map", "ymap");
        assert_eq!(n1, "map1.ymap");
        let id = p
            .add_entry(
                ProjectFileKind::Ymap,
                n1.clone(),
                PathBuf::new(),
                FileData::Ymap(Box::default()),
            )
            .unwrap();
        assert_eq!(
            p.free_name(ProjectFileKind::Ymap, "map", "ymap"),
            "map2.ymap"
        );
        // duplicate name rejected
        assert!(
            p.add_entry(
                ProjectFileKind::Ymap,
                n1,
                PathBuf::new(),
                FileData::Unloaded
            )
            .is_none()
        );
        p.sync_filenames();
        assert_eq!(p.file.names(ProjectFileKind::Ymap), ["map1.ymap"]);
        assert!(p.remove_entry(id).is_some());
        assert!(p.files.is_empty());
    }
}
