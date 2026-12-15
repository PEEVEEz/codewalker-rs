//! Vehicles window (`VehicleForm`): vehicle list from every `vehicles.meta` of the game,
//! `<model>.yft` / `<model>_hi.yft` with `<txd>.ytd` and the shared `vehshare` dictionaries,
//! paint colours (carcols palette -> tint), mod kits (`<model>_mods.rpf` parts), custom wheels,
//! extras, LOD selection and an info panel with the `vehicles.meta` data.
//!
//! Liveries (`liveryNames` of the mod kits of `carvariations`): a livery is a texture swap. The
//! paint shaders of the model sample one of the numbered textures of the vehicle's own `.ytd`
//! (`bati_sign_1` .. `bati_sign_4`); livery `i` shows variant `i` of that group
//! ([`LiveryGroup`]). Choosing a livery reloads the fragment drawables with the swapped texture.
//!
//! The fragment children (doors, bonnet, wheels, extras) are placed at the bind pose matrix of
//! their bone, the main drawable at the origin.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_core::joaat_lower;
use cw_formats::carcols::{
    CarColsFile, CarModColsFile, CarVariationsFile, VehicleKit, VehicleModelColor,
    VehicleVariation, VehicleWheel,
};
use cw_formats::vehicles::{VehicleInitData, VehiclesFile};
use cw_formats::vehicles_util::name_hash;
use cw_render::{Aabb, CameraMode, Renderer, Scene, Shading, Viewport3d, egui};
use cw_resource::frag::FragDrawableSource;
use cw_resource::texture::TextureDictionary;
use cw_rpf::RpfManager;
use glam::{Mat4, Vec3};

use super::gamedata::{Part, best_entry, entries_named, entry_xml, frame, load_model, ytd_named};
use super::{OpenCtx, Pending, ViewCtx, Viewer};
use crate::convert::{
    ModelFile, TextureCtx, TextureSet, convert_drawable, texture_input, texture_key,
};

/// `VWT_*` wheel type names in the order of the `Wheels` lists of `carcols.ymt`.
pub const WHEEL_TYPES: [&str; 13] = [
    "VWT_SPORT",
    "VWT_MUSCLE",
    "VWT_LOWRIDER",
    "VWT_SUV",
    "VWT_OFFROAD",
    "VWT_TUNER",
    "VWT_BIKE",
    "VWT_HIEND",
    "VWT_SUPERMOD1",
    "VWT_SUPERMOD2",
    "VWT_SUPERMOD3",
    "VWT_SUPERMOD4",
    "VWT_SUPERMOD5",
];

/// All vehicle data of the game (`GameFileCache.InitVehicles`).
#[derive(Default)]
pub struct VehicleCatalog {
    /// Vehicles sorted by model name.
    pub vehicles: Vec<VehicleInitData>,
    /// Texture dictionary parents (child -> parent).
    pub txd_parents: HashMap<String, String>,
    /// Colour palette (`carcols.ymt` `Colors`).
    pub colors: Vec<VehicleModelColor>,
    /// Mod kits by hash of the lowercase kit name.
    pub kits: HashMap<u32, VehicleKit>,
    /// Wheels per wheel type.
    pub wheels: Vec<Vec<VehicleWheel>>,
    /// Colour combinations / kits per vehicle (lowercase model name).
    pub variations: HashMap<String, VehicleVariation>,
    /// Mod shop colour lists.
    pub mod_colors: CarModColsFile,
    /// Files read (vehicles.meta, carcols, carmodcols, carvariations).
    pub files: [usize; 4],
    /// Errors.
    pub errors: Vec<String>,
}

/// Read the vehicle data of all archives (DLC entries override the base ones).
pub fn load_catalog(mgr: &RpfManager) -> VehicleCatalog {
    let mut c = VehicleCatalog::default();
    let mut by_name: HashMap<String, VehicleInitData> = HashMap::new();
    for e in entries_named(mgr, "vehicles.meta") {
        match entry_xml(&e).and_then(|x| VehiclesFile::from_xml(&x).map_err(|e| e.to_string())) {
            Ok(f) => {
                c.files[0] += 1;
                for d in f.init_datas {
                    by_name.insert(d.model_name.to_ascii_lowercase(), d);
                }
                for (k, v) in f.txd_relationships {
                    c.txd_parents
                        .insert(k.to_ascii_lowercase(), v.to_ascii_lowercase());
                }
            }
            Err(err) => c.errors.push(err),
        }
    }
    c.vehicles = by_name.into_values().collect();
    c.vehicles
        .sort_by_key(|v| v.model_name.to_ascii_lowercase());

    for n in ["carcols.ymt", "carcols.meta"] {
        for e in entries_named(mgr, n) {
            match entry_xml(&e).and_then(|x| CarColsFile::from_xml(&x).map_err(|e| e.to_string())) {
                Ok(f) => {
                    c.files[1] += 1;
                    if !f.colors.is_empty() {
                        c.colors = f.colors;
                    }
                    for k in f.kits {
                        c.kits.insert(name_hash(&k.kit_name), k);
                    }
                    for (i, w) in f.wheels.into_iter().enumerate() {
                        if c.wheels.len() <= i {
                            c.wheels.resize(i + 1, Vec::new());
                        }
                        for x in w {
                            if !c.wheels[i].iter().any(|y| y.wheel_name == x.wheel_name) {
                                c.wheels[i].push(x);
                            }
                        }
                    }
                }
                Err(err) => c.errors.push(err),
            }
        }
    }
    for e in entries_named(mgr, "carmodcols.ymt") {
        match entry_xml(&e).and_then(|x| CarModColsFile::from_xml(&x).map_err(|e| e.to_string())) {
            Ok(f) => {
                c.files[2] += 1;
                for k in &f.kits {
                    c.kits.insert(name_hash(&k.kit_name), k.clone());
                }
                if !f.metallic.is_empty() {
                    c.mod_colors = f;
                }
            }
            Err(err) => c.errors.push(err),
        }
    }
    for n in ["carvariations.ymt", "carvariations.meta"] {
        for e in entries_named(mgr, n) {
            match entry_xml(&e)
                .and_then(|x| CarVariationsFile::from_xml(&x).map_err(|e| e.to_string()))
            {
                Ok(f) => {
                    c.files[3] += 1;
                    for v in f.variation_data {
                        c.variations.insert(v.model_name.to_ascii_lowercase(), v);
                    }
                }
                Err(err) => c.errors.push(err),
            }
        }
    }
    c
}

/// A loaded vehicle.
pub struct LoadedVehicle {
    /// Model name.
    pub name: String,
    /// Fragment parts: the main drawable and its children (tag `bone:<name>`).
    pub parts: Vec<Part>,
    /// Bone name -> bind pose matrix of the vehicle skeleton.
    pub bones: HashMap<String, Mat4>,
    /// Texture summary line.
    pub texture_summary: String,
    /// Missing texture names.
    pub missing_textures: Vec<String>,
    /// The yft used.
    pub yft_path: String,
    /// Skeleton bone lines.
    pub skeleton_lines: Vec<(Vec3, Vec3)>,
    /// Wheel radius hints: wheel bones present.
    pub wheel_bones: Vec<String>,
    /// Texture groups a livery swaps (see [`LiveryGroup`]).
    pub liveries: Vec<LiveryGroup>,
    /// Livery index applied while loading.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub livery: Option<usize>,
}

/// The numbered textures `<prefix><n>` of a vehicle's own texture dictionary of which a paint
/// shader samples one as its diffuse map: the livery with index `i` uses `variants[i]`.
#[derive(Clone, Debug, Default)]
pub struct LiveryGroup {
    /// Texture name without the number (`bati_sign_`).
    pub prefix: String,
    /// Texture names ordered by their number.
    pub variants: Vec<String>,
}

/// Split a trailing number of one or two digits off a texture name.
fn split_number(name: &str) -> Option<(&str, u32)> {
    let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 2 || digits == name.len() {
        return None;
    }
    let (prefix, n) = name.split_at(name.len() - digits);
    Some((prefix, n.parse().ok()?))
}

/// Hashes of every texture a geometry's shader references.
fn shader_texture_hashes(sh: &cw_resource::shader::ShaderFx) -> Vec<u32> {
    sh.parameters_list
        .textures()
        .map(|(_, t)| {
            if t.name.is_empty() {
                t.name_hash.0
            } else {
                joaat_lower(&t.name)
            }
        })
        .collect()
}

/// Livery texture groups of the converted parts: diffuse textures with numbered siblings in the
/// vehicle's own dictionaries `own`.
pub fn find_liveries(own: &[Arc<TextureDictionary>], parts: &[Part]) -> Vec<LiveryGroup> {
    let used: HashSet<u32> = parts
        .iter()
        .flat_map(|p| p.conv.lods.iter().flatten())
        .flat_map(|m| &m.geometries)
        .filter_map(|g| g.shader.as_ref())
        .flat_map(shader_texture_hashes)
        .collect();
    let named: Vec<(String, u32)> = own
        .iter()
        .flat_map(|d| d.textures.iter())
        .map(|t| {
            let n = t.name.to_ascii_lowercase();
            let h = joaat_lower(&n);
            (n, h)
        })
        .collect();
    let mut groups: Vec<LiveryGroup> = Vec::new();
    for (name, h) in &named {
        if !used.contains(h) {
            continue;
        }
        let Some((prefix, _)) = split_number(name) else {
            continue;
        };
        if groups.iter().any(|g| g.prefix == prefix) {
            continue;
        }
        let mut variants: Vec<(u32, String)> = named
            .iter()
            .filter_map(|(tn, _)| {
                let (p, n) = split_number(tn)?;
                (p == prefix).then(|| (n, tn.clone()))
            })
            .collect();
        variants.sort();
        variants.dedup();
        if variants.len() >= 2 {
            groups.push(LiveryGroup {
                prefix: prefix.to_string(),
                variants: variants.into_iter().map(|v| v.1).collect(),
            });
        }
    }
    groups
}

/// Swap the diffuse texture of every geometry that uses a texture of a livery group for the
/// variant `index` of the group.
pub fn apply_livery(
    parts: &mut [Part],
    set: &TextureSet,
    groups: &[LiveryGroup],
    index: usize,
    supports_bc: bool,
) {
    for grp in groups {
        let Some(vname) = grp.variants.get(index) else {
            continue;
        };
        let h = joaat_lower(vname);
        let Some((dh, tex)) = set.find(vname, h) else {
            continue;
        };
        let th = if tex.name_hash != 0 { tex.name_hash } else { h };
        let Ok(input) = texture_input(tex, Some(texture_key(dh, th)), supports_bc) else {
            continue;
        };
        for g in parts
            .iter_mut()
            .flat_map(|p| p.conv.lods.iter_mut().flatten())
            .flat_map(|m| m.geometries.iter_mut())
        {
            let uses = g.shader.as_ref().is_some_and(|sh| {
                shader_texture_hashes(sh)
                    .iter()
                    .any(|h| grp.variants.iter().any(|v| joaat_lower(v) == *h))
            });
            if uses && !g.mesh.positions.is_empty() {
                // vehicle_paint*: the livery is its own sampler layer over the paint colour
                let paint = g
                    .shader
                    .as_ref()
                    .is_some_and(|sh| crate::convert::shader_name(sh).starts_with("vehicle_paint"));
                if paint {
                    cw_render::materials::set_livery_layer(&mut g.mesh.material, input.clone());
                } else {
                    g.mesh.material.diffuse = Some(input.clone());
                }
            }
        }
    }
}

/// Load `<model>(_hi).yft` with its textures (`Vehicle.Init`). `txd` is the texture dictionary
/// name (`txdName`), `parents` the `txdRelationships` map. Blocking.
pub fn load_vehicle(
    mgr: &RpfManager,
    model: &str,
    txd: &str,
    parents: &HashMap<String, String>,
    hd: bool,
    supports_bc: bool,
) -> Result<LoadedVehicle, String> {
    load_vehicle_livery(mgr, model, txd, parents, hd, supports_bc, None)
}

/// [`load_vehicle`] with a livery (`Some(i)`: variant `i` of every [`LiveryGroup`]).
pub fn load_vehicle_livery(
    mgr: &RpfManager,
    model: &str,
    txd: &str,
    parents: &HashMap<String, String>,
    hd: bool,
    supports_bc: bool,
    livery: Option<usize>,
) -> Result<LoadedVehicle, String> {
    let lname = model.to_ascii_lowercase();
    let entry = if hd {
        best_entry(mgr, &format!("{lname}_hi.yft"))
            .or_else(|| best_entry(mgr, &format!("{lname}.yft")))
    } else {
        best_entry(mgr, &format!("{lname}.yft"))
            .or_else(|| best_entry(mgr, &format!("{lname}_hi.yft")))
    }
    .ok_or_else(|| format!("{model}: no yft found"))?;
    let m = load_model(&entry)?;
    let ModelFile::Yft(frag) = &m else {
        return Err(format!("{}: not a fragment", entry.path()));
    };
    let mut set = TextureSet::default();
    for (i, d) in m.embedded_textures().into_iter().enumerate() {
        set.add(joaat_lower(&format!("{lname}.embedded{i}")), d.clone());
    }
    // <txd>.ytd then its parents (vehshare...), always vehshare last
    let mut chain: Vec<String> = Vec::new();
    let mut cur = if txd.is_empty() {
        lname.clone()
    } else {
        txd.to_ascii_lowercase()
    };
    for _ in 0..8 {
        if chain.contains(&cur) {
            break;
        }
        chain.push(cur.clone());
        match parents.get(&cur) {
            Some(p) => cur = p.clone(),
            None => break,
        }
    }
    if lname != chain[0] {
        chain.push(lname.clone());
    }
    if !chain.iter().any(|c| c == "vehshare") {
        chain.push("vehshare".into());
    }
    let mut own_dicts: Vec<Arc<TextureDictionary>> = Vec::new();
    for (ci, c) in chain.iter().enumerate() {
        if let Some((h, d)) = ytd_named(mgr, &format!("{c}.ytd")) {
            if ci == 0 || *c == lname {
                own_dicts.push(d.clone());
            }
            set.add(h, d);
        }
    }

    let skeleton = frag
        .parent_drawable()
        .and_then(|d| d.base.skeleton.as_ref());
    let mats = skeleton.map(|s| s.bind_pose_matrices()).unwrap_or_default();
    let mut bones = HashMap::new();
    let mut skeleton_lines = Vec::new();
    if let Some(sk) = skeleton {
        for (i, b) in sk.bones.iter().enumerate() {
            if let Some(mm) = mats.get(i) {
                bones.insert(b.name.to_ascii_lowercase(), *mm);
            }
            if let Some(p) = sk.parent_of(i)
                && p < mats.len()
                && i < mats.len()
            {
                skeleton_lines.push((mats[p].w_axis.truncate(), mats[i].w_axis.truncate()));
            }
        }
    }
    let bone_by_tag = |tag: u16| -> Option<(String, Mat4)> {
        let sk = skeleton?;
        let i = sk.bone_index_by_tag(tag)?;
        Some((sk.bones.get(i)?.name.to_ascii_lowercase(), *mats.get(i)?))
    };

    let mut tex = TextureCtx {
        set: &set,
        supports_bc,
        emitted: Default::default(),
        sources: Default::default(),
        known: None,
    };
    let mut parts = Vec::new();
    let mut wheel_bones = Vec::new();
    for (src, dr) in frag.all_drawables() {
        let (name, tag, xf) = match src {
            FragDrawableSource::Main | FragDrawableSource::Cloth | FragDrawableSource::Array(_) => {
                (
                    crate::convert::frag_label(src),
                    "main".to_string(),
                    Mat4::IDENTITY,
                )
            }
            FragDrawableSource::Child { lod, child, slot } => {
                if lod != 1 || slot != 1 {
                    continue;
                }
                let Some(c) = frag
                    .physics_lod_group
                    .as_ref()
                    .and_then(|g| g.physics_lod1.as_ref())
                    .and_then(|l| l.children.get(child))
                else {
                    continue;
                };
                let (bn, mm) = bone_by_tag(c.bone_tag)
                    .unwrap_or_else(|| (format!("tag{}", c.bone_tag), Mat4::IDENTITY));
                if bn.starts_with("wheel_") {
                    wheel_bones.push(bn.clone());
                }
                (bn.to_string(), format!("bone:{bn}"), mm)
            }
        };
        let shader_for = |g: &cw_resource::drawable::DrawableGeometry| frag.shader_for(dr, g);
        let conv = convert_drawable(&name, &dr.base, &shader_for, &mut tex, None);
        if conv.lods.iter().all(|l| l.is_empty()) {
            continue;
        }
        parts.push(Part::new(name, tag, conv, xf));
    }
    let liveries = find_liveries(&own_dicts, &parts);
    if let Some(i) = livery {
        apply_livery(&mut parts, &set, &liveries, i, supports_bc);
    }
    let mut missing: Vec<String> = parts
        .iter()
        .flat_map(|p| p.conv.lods.iter().flatten())
        .flat_map(|m| &m.geometries)
        .flat_map(|g| &g.info.textures)
        .filter(|(_, _, found)| !found)
        .map(|(_, t, _)| t.clone())
        .collect();
    missing.sort();
    missing.dedup();
    Ok(LoadedVehicle {
        liveries,
        livery,
        name: model.to_string(),
        texture_summary: format!(
            "{} dictionaries ({}), {} textures, {} missing",
            set.dicts.len(),
            chain.join(", "),
            set.texture_count(),
            missing.len()
        ),
        missing_textures: missing,
        yft_path: entry.path().to_string(),
        parts,
        bones,
        skeleton_lines,
        wheel_bones,
    })
}

/// Load a mod / wheel model by name from the `vehiclemods` archives: `<name>.yft` or `.ydr`.
/// Textures: the model's own, the vehicle's and `vehshare`.
pub fn load_mod_part(
    mgr: &RpfManager,
    name: &str,
    base_textures: &[String],
    supports_bc: bool,
) -> Result<Part, String> {
    let h = if let Some(x) = name.strip_prefix("hash_") {
        u32::from_str_radix(x, 16).unwrap_or(0)
    } else {
        joaat_lower(name)
    };
    let entry = mgr
        .entries_by_short_name_hash(h)
        .into_iter()
        .rfind(|e| {
            let n = &e.entry().name_lower;
            n.ends_with(".yft") || n.ends_with(".ydr")
        })
        .ok_or_else(|| format!("{name}: mod model not found"))?;
    let m = load_model(&entry)?;
    let mut set = TextureSet::default();
    for (i, d) in m.embedded_textures().into_iter().enumerate() {
        set.add(joaat_lower(&format!("{name}.embedded{i}")), d.clone());
    }
    for t in base_textures {
        if let Some((hh, d)) = ytd_named(mgr, &format!("{t}.ytd")) {
            set.add(hh, d);
        }
    }
    let mut tex = TextureCtx {
        set: &set,
        supports_bc,
        emitted: Default::default(),
        sources: Default::default(),
        known: None,
    };
    let sources = m.sources(name, false);
    let s = sources
        .first()
        .ok_or_else(|| format!("{name}: no drawable"))?;
    let shader_for = |g: &cw_resource::drawable::DrawableGeometry| s.shader_for(g);
    let conv = convert_drawable(name, s.base, &shader_for, &mut tex, None);
    Ok(Part::new(name, "mod", conv, Mat4::IDENTITY))
}

fn srgb_to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Tint multiplier for a palette colour.
pub fn colour_tint(c: &VehicleModelColor) -> [f32; 4] {
    let [r, g, b, _] = c.rgba();
    [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b), 1.0]
}

struct ModEntry {
    #[allow(dead_code)] // kept for parity/state; not read yet
    kit: String,
    label: String,
    mod_type: String,
    model: String,
    bone: String,
    turn_off_bones: Vec<String>,
    enabled: bool,
    loading: bool,
    part: Option<Part>,
}

struct VehicleState {
    init: VehicleInitData,
    data: LoadedVehicle,
    variation: Option<VehicleVariation>,
    kit_names: Vec<String>,
    mods: Vec<ModEntry>,
    wheel_sel: Option<usize>,
    wheel_parts: Vec<Part>,
    wheel_loading: bool,
    extras: Vec<(String, bool)>,
}

/// The Vehicles window.
pub struct VehiclesViewer {
    ocx: OpenCtx,
    catalog: Option<Arc<VehicleCatalog>>,
    catalog_job: Option<Pending<VehicleCatalog>>,
    filter: String,
    selected: String,
    hd: bool,
    load: Option<Pending<LoadedVehicle>>,
    mod_jobs: Vec<(usize, Pending<Part>)>,
    livery_job: Option<Pending<LoadedVehicle>>,
    wheel_jobs: Vec<Pending<Vec<Part>>>,
    state: Option<VehicleState>,
    lod: usize,
    colour_set: usize,
    body: u8,
    specular: u8,
    pearl: u8,
    wheel_colour: u8,
    livery: usize,
    viewport: Viewport3d,
    scene: Scene,
    framed: bool,
    show_skeleton: bool,
    pending: Option<String>,
}

impl VehiclesViewer {
    /// Create the window and read the vehicle catalog in the background.
    pub fn new(ctx: &egui::Context, ocx: &OpenCtx) -> Self {
        let catalog_job = ocx
            .manager
            .clone()
            .map(|m| Pending::spawn(ctx, "reading vehicles", move || Ok(load_catalog(&m))));
        Self {
            ocx: ocx.clone(),
            catalog: None,
            catalog_job,
            filter: String::new(),
            selected: String::new(),
            hd: true,
            load: None,
            mod_jobs: Vec::new(),
            livery_job: None,
            wheel_jobs: Vec::new(),
            state: None,
            lod: 0,
            colour_set: 0,
            body: 0,
            specular: 0,
            pearl: 0,
            wheel_colour: 0,
            livery: 0,
            viewport: Viewport3d::orbit(),
            scene: Scene::default(),
            framed: false,
            show_skeleton: false,
            pending: Some("adder".into()),
        }
    }

    /// Select a vehicle by model name.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn select_vehicle(&mut self, name: &str) {
        self.pending = Some(name.to_string());
    }

    fn start_load(&mut self, ctx: &egui::Context, name: &str) {
        let (Some(cat), Some(mgr)) = (self.catalog.clone(), self.ocx.manager.clone()) else {
            return;
        };
        let Some(init) = cat
            .vehicles
            .iter()
            .find(|v| v.model_name.eq_ignore_ascii_case(name))
            .cloned()
        else {
            return;
        };
        self.selected = init.model_name.clone();
        let hd = self.hd;
        let bc = self.ocx.supports_bc;
        self.mod_jobs.clear();
        self.wheel_jobs.clear();
        self.livery_job = None;
        self.load = Some(Pending::spawn(ctx, format!("loading {name}"), move || {
            load_vehicle(
                &mgr,
                &init.model_name,
                &init.txd_name,
                &cat.txd_parents,
                hd,
                bc,
            )
        }));
    }

    fn free_state(&mut self, renderer: Option<&mut Renderer>) {
        if let (Some(r), Some(st)) = (renderer, self.state.as_mut()) {
            for p in st.data.parts.iter_mut() {
                p.free(r);
            }
            for m in st.mods.iter_mut() {
                if let Some(p) = m.part.as_mut() {
                    p.free(r);
                }
            }
            for p in st.wheel_parts.iter_mut() {
                p.free(r);
            }
        }
        self.state = None;
    }

    fn apply_colour_set(&mut self) {
        let Some(st) = &self.state else { return };
        if let Some(v) = &st.variation
            && let Some(cs) = v.colors.get(self.colour_set)
        {
            let g = |i: usize| cs.indices.get(i).copied().unwrap_or(0);
            self.body = g(0);
            self.specular = g(1);
            self.pearl = g(2);
            self.wheel_colour = g(3);
        }
    }

    fn setup_state(&mut self, cat: &VehicleCatalog, data: LoadedVehicle) {
        let init = cat
            .vehicles
            .iter()
            .find(|v| v.model_name.eq_ignore_ascii_case(&data.name))
            .cloned()
            .unwrap_or_default();
        let variation = cat
            .variations
            .get(&init.model_name.to_ascii_lowercase())
            .cloned();
        let mut kit_names = Vec::new();
        let mut mods = Vec::new();
        if let Some(v) = &variation {
            for k in &v.kits {
                if let Some(kit) = cat.kits.get(&name_hash(k)) {
                    kit_names.push(kit_label(kit, k));
                    for vm in &kit.visible_mods {
                        mods.push(ModEntry {
                            kit: kit.kit_name.clone(),
                            label: format!("{} ({})", vm.model_name, vm.mod_shop_label),
                            mod_type: vm.mod_type.clone(),
                            model: vm.model_name.clone(),
                            bone: vm.bone.clone(),
                            turn_off_bones: vm.turn_off_bones.clone(),
                            enabled: false,
                            loading: false,
                            part: None,
                        });
                    }
                } else {
                    kit_names.push(format!("{k} (kit not found)"));
                }
            }
        }
        let mut extras: Vec<(String, bool)> = data
            .parts
            .iter()
            .filter_map(|p| p.tag.strip_prefix("bone:"))
            .filter(|b| b.starts_with("extra_"))
            .map(|b| (b.to_string(), true))
            .collect();
        extras.sort();
        extras.dedup();
        let wt = WHEEL_TYPES
            .iter()
            .position(|w| w.eq_ignore_ascii_case(&init.wheel_type));
        self.colour_set = 0;
        self.livery = 0;
        let st = VehicleState {
            init,
            data,
            variation,
            kit_names,
            mods,
            wheel_sel: None,
            wheel_parts: Vec::new(),
            wheel_loading: false,
            extras,
        };
        let _ = wt;
        self.state = Some(st);
        self.apply_colour_set();
    }

    fn poll(&mut self, ctx: &egui::Context, cx: &mut ViewCtx<'_>) {
        if let Some(j) = &mut self.catalog_job
            && let Some(r) = j.poll()
        {
            self.catalog_job = None;
            match r {
                Ok(c) => {
                    for e in c.errors.iter().take(10) {
                        cx.toasts.error(e.clone());
                    }
                    cx.toasts.info(format!(
                        "{} vehicles, {} colours, {} kits, {} variations",
                        c.vehicles.len(),
                        c.colors.len(),
                        c.kits.len(),
                        c.variations.len()
                    ));
                    self.catalog = Some(Arc::new(c));
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        if self.catalog.is_some()
            && let Some(n) = self.pending.take()
        {
            self.start_load(ctx, &n);
        }
        if let Some(j) = &mut self.load
            && let Some(r) = j.poll()
        {
            self.load = None;
            match r {
                Ok(d) => {
                    self.free_state(cx.renderer.as_deref_mut());
                    if let Some(cat) = self.catalog.clone() {
                        self.setup_state(&cat, d);
                    }
                    self.framed = false;
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        if let Some(j) = &mut self.livery_job
            && let Some(r) = j.poll()
        {
            self.livery_job = None;
            match r {
                Ok(mut d) => {
                    if let Some(st) = self.state.as_mut() {
                        if let Some(rd) = cx.renderer.as_deref_mut() {
                            for p in st.data.parts.iter_mut() {
                                p.free(rd);
                            }
                        }
                        for p in d.parts.iter_mut() {
                            p.set_lod(self.lod);
                            p.visible = st
                                .data
                                .parts
                                .iter()
                                .find(|o| o.name == p.name && o.tag == p.tag)
                                .is_none_or(|o| o.visible);
                        }
                        st.data = d;
                    }
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        let mut done = Vec::new();
        for (i, (mi, j)) in self.mod_jobs.iter_mut().enumerate() {
            if let Some(r) = j.poll() {
                done.push((i, *mi, r));
            }
        }
        for (i, mi, r) in done.into_iter().rev() {
            self.mod_jobs.remove(i);
            if let Some(st) = self.state.as_mut()
                && let Some(m) = st.mods.get_mut(mi)
            {
                m.loading = false;
                match r {
                    Ok(p) => m.part = Some(p),
                    Err(e) => {
                        m.enabled = false;
                        cx.toasts.error(e);
                    }
                }
            }
        }
        let mut finished = Vec::new();
        for (i, j) in self.wheel_jobs.iter_mut().enumerate() {
            if let Some(r) = j.poll() {
                finished.push((i, r));
            }
        }
        for (i, r) in finished.into_iter().rev() {
            self.wheel_jobs.remove(i);
            if let Some(st) = self.state.as_mut() {
                match r {
                    Ok(parts) => {
                        if let Some(rd) = cx.renderer.as_deref_mut() {
                            for p in st.wheel_parts.iter_mut() {
                                p.free(rd);
                            }
                        }
                        st.wheel_parts = parts;
                    }
                    Err(e) => cx.toasts.error(e),
                }
                st.wheel_loading = !self.wheel_jobs.is_empty();
            }
        }
    }

    /// Reload the fragment drawables with the textures of the chosen livery.
    fn set_livery(&mut self, ctx: &egui::Context) {
        let (Some(st), Some(cat), Some(mgr)) = (
            self.state.as_ref(),
            self.catalog.clone(),
            self.ocx.manager.clone(),
        ) else {
            return;
        };
        let init = st.init.clone();
        let (hd, bc, livery) = (self.hd, self.ocx.supports_bc, self.livery);
        self.livery_job = Some(Pending::spawn(ctx, "loading livery", move || {
            load_vehicle_livery(
                &mgr,
                &init.model_name,
                &init.txd_name,
                &cat.txd_parents,
                hd,
                bc,
                Some(livery),
            )
        }));
    }

    fn enable_mod(&mut self, ctx: &egui::Context, idx: usize, on: bool) {
        let (Some(st), Some(mgr)) = (self.state.as_mut(), self.ocx.manager.clone()) else {
            return;
        };
        let bc = self.ocx.supports_bc;
        let txd = st.init.txd_name.clone();
        let model = st.init.model_name.to_ascii_lowercase();
        let Some(m) = st.mods.get_mut(idx) else {
            return;
        };
        m.enabled = on;
        if on && m.part.is_none() && !m.loading {
            m.loading = true;
            let name = m.model.clone();
            self.mod_jobs.push((
                idx,
                Pending::spawn(ctx, "loading mod", move || {
                    load_mod_part(&mgr, &name, &[txd, model, "vehshare".into()], bc)
                }),
            ));
        }
    }

    fn set_wheel(&mut self, ctx: &egui::Context, cat: &VehicleCatalog, sel: Option<usize>) {
        let (Some(st), Some(mgr)) = (self.state.as_mut(), self.ocx.manager.clone()) else {
            return;
        };
        st.wheel_sel = sel;
        st.wheel_parts.clear();
        let Some(i) = sel else { return };
        let wt = WHEEL_TYPES
            .iter()
            .position(|w| w.eq_ignore_ascii_case(&st.init.wheel_type))
            .unwrap_or(0);
        let Some(w) = cat.wheels.get(wt).and_then(|l| l.get(i)).cloned() else {
            return;
        };
        let bc = self.ocx.supports_bc;
        let txd = vec![st.init.txd_name.clone(), "vehshare".to_string()];
        let bones: Vec<(String, Mat4)> = st
            .data
            .wheel_bones
            .iter()
            .filter_map(|b| st.data.bones.get(b).map(|m| (b.clone(), *m)))
            .collect();
        let name = w.wheel_name.clone();
        st.wheel_loading = true;
        self.wheel_jobs.clear();
        self.wheel_jobs
            .push(Pending::spawn(ctx, "loading wheel", move || {
                let mut parts = Vec::new();
                for (b, m) in bones {
                    let mut p = load_mod_part(&mgr, &name, &txd, bc)?;
                    p.transform = m;
                    p.tag = format!("wheel:{b}");
                    parts.push(p);
                }
                Ok(parts)
            }));
    }

    fn side_panel(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ctx = ui.ctx().clone();
        super::panel_scroll(ui, "vehicles_side_scroll", |ui| {
            ui.heading("Vehicles");
            if self.catalog.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading vehicles...");
                });
            }
            ui.label("Vehicle model:");
            ui.text_edit_singleline(&mut self.filter);
            let mut clicked = None;
            if let Some(cat) = &self.catalog {
                let f = self.filter.to_ascii_lowercase();
                let list: Vec<&VehicleInitData> = cat
                    .vehicles
                    .iter()
                    .filter(|v| f.is_empty() || v.model_name.to_ascii_lowercase().contains(&f))
                    .collect();
                egui::ScrollArea::vertical()
                    .id_salt("vehlist")
                    .max_height(180.0)
                    .show_rows(ui, 18.0, list.len(), |ui, range| {
                        for v in &list[range] {
                            if ui
                                .selectable_label(
                                    v.model_name.eq_ignore_ascii_case(&self.selected),
                                    &v.model_name,
                                )
                                .clicked()
                            {
                                clicked = Some(v.model_name.clone());
                            }
                        }
                    });
                ui.label(format!(
                    "{} vehicles ({} shown)",
                    cat.vehicles.len(),
                    list.len()
                ));
            }
            let hd_before = self.hd;
            ui.checkbox(&mut self.hd, "High detail (_hi)");
            if let Some(n) = clicked {
                self.start_load(&ctx, &n);
            } else if hd_before != self.hd && !self.selected.is_empty() {
                let n = self.selected.clone();
                self.start_load(&ctx, &n);
            }
            if self.load.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading vehicle...");
                });
            }
            ui.separator();
            let cat = self.catalog.clone();
            let mut lod_changed = false;
            let mut colour_changed = false;
            let mut livery_changed = false;
            let mut mod_toggle: Vec<(usize, bool)> = Vec::new();
            let mut wheel_pick: Option<Option<usize>> = None;
            if let (Some(st), Some(cat)) = (self.state.as_mut(), cat.as_ref()) {
                ui.label(format!("{} ({})", st.init.model_name, st.data.yft_path));
                ui.label(&st.data.texture_summary);
                if !st.data.missing_textures.is_empty() {
                    ui.collapsing("Missing textures", |ui| {
                        for t in &st.data.missing_textures {
                            ui.colored_label(egui::Color32::LIGHT_RED, t);
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("LOD:");
                    for (i, n) in ["High", "Med", "Low", "VLow"].iter().enumerate() {
                        if ui.selectable_value(&mut self.lod, i, *n).changed() {
                            lod_changed = true;
                        }
                    }
                });
                // paint
                ui.collapsing("Paint", |ui| {
                    if let Some(v) = &st.variation {
                        let n = v.colors.len();
                        ui.horizontal(|ui| {
                            ui.label("Colour set:");
                            let mut cs = self.colour_set;
                            egui::ComboBox::from_id_salt("colset")
                                .selected_text(format!("{} / {n}", cs + 1))
                                .show_ui(ui, |ui| {
                                    for (i, set) in v.colors.iter().enumerate().take(n) {
                                        let label = describe_set(cat, &set.indices);
                                        ui.selectable_value(
                                            &mut cs,
                                            i,
                                            format!("{}: {label}", i + 1),
                                        );
                                    }
                                });
                            if cs != self.colour_set {
                                self.colour_set = cs;
                                colour_changed = true;
                            }
                        });
                    } else {
                        ui.label("(no carvariations entry)");
                    }
                    for (label, val) in [
                        ("Body", &mut self.body),
                        ("Specular", &mut self.specular),
                        ("Pearl", &mut self.pearl),
                        ("Wheels", &mut self.wheel_colour),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(format!("{label}:"));
                            let cur = cat.colors.get(*val as usize);
                            let text = cur
                                .map(|c| format!("{} {}", val, c.color_name.trim()))
                                .unwrap_or_else(|| val.to_string());
                            if let Some(c) = cur {
                                let [r, g, b, _] = c.rgba();
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(14.0, 14.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    rect,
                                    2.0,
                                    egui::Color32::from_rgb(r, g, b),
                                );
                            }
                            egui::ComboBox::from_id_salt(("pal", label))
                                .selected_text(text)
                                .height(300.0)
                                .show_ui(ui, |ui| {
                                    egui::ScrollArea::vertical()
                                        .id_salt("vehicles_scroll_2")
                                        .max_height(280.0)
                                        .show_rows(ui, 18.0, cat.colors.len(), |ui, range| {
                                            for i in range {
                                                let c = &cat.colors[i];
                                                if ui
                                                    .selectable_label(
                                                        *val as usize == i,
                                                        format!("{i} {}", c.color_name.trim()),
                                                    )
                                                    .clicked()
                                                {
                                                    *val = i as u8;
                                                }
                                            }
                                        });
                                });
                        });
                    }
                });
                // liveries
                let liveries: Vec<String> = st
                    .variation
                    .as_ref()
                    .map(|v| {
                        v.kits
                            .iter()
                            .filter_map(|k| cat.kits.get(&name_hash(k)))
                            .flat_map(|k| k.livery_names.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                if !liveries.is_empty() {
                    ui.collapsing(format!("Liveries ({})", liveries.len()), |ui| {
                        if st.data.liveries.is_empty() {
                            ui.weak("No numbered livery textures found in the vehicle's ytd.");
                        }
                        for (i, l) in liveries.iter().enumerate() {
                            let tex = st
                                .data
                                .liveries
                                .iter()
                                .filter_map(|g| g.variants.get(i))
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ");
                            let r = ui.selectable_value(&mut self.livery, i, l);
                            if r.changed() && !st.data.liveries.is_empty() {
                                livery_changed = true;
                            }
                            if !tex.is_empty() {
                                r.on_hover_text(tex);
                            }
                        }
                    });
                }
                // mods
                if !st.mods.is_empty() {
                    ui.collapsing(format!("Mod kit ({} parts)", st.mods.len()), |ui| {
                        for k in &st.kit_names {
                            ui.label(k);
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("mods")
                            .max_height(260.0)
                            .show(ui, |ui| {
                                let mut last_type = String::new();
                                for (i, m) in st.mods.iter().enumerate() {
                                    if m.mod_type != last_type {
                                        ui.strong(&m.mod_type);
                                        last_type = m.mod_type.clone();
                                    }
                                    let mut on = m.enabled;
                                    let lbl = if m.loading {
                                        format!("{} (loading...)", m.label)
                                    } else {
                                        format!("{} [{}]", m.label, m.bone)
                                    };
                                    if ui.checkbox(&mut on, lbl).changed() {
                                        mod_toggle.push((i, on));
                                    }
                                }
                            });
                    });
                }
                // wheels
                let wt = WHEEL_TYPES
                    .iter()
                    .position(|w| w.eq_ignore_ascii_case(&st.init.wheel_type));
                if let Some(wl) = wt.and_then(|w| cat.wheels.get(w))
                    && !wl.is_empty()
                {
                    ui.collapsing(
                        format!("Wheels ({}, {})", st.init.wheel_type, wl.len()),
                        |ui| {
                            egui::ComboBox::from_id_salt("wheelsel")
                                .selected_text(
                                    st.wheel_sel
                                        .and_then(|i| wl.get(i))
                                        .map(|w| w.wheel_name.clone())
                                        .unwrap_or_else(|| "(stock)".into()),
                                )
                                .height(300.0)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(st.wheel_sel.is_none(), "(stock)")
                                        .clicked()
                                    {
                                        wheel_pick = Some(None);
                                    }
                                    for (i, w) in wl.iter().enumerate() {
                                        if ui
                                            .selectable_label(
                                                st.wheel_sel == Some(i),
                                                &w.wheel_name,
                                            )
                                            .clicked()
                                        {
                                            wheel_pick = Some(Some(i));
                                        }
                                    }
                                });
                            if st.wheel_loading {
                                ui.spinner();
                            }
                        },
                    );
                }
                // extras
                if !st.extras.is_empty() {
                    ui.collapsing(format!("Extras ({})", st.extras.len()), |ui| {
                        for (n, on) in st.extras.iter_mut() {
                            ui.checkbox(on, n.as_str());
                        }
                    });
                }
                // parts
                ui.collapsing(format!("Parts ({})", st.data.parts.len()), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("parts")
                        .max_height(200.0)
                        .show(ui, |ui| {
                            for p in st.data.parts.iter_mut() {
                                ui.checkbox(&mut p.visible, &p.name);
                            }
                        });
                });
                ui.separator();
                info_panel(ui, &st.init, cat);
            }
            if lod_changed && let Some(st) = self.state.as_mut() {
                for p in st.data.parts.iter_mut() {
                    p.set_lod(self.lod);
                }
                for m in st.mods.iter_mut() {
                    if let Some(p) = m.part.as_mut() {
                        p.set_lod(self.lod);
                    }
                }
            }
            if colour_changed {
                self.apply_colour_set();
            }
            if livery_changed {
                self.set_livery(&ctx);
            }
            for (i, on) in mod_toggle {
                self.enable_mod(&ctx, i, on);
            }
            if let (Some(w), Some(cat)) = (wheel_pick, cat.as_ref()) {
                self.set_wheel(&ctx, cat, w);
            }
            ui.separator();
            ui.collapsing("Options", |ui| {
                let o = &mut self.viewport.options;
                let line = cx
                    .renderer
                    .as_ref()
                    .is_some_and(|r| r.supports_polygon_line());
                ui.add_enabled(line, egui::Checkbox::new(&mut o.wireframe, "Wireframe"));
                ui.checkbox(&mut o.textured, "Textured");
                ui.checkbox(&mut o.backface_cull, "Back-face culling");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut o.shading, Shading::Lit, "Lit");
                    ui.selectable_value(&mut o.shading, Shading::Unlit, "Unlit");
                    ui.selectable_value(&mut o.shading, Shading::Normals, "Normals");
                });
                ui.checkbox(&mut o.show_grid, "Grid");
                ui.checkbox(&mut o.show_sky, "Sky");
                ui.checkbox(&mut self.show_skeleton, "Skeletons");
            });
            if ui.button("Reset camera").clicked() {
                self.framed = false;
                self.viewport.camera.set_mode(CameraMode::Orbit);
            }
        });
    }
}

fn kit_label(kit: &VehicleKit, requested: &str) -> String {
    let n = if kit.kit_name.starts_with("hash_") {
        requested
    } else {
        &kit.kit_name
    };
    format!(
        "{n} ({}, id {}, {} mods)",
        kit.kit_type,
        kit.id,
        kit.visible_mods.len()
    )
}

fn describe_set(cat: &VehicleCatalog, idx: &[u8]) -> String {
    idx.iter()
        .take(4)
        .map(|i| {
            cat.colors
                .get(*i as usize)
                .map(|c| c.color_name.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| i.to_string())
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

fn info_panel(ui: &mut egui::Ui, i: &VehicleInitData, _cat: &VehicleCatalog) {
    ui.collapsing("Info", |ui| {
        egui::Grid::new("vinfo").num_columns(2).show(ui, |ui| {
            let mut row = |k: &str, v: String| {
                ui.label(k);
                ui.label(v);
                ui.end_row();
            };
            row("Model", i.model_name.clone());
            row("Texture dictionary", i.txd_name.clone());
            row("Handling id", i.handling_id.clone());
            row("Game name", i.game_name.clone());
            row("Make", i.vehicle_make_name.clone());
            row("Type", i.vehicle_type.clone());
            row("Class", i.vehicle_class.clone());
            row("Wheel type", i.wheel_type.clone());
            row("Plate type", i.plate_type.clone());
            row("Dashboard", i.dashboard_type.clone());
            row("Layout", i.layout.clone());
            row(
                "Wheel scale",
                format!("{} / {}", i.wheel_scale, i.wheel_scale_rear),
            );
            row("LOD distances", format!("{:?}", i.lod_distances));
            row(
                "Frequency / max num",
                format!("{} / {}", i.frequency, i.max_num),
            );
            row("Diffuse tint", format!("{:#010x}", i.diffuse_tint));
            row(
                "Roof anim",
                format!("{} / {}", i.anim_conv_roof_dict_name, i.anim_conv_roof_name),
            );
            row(
                "Expression",
                format!("{} / {}", i.expression_dict_name, i.expression_name),
            );
            row("Required extras", i.required_extras.join(" "));
            row("Flags", i.flags.join(" "));
        });
    });
}

impl Viewer for VehiclesViewer {
    fn title(&self) -> String {
        "Vehicles".to_string()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, cx);
        egui::Panel::right("vehicles_side")
            .resizable(true)
            .default_size(340.0)
            .size_range(160.0..=900.0)
            .show(ui, |ui| self.side_panel(ui, cx));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(renderer) = cx.renderer.as_deref_mut() else {
                ui.label("3D rendering is not available (no wgpu device).");
                return;
            };
            if self.ocx.manager.is_none() {
                ui.label("No game loaded: load a game folder to browse vehicles.");
                return;
            }
            self.scene.clear();
            let mut bounds = Aabb::EMPTY;
            let cat = self.catalog.clone();
            if let Some(st) = self.state.as_mut() {
                let pal = |i: u8| {
                    cat.as_ref()
                        .and_then(|c| c.colors.get(i as usize))
                        .map(colour_tint)
                        .unwrap_or([1.0; 4])
                };
                let body = pal(self.body);
                let wheelc = pal(self.wheel_colour);
                let extras_off: Vec<&str> = st
                    .extras
                    .iter()
                    .filter(|(_, on)| !on)
                    .map(|(n, _)| n.as_str())
                    .collect();
                let mut hidden_bones: Vec<String> = Vec::new();
                for m in st.mods.iter().filter(|m| m.enabled && m.part.is_some()) {
                    hidden_bones.extend(m.turn_off_bones.iter().map(|b| b.to_ascii_lowercase()));
                }
                let wheels_custom = st.wheel_sel.is_some() && !st.wheel_parts.is_empty();
                for p in st.data.parts.iter_mut() {
                    let bone = p.tag.strip_prefix("bone:").unwrap_or("").to_string();
                    let hide = extras_off.contains(&bone.as_str())
                        || hidden_bones.contains(&bone)
                        || (wheels_custom && bone.starts_with("wheel_"));
                    let was = p.visible;
                    if hide {
                        p.visible = false;
                    }
                    if p.visible {
                        p.ensure_uploaded(renderer);
                    }
                    let is_wheel = bone.starts_with("wheel_");
                    let tint = move |s: &str| {
                        if s.starts_with("vehicle_paint") {
                            if is_wheel { wheelc } else { body }
                        } else {
                            [1.0; 4]
                        }
                    };
                    p.add_to_scene(
                        renderer,
                        &mut self.scene,
                        Mat4::IDENTITY,
                        &tint,
                        &mut bounds,
                    );
                    p.visible = was;
                }
                for m in st.mods.iter_mut().filter(|m| m.enabled) {
                    if let Some(p) = m.part.as_mut() {
                        p.ensure_uploaded(renderer);
                        let tint = |s: &str| {
                            if s.starts_with("vehicle_paint") {
                                body
                            } else {
                                [1.0; 4]
                            }
                        };
                        p.add_to_scene(
                            renderer,
                            &mut self.scene,
                            Mat4::IDENTITY,
                            &tint,
                            &mut bounds,
                        );
                    }
                }
                for p in st.wheel_parts.iter_mut() {
                    p.ensure_uploaded(renderer);
                    let tint = |s: &str| {
                        if s.starts_with("vehicle_paint") {
                            wheelc
                        } else {
                            [1.0; 4]
                        }
                    };
                    p.add_to_scene(
                        renderer,
                        &mut self.scene,
                        Mat4::IDENTITY,
                        &tint,
                        &mut bounds,
                    );
                }
                if self.show_skeleton {
                    for (a, b) in &st.data.skeleton_lines {
                        self.scene.add_line(*a, *b, [255, 120, 255, 255]);
                    }
                }
            }
            if !self.framed && bounds.is_valid() {
                self.framed = true;
                frame(&mut self.viewport, &bounds);
            }
            let _ = self.viewport.show(ui, renderer, &self.scene);
        });
    }

    fn on_close(&mut self, renderer: Option<&mut Renderer>) {
        self.free_state(renderer);
    }
}

#[cfg(test)]
mod livery_tests {
    use super::*;

    fn manager() -> Option<RpfManager> {
        let game = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
        if !std::path::Path::new(&game).is_dir() {
            return None;
        }
        let cache = std::path::PathBuf::from(std::env::var("APPDATA").ok()?)
            .join("codewalker-rs")
            .join("keys.bin");
        let keys =
            cw_crypto::GtaKeys::load_for_game(std::path::Path::new(&game), false, Some(&cache))
                .ok()?;
        let opts = cw_rpf::RpfManagerOptions {
            keys: Some(keys),
            key_cache: Some(cache),
            ..Default::default()
        };
        RpfManager::init(&game, &opts).ok()
    }

    /// Probe: which vehicles have liveries and how the livery shows in the model.
    /// Livery groups are found and the swap changes the diffuse texture key of the paint mesh.
    #[test]
    #[ignore = "needs a GTA V install"]
    fn bati2_livery_swaps_texture() {
        let Some(mgr) = manager() else { return };
        let parents = HashMap::new();
        let key = |d: &LoadedVehicle| {
            d.parts
                .iter()
                .flat_map(|p| p.conv.lods.iter().flatten())
                .flat_map(|m| m.geometries.iter())
                .filter(|g| g.info.shader.contains("paint3"))
                .filter_map(|g| {
                    // the livery layer of the paint (falls back to the diffuse texture)
                    let m = &g.mesh.material;
                    m.ext
                        .as_ref()
                        .and_then(|e| e.livery.as_ref())
                        .or(m.diffuse.as_ref())
                        .map(|t| format!("{:?}", t.key))
                })
                .collect::<Vec<_>>()
        };
        let a =
            load_vehicle_livery(&mgr, "bati2", "bati2", &parents, false, true, Some(0)).unwrap();
        let b =
            load_vehicle_livery(&mgr, "bati2", "bati2", &parents, false, true, Some(2)).unwrap();
        println!("groups {:?}", a.liveries);
        println!("keys0 {:?}\nkeys2 {:?}", key(&a), key(&b));
        assert!(!a.liveries.is_empty());
        assert_ne!(key(&a), key(&b));
    }

    #[test]
    #[ignore = "needs the game"]
    fn probe_liveries() {
        let Some(mgr) = manager() else { return };
        let cat = load_catalog(&mgr);
        let mut n = 0;
        for v in &cat.vehicles {
            let Some(var) = cat.variations.get(&v.model_name.to_ascii_lowercase()) else {
                continue;
            };
            let liv: Vec<String> = var
                .kits
                .iter()
                .filter_map(|k| cat.kits.get(&name_hash(k)))
                .flat_map(|k| k.livery_names.clone())
                .collect();
            if liv.is_empty() {
                continue;
            }
            n += 1;
            if n <= 6 {
                println!(
                    "{}: liveries {:?} liveries2 {:?}",
                    v.model_name, liv, var.kits
                );
            }
        }
        println!("{n} vehicles with liveries");
        for name in ["bati2", "rumpo", "polmav", "sanchez", "paradise"] {
            let Ok(v) = load_vehicle(&mgr, name, name, &cat.txd_parents, true, false) else {
                println!("{name}: not loaded");
                continue;
            };
            println!("== {name}: {}", v.texture_summary);
            let mut shown = 0;
            for p in &v.parts {
                for g in p.conv.lods[0].iter().flat_map(|m| &m.geometries) {
                    if g.info.shader.starts_with("vehicle_paint") && shown < 2 {
                        shown += 1;
                        println!("  {} {} tex {:?}", p.name, g.info.shader, g.info.textures);
                        if let Some(sh) = &g.shader {
                            for (k, pr) in sh.parameters_list.parameters.iter().enumerate() {
                                let h = sh.parameters_list.hashes.get(k).map_or(0, |h| h.0);
                                println!(
                                    "    {} = {:?}",
                                    cw_core::JenkIndex::global().name_or_hex(h),
                                    pr.data
                                );
                            }
                        }
                    }
                }
            }
            if let Some((_, d)) = ytd_named(&mgr, &format!("{name}.ytd")) {
                for t in &d.textures {
                    println!("  ytd {} {}x{} {:?}", t.name, t.width, t.height, t.format);
                }
            }
        }
    }
}
