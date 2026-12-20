//! What the browser lists: archetypes (objects), vehicles (`vehicles.meta`) and peds
//! (`peds.ymt`), each with a category, a DLC pack and the rows of the details panel, plus the
//! loader that makes their pictures.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use cw_core::JenkIndex;
use cw_world::GameFileCache;
use cw_world::catalog::{category_of, dlc, dlc_of, list_peds, list_vehicles};
use glam::Vec3;

use super::thumbs::{Content, Loader, Paint, ThumbView, load_archetype};
use crate::viewers::{peds, vehicles};

/// What the browser lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Archetypes of the ytyps.
    Objects,
    /// Vehicles of `vehicles.meta`.
    Vehicles,
    /// Peds of `peds.ymt`.
    Peds,
}

impl Kind {
    /// All kinds, in tab order.
    pub const ALL: [Kind; 3] = [Kind::Objects, Kind::Vehicles, Kind::Peds];

    /// Tab title.
    pub fn title(self) -> &'static str {
        match self {
            Kind::Objects => "Objects",
            Kind::Vehicles => "Vehicles",
            Kind::Peds => "Peds",
        }
    }

    /// Folder of the saved pictures (under `thumbs`).
    pub fn folder(self) -> &'static str {
        match self {
            Kind::Objects => "objects",
            Kind::Vehicles => "vehicles",
            Kind::Peds => "peds",
        }
    }

    /// Camera of the pictures: props and peds face -Y, vehicles +Y; all are seen from the
    /// front left, a little from above.
    pub fn view(self) -> ThumbView {
        match self {
            Kind::Objects => ThumbView {
                yaw: -0.6,
                pitch: -0.35,
                zoom: 0.85,
            },
            Kind::Vehicles => ThumbView {
                yaw: -2.5,
                pitch: -0.25,
                zoom: 0.8,
            },
            Kind::Peds => ThumbView {
                yaw: -0.35,
                pitch: -0.08,
                zoom: 0.7,
            },
        }
    }
}

/// One listed item.
pub struct Entry {
    /// Name hash (archetype, vehicle model or ped name).
    pub hash: u32,
    /// Name (hex when unknown); the spawn name of vehicles and peds.
    pub name: String,
    /// In-game name (vehicles: make and model, `Truffade Adder`).
    pub label: Option<String>,
    /// Lower case name and label, for searching.
    search: String,
    /// Index into [`Catalog::categories`].
    pub category: usize,
    /// Bounding box size (objects).
    pub size: Option<Vec3>,
    /// DLC pack ([`dlc::BASE_GAME`] for the base game).
    pub dlc: String,
    /// More rows of the details panel.
    pub info: Vec<(&'static str, String)>,
}

/// Category tree node.
#[derive(Default)]
struct CatNode {
    count: usize,
    children: BTreeMap<String, CatNode>,
}

/// A row of the category dropdown: depth, name, path, count.
pub type CategoryRow = (usize, String, String, usize);

/// The items of one kind, sorted by name.
pub struct Catalog {
    /// The items.
    pub entries: Vec<Entry>,
    /// Category paths (`props/roadside/v_seating_tables`, `Sports`, `Civilian male`).
    pub categories: Vec<String>,
    /// The category tree flattened for the dropdown.
    pub category_rows: Vec<CategoryRow>,
    /// DLC packs with their item counts, newest first.
    pub dlcs: Vec<(String, usize)>,
}

/// Size classes of the size filter, by the longest side of the bounding box.
pub const SIZES: &[(&str, f32, f32)] = &[
    ("Tiny (under 0.5 m)", 0.0, 0.5),
    ("Small (0.5 – 2 m)", 0.5, 2.0),
    ("Medium (2 – 8 m)", 2.0, 8.0),
    ("Large (8 – 30 m)", 8.0, 30.0),
    ("Huge (over 30 m)", 30.0, f32::MAX),
];

/// What the grid shows.
#[derive(Clone, Default, PartialEq)]
pub struct Filter {
    /// Words of the name (or a hash).
    pub query: String,
    /// Category path prefix.
    pub category: Option<String>,
    /// DLC pack.
    pub dlc: Option<String>,
    /// Index into [`SIZES`].
    pub size: Option<usize>,
    /// Favourites only.
    pub favorites: bool,
}

impl Catalog {
    /// Sort `entries`, count categories and DLC packs.
    fn finish(mut entries: Vec<Entry>, categories: Vec<String>) -> Self {
        entries.sort_by_cached_key(|e| e.name.to_lowercase());
        let mut tree = CatNode::default();
        let mut dlc_counts: BTreeMap<String, usize> = BTreeMap::new();
        for e in &entries {
            *dlc_counts.entry(e.dlc.clone()).or_default() += 1;
            tree.count += 1;
            let mut node = &mut tree;
            for part in categories[e.category].split('/') {
                node = node.children.entry(part.to_string()).or_default();
                node.count += 1;
            }
        }
        let mut category_rows = Vec::new();
        flatten(&tree, 0, "", &mut category_rows);
        let mut dlcs: Vec<(String, usize)> = dlc_counts.into_iter().collect();
        dlcs.sort_by_key(|(p, _)| dlc::sort_key(p));
        Self {
            entries,
            categories,
            category_rows,
            dlcs,
        }
    }

    /// Build the catalog of `kind` and the loader of its pictures (blocking; vehicles and
    /// peds read their meta files).
    pub fn build(kind: Kind, cache: &Arc<GameFileCache>, supports_bc: bool) -> (Self, Loader) {
        match kind {
            Kind::Objects => {
                let c = cache.clone();
                let loader: Loader = Arc::new(move |h| load_archetype(&c, h, supports_bc));
                (Self::objects(cache), loader)
            }
            Kind::Vehicles => Self::vehicles(cache, supports_bc),
            Kind::Peds => Self::peds(cache, supports_bc),
        }
    }

    /// Every archetype (interiors left out: they have no model of their own).
    fn objects(cache: &GameFileCache) -> Self {
        let idx = cache.index();
        let names = JenkIndex::global();
        let mut cats = Categories::default();
        let mut entries = Vec::new();
        for a in idx.archetypes.values() {
            if a.is_mlo() {
                continue;
            }
            let (path, ytyp) = idx
                .ytyps
                .get(&a.ytyp_hash)
                .map(|y| (y.path.clone(), y.name.clone()))
                .unwrap_or_default();
            let name = names.name_or_hex(a.hash);
            let ytyp = if ytyp.is_empty() {
                names.name_or_hex(a.ytyp_hash)
            } else {
                ytyp
            };
            let mut info = vec![
                ("LOD distance", format!("{:.0} m", a.lod_dist())),
                ("Ytyp", ytyp),
            ];
            if a.is_time() {
                info.push(("Time", "shown at some hours only".into()));
            }
            entries.push(Entry {
                hash: a.hash,
                search: name.to_lowercase(),
                name,
                label: None,
                category: cats.id(&category_of(&path)),
                size: Some(a.bb_max() - a.bb_min()),
                dlc: dlc_of(&path),
                info,
            });
        }
        Self::finish(entries, cats.list)
    }

    /// Every vehicle of `vehicles.meta`, by class, with the make and model names of the game's
    /// text; pictures in their first colour combination.
    fn vehicles(cache: &Arc<GameFileCache>, supports_bc: bool) -> (Self, Loader) {
        let (list, _) = list_vehicles(cache);
        let mut cats = Categories::default();
        let mut entries = Vec::new();
        let mut models: HashMap<u32, (String, String)> = HashMap::new();
        for v in &list {
            let label = v.label();
            entries.push(Entry {
                hash: v.hash,
                search: format!(
                    "{} {}",
                    v.init.model_name.to_lowercase(),
                    label.as_deref().unwrap_or("").to_lowercase()
                ),
                name: v.init.model_name.clone(),
                label,
                category: cats.id(&v.class),
                size: None,
                dlc: v.dlc.clone(),
                info: vec![
                    ("Class", v.class.clone()),
                    ("Type", v.vehicle_type()),
                    ("Handling", v.init.handling_id.clone()),
                    ("Textures", v.init.txd_name.clone()),
                    ("Layout", v.init.layout.clone()),
                ],
            });
            models.insert(v.hash, (v.init.model_name.clone(), v.init.txd_name.clone()));
        }
        let mgr = cache.rpf().clone();
        let models = Arc::new(models);
        // colours, kits and texture parents: read when the first picture is made
        let data: Arc<std::sync::OnceLock<vehicles::VehicleCatalog>> = Arc::default();
        let loader: Loader = Arc::new(move |h| {
            let (model, txd) = models.get(&h).ok_or("unknown vehicle")?;
            let cat = data.get_or_init(|| vehicles::load_catalog(&mgr));
            load_vehicle_content(&mgr, cat, model, txd, supports_bc)
        });
        (Self::finish(entries, cats.list), loader)
    }

    /// Every ped of `peds.ymt`, by ped type; pictures with the first drawable of each
    /// component (the Peds window's default look).
    fn peds(cache: &Arc<GameFileCache>, supports_bc: bool) -> (Self, Loader) {
        let (list, _) = list_peds(cache);
        let mut cats = Categories::default();
        let mut entries = Vec::new();
        let mut inits = HashMap::new();
        for p in list {
            let mut info = vec![("Type", p.ped_type.clone())];
            for (k, v) in [
                ("Props", &p.init.props_name),
                ("Movement", &p.init.movement_clip_set),
                ("Relationship", &p.init.relationship_group),
            ] {
                if !v.is_empty() {
                    info.push((k, v.clone()));
                }
            }
            entries.push(Entry {
                hash: p.hash,
                search: p.init.name.to_lowercase(),
                name: p.init.name.clone(),
                label: None,
                category: cats.id(&p.ped_type),
                size: None,
                dlc: p.dlc.clone(),
                info,
            });
            inits.insert(p.hash, p.init);
        }
        let mgr = cache.rpf().clone();
        let inits = Arc::new(inits);
        let loader: Loader = Arc::new(move |h| {
            let init = inits.get(&h).ok_or("unknown ped")?;
            load_ped_content(&mgr, init, supports_bc)
        });
        (Self::finish(entries, cats.list), loader)
    }

    /// Indices of the entries that pass `f` (`favorites`: the favourite hashes).
    pub fn filter(&self, f: &Filter, favorites: &HashSet<u32>) -> Vec<usize> {
        let q = f.query.trim().to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let hash = parse_hash(&q);
        let size = f.size.and_then(|i| SIZES.get(i));
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                f.category.as_deref().is_none_or(|c| {
                    let p = &self.categories[e.category];
                    p == c || p.starts_with(c) && p.as_bytes().get(c.len()) == Some(&b'/')
                })
            })
            .filter(|(_, e)| f.dlc.as_deref().is_none_or(|d| e.dlc == d))
            .filter(|(_, e)| {
                size.is_none_or(|(_, lo, hi)| {
                    e.size.is_some_and(|s| {
                        let m = s.max_element();
                        m >= *lo && m < *hi
                    })
                })
            })
            .filter(|(_, e)| !f.favorites || favorites.contains(&e.hash))
            .filter(|(_, e)| words.iter().all(|w| e.search.contains(w)) || hash == Some(e.hash))
            .map(|(i, _)| i)
            .collect()
    }
}

/// A vehicle as the pictures show it: the Vehicles window's model (wheels, textures) in its
/// first colour combination of `carvariations` (white without one).
pub fn load_vehicle_content(
    mgr: &cw_rpf::RpfManager,
    cat: &vehicles::VehicleCatalog,
    model: &str,
    txd: &str,
    supports_bc: bool,
) -> Result<Content, String> {
    let v = vehicles::load_vehicle(mgr, model, txd, &cat.txd_parents, false, supports_bc)?;
    let paint = cat
        .variations
        .get(&model.to_ascii_lowercase())
        .and_then(|var| var.colors.first())
        .map(|cs| {
            let tint = |i: usize| {
                cs.indices
                    .get(i)
                    .and_then(|c| cat.colors.get(*c as usize))
                    .map(vehicles::colour_tint)
                    .unwrap_or([1.0; 4])
            };
            Paint {
                body: tint(0),
                wheel: tint(3),
            }
        })
        .unwrap_or_default();
    Ok(Content::Parts(v.parts, paint))
}

/// A ped as the pictures show it: the first drawable of each component (the Peds window's
/// default look).
pub fn load_ped_content(
    mgr: &cw_rpf::RpfManager,
    init: &cw_formats::peds::PedInitData,
    supports_bc: bool,
) -> Result<Content, String> {
    let mut l = peds::load_ped(mgr, init, supports_bc);
    if l.defaults.is_empty() {
        return Err(l
            .errors
            .first()
            .cloned()
            .unwrap_or_else(|| "no components".into()));
    }
    let parts = l.defaults.drain(..).map(|(_, _, p)| p).collect();
    Ok(Content::Parts(parts, Paint::default()))
}

/// Category ids by path.
#[derive(Default)]
struct Categories {
    ids: HashMap<String, usize>,
    list: Vec<String>,
}

impl Categories {
    fn id(&mut self, path: &str) -> usize {
        if let Some(&i) = self.ids.get(path) {
            return i;
        }
        self.list.push(path.to_string());
        self.ids.insert(path.to_string(), self.list.len() - 1);
        self.list.len() - 1
    }
}

fn flatten(node: &CatNode, depth: usize, path: &str, out: &mut Vec<CategoryRow>) {
    for (name, child) in &node.children {
        let p = if path.is_empty() {
            name.clone()
        } else {
            format!("{path}/{name}")
        };
        out.push((depth, name.clone(), p.clone(), child.count));
        flatten(child, depth + 1, &p, out);
    }
}

/// A hash typed into the search box: `0x...`, 8 hex digits or a (signed) decimal number.
pub fn parse_hash(s: &str) -> Option<u32> {
    if let Some(h) = s.strip_prefix("0x") {
        return u32::from_str_radix(h, 16).ok();
    }
    if s.len() == 8 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        return u32::from_str_radix(s, 16).ok();
    }
    s.parse::<u32>()
        .ok()
        .or_else(|| s.parse::<i32>().ok().map(|v| v as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_parse_in_the_notations_people_paste() {
        assert_eq!(parse_hash("0xb17cce7e"), Some(0xB17C_CE7E));
        assert_eq!(parse_hash("b17cce7e"), Some(0xB17C_CE7E));
        assert_eq!(parse_hash("-1317220738"), Some(0xB17C_CE7E));
        assert_eq!(parse_hash("prop"), None);
    }
}
