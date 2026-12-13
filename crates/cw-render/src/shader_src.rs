//! WGSL sources: the copies embedded in the binary, or the files on disk while "Reload shaders"
//! rebuilds the pipelines.
//!
//! Every module that builds a pipeline gets its source through [`get`]. Normally that is the
//! embedded text; [`use_dir`] makes the calls on the current thread read the files of a
//! directory (falling back to the embedded text per file) until the guard is dropped.

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::PathBuf;

thread_local! {
    static DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Restores the previous source directory when dropped.
pub struct DirGuard(Option<PathBuf>);

impl Drop for DirGuard {
    fn drop(&mut self) {
        let prev = self.0.take();
        DIR.with(|d| *d.borrow_mut() = prev);
    }
}

/// Read shader files from `dir` (`None`: the embedded copies) on this thread until the guard
/// is dropped.
pub fn use_dir(dir: Option<PathBuf>) -> DirGuard {
    DirGuard(DIR.with(|d| d.replace(dir)))
}

/// The source of the shader file `name` (for example `"water.wgsl"`): from the directory set by
/// [`use_dir`] when the file can be read, otherwise `embedded`.
pub fn get(name: &str, embedded: &'static str) -> Cow<'static, str> {
    DIR.with(|d| match &*d.borrow() {
        Some(dir) => std::fs::read_to_string(dir.join(name))
            .map(Cow::Owned)
            .unwrap_or(Cow::Borrowed(embedded)),
        None => Cow::Borrowed(embedded),
    })
}

/// Shorthand: `shader_src!("water.wgsl")` is `get("water.wgsl", include_str!("shaders/water.wgsl"))`.
#[macro_export]
#[doc(hidden)]
macro_rules! shader_src {
    ($name:literal) => {
        $crate::shader_src::get($name, include_str!(concat!("shaders/", $name)))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_then_disk() {
        assert_eq!(get("nope.wgsl", "embedded"), "embedded");
        let dir = std::env::temp_dir().join("cw_shader_src_test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.wgsl"), "disk").unwrap();
        {
            let _g = use_dir(Some(dir.clone()));
            assert_eq!(get("a.wgsl", "embedded"), "disk");
            // a missing file falls back
            assert_eq!(get("missing.wgsl", "embedded"), "embedded");
        }
        assert_eq!(get("a.wgsl", "embedded"), "embedded");
        let _ = std::fs::remove_dir_all(dir);
    }
}
