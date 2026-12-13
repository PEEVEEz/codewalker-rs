//! Other GTA V formats: YND paths, YNV navmeshes, GXT2 text, cache files, heightmaps.
//!
//! * [`ynd`]       – path node files (`nodes*.ynd`)
//! * [`ynv`]       – navigation meshes (`navmesh*.ynv`)
//! * [`gxt2`]      – GXT2 text tables
//! * [`cachedat`]  – `gta5_cache_y.dat` map data store / interior proxies / bounds store
//! * [`heightmap`] – terrain heightmaps (`.hmap`)
//! * [`watermap`]  – water maps
//! * [`dlc`]       – DLC `setup2.xml` / `content.xml`

pub mod awc;
pub mod cachedat;
pub mod carcols;
pub mod cut;
pub mod distantlights;
pub mod dlc;
pub mod fxc;
pub mod gtxd;
pub mod gxt2;
pub mod heightmap;
pub mod mrf;
pub mod peds;
pub mod popzones;
pub mod rel;
pub mod rel_dat151;
pub mod rel_types;
pub mod rel_write;
pub mod trains;
pub mod vehicles;
pub mod vehicles_util;
pub mod watermap;
pub mod xml;
pub mod yld;
pub mod ynd;
pub mod ynd_write;
pub mod ynd_xml;
pub mod ynv;
pub mod ynv_build;
pub mod ynv_write;
pub mod ynv_xml;
pub mod ypt;
pub mod yvr;
pub mod ywr;

pub use cachedat::CacheDatFile;
pub use dlc::{DlcContentFile, DlcSetupFile};
pub use gxt2::Gxt2File;
pub use heightmap::HeightmapFile;
pub use watermap::WatermapFile;
pub use ynd::YndFile;
pub use ynv::YnvFile;
