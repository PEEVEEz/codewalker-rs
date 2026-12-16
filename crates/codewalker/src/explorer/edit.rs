//! Explorer edit mode: the archive modifying operations of `ExploreForm` (new folder / archive /
//! file, import raw / XML, paste, rename, delete, replace, defragment) on top of
//! [`cw_rpf::RpfWriter`]. Every operation runs blocking inside a background job; the explorer
//! reloads the changed archive afterwards.
//!
//! Only archives that the user explicitly navigated to are ever written, and writing happens
//! through temporary files (see `cw_rpf::write`), so a failure never corrupts an archive.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cw_crypto::GtaKeys;
use cw_rpf::{EntryRef, RpfEncryption, RpfFile, RpfWriter};

/// Maximum size of an imported file (`ImportRaw`: "Max 1GB supported").
const MAX_IMPORT: u64 = 0x3FFF_FFFF;

/// Which archive an edit applies to.
#[derive(Clone, Debug)]
pub struct EditTarget {
    /// Lowercase path of the top level archive (as in `RpfFile::path`).
    pub top_rel: String,
    /// The archive file on disk.
    pub physical: PathBuf,
    /// Directory inside the top level archive (`\` separated, empty = its root).
    pub inner: String,
}

/// Split an entry path into the top level archive path (up to and including the first `.rpf`
/// component) and the path inside it.
pub fn split_top(path: &str) -> Option<(String, String)> {
    let p = path.replace('/', "\\");
    let comps: Vec<&str> = p.split('\\').collect();
    for (i, c) in comps.iter().enumerate() {
        if c.to_lowercase().ends_with(".rpf") {
            return Some((comps[..=i].join("\\"), comps[i + 1..].join("\\")));
        }
    }
    None
}

/// Join a directory path and a name with `\`.
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}\\{name}")
    }
}

/// Parent of an inner path.
pub fn parent_of(path: &str) -> String {
    path.rsplit_once('\\')
        .map(|(p, _)| p.to_string())
        .unwrap_or_default()
}

/// `IsFilenameOk`: no characters that are invalid in file names.
pub fn is_filename_ok(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c < ' ')
}

/// What to do.
pub enum Op {
    /// New folder(s); several names separated by `\` or `/` create a hierarchy.
    NewFolder(String),
    /// New empty RPF archive.
    NewRpf(String),
    /// New empty YTD file.
    NewYtd(String),
    /// Import files and folders from disk. `raw`: no XML conversion.
    Import { paths: Vec<PathBuf>, raw: bool },
    /// Paste entries copied from archives.
    Paste(Vec<EntryRef>),
    /// Rename the entry at `inner`.
    Rename {
        /// Path of the entry inside the top level archive.
        inner: String,
        /// New name.
        new_name: String,
    },
    /// Delete entries (paths inside the top level archive).
    Delete(Vec<String>),
    /// Replace an existing file with the contents of a file on disk.
    Replace {
        /// Path of the entry inside the top level archive.
        inner: String,
        /// File on disk.
        file: PathBuf,
    },
    /// Replace an existing file with these bytes (a save from a viewer).
    ReplaceData {
        /// Path of the entry inside the top level archive.
        inner: String,
        /// New contents (resources with their RSC7 header).
        data: Vec<u8>,
    },
    /// Rewrite the archive without free space.
    Defragment,
}

/// Convert an `.xml` file named `<name>.<type>.xml` to the binary file it describes
/// (`XmlMeta.GetData`). Returns the new file name and its bytes. A plain `name.xml` is returned
/// unchanged.
pub fn xml_to_file(path: &Path) -> Result<(String, Vec<u8>), String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("no file name")?;
    let nl = name.to_lowercase();
    if !nl.ends_with(".xml") {
        return Err(format!("{name}: Not an XML file!"));
    }
    if nl.matches('.').count() == 1 {
        // an ordinary XML file: import it directly
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        return Ok((name, data));
    }
    let inner = &name[..name.len() - 4];
    let ext = inner
        .rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default();
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // textures referenced by the XML live in a folder named like the file without extensions
    let stem_dir = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(inner.rsplit_once('.').map(|(s, _)| s).unwrap_or(inner));
    let textures = stem_dir.is_dir().then_some(stem_dir);
    let data = match ext.as_str() {
        "ytd" | "ydr" | "ydd" | "yft" | "ybn" => {
            cw_resource::xml::import(&ext, &text, textures.as_deref())
                .map_err(|e| format!("{name}: {e}"))?
        }
        "ynd" | "ynv" => {
            return Err(format!(
                "{name}: Schema not supported (.{ext} XML import is not available yet)."
            ));
        }
        "pso" | "rbf" => {
            return Err(format!(
                "{name}: Schema not supported (.{ext} XML import is not available yet)."
            ));
        }
        _ => cw_meta::xml_to_meta_bytes(&text).map_err(|e| format!("{name}: {e}"))?,
    };
    Ok((inner.to_string(), data))
}

/// The bytes of an entry as `GetFileDataCompressResources` returns them: resources with their
/// RSC7 header and stored (compressed) data, other files decompressed.
pub fn entry_bytes(e: &EntryRef) -> Result<Vec<u8>, String> {
    let r = if e.entry().is_resource() {
        e.extract_raw()
    } else {
        e.extract_file()
    };
    r.map_err(|x| format!("{}: {x}", e.path()))
}

/// Recursively collect `(file, directory path in the archive)` for an import of `paths`,
/// creating the directory structure in the writer (`ImportFolderStructure`).
fn collect_import(
    w: &mut RpfWriter,
    base: &str,
    paths: &[PathBuf],
    out: &mut Vec<(PathBuf, String)>,
    errors: &mut Vec<String>,
) {
    for p in paths {
        if p.is_file() {
            out.push((p.clone(), base.to_string()));
        } else if p.is_dir() {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Err(e) = w.create_directory(base, &name)
                && w.entry(&join(base, &name)).is_none()
            {
                errors.push(format!("{}: {e}", p.display()));
                continue;
            }
            let sub = join(base, &name);
            let mut children: Vec<PathBuf> = match std::fs::read_dir(p) {
                Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
                Err(e) => {
                    errors.push(format!("{}: {e}", p.display()));
                    continue;
                }
            };
            children.sort();
            collect_import(w, &sub, &children, out, errors);
        }
    }
}

/// Run an operation on the archive of `target` and save it. Returns a status message.
///
/// `convert_open` first converts the archive (and its parents) to OPEN encryption, like
/// `EnsureRpfValidEncryption` after the user confirmed.
pub fn apply(
    target: &EditTarget,
    op: Op,
    convert_open: bool,
    keys: Option<Arc<GtaKeys>>,
) -> Result<String, String> {
    let mut w = RpfWriter::open_with_keys(&target.physical, keys)
        .map_err(|e| format!("{}: {e}", target.physical.display()))?;
    if convert_open {
        w.ensure_open_encryption(&target.inner)
            .map_err(|e| e.to_string())?;
    }
    let dir = target.inner.clone();
    let mut errors: Vec<String> = Vec::new();
    let msg = match op {
        Op::NewFolder(names) => {
            let mut cur = dir.clone();
            let mut n = 0;
            for name in names.split(['\\', '/']).filter(|s| !s.is_empty()) {
                if !is_filename_ok(name) {
                    break;
                }
                w.create_directory(&cur, name)
                    .map_err(|e| format!("Error creating new folder: {e}"))?;
                cur = join(&cur, name);
                n += 1;
            }
            format!("created {n} folder(s)")
        }
        Op::NewRpf(name) => {
            let mut name = name;
            if !name.to_lowercase().ends_with(".rpf") {
                name.push_str(".rpf");
            }
            w.create_nested_rpf(&dir, &name, RpfEncryption::Open)
                .map_err(|e| format!("Error creating archive: {e}"))?;
            format!("created {name}")
        }
        Op::NewYtd(name) => {
            let mut name = name;
            if !name.to_lowercase().ends_with(".ytd") {
                name.push_str(".ytd");
            }
            let data =
                cw_resource::xml::import("ytd", "<TextureDictionary></TextureDictionary>", None)
                    .map_err(|e| format!("could not create an empty YTD: {e}"))?;
            w.add_file(&dir, &name, data, true)
                .map_err(|e| e.to_string())?;
            format!("created {name}")
        }
        Op::Import { paths, raw } => {
            let mut files = Vec::new();
            collect_import(&mut w, &dir, &paths, &mut files, &mut errors);
            let mut done = 0;
            for (file, to_dir) in files {
                let r = (|| -> Result<(), String> {
                    let len = std::fs::metadata(&file).map_err(|e| e.to_string())?.len();
                    let fname = file
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if len > MAX_IMPORT {
                        return Err(format!("File {fname} is too big! Max 1GB supported."));
                    }
                    let (name, data) = if !raw
                        && fname.to_lowercase().ends_with(".xml")
                        && fname.matches('.').count() > 1
                    {
                        xml_to_file(&file)?
                    } else {
                        (fname, std::fs::read(&file).map_err(|e| e.to_string())?)
                    };
                    w.add_file(&to_dir, &name, data, true)
                        .map_err(|e| format!("{name}: {e}"))?;
                    Ok(())
                })();
                match r {
                    Ok(()) => done += 1,
                    Err(e) => errors.push(e),
                }
            }
            format!("imported {done} file(s)")
        }
        Op::Paste(entries) => {
            let mut done = 0;
            for e in entries {
                if e.entry().is_directory() {
                    continue; // todo in CodeWalker as well: folders cannot be copied
                }
                let full_dir = if dir.is_empty() {
                    target.top_rel.clone()
                } else {
                    format!("{}\\{}", target.top_rel, dir)
                };
                let same_dir = parent_of(&e.path().replace('/', "\\").to_lowercase())
                    == full_dir.to_lowercase();
                if same_dir {
                    continue; // don't paste into the same folder
                }
                let name = e.name().to_string();
                match entry_bytes(&e)
                    .and_then(|d| w.add_file(&dir, &name, d, true).map_err(|x| x.to_string()))
                {
                    Ok(_) => done += 1,
                    Err(x) => errors.push(format!("{name}: {x}")),
                }
            }
            format!("pasted {done} file(s)")
        }
        Op::Rename { inner, new_name } => {
            w.rename_entry(&inner, &new_name)
                .map_err(|e| format!("Error renaming {inner}: {e}"))?;
            format!("renamed to {new_name}")
        }
        Op::Delete(paths) => {
            let mut done = 0;
            for p in &paths {
                match w.delete_entry(p) {
                    Ok(()) => done += 1,
                    Err(e) => errors.push(format!("Error deleting {p}: {e}")),
                }
            }
            format!("deleted {done} item(s)")
        }
        Op::Replace { inner, file } => {
            let fname = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let data = if fname.to_lowercase().ends_with(".xml") && fname.matches('.').count() > 1 {
                xml_to_file(&file)?.1
            } else {
                std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?
            };
            w.replace_file(&inner, data).map_err(|e| e.to_string())?;
            format!("replaced {inner}")
        }
        Op::ReplaceData { inner, data } => {
            w.replace_file(&inner, data).map_err(|e| e.to_string())?;
            format!("saved {inner}")
        }
        Op::Defragment => {
            let before = std::fs::metadata(&target.physical)
                .map(|m| m.len())
                .unwrap_or(0);
            let after = w.defragmented_size().map_err(|e| e.to_string())?;
            w.defragment().map_err(|e| e.to_string())?;
            return Ok(format!(
                "defragmented {}: {} -> {}",
                target.top_rel,
                crate::filetype::format_size(before),
                crate::filetype::format_size(after)
            ));
        }
    };
    if w.is_modified() {
        w.save()
            .map_err(|e| format!("saving {}: {e}", target.top_rel))?;
    }
    if errors.is_empty() {
        Ok(msg)
    } else {
        let first = errors[0].clone();
        Err(format!("{msg}; {} error(s), first: {first}", errors.len()))
    }
}

/// Encryption of the archives crossed from the top archive to `inner` (top first).
pub fn encryption_chain(top: &Arc<RpfFile>, inner: &str) -> Vec<(String, RpfEncryption)> {
    let mut out = vec![(top.name.clone(), top.encryption)];
    let mut cur: Arc<RpfFile> = top.clone();
    let mut dir: u32 = 0;
    for comp in inner.split('\\').filter(|s| !s.is_empty()) {
        let l = comp.to_lowercase();
        let Some(&idx) = cur
            .children(dir)
            .iter()
            .find(|&&i| cur.entries[i as usize].name_lower == l)
        else {
            break;
        };
        if let Some(n) = cur.nested_rpf(idx).cloned() {
            out.push((n.name.clone(), n.encryption));
            cur = n;
            dir = 0;
        } else {
            dir = idx;
        }
    }
    out
}

/// True if every archive on the way to `inner` has OPEN (or no) encryption (`IsValidEncryption`).
pub fn is_valid_encryption(top: &Arc<RpfFile>, inner: &str) -> bool {
    encryption_chain(top, inner)
        .iter()
        .all(|(_, e)| matches!(e, RpfEncryption::Open | RpfEncryption::None))
}

/// Find the directory entry of `inner` inside a (freshly opened) top level archive.
pub fn find_dir_in(top: &Arc<RpfFile>, inner: &str) -> Option<EntryRef> {
    let mut cur: Arc<RpfFile> = top.clone();
    let mut dir: u32 = 0;
    for comp in inner.split('\\').filter(|s| !s.is_empty()) {
        let l = comp.to_lowercase();
        let idx = *cur
            .children(dir)
            .iter()
            .find(|&&i| cur.entries[i as usize].name_lower == l)?;
        if let Some(n) = cur.nested_rpf(idx).cloned() {
            cur = n;
            dir = 0;
        } else if cur.entries[idx as usize].is_directory() {
            dir = idx;
        } else {
            return None;
        }
    }
    Some(EntryRef {
        file: cur,
        index: dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_top_paths() {
        assert_eq!(
            split_top("update\\update.rpf\\x64\\a.rpf\\b"),
            Some(("update\\update.rpf".into(), "x64\\a.rpf\\b".into()))
        );
        assert_eq!(
            split_top("x64a.rpf"),
            Some(("x64a.rpf".into(), String::new()))
        );
        assert_eq!(split_top("update\\x64"), None);
        assert_eq!(parent_of("a\\b\\c"), "a\\b");
        assert_eq!(join("", "a"), "a");
        assert!(!is_filename_ok("a/b"));
        assert!(is_filename_ok("a.ytd"));
    }

    #[test]
    fn edit_pipeline_on_temp_archive() {
        let dir = std::env::temp_dir().join(format!("cw_explorer_edit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.rpf");
        RpfWriter::create_new(&p, RpfEncryption::Open, None).unwrap();
        let t = EditTarget {
            top_rel: "t.rpf".into(),
            physical: p.clone(),
            inner: String::new(),
        };
        apply(&t, Op::NewFolder("a\\b".into()), false, None).unwrap();
        let src = dir.join("hello.txt");
        std::fs::write(&src, b"hello world").unwrap();
        let t2 = EditTarget {
            inner: "a\\b".into(),
            ..t.clone()
        };
        apply(
            &t2,
            Op::Import {
                paths: vec![src.clone()],
                raw: true,
            },
            false,
            None,
        )
        .unwrap();
        apply(
            &t,
            Op::Rename {
                inner: "a\\b\\hello.txt".into(),
                new_name: "bye.txt".into(),
            },
            false,
            None,
        )
        .unwrap();
        // a save from a viewer replaces the bytes of an existing entry
        apply(
            &t,
            Op::ReplaceData {
                inner: "a\\b\\bye.txt".into(),
                data: b"saved from a viewer".to_vec(),
            },
            false,
            None,
        )
        .unwrap();
        let r = Arc::new(RpfFile::open(&p, "t.rpf").unwrap());
        let i = r
            .entries
            .iter()
            .position(|e| e.name_lower == "bye.txt")
            .unwrap();
        let e = EntryRef {
            file: r.clone(),
            index: i as u32,
        };
        assert_eq!(e.extract_file().unwrap(), b"saved from a viewer");
        drop(e);
        drop(r);
        apply(&t, Op::NewRpf("inner".into()), false, None).unwrap();
        apply(&t, Op::Delete(vec!["a\\b".into()]), false, None).unwrap();
        let r = RpfFile::open(&p, "t.rpf").unwrap();
        assert!(r.entries.iter().any(|e| e.name_lower == "inner.rpf"));
        assert!(!r.entries.iter().any(|e| e.name_lower == "bye.txt"));
        let top = Arc::new(r);
        assert!(find_dir_in(&top, "a").is_some());
        assert!(find_dir_in(&top, "inner.rpf").is_some());
        assert!(is_valid_encryption(&top, "inner.rpf"));
        // a plain .xml file is imported as is, a typed one needs the converters
        let x = dir.join("plain.xml");
        std::fs::write(&x, b"<a/>").unwrap();
        assert_eq!(xml_to_file(&x).unwrap().0, "plain.xml");
        let y = dir.join("thing.ynd.xml");
        std::fs::write(&y, b"<a/>").unwrap();
        assert!(xml_to_file(&y).unwrap_err().contains("not available"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
