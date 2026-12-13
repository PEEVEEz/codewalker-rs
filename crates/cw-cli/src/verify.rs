//! `cw verify`: parse every known resource of the game and report successes / failures per type.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};

use cw_core::RawResource;
use cw_resource::bounds::Bounds;
use cw_resource::drawable::{Drawable, DrawableDictionary};
use cw_resource::frag::FragType;
use cw_resource::texture::TextureDictionary;
use cw_rpf::EntryRef;
use rayon::prelude::*;

/// File types that `verify` knows how to parse.
pub const VERIFY_TYPES: &[&str] = &[
    "ytd", "ydr", "ydd", "yft", "ybn", "ynd", "ynv", "ymap", "ytyp", "ycd", "yed", "yfd",
];

/// Result counters for one file type.
#[derive(Clone, Debug, Default)]
pub struct TypeStat {
    /// Files parsed successfully.
    pub ok: usize,
    /// Files whose parser returned an error.
    pub failed: usize,
    /// Files whose parser panicked.
    pub panicked: usize,
    /// First few `path: error` messages.
    pub first_errors: Vec<String>,
}

impl TypeStat {
    /// Total files tried.
    pub fn total(&self) -> usize {
        self.ok + self.failed + self.panicked
    }
}

/// Report over all types.
#[derive(Clone, Debug, Default)]
pub struct VerifyReport {
    /// Counters per extension.
    pub stats: BTreeMap<String, TypeStat>,
}

const MAX_ERRORS: usize = 5;

fn de<T>(r: cw_core::Result<T>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

/// Parse one resource of type `ext`. With `deep` also decode meshes / textures.
pub fn parse_resource(ext: &str, name: &str, res: &RawResource, deep: bool) -> Result<(), String> {
    match ext {
        "ytd" => {
            let d = de(TextureDictionary::from_resource(res))?;
            if deep {
                for t in &d.textures {
                    de(cw_resource::dds::decode_rgba8(t, 0))
                        .map_err(|e| format!("texture {}: {e}", t.name))?;
                }
            }
        }
        "ydr" => {
            let d = de(Drawable::from_resource(res))?;
            if deep {
                for m in d.base.all_models() {
                    for g in &m.geometries {
                        de(g.decode_mesh())?;
                    }
                }
            }
        }
        "ydd" => {
            let d = de(DrawableDictionary::from_resource(res))?;
            if deep {
                for (_, dr) in d.iter() {
                    for m in dr.base.all_models() {
                        for g in &m.geometries {
                            de(g.decode_mesh())?;
                        }
                    }
                }
            }
        }
        "yft" => {
            let f = de(FragType::from_resource(res))?;
            if deep {
                for (_, dr) in f.all_drawables() {
                    for m in dr.base.all_models() {
                        for g in &m.geometries {
                            de(g.decode_mesh())?;
                        }
                    }
                }
            }
        }
        "ycd" => {
            let d = de(cw_resource::clip::ClipDictionary::from_resource(res))?;
            if deep {
                // evaluate every bone track of every animation at its first and middle frame
                for a in d.animations.iter().filter_map(|a| a.animation.as_ref()) {
                    for t in [0.0, a.duration * 0.5] {
                        let fp = a.frame_position(t);
                        for i in 0..a.bone_ids.len() {
                            let _ = a.evaluate_vector4(&fp, i, true);
                            let _ = a.evaluate_quaternion(&fp, i, true);
                        }
                    }
                }
            }
        }
        "yed" => {
            de(cw_resource::expression::ExpressionDictionary::from_resource(res))?;
        }
        "yfd" => {
            de(cw_resource::filter::FrameFilterDictionary::from_resource(
                res,
            ))?;
        }
        "ybn" => {
            de(Bounds::from_resource(res))?;
        }
        "ynd" => {
            de(cw_formats::YndFile::from_resource_named(res, name))?;
        }
        "ynv" => {
            de(cw_formats::YnvFile::from_resource(res))?;
        }
        "ymap" => {
            de(cw_meta::YmapFile::from_resource(res))?;
        }
        "ytyp" => {
            de(cw_meta::YtypFile::from_resource(res, Some(name)))?;
        }
        _ => return Err(format!("unsupported type {ext}")),
    }
    Ok(())
}

enum Outcome {
    Ok,
    Err(String),
    Panic(String),
}

fn run_one(e: &EntryRef, ext: &str, deep: bool) -> Outcome {
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        let entry = e.entry();
        if entry.is_resource() {
            let res = e.extract_resource().map_err(|x| format!("extract: {x}"))?;
            parse_resource(ext, &entry.name, &res, deep)
        } else if matches!(ext, "ymap" | "ytyp") {
            // PSO / RBF flavoured meta files stored as plain binaries
            let b = e.extract_file().map_err(|x| format!("extract: {x}"))?;
            if cw_meta::PsoFile::is_pso(&b) {
                if ext == "ymap" {
                    de(cw_meta::YmapFile::from_bytes(&b)).map(|_| ())
                } else {
                    de(cw_meta::YtypFile::from_bytes(&b, &entry.name)).map(|_| ())
                }
            } else if cw_meta::RbfFile::is_rbf(&b) {
                de(cw_meta::RbfFile::from_bytes(&b)).map(|_| ())
            } else {
                Err("binary file is neither PSO nor RBF".into())
            }
        } else {
            Err("not a resource".into())
        }
    }));
    match r {
        Ok(Ok(())) => Outcome::Ok,
        Ok(Err(m)) => Outcome::Err(m),
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            Outcome::Panic(msg)
        }
    }
}

/// Verify `entries` (only entries whose extension is in `types` are tried).
pub fn verify_entries(
    entries: impl Iterator<Item = EntryRef>,
    types: &[String],
    deep: bool,
    progress: bool,
) -> VerifyReport {
    let jobs: Vec<(EntryRef, String)> = entries
        .filter(|e| e.entry().is_file())
        .filter_map(|e| {
            let ext = e.entry().extension().trim_start_matches('.').to_lowercase();
            types.contains(&ext).then_some((e, ext))
        })
        .collect();
    let pb = if progress {
        let pb = indicatif::ProgressBar::new(jobs.len() as u64);
        pb.set_style(
            indicatif::ProgressStyle::with_template(
                "{bar:40} {pos}/{len} [{elapsed_precise}] eta {eta}",
            )
            .unwrap_or_else(|_| indicatif::ProgressStyle::default_bar()),
        );
        pb
    } else {
        indicatif::ProgressBar::hidden()
    };
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let results: Vec<(String, String, Outcome)> = jobs
        .par_iter()
        .map(|(e, ext)| {
            let o = run_one(e, ext, deep);
            pb.inc(1);
            (ext.clone(), e.path().to_string(), o)
        })
        .collect();
    std::panic::set_hook(prev_hook);
    pb.finish_and_clear();

    let mut report = VerifyReport::default();
    for (ext, path, o) in results {
        let st = report.stats.entry(ext).or_default();
        match o {
            Outcome::Ok => st.ok += 1,
            Outcome::Err(m) => {
                st.failed += 1;
                if st.first_errors.len() < MAX_ERRORS {
                    st.first_errors.push(format!("{path}: {m}"));
                }
            }
            Outcome::Panic(m) => {
                st.panicked += 1;
                if st.first_errors.len() < MAX_ERRORS {
                    st.first_errors.push(format!("{path}: PANIC {m}"));
                }
            }
        }
    }
    report
}

impl VerifyReport {
    /// True if no file failed or panicked.
    pub fn all_ok(&self) -> bool {
        self.stats
            .values()
            .all(|s| s.failed == 0 && s.panicked == 0)
    }

    /// Render the table plus the first errors of each type.
    pub fn format(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(
            s,
            "{:<6} {:>9} {:>9} {:>7} {:>9}",
            "type", "ok", "failed", "panics", "total"
        );
        let _ = writeln!(s, "{}", "-".repeat(45));
        let (mut ok, mut failed, mut panicked) = (0, 0, 0);
        for (ext, st) in &self.stats {
            let _ = writeln!(
                s,
                "{ext:<6} {:>9} {:>9} {:>7} {:>9}",
                st.ok,
                st.failed,
                st.panicked,
                st.total()
            );
            ok += st.ok;
            failed += st.failed;
            panicked += st.panicked;
        }
        let _ = writeln!(s, "{}", "-".repeat(45));
        let _ = writeln!(
            s,
            "{:<6} {:>9} {:>9} {:>7} {:>9}",
            "all",
            ok,
            failed,
            panicked,
            ok + failed + panicked
        );
        for (ext, st) in &self.stats {
            if st.first_errors.is_empty() {
                continue;
            }
            let _ = writeln!(s, "\nfirst errors for {ext}:");
            for e in &st.first_errors {
                let _ = writeln!(s, "  {e}");
            }
        }
        s
    }
}
