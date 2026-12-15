//! Drag files out of the explorer into Windows Explorer or the desktop (`ExploreForm.
//! MainListView_ItemDrag`): the selection is extracted to a temporary folder and an OLE
//! drag-and-drop with a `CF_HDROP` data object (a shell data object built from the file paths)
//! hands those paths to the drop target. Windows only; elsewhere [`start`] reports that it is
//! not supported and the explorer keeps its "Extract..." fallback.
//!
//! The drag starts when an egui drag of a list item leaves the window while the mouse button is
//! still down ([`poll`]). `DoDragDrop` runs its own modal loop until the button is released.
//! Because the release is then consumed by OLE and never reaches the window, a
//! `WM_LBUTTONUP` is posted to the window afterwards so egui does not keep the button pressed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cw_render::egui;
use cw_rpf::EntryRef;

use super::{ListItem, Target};

/// Files above this size are not extracted for dragging (CodeWalker: 100 MB).
const MAX_DRAG_FILE: u64 = 0x640_0000;

static DROP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// True once per drag, on the frame the drag of `resp` leaves the window with the primary
/// button still down.
pub fn poll(ctx: &egui::Context, resp: &egui::Response) -> bool {
    let id = egui::Id::unique("explorer_drag_out_done");
    let down = ctx.input(|i| i.pointer.primary_down());
    if !down {
        ctx.data_mut(|d| d.insert_temp(id, false));
        return false;
    }
    if !resp.dragged() {
        return false;
    }
    let done = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if done {
        return false;
    }
    let rect = ctx.content_rect();
    let outside = ctx
        .input(|i| i.pointer.latest_pos())
        .is_none_or(|p| !rect.contains(p));
    if outside {
        ctx.data_mut(|d| d.insert_temp(id, true));
    }
    outside
}

/// The temporary folder files are extracted to for one drag. Old folders of earlier drags (older
/// than a day) are removed.
fn drop_folder() -> Result<PathBuf, String> {
    let base = std::env::temp_dir().join("codewalker-rs-drag");
    if let Ok(rd) = std::fs::read_dir(&base) {
        let day = std::time::Duration::from_secs(24 * 3600);
        for e in rd.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > day);
            if old {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let dir = base.join(format!(
        "{}-{}",
        std::process::id(),
        DROP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

fn collect(e: &EntryRef, rel: &Path, out: &mut Vec<(EntryRef, PathBuf)>) {
    for c in e.children() {
        let p = rel.join(c.name());
        if c.entry().is_directory() {
            collect(&c, &p, out);
        } else {
            out.push((c, p));
        }
    }
}

/// Extract the files and folders of `items` into a fresh temporary folder (blocking). Returns
/// the top-level paths to drag (files and folders), like CodeWalker. Archives and disk folders
/// are skipped; files over 100 MB are skipped and reported.
pub fn stage(items: &[ListItem]) -> Result<Vec<PathBuf>, String> {
    let dir = drop_folder()?;
    let mut tops = Vec::new();
    let mut errors = Vec::new();
    let write = |e: &EntryRef, out: &Path, errors: &mut Vec<String>| -> bool {
        let size = e
            .entry()
            .uncompressed_size()
            .unwrap_or_else(|| e.entry().get_file_size());
        if size > MAX_DRAG_FILE {
            errors.push(format!(
                "{} is larger than 100 MB, drag-out of large files is disabled",
                e.name()
            ));
            return false;
        }
        if let Some(p) = out.parent()
            && let Err(x) = std::fs::create_dir_all(p)
        {
            errors.push(format!("{}: {x}", p.display()));
            return false;
        }
        // the file as it is stored in the archive without encryption (resources stay RSC7)
        let data = e.extract_raw().or_else(|_| e.extract_file());
        match data {
            Ok(d) => match std::fs::write(out, d) {
                Ok(()) => true,
                Err(x) => {
                    errors.push(format!("{}: {x}", out.display()));
                    false
                }
            },
            Err(x) => {
                errors.push(format!("{}: {x}", e.path()));
                false
            }
        }
    };
    for it in items {
        match &it.target {
            Target::File(e) => {
                let out = dir.join(&it.name);
                if write(e, &out, &mut errors) {
                    tops.push(out);
                }
            }
            Target::Dir(e) => {
                let mut files = Vec::new();
                collect(e, Path::new(&it.name), &mut files);
                let top = dir.join(&it.name);
                let _ = std::fs::create_dir_all(&top);
                for (f, rel) in &files {
                    write(f, &dir.join(rel), &mut errors);
                }
                tops.push(top);
            }
            _ => {}
        }
    }
    if tops.is_empty() {
        return Err(errors
            .first()
            .cloned()
            .unwrap_or_else(|| "nothing to drag (archives cannot be dragged)".into()));
    }
    for e in errors.iter().take(3) {
        log::warn!("drag-out: {e}");
    }
    Ok(tops)
}

/// Start the OLE drag of `paths` (blocks until the drop or cancel). `Ok(true)` when the target
/// took the files, `Ok(false)` when the drag was cancelled.
#[cfg(windows)]
pub fn start(paths: &[PathBuf]) -> Result<bool, String> {
    win::start(paths)
}

/// Not supported off Windows.
#[cfg(not(windows))]
pub fn start(_paths: &[PathBuf]) -> Result<bool, String> {
    Err("dragging files out of the window is only supported on Windows".into())
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;

    use windows::Win32::Foundation::{
        DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, LPARAM, S_OK,
        WPARAM,
    };
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{
        DROPEFFECT, DROPEFFECT_COPY, DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize,
    };
    use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{ILFindLastID, ILFree, SHCreateDataObject, SHParseDisplayName};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetForegroundWindow, PostMessageW, WM_LBUTTONUP,
    };
    use windows::core::{BOOL, HRESULT, PCWSTR, implement};

    /// Ends the drag when the left button is released or Escape is pressed.
    #[implement(IDropSource)]
    struct DropSource;

    impl IDropSource_Impl for DropSource_Impl {
        fn QueryContinueDrag(
            &self,
            fescapepressed: BOOL,
            grfkeystate: MODIFIERKEYS_FLAGS,
        ) -> HRESULT {
            if fescapepressed.as_bool() {
                DRAGDROP_S_CANCEL
            } else if grfkeystate.0 & MK_LBUTTON.0 == 0 {
                DRAGDROP_S_DROP
            } else {
                S_OK
            }
        }

        fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    /// Absolute item id lists of paths; freed on drop.
    struct Pidls(Vec<*mut ITEMIDLIST>);

    impl Drop for Pidls {
        fn drop(&mut self) {
            for p in self.0.drain(..) {
                // SAFETY: each pointer came from SHParseDisplayName and is freed once.
                unsafe { ILFree(Some(p)) };
            }
        }
    }

    fn parse(p: &std::path::Path) -> Result<*mut ITEMIDLIST, String> {
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: `wide` is NUL terminated and outlives the call; `pidl` receives the result.
        unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None) }
            .map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(pidl)
    }

    /// A shell data object (with `CF_HDROP` and shell id list formats) for the files; they all
    /// live in the same folder (the staging folder).
    pub fn data_object(paths: &[PathBuf]) -> Result<IDataObject, String> {
        let parent = paths
            .first()
            .and_then(|p| p.parent())
            .ok_or("no files to drag")?;
        let mut pidls = Pidls(vec![parse(parent)?]);
        for p in paths {
            pidls.0.push(parse(p)?);
        }
        let folder = pidls.0[0] as *const ITEMIDLIST;
        // the child ids are the last item id of each absolute list
        let list: Vec<*const ITEMIDLIST> = pidls.0[1..]
            .iter()
            // SAFETY: the pointers are valid lists owned by `pidls`.
            .map(|p| unsafe { ILFindLastID(*p as *const ITEMIDLIST) as *const ITEMIDLIST })
            .collect();
        // SAFETY: the pidls stay alive until `pidls` drops after this call.
        unsafe { SHCreateDataObject(Some(folder), Some(&list), None) }
            .map_err(|e| format!("SHCreateDataObject: {e}"))
    }

    /// Release the left button for the window (the OLE loop swallowed the real release).
    fn release_button() {
        // SAFETY: plain Win32 calls with values from the calling thread's own windows.
        unsafe {
            let mut hwnd: HWND = GetActiveWindow();
            if hwnd.0.is_null() {
                hwnd = GetForegroundWindow();
            }
            if hwnd.0.is_null() {
                return;
            }
            let mut pt = Default::default();
            let (x, y) = if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool()
            {
                (pt.x, pt.y)
            } else {
                (0, 0)
            };
            let lparam = ((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF);
            let _ = PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), LPARAM(lparam as isize));
        }
    }

    pub fn start(paths: &[PathBuf]) -> Result<bool, String> {
        let data = data_object(paths)?;
        // SAFETY: OLE initialisation on the UI thread (S_FALSE when winit already did it).
        let _ = unsafe { OleInitialize(None) };
        let source: IDropSource = DropSource.into();
        let mut effect = DROPEFFECT(0);
        // SAFETY: both interfaces are valid for the duration of the (modal) call.
        let hr = unsafe { DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect) };
        release_button();
        if hr == DRAGDROP_S_DROP {
            Ok(effect.0 != 0)
        } else if hr == DRAGDROP_S_CANCEL {
            Ok(false)
        } else {
            Err(format!("DoDragDrop: {hr:?}"))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        use windows::Win32::System::Ole::{CF_HDROP, ReleaseStgMedium};
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

        /// The shell data object offers `CF_HDROP` with exactly the staged paths.
        #[test]
        fn data_object_has_hdrop_with_paths() {
            let dir = std::env::temp_dir().join("codewalker-rs-dragtest");
            let _ = std::fs::create_dir_all(&dir);
            let files: Vec<PathBuf> = ["a.ydr", "b b.ytd"]
                .iter()
                .map(|n| {
                    let p = dir.join(n);
                    std::fs::write(&p, b"x").unwrap();
                    p
                })
                .collect();
            // SAFETY: test-only OLE init on this thread.
            let _ = unsafe { OleInitialize(None) };
            let d = data_object(&files).expect("data object");
            let fmt = FORMATETC {
                cfFormat: CF_HDROP.0,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            {
                use windows::Win32::System::Com::DATADIR_GET;
                // SAFETY: enumerating the formats of a live data object.
                let en = unsafe { d.EnumFormatEtc(DATADIR_GET.0 as u32) }.expect("enum");
                let mut f = [FORMATETC::default()];
                let mut n = 0u32;
                // SAFETY: buffers are valid for one element.
                while unsafe { en.Next(&mut f, Some(&mut n)) }.is_ok() && n == 1 {
                    println!("format {} tymed {}", f[0].cfFormat, f[0].tymed);
                }
            }
            // SAFETY: valid FORMATETC; the medium is released below.
            let mut med = unsafe { d.GetData(&fmt) }.expect("CF_HDROP");
            // SAFETY: the medium holds an HGLOBAL with a DROPFILES block.
            let got: Vec<String> = unsafe {
                let h = med.u.hGlobal;
                let _lock = GlobalLock(h);
                let hdrop = HDROP(h.0);
                let n = DragQueryFileW(hdrop, u32::MAX, None);
                let v = (0..n)
                    .map(|i| {
                        let len = DragQueryFileW(hdrop, i, None) as usize;
                        let mut buf = vec![0u16; len + 1];
                        DragQueryFileW(hdrop, i, Some(&mut buf));
                        String::from_utf16_lossy(&buf[..len])
                    })
                    .collect();
                let _ = GlobalUnlock(h);
                ReleaseStgMedium(&mut med);
                v
            };
            assert_eq!(got.len(), files.len(), "{got:?}");
            // Compare canonical paths: %TEMP% may be an 8.3 short path (`RUNNER~1`) while the
            // shell returns the long name.
            let canon = |p: &std::path::Path| std::fs::canonicalize(p).expect("canonicalize");
            let got_canon: Vec<_> = got.iter().map(|g| canon(g.as_ref())).collect();
            for w in &files {
                assert!(
                    got_canon.contains(&canon(w)),
                    "{} not in {got:?}",
                    w.display()
                );
            }
        }
    }
}
