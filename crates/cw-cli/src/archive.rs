//! `ls`, `find` and `extract`: browsing and extracting archive entries.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use cw_rpf::{EntryRef, RpfEncryption, RpfEntryKind, RpfFile, RpfManager};
use rayon::prelude::*;

use crate::ctx::Session;
use crate::pattern::Pattern;

/// One line of an archive listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListRow {
    /// Full (lowercase) archive path.
    pub path: String,
    /// Entry name.
    pub name: String,
    /// `dir`, `bin`, `res` or `rpf`.
    pub kind: &'static str,
    /// Stored size in bytes (0 for directories).
    pub size: u64,
    /// Uncompressed size for compressed binaries / resources.
    pub uncompressed: Option<u64>,
    /// Resource version.
    pub version: Option<u32>,
    /// `-`, `AES` or `NG`.
    pub encryption: String,
}

fn enc_label(file: &RpfFile, encrypted: bool) -> String {
    if !encrypted {
        return "-".into();
    }
    match file.encryption {
        RpfEncryption::Aes => "AES".into(),
        RpfEncryption::Ng | RpfEncryption::Unknown(_) => "NG".into(),
        _ => "yes".into(),
    }
}

/// Describe one entry as a listing row.
pub fn row_for(e: &EntryRef) -> ListRow {
    let en = e.entry();
    let (kind, version, encrypted) = match &en.kind {
        RpfEntryKind::Directory(_) => ("dir", None, false),
        RpfEntryKind::Binary(b) => (
            if e.nested_rpf().is_some() || en.extension() == "rpf" {
                "rpf"
            } else {
                "bin"
            },
            None,
            b.is_encrypted,
        ),
        RpfEntryKind::Resource(r) => ("res", Some(r.version()), r.is_encrypted),
    };
    ListRow {
        path: en.path.clone(),
        name: en.name.clone(),
        kind,
        size: if en.is_directory() {
            0
        } else {
            en.get_file_size()
        },
        uncompressed: en.uncompressed_size().filter(|&u| u != 0),
        version,
        encryption: enc_label(&e.file, encrypted),
    }
}

/// List the children of a directory entry (an archive root or a sub directory), optionally recursing
/// into sub directories and nested archives.
pub fn list_dir(dir: &EntryRef, recursive: bool) -> Vec<ListRow> {
    let mut out = Vec::new();
    list_into(dir, recursive, &mut out);
    out
}

fn list_into(dir: &EntryRef, recursive: bool, out: &mut Vec<ListRow>) {
    for c in dir.children() {
        out.push(row_for(&c));
        if recursive {
            if c.entry().is_directory() {
                list_into(&c, true, out);
            } else if let Some(n) = c.nested_rpf() {
                list_into(&EntryRef::root(&n), true, out);
            }
        }
    }
}

/// Format listing rows; `long` adds size / type / version / encryption columns.
pub fn format_rows(rows: &[ListRow], long: bool, full_paths: bool) -> String {
    let mut s = String::new();
    for r in rows {
        let name = if full_paths {
            r.path.as_str()
        } else {
            r.name.as_str()
        };
        let suffix = if r.kind == "dir" { "\\" } else { "" };
        if long {
            let ver = r
                .version
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".into());
            let unc = r
                .uncompressed
                .map(|u| u.to_string())
                .unwrap_or_else(|| "-".into());
            let _ = writeln!(
                s,
                "{:<4} {:>10} {:>10} {:>4} {:<4} {name}{suffix}",
                r.kind, r.size, unc, ver, r.encryption
            );
        } else {
            let _ = writeln!(s, "{name}{suffix}");
        }
    }
    s
}

/// Rows for the top-level archives of a manager.
pub fn root_rows(mgr: &RpfManager) -> Vec<ListRow> {
    mgr.root_rpfs()
        .map(|f| row_for(&EntryRef::root(f)))
        .collect()
}

/// Open an archive on disk with whatever keys are available.
pub fn open_disk_rpf(sess: &Session, path: &Path) -> Result<Arc<RpfFile>> {
    let keys = sess.ctx.try_keys();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let f = RpfFile::open_with_keys(path, &name, keys)
        .map_err(|e| anyhow!("{e}"))
        .with_context(|| format!("opening {}", path.display()))?;
    Ok(Arc::new(f))
}

/// Result of `cw ls`: the rows and whether paths should be printed in full.
pub struct Listing {
    /// Rows.
    pub rows: Vec<ListRow>,
    /// Print full paths (recursive listings).
    pub full_paths: bool,
}

/// Implementation of `cw ls`.
pub fn ls(sess: &mut Session, target: &str, recursive: bool) -> Result<Listing> {
    let p = Path::new(target);
    if p.is_file() {
        let rpf = open_disk_rpf(sess, p)?;
        return Ok(Listing {
            rows: list_dir(&EntryRef::root(&rpf), recursive),
            full_paths: recursive,
        });
    }
    let mgr = sess.manager()?;
    let t = target.trim_matches(['\\', '/']);
    if t.is_empty() {
        let mut rows = root_rows(&mgr);
        if recursive {
            rows = mgr
                .root_rpfs()
                .flat_map(|f| {
                    let r = EntryRef::root(f);
                    let mut v = vec![row_for(&r)];
                    v.extend(list_dir(&r, true));
                    v
                })
                .collect();
        }
        return Ok(Listing {
            rows,
            full_paths: recursive,
        });
    }
    let e = mgr
        .find_entry(t)
        .ok_or_else(|| anyhow!("{target}: no such file on disk or path in the game archives"))?;
    let dir = if let Some(n) = e.nested_rpf() {
        EntryRef::root(&n)
    } else {
        e
    };
    if !dir.entry().is_directory() {
        return Ok(Listing {
            rows: vec![row_for(&dir)],
            full_paths: true,
        });
    }
    Ok(Listing {
        rows: list_dir(&dir, recursive),
        full_paths: recursive,
    })
}

/// File entries (not directories) of `entries` whose path matches `pat`.
pub fn find_in(entries: impl Iterator<Item = EntryRef>, pat: &Pattern) -> Vec<EntryRef> {
    entries
        .filter(|e| e.entry().is_file() && pat.matches(&e.entry().path))
        .collect()
}

/// All files below a directory entry, descending into nested archives.
pub fn descendants(dir: &EntryRef) -> Vec<EntryRef> {
    let mut out = Vec::new();
    for c in dir.children() {
        if c.entry().is_directory() {
            out.extend(descendants(&c));
        } else {
            if let Some(n) = c.nested_rpf() {
                out.extend(descendants(&EntryRef::root(&n)));
            }
            out.push(c);
        }
    }
    out
}

/// Turn an archive path into a safe relative output path (drops empty, `.` and `..` components and
/// replaces characters that are invalid in file names).
pub fn out_path(out: &Path, archive_path: &str) -> PathBuf {
    let mut p = out.to_path_buf();
    for comp in archive_path.split(['\\', '/']) {
        if comp.is_empty() || comp == "." || comp == ".." {
            continue;
        }
        let clean: String = comp
            .chars()
            .map(|c| {
                if matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        p.push(clean);
    }
    p
}

/// Bytes of an entry as they should be written to disk.
///
/// Binary files are decrypted and decompressed. Resources are written as RSC7 files: with `raw` the
/// stored (compressed) data with a reconstructed header, otherwise decompressed and re-deflated
/// from the page data. Both reopen in CodeWalker / OpenIV.
pub fn entry_bytes(e: &EntryRef, raw: bool) -> Result<Vec<u8>> {
    if raw {
        return e.extract_raw().map_err(|e| anyhow!("{e}"));
    }
    match &e.entry().kind {
        RpfEntryKind::Resource(r) => {
            let data = e.extract_file().map_err(|e| anyhow!("{e}"))?;
            let sys = (r.system_size() as usize).min(data.len());
            cw_rpf::build_rsc7(
                r.version(),
                r.system_flags.0,
                r.graphics_flags.0,
                &data[..sys],
                &data[sys..],
            )
            .map_err(|e| anyhow!("{e}"))
        }
        _ => e.extract_file().map_err(|e| anyhow!("{e}")),
    }
}

/// Outcome of an extraction run.
#[derive(Debug, Default)]
pub struct ExtractStats {
    /// Files written.
    pub ok: usize,
    /// Files that failed.
    pub failed: usize,
    /// Bytes written.
    pub bytes: u64,
    /// `path: error` for each failure.
    pub errors: Vec<String>,
}

/// Extract entries in parallel into `out`, preserving archive paths.
pub fn extract_all(entries: &[EntryRef], out: &Path, raw: bool, progress: bool) -> ExtractStats {
    let pb = if progress {
        let pb = indicatif::ProgressBar::new(entries.len() as u64);
        pb.set_style(
            indicatif::ProgressStyle::with_template("{bar:40} {pos}/{len} {msg}")
                .unwrap_or_else(|_| indicatif::ProgressStyle::default_bar()),
        );
        pb
    } else {
        indicatif::ProgressBar::hidden()
    };
    let results: Vec<Result<u64, String>> = entries
        .par_iter()
        .map(|e| {
            let r = (|| -> Result<u64> {
                let bytes = entry_bytes(e, raw)?;
                let mut path = out_path(out, e.entry().path.as_str());
                // keep the original case of the file name
                path.set_file_name(sanitize_name(e.name()));
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&path, &bytes)?;
                Ok(bytes.len() as u64)
            })();
            pb.inc(1);
            r.map_err(|err| format!("{}: {err:#}", e.path()))
        })
        .collect();
    pb.finish_and_clear();
    let mut st = ExtractStats::default();
    for r in results {
        match r {
            Ok(n) => {
                st.ok += 1;
                st.bytes += n;
            }
            Err(e) => {
                st.failed += 1;
                st.errors.push(e);
            }
        }
    }
    st
}

fn sanitize_name(n: &str) -> String {
    n.chars()
        .map(|c| {
            if matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\\' | '/') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// Resolve the extract target `spec` into entries: a disk `.rpf` (everything in it), an exact game
/// path (a file, or a directory with all its files), otherwise a glob / substring search.
pub fn resolve_targets(sess: &mut Session, spec: &str) -> Result<Vec<EntryRef>> {
    let p = Path::new(spec);
    if p.is_file() {
        let rpf = open_disk_rpf(sess, p)?;
        return Ok(descendants(&EntryRef::root(&rpf)));
    }
    let mgr = sess.manager()?;
    let pat = Pattern::new(spec);
    if !pat.is_glob()
        && let Some(e) = mgr.find_entry(spec)
    {
        if let Some(n) = e.nested_rpf() {
            return Ok(descendants(&EntryRef::root(&n)));
        }
        if e.entry().is_directory() {
            return Ok(descendants(&e));
        }
        return Ok(vec![e]);
    }
    let found = find_in(mgr.iter_entries(), &pat);
    if found.is_empty() {
        bail!("nothing matches {spec}");
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_path_is_safe() {
        let o = Path::new("out");
        assert_eq!(
            out_path(o, "a.rpf\\b\\c.ydr"),
            Path::new("out").join("a.rpf").join("b").join("c.ydr")
        );
        assert_eq!(out_path(o, "..\\..\\x:y"), Path::new("out").join("x_y"));
    }
}
