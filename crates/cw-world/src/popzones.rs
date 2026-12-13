//! Population zones of the world (`PopZones.Init`): `popzone.ipl`.

use cw_formats::popzones::PopZones;
use cw_rpf::RpfManager;

/// Load `popzone.ipl` (the `update.rpf` version when `enable_dlc`).
pub fn load_popzones(rpf: &RpfManager, enable_dlc: bool) -> PopZones {
    let text = |p: &str| {
        rpf.get_file_data(p)
            .and_then(|r| r.ok())
            .map(|d| String::from_utf8_lossy(&d).to_string())
    };
    let mut t = None;
    if enable_dlc {
        t = text("update\\update.rpf\\common\\data\\levels\\gta5\\popzone.ipl");
    }
    let t = t
        .or_else(|| text("common.rpf\\data\\levels\\gta5\\popzone.ipl"))
        .unwrap_or_default();
    PopZones::parse(&t)
}
