//! CodeWalker project files (`ProjectFile.cs`): the `.cwproj` XML with the project name, version
//! and the relative file names of every file kind, plus CodeWalker's relative / full path rules.

use std::path::{Component, Path, PathBuf};

/// The file kinds a project can hold, in the order of the `.cwproj` lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProjectFileKind {
    /// `.ymap` map data.
    Ymap,
    /// `.ytyp` archetype definitions.
    Ytyp,
    /// `.ybn` collision bounds.
    Ybn,
    /// `.ynd` path nodes.
    Ynd,
    /// `.ynv` nav meshes.
    Ynv,
    /// Train track `.dat` files.
    Trains,
    /// Scenario `.ymt` files.
    Scenario,
    /// Audio `.rel` / `.dat` files.
    AudioRel,
    /// `.ydr` drawables.
    Ydr,
    /// `.ydd` drawable dictionaries.
    Ydd,
    /// `.yft` fragments.
    Yft,
    /// `.ytd` texture dictionaries.
    Ytd,
}

impl ProjectFileKind {
    /// All kinds in `.cwproj` order.
    pub const ALL: [ProjectFileKind; 12] = [
        Self::Ymap,
        Self::Ytyp,
        Self::Ybn,
        Self::Ynd,
        Self::Ynv,
        Self::Trains,
        Self::Scenario,
        Self::AudioRel,
        Self::Ydr,
        Self::Ydd,
        Self::Yft,
        Self::Ytd,
    ];

    /// The XML list element name (`YmapFilenames`, ...).
    pub fn xml_name(self) -> &'static str {
        match self {
            Self::Ymap => "YmapFilenames",
            Self::Ytyp => "YtypFilenames",
            Self::Ybn => "YbnFilenames",
            Self::Ynd => "YndFilenames",
            Self::Ynv => "YnvFilenames",
            Self::Trains => "TrainsFilenames",
            Self::Scenario => "ScenarioFilenames",
            Self::AudioRel => "AudioRelFilenames",
            Self::Ydr => "YdrFilenames",
            Self::Ydd => "YddFilenames",
            Self::Yft => "YftFilenames",
            Self::Ytd => "YtdFilenames",
        }
    }

    /// The project explorer folder name (`Ymap Files`, ...).
    pub fn folder_name(self) -> &'static str {
        match self {
            Self::Ymap => "Ymap Files",
            Self::Ytyp => "Ytyp Files",
            Self::Ybn => "Ybn Files",
            Self::Ynd => "Ynd Files",
            Self::Ynv => "Ynv Files",
            Self::Trains => "Trains Files",
            Self::Scenario => "Scenario Files",
            Self::AudioRel => "Audio Rel Files",
            Self::Ydr => "Ydr Files",
            Self::Ydd => "Ydd Files",
            Self::Yft => "Yft Files",
            Self::Ytd => "Ytd Files",
        }
    }

    /// Short label (`Ymap`, `Trains`, ...).
    pub fn label(self) -> &'static str {
        match self {
            Self::Ymap => "Ymap",
            Self::Ytyp => "Ytyp",
            Self::Ybn => "Ybn",
            Self::Ynd => "Ynd",
            Self::Ynv => "Ynv",
            Self::Trains => "Trains",
            Self::Scenario => "Scenario",
            Self::AudioRel => "Audio",
            Self::Ydr => "Ydr",
            Self::Ydd => "Ydd",
            Self::Yft => "Yft",
            Self::Ytd => "Ytd",
        }
    }

    /// Kind of a file name by its extension (as `OpenFiles` does). Train tracks are `.dat`
    /// files named `trains*.dat`; other `.dat` / `.rel` files are audio.
    pub fn from_file_name(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        let lower = lower.strip_suffix(".xml").unwrap_or(&lower);
        let ext = lower.rsplit('.').next().unwrap_or("");
        Some(match ext {
            "ymap" => Self::Ymap,
            "ytyp" => Self::Ytyp,
            "ybn" => Self::Ybn,
            "ynd" => Self::Ynd,
            "ynv" => Self::Ynv,
            "ymt" => Self::Scenario,
            "ydr" => Self::Ydr,
            "ydd" => Self::Ydd,
            "yft" => Self::Yft,
            "ytd" => Self::Ytd,
            "rel" => Self::AudioRel,
            "dat" => {
                let fname = lower.rsplit(['/', '\\']).next().unwrap_or(lower);
                if fname.starts_with("trains") {
                    Self::Trains
                } else if fname.contains(".dat") && fname.len() > 4 {
                    // audio data files: *.dat151 / *.dat54 etc.
                    Self::AudioRel
                } else {
                    return None;
                }
            }
            e if e.starts_with("dat") => Self::AudioRel,
            _ => return None,
        })
    }
}

/// The contents of a `.cwproj` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    /// Friendly project name.
    pub name: String,
    /// File format version (1).
    pub version: i32,
    /// Relative (or absolute) file names per kind, in [`ProjectFileKind::ALL`] order.
    pub filenames: Vec<(ProjectFileKind, Vec<String>)>,
    /// Full path of the `.cwproj` file (empty for a new, unsaved project).
    pub filepath: PathBuf,
}

impl Default for ProjectFile {
    fn default() -> Self {
        Self {
            name: "New CodeWalker Project".into(),
            version: 1,
            filenames: ProjectFileKind::ALL
                .iter()
                .map(|k| (*k, Vec::new()))
                .collect(),
            filepath: PathBuf::new(),
        }
    }
}

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '&' => o.push_str("&amp;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            _ => o.push(c),
        }
    }
    o
}

impl ProjectFile {
    /// File names of one kind.
    pub fn names(&self, kind: ProjectFileKind) -> &[String] {
        self.filenames
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[])
    }

    /// Mutable file names of one kind.
    pub fn names_mut(&mut self, kind: ProjectFileKind) -> &mut Vec<String> {
        if let Some(i) = self.filenames.iter().position(|(k, _)| *k == kind) {
            &mut self.filenames[i].1
        } else {
            self.filenames.push((kind, Vec::new()));
            &mut self.filenames.last_mut().expect("just pushed").1
        }
    }

    /// The file name without its folder (`Filename`).
    pub fn file_name(&self) -> String {
        self.filepath
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Serialise to the `.cwproj` XML (`ProjectFile.Save`).
    pub fn to_xml(&self) -> String {
        let mut s = String::new();
        s.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n");
        s.push_str("<CodeWalkerProject>\r\n");
        s.push_str(&format!("  <Name>{}</Name>\r\n", xml_escape(&self.name)));
        s.push_str(&format!("  <Version value=\"{}\" />\r\n", self.version));
        for kind in ProjectFileKind::ALL {
            let names = self.names(kind);
            let tag = kind.xml_name();
            if names.is_empty() {
                s.push_str(&format!("  <{tag} />\r\n"));
            } else {
                s.push_str(&format!("  <{tag}>\r\n"));
                for n in names {
                    s.push_str(&format!("    <Item>{}</Item>\r\n", xml_escape(n)));
                }
                s.push_str(&format!("  </{tag}>\r\n"));
            }
        }
        s.push_str("</CodeWalkerProject>");
        s
    }

    /// Parse `.cwproj` XML (`ProjectFile.Load`). `filepath` is the full path of the file.
    pub fn from_xml(xml: &str, filepath: &Path) -> Result<Self, String> {
        let xml = xml.trim_start_matches('\u{feff}');
        let doc = roxmltree::Document::parse(xml).map_err(|e| format!("invalid XML: {e}"))?;
        let root = doc.root_element();
        let child = |name: &str| root.children().find(|n| n.has_tag_name(name));
        let mut p = ProjectFile {
            name: child("Name")
                .and_then(|n| n.text())
                .unwrap_or_default()
                .to_string(),
            version: child("Version")
                .and_then(|n| n.attribute("value"))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0),
            filepath: filepath.to_path_buf(),
            ..Default::default()
        };
        for kind in ProjectFileKind::ALL {
            let list = p.names_mut(kind);
            if let Some(el) = child(kind.xml_name()) {
                for item in el.children().filter(|n| n.has_tag_name("Item")) {
                    let t = item.text().unwrap_or_default().to_string();
                    if !list.contains(&t) {
                        list.push(t);
                    }
                }
            }
        }
        Ok(p)
    }

    /// Load a `.cwproj` file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_xml(&text, path)
    }

    /// Write the `.cwproj` file to [`Self::filepath`].
    pub fn save(&self) -> Result<(), String> {
        if self.filepath.as_os_str().is_empty() {
            return Err("the project has no file path".into());
        }
        std::fs::write(&self.filepath, self.to_xml())
            .map_err(|e| format!("{}: {e}", self.filepath.display()))
    }

    /// `GetRelativePath`: path of `file` relative to the project file's folder, lower case
    /// (CodeWalker lower-cases project paths). Returns the input when the project has no path
    /// or the path is already relative; a different drive gives the lower-cased absolute path.
    pub fn relative_path(&self, file: &Path) -> String {
        if self.filepath.as_os_str().is_empty() {
            return file.to_string_lossy().into_owned();
        }
        if !file.is_absolute() {
            return file.to_string_lossy().into_owned();
        }
        let base = self.filepath.parent().unwrap_or(Path::new(""));
        match relative_to(base, file) {
            Some(rel) => rel.to_lowercase(),
            None => file.to_string_lossy().to_lowercase(),
        }
    }

    /// `GetFullFilePath`: resolve a project-relative path against the project folder.
    pub fn full_path(&self, rel: &str) -> PathBuf {
        if self.filepath.as_os_str().is_empty() {
            return PathBuf::from(rel);
        }
        let base = self.filepath.parent().unwrap_or(Path::new(""));
        normalize(&base.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)))
    }

    /// `UpdateFilenames`: rewrite all file names after the project moved from `old_path`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn update_filenames(&mut self, old_path: &Path) {
        let old = ProjectFile {
            filepath: old_path.to_path_buf(),
            ..Default::default()
        };
        let mut lists = std::mem::take(&mut self.filenames);
        for (_, names) in lists.iter_mut() {
            for n in names.iter_mut() {
                let full = old.full_path(n);
                *n = self.relative_path(&full);
            }
        }
        self.filenames = lists;
    }
}

/// Remove `.` and resolve `..` components without touching the file system.
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Relative path from folder `base` to `file` (both absolute), with the platform separator.
/// `None` when they are on different roots.
fn relative_to(base: &Path, file: &Path) -> Option<String> {
    let base = normalize(base);
    let file = normalize(file);
    let bc: Vec<Component> = base.components().collect();
    let fc: Vec<Component> = file.components().collect();
    let eq = |a: &Component, b: &Component| {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    };
    if bc.is_empty() || fc.is_empty() || !eq(&bc[0], &fc[0]) {
        return None;
    }
    let mut i = 0;
    while i < bc.len() && i < fc.len() && eq(&bc[i], &fc[i]) {
        i += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in i..bc.len() {
        parts.push("..".into());
    }
    for c in &fc[i..] {
        parts.push(c.as_os_str().to_string_lossy().into_owned());
    }
    Some(parts.join(std::path::MAIN_SEPARATOR_STR))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\proj")
        } else {
            PathBuf::from("/proj")
        }
    }

    #[test]
    fn cwproj_round_trip() {
        let mut p = ProjectFile {
            name: "My <test> & project".into(),
            filepath: root().join("test.cwproj"),
            ..Default::default()
        };
        p.names_mut(ProjectFileKind::Ymap)
            .extend(["map1.ymap".to_string(), "sub\\map2.ymap".to_string()]);
        p.names_mut(ProjectFileKind::Trains)
            .push("trains10.dat".into());
        p.names_mut(ProjectFileKind::Ytd).push("tex.ytd".into());
        let xml = p.to_xml();
        assert!(xml.contains("<YmapFilenames>"));
        assert!(xml.contains("<Version value=\"1\" />"));
        let q = ProjectFile::from_xml(&xml, &p.filepath).unwrap();
        assert_eq!(p, q);
    }

    #[test]
    fn parses_codewalker_output() {
        // as written by CodeWalker's XmlDocument.Save (BOM, no declaration, CRLF)
        let xml = "\u{feff}<CodeWalkerProject>\r\n  <Name>New CodeWalker Project</Name>\r\n  <Version value=\"1\" />\r\n  <YmapFilenames>\r\n    <Item>map1.ymap</Item>\r\n  </YmapFilenames>\r\n  <YtypFilenames />\r\n  <YndFilenames>\r\n    <Item>..\\paths\\nodes12.ynd</Item>\r\n  </YndFilenames>\r\n</CodeWalkerProject>";
        let p = ProjectFile::from_xml(xml, &root().join("a.cwproj")).unwrap();
        assert_eq!(p.name, "New CodeWalker Project");
        assert_eq!(p.version, 1);
        assert_eq!(p.names(ProjectFileKind::Ymap), ["map1.ymap"]);
        assert!(p.names(ProjectFileKind::Ytyp).is_empty());
        assert_eq!(p.names(ProjectFileKind::Ynd), ["..\\paths\\nodes12.ynd"]);
    }

    #[test]
    fn relative_and_full_paths() {
        let p = ProjectFile {
            filepath: root().join("sub").join("x.cwproj"),
            ..Default::default()
        };
        let f = root().join("sub").join("Maps").join("Map1.ymap");
        let rel = p.relative_path(&f);
        assert_eq!(rel, format!("maps{}map1.ymap", std::path::MAIN_SEPARATOR));
        let up = root().join("other").join("a.ynd");
        let rel2 = p.relative_path(&up);
        assert_eq!(
            rel2,
            format!("..{0}other{0}a.ynd", std::path::MAIN_SEPARATOR)
        );
        assert_eq!(p.full_path(&rel2), up);
        // already relative
        assert_eq!(p.relative_path(Path::new("map1.ymap")), "map1.ymap");
    }

    #[test]
    fn update_filenames_after_move() {
        let mut p = ProjectFile {
            filepath: root().join("new").join("p.cwproj"),
            ..Default::default()
        };
        p.names_mut(ProjectFileKind::Ymap).push("map1.ymap".into());
        p.update_filenames(&root().join("old").join("p.cwproj"));
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            p.names(ProjectFileKind::Ymap),
            [format!("..{sep}old{sep}map1.ymap")]
        );
    }

    #[test]
    fn kinds_from_names() {
        assert_eq!(
            ProjectFileKind::from_file_name("a.YMAP"),
            Some(ProjectFileKind::Ymap)
        );
        assert_eq!(
            ProjectFileKind::from_file_name("trains10.dat"),
            Some(ProjectFileKind::Trains)
        );
        assert_eq!(
            ProjectFileKind::from_file_name("x.dat151.rel"),
            Some(ProjectFileKind::AudioRel)
        );
        assert_eq!(ProjectFileKind::from_file_name("x.txt"), None);
    }
}
