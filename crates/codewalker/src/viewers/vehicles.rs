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
//! Placement follows CodeWalker (`Renderable.Init`): rigid models of the main drawable sit at
//! their bone in the fragment's default pose (`BoneTransforms`), physics children at their
//! frag transform plus the physics LOD's position offset, damaged child drawables are drawn too.
//! Wheel children without a model of their own draw the front / rear wheel's, right hand side
//! wheels turned around (`RenderFragment`).
//!
//! The tools panel has CodeWalker's tabs: Vehicle (model, make, name, high detail fragment,
//! convertible roof), Models (check box tree of every model and geometry), Textures, Details
//! (the main drawable's properties) and Options.
//! After them come this port's tabs: Paint, Liveries, Mods, Wheels, Extras and Info.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_core::joaat_lower;
use cw_formats::carcols::{
    CarColsFile, CarModColsFile, CarVariationsFile, VehicleKit, VehicleModelColor,
    VehicleVariation, VehicleWheel,
};
use cw_formats::vehicles::{VehicleInitData, VehiclesFile};
use cw_formats::vehicles_util::name_hash;
use cw_render::{Aabb, Renderer, Scene, Shading, Viewport3d, egui};
use cw_resource::frag::FragDrawableSource;
use cw_resource::texture::TextureDictionary;
use cw_rpf::RpfManager;
use glam::{Mat4, Vec3};

use super::gamedata::{
    Part, best_entry, entries_named, entry_xml, frame, load_model, pick_best, ytd_named,
};
use super::{OpenCtx, Pending, ViewCtx, Viewer};
use crate::convert::{
    ModelFile, TextureCtx, TextureSet, collision_colour, convert_drawable, texture_input,
    texture_key,
};
use crate::world::tool_panel::{NOT_IMPLEMENTED, render_mode_of, time_label};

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
    /// Global text (`GlobalText`, every American English `.gxt2` like CodeWalker's
    /// `DoFullStringIndex`): make and display names.
    pub texts: HashMap<u32, String>,
    /// Errors.
    pub errors: Vec<String>,
}

impl VehicleCatalog {
    /// `GlobalText.TryGetString(JenkHash.GenHash(label.ToLowerInvariant()))`.
    pub fn text(&self, label: &str) -> String {
        self.texts
            .get(&joaat_lower(&label.to_ascii_lowercase()))
            .cloned()
            .unwrap_or_default()
    }
}

/// The text of every American English `.gxt2` of the game (`InitStringDicts` with a full
/// string index: global.gxt2 first, DLC files after it).
fn load_texts(mgr: &RpfManager, out: &mut HashMap<u32, String>, errors: &mut Vec<String>) {
    let mut entries: Vec<cw_rpf::EntryRef> = mgr
        .iter_entries()
        .filter(|e| {
            let en = e.entry();
            if !en.name_lower.ends_with(".gxt2") {
                return false;
            }
            let p = e.path().to_ascii_lowercase();
            p.contains("american_rel")
                || p.contains("americandlc.rpf")
                || p.contains("american.rpf")
        })
        .collect();
    // global.gxt2 first so DLC text wins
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
    let (mut texts, mut errors) = (HashMap::new(), Vec::new());
    load_texts(mgr, &mut texts, &mut errors);
    c.texts = texts;
    c.errors.extend(errors);
    c
}

/// Bone tags of the front wheels (`Renderer.RenderFragment`).
const WHEEL_FRONT_TAGS: [u16; 2] = [27922, 26418];
/// Bone tags of the middle and rear wheels.
const WHEEL_REAR_TAGS: [u16; 8] = [29921, 29922, 29923, 27902, 5857, 5858, 5859, 26398];
/// Bone tags of the right hand side wheels, drawn turned around (`Renderable.Init`).
const WHEEL_RIGHT_TAGS: [u16; 5] = [26418, 5857, 5858, 5859, 26398];

fn is_wheel_tag(tag: u16) -> bool {
    WHEEL_FRONT_TAGS.contains(&tag) || WHEEL_REAR_TAGS.contains(&tag)
}

/// Placement of a physics child (`Renderable.Init`): the physics LOD's frag transform of the
/// child with the LOD's position offset added; a right hand side wheel gets CodeWalker's "right
/// hand side wheel flip" (the rotation is replaced by a half turn about Y). `None` when the
/// LOD has no transform for the child.
pub fn frag_child_transform(
    lod: &cw_resource::frag::FragPhysicsLOD,
    child: usize,
    tag: u16,
) -> Option<Mat4> {
    let mut t = *lod.frag_transforms.as_ref()?.matrices.get(child)?;
    if WHEEL_RIGHT_TAGS.contains(&tag) {
        t.x_axis = glam::Vec4::new(-1.0, 0.0, 0.0, t.x_axis.w);
        t.y_axis = glam::Vec4::new(0.0, 1.0, 0.0, t.y_axis.w);
        t.z_axis = glam::Vec4::new(0.0, 0.0, -1.0, t.z_axis.w);
    }
    let o = lod.position_offset;
    t.w_axis = glam::Vec4::new(t.w_axis.x + o.x, t.w_axis.y + o.y, t.w_axis.z + o.z, 1.0);
    Some(t)
}

/// A `Matrix3_s` of the fragment's `BoneTransforms` (three rows) as a matrix
/// (`Renderable.Init`: `new Matrix(r1.X, r2.X, r3.X, 0, ...)`).
fn pose_matrix(r: &[glam::Vec4; 3]) -> Mat4 {
    Mat4::from_cols(
        glam::Vec4::new(r[0].x, r[1].x, r[2].x, 0.0),
        glam::Vec4::new(r[0].y, r[1].y, r[2].y, 0.0),
        glam::Vec4::new(r[0].z, r[1].z, r[2].z, 0.0),
        glam::Vec4::new(r[0].w, r[1].w, r[2].w, 1.0),
    )
}

/// The transform of a rigid (not skinned) model bound to bone `bi` of `sk`
/// (`Renderable.Init`): the fragment's default pose (`BoneTransforms`) when it has one, else
/// the skeleton's transformations multiplied by their parents'.
fn model_bone_transform(sk: &cw_resource::drawable::Skeleton, pose: &[Mat4], bi: usize) -> Mat4 {
    let t = &sk.transformations;
    if !pose.is_empty() {
        // modeltransforms = Transformations (or a new array) with the pose in its first entries
        let len = if t.is_empty() { pose.len() } else { t.len() };
        if bi >= len {
            return Mat4::IDENTITY;
        }
        return if bi < pose.len().min(len) {
            pose[bi]
        } else {
            t[bi]
        };
    }
    let Some(m) = t.get(bi) else {
        return Mat4::IDENTITY;
    };
    let unit_w = |mut m: Mat4| {
        m.x_axis.w = 0.0;
        m.y_axis.w = 0.0;
        m.z_axis.w = 0.0;
        m.w_axis.w = 1.0;
        m
    };
    let mut trans = unit_w(*m);
    let mut p = sk.parent_of(bi);
    let mut guard = 0;
    while let Some(pi) = p
        && guard < 1024
    {
        let pt = t.get(pi).copied().map(unit_w).unwrap_or(Mat4::IDENTITY);
        trans = pt * trans;
        p = sk.parent_of(pi);
        guard += 1;
    }
    trans
}

/// Set CodeWalker's model transforms of a part: `per_model(is_skin, bone_index)` for every
/// model of every LOD.
fn set_model_transforms(part: &mut Part, per_model: &dyn Fn(bool, usize) -> Mat4) {
    for lod in 0..4 {
        part.model_transforms[lod] = part.conv.lods[lod]
            .iter()
            .map(|m| per_model(m.is_skin, m.bone_index as usize))
            .collect();
    }
}

/// One geometry node of the Models / Textures trees.
#[derive(Clone, Debug)]
pub struct TreeGeom {
    /// `DrawableGeometry.ToString()`: `123 verts, shader (file)`.
    pub label: String,
    /// Checked in the Models tree.
    pub on: bool,
    /// Texture nodes: `Sampler: name` (`name (WxH, embedded)` for embedded textures).
    pub textures: Vec<String>,
}

/// One model node of the Models / Textures trees (`AddDrawableModelsTreeNodes`).
#[derive(Clone, Debug)]
pub struct TreeModel {
    /// Index of the part in [`LoadedVehicle::parts`].
    pub part: usize,
    /// LOD (0 high .. 3 very low).
    pub lod: usize,
    /// Model index in the LOD.
    pub model: usize,
    /// `High Detail 1 (3 geometries)`, children prefixed with their group name.
    pub label: String,
    /// Checked in the Models tree.
    pub on: bool,
    /// Geometries.
    pub geoms: Vec<TreeGeom>,
}

/// Models of one part as tree nodes: the high detail ones checked when `check`.
fn tree_models(
    out: &mut Vec<TreeModel>,
    part: &Part,
    pi: usize,
    prefix: &str,
    check: bool,
    embedded: &HashMap<u32, (u16, u16)>,
) {
    const NAMES: [&str; 4] = [
        "High Detail",
        "Medium Detail",
        "Low Detail",
        "Very Low Detail",
    ];
    for (lod, models) in part.conv.lods.iter().enumerate() {
        for (mi, m) in models.iter().enumerate() {
            let n = m.geometries.len();
            let geoms = m
                .geometries
                .iter()
                .map(|g| {
                    let (shader, textures) = match &g.shader {
                        Some(sh) => (
                            format!("{} ({})", sh.name_string(), sh.file_name_string()),
                            sh.parameters_list
                                .textures()
                                .map(|(h, t)| {
                                    let pname = cw_core::JenkIndex::global().name_or_hex(h.0);
                                    let th = if t.name.is_empty() {
                                        t.name_hash.0
                                    } else {
                                        joaat_lower(&t.name)
                                    };
                                    match embedded.get(&th) {
                                        Some((w, hh)) => {
                                            format!("{pname}: {} ({w}x{hh}, embedded)", t.name)
                                        }
                                        None => format!("{pname}: {}", t.name.trim()),
                                    }
                                })
                                .collect(),
                        ),
                        None => (g.info.shader.clone(), Vec::new()),
                    };
                    TreeGeom {
                        label: format!("{} verts, {shader}", g.info.vertices),
                        on: true,
                        textures,
                    }
                })
                .collect();
            out.push(TreeModel {
                part: pi,
                lod,
                model: mi,
                label: format!(
                    "{prefix}{} {} ({n} geometr{})",
                    NAMES[lod],
                    mi + 1,
                    if n != 1 { "ies" } else { "y" }
                ),
                on: check && lod == 0,
                geoms,
            });
        }
    }
}

fn vec3_str(v: Vec3) -> String {
    format!("X:{} Y:{} Z:{}", v.x, v.y, v.z)
}

/// Rows of the Details property grid: the properties of the fragment's main drawable, sorted
/// by name like a `PropertyGrid`.
fn drawable_details(d: &cw_resource::frag::FragDrawable) -> Vec<(String, String)> {
    let b = &d.base;
    let m = &b.models;
    let mut rows: Vec<(String, String)> = vec![
        (
            "Bound".into(),
            d.bound
                .as_ref()
                .map(|x| format!("{:?}", x.bounds_type))
                .unwrap_or_default(),
        ),
        ("BoundPointer".into(), d.bound_pointer.to_string()),
        ("BoundingBoxMax".into(), vec3_str(b.bounding_box_max)),
        ("BoundingBoxMin".into(), vec3_str(b.bounding_box_min)),
        ("BoundingCenter".into(), vec3_str(b.bounding_center)),
        (
            "BoundingSphereRadius".into(),
            b.bounding_sphere_radius.to_string(),
        ),
        (
            "DrawableModels".into(),
            format!(
                "High: {}, Med: {}, Low: {}, VLow: {}",
                m.high.len(),
                m.med.len(),
                m.low.len(),
                m.vlow.len()
            ),
        ),
        (
            "DrawableModelsBlocksSize".into(),
            b.drawable_models_blocks_size.to_string(),
        ),
        (
            "FragMatricesCapacity".into(),
            d.frag_matrices_capacity.to_string(),
        ),
        (
            "FragMatricesCount".into(),
            d.frag_matrices_count.to_string(),
        ),
        (
            "FragMatricesIndsCount".into(),
            d.frag_matrices_inds_count.to_string(),
        ),
        ("LodDistHigh".into(), b.lod_dist_high.to_string()),
        ("LodDistLow".into(), b.lod_dist_low.to_string()),
        ("LodDistMed".into(), b.lod_dist_med.to_string()),
        ("LodDistVlow".into(), b.lod_dist_vlow.to_string()),
        ("Name".into(), d.name.clone()),
        (
            "RenderMaskFlagsHigh".into(),
            b.render_mask_flags_high.to_string(),
        ),
        (
            "RenderMaskFlagsLow".into(),
            b.render_mask_flags_low.to_string(),
        ),
        (
            "RenderMaskFlagsMed".into(),
            b.render_mask_flags_med.to_string(),
        ),
        (
            "RenderMaskFlagsVlow".into(),
            b.render_mask_flags_vlow.to_string(),
        ),
        (
            "ShaderGroup".into(),
            b.shader_group
                .as_ref()
                .map(|g| format!("{} shaders", g.shaders.len()))
                .unwrap_or_default(),
        ),
        (
            "Skeleton".into(),
            b.skeleton
                .as_ref()
                .map(|s| format!("{} bones", s.bones.len()))
                .unwrap_or_default(),
        ),
    ];
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

/// A loaded vehicle.
pub struct LoadedVehicle {
    /// Model name.
    pub name: String,
    /// Fragment parts: the main drawable and its children (tag `bone:<name>`).
    pub parts: Vec<Part>,
    /// Texture summary line.
    pub texture_summary: String,
    /// Missing texture names.
    pub missing_textures: Vec<String>,
    /// The yft used.
    pub yft_path: String,
    /// Skeleton bone lines.
    pub skeleton_lines: Vec<(Vec3, Vec3)>,
    /// Every wheel child of the fragment: bone name and placement (custom wheels go here).
    pub wheel_slots: Vec<(String, Mat4)>,
    /// Skeleton bones of the main drawable: lower case name and bind matrix (vehicle space).
    /// Mod parts are placed at their bone; skin palettes are indexed like this list.
    pub bones: Vec<(String, Mat4)>,
    /// Diameter of the stock wheel model (custom wheels are scaled to it).
    pub wheel_size: Option<f32>,
    /// Wheel copies: (copy part, part it was copied from). A wheel child without a model of
    /// its own is drawn with the front / rear wheel's (`Renderer.RenderFragment`).
    pub copy_of: Vec<(usize, usize)>,
    /// Models tree (main drawable, children, drawable array).
    pub tree: Vec<TreeModel>,
    /// Details property grid rows.
    pub details: Vec<(String, String)>,
    /// Collision triangles of the main drawable's bound.
    pub collision: Vec<[Vec3; 3]>,
    /// Window outlines and shatter maps ("Show Window Shatter Maps").
    pub shatter: ShatterMaps,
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
    load_vehicle_livery(mgr, model, txd, parents, hd, supports_bc, None, None)
}

/// [`load_vehicle`] with a livery: `livery` is variant `i` of every [`LiveryGroup`], `livery_mod`
/// the model of a mod kit livery whose texture goes over the paint ([`livery_mod_texture`]).
#[allow(clippy::too_many_arguments)]
pub fn load_vehicle_livery(
    mgr: &RpfManager,
    model: &str,
    txd: &str,
    parents: &HashMap<String, String>,
    hd: bool,
    supports_bc: bool,
    livery: Option<usize>,
    livery_mod: Option<&str>,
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
    let mut skeleton_lines = Vec::new();
    if let Some(sk) = skeleton {
        for i in 0..sk.bones.len() {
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
    let lod1 = frag
        .physics_lod_group
        .as_ref()
        .and_then(|g| g.physics_lod1.as_ref());
    // the fragment's default pose (`FragType.BoneTransforms`)
    let pose: Vec<Mat4> = frag
        .bone_transforms
        .as_ref()
        .map(|b| b.items.iter().map(pose_matrix).collect())
        .unwrap_or_default();
    // Model transforms of a drawable placed by its skeleton (main, cloth, drawable array):
    // skinned models stay put, rigid ones go to their bone's pose.
    let place_by_bones = |part: &mut Part, sk: Option<&cw_resource::drawable::Skeleton>| {
        if let Some(sk) = sk {
            set_model_transforms(part, &|skin, bi| {
                if skin {
                    Mat4::IDENTITY
                } else {
                    model_bone_transform(sk, &pose, bi)
                }
            });
        }
    };
    // Placement of a physics child: the frag transform for every model (skinned models stay
    // put), or the bone pose without one. Children use the parent drawable's skeleton.
    let place_child = |part: &mut Part, xf: Option<Mat4>| match (xf, skeleton) {
        (_, None) => {}
        (Some(f), Some(_)) => {
            part.transform = f;
            let inv = f.inverse();
            set_model_transforms(part, &|skin, _| if skin { inv } else { Mat4::IDENTITY });
        }
        (None, Some(sk)) => set_model_transforms(part, &|skin, bi| {
            if skin {
                Mat4::IDENTITY
            } else {
                model_bone_transform(sk, &pose, bi)
            }
        }),
    };
    let mut parts = Vec::new();
    let mut main_part = None;
    let mut child_parts: Vec<(usize, String)> = Vec::new();
    let mut array_parts: Vec<(usize, String)> = Vec::new();
    let mut wheel_slots = Vec::new();
    let bone_count = skeleton.map_or(0, |s| s.bones.len());
    let mut wheel_size = None;
    // wheels with a model of their own (part, child) and wheel children without one
    let (mut wheel_f, mut wheel_r) = (None, None);
    let mut wheel_empty: Vec<(u16, String, Option<Mat4>)> = Vec::new();
    for (src, dr) in frag.all_drawables() {
        let mut child_info = None;
        let mut child_xf = None;
        let (name, tag) = match src {
            FragDrawableSource::Main | FragDrawableSource::Cloth => {
                (crate::convert::frag_label(src), "main".to_string())
            }
            FragDrawableSource::Array(i) => {
                let n = frag
                    .drawable_array_names
                    .get(i)
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .or_else(|| Some(dr.name.clone()).filter(|n| !n.is_empty()))
                    .unwrap_or_else(|| "(No name)".into());
                (n, "array".to_string())
            }
            FragDrawableSource::Child { lod, child, slot } => {
                // CodeWalker draws the children of physics LOD 1: the undamaged drawable and
                // the damaged one when it has models
                if lod != 1 {
                    continue;
                }
                let Some((l, c)) = lod1.and_then(|l| Some((l, l.children.get(child)?))) else {
                    continue;
                };
                let bn = bone_by_tag(c.bone_tag)
                    .map(|b| b.0)
                    .unwrap_or_else(|| format!("tag{}", c.bone_tag));
                child_xf = frag_child_transform(l, child, c.bone_tag);
                if slot == 1 {
                    if is_wheel_tag(c.bone_tag) {
                        let at = child_xf.or_else(|| bone_by_tag(c.bone_tag).map(|b| b.1));
                        wheel_slots.push((bn.clone(), at.unwrap_or(Mat4::IDENTITY)));
                    }
                    let group = l
                        .groups
                        .get(c.group_index as usize)
                        .map(|g| g.name.clone())
                        .unwrap_or_default();
                    child_info = Some((c.bone_tag, child, group));
                    (bn.clone(), format!("bone:{bn}"))
                } else {
                    (format!("{bn} (damaged)"), format!("bone:{bn}"))
                }
            }
        };
        let shader_for = |g: &cw_resource::drawable::DrawableGeometry| frag.shader_for(dr, g);
        let mut conv = opaque_glass_vertices(convert_drawable(
            &name,
            &dr.base,
            &shader_for,
            &mut tex,
            None,
        ));
        // skin palettes index the vehicle skeleton (`turnOffBones`, extras)
        conv.bind_skeleton(bone_count);
        if wheel_size.is_none() && tag.starts_with("bone:wheel_") {
            wheel_size = model_diameter(&conv);
        }
        if conv.lods.iter().all(|l| l.is_empty()) {
            if let Some((t, _, _)) = child_info
                && is_wheel_tag(t)
            {
                let bn = tag.trim_start_matches("bone:").to_string();
                wheel_empty.push((t, bn, child_xf));
            }
            continue;
        }
        let pi = parts.len();
        let mut part = Part::new(name.clone(), tag, conv, Mat4::IDENTITY);
        match src {
            FragDrawableSource::Main => {
                main_part = Some(pi);
                place_by_bones(&mut part, dr.base.skeleton.as_ref());
            }
            FragDrawableSource::Cloth => place_by_bones(&mut part, dr.base.skeleton.as_ref()),
            FragDrawableSource::Array(_) => {
                array_parts.push((pi, name));
                place_by_bones(&mut part, dr.base.skeleton.as_ref());
            }
            FragDrawableSource::Child { .. } => place_child(&mut part, child_xf),
        }
        if let Some((t, child, group)) = child_info {
            if WHEEL_FRONT_TAGS.contains(&t) {
                wheel_f = Some((pi, child));
            } else if WHEEL_REAR_TAGS.contains(&t) {
                wheel_r = Some((pi, child));
            }
            child_parts.push((pi, group));
        }
        parts.push(part);
    }
    // wheel children without a model draw the front / rear wheel's models at their own place
    let mut copy_of = Vec::new();
    for (t, bn, xf) in wheel_empty {
        let src = if WHEEL_FRONT_TAGS.contains(&t) {
            wheel_f.or(wheel_r)
        } else {
            wheel_r.or(wheel_f)
        };
        let Some((spi, child)) = src else { continue };
        let Some(dr) = lod1
            .and_then(|l| l.children.get(child))
            .and_then(|c| c.drawable1.as_ref())
        else {
            continue;
        };
        let shader_for = |g: &cw_resource::drawable::DrawableGeometry| frag.shader_for(dr, g);
        let mut conv =
            opaque_glass_vertices(convert_drawable(&bn, &dr.base, &shader_for, &mut tex, None));
        conv.bind_skeleton(bone_count);
        let mut part = Part::new(bn.clone(), format!("bone:{bn}"), conv, Mat4::IDENTITY);
        place_child(&mut part, xf);
        copy_of.push((parts.len(), spi));
        parts.push(part);
    }
    // Models / Textures trees: main drawable, physics children, drawable array
    let embedded: HashMap<u32, (u16, u16)> = m
        .embedded_textures()
        .iter()
        .flat_map(|d| d.textures.iter())
        .map(|t| {
            (
                joaat_lower(&t.name.to_ascii_lowercase()),
                (t.width, t.height),
            )
        })
        .collect();
    let mut tree = Vec::new();
    if let Some(pi) = main_part {
        tree_models(&mut tree, &parts[pi], pi, "", true, &embedded);
    }
    for (pi, group) in &child_parts {
        tree_models(
            &mut tree,
            &parts[*pi],
            *pi,
            &format!("{group} - "),
            true,
            &embedded,
        );
    }
    for (pi, name) in &array_parts {
        tree_models(
            &mut tree,
            &parts[*pi],
            *pi,
            &format!("{name} - "),
            false,
            &embedded,
        );
    }
    let details = frag
        .drawable
        .as_ref()
        .map(drawable_details)
        .unwrap_or_default();
    let collision = frag
        .drawable
        .as_ref()
        .and_then(|d| d.bound.as_ref())
        .map(|b| b.to_triangles())
        .unwrap_or_default();
    let shatter = shatter_maps(frag);
    let liveries = find_liveries(&own_dicts, &parts);
    if let Some(i) = livery {
        apply_livery(&mut parts, &set, &liveries, i, supports_bc);
    }
    if let Some(lm) = livery_mod {
        let t = livery_mod_texture(mgr, lm, supports_bc)?;
        apply_livery_texture(&mut parts, &t);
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
        skeleton_lines,
        wheel_slots,
        bones: skeleton
            .map(|s| {
                s.bones
                    .iter()
                    .zip(&mats)
                    .map(|(b, m)| (b.name.to_ascii_lowercase(), *m))
                    .collect()
            })
            .unwrap_or_default(),
        wheel_size,
        copy_of,
        tree,
        details,
        collision,
        shatter,
    })
}

/// Vehicle glass (`vehicle_vehglass*`) keeps something other than opacity in its vertex colour
/// alpha: the adder's windscreen has about 8 / 255 there, its side windows 255. CodeWalker's
/// `BasicPS` multiplies the alpha by it, which leaves such a windscreen invisible; the game
/// draws it like the other windows, so the vertex alpha of these shaders is dropped here.
fn opaque_glass_vertices(
    mut conv: crate::convert::ConvertedDrawable,
) -> crate::convert::ConvertedDrawable {
    for g in conv
        .lods
        .iter_mut()
        .flatten()
        .flat_map(|m| m.geometries.iter_mut())
        .filter(|g| g.info.shader.starts_with("vehicle_vehglass"))
    {
        for c in &mut g.mesh.colours {
            c[3] = 255;
        }
    }
    conv
}
/// Largest extent of a model's high detail vertices across the Y and Z axes: the diameter of a
/// wheel model (its axle is X). The drawable's own bounding box is not used: mod fragments
/// keep boxes that do not match their vertices.
fn model_diameter(conv: &crate::convert::ConvertedDrawable) -> Option<f32> {
    let lod = conv.lods.iter().find(|l| !l.is_empty())?;
    let bb = Aabb::from_points(
        lod.iter()
            .flat_map(|m| m.geometries.iter())
            .flat_map(|g| g.mesh.positions.iter().copied()),
    );
    let s = bb.max - bb.min;
    Some(s.y.max(s.z)).filter(|d| d.is_finite() && *d > 0.01)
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
    let found = mgr
        .entries_by_short_name_hash(h)
        .into_iter()
        .filter(|e| {
            let n = &e.entry().name_lower;
            n.ends_with(".yft") || n.ends_with(".ydr")
        })
        .collect();
    let entry = pick_best(mgr, found).ok_or_else(|| format!("{name}: mod model not found"))?;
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
    let conv = opaque_glass_vertices(convert_drawable(name, s.base, &shader_for, &mut tex, None));
    Ok(Part::new(name, "mod", conv, Mat4::IDENTITY))
}

/// The livery sampler of the `vehicle_paint*` shaders.
const LIVERY_SAMPLER: u32 = 0x0AD3_A268;

/// The texture of a mod kit livery (`VMT_LIVERY_MOD`). Such a mod's model is a two triangle
/// dummy with a `vehicle_paint` shader: all it carries is the texture of its livery sampler
/// (`futo_livery4`, embedded in the fragment), which goes over the paint of the vehicle.
pub fn livery_mod_texture(
    mgr: &RpfManager,
    name: &str,
    supports_bc: bool,
) -> Result<cw_render::TextureInput, String> {
    let part = load_mod_part(mgr, name, &[], supports_bc)?;
    let wanted = part
        .conv
        .lods
        .iter()
        .flatten()
        .flat_map(|m| m.geometries.iter())
        .filter_map(|g| g.shader.as_ref())
        .find_map(|sh| {
            let t = sh
                .parameters_list
                .texture(cw_core::MetaHash(LIVERY_SAMPLER))?;
            Some(if t.name.is_empty() {
                (String::new(), t.name_hash.0)
            } else {
                (t.name.to_ascii_lowercase(), joaat_lower(&t.name))
            })
        })
        .ok_or_else(|| format!("{name}: no livery sampler"))?;
    let found = mgr
        .entries_by_short_name_hash(joaat_lower(name))
        .into_iter()
        .filter(|e| e.entry().name_lower.ends_with(".yft"))
        .collect();
    let entry = pick_best(mgr, found).ok_or_else(|| format!("{name}: mod model not found"))?;
    let m = load_model(&entry)?;
    let mut set = TextureSet::default();
    for (i, d) in m.embedded_textures().into_iter().enumerate() {
        set.add(joaat_lower(&format!("{name}.embedded{i}")), d.clone());
    }
    let (dh, tex) = set
        .find(&wanted.0, wanted.1)
        .ok_or_else(|| format!("{name}: livery texture {} not found", wanted.0))?;
    let th = if tex.name_hash != 0 {
        tex.name_hash
    } else {
        wanted.1
    };
    texture_input(tex, Some(texture_key(dh, th)), supports_bc).map_err(|e| e.to_string())
}

/// Put a mod kit livery over the paint of the vehicle: every `vehicle_paint*` geometry gets the
/// livery layer, mapped on its second texture coordinates (the body's paint shader has no
/// livery sampler of its own; the game draws it with the mod's `vehicle_paint4` instead).
/// Returns how many geometries took it.
pub fn apply_livery_texture(parts: &mut [Part], livery: &cw_render::TextureInput) -> usize {
    let mut n = 0;
    for g in parts
        .iter_mut()
        .flat_map(|p| p.conv.lods.iter_mut().flatten())
        .flat_map(|m| m.geometries.iter_mut())
    {
        if g.info.shader.starts_with("vehicle_paint")
            && !g.mesh.positions.is_empty()
            && g.paint_uv1.len() == g.mesh.positions.len()
        {
            g.mesh.uvs = g.paint_uv1.clone();
            cw_render::materials::set_livery_layer(&mut g.mesh.material, livery.clone());
            n += 1;
        }
    }
    n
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
    /// `linkedModels` with their bone (`CVehicleKit.linkMods`): drawn together with the mod.
    linked: Vec<(String, String)>,
    enabled: bool,
    loading: bool,
    /// The mod's model and its linked models, each placed at its bone (empty until loaded).
    parts: Vec<Part>,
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

/// Tabs of the tools panel: CodeWalker's (`ToolsTabControl`) and, after them, this port's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tab {
    Vehicle,
    Models,
    Textures,
    Details,
    Options,
    Paint,
    Liveries,
    Mods,
    Wheels,
    Extras,
    Info,
}

/// CodeWalker's tabs, in its order.
const TABS: [(Tab, &str); 5] = [
    (Tab::Vehicle, "Vehicle"),
    (Tab::Models, "Models"),
    (Tab::Textures, "Textures"),
    (Tab::Details, "Details"),
    (Tab::Options, "Options"),
];

/// The tabs of this port (not in CodeWalker's window), on a second row.
const EXTRA_TABS: [(Tab, &str); 6] = [
    (Tab::Paint, "Paint"),
    (Tab::Liveries, "Liveries"),
    (Tab::Mods, "Mods"),
    (Tab::Wheels, "Wheels"),
    (Tab::Extras, "Extras"),
    (Tab::Info, "Info"),
];

/// `GridSizeComboBox.Items`.
const GRID_SIZES: [&str; 4] = ["0.1", "1.0", "10", "100"];
/// `GridCountComboBox.Items`.
const GRID_COUNTS: [&str; 4] = ["20", "40", "60", "100"];
/// `RenderModeComboBox.Items`.
const RENDER_MODES: [&str; 9] = [
    "Default",
    "Single texture",
    "Vertex normals",
    "Vertex tangents",
    "Vertex colour 1",
    "Vertex colour 2",
    "Texture coord 1",
    "Texture coord 2",
    "Texture coord 3",
];
/// `TextureCoordsComboBox.Items`.
const TEX_COORDS: [&str; 3] = ["Texture coord 1", "Texture coord 2", "Texture coord 3"];

/// The Options tab, with the defaults of CodeWalker's designer and settings.
struct Options {
    hdr: bool,
    shadows: bool,
    skydome: bool,
    control_light_dir: bool,
    /// Minute of the day (`TimeOfDayTrackBar`, 0..=1440).
    time_of_day: i32,
    collision: bool,
    anisotropic: bool,
    hd_textures: bool,
    render_mode: usize,
    tex_sampler: usize,
    tex_coords: usize,
    grid: bool,
    grid_size: usize,
    grid_count: usize,
    skeletons: bool,
    shatter_maps: bool,
    status_bar: bool,
    error_console: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            hdr: true,
            shadows: true,
            skydome: true,
            control_light_dir: false,
            time_of_day: 720,
            collision: false,
            anisotropic: true,
            hd_textures: true,
            render_mode: 0,
            tex_sampler: 0,
            tex_coords: 0,
            grid: false,
            grid_size: 1,
            grid_count: 1,
            skeletons: false,
            shatter_maps: false,
            status_bar: true,
            error_console: false,
        }
    }
}

/// The world data of the view's environment (`VehicleForm.LoadWorld`): timecycle, weather and
/// the star field / moon textures of `skydome.ytd`.
struct EnvData {
    timecycle: cw_world::timecycle::Timecycle,
    weather: cw_world::weather::Weather,
    stars: Option<cw_render::TextureInput>,
    moon: Option<cw_render::TextureInput>,
}

/// Load the timecycle, the weather (EXTRASUNNY, like the world view's default) and the sky
/// textures.
fn load_env(mgr: &RpfManager, supports_bc: bool) -> Result<EnvData, String> {
    use crate::world::env_panel::{MOON_HASH, STARFIELD_HASH};
    let timecycle =
        cw_world::timecycle::Timecycle::load(mgr).ok_or("timecycle: time.xml not found")?;
    let mut weather =
        cw_world::weather::Weather::load(mgr, true).ok_or("weather: weather.xml not found")?;
    weather.set_next_weather("EXTRASUNNY");
    weather.current_weather_type = weather.next_weather_type;
    let dict = best_entry(mgr, "skydome.ytd").and_then(|e| super::gamedata::load_ytd(&e));
    let find = |hash: u32| {
        let d = dict.as_ref()?;
        let i = d.hashes.iter().position(|&h| h == hash)?;
        texture_input(
            d.textures.get(i)?,
            Some((1u64 << 40) + hash as u64),
            supports_bc,
        )
        .ok()
    };
    Ok(EnvData {
        stars: find(STARFIELD_HASH),
        moon: find(MOON_HASH),
        timecycle,
        weather,
    })
}

/// The quads and outlines of `Renderer.RenderFragment` with `renderfragwindows`: the glass
/// windows' projection boxes and the vehicle glass windows' shatter maps.
#[derive(Default)]
pub struct ShatterMaps {
    /// Window outlines (blue).
    pub lines: Vec<(Vec3, Vec3)>,
    /// Shatter map cells: corners and grey level.
    pub quads: Vec<([Vec3; 4], u8)>,
}

/// `WindowShatterMapRow.GetValue`: the value of column `x`; `None` for -1 (no cell). Columns
/// between the two runs are 256, which is skipped like any value above 255.
fn shatter_value(r: &cw_resource::frag::WindowShatterMapRow, x: i32) -> Option<u8> {
    if x < 0 {
        return None;
    }
    if let Some(d) = &r.data1 {
        if x < r.start1 as i32 {
            return None;
        }
        if let Some(v) = d.get((x - r.start1 as i32) as usize) {
            return Some(*v);
        }
    }
    if let Some(d) = &r.data2 {
        if x < r.start2 as i32 {
            return None; // 256
        }
        if let Some(v) = d.get((x - r.start2 as i32) as usize) {
            return Some(*v);
        }
    }
    None
}

/// Build the window shatter map display of a fragment (`renderfragwindows`).
pub fn shatter_maps(frag: &cw_resource::frag::FragType) -> ShatterMaps {
    let mut out = ShatterMaps::default();
    let outline = |c: [Vec3; 4], out: &mut ShatterMaps| {
        for i in 0..4 {
            out.lines.push((c[i], c[(i + 1) % 4]));
        }
    };
    // `AssignGlassWindowsGroups`: each glass group of each physics LOD points at its window,
    // the later LODs overwrite the earlier ones
    let mut owner: Vec<Option<(&cw_resource::frag::FragPhysicsLOD, usize)>> =
        vec![None; frag.glass_windows.len()];
    if let Some(g) = &frag.physics_lod_group {
        for lod in [&g.physics_lod1, &g.physics_lod2, &g.physics_lod3]
            .into_iter()
            .flatten()
        {
            for grp in &lod.groups {
                let w = grp.glass_window_index as usize;
                if grp.glass_flags & 2 != 0 && w < owner.len() {
                    owner[w] = Some((lod, grp.child_index as usize));
                }
            }
        }
    }
    for (gw, own) in frag.glass_windows.iter().zip(&owner) {
        let mut offs = Vec3::ZERO;
        if let Some((lod, child)) = own
            && let Some(x) = lod
                .frag_transforms
                .as_ref()
                .and_then(|t| t.matrices.get(*child))
        {
            offs = x.w_axis.truncate() + lod.position_offset;
        }
        let [r1, r2, r3] = gw.projection_rows;
        let m = Mat4::from_cols(
            r1.extend(0.0),
            r2.extend(0.0),
            r3.extend(0.0),
            offs.extend(1.0),
        );
        let c = [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 0.0),
        ]
        .map(|v| m.transform_point3(v));
        outline(c, &mut out);
    }
    let Some(vgws) = &frag.vehicle_glass_windows else {
        return out;
    };
    for vgw in &vgws.windows {
        let mut p = vgw.projection;
        p.w_axis.w = 1.0;
        // CodeWalker reads the matrix transposed (`DataReader.ReadMatrix`) and transposes it
        // back before inverting: in this crate's layout that is the plain inverse
        let m = p.inverse();
        // `MultiplyW`: divide by |w|
        let mw = |x: f32, y: f32| {
            let v = m * glam::Vec4::new(x, y, 0.0, 1.0);
            v.truncate() / v.w.abs()
        };
        let (w, h) = (vgw.shatter_map_width as f32, vgw.item_data_count as f32);
        outline([mw(0.0, 0.0), mw(0.0, h), mw(w, h), mw(w, 0.0)], &mut out);
        let Some(rows) = &vgw.shatter_map else {
            continue;
        };
        for (y, row) in rows.iter().enumerate() {
            for x in 0..vgw.shatter_map_width as i32 {
                let Some(v) = shatter_value(row, x) else {
                    continue;
                };
                let (fx, fy) = (x as f32, y as f32);
                out.quads.push((
                    [
                        mw(fx, fy),
                        mw(fx, fy + 1.0),
                        mw(fx + 1.0, fy + 1.0),
                        mw(fx + 1.0, fy),
                    ],
                    v,
                ));
            }
        }
    }
    out
}

/// The Vehicles window.
pub struct VehiclesViewer {
    ocx: OpenCtx,
    catalog: Option<Arc<VehicleCatalog>>,
    catalog_job: Option<Pending<VehicleCatalog>>,
    /// Filter typed into the model combo box.
    filter: String,
    selected: String,
    hd: bool,
    load: Option<Pending<LoadedVehicle>>,
    mod_jobs: Vec<(usize, Pending<Vec<Part>>)>,
    /// Bones turned off in the skin palettes of the vehicle's models (sorted).
    skin_hidden: Vec<String>,
    /// Models posed with the palette of `skin_hidden`.
    skin_posed: std::collections::HashSet<cw_render::ModelId>,
    /// A palette was applied at least once (so it is applied again when nothing is hidden).
    skin_active: bool,
    livery_job: Option<Pending<LoadedVehicle>>,
    wheel_jobs: Vec<Pending<Vec<Part>>>,
    state: Option<VehicleState>,
    colour_set: usize,
    body: u8,
    specular: u8,
    pearl: u8,
    wheel_colour: u8,
    /// Paint the body and wheels with the chosen colours (CodeWalker draws the model's own
    /// paint colour).
    paint_on: bool,
    livery: usize,
    viewport: Viewport3d,
    scene: Scene,
    framed: bool,
    pending: Option<String>,
    tab: Tab,
    panel_visible: bool,
    opts: Options,
    /// `lightdirx` / `lightdiry` (radians) while "Control light direction" is on.
    light_dir: (f32, f32),
    env_job: Option<Pending<EnvData>>,
    env: Option<EnvData>,
    status: String,
    errors: Vec<String>,
    drawn: usize,
}

impl VehiclesViewer {
    /// Create the window and read the vehicle catalog in the background.
    pub fn new(ctx: &egui::Context, ocx: &OpenCtx) -> Self {
        let catalog_job = ocx
            .manager
            .clone()
            .map(|m| Pending::spawn(ctx, "reading vehicles", move || Ok(load_catalog(&m))));
        let bc = ocx.supports_bc;
        let env_job = ocx.manager.clone().map(|m| {
            Pending::spawn(ctx, "loading timecycle and weather", move || {
                load_env(&m, bc)
            })
        });
        let mut viewport = Viewport3d::orbit();
        viewport.options.show_grid = false;
        Self {
            ocx: ocx.clone(),
            catalog: None,
            status: if catalog_job.is_some() {
                "Scanning...".into()
            } else {
                "Initialising".into()
            },
            catalog_job,
            filter: String::new(),
            selected: String::new(),
            hd: true,
            load: None,
            mod_jobs: Vec::new(),
            skin_hidden: Vec::new(),
            skin_posed: Default::default(),
            skin_active: false,
            livery_job: None,
            wheel_jobs: Vec::new(),
            state: None,
            colour_set: 0,
            body: 0,
            specular: 0,
            pearl: 0,
            wheel_colour: 0,
            paint_on: false,
            livery: 0,
            viewport,
            scene: Scene::default(),
            framed: false,
            pending: None,
            tab: Tab::Vehicle,
            panel_visible: true,
            opts: Options::default(),
            light_dir: (2.25, 0.65),
            env_job,
            env: None,
            errors: Vec::new(),
            drawn: 0,
        }
    }

    /// Select a vehicle by model name.
    #[allow(dead_code)] // kept as API
    pub fn select_vehicle(&mut self, name: &str) {
        self.pending = Some(name.to_string());
    }

    fn log_error(&mut self, cx: &mut ViewCtx<'_>, e: String) {
        cx.toasts.error(e.clone());
        self.errors.push(e);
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
        if !init.model_name.eq_ignore_ascii_case(&self.selected) {
            self.framed = false;
        }
        self.selected = init.model_name.clone();
        self.status = format!("Loading {}...", init.model_name);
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
                for p in m.parts.iter_mut() {
                    p.free(r);
                }
            }
            for p in st.wheel_parts.iter_mut() {
                p.free(r);
            }
        }
        self.state = None;
        self.skin_hidden.clear();
        self.skin_posed.clear();
        self.skin_active = false;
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
                        let text = cat.text(&vm.mod_shop_label);
                        let linked = vm
                            .linked_models
                            .iter()
                            .map(|l| {
                                let bone = kit
                                    .link_mods
                                    .iter()
                                    .find(|(m, _)| m.eq_ignore_ascii_case(l))
                                    .map(|(_, b)| b.clone())
                                    .filter(|b| !b.is_empty())
                                    .unwrap_or_else(|| vm.bone.clone());
                                (l.clone(), bone)
                            })
                            .collect();
                        mods.push(ModEntry {
                            kit: kit.kit_name.clone(),
                            linked,
                            label: if text.is_empty() {
                                vm.model_name.clone()
                            } else {
                                format!("{text} ({})", vm.model_name)
                            },
                            mod_type: vm.mod_type.clone(),
                            model: vm.model_name.clone(),
                            bone: vm.bone.clone(),
                            turn_off_bones: vm.turn_off_bones.clone(),
                            enabled: false,
                            loading: false,
                            parts: Vec::new(),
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
            .chain(data.bones.iter().map(|b| b.0.as_str()))
            .filter(|b| b.starts_with("extra_"))
            .map(|b| (b.to_string(), true))
            .collect();
        extras.sort();
        extras.dedup();
        self.colour_set = 0;
        self.livery = 0;
        self.state = Some(VehicleState {
            init,
            data,
            variation,
            kit_names,
            mods,
            wheel_sel: None,
            wheel_parts: Vec::new(),
            wheel_loading: false,
            extras,
        });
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
                    self.errors.extend(c.errors.iter().cloned());
                    // like `UpdateGlobalVehiclesUI`: the first vehicle of the sorted list
                    if self.pending.is_none() && self.selected.is_empty() {
                        self.pending = c.vehicles.first().map(|v| v.model_name.clone());
                    }
                    self.status = "Ready".into();
                    self.catalog = Some(Arc::new(c));
                }
                Err(e) => self.log_error(cx, e),
            }
        }
        if let Some(j) = &mut self.env_job
            && let Some(r) = j.poll()
        {
            self.env_job = None;
            match r {
                Ok(d) => {
                    if let Some(rd) = cx.renderer.as_deref_mut() {
                        rd.set_sky_textures(d.stars.as_ref(), d.moon.as_ref());
                    }
                    self.env = Some(d);
                }
                Err(e) => self.log_error(cx, e),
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
                    self.status = "Ready".into();
                }
                Err(e) => {
                    self.status = e.clone();
                    self.log_error(cx, e);
                }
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
                        // keep the checked state of the Models tree
                        if d.tree.len() == st.data.tree.len() {
                            for (n, o) in d.tree.iter_mut().zip(&st.data.tree) {
                                n.on = o.on;
                                for (ng, og) in n.geoms.iter_mut().zip(&o.geoms) {
                                    ng.on = og.on;
                                }
                            }
                        }
                        st.data = d;
                    }
                }
                Err(e) => self.log_error(cx, e),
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
            let mut err = None;
            if let Some(st) = self.state.as_mut()
                && let Some(m) = st.mods.get_mut(mi)
            {
                m.loading = false;
                match r {
                    Ok(mut parts) => {
                        // mod models are authored relative to the bone they attach to
                        for p in &mut parts {
                            let bone = p.tag.strip_prefix("modbone:").unwrap_or("");
                            if let Some((_, b)) = st.data.bones.iter().find(|b| b.0 == bone) {
                                p.transform = *b;
                            }
                        }
                        m.parts = parts;
                    }
                    Err(e) => {
                        m.enabled = false;
                        err = Some(e);
                    }
                }
            }
            if let Some(e) = err {
                self.log_error(cx, e);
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
            let mut err = None;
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
                    Err(e) => err = Some(e),
                }
                st.wheel_loading = !self.wheel_jobs.is_empty();
            }
            if let Some(e) = err {
                self.log_error(cx, e);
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
        // the mod kit livery that is fitted, if any
        let livery_mod = st
            .mods
            .iter()
            .find(|m| m.enabled && m.mod_type.contains("LIVERY"))
            .map(|m| m.model.clone());
        let livery = (!st.data.liveries.is_empty()).then_some(livery);
        self.livery_job = Some(Pending::spawn(ctx, "loading livery", move || {
            load_vehicle_livery(
                &mgr,
                &init.model_name,
                &init.txd_name,
                &cat.txd_parents,
                hd,
                bc,
                livery,
                livery_mod.as_deref(),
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
        let Some(ty) = st.mods.get(idx).map(|m| m.mod_type.clone()) else {
            return;
        };
        // one mod of a type (slot) at a time, like the mod shop
        if on {
            for m in st.mods.iter_mut().filter(|m| m.mod_type == ty) {
                m.enabled = false;
            }
        }
        let Some(m) = st.mods.get_mut(idx) else {
            return;
        };
        m.enabled = on;
        // a livery of the mod kit is a texture over the paint: the vehicle is loaded again
        if ty.contains("LIVERY") {
            self.set_livery(ctx);
            return;
        }
        if on && m.parts.is_empty() && !m.loading {
            m.loading = true;
            let mut names = vec![(m.model.clone(), m.bone.clone())];
            names.extend(m.linked.iter().cloned());
            self.mod_jobs.push((
                idx,
                Pending::spawn(ctx, "loading mod", move || {
                    let dicts = [txd, model, "vehshare".to_string()];
                    let mut parts = Vec::new();
                    for (i, (name, bone)) in names.iter().enumerate() {
                        match load_mod_part(&mgr, name, &dicts, bc) {
                            Ok(mut p) => {
                                p.tag = format!("modbone:{}", bone.to_ascii_lowercase());
                                parts.push(p);
                            }
                            // a missing linked model does not stop the mod itself
                            Err(e) if i == 0 => return Err(e),
                            Err(_) => {}
                        }
                    }
                    Ok(parts)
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
        let slots = st.data.wheel_slots.clone();
        let stock = st.data.wheel_size;
        let name = w.wheel_name.clone();
        st.wheel_loading = true;
        self.wheel_jobs.clear();
        self.wheel_jobs
            .push(Pending::spawn(ctx, "loading wheel", move || {
                let mut parts = Vec::new();
                for (b, m) in slots {
                    let mut p = load_mod_part(&mgr, &name, &txd, bc)?;
                    // fitted to the size of the stock wheel
                    let scale = match (stock, model_diameter(&p.conv)) {
                        (Some(a), Some(b)) => a / b,
                        _ => 1.0,
                    };
                    p.transform = m * Mat4::from_scale(Vec3::splat(scale));
                    p.tag = format!("wheel:{b}");
                    parts.push(p);
                }
                Ok(parts)
            }));
    }

    /// The tools panel: the hide button, CodeWalker's tabs, this port's tabs and the selected
    /// tab.
    fn tools_panel(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        // like CodeWalker, the hide button sits above the tab control
        ui.horizontal(|ui| {
            ui.weak("Tools");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button(">>")
                    .on_hover_text("Hide the tools panel")
                    .clicked()
                {
                    self.panel_visible = false;
                }
            });
        });
        tab_bar(ui, &mut self.tab, &TABS, None);
        ui.add_space(2.0);
        tab_bar(
            ui,
            &mut self.tab,
            &EXTRA_TABS,
            Some("Not in CodeWalker's Vehicle Viewer"),
        );
        ui.separator();
        match self.tab {
            t
            @ (Tab::Paint | Tab::Liveries | Tab::Mods | Tab::Wheels | Tab::Extras | Tab::Info) => {
                super::panel_scroll(ui, ("veh_tab_custom", t), |ui| self.custom_tab(ui, t))
            }
            Tab::Vehicle => super::panel_scroll(ui, "veh_tab_vehicle", |ui| self.vehicle_tab(ui)),
            Tab::Models => super::panel_scroll(ui, "veh_tab_models", |ui| self.models_tab(ui)),
            Tab::Textures => {
                super::panel_scroll(ui, "veh_tab_textures", |ui| self.textures_tab(ui, cx))
            }
            Tab::Details => super::panel_scroll(ui, "veh_tab_details", |ui| self.details_tab(ui)),
            Tab::Options => {
                super::panel_scroll(ui, "veh_tab_options", |ui| self.options_tab(ui, cx))
            }
        }
    }

    /// Vehicle tab: model combo, make, name, high detail fragment, convertible roof.
    fn vehicle_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut pick: Option<String> = None;
        let (make, name) = match (&self.state, &self.catalog) {
            (Some(st), Some(cat)) => (
                cat.text(&st.init.vehicle_make_name),
                cat.text(&st.init.game_name),
            ),
            _ => ("-".to_string(), "-".to_string()),
        };
        egui::Grid::new("veh_vehicle_grid")
            .num_columns(2)
            .spacing([8.0, 8.0])
            .show(ui, |ui| {
                ui.label("Model:");
                let w = ui.available_width().max(120.0);
                egui::ComboBox::from_id_salt("veh_model_combo")
                    .selected_text(self.selected.clone())
                    .width(w)
                    .height(420.0)
                    .show_ui(ui, |ui| {
                        let Some(cat) = &self.catalog else {
                            ui.label("Scanning...");
                            return;
                        };
                        ui.text_edit_singleline(&mut self.filter).request_focus();
                        let f = self.filter.to_ascii_lowercase();
                        let list: Vec<&str> = cat
                            .vehicles
                            .iter()
                            .map(|v| v.model_name.as_str())
                            .filter(|n| f.is_empty() || n.to_ascii_lowercase().contains(&f))
                            .collect();
                        egui::ScrollArea::vertical()
                            .id_salt("veh_model_list")
                            .max_height(380.0)
                            .show_rows(ui, 18.0, list.len(), |ui, range| {
                                for n in &list[range] {
                                    if ui
                                        .selectable_label(
                                            n.eq_ignore_ascii_case(&self.selected),
                                            *n,
                                        )
                                        .clicked()
                                    {
                                        pick = Some(n.to_string());
                                    }
                                }
                            });
                    });
                ui.end_row();
                ui.label("Make:");
                ui.label(make);
                ui.end_row();
                ui.label("Name:");
                ui.label(name);
                ui.end_row();
            });
        ui.add_space(4.0);
        let hd_before = self.hd;
        ui.horizontal(|ui| {
            ui.add_space(46.0);
            ui.checkbox(&mut self.hd, "High detail fragment");
        });
        if let Some(n) = pick {
            self.filter.clear();
            self.start_load(&ctx, &n);
        } else if hd_before != self.hd && !self.selected.is_empty() {
            let n = self.selected.clone();
            self.start_load(&ctx, &n);
        }
        if self.load.is_some() || self.catalog_job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&self.status);
            });
        }
        // ConvRoofPanel: shown for vehicles with a convertible roof animation
        if let Some(st) = &self.state {
            let dict = st.init.anim_conv_roof_dict_name.trim();
            if !dict.is_empty() && !dict.eq_ignore_ascii_case("null") {
                ui.add_space(10.0);
                ui.group(|ui| {
                    ui.label("Convertible Roof");
                    egui::Grid::new("veh_roof_grid")
                        .num_columns(2)
                        .show(ui, |ui| {
                            ui.label("Clip dict:");
                            ui.label(dict);
                            ui.end_row();
                            ui.label("Clip:");
                            ui.label(&st.init.anim_conv_roof_name);
                            ui.end_row();
                        });
                    ui.add_enabled(false, egui::Button::new("Play"))
                        .on_disabled_hover_text(NOT_IMPLEMENTED);
                });
            }
        }
    }

    /// The tabs of this port that CodeWalker's window does not have: Paint, Liveries, Mods,
    /// Wheels, Extras and Info (the vehicles.meta data and the files used).
    fn custom_tab(&mut self, ui: &mut egui::Ui, tab: Tab) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        let cat = self.catalog.clone();
        let mut colour_changed = false;
        let mut livery_changed = false;
        let mut mod_toggle: Vec<(usize, bool)> = Vec::new();
        let mut wheel_pick: Option<Option<usize>> = None;
        let (Some(st), Some(cat)) = (self.state.as_mut(), cat.as_ref()) else {
            return;
        };
        match tab {
            Tab::Paint => {
                ui.checkbox(&mut self.paint_on, "Apply paint colours")
                    .on_hover_text("Off: the model's own paint colour, like CodeWalker");
                ui.add_space(4.0);
                ui.add_enabled_ui(self.paint_on, |ui| {
                    egui::Grid::new("veh_paint_grid")
                        .num_columns(2)
                        .spacing([8.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Colour set:");
                            if let Some(v) = &st.variation {
                                let n = v.colors.len();
                                let mut cs = self.colour_set;
                                egui::ComboBox::from_id_salt("colset")
                                    .selected_text(format!("{} / {n}", cs + 1))
                                    .show_ui(ui, |ui| {
                                        for (i, set) in v.colors.iter().enumerate() {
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
                            } else {
                                ui.label("(no carvariations entry)");
                            }
                            ui.end_row();
                            for (label, val) in [
                                ("Body", &mut self.body),
                                ("Specular", &mut self.specular),
                                ("Pearl", &mut self.pearl),
                                ("Wheels", &mut self.wheel_colour),
                            ] {
                                ui.label(format!("{label}:"));
                                ui.horizontal(|ui| palette_combo(ui, cat, label, val));
                                ui.end_row();
                            }
                        });
                });
            }
            Tab::Liveries => {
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
                // Two kinds of livery: numbered textures of the vehicle's own dictionary
                // (`<name>_sign_1`...) and the mod kit's livery models (`VMT_LIVERY_MOD`).
                let textures = st
                    .data
                    .liveries
                    .iter()
                    .map(|g| g.variants.len())
                    .max()
                    .unwrap_or(0);
                let liveries: Vec<String> = (0..textures.max(liveries.len()))
                    .map(|i| {
                        let t = liveries.get(i).map(|l| cat.text(l)).unwrap_or_default();
                        if !t.is_empty() {
                            t
                        } else {
                            liveries
                                .get(i)
                                .filter(|l| !l.is_empty())
                                .cloned()
                                .unwrap_or_else(|| format!("Livery {}", i + 1))
                        }
                    })
                    .collect();
                let livery_mods: Vec<usize> = (0..st.mods.len())
                    .filter(|&i| st.mods[i].mod_type.contains("LIVERY"))
                    .collect();
                if liveries.is_empty() && livery_mods.is_empty() {
                    ui.weak("This vehicle has no liveries.");
                } else if !liveries.is_empty() && st.data.liveries.is_empty() {
                    ui.weak("No numbered livery textures found in the vehicle's ytd.");
                }
                if !livery_mods.is_empty() {
                    let fitted = livery_mods.iter().copied().find(|&i| st.mods[i].enabled);
                    if ui.radio(fitted.is_none(), "None").clicked()
                        && let Some(i) = fitted
                    {
                        mod_toggle.push((i, false));
                    }
                    for &i in &livery_mods {
                        let m = &st.mods[i];
                        let lbl = if m.loading {
                            format!("{} (loading...)", m.label)
                        } else {
                            m.label.clone()
                        };
                        if ui.radio(m.enabled, lbl).clicked() && !m.enabled {
                            mod_toggle.push((i, true));
                        }
                    }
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
            }
            Tab::Mods => {
                if st.mods.is_empty() {
                    ui.weak("This vehicle has no mod kit parts.");
                }
                for k in &st.kit_names {
                    ui.label(k);
                }
                // one slot per mod type, in the kit's order: stock or one of the slot's mods
                let mut types: Vec<&str> = Vec::new();
                for m in &st.mods {
                    // livery models are picked on the Liveries tab
                    if !m.mod_type.contains("LIVERY") && !types.contains(&m.mod_type.as_str()) {
                        types.push(&m.mod_type);
                    }
                }
                for ty in types {
                    let fitted = st.mods.iter().position(|m| m.mod_type == ty && m.enabled);
                    let count = st.mods.iter().filter(|m| m.mod_type == ty).count();
                    let title = match fitted {
                        Some(i) => {
                            format!("{} ({count}): {}", mod_type_label(ty), st.mods[i].label)
                        }
                        None => format!("{} ({count})", mod_type_label(ty)),
                    };
                    egui::CollapsingHeader::new(title)
                        .id_salt(("veh_mod_type", ty))
                        .show(ui, |ui| {
                            if ui.radio(fitted.is_none(), "Stock").clicked()
                                && let Some(i) = fitted
                            {
                                mod_toggle.push((i, false));
                            }
                            for (i, m) in st.mods.iter().enumerate() {
                                if m.mod_type != ty {
                                    continue;
                                }
                                let lbl = if m.loading {
                                    format!("{} (loading...)", m.label)
                                } else {
                                    m.label.clone()
                                };
                                let r = ui.radio(m.enabled, lbl).on_hover_text(format!(
                                    "Bone: {}\nTurns off: {}\nLinked models: {}",
                                    m.bone,
                                    m.turn_off_bones.join(", "),
                                    m.linked
                                        .iter()
                                        .map(|l| l.0.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                                if r.clicked() && !m.enabled {
                                    mod_toggle.push((i, true));
                                }
                            }
                        });
                }
            }
            Tab::Wheels => {
                let wt = WHEEL_TYPES
                    .iter()
                    .position(|w| w.eq_ignore_ascii_case(&st.init.wheel_type));
                let wl = wt.and_then(|w| cat.wheels.get(w)).filter(|l| !l.is_empty());
                ui.horizontal(|ui| {
                    ui.label("Wheel type:");
                    ui.label(&st.init.wheel_type);
                });
                match wl {
                    None => {
                        ui.weak("No wheels of this type in carcols.");
                    }
                    Some(wl) => {
                        ui.horizontal(|ui| {
                            ui.label("Wheels:");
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
                        });
                        ui.weak(format!("{} wheels", wl.len()));
                    }
                }
            }
            Tab::Extras => {
                if st.extras.is_empty() {
                    ui.weak("This vehicle has no extras.");
                }
                for (n, on) in st.extras.iter_mut() {
                    ui.checkbox(on, n.as_str());
                }
            }
            Tab::Info => {
                ui.label(&st.data.yft_path);
                ui.label(&st.data.texture_summary);
                if !st.data.missing_textures.is_empty() {
                    ui.collapsing("Missing textures", |ui| {
                        for t in &st.data.missing_textures {
                            ui.colored_label(egui::Color32::LIGHT_RED, t);
                        }
                    });
                }
                ui.add_space(6.0);
                info_panel(ui, &st.init, cat);
            }
            _ => {}
        }
        if colour_changed {
            self.apply_colour_set();
        }
        if livery_changed {
            self.set_livery(ctx);
        }
        for (i, on) in mod_toggle {
            self.enable_mod(ctx, i, on);
        }
        if let Some(w) = wheel_pick {
            self.set_wheel(ctx, cat, w);
        }
    }

    /// Models tab (`ModelsTreeView`): every model of the main drawable, the physics children
    /// and the drawable array with check boxes; unchecked models and geometries are hidden.
    fn models_tab(&mut self, ui: &mut egui::Ui) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        for (i, m) in st.data.tree.iter_mut().enumerate() {
            let id = ui.make_persistent_id(("veh_models_node", i));
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                .show_header(ui, |ui| {
                    ui.checkbox(&mut m.on, &m.label);
                })
                .body(|ui| {
                    for g in m.geoms.iter_mut() {
                        ui.checkbox(&mut g.on, &g.label);
                    }
                });
        }
    }

    /// Textures tab: "Open texture viewer" and the textures of every geometry.
    fn textures_tab(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ytd = self.state.as_ref().and_then(|st| {
            let txd = if st.init.txd_name.is_empty() {
                &st.init.model_name
            } else {
                &st.init.txd_name
            };
            let mgr = self.ocx.manager.as_ref()?;
            best_entry(mgr, &format!("{}.ytd", txd.to_ascii_lowercase()))
        });
        if ui
            .add_enabled(ytd.is_some(), egui::Button::new("Open texture viewer"))
            .on_hover_text("Open the vehicle's texture dictionary")
            .clicked()
            && let Some(e) = ytd
        {
            cx.actions.push(super::AppAction::Open(
                crate::filetype::FileSource::Entry(e),
                crate::filetype::ViewMode::Texture,
            ));
        }
        ui.add_space(4.0);
        let Some(st) = self.state.as_ref() else {
            return;
        };
        for (i, m) in st.data.tree.iter().enumerate() {
            let id = ui.make_persistent_id(("veh_tex_node", i));
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                .show_header(ui, |ui| {
                    ui.label(&m.label);
                })
                .body(|ui| {
                    for (gi, g) in m.geoms.iter().enumerate() {
                        if g.textures.is_empty() {
                            ui.label(&g.label);
                            continue;
                        }
                        let gid = ui.make_persistent_id(("veh_tex_geom", i, gi));
                        egui::collapsing_header::CollapsingState::load_with_default_open(
                            ui.ctx(),
                            gid,
                            true,
                        )
                        .show_header(ui, |ui| {
                            ui.label(&g.label);
                        })
                        .body(|ui| {
                            for t in &g.textures {
                                ui.label(t);
                            }
                        });
                    }
                });
        }
    }

    /// Details tab (`DetailsPropertyGrid`): the properties of the main drawable.
    fn details_tab(&mut self, ui: &mut egui::Ui) {
        let Some(st) = self.state.as_ref() else {
            return;
        };
        egui::Grid::new("veh_details")
            .num_columns(2)
            .striped(true)
            .show(ui, |ui| {
                for (k, v) in &st.data.details {
                    ui.label(k);
                    ui.add(egui::Label::new(v).wrap());
                    ui.end_row();
                }
            });
    }

    /// Options tab, in CodeWalker's order.
    fn options_tab(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let line = cx
            .renderer
            .as_ref()
            .is_some_and(|r| r.supports_polygon_line());
        let o = &mut self.opts;
        let todo = |ui: &mut egui::Ui, v: &mut bool, text: &str| {
            ui.add_enabled(false, egui::Checkbox::new(v, text))
                .on_disabled_hover_text(NOT_IMPLEMENTED);
        };
        ui.checkbox(&mut o.hdr, "HDR rendering");
        ui.checkbox(&mut o.shadows, "Shadows");
        ui.checkbox(&mut o.skydome, "Skydome");
        ui.checkbox(&mut o.control_light_dir, "Control light direction")
            .on_hover_text("Right-drag in the view to turn the light");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Time of day:");
            ui.label(time_label(o.time_of_day));
        });
        ui.add_enabled(
            !o.control_light_dir,
            egui::Slider::new(&mut o.time_of_day, 0..=1440).show_value(false),
        );
        ui.add_space(4.0);
        ui.checkbox(&mut o.collision, "Show collision meshes");
        ui.add_enabled(
            line,
            egui::Checkbox::new(&mut self.viewport.options.wireframe, "Wireframe"),
        );
        todo(ui, &mut o.anisotropic, "Anisotropic filtering");
        todo(ui, &mut o.hd_textures, "HD textures");
        ui.add_space(6.0);
        egui::Grid::new("veh_render_opts")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Render mode:");
                if let Some(i) = combo_str(ui, "veh_render_mode", &RENDER_MODES, o.render_mode) {
                    o.render_mode = i;
                }
                ui.end_row();
                // like CodeWalker, the two combos are only enabled by the Single texture mode
                let single = o.render_mode == 1;
                ui.label("Tex sampler:");
                ui.add_enabled_ui(single, |ui| {
                    if let Some(i) = combo_str(
                        ui,
                        "veh_tex_sampler",
                        &cw_render::TEXTURE_SAMPLERS,
                        o.tex_sampler,
                    ) {
                        o.tex_sampler = i;
                    }
                });
                ui.end_row();
                ui.label("Tex coords:");
                ui.add_enabled_ui(single, |ui| {
                    if let Some(i) = combo_str(ui, "veh_tex_coords", &TEX_COORDS, o.tex_coords) {
                        o.tex_coords = i;
                    }
                });
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.checkbox(&mut o.grid, "Grid");
        egui::Grid::new("veh_grid_opts")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Grid unit size:");
                if let Some(i) = combo_str(ui, "veh_grid_size", &GRID_SIZES, o.grid_size) {
                    o.grid_size = i;
                }
                ui.end_row();
                ui.label("Grid count:");
                if let Some(i) = combo_str(ui, "veh_grid_count", &GRID_COUNTS, o.grid_count) {
                    o.grid_count = i;
                }
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.checkbox(&mut o.skeletons, "Show Skeletons");
        ui.checkbox(&mut o.shatter_maps, "Show Window Shatter Maps");
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.status_bar, "Status bar");
            ui.checkbox(&mut o.error_console, "Error console");
        });
    }

    /// Push the Options tab into the viewport options.
    fn apply_options(&mut self) {
        let o = &self.opts;
        let vo = &mut self.viewport.options;
        vo.show_grid = false;
        vo.show_sky = o.skydome;
        // vertex normals are a shading mode, the other modes have their own render pipelines
        vo.render_mode = render_mode_of(o.render_mode).unwrap_or_default();
        vo.texture_sampler = o.tex_sampler.min(cw_render::TEXTURE_SAMPLERS.len() - 1);
        vo.texture_coord = o.tex_coords.min(2) as u32 + 1;
        vo.shading = if o.render_mode == 2 {
            Shading::Normals
        } else {
            Shading::Lit
        };
        vo.textured = true;
        // used only until the timecycle is loaded (then the environment's sun is used)
        if o.control_light_dir {
            let (az, el) = self.light_dir;
            vo.sun_dir = Vec3::new(az.cos() * el.cos(), az.sin() * el.cos(), el.sin());
        } else {
            vo.sun_dir = crate::world::sun_direction(o.time_of_day as f32 / 60.0);
        }
    }

    /// The environment of this frame (`Renderer.Update` + `RenderSkyAndClouds` of the
    /// Vehicle Viewer): timecycle at the "Time of day", weather, sun / moon light, skydome
    /// without clouds and moon (`renderclouds` / `rendermoon` are off), HDR and shadows.
    fn environment(&mut self, dt: f32) -> Option<cw_render::Environment> {
        use crate::world::env_panel::{EnvOptions, build_environment};
        use cw_world::weather::{GlobalLights, LightingOptions};
        let d = self.env.as_mut()?;
        let o = &self.opts;
        let hour = o.time_of_day as f32 / 60.0;
        d.timecycle.set_time(hour);
        d.weather.update(dt, &d.timecycle);
        let lo = LightingOptions {
            control_light_dir: o.control_light_dir,
            light_dir_x: self.light_dir.0,
            light_dir_y: self.light_dir.1,
            hdr: o.hdr,
            ..LightingOptions::default()
        };
        let lights = GlobalLights::compute(&d.timecycle, &d.weather, hour, &lo);
        let eo = EnvOptions {
            skydome: o.skydome,
            shadows: o.shadows,
            hdr: o.hdr,
            moon: false,
            // `VehicleForm`: "shaders.deferred = false; //no point using this here yet"
            deferred: false,
            clouds: "None".into(),
            control_light_dir: o.control_light_dir,
            light_dir_x: self.light_dir.0.to_degrees(),
            light_dir_y: self.light_dir.1.to_degrees(),
            ..EnvOptions::default()
        };
        Some(build_environment(&d.weather.current_values, &lights, &eo))
    }

    /// The grid lines of `UpdateGridVerts`.
    fn add_grid(&mut self) {
        let size: f32 = GRID_SIZES[self.opts.grid_size.min(3)]
            .parse()
            .unwrap_or(1.0);
        let count: i32 = GRID_COUNTS[self.opts.grid_count.min(3)]
            .parse()
            .unwrap_or(40);
        let s = size * count as f32 * 0.5;
        const GRAY: [u8; 4] = [105, 105, 105, 255];
        const BLACK: [u8; 4] = [0, 0, 0, 255];
        const RED: [u8; 4] = [139, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 100, 0, 255];
        // minor lines first, the main lines last so they are on top
        for main in [false, true] {
            for i in 0..=count {
                if (i % 10 == 0) != main {
                    continue;
                }
                let o = size * i as f32 - s;
                let (cx, cy) = if !main {
                    (GRAY, GRAY)
                } else if o == 0.0 {
                    (RED, GREEN)
                } else {
                    (BLACK, BLACK)
                };
                self.scene
                    .add_line(Vec3::new(o, -s, 0.0), Vec3::new(o, s, 0.0), cy);
                self.scene
                    .add_line(Vec3::new(-s, o, 0.0), Vec3::new(s, o, 0.0), cx);
            }
        }
    }

    /// Build the scene of the vehicle (`Renderer.RenderVehicle`).
    fn build_scene(&mut self, renderer: &mut Renderer) -> Aabb {
        self.scene.clear();
        let mut bounds = Aabb::EMPTY;
        let cat = self.catalog.clone();
        let paint_on = self.paint_on;
        if let Some(st) = self.state.as_mut() {
            let pal = |i: u8| {
                cat.as_ref()
                    .and_then(|c| c.colors.get(i as usize))
                    .map(colour_tint)
                    .unwrap_or([1.0; 4])
            };
            let (body, wheelc) = if paint_on {
                (pal(self.body), pal(self.wheel_colour))
            } else {
                ([1.0; 4], [1.0; 4])
            };
            let extras_off: Vec<&str> = st
                .extras
                .iter()
                .filter(|(_, on)| !on)
                .map(|(n, _)| n.as_str())
                .collect();
            // bones turned off: unchecked extras and the `turnOffBones` of the fitted mods
            let mut hidden_bones: Vec<String> = extras_off.iter().map(|b| b.to_string()).collect();
            for m in st
                .mods
                .iter()
                .filter(|m| m.enabled && (!m.parts.is_empty() || m.mod_type.contains("LIVERY")))
            {
                hidden_bones.extend(m.turn_off_bones.iter().map(|b| b.to_ascii_lowercase()));
            }
            hidden_bones.sort();
            hidden_bones.dedup();
            // The body is one skinned model: a turned off bone is scaled to nothing in the
            // skin palette (identity = the bind pose). Posed again whenever the set changes.
            if hidden_bones != self.skin_hidden {
                self.skin_hidden = hidden_bones.clone();
                self.skin_posed.clear();
                self.skin_active = true;
            }
            let palette: Option<Vec<Mat4>> = self.skin_active.then(|| {
                st.data
                    .bones
                    .iter()
                    .map(|(n, _)| {
                        if hidden_bones.contains(n) {
                            Mat4::ZERO
                        } else {
                            Mat4::IDENTITY
                        }
                    })
                    .collect()
            });
            let wheels_custom = st.wheel_sel.is_some() && !st.wheel_parts.is_empty();
            let data = &mut st.data;
            let tree = &data.tree;
            let copy_of = &data.copy_of;
            let bones = &data.bones;
            for (pi, p) in data.parts.iter_mut().enumerate() {
                let bone = p.tag.strip_prefix("bone:").unwrap_or("");
                let hide = hidden_bones.iter().any(|b| b == bone)
                    || (wheels_custom && bone.starts_with("wheel_"));
                if hide || !p.visible {
                    continue;
                }
                let is_wheel = bone.starts_with("wheel_");
                let tint = move |s: &str| {
                    if s.starts_with("vehicle_paint") {
                        if is_wheel { wheelc } else { body }
                    } else {
                        [1.0; 4]
                    }
                };
                // a wheel copy follows the check boxes of the wheel it was copied from
                let flags = copy_of
                    .iter()
                    .find(|(c, _)| *c == pi)
                    .map_or(pi, |(_, s)| *s);
                // models without a tree node (cloth, damaged drawables) are all drawn: the
                // Vehicle Viewer draws every model of every LOD that is not unchecked
                let nodes: Vec<&TreeModel> = tree.iter().filter(|t| t.part == flags).collect();
                let in_tree = !nodes.is_empty();
                for lod in 0..4 {
                    if p.conv.lods[lod].is_empty()
                        || (in_tree && !nodes.iter().any(|t| t.lod == lod && t.on))
                    {
                        continue;
                    }
                    p.ensure_lod_uploaded(renderer, lod);
                    if let Some(pal) = &palette {
                        for g in &p.geoms[lod] {
                            if let Some(id) = g.id
                                && self.skin_posed.insert(id)
                            {
                                renderer.set_skin_pose(id, pal);
                            }
                        }
                    }
                    let models = &p.conv.lods[lod];
                    let keep = |mi: usize, gi: usize| {
                        // a rigid model bound to a turned off bone
                        let off = models.get(mi).is_some_and(|m| {
                            !m.is_skin
                                && bones
                                    .get(m.bone_index as usize)
                                    .is_some_and(|b| hidden_bones.contains(&b.0))
                        });
                        !off && (!in_tree
                            || nodes.iter().any(|t| {
                                t.lod == lod
                                    && t.model == mi
                                    && t.on
                                    && t.geoms.get(gi).is_none_or(|g| g.on)
                            }))
                    };
                    p.add_geoms_to_scene(
                        renderer,
                        &mut self.scene,
                        Mat4::IDENTITY,
                        lod,
                        &keep,
                        &tint,
                        &mut bounds,
                    );
                }
            }
            for m in st.mods.iter_mut().filter(|m| m.enabled) {
                for p in m.parts.iter_mut() {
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
            if self.opts.skeletons {
                for (a, b) in &st.data.skeleton_lines {
                    self.scene.add_line(*a, *b, [255, 120, 255, 255]);
                }
            }
            if self.opts.collision {
                for t in &st.data.collision {
                    let c = collision_colour(t, [255, 140, 40, 110]);
                    self.scene.add_triangle(t[0], t[1], t[2], c);
                }
            }
            if self.opts.shatter_maps {
                let sm = &st.data.shatter;
                for (a, b) in &sm.lines {
                    self.scene.add_line(*a, *b, [0, 0, 255, 255]);
                }
                for (c, v) in &sm.quads {
                    let col = [*v, *v, *v, 127];
                    self.scene.add_triangle(c[0], c[1], c[2], col);
                    self.scene.add_triangle(c[0], c[2], c[3], col);
                }
            }
        }
        self.drawn = self.scene.instances.len();
        if self.opts.grid {
            self.add_grid();
        }
        bounds
    }
}

/// A tab bar of equal width tabs that wraps into balanced rows when the panel is narrow (no
/// tab is ever clipped). The selected tab is filled with the selection colour.
fn tab_bar(ui: &mut egui::Ui, cur: &mut Tab, items: &[(Tab, &str)], hover: Option<&str>) {
    const GAP: f32 = 2.0;
    const HEIGHT: f32 = 24.0;
    let pad = ui.spacing().button_padding.x * 2.0 + 6.0;
    let widest = items
        .iter()
        .map(|(_, n)| {
            egui::WidgetText::from(*n)
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Button,
                )
                .size()
                .x
        })
        .fold(0.0f32, f32::max)
        + pad;
    let avail = ui.available_width();
    let n = items.len().max(1);
    let fit = (((avail + GAP) / (widest + GAP)).floor() as usize).clamp(1, n);
    // as many rows as needed, then as few columns as fill them evenly
    let rows = n.div_ceil(fit);
    let cols = n.div_ceil(rows);
    let w = ((avail - GAP * (cols - 1) as f32) / cols as f32).max(widest.min(avail));
    ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
    for row in items.chunks(cols) {
        ui.horizontal(|ui| {
            for (t, name) in row {
                let sel = *cur == *t;
                let text = if sel {
                    egui::RichText::new(*name).strong()
                } else {
                    egui::RichText::new(*name)
                };
                let mut r = ui.add_sized(
                    [w, HEIGHT],
                    egui::Button::selectable(sel, text).corner_radius(4.0),
                );
                if let Some(h) = hover {
                    r = r.on_hover_text(h);
                }
                if r.clicked() {
                    *cur = *t;
                }
            }
        });
    }
}

/// A combo box of fixed strings; returns the picked index.
fn combo_str(ui: &mut egui::Ui, id: &str, items: &[&str], cur: usize) -> Option<usize> {
    let mut pick = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(items.get(cur).copied().unwrap_or(""))
        .width(130.0)
        .show_ui(ui, |ui| {
            for (i, n) in items.iter().enumerate() {
                if ui.selectable_label(i == cur, *n).clicked() {
                    pick = Some(i);
                }
            }
        });
    pick
}

/// `VMT_BUMPER_F` -> `Bumper f`.
fn mod_type_label(ty: &str) -> String {
    let s = ty
        .strip_prefix("VMT_")
        .unwrap_or(ty)
        .replace('_', " ")
        .to_lowercase();
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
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

/// A palette colour combo box with a swatch of the current colour.
fn palette_combo(ui: &mut egui::Ui, cat: &VehicleCatalog, label: &str, val: &mut u8) {
    let cur = cat.colors.get(*val as usize);
    let text = cur
        .map(|c| format!("{} {}", val, c.color_name.trim()))
        .unwrap_or_else(|| val.to_string());
    if let Some(c) = cur {
        let [r, g, b, _] = c.rgba();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 2.0, egui::Color32::from_rgb(r, g, b));
    }
    egui::ComboBox::from_id_salt(("pal", label))
        .selected_text(text)
        .height(300.0)
        .show_ui(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("pal_list", label))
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
}

/// The vehicles.meta entry of the vehicle.
fn info_panel(ui: &mut egui::Ui, i: &VehicleInitData, _cat: &VehicleCatalog) {
    ui.strong("vehicles.meta");
    egui::Grid::new("vinfo")
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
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
}

impl Viewer for VehiclesViewer {
    fn title(&self) -> String {
        "Vehicles".to_string()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, cx);
        self.apply_options();
        if self.opts.status_bar {
            egui::Panel::bottom("vehicles_status").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(&self.status);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(format!("Drawn: {} geom", self.drawn));
                    });
                });
            });
        }
        if self.opts.error_console {
            egui::Panel::bottom("vehicles_console")
                .resizable(true)
                .default_size(110.0)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("vehicles_console_scroll")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for e in &self.errors {
                                ui.label(e);
                            }
                        });
                });
        }
        if self.panel_visible {
            egui::Panel::right("vehicles_side")
                .resizable(true)
                .default_size(300.0)
                .size_range(220.0..=900.0)
                .show(ui, |ui| self.tools_panel(ui, cx));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(renderer) = cx.renderer.as_deref_mut() else {
                ui.label("3D rendering is not available (no wgpu device).");
                return;
            };
            if self.ocx.manager.is_none() {
                ui.label("No game loaded: load a game folder to browse vehicles.");
                return;
            }
            let bounds = self.build_scene(renderer);
            if !self.framed && bounds.is_valid() {
                self.framed = true;
                frame(&mut self.viewport, &bounds);
            }
            // the renderer's environment is shared with the other views: use this view's for
            // its own frame only
            let dt = ui.input(|i| i.stable_dt).min(0.1);
            let env = self.environment(dt);
            let prev = renderer.environment().cloned();
            renderer.set_environment(env);
            let out = self.viewport.show(ui, renderer, &self.scene);
            renderer.set_environment(prev);
            if out.right_down {
                // `VehicleForm.OnMouseMove`: right drag turns the light, or else the time of day
                let d = ui.input(|i| i.pointer.delta());
                if self.opts.control_light_dir {
                    const SENSITIVITY: f32 = 0.005; // `CameraSensitivity`
                    self.light_dir.0 += d.x * SENSITIVITY;
                    self.light_dir.1 += d.y * SENSITIVITY;
                } else if d != egui::Vec2::ZERO {
                    // (dx - dy) / 30 hours
                    let mins = self.opts.time_of_day as f32 + (d.x - d.y) * 2.0;
                    self.opts.time_of_day = mins.round().rem_euclid(1440.0) as i32;
                }
            }
            if !self.panel_visible {
                let rect = out.rect;
                egui::Area::new(egui::Id::unique("vehicles_show_tools"))
                    .fixed_pos(egui::pos2(rect.max.x - 34.0, rect.min.y + 6.0))
                    .order(egui::Order::Middle)
                    .show(&ctx, |ui| {
                        if ui
                            .button("<<")
                            .on_hover_text("Show the tools panel")
                            .clicked()
                        {
                            self.panel_visible = true;
                        }
                    });
            }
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
        let a = load_vehicle_livery(&mgr, "bati2", "bati2", &parents, false, true, Some(0), None)
            .unwrap();
        let b = load_vehicle_livery(&mgr, "bati2", "bati2", &parents, false, true, Some(2), None)
            .unwrap();
        println!("groups {:?}", a.liveries);
        println!("keys0 {:?}\nkeys2 {:?}", key(&a), key(&b));
        assert!(!a.liveries.is_empty());
        assert_ne!(key(&a), key(&b));
    }

    /// The adder has a model for `wheel_lf` only: the other three wheels are copies of it,
    /// the right hand side ones turned around; the Models tree checks only high detail models.
    #[test]
    #[ignore = "needs the game"]
    fn adder_draws_four_wheels() {
        let Some(mgr) = manager() else { return };
        let v = load_vehicle(&mgr, "adder", "adder", &HashMap::new(), true, true).unwrap();
        let mut wheels: Vec<(String, Mat4)> = v
            .parts
            .iter()
            .filter_map(|p| {
                p.tag
                    .strip_prefix("bone:")
                    .map(|b| (b.to_string(), p.transform))
            })
            .filter(|(b, _)| b.starts_with("wheel_"))
            .collect();
        wheels.sort_by(|a, b| a.0.cmp(&b.0));
        let names: Vec<&str> = wheels.iter().map(|w| w.0.as_str()).collect();
        assert_eq!(names, ["wheel_lf", "wheel_lr", "wheel_rf", "wheel_rr"]);
        assert_eq!(v.copy_of.len(), 3);
        for (b, m) in &wheels {
            let right = b.starts_with("wheel_r");
            assert_eq!(m.x_axis.x < 0.0, right, "{b}");
            assert_eq!(m.w_axis.x > 0.0, right, "{b}");
        }
        assert_eq!(v.wheel_slots.len(), 4);
        // CodeWalker's placement: frag transform + PositionOffset (wheel_rf of the adder_hi)
        let rf = wheels.iter().find(|w| w.0 == "wheel_rf").unwrap().1;
        let want = Vec3::new(0.8009864, 1.4184316 - 0.025919694, -0.22707745 - 0.01816455);
        assert!((rf.w_axis.truncate() - want).length() < 1e-4, "{rf:?}");
        // the main drawable has a model transform for every model
        let main = v.parts.iter().find(|p| p.tag == "main").unwrap();
        for l in 0..4 {
            assert_eq!(main.model_transforms[l].len(), main.conv.lods[l].len());
        }
        assert!(!v.tree.is_empty());
        assert!(v.tree.iter().all(|t| t.on == (t.lod == 0)));
        assert!(v.tree.iter().all(|t| !t.label.is_empty()));
        assert!(!v.details.is_empty());
        let cat = load_catalog(&mgr);
        let adder = cat
            .vehicles
            .iter()
            .find(|x| x.model_name == "adder")
            .unwrap();
        assert_eq!(cat.text(&adder.vehicle_make_name), "Truffade");
        assert_eq!(cat.text(&adder.game_name), "Adder");
    }

    /// "Show Window Shatter Maps": the window outlines and shatter cells lie on the car (the
    /// adder_hi.yft has no shatter maps, like CodeWalker the normal fragment is used).
    #[test]
    #[ignore = "needs the game"]
    fn adder_shatter_maps_on_the_car() {
        let Some(mgr) = manager() else { return };
        let v = load_vehicle(&mgr, "adder", "adder", &HashMap::new(), false, true).unwrap();
        let sm = &v.shatter;
        println!(
            "adder: {} outline lines, {} shatter cells",
            sm.lines.len(),
            sm.quads.len()
        );
        assert!(!sm.lines.is_empty());
        assert!(!sm.quads.is_empty());
        let near = |p: Vec3| p.is_finite() && p.x.abs() < 1.6 && p.y.abs() < 3.0 && p.z.abs() < 1.6;
        for (a, b) in &sm.lines {
            assert!(near(*a) && near(*b), "{a} {b}");
        }
        for (c, _) in &sm.quads {
            assert!(c.iter().all(|p| near(*p)), "{c:?}");
        }
    }

    /// The environment follows "Time of day": the sun is up at noon and down at midnight.
    #[test]
    #[ignore = "needs the game"]
    fn environment_follows_time_of_day() {
        let Some(mgr) = manager() else { return };
        let mut env = load_env(&mgr, true).unwrap();
        println!("stars {}, moon {}", env.stars.is_some(), env.moon.is_some());
        assert!(env.stars.is_some());
        let mut sun_at = |mins: i32| {
            use crate::world::env_panel::{EnvOptions, build_environment};
            use cw_world::weather::{GlobalLights, LightingOptions};
            let h = mins as f32 / 60.0;
            env.timecycle.set_time(h);
            env.weather.update(0.0, &env.timecycle);
            let l =
                GlobalLights::compute(&env.timecycle, &env.weather, h, &LightingOptions::default());
            let e = build_environment(&env.weather.current_values, &l, &EnvOptions::default());
            e.sun_dir
        };
        let noon = sun_at(720);
        let night = sun_at(0);
        let evening = sun_at(1140);
        println!("sun noon {noon}, 19:00 {evening}, midnight {night}");
        assert!(noon.z > 0.5);
        assert!(night.z < 0.0);
        assert!((noon - evening).length() > 0.1);
    }

    /// Vehicle glass ignores the vertex colour alpha: the adder's windscreen has about 8 / 255
    /// there and would be invisible next to its side windows.
    #[test]
    #[ignore = "needs the game"]
    fn adder_windscreen_is_as_opaque_as_the_side_windows() {
        let Some(mgr) = manager() else { return };
        let v = load_vehicle(&mgr, "adder", "adder", &HashMap::new(), true, true).unwrap();
        let glass: Vec<_> = v
            .parts
            .iter()
            .flat_map(|p| p.conv.lods[0].iter())
            .flat_map(|m| m.geometries.iter())
            .filter(|g| g.info.shader.starts_with("vehicle_vehglass"))
            .collect();
        assert!(!glass.is_empty());
        for g in glass {
            assert!(!g.mesh.colours.is_empty());
            assert!(
                g.mesh.colours.iter().all(|c| c[3] == 255),
                "{}",
                g.info.shader
            );
        }
    }

    /// Mod models are authored relative to the bone they attach to: the Sultan RS rear bumper
    /// `sultanrs_bumr1` lies around the origin and belongs at `bumper_r`, at the back of the
    /// car. Linked models have a bone of their own in `linkMods`; the stock wheel is measured.
    #[test]
    #[ignore = "needs the game"]
    fn sultanrs_mods_sit_at_their_bones() {
        let Some(mgr) = manager() else { return };
        let v = load_vehicle(&mgr, "sultanrs", "sultanrs", &HashMap::new(), true, true).unwrap();
        let bone = |n: &str| v.bones.iter().find(|b| b.0 == n).map(|b| b.1).unwrap();
        let dicts = ["sultanrs".to_string(), "vehshare".to_string()];
        let p = load_mod_part(&mgr, "sultanrs_bumr1", &dicts, true).unwrap();
        let at = bone("bumper_r");
        let bb = Aabb::from_points(
            p.conv.lods[0]
                .iter()
                .flat_map(|m| m.geometries.iter())
                .flat_map(|g| g.mesh.positions.iter())
                .map(|x| at.transform_point3(*x)),
        );
        // across the whole width, behind the rear wheels
        assert!(bb.min.x < -0.85 && bb.max.x > 0.85, "{bb:?}");
        assert!(bb.min.y > -2.6 && bb.max.y < -1.4, "{bb:?}");
        let cat = load_catalog(&mgr);
        let kit = cat
            .variations
            .get("sultanrs")
            .and_then(|var| var.kits.iter().find_map(|k| cat.kits.get(&name_hash(k))))
            .unwrap();
        let arch = kit
            .visible_mods
            .iter()
            .find(|m| m.model_name == "sultanrs_arch1")
            .unwrap();
        assert_eq!(arch.linked_models, ["sultanrs_arch1lf", "sultanrs_arch1rf"]);
        let link = |n: &str| {
            kit.link_mods
                .iter()
                .find(|l| l.0 == n)
                .map(|l| l.1.as_str())
        };
        assert_eq!(link("sultanrs_arch1lf"), Some("wing_lf"));
        let bonnet = kit
            .visible_mods
            .iter()
            .find(|m| m.model_name == "sultanrs_hood3a")
            .unwrap();
        assert_eq!(bonnet.turn_off_bones, ["bonnet"]);
        assert!(
            v.wheel_size.is_some_and(|d| (0.4..1.0).contains(&d)),
            "{:?}",
            v.wheel_size
        );
    }

    /// A mod kit livery (`VMT_LIVERY_MOD`) is a texture over the paint: `futo_livery4` goes to
    /// the livery layer of the futo's body.
    #[test]
    #[ignore = "needs the game"]
    fn futo_mod_kit_livery_goes_over_the_paint() {
        let Some(mgr) = manager() else { return };
        let parents = HashMap::new();
        let t = livery_mod_texture(&mgr, "futo_livery4", true).unwrap();
        assert!(
            t.width >= 256 && !t.mips.is_empty(),
            "{}x{}",
            t.width,
            t.height
        );
        let layers = |v: &LoadedVehicle| {
            v.parts
                .iter()
                .flat_map(|p| p.conv.lods[0].iter())
                .flat_map(|m| m.geometries.iter())
                .filter(|g| {
                    g.mesh
                        .material
                        .ext
                        .as_ref()
                        .is_some_and(|e| e.livery.is_some())
                })
                .count()
        };
        let plain = load_vehicle(&mgr, "futo", "futo", &parents, true, true).unwrap();
        let with = load_vehicle_livery(
            &mgr,
            "futo",
            "futo",
            &parents,
            true,
            true,
            None,
            Some("futo_livery4"),
        )
        .unwrap();
        // the newest patch of the futo is the one with the livery paint (`vehicle_paint4`)
        assert!(
            plain.yft_path.contains("patchday21ng"),
            "{}",
            plain.yft_path
        );
        assert!(layers(&with) > layers(&plain));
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
