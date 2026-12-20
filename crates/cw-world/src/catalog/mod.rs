//! Game catalogs shared by the object browser of the app and the MCP server: the DLC update
//! names ([`dlc`]), the category and DLC pack of an archetype, and the vehicles of
//! `vehicles.meta` and peds of `peds.ymt` with their in-game names, classes and packs.

pub mod dlc;

use std::collections::HashMap;

use cw_core::joaat_lower;
use cw_formats::peds::{PedInitData, PedsFile};
use cw_formats::vehicles::{VehicleInitData, VehiclesFile};
use cw_rpf::{EntryRef, RpfManager};

use crate::archetype::Archetype;
use crate::cache::GameFileCache;

/// Folder version of the saved browser pictures (`<config>\codewalker-rs\thumbs\<kind>\<v>`);
/// the app writes them, the MCP reads them.
pub const THUMBS_VERSION: &str = "v2";

/// Category path of a ytyp from its archive path: the folders after `levels\gta5` (archives
/// without `.rpf`, the file itself left out), e.g. `props/roadside/v_seating_tables`.
pub fn category_of(path: &str) -> String {
    let lower = path.to_lowercase().replace('/', "\\");
    let rest = match lower.find("levels\\gta5\\") {
        Some(i) => &lower[i + "levels\\gta5\\".len()..],
        None => {
            let file = lower.rsplit('\\').next().unwrap_or("");
            return format!("other/{}", file.trim_end_matches(".ytyp"));
        }
    };
    let mut parts: Vec<&str> = rest.split('\\').collect();
    parts.pop(); // the ytyp itself
    let mut out: Vec<&str> = Vec::new();
    for p in parts {
        let p = p.trim_end_matches(".rpf");
        if !p.is_empty() && out.last() != Some(&p) {
            out.push(p);
        }
    }
    if out.is_empty() {
        "other".into()
    } else {
        out.join("/")
    }
}

/// DLC pack of an archive path (`update\x64\dlcpacks\mpheist\dlc.rpf\...` gives `mpheist`),
/// [`dlc::BASE_GAME`] outside the DLC packs.
pub fn dlc_of(path: &str) -> String {
    let lower = path.to_lowercase().replace('/', "\\");
    lower
        .split_once("dlcpacks\\")
        .and_then(|(_, r)| r.split('\\').next())
        .filter(|p| !p.is_empty())
        .unwrap_or(dlc::BASE_GAME)
        .to_string()
}

/// Category path and DLC pack of an archetype (from its ytyp's archive path).
pub fn archetype_place(cache: &GameFileCache, a: &Archetype) -> (String, String) {
    let idx = cache.index();
    let path = idx
        .ytyps
        .get(&a.ytyp_hash)
        .map(|y| y.path.as_str())
        .unwrap_or("");
    (category_of(path), dlc_of(path))
}

/// `VC_SPORT_CLASSIC` as `Sports Classics` (the class names of the game's menus).
pub fn vehicle_class(c: &str) -> String {
    let k = c.trim().to_ascii_uppercase();
    let k = k.strip_prefix("VC_").unwrap_or(&k);
    match k {
        "COMPACT" => "Compacts",
        "SEDAN" => "Sedans",
        "SUV" => "SUVs",
        "COUPE" => "Coupes",
        "MUSCLE" => "Muscle",
        "SPORT_CLASSIC" => "Sports Classics",
        "SPORT" => "Sports",
        "SUPER" => "Super",
        "MOTORCYCLE" => "Motorcycles",
        "OFF_ROAD" => "Off-Road",
        "INDUSTRIAL" => "Industrial",
        "UTILITY" => "Utility",
        "VAN" => "Vans",
        "CYCLE" => "Cycles",
        "BOAT" => "Boats",
        "HELICOPTER" => "Helicopters",
        "PLANE" => "Planes",
        "SERVICE" => "Service",
        "EMERGENCY" => "Emergency",
        "MILITARY" => "Military",
        "COMMERCIAL" => "Commercial",
        "RAIL" => "Trains",
        "OPEN_WHEEL" => "Open Wheel",
        "" => "Other",
        other => return pretty(other),
    }
    .into()
}

/// `CIVMALE` as `Civilian male`, `GANG_ALBANIAN` as `Gang albanian`.
pub fn ped_type(t: &str) -> String {
    match t.trim().to_ascii_uppercase().as_str() {
        "CIVMALE" => "Civilian male".into(),
        "CIVFEMALE" => "Civilian female".into(),
        "" => "Other".into(),
        other => pretty(other),
    }
}

/// `SOME_NAME` as `Some name`.
fn pretty(s: &str) -> String {
    let lower = s.replace('_', " ").to_ascii_lowercase();
    let mut c = lower.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// One vehicle of `vehicles.meta`.
#[derive(Clone, Debug)]
pub struct VehicleItem {
    /// Spawn name hash (`joaat` of the model name).
    pub hash: u32,
    /// `vehicles.meta` data (model and texture dictionary names, handling, class...).
    pub init: VehicleInitData,
    /// Make in the game's text (`Truffade`), empty when it has none.
    pub make: String,
    /// Model name in the game's text (`Adder`), empty when it has none.
    pub display: String,
    /// Class as the game's menus call it (`Super`).
    pub class: String,
    /// DLC pack of the model file.
    pub dlc: String,
}

impl VehicleItem {
    /// `Truffade Adder`, or the model name alone, or `None` without game text.
    pub fn label(&self) -> Option<String> {
        match (self.make.is_empty(), self.display.is_empty()) {
            (_, true) => None,
            (true, false) => Some(self.display.clone()),
            (false, false) => Some(format!("{} {}", self.make, self.display)),
        }
    }

    /// `car`, `bike`, `heli`... (`VEHICLE_TYPE_` left out).
    pub fn vehicle_type(&self) -> String {
        let t = self.init.vehicle_type.trim();
        t.strip_prefix("VEHICLE_TYPE_")
            .unwrap_or(t)
            .to_ascii_lowercase()
    }
}

/// One ped of `peds.ymt`.
#[derive(Clone, Debug)]
pub struct PedItem {
    /// Name hash.
    pub hash: u32,
    /// `peds.ymt` data.
    pub init: PedInitData,
    /// Ped type as text (`Civilian male`).
    pub ped_type: String,
    /// DLC pack of the model file.
    pub dlc: String,
}

/// Every vehicle of every `vehicles.meta` (DLC files override the base ones), sorted by model
/// name, with make and model names from the game's American English text. Also returns the
/// files that could not be read.
pub fn list_vehicles(cache: &GameFileCache) -> (Vec<VehicleItem>, Vec<String>) {
    let mgr = cache.rpf();
    let mut errors = Vec::new();
    let mut by_name: HashMap<String, VehicleInitData> = HashMap::new();
    for e in entries_named(mgr, "vehicles.meta") {
        match meta_xml(&e).and_then(|x| VehiclesFile::from_xml(&x).map_err(|e| e.to_string())) {
            Ok(f) => {
                for d in f.init_datas {
                    by_name.insert(d.model_name.to_ascii_lowercase(), d);
                }
            }
            Err(err) => errors.push(err),
        }
    }
    let texts = game_texts(mgr, &mut errors);
    let text = |label: &str| {
        texts
            .get(&joaat_lower(&label.to_ascii_lowercase()))
            .cloned()
            .unwrap_or_default()
    };
    let mut out: Vec<VehicleItem> = by_name
        .into_values()
        .map(|init| {
            let hash = joaat_lower(&init.model_name);
            let dlc = cache
                .yft_entry(hash)
                .map_or_else(|| dlc::BASE_GAME.to_string(), |e| dlc_of(e.path()));
            VehicleItem {
                hash,
                make: text(&init.vehicle_make_name),
                display: text(&init.game_name),
                class: vehicle_class(&init.vehicle_class),
                dlc,
                init,
            }
        })
        .collect();
    out.sort_by_cached_key(|v| v.init.model_name.to_ascii_lowercase());
    (out, errors)
}

/// Every ped of every `peds.ymt` / `peds.meta` (later files override earlier ones), sorted by
/// name. Also returns the files that could not be read.
pub fn list_peds(cache: &GameFileCache) -> (Vec<PedItem>, Vec<String>) {
    let mgr = cache.rpf();
    let mut errors = Vec::new();
    let mut by_hash: HashMap<u32, PedInitData> = HashMap::new();
    for n in ["peds.ymt", "peds.meta"] {
        for e in entries_named(mgr, n) {
            match meta_xml(&e).and_then(|x| PedsFile::from_xml(&x).map_err(|e| e.to_string())) {
                Ok(pf) => {
                    for d in pf.init_datas {
                        by_hash.insert(joaat_lower(&d.name), d);
                    }
                }
                Err(err) => errors.push(err),
            }
        }
    }
    let mut out: Vec<PedItem> = by_hash
        .into_iter()
        .map(|(hash, init)| {
            let dlc = cache
                .yft_entry(hash)
                .or_else(|| cache.ydd_entry(hash))
                .map_or_else(|| dlc::BASE_GAME.to_string(), |e| dlc_of(e.path()));
            PedItem {
                hash,
                ped_type: ped_type(&init.ped_type),
                dlc,
                init,
            }
        })
        .collect();
    out.sort_by_cached_key(|p| p.init.name.to_ascii_lowercase());
    (out, errors)
}

/// The text of every American English `.gxt2` (global.gxt2 first, so DLC text wins).
pub fn game_texts(mgr: &RpfManager, errors: &mut Vec<String>) -> HashMap<u32, String> {
    let mut out = HashMap::new();
    let mut entries: Vec<EntryRef> = mgr
        .iter_entries()
        .filter(|e| {
            if !e.entry().name_lower.ends_with(".gxt2") {
                return false;
            }
            let p = e.path().to_ascii_lowercase();
            p.contains("american_rel")
                || p.contains("americandlc.rpf")
                || p.contains("american.rpf")
        })
        .collect();
    entries.sort_by_key(|e| e.entry().name_lower != "global.gxt2");
    for e in entries {
        match e
            .extract_file()
            .map_err(|x| x.to_string())
            .and_then(|d| cw_formats::Gxt2File::from_bytes(&d).map_err(|x| x.to_string()))
        {
            Ok(g) => {
                for t in g.text_entries {
                    out.insert(t.hash, t.text);
                }
            }
            Err(err) => errors.push(format!("{}: {err}", e.path())),
        }
    }
    out
}

/// All file entries named exactly `name` (case insensitive).
fn entries_named(mgr: &RpfManager, name: &str) -> Vec<EntryRef> {
    let lname = name.to_ascii_lowercase();
    mgr.entries_by_name_hash(joaat_lower(&lname))
        .into_iter()
        .filter(|e| e.entry().name_lower == lname && !e.entry().is_directory())
        .collect()
}

/// XML of a meta-like entry: RSC7 meta resources (`.ymt`), PSO, RBF or XML.
fn meta_xml(e: &EntryRef) -> Result<String, String> {
    let clean = |x: String| -> String {
        // PSO / meta strings can contain control characters that are invalid in XML
        x.chars()
            .filter(|&c| {
                matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
            })
            .collect()
    };
    if e.entry().is_resource() {
        let raw = e
            .extract_resource()
            .map_err(|x| format!("{}: {x}", e.path()))?;
        let m = cw_meta::Meta::from_resource(&raw).map_err(|x| format!("{}: {x}", e.path()))?;
        return Ok(clean(cw_meta::meta_to_xml(&m)));
    }
    let data = e.extract_file().map_err(|x| format!("{}: {x}", e.path()))?;
    match cw_meta::detect_format(&data) {
        Some(cw_meta::MetaFormat::Xml) => {
            let t = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&data);
            Ok(String::from_utf8_lossy(t).into_owned())
        }
        Some(_) => cw_meta::any_from_bytes(&data)
            .map(|m| clean(m.to_xml()))
            .map_err(|x| format!("{}: {x}", e.path())),
        None => Err(format!("{}: not a meta / PSO / XML file", e.path())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_come_from_the_folders_after_levels() {
        assert_eq!(
            category_of(
                "x64f.rpf\\levels\\gta5\\props\\roadside\\v_seating_tables.rpf\\v_seating_tables.ytyp"
            ),
            "props/roadside/v_seating_tables"
        );
        assert_eq!(
            category_of(
                "update\\x64\\dlcpacks\\mpheist\\dlc.rpf\\x64\\levels\\gta5\\props\\lev_des\\lev_des.rpf\\lev_des.ytyp"
            ),
            "props/lev_des"
        );
        assert_eq!(category_of("x64a.rpf\\data\\foo.ytyp"), "other/foo");
        assert_eq!(
            dlc_of("update\\x64\\dlcpacks\\mpheist\\dlc.rpf\\x64\\levels\\gta5\\a.ytyp"),
            "mpheist"
        );
        assert_eq!(dlc_of("x64f.rpf\\levels\\gta5\\a.ytyp"), dlc::BASE_GAME);
    }

    #[test]
    fn vehicle_classes_and_ped_types_read_like_the_game() {
        assert_eq!(vehicle_class("VC_SPORT_CLASSIC"), "Sports Classics");
        assert_eq!(vehicle_class("VC_SUPER"), "Super");
        assert_eq!(vehicle_class("VC_NEW_THING"), "New thing");
        assert_eq!(ped_type("CIVFEMALE"), "Civilian female");
        assert_eq!(ped_type("GANG_ALBANIAN"), "Gang albanian");
        assert_eq!(ped_type("ANIMAL"), "Animal");
    }
}
