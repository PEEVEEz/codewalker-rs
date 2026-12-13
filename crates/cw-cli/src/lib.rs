//! Library half of the `cw` command-line tool: every command is a plain function so it can be tested.
//!
//! * [`ctx`]: game folder / keys / lazily opened [`cw_rpf::RpfManager`], input file loading.
//! * [`archive`]: `ls`, `find`, `extract`.
//! * [`info`]: `info` summaries.
//! * [`export`]: `tex` and `model`.
//! * [`gltf`]: GLB and OBJ writers.
//! * [`tools`]: `keys`, `xml`, `text`, `hash`, `unhash`.
//! * [`verify`]: whole-game parse test.
//! * [`pattern`]: glob matching.

pub mod archive;
pub mod ctx;
pub mod export;
pub mod gltf;
pub mod info;
pub mod pattern;
pub mod tools;
pub mod verify;
