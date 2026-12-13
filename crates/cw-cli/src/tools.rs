//! `cw keys`, `xml`, `text`, `hash`, `unhash`.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use cw_core::{JenkIndex, joaat_lower};
use cw_formats::Gxt2File;

use crate::ctx::{Ctx, Input, Payload, Session};

static STRINGS_TXT: &str = include_str!("../../../data/strings.txt");

/// `cw keys`: load / extract keys, refresh the cache, print the status.
pub fn keys_command(ctx: &Ctx) -> Result<String> {
    let had_cache = ctx.keys_cache.exists();
    let keys = ctx.load_keys()?.ok_or_else(|| {
        anyhow!(
            "no keys: pass --game <folder> (or set GTA_FOLDER) so they can be extracted from {}",
            cw_crypto::exe_name(ctx.gen9)
        )
    })?;
    let mut s = String::new();
    s.push_str(&format!(
        "keys loaded ({} NG keys, AES key present)\n",
        keys.ng_keys.len()
    ));
    if let Some(g) = &ctx.game {
        s.push_str(&format!(
            "game folder: {} ({})\n",
            g.display(),
            if ctx.gen9 { "enhanced" } else { "legacy" }
        ));
    }
    if !ctx.keys_cache.exists() {
        keys.save_cache(&ctx.keys_cache)
            .map_err(|e| anyhow!("{e}"))?;
    }
    s.push_str(&format!(
        "key cache: {} ({})\n",
        ctx.keys_cache.display(),
        if had_cache { "existing" } else { "written" }
    ));
    Ok(s)
}

/// Convert meta-like data to XML.
pub fn to_xml(input: &Input) -> Result<String> {
    cw_meta::register_meta_names();
    match &input.payload {
        Payload::Resource(r) => {
            let meta =
                cw_meta::Meta::from_resource(r).map_err(|e| anyhow!("{}: {e}", input.name))?;
            Ok(cw_meta::meta_to_xml(&meta))
        }
        Payload::Bytes(b) => {
            if cw_meta::PsoFile::is_pso(b) {
                let p =
                    cw_meta::PsoFile::from_bytes(b).map_err(|e| anyhow!("{}: {e}", input.name))?;
                Ok(cw_meta::pso_to_xml(&p))
            } else if cw_meta::RbfFile::is_rbf(b) {
                let p =
                    cw_meta::RbfFile::from_bytes(b).map_err(|e| anyhow!("{}: {e}", input.name))?;
                Ok(cw_meta::rbf_to_xml(&p))
            } else if b.starts_with(b"<?xml") || b.starts_with(&[0xEF, 0xBB, 0xBF]) {
                Ok(String::from_utf8_lossy(b).into_owned())
            } else {
                bail!("{}: not a Meta resource, PSO or RBF file", input.name)
            }
        }
    }
}

/// `cw xml`.
pub fn xml_command(input: &Input, out: Option<&Path>) -> Result<()> {
    let xml = to_xml(input)?;
    match out {
        Some(p) => {
            if let Some(d) = p.parent()
                && !d.as_os_str().is_empty()
            {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(p, xml)?;
            println!("wrote {}", p.display());
        }
        None => println!("{xml}"),
    }
    Ok(())
}

/// Dump a GXT2 table as `HASH<TAB>text` lines (hash names are resolved when known).
pub fn gxt2_dump(bytes: &[u8]) -> Result<String> {
    let f = Gxt2File::from_bytes(bytes).map_err(|e| anyhow!("{e}"))?;
    let idx = JenkIndex::global();
    let mut s = String::new();
    for e in &f.text_entries {
        match idx.get(e.hash) {
            Some(n) => s.push_str(&format!("{n}\t{}\n", e.text)),
            None => s.push_str(&format!("{:08X}\t{}\n", e.hash, e.text)),
        }
    }
    Ok(s)
}

/// `cw text`.
pub fn text_command(input: &Input) -> Result<()> {
    print!("{}", gxt2_dump(input.bytes()?)?);
    Ok(())
}

/// `cw hash`: joaat of each string.
pub fn hash_lines(strings: &[String]) -> Vec<String> {
    strings
        .iter()
        .map(|s| {
            let h = joaat_lower(s);
            format!("{s}\t{h:#010x}\t{h}\t{}", h as i32)
        })
        .collect()
}

/// Populate the index with the embedded meta names, `strings.txt` and (when a game folder is
/// configured) all archive entry names.
pub fn prepare_unhash(sess: &mut Session) -> Result<()> {
    register_known_names();
    if sess.ctx.game.is_some() {
        // building the manager fills the global JenkIndex with all entry names
        sess.manager()?;
    }
    Ok(())
}

/// Register the embedded meta names and `strings.txt` in the global [`JenkIndex`].
pub fn register_known_names() {
    cw_meta::register_meta_names();
    JenkIndex::global()
        .ensure_many(STRINGS_TXT.lines().map(str::trim).filter(|l| !l.is_empty()));
}

/// `cw unhash`: look up each hash (hex, with or without `0x`).
pub fn unhash_lines(hashes: &[String]) -> Vec<String> {
    let idx = JenkIndex::global();
    hashes
        .iter()
        .map(|h| {
            let t = h
                .trim()
                .trim_start_matches("0x")
                .trim_start_matches("0X")
                .trim_start_matches("hash_");
            match u32::from_str_radix(t, 16) {
                Ok(v) => match idx
                    .get(v)
                    .or_else(|| cw_meta::meta_name(v).map(str::to_string))
                {
                    Some(n) => format!("{v:#010x}\t{n}"),
                    None => format!("{v:#010x}\t(unknown)"),
                },
                Err(_) => format!("{h}\t(not a hex hash)"),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_unhash_roundtrip() {
        let l = hash_lines(&["Adder".into()]);
        assert!(l[0].contains(&format!("{:#010x}", joaat_lower("adder"))));
        JenkIndex::global().ensure("testname_for_cli");
        let h = joaat_lower("testname_for_cli");
        let r = unhash_lines(&[format!("{h:x}"), "zzz".into()]);
        assert!(r[0].ends_with("testname_for_cli"));
        assert!(r[1].contains("not a hex"));
    }
}
