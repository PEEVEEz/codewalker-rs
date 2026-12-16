//! File type detection (names, descriptions and default viewers as in CodeWalker's
//! `ExploreForm.InitFileTypes`), and loading a file from the archives or from disk.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use cw_core::RawResource;
use cw_rpf::{EntryRef, has_rsc7_header, parse_rsc7};

/// How a file is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewMode {
    /// The file type's default viewer.
    Auto,
    /// Hex dump.
    Hex,
    /// Plain text.
    Text,
    /// XML conversion of Meta / PSO / RBF (and YMAP / YTYP / YMT).
    Xml,
    /// Texture dictionary / DDS.
    Texture,
    /// 3D model (YDR / YDD / YFT / YBN).
    Model,
    /// GXT2 text table.
    Gxt2,
    /// Path nodes.
    Ynd,
    /// Navigation mesh.
    Ynv,
    /// Map data (entity table).
    Ymap,
    /// gta5_cache_y.dat.
    CacheDat,
    /// heightmap.dat.
    Heightmap,
    /// waterheight.dat.
    Watermap,
    /// PNG image.
    Image,
    /// AWC audio player.
    Awc,
    /// REL audio data.
    Rel,
    /// Compiled shaders.
    Fxc,
    /// YVR vehicle records.
    Yvr,
    /// YWR waypoint records.
    Ywr,
    /// YPT particle effects.
    Ypt,
    /// YLD cloth dictionary.
    Yld,
    /// MRF move network.
    Mrf,
    /// gtxd parent texture dictionaries.
    Gtxd,
    /// distantlights*.dat.
    DistantLights,
}

/// A recognised file type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileType {
    /// Description shown in the type column.
    pub description: Cow<'static, str>,
    /// Icon glyph.
    pub icon: &'static str,
    /// Default viewer.
    pub view: ViewMode,
    /// Can be exported as XML.
    pub xml: bool,
}

const fn ft(description: &'static str, icon: &'static str, view: ViewMode, xml: bool) -> FileType {
    FileType {
        description: Cow::Borrowed(description),
        icon,
        view,
        xml,
    }
}

/// Lowercase extension without the dot ("" if none).
pub fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// File name without the extension.
pub fn stem(name: &str) -> &str {
    name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name)
}

/// Type of a file by its name.
pub fn file_type(name: &str) -> FileType {
    use ViewMode::*;
    let lower = name.to_ascii_lowercase();
    // sub types of .dat (InitSubFileType)
    if lower.ends_with("cache_y.dat") {
        return ft("Cache File", "🗄", CacheDat, false);
    }
    if lower.starts_with("heightmap") && lower.ends_with(".dat") {
        return ft("Heightmap", "🗺", Heightmap, false);
    }
    if lower.starts_with("waterheight") && lower.ends_with(".dat") {
        return ft("Water Map", "🌊", Watermap, false);
    }
    if (lower == "gtxd.ymt" || lower == "gtxd.meta") && !lower.is_empty() {
        return ft("Parent Texture Dictionaries", "🖼", Gtxd, false);
    }
    if lower.starts_with("distantlights") && lower.ends_with(".dat") {
        return ft("Distant Lights", "💡", DistantLights, false);
    }
    match extension(&lower).as_str() {
        "rpf" => ft("Rage Package File", "📦", Hex, false),
        "" => ft("File", "📄", Hex, false),
        "dat" => ft("Data File", "📄", Hex, false),
        "cab" => ft("CAB File", "📄", Hex, false),
        "txt" => ft("Text File", "📝", Text, false),
        "gxt2" => ft("Global Text Table", "🔤", Gxt2, false),
        "log" => ft("LOG File", "📝", Text, false),
        "ini" => ft("Config Text", "📝", Text, false),
        "vdf" => ft("Steam Script File", "📝", Text, false),
        "sps" => ft("Shader Preset", "📝", Text, false),
        "ugc" => ft("User-Generated Content", "📝", Text, false),
        "lua" | "cfg" | "csv" | "json" | "md" => ft("Text File", "📝", Text, false),
        "xml" => ft("XML File", "📰", Text, false),
        "meta" => ft("Metadata (XML)", "📰", Text, false),
        "ymt" => ft("Metadata (Binary)", "📰", Xml, true),
        "pso" => ft("Metadata (PSO)", "📰", Xml, true),
        "gfx" => ft("Scaleform Flash", "🎞", Hex, false),
        "ynd" => ft("Path Nodes", "🛣", Ynd, true),
        "ynv" => ft("Nav Mesh", "🕸", Ynv, true),
        "yvr" => ft("Vehicle Record", "📄", Yvr, true),
        "ywr" => ft("Waypoint Record", "📄", Ywr, true),
        "fxc" => ft("Compiled Shaders", "📄", Fxc, true),
        "yed" => ft("Expression Dictionary", "📄", Xml, true),
        "yld" => ft("Cloth Dictionary", "📄", Yld, true),
        "yfd" => ft("Frame Filter Dictionary", "📄", Xml, true),
        "asi" => ft("ASI Plugin", "⚙", Hex, false),
        "dll" => ft("Dynamic Link Library", "⚙", Hex, false),
        "exe" => ft("Executable", "⚙", Hex, false),
        "yft" => ft("Fragment", "🚗", Model, true),
        "ydr" => ft("Drawable", "⬢", Model, true),
        "ydd" => ft("Drawable Dictionary", "⬢", Model, true),
        "cut" => ft("Cutscene", "🎬", Xml, true),
        "ysc" => ft("Script", "📜", Hex, false),
        "ymf" => ft("Manifest", "📰", Xml, true),
        "bik" => ft("Bink Video", "🎞", Hex, false),
        "jpg" | "jpeg" => ft("JPEG Image", "🖼", Hex, false),
        "gif" => ft("GIF Image", "🖼", Hex, false),
        "png" => ft("Portable Network Graphics", "🖼", Image, false),
        "dds" => ft("DirectDraw Surface", "🖼", Texture, false),
        "ytd" => ft("Texture Dictionary", "🖼", Texture, true),
        "mrf" => ft("Move Network File", "📄", Mrf, true),
        "ycd" => ft("Clip Dictionary", "🏃", Hex, true),
        "ypt" => ft("Particle Effect", "✨", Ypt, true),
        "ybn" => ft("Static Collisions", "▦", Model, true),
        "ide" => ft("Item Definitions", "📝", Text, false),
        "ytyp" => ft("Archetype Definitions", "📰", Xml, true),
        "ymap" => ft("Map Data", "🗺", Ymap, true),
        "ipl" => ft("Item Placements", "📝", Text, false),
        "awc" => ft("Audio Wave Container", "🔊", Awc, true),
        "rel" => ft("Audio Data (REL)", "🔊", Rel, true),
        "nametable" => ft("Name Table", "📝", Text, false),
        "ypdb" => ft("Pose Matcher Database", "📄", Xml, true),
        ext => FileType {
            description: Cow::Owned(format!("{} File", ext.to_ascii_uppercase())),
            icon: "📄",
            view: Hex,
            xml: false,
        },
    }
}

/// Binary metadata flavours that can be converted to XML.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetaFormat {
    /// RSC7 resource version 2 (`Meta`).
    Meta,
    /// Big-endian `PSIN` file.
    Pso,
    /// `RBF0` binary XML.
    Rbf,
}

/// Detect the metadata flavour: RSC7 v2 → Meta, `PSIN` → PSO, `RBF0` → RBF.
pub fn detect_meta_format(resource: Option<&RawResource>, bytes: &[u8]) -> Option<MetaFormat> {
    if let Some(r) = resource {
        return (r.version == 2).then_some(MetaFormat::Meta);
    }
    if bytes.len() >= 4 {
        match &bytes[..4] {
            b"PSIN" => return Some(MetaFormat::Pso),
            b"RBF0" => return Some(MetaFormat::Rbf),
            _ => {}
        }
    }
    None
}

/// Where a file comes from.
#[derive(Clone)]
pub enum FileSource {
    /// An entry in the game archives.
    Entry(EntryRef),
    /// A loose file on disk.
    Disk(PathBuf),
}

impl FileSource {
    /// File name.
    pub fn name(&self) -> String {
        match self {
            FileSource::Entry(e) => e.name().to_string(),
            FileSource::Disk(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    /// Display path.
    pub fn display_path(&self) -> String {
        match self {
            FileSource::Entry(e) => e.path().to_string(),
            FileSource::Disk(p) => p.display().to_string(),
        }
    }

    /// A short stable hash of the source (texture cache salt for loose files).
    pub fn salt(&self) -> u32 {
        match self {
            FileSource::Entry(e) => cw_core::joaat_lower(e.path()),
            FileSource::Disk(p) => cw_core::joaat_lower(&p.display().to_string()),
        }
    }

    /// Load and decode the file (blocking: call from a job).
    pub fn load(&self) -> Result<LoadedFile, String> {
        let name = self.name();
        match self {
            FileSource::Entry(e) => {
                let ent = e.entry();
                if ent.is_directory() {
                    return Err(format!("{} is a folder", e.path()));
                }
                if ent.is_resource() {
                    let res = e
                        .extract_resource()
                        .map_err(|x| format!("{}: {x}", e.path()))?;
                    let mut bytes = res.system.clone();
                    bytes.extend_from_slice(&res.graphics);
                    Ok(LoadedFile::new(name, self.clone(), bytes, Some(res)))
                } else {
                    let bytes = e.extract_file().map_err(|x| format!("{}: {x}", e.path()))?;
                    Ok(LoadedFile::new(name, self.clone(), bytes, None))
                }
            }
            FileSource::Disk(p) => {
                let raw = std::fs::read(p).map_err(|x| format!("{}: {x}", p.display()))?;
                if has_rsc7_header(&raw) {
                    let res = parse_rsc7(&raw).map_err(|x| format!("{}: {x}", p.display()))?;
                    let mut bytes = res.system.clone();
                    bytes.extend_from_slice(&res.graphics);
                    Ok(LoadedFile::new(name, self.clone(), bytes, Some(res)))
                } else {
                    Ok(LoadedFile::new(name, self.clone(), raw, None))
                }
            }
        }
    }
}

/// A file read into memory.
pub struct LoadedFile {
    /// File name.
    pub name: String,
    /// Lowercase extension.
    pub ext: String,
    /// Origin.
    pub source: FileSource,
    /// Contents (resources: system + graphics data).
    pub bytes: Arc<Vec<u8>>,
    /// The decoded resource, for RSC7 files.
    pub resource: Option<RawResource>,
}

impl LoadedFile {
    /// New loaded file.
    pub fn new(
        name: String,
        source: FileSource,
        bytes: Vec<u8>,
        resource: Option<RawResource>,
    ) -> Self {
        Self {
            ext: extension(&name),
            name,
            source,
            bytes: Arc::new(bytes),
            resource,
        }
    }

    /// The resource or an error.
    pub fn resource(&self) -> Result<&RawResource, String> {
        self.resource
            .as_ref()
            .ok_or_else(|| format!("{} is not an RSC7 resource", self.name))
    }

    /// File name without extension.
    pub fn stem(&self) -> &str {
        stem(&self.name)
    }
}

/// Format a byte size like Explorer ("12.3 KB").
/// `TextUtil.GetBytesReadable`: "0 bytes", "4.2 KB", "12.34MB" (the space only below 10 units).
pub fn bytes_readable(i: i64) -> String {
    let a = i.unsigned_abs();
    let (suffix, shifted) = if a >= 0x1000000000000000 {
        ("EB", i >> 50)
    } else if a >= 0x4000000000000 {
        ("PB", i >> 40)
    } else if a >= 0x10000000000 {
        ("TB", i >> 30)
    } else if a >= 0x40000000 {
        ("GB", i >> 20)
    } else if a >= 0x100000 {
        ("MB", i >> 10)
    } else if a >= 0x400 {
        ("KB", i)
    } else {
        return format!("{i} bytes");
    };
    let readable = shifted as f64 / 1024.0;
    let (decimals, space) = if readable > 1000.0 {
        (0, "")
    } else if readable > 100.0 {
        (1, "")
    } else if readable > 10.0 {
        (2, "")
    } else {
        (3, " ")
    };
    let mut s = format!("{readable:.decimals$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    format!("{s}{space}{suffix}")
}

pub fn format_size(n: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    format!("{v:.1} {}", UNITS[u])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_types_by_name() {
        assert_eq!(file_type("prop_tree.YDR").view, ViewMode::Model);
        assert_eq!(file_type("prop_tree.ydr").description, "Drawable");
        assert_eq!(file_type("vehshare.ytd").view, ViewMode::Texture);
        assert_eq!(file_type("gta5_cache_y.dat").view, ViewMode::CacheDat);
        assert_eq!(file_type("heightmap.dat").view, ViewMode::Heightmap);
        assert_eq!(
            file_type("heightmapheistisland.dat").view,
            ViewMode::Heightmap
        );
        assert_eq!(file_type("waterheight.dat").view, ViewMode::Watermap);
        assert_eq!(file_type("other.dat").view, ViewMode::Hex);
        assert_eq!(file_type("x64a.rpf").description, "Rage Package File");
        assert_eq!(file_type("noext").description, "File");
        assert_eq!(file_type("a.foo").description, "FOO File");
        assert_eq!(bytes_readable(500), "500 bytes");
        assert_eq!(bytes_readable(1536), "1.5 KB");
        assert_eq!(bytes_readable(1048576 * 50), "50MB");
        assert!(file_type("a.ymap").xml);
        assert!(!file_type("a.txt").xml);
        assert_eq!(file_type("american.gxt2").view, ViewMode::Gxt2);
        assert_eq!(file_type("readme.txt").view, ViewMode::Text);
    }

    #[test]
    fn meta_format_detection() {
        let r = RawResource {
            version: 2,
            ..Default::default()
        };
        assert_eq!(detect_meta_format(Some(&r), &[]), Some(MetaFormat::Meta));
        let r = RawResource {
            version: 13,
            ..Default::default()
        };
        assert_eq!(detect_meta_format(Some(&r), &[]), None);
        assert_eq!(detect_meta_format(None, b"PSIN...."), Some(MetaFormat::Pso));
        assert_eq!(detect_meta_format(None, b"RBF0...."), Some(MetaFormat::Rbf));
        assert_eq!(detect_meta_format(None, b"<?xm"), None);
        assert_eq!(detect_meta_format(None, b"RB"), None);
    }

    #[test]
    fn names_and_sizes() {
        assert_eq!(extension("a.b.YTD"), "ytd");
        assert_eq!(extension("abc"), "");
        assert_eq!(stem("a.b.ytd"), "a.b");
        assert_eq!(format_size(10), "10 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.0 MB");
    }
}
