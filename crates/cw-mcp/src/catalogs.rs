//! Vehicles, peds, DLC packs and the object browser's pictures for the MCP tools, from the
//! catalogs the app's object browser uses ([`cw_world::catalog`]).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use cw_world::GameFileCache;
use cw_world::catalog::{
    self, PedItem, THUMBS_VERSION, VehicleItem, archetype_place, dlc, list_peds, list_vehicles,
};
use cw_world::search::name_of;
use serde_json::{Value, json};

/// The vehicle and ped lists, read once (they read every `vehicles.meta` / `peds.ymt` and the
/// game's text).
#[derive(Default)]
pub struct Lists {
    vehicles: OnceLock<Arc<Vec<VehicleItem>>>,
    peds: OnceLock<Arc<Vec<PedItem>>>,
}

impl Lists {
    /// The vehicles of `vehicles.meta`.
    pub fn vehicles(&self, cache: &GameFileCache) -> Arc<Vec<VehicleItem>> {
        self.vehicles
            .get_or_init(|| Arc::new(list_vehicles(cache).0))
            .clone()
    }

    /// The peds of `peds.ymt`.
    pub fn peds(&self, cache: &GameFileCache) -> Arc<Vec<PedItem>> {
        self.peds
            .get_or_init(|| Arc::new(list_peds(cache).0))
            .clone()
    }
}

/// `hash` as signed decimal (what FiveM natives return) and hex.
fn hash_json(h: u32) -> Value {
    json!({"signed": h as i32, "hex": format!("0x{h:08X}")})
}

/// The `dlc` field of a result: pack, and the update's name and month when known.
fn dlc_json(pack: &str) -> Value {
    match dlc::info(pack) {
        Some((date, title)) => json!({"pack": pack, "update": title, "released": date}),
        None => json!({"pack": pack, "update": dlc::label(pack)}),
    }
}

/// The pack a DLC filter names (pack name, update title or part of it, `base game`).
pub fn resolve_dlc<'a>(
    filter: Option<&str>,
    packs: impl IntoIterator<Item = &'a str>,
) -> anyhow::Result<Option<String>> {
    let Some(f) = filter.map(str::trim).filter(|f| !f.is_empty()) else {
        return Ok(None);
    };
    let packs: Vec<&str> = packs.into_iter().collect();
    dlc::find_pack(f, packs.iter().copied())
        .map(Some)
        .ok_or_else(|| anyhow::anyhow!("no DLC matches {f:?} (list_dlcs lists them)"))
}

/// Every word of `query` in `text` (lower case).
fn words_match(query: &str, text: &str) -> bool {
    query
        .to_lowercase()
        .split_whitespace()
        .all(|w| text.contains(w))
}

/// Vehicles whose model or in-game name has every word of `query`, of `class` and from `dlc`.
pub fn search_vehicles(
    list: &[VehicleItem],
    query: &str,
    class: Option<&str>,
    dlc_filter: Option<&str>,
) -> anyhow::Result<Vec<Value>> {
    let pack = resolve_dlc(dlc_filter, list.iter().map(|v| v.dlc.as_str()))?;
    let class = class
        .map(|c| c.trim().to_lowercase())
        .filter(|c| !c.is_empty());
    Ok(list
        .iter()
        .filter(|v| pack.as_deref().is_none_or(|p| v.dlc == p))
        .filter(|v| {
            class
                .as_deref()
                .is_none_or(|c| v.class.to_lowercase().contains(c))
        })
        .filter(|v| {
            let text = format!(
                "{} {}",
                v.init.model_name.to_lowercase(),
                v.label().unwrap_or_default().to_lowercase()
            );
            words_match(query, &text)
        })
        .map(|v| {
            let mut j = json!({
                "model": v.init.model_name,
                "class": v.class,
                "type": v.vehicle_type(),
                "dlc": dlc_json(&v.dlc),
                "hash": hash_json(v.hash),
                "handling": v.init.handling_id,
                "txd": v.init.txd_name,
            });
            if let Some(l) = v.label() {
                j["name"] = json!(l);
            }
            j
        })
        .collect())
}

/// Peds whose name has every word of `query`, of ped `ped_type` and from `dlc`.
pub fn search_peds(
    list: &[PedItem],
    query: &str,
    ped_type: Option<&str>,
    dlc_filter: Option<&str>,
) -> anyhow::Result<Vec<Value>> {
    let pack = resolve_dlc(dlc_filter, list.iter().map(|p| p.dlc.as_str()))?;
    let ty = ped_type
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty());
    Ok(list
        .iter()
        .filter(|p| pack.as_deref().is_none_or(|d| p.dlc == d))
        .filter(|p| {
            ty.as_deref().is_none_or(|t| {
                p.ped_type.to_lowercase().contains(t) || p.init.ped_type.to_lowercase() == t
            })
        })
        .filter(|p| words_match(query, &p.init.name.to_lowercase()))
        .map(|p| {
            let mut j = json!({
                "name": p.init.name,
                "type": p.ped_type,
                "dlc": dlc_json(&p.dlc),
                "hash": hash_json(p.hash),
            });
            for (k, v) in [
                ("props", &p.init.props_name),
                ("movement", &p.init.movement_clip_set),
                ("relationship", &p.init.relationship_group),
            ] {
                if !v.is_empty() && !v.eq_ignore_ascii_case("null") {
                    j[k] = json!(v);
                }
            }
            j
        })
        .collect())
}

/// Archetypes whose name or asset name has every word of `query`, in a category containing
/// `category` and from `dlc`, sorted by name.
pub fn search_archetypes(
    cache: &GameFileCache,
    query: &str,
    category: Option<&str>,
    dlc_filter: Option<&str>,
) -> anyhow::Result<Vec<Value>> {
    let idx = cache.index();
    let category = category
        .map(|c| c.trim().to_lowercase().replace('\\', "/"))
        .filter(|c| !c.is_empty());
    let mut items: Vec<(
        String,
        String,
        String,
        &std::sync::Arc<cw_world::archetype::Archetype>,
    )> = idx
        .archetypes
        .values()
        .filter_map(|a| {
            let name = name_of(a.def.base.name);
            let asset = name_of(a.def.base.asset_name);
            let text = format!("{} {}", name.to_lowercase(), asset.to_lowercase());
            if !words_match(query, &text) {
                return None;
            }
            let (cat, pack) = archetype_place(cache, a);
            if category.as_deref().is_some_and(|c| !cat.contains(c)) {
                return None;
            }
            Some((name, cat, pack, a))
        })
        .collect();
    let pack = resolve_dlc(dlc_filter, items.iter().map(|i| i.2.as_str()))?;
    if let Some(p) = &pack {
        items.retain(|i| &i.2 == p);
    }
    items.sort_by_cached_key(|i| i.0.to_lowercase());
    Ok(items
        .into_iter()
        .map(|(name, cat, p, a)| {
            let mut v = json!({
                "name": name,
                "category": cat,
                "dlc": dlc_json(&p),
                "hash": hash_json(a.def.base.name),
            });
            let asset = name_of(a.def.base.asset_name);
            if !asset.eq_ignore_ascii_case(&name) {
                v["asset_name"] = json!(asset);
            }
            if let Some(y) = idx.ytyps.get(&a.ytyp_hash) {
                v["ytyp"] = json!(y.path);
            }
            if let Some(arch) = cache.archetype(a.hash) {
                let s = arch.bb_max() - arch.bb_min();
                let r = |x: f32| (f64::from(x) * 100.0).round() / 100.0;
                v["kind"] = json!(format!("{:?}", arch.kind()).to_lowercase());
                v["size"] = json!([r(s.x), r(s.y), r(s.z)]);
                v["txd"] = json!(name_of(arch.texture_dict()));
                v["lod_dist"] = json!(arch.lod_dist());
            }
            v
        })
        .collect())
}

/// Every DLC pack with its update name and month and how many objects, vehicles and peds come
/// from it, newest first.
pub fn list_dlcs(cache: &GameFileCache, lists: &Lists) -> Vec<Value> {
    let mut counts: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    let idx = cache.index();
    for a in idx.archetypes.values().filter(|a| !a.is_mlo()) {
        counts.entry(archetype_place(cache, a).1).or_default()[0] += 1;
    }
    for v in lists.vehicles(cache).iter() {
        counts.entry(v.dlc.clone()).or_default()[1] += 1;
    }
    for p in lists.peds(cache).iter() {
        counts.entry(p.dlc.clone()).or_default()[2] += 1;
    }
    let mut packs: Vec<(String, [usize; 3])> = counts.into_iter().collect();
    packs.sort_by_key(|(p, _)| dlc::sort_key(p));
    packs
        .into_iter()
        .map(|(p, [o, v, ped])| {
            let mut j = dlc_json(&p);
            j["objects"] = json!(o);
            j["vehicles"] = json!(v);
            j["peds"] = json!(ped);
            j
        })
        .collect()
}

/// What `thumbnails` makes pictures of.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThumbKind {
    Objects,
    Vehicles,
    Peds,
}

impl ThumbKind {
    /// `objects`, `vehicles` or `peds` (singular works too).
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s.trim().to_ascii_lowercase().trim_end_matches('s') {
            "object" | "prop" | "archetype" => Ok(Self::Objects),
            "vehicle" | "car" => Ok(Self::Vehicles),
            "ped" => Ok(Self::Peds),
            other => anyhow::bail!("kind must be objects, vehicles or peds, not {other:?}"),
        }
    }

    /// The name of the kind in the app's `--render` request and its picture folder.
    pub fn name(self) -> &'static str {
        match self {
            Self::Objects => "objects",
            Self::Vehicles => "vehicles",
            Self::Peds => "peds",
        }
    }
}

/// The browser's saved picture of `name` (the app's config folder, `thumbs\<kind>\<version>`).
pub fn picture_path(kind: ThumbKind, name: &str) -> PathBuf {
    let root = cw_cli::ctx::default_keys_cache()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default();
    let t = name.trim();
    let hash = match t.strip_prefix("0x") {
        Some(h) if kind == ThumbKind::Objects => {
            u32::from_str_radix(h, 16).unwrap_or_else(|_| cw_core::joaat_lower(t))
        }
        _ => cw_core::joaat_lower(t),
    };
    root.join("thumbs")
        .join(kind.name())
        .join(THUMBS_VERSION)
        .join(format!("{hash:08x}.jpg"))
}

/// Category names for the tool descriptions.
pub fn vehicle_classes() -> String {
    [
        "VC_COMPACT",
        "VC_SEDAN",
        "VC_SUV",
        "VC_COUPE",
        "VC_MUSCLE",
        "VC_SPORT_CLASSIC",
        "VC_SPORT",
        "VC_SUPER",
        "VC_MOTORCYCLE",
        "VC_OFF_ROAD",
        "VC_INDUSTRIAL",
        "VC_UTILITY",
        "VC_VAN",
        "VC_CYCLE",
        "VC_BOAT",
        "VC_HELICOPTER",
        "VC_PLANE",
        "VC_SERVICE",
        "VC_EMERGENCY",
        "VC_MILITARY",
        "VC_COMMERCIAL",
        "VC_RAIL",
        "VC_OPEN_WHEEL",
    ]
    .iter()
    .map(|c| catalog::vehicle_class(c))
    .collect::<Vec<_>>()
    .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_picture_files() {
        assert!(ThumbKind::parse("Vehicles").is_ok_and(|k| k == ThumbKind::Vehicles));
        assert!(ThumbKind::parse("ped").is_ok_and(|k| k == ThumbKind::Peds));
        assert!(ThumbKind::parse("weapons").is_err());
        let p = picture_path(ThumbKind::Vehicles, "adder");
        let s = p.to_string_lossy().replace('\\', "/");
        assert!(
            s.ends_with(&format!("thumbs/vehicles/{THUMBS_VERSION}/b779a091.jpg")),
            "{s}"
        );
    }

    #[test]
    fn dlc_filters_resolve_or_explain() {
        let packs = ["mpheist4", "basegame"];
        assert_eq!(
            resolve_dlc(Some("cayo"), packs).unwrap().as_deref(),
            Some("mpheist4")
        );
        assert_eq!(resolve_dlc(None, packs).unwrap(), None);
        assert!(resolve_dlc(Some("kortz"), packs).is_err());
    }
}
