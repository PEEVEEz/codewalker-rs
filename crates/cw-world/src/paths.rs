//! DLC path helpers (the pure string functions of `GameFileCache.cs`).
//!
//! All paths use the CodeWalker conventions: RPF paths are lowercase and `\` separated
//! (`update\x64\dlcpacks\mpheist\dlc.rpf`), virtual DLC mount paths use `/` and a device prefix
//! (`dlcpacks:/mpheist/`).

use std::collections::HashMap;

use cw_formats::dlc::DlcExtraFolderMount;

/// `GetDlcPlatformPath`: `%PLATFORM%` / `platform:` become `x64`, `\` become `/`, lowercased.
pub fn dlc_platform_path(path: &str) -> String {
    path.replace("%PLATFORM%", "x64")
        .replace('\\', "/")
        .replace("platform:", "x64")
        .to_lowercase()
}

/// `GetDlcRpfVirtualPath`: the mount path a `dlc.rpf` file is referenced by in `dlclist.xml`.
///
/// `update\x64\dlcpacks\mpheist\dlc.rpf` becomes `dlcpacks:/mpheist/`, `x64e.rpf\dlcpacks\foo\dlc.rpf`
/// becomes `x64/dlcpacks/foo/`.
pub fn dlc_rpf_virtual_path(path: &str) -> String {
    let mut path = path.replace('\\', "/");
    if let Some(rest) = path.strip_prefix("mods/") {
        path = rest.to_string();
    }
    if path.len() > 7 {
        // trim off "dlc.rpf"
        let cut = path.len() - 7;
        if path.is_char_boundary(cut) {
            path.truncate(cut);
        }
    }
    if path.starts_with("x64") {
        // replace x64*.rpf
        if let Some(bsind) = path.find('/')
            && bsind > 0
            && bsind < path.len()
        {
            path = format!("x64{}", &path[bsind..]);
        }
    } else if path.starts_with("update/x64/dlcpacks") {
        path = path.replace("update/x64/dlcpacks", "dlcpacks:");
    }
    path
}

/// `GetDlcNameFromPath`: the folder name containing the file (`mpheist` for
/// `update\x64\dlcpacks\mpheist\dlc.rpf`), or the whole path if it has no `\`.
pub fn dlc_name_from_path(path: &str) -> String {
    let lower = path.to_lowercase();
    let parts: Vec<&str> = lower.split('\\').collect();
    if parts.len() > 1 {
        return parts[parts.len() - 2].to_string();
    }
    lower
}

/// `GetDlcOverlayPath`: the path an overlay `.rpf` replaces (`device:/` prefix removed).
pub fn dlc_overlay_path(path: &str, device_name: &str) -> String {
    let devname = device_name.to_lowercase();
    let fpath = path
        .replace("%PLATFORM%", "x64")
        .replace('\\', "/")
        .to_lowercase();
    fpath.replace(&format!("{devname}:/"), "")
}

/// State needed by the mounted / unmounted / patched path functions: the `extramount.xml` files of
/// all DLC packs and the `update.rpf` patched path table.
#[derive(Clone, Debug, Default)]
pub struct DlcPaths {
    /// Virtual path of a DLC file -> path of the patched file in `update.rpf` (`DlcPatchedPaths`).
    pub patched: HashMap<String, String>,
    /// Folder mounts of all DLC packs (`DlcExtraFolderMounts`, flattened).
    pub folder_mounts: Vec<DlcExtraFolderMount>,
}

impl DlcPaths {
    fn mount_applies(fm: &DlcExtraFolderMount) -> bool {
        fm.platform.is_none() || fm.platform.as_deref() == Some("x64")
    }

    /// `GetDlcMountedPath`: replaces `path` prefixes with the `mountAs` folders.
    pub fn mounted_path(&self, path: &str) -> String {
        let mut path = path.to_string();
        for fm in &self.folder_mounts {
            if Self::mount_applies(fm) && !fm.path.is_empty() && path.starts_with(&fm.path) {
                path = path.replace(&fm.path, &fm.mount_as);
            }
        }
        path
    }

    /// `GetDlcUnmountedPath`: replaces `mountAs` prefixes with the real folders.
    pub fn unmounted_path(&self, path: &str) -> String {
        let mut path = path.to_string();
        for fm in &self.folder_mounts {
            if Self::mount_applies(fm) && !fm.mount_as.is_empty() && path.starts_with(&fm.mount_as)
            {
                path = path.replace(&fm.mount_as, &fm.path);
            }
        }
        path
    }

    /// `GetDlcPatchedPath`: the `update.rpf` replacement of a DLC file path, or the path itself.
    pub fn patched_path(&self, path: &str) -> String {
        match self.patched.get(path) {
            Some(p) => p.clone(),
            None => path.to_string(),
        }
    }

    /// `GetDlcRpfPhysicalPath`: the real archive path of an RPF referenced by a DLC `content.xml`.
    ///
    /// * `device_name` - the setup file's `deviceName` (`dlc_mpheist`, `update`, ...).
    /// * `dlc_path` - path of the pack's `dlc.rpf` (`update\x64\dlcpacks\mpheist\dlc.rpf`).
    /// * `subpack_paths` - paths of the pack's `dlcN.rpf` sub packs found in the game.
    /// * `rpf_exists` - answers whether an archive with this path exists (`RpfMan.FindRpfFile`).
    pub fn rpf_physical_path(
        &self,
        path: &str,
        device_name: &str,
        dlc_path: &str,
        subpack_paths: &[String],
        rpf_exists: &dyn Fn(&str) -> bool,
    ) -> String {
        let devname = device_name.to_lowercase();
        let kpath = dlc_platform_path(path);
        let mut fpath = kpath.replace(&format!("{devname}:"), dlc_path);
        fpath = fpath
            .replace("x64:", &format!("{dlc_path}\\x64"))
            .replace('/', "\\");
        if !subpack_paths.is_empty() && !rpf_exists(&fpath) {
            for sub in subpack_paths {
                let mut tpath = kpath.replace(&format!("{devname}:"), sub);
                tpath = tpath
                    .replace("x64:", &format!("{sub}\\x64"))
                    .replace('/', "\\");
                if rpf_exists(&tpath) {
                    return self.patched_path(&tpath);
                }
            }
        }
        self.patched_path(&fpath)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_path() {
        assert_eq!(
            dlc_platform_path("%PLATFORM%\\Levels\\GTA5\\Foo.rpf"),
            "x64/levels/gta5/foo.rpf"
        );
        assert_eq!(dlc_platform_path("platform:/Foo"), "x64/foo");
    }

    #[test]
    fn virtual_path() {
        assert_eq!(
            dlc_rpf_virtual_path("update\\x64\\dlcpacks\\mpheist\\dlc.rpf"),
            "dlcpacks:/mpheist/"
        );
        assert_eq!(
            dlc_rpf_virtual_path("mods\\update\\x64\\dlcpacks\\mpheist\\dlc.rpf"),
            "dlcpacks:/mpheist/"
        );
        assert_eq!(
            dlc_rpf_virtual_path("x64e.rpf\\dlcpacks\\foo\\dlc.rpf"),
            "x64/dlcpacks/foo/"
        );
    }

    #[test]
    fn dlc_name() {
        assert_eq!(
            dlc_name_from_path("update\\x64\\dlcpacks\\MpHeist\\dlc.rpf"),
            "mpheist"
        );
        assert_eq!(dlc_name_from_path("dlc.rpf"), "dlc.rpf");
    }

    #[test]
    fn overlay_path() {
        assert_eq!(
            dlc_overlay_path("dlc_mpheist:/%PLATFORM%/levels/gta5/x.rpf", "dlc_mpheist"),
            "x64/levels/gta5/x.rpf"
        );
    }

    #[test]
    fn mounts_and_patches() {
        let mut p = DlcPaths::default();
        p.folder_mounts.push(DlcExtraFolderMount {
            ty: None,
            platform: Some("x64".into()),
            path: "dlc_mpheist:/x64/levels/".into(),
            mount_as: "platform:/levels/".into(),
        });
        p.folder_mounts.push(DlcExtraFolderMount {
            ty: None,
            platform: Some("ps4".into()),
            path: "ignored:/".into(),
            mount_as: "other:/".into(),
        });
        assert_eq!(
            p.mounted_path("dlc_mpheist:/x64/levels/gta5/a.rpf"),
            "platform:/levels/gta5/a.rpf"
        );
        assert_eq!(
            p.unmounted_path("platform:/levels/gta5/a.rpf"),
            "dlc_mpheist:/x64/levels/gta5/a.rpf"
        );
        assert_eq!(p.mounted_path("other:/x"), "other:/x");
        p.patched.insert("a\\b".into(), "update\\x".into());
        assert_eq!(p.patched_path("a\\b"), "update\\x");
        assert_eq!(p.patched_path("c"), "c");
    }

    #[test]
    fn physical_path_with_subpacks() {
        let p = DlcPaths::default();
        let dlc = "update\\x64\\dlcpacks\\mpheist\\dlc.rpf";
        let subs = vec!["update\\x64\\dlcpacks\\mpheist\\dlc1.rpf".to_string()];
        let exists = |s: &str| s == "update\\x64\\dlcpacks\\mpheist\\dlc1.rpf\\x64\\levels\\a.rpf";
        // not in the main pack, found in the sub pack
        assert_eq!(
            p.rpf_physical_path(
                "dlc_mpheist:/%PLATFORM%/levels/a.rpf",
                "dlc_mpheist",
                dlc,
                &subs,
                &exists
            ),
            "update\\x64\\dlcpacks\\mpheist\\dlc1.rpf\\x64\\levels\\a.rpf"
        );
        // no sub packs: the main pack path
        assert_eq!(
            p.rpf_physical_path(
                "dlc_mpheist:/%PLATFORM%/levels/a.rpf",
                "dlc_mpheist",
                dlc,
                &[],
                &exists
            ),
            "update\\x64\\dlcpacks\\mpheist\\dlc.rpf\\x64\\levels\\a.rpf"
        );
        // x64: prefix
        assert_eq!(
            p.rpf_physical_path("x64:/levels/a.rpf", "dlc_mpheist", dlc, &[], &exists),
            "update\\x64\\dlcpacks\\mpheist\\dlc.rpf\\x64\\levels\\a.rpf"
        );
    }
}
