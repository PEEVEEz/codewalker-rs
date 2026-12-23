//! Peds window (`PedsForm`): ped list from every `peds.ymt` / `peds.meta` of the game, per ped
//! `.ydd` / `.ytd` / `.yft` / `.ymt` loading from the streamed ped archives, the 12 component
//! combo boxes (drawable + texture variation), props, animation clip selection and a 3D view.
//!
//! Ped files (`Ped.Init` / `GameFileCache.InitPeds` in CodeWalker): the ped name is looked up as
//! `<ped>.ydd` (default drawables), `<ped>.ytd`, `<ped>.yft` (skeleton) and `<ped>.ymt`
//! (variation info). Every `<ped>.ymt` also has a sibling directory `<ped>/` with one `.ydd` per
//! component drawable (`uppr_000_u.ydd`) and one `.ytd` per diffuse texture
//! (`uppr_diff_000_a_whi.ytd`). Props live in `<ped>_p.rpf` (`<ped>_p/p_head_000.ydd`).
//! Animations: the ped's clip dictionary (`ClipDictionaryName` of the init data) is loaded, a clip
//! is chosen (default `idle`) and played on the `.yft` skeleton; the pose skins the component
//! drawables on the GPU (`Renderer::set_skin_pose`) and moves the props with their anchor bones.

use std::collections::HashMap;
use std::sync::Arc;

use cw_core::joaat_lower;
use cw_formats::peds::{
    COMPONENT_TYPE_NAMES, PROP_ANCHOR_NAMES, PedInitData, PedVariationInfo, PedsFile,
};
use cw_formats::yld::{CharacterCloth, ClothDictionary};
use cw_render::{Aabb, CameraMode, Renderer, Scene, Viewport3d, egui};
use cw_resource::drawable::{Drawable, Skeleton};
use cw_resource::expression::{Expression, ExpressionDictionary};
use cw_resource::pose::SkeletonPose;
use cw_resource::texture::{Texture, TextureDictionary};
use cw_rpf::{EntryRef, RpfManager};
use glam::Mat4;

use super::anim::{AnimPlayer, LoadedClips};
use super::gamedata::{Part, best_entry, entries_named, entry_xml, frame, load_model, load_ytd};
use super::viewenv::ViewEnv;
use super::{OpenCtx, Pending, ViewCtx, Viewer};
use crate::convert::{ConvertedDrawable, ModelFile, TextureCtx, TextureSet, convert_drawable};

/// One selectable entry of a component combo box (`ComponentComboItem`).
#[derive(Clone, Debug)]
pub struct ComponentItem {
    /// Index of the drawable within the component.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub drawable: usize,
    /// Alternative number.
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub alt: usize,
    /// Texture index (`None` when the drawable has no texture variations).
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub tex: Option<usize>,
    /// Drawable name (`uppr_000_u`).
    pub drawable_name: String,
    /// Texture name (`uppr_diff_000_a_whi`), empty without textures.
    pub texture_name: String,
    /// Combo label (`uppr_000_u + a_whi`).
    pub label: String,
}

/// `PopulateCompCombo`: all items of a component slot.
pub fn component_items(vi: &PedVariationInfo, component: usize) -> Vec<ComponentItem> {
    let mut v = Vec::new();
    let Some(cd) = vi.component_data(component) else {
        return v;
    };
    for d in &cd.drawables {
        for alt in 0..=d.num_alternatives as usize {
            let dn = d.drawable_name(alt);
            if d.tex_data.is_empty() {
                v.push(ComponentItem {
                    drawable: d.drawable_index,
                    alt,
                    tex: None,
                    label: dn.clone(),
                    drawable_name: dn,
                    texture_name: String::new(),
                });
            } else {
                for t in 0..d.tex_data.len() {
                    v.push(ComponentItem {
                        drawable: d.drawable_index,
                        alt,
                        tex: Some(t),
                        label: format!("{dn} + {}", d.texture_suffix(t)),
                        drawable_name: dn.clone(),
                        texture_name: d.texture_name(t),
                    });
                }
            }
        }
    }
    v
}

/// Everything found for one ped in the archives (`Ped.Init`).
pub struct PedAssets {
    /// Ped name.
    pub name: String,
    /// Init data from `peds.ymt`.
    pub init: PedInitData,
    /// `<ped>.ymt` variation info.
    pub variation: Option<PedVariationInfo>,
    /// Paths of the `.ymt` files used.
    pub ymt_paths: Vec<String>,
    /// `<ped>.ydd`.
    pub ydd: Option<Arc<ModelFile>>,
    /// `<ped>.ytd`.
    pub ytd: Option<Arc<TextureDictionary>>,
    /// Per component drawable files, by name hash.
    pub drawable_files: HashMap<u32, EntryRef>,
    /// Cloth files (`.yld`) of the ped's directory, by name hash (`PedClothDicts`).
    pub cloth_files: HashMap<u32, EntryRef>,
    /// Per component texture files, by name hash.
    pub texture_files: HashMap<u32, EntryRef>,
    /// Prop drawable files (`<ped>_p/`), by name hash.
    pub prop_drawable_files: HashMap<u32, EntryRef>,
    /// Prop texture files, by name hash.
    pub prop_texture_files: HashMap<u32, EntryRef>,
    /// Bone global bind pose matrices by name (from the `.yft` skeleton).
    pub bones: HashMap<String, Mat4>,
    /// Skeleton bone lines.
    pub skeleton_lines: Vec<(glam::Vec3, glam::Vec3)>,
    /// Bone count.
    pub bone_count: usize,
    /// Has a `.yft`.
    pub has_yft: bool,
    /// Skeleton of the `.yft` (`Ped.Skeleton`).
    pub skeleton: Option<Skeleton>,
    /// Bone index by name.
    pub bone_index: HashMap<String, usize>,
    /// The ped's face expression (`Ped.Expression`, from its expression dictionary).
    pub expression: Option<Arc<Expression>>,
}

/// The catalog of all peds and clip dictionaries.
#[derive(Default)]
pub struct PedCatalog {
    /// Peds sorted by name.
    pub peds: Vec<PedInitData>,
    /// Clip dictionary short names, sorted.
    pub ycds: Vec<String>,
    /// Number of `peds.ymt` / `peds.meta` files read.
    pub files: usize,
    /// Errors while reading.
    pub errors: Vec<String>,
}

/// Read every `peds.ymt` / `peds.meta` (later files override earlier ones, like DLC overrides)
/// and list the clip dictionaries.
pub fn load_catalog(mgr: &RpfManager) -> PedCatalog {
    let mut cat = PedCatalog::default();
    let mut by_hash: HashMap<u32, PedInitData> = HashMap::new();
    for n in ["peds.ymt", "peds.meta"] {
        for e in entries_named(mgr, n) {
            match ymt_xml(&e).and_then(|x| PedsFile::from_xml(&x).map_err(|e| e.to_string())) {
                Ok(pf) => {
                    cat.files += 1;
                    for d in pf.init_datas {
                        by_hash.insert(joaat_lower(&d.name), d);
                    }
                }
                Err(err) => cat.errors.push(err),
            }
        }
    }
    cat.peds = by_hash.into_values().collect();
    cat.peds.sort_by_key(|a| a.name.to_ascii_lowercase());
    cat.ycds = mgr
        .iter_entries()
        .filter(|e| e.entry().name_lower.ends_with(".ycd"))
        .map(|e| e.entry().name_lower.trim_end_matches(".ycd").to_string())
        .collect();
    cat.ycds.sort();
    cat.ycds.dedup();
    cat
}

/// XML of a ped `.ymt`. The per ped variation files are RSC7 meta resources (`PedFile.Load` reads
/// a `Meta` block), `peds.ymt` and the `.meta` files are PSO / XML.
fn ymt_xml(e: &EntryRef) -> Result<String, String> {
    if e.entry().is_resource() {
        let raw = e
            .extract_resource()
            .map_err(|x| format!("{}: {x}", e.path()))?;
        let m = cw_meta::Meta::from_resource(&raw).map_err(|x| format!("{}: {x}", e.path()))?;
        let xml = cw_meta::meta_to_xml(&m);
        return Ok(xml
            .chars()
            .filter(|&c| {
                matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
            })
            .collect());
    }
    entry_xml(e)
}

fn dir_files(dir_of: &EntryRef, dir_name: &str) -> Vec<EntryRef> {
    let Some(parent) = dir_of.parent() else {
        return Vec::new();
    };
    parent
        .children()
        .into_iter()
        .find(|c| c.entry().is_directory() && c.entry().name_lower == dir_name)
        .map(|d| d.children())
        .unwrap_or_default()
}

type SkeletonInfo = (
    HashMap<String, Mat4>,
    Vec<(glam::Vec3, glam::Vec3)>,
    usize,
    Skeleton,
);

fn skeleton_of(model: &ModelFile) -> Option<SkeletonInfo> {
    let sk = match model {
        ModelFile::Yft(f) => f.parent_drawable()?.base.skeleton.as_ref()?,
        _ => return None,
    };
    let mats = sk.bind_pose_matrices();
    let mut bones = HashMap::new();
    for (i, b) in sk.bones.iter().enumerate() {
        if let Some(m) = mats.get(i) {
            bones.insert(sk_bone_name(sk, i, b), *m);
        }
    }
    let mut lines = Vec::new();
    for i in 0..mats.len() {
        if let Some(p) = sk.parent_of(i)
            && p < mats.len()
        {
            lines.push((mats[p].w_axis.truncate(), mats[i].w_axis.truncate()));
        }
    }
    Some((bones, lines, sk.bones.len(), sk.clone()))
}

fn sk_bone_name(
    _sk: &cw_resource::drawable::Skeleton,
    _i: usize,
    b: &cw_resource::drawable::Bone,
) -> String {
    b.name.clone()
}

/// Find everything of a ped (`Ped.Init`).
pub fn load_ped_assets(mgr: &RpfManager, init: &PedInitData) -> PedAssets {
    let name = init.name.clone();
    let lname = name.to_ascii_lowercase();
    let mut a = PedAssets {
        name: name.clone(),
        init: init.clone(),
        variation: None,
        ymt_paths: Vec::new(),
        ydd: None,
        ytd: None,
        drawable_files: HashMap::new(),
        cloth_files: HashMap::new(),
        texture_files: HashMap::new(),
        prop_drawable_files: HashMap::new(),
        prop_texture_files: HashMap::new(),
        bones: HashMap::new(),
        skeleton_lines: Vec::new(),
        bone_count: 0,
        has_yft: false,
        skeleton: None,
        bone_index: HashMap::new(),
        expression: None,
    };
    // every <ped>.ymt: later ones override the variation info, directories are merged
    for e in entries_named(mgr, &format!("{lname}.ymt")) {
        a.ymt_paths.push(e.path().to_string());
        match ymt_xml(&e).and_then(|x| PedVariationInfo::from_xml(&x).map_err(|e| e.to_string())) {
            Ok(v) => a.variation = Some(v),
            Err(err) => log::warn!("{err}"),
        }
        for f in dir_files(&e, &lname) {
            let n = &f.entry().name_lower;
            if n.ends_with(".ydd") {
                a.drawable_files.insert(f.entry().short_name_hash, f);
            } else if n.ends_with(".ytd") {
                a.texture_files.insert(f.entry().short_name_hash, f);
            } else if n.ends_with(".yld") {
                a.cloth_files.insert(f.entry().short_name_hash, f);
            }
        }
    }
    // `<ped>.yld` next to the ymt holds the cloths of the component drawables
    if let Some(e) = best_entry(mgr, &format!("{lname}.yld")) {
        a.cloth_files.insert(joaat_lower(&lname), e);
    }
    // props: <ped>_p.rpf / <ped>_p/
    for e in entries_named(mgr, &format!("{lname}_p.ymt"))
        .into_iter()
        .chain(entries_named(mgr, &format!("{lname}.ymt")))
    {
        for f in dir_files(&e, &format!("{lname}_p")) {
            let n = &f.entry().name_lower;
            if n.ends_with(".ydd") {
                a.prop_drawable_files.insert(f.entry().short_name_hash, f);
            } else if n.ends_with(".ytd") {
                a.prop_texture_files.insert(f.entry().short_name_hash, f);
            }
        }
    }
    if a.prop_drawable_files.is_empty() {
        // the props archive has no ymt: look for the directory entries directly
        for e in mgr.entries_by_short_name_hash(joaat_lower(&format!("{lname}_p"))) {
            if e.entry().is_directory() {
                for f in e.children() {
                    let n = &f.entry().name_lower;
                    if n.ends_with(".ydd") {
                        a.prop_drawable_files.insert(f.entry().short_name_hash, f);
                    } else if n.ends_with(".ytd") {
                        a.prop_texture_files.insert(f.entry().short_name_hash, f);
                    }
                }
            }
        }
    }
    if let Some(e) = best_entry(mgr, &format!("{lname}.ydd")) {
        match load_model(&e) {
            Ok(m) => a.ydd = Some(Arc::new(m)),
            Err(err) => log::warn!("{err}"),
        }
    }
    if let Some(e) = best_entry(mgr, &format!("{lname}.ytd")) {
        a.ytd = load_ytd(&e);
    }
    if let Some(e) = best_entry(mgr, &format!("{lname}.yft")) {
        a.has_yft = true;
        match load_model(&e) {
            Ok(m) => {
                if let Some((b, l, n, sk)) = skeleton_of(&m) {
                    a.bones = b;
                    a.skeleton_lines = l;
                    a.bone_count = n;
                    a.bone_index = sk
                        .bones
                        .iter()
                        .enumerate()
                        .map(|(i, b)| (b.name.clone(), i))
                        .collect();
                    a.skeleton = Some(sk);
                }
            }
            Err(err) => log::warn!("{err}"),
        }
    }
    a.expression = load_expression(mgr, init);
    a
}

/// `Ped.Expression`: the expression named by the init data inside its expression dictionary.
fn load_expression(mgr: &RpfManager, init: &PedInitData) -> Option<Arc<Expression>> {
    let dict = init.expression_dictionary_name.trim();
    let name = init.expression_name.trim();
    if dict.is_empty() || dict == "null" || name.is_empty() || name == "null" {
        return None;
    }
    let e = best_entry(mgr, &format!("{}.yed", dict.to_ascii_lowercase()))?;
    let r = e.extract_resource().ok()?;
    let d = ExpressionDictionary::from_resource(&r).ok()?;
    d.get(joaat_lower(name)).cloned().map(Arc::new)
}

fn first_drawable_of(e: &EntryRef) -> Option<Drawable> {
    match load_model(e).ok()? {
        ModelFile::Ydd(d) => d.iter().next().map(|(_, dr)| dr.clone()),
        ModelFile::Ydr(d) => Some(*d),
        _ => None,
    }
}

/// True if the ped has a texture of this name (without loading it).
fn has_texture(assets: &PedAssets, name: &str) -> bool {
    let h = joaat_lower(name);
    assets.ytd.as_ref().is_some_and(|d| d.find(h).is_some())
        || assets.texture_files.contains_key(&h)
}

fn find_texture(
    assets: &PedAssets,
    files: &HashMap<u32, EntryRef>,
    name: &str,
) -> Option<Arc<Texture>> {
    let h = joaat_lower(name);
    if let Some(t) = assets.ytd.as_ref().and_then(|d| d.find(h)) {
        return Some(Arc::new(t.clone()));
    }
    let e = files.get(&h)?;
    let d = load_ytd(e)?;
    d.textures.first().map(|t| Arc::new(t.clone()))
}

/// GPU cache key of a ped's diffuse texture. Every ped names its textures the same way
/// (`uppr_diff_000_a_uni`), so the ped is part of the key, or the next ped drawn would get the
/// textures of the first one.
fn override_key(ped: &str, texture: &str) -> u64 {
    crate::convert::texture_key(
        joaat_lower(&format!("{ped}:ped_diffuse_override")),
        joaat_lower(texture),
    )
}

/// Convert a drawable with diffuse override (`SetComponentDrawable` + `RenderPedComponent`).
fn convert_with_override(
    name: &str,
    drawable: &Drawable,
    assets: &PedAssets,
    tex_override: Option<&Texture>,
    supports_bc: bool,
) -> ConvertedDrawable {
    let mut set = TextureSet::default();
    if let Some(d) = &assets.ytd {
        set.add(joaat_lower(&format!("{}.ytd", assets.name)), d.clone());
    }
    if let Some(d) = drawable
        .base
        .shader_group
        .as_ref()
        .and_then(|g| g.texture_dictionary.as_ref())
    {
        // drawable names repeat between peds too (`uppr_000_u`)
        set.add(
            joaat_lower(&format!("{}/{name}.embedded", assets.name)),
            d.clone(),
        );
    }
    let mut tex = TextureCtx {
        set: &set,
        supports_bc,
        emitted: Default::default(),
        sources: Default::default(),
        known: None,
    };
    let group = drawable.base.shader_group.as_ref();
    let shader_for = |g: &cw_resource::drawable::DrawableGeometry| {
        group.and_then(|gr| gr.shaders.get(g.shader_id as usize))
    };
    let mut conv = convert_drawable(name, &drawable.base, &shader_for, &mut tex, Some(0));
    if let Some(t) = tex_override {
        let key = override_key(&assets.name, &t.name);
        if let Ok(input) = crate::convert::texture_input(t, Some(key), supports_bc) {
            for l in conv.lods.iter_mut() {
                for m in l.iter_mut() {
                    for g in m.geometries.iter_mut() {
                        if g.mesh.material.diffuse.is_some() || !g.mesh.positions.is_empty() {
                            g.mesh.material.diffuse = Some(input.clone());
                        }
                    }
                }
            }
        }
    }
    conv
}

/// The character cloth of a component drawable (`Ped.SetComponentDrawable`): the entry named
/// like the drawable in `<ped>.yld`, else the first cloth of the drawable's own `.yld`.
fn component_cloth(assets: &PedAssets, name_hash: u32) -> Option<CharacterCloth> {
    let read = |e: &EntryRef| {
        let r = e.extract_resource().ok()?;
        ClothDictionary::from_resource(&r).ok()
    };
    let ped = joaat_lower(&assets.name);
    if let Some(c) = assets
        .cloth_files
        .get(&ped)
        .and_then(read)
        .and_then(|d| d.get(name_hash).cloned())
    {
        return Some(c);
    }
    read(assets.cloth_files.get(&name_hash)?)?
        .cloths
        .into_iter()
        .next()
}

/// Place the cloth bound vertices of a drawable (CodeWalker's `BoneTransform` shader function):
/// a vertex whose third blend index is 255 sits on the triangle of three cloth vertices (blend
/// indices w, x, y) at the barycentric blend weights, pushed along the triangle normal by
/// `(weight.w - 0.5) * 0.1`. The vertex then follows the bones of its first cloth vertex
/// (`ClothInstance.Update`).
pub(super) fn apply_cloth(
    conv: &mut ConvertedDrawable,
    cloth: &CharacterCloth,
    skeleton: Option<&Skeleton>,
) {
    let Some(ctrl) = &cloth.controller else {
        return;
    };
    let cv = &ctrl.vertices;
    // controller bone -> skeleton bone index
    let bones: Vec<Option<usize>> = ctrl
        .bone_ids
        .iter()
        .map(|&t| skeleton.and_then(|s| s.bone_index_by_tag(t as u16)))
        .collect();
    for g in conv
        .lods
        .iter_mut()
        .flatten()
        .flat_map(|m| m.geometries.iter_mut())
    {
        let me = &mut g.mesh;
        let n = me.positions.len();
        if me.blend_indices.len() != n || me.blend_weights.len() != n {
            continue;
        }
        let has_normals = me.normals.len() == n;
        for i in 0..n {
            let bi = me.blend_indices[i];
            if bi[2] != 255 {
                continue;
            }
            let w = me.blend_weights[i];
            let (Some(c0), Some(c1), Some(c2)) = (
                cv.get(bi[3] as usize),
                cv.get(bi[0] as usize),
                cv.get(bi[1] as usize),
            ) else {
                continue;
            };
            let (c0, c1, c2) = (c0.truncate(), c1.truncate(), c2.truncate());
            let normal = (c0 - c1).cross(c2 - c1).normalize_or_zero();
            me.positions[i] = c2 * w[0] + c1 * w[1] + c0 * w[2] - normal * ((w[3] - 0.5) * 0.1);
            if has_normals {
                me.normals[i] = normal;
            }
            // skin it like its first cloth vertex
            let mut nw = [1.0, 0.0, 0.0, 0.0];
            let mut ni = [0u8; 4];
            if let Some((cw, ci)) = ctrl.bone_weights_inds.get(bi[0] as usize) {
                let slot = |k: usize| -> Option<u8> {
                    let b = (*bones.get(ci[k] as usize)?)?;
                    let local = if me.bone_ids.is_empty() {
                        b
                    } else {
                        me.bone_ids.iter().position(|&x| x as usize == b)?
                    };
                    u8::try_from(local).ok()
                };
                let cw = cw.to_array();
                let mut tw = [0.0f32; 4];
                let mut ti = [0u8; 4];
                for k in 0..4 {
                    if cw[k] > 0.0
                        && let Some(b) = slot(k)
                    {
                        tw[k] = cw[k];
                        ti[k] = b;
                    }
                }
                let sum: f32 = tw.iter().sum();
                if sum > 0.0 {
                    nw = tw.map(|x| x / sum);
                    ni = ti;
                }
            }
            me.blend_weights[i] = nw;
            me.blend_indices[i] = ni;
        }
    }
}

/// Load a component drawable with its texture (`Ped.SetComponentDrawable`).
pub fn load_component(
    assets: &PedAssets,
    drawable_name: &str,
    texture_name: &str,
    supports_bc: bool,
) -> Result<Part, String> {
    let h = joaat_lower(drawable_name);
    let drawable: Drawable = assets
        .ydd
        .as_ref()
        .and_then(|m| match m.as_ref() {
            ModelFile::Ydd(d) => d.get(h).cloned(),
            _ => None,
        })
        .or_else(|| assets.drawable_files.get(&h).and_then(first_drawable_of))
        .ok_or_else(|| format!("{drawable_name}: drawable not found"))?;
    let tex = if texture_name.is_empty() {
        None
    } else {
        find_texture(assets, &assets.texture_files, texture_name)
    };
    let mut conv = convert_with_override(
        drawable_name,
        &drawable,
        assets,
        tex.as_deref(),
        supports_bc,
    );
    // geometries whose bone id table covers the ped skeleton index it directly
    conv.bind_skeleton(assets.bone_count);
    if let Some(cloth) = component_cloth(assets, h) {
        apply_cloth(&mut conv, &cloth, assets.skeleton.as_ref());
    }
    Ok(Part::new(drawable_name, "component", conv, Mat4::IDENTITY))
}

/// Load a prop drawable placed at its anchor bone.
pub fn load_prop(
    assets: &PedAssets,
    drawable_name: &str,
    texture_name: &str,
    anchor: usize,
    supports_bc: bool,
) -> Result<Part, String> {
    let h = joaat_lower(drawable_name);
    let drawable = assets
        .prop_drawable_files
        .get(&h)
        .and_then(first_drawable_of)
        .ok_or_else(|| format!("{drawable_name}: prop not found"))?;
    let tex = find_texture(assets, &assets.prop_texture_files, texture_name);
    let conv = convert_with_override(
        drawable_name,
        &drawable,
        assets,
        tex.as_deref(),
        supports_bc,
    );
    let bone = prop_bone(anchor);
    let m = assets.bones.get(bone).copied().unwrap_or(Mat4::IDENTITY);
    Ok(Part::new(drawable_name, "prop", conv, m))
}

/// A freshly loaded ped: assets and the default components (`LoadDefaultComponents`).
pub struct LoadedPed {
    /// Assets.
    pub assets: Arc<PedAssets>,
    /// Default component parts, per slot.
    pub defaults: Vec<(usize, ComponentItem, Part)>,
    /// Errors.
    pub errors: Vec<String>,
}

/// Load a ped and its first drawable of each component (blocking).
pub fn load_ped(mgr: &RpfManager, init: &PedInitData, supports_bc: bool) -> LoadedPed {
    let assets = Arc::new(load_ped_assets(mgr, init));
    let mut defaults = Vec::new();
    let mut errors = Vec::new();
    if let Some(vi) = &assets.variation {
        for c in 0..12 {
            // the first item whose texture exists (the marines' first tops and trousers have
            // none in the game files), else the first
            let mut items = component_items(vi, c);
            let pick = items
                .iter()
                .position(|it| it.texture_name.is_empty() || has_texture(&assets, &it.texture_name))
                .unwrap_or(0);
            if pick < items.len() {
                let it = items.swap_remove(pick);
                match load_component(&assets, &it.drawable_name, &it.texture_name, supports_bc) {
                    Ok(mut p) => {
                        p.tag = format!("component:{c}");
                        defaults.push((c, it, p));
                    }
                    Err(e) => errors.push(e),
                }
            }
        }
    }
    LoadedPed {
        assets,
        defaults,
        errors,
    }
}

/// Load a `.ycd` by short name.
pub fn load_clips(mgr: &RpfManager, name: &str) -> Result<LoadedClips, String> {
    let e = best_entry(mgr, &format!("{}.ycd", name.to_ascii_lowercase()))
        .ok_or_else(|| format!("{name}.ycd not found"))?;
    let r = e.extract_resource().map_err(|x| x.to_string())?;
    let dict = cw_resource::clip::ClipDictionary::from_resource(&r).map_err(|x| x.to_string())?;
    Ok(LoadedClips::new(name, dict))
}

/// Anchor id of a prop to the skeleton bone it follows.
fn prop_bone(anchor: usize) -> &'static str {
    match anchor {
        0..=3 => "SKEL_Head",
        4 | 6 => "SKEL_L_Hand",
        5 | 7 => "SKEL_R_Hand",
        _ => "SKEL_Pelvis",
    }
}

/// Skin every uploaded geometry of `parts` with `palette` (`SkeletonPose::skin`).
pub fn skin_parts<'a>(
    renderer: &mut Renderer,
    parts: impl Iterator<Item = &'a Part>,
    palette: &[Mat4],
) {
    for p in parts {
        for g in &p.geoms[p.lod.min(3)] {
            if let Some(id) = g.id
                && renderer.is_skinned_model(id)
            {
                renderer.set_skin_pose(id, palette);
            }
        }
    }
}

struct PedState {
    assets: Arc<PedAssets>,
    items: Vec<Vec<ComponentItem>>,
    selected: [Option<usize>; 12],
    parts: [Option<Part>; 12],
    props: Vec<(usize, Part)>,
    prop_selected: HashMap<usize, usize>,
    /// Playback of the selected clip.
    anim: AnimPlayer,
    /// Pose of the `.yft` skeleton.
    pose: Option<SkeletonPose>,
    /// The pose changed and the meshes have to be skinned again.
    repose: bool,
}

/// The tabs of the tools panel (`PedsForm.ToolsTabControl`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Tab {
    Ped,
    Models,
    Textures,
    Details,
    Options,
}

const TABS: [(Tab, &str); 5] = [
    (Tab::Ped, "Ped"),
    (Tab::Models, "Models"),
    (Tab::Textures, "Textures"),
    (Tab::Details, "Details"),
    (Tab::Options, "Options"),
];

/// `AddDrawableModelsTreeNodes` prefixes.
const LOD_NAMES: [&str; 4] = [
    "High Detail",
    "Medium Detail",
    "Low Detail",
    "Very Low Detail",
];

/// The Peds window (`PedsForm`).
pub struct PedsViewer {
    ocx: OpenCtx,
    catalog: Option<Arc<PedCatalog>>,
    catalog_job: Option<Pending<PedCatalog>>,
    filter: String,
    selected: String,
    load: Option<Pending<LoadedPed>>,
    comp_jobs: Vec<(usize, Option<usize>, Pending<Part>)>,
    prop_jobs: Vec<(usize, Pending<Part>)>,
    clip_job: Option<Pending<LoadedClips>>,
    ped: Option<PedState>,
    dict_text: String,
    viewport: Viewport3d,
    scene: Scene,
    framed: bool,
    venv: ViewEnv,
    tab: Tab,
    panel_visible: bool,
    drawn: usize,
    error: Option<String>,
    pending_ped: Option<String>,
}

impl PedsViewer {
    /// Create the window and start reading the ped catalog.
    pub fn new(ctx: &egui::Context, ocx: &OpenCtx) -> Self {
        let mgr = ocx.manager.clone();
        let catalog_job =
            mgr.map(|m| Pending::spawn(ctx, "reading peds", move || Ok(load_catalog(&m))));
        Self {
            ocx: ocx.clone(),
            catalog: None,
            catalog_job,
            filter: String::new(),
            selected: String::new(),
            load: None,
            comp_jobs: Vec::new(),
            prop_jobs: Vec::new(),
            clip_job: None,
            ped: None,
            dict_text: String::new(),
            viewport: Viewport3d::orbit(),
            scene: Scene::default(),
            framed: false,
            venv: ViewEnv::default(),
            tab: Tab::Ped,
            panel_visible: true,
            drawn: 0,
            error: None,
            pending_ped: Some("A_F_Y_Beach_01".into()),
        }
    }

    /// Select a ped by name (loads on the next frame).
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn select_ped(&mut self, name: &str) {
        self.pending_ped = Some(name.to_string());
    }

    fn start_load(&mut self, ctx: &egui::Context, name: &str) {
        let (Some(cat), Some(mgr)) = (&self.catalog, self.ocx.manager.clone()) else {
            return;
        };
        let Some(init) = cat
            .peds
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .cloned()
        else {
            self.error = Some(format!("ped {name} not found"));
            return;
        };
        self.selected = init.name.clone();
        let bc = self.ocx.supports_bc;
        self.load = Some(Pending::spawn(ctx, format!("loading {name}"), move || {
            Ok(load_ped(&mgr, &init, bc))
        }));
        self.comp_jobs.clear();
        self.prop_jobs.clear();
    }

    fn free_ped(&mut self, renderer: Option<&mut Renderer>) {
        if let (Some(r), Some(p)) = (renderer, self.ped.as_mut()) {
            for part in p.parts.iter_mut().flatten() {
                part.free(r);
            }
            for (_, part) in p.props.iter_mut() {
                part.free(r);
            }
        }
        self.ped = None;
    }

    fn poll(&mut self, ctx: &egui::Context, cx: &mut ViewCtx<'_>) {
        if let Some(j) = &mut self.catalog_job
            && let Some(r) = j.poll()
        {
            self.catalog_job = None;
            match r {
                Ok(c) => {
                    for e in &c.errors {
                        cx.toasts.error(e.clone());
                    }
                    cx.toasts.info(format!(
                        "{} peds, {} clip dictionaries",
                        c.peds.len(),
                        c.ycds.len()
                    ));
                    self.catalog = Some(Arc::new(c));
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        if self.catalog.is_some()
            && let Some(n) = self.pending_ped.take()
        {
            self.start_load(ctx, &n);
        }
        if let Some(j) = &mut self.load
            && let Some(r) = j.poll()
        {
            self.load = None;
            match r {
                Ok(l) => {
                    for e in &l.errors {
                        log::warn!("{e}");
                    }
                    self.free_ped(cx.renderer.as_deref_mut());
                    let vi = l.assets.variation.as_ref();
                    let items: Vec<Vec<ComponentItem>> = (0..12)
                        .map(|c| vi.map(|v| component_items(v, c)).unwrap_or_default())
                        .collect();
                    let mut st = PedState {
                        assets: l.assets.clone(),
                        items,
                        selected: [None; 12],
                        parts: Default::default(),
                        props: Vec::new(),
                        prop_selected: HashMap::new(),
                        anim: AnimPlayer::new(),
                        pose: l.assets.skeleton.as_ref().map(SkeletonPose::new),
                        repose: true,
                    };
                    st.anim.expression = l.assets.expression.clone();
                    for (c, item, part) in l.defaults {
                        st.selected[c] = st.items[c].iter().position(|i| i.label == item.label);
                        st.parts[c] = Some(part);
                    }
                    self.dict_text = l.assets.init.clip_dictionary_name.clone();
                    if !self.dict_text.is_empty() && self.dict_text != "null" {
                        let n = self.dict_text.clone();
                        self.load_clip_dict(ctx, &n);
                    }
                    self.ped = Some(st);
                    self.framed = false;
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        // component jobs
        let mut done = Vec::new();
        for (i, (c, sel, j)) in self.comp_jobs.iter_mut().enumerate() {
            if let Some(r) = j.poll() {
                done.push((i, *c, *sel, r));
            }
        }
        for (i, c, sel, r) in done.into_iter().rev() {
            self.comp_jobs.remove(i);
            match r {
                Ok(mut p) => {
                    if let Some(st) = self.ped.as_mut() {
                        p.tag = format!("component:{c}");
                        if let (Some(old), Some(rd)) =
                            (st.parts[c].as_mut(), cx.renderer.as_deref_mut())
                        {
                            old.free(rd);
                        }
                        st.parts[c] = Some(p);
                        st.selected[c] = sel;
                    }
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        let mut done = Vec::new();
        for (i, (c, j)) in self.prop_jobs.iter_mut().enumerate() {
            if let Some(r) = j.poll() {
                done.push((i, *c, r));
            }
        }
        for (i, c, r) in done.into_iter().rev() {
            self.prop_jobs.remove(i);
            match r {
                Ok(p) => {
                    if let Some(st) = self.ped.as_mut() {
                        st.props.push((c, p));
                    }
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        if let Some(j) = &mut self.clip_job
            && let Some(r) = j.poll()
        {
            self.clip_job = None;
            match r {
                Ok(c) => {
                    if let Some(st) = self.ped.as_mut() {
                        // CW selects "idle" after loading the init data's dictionary
                        let idle = joaat_lower("idle");
                        let sel = c.clips.iter().find(|x| x.0 == idle).map(|x| x.0);
                        st.anim.set_clips(c);
                        st.anim.selected = sel;
                        st.repose = true;
                    }
                }
                Err(e) => {
                    if let Some(st) = self.ped.as_mut() {
                        st.anim.clips = None;
                        st.anim.selected = None;
                        st.repose = true;
                    }
                    cx.toasts.error(e);
                }
            }
        }
    }

    fn load_clip_dict(&mut self, ctx: &egui::Context, name: &str) {
        let Some(mgr) = self.ocx.manager.clone() else {
            return;
        };
        let n = name.to_string();
        self.clip_job = Some(Pending::spawn(ctx, "loading clips", move || {
            load_clips(&mgr, &n)
        }));
    }

    fn set_component(&mut self, ctx: &egui::Context, c: usize, sel: Option<usize>) {
        let Some(st) = self.ped.as_mut() else { return };
        let Some(i) = sel else {
            st.selected[c] = None;
            if let Some(p) = st.parts[c].as_mut() {
                p.visible = false;
            }
            st.parts[c] = None;
            return;
        };
        let it = st.items[c][i].clone();
        let assets = st.assets.clone();
        let bc = self.ocx.supports_bc;
        self.comp_jobs.retain(|(cc, _, _)| *cc != c);
        self.comp_jobs.push((
            c,
            Some(i),
            Pending::spawn(ctx, "loading component", move || {
                load_component(&assets, &it.drawable_name, &it.texture_name, bc)
            }),
        ));
    }

    fn side_panel(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ctx = ui.ctx().clone();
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
        ui.horizontal(|ui| {
            for (t, name) in TABS {
                ui.selectable_value(&mut self.tab, t, name);
            }
        });
        ui.separator();
        let tab = self.tab;
        super::panel_scroll(ui, ("peds_side_scroll", tab), |ui| {
            if tab == Tab::Ped {
                if self.catalog.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading peds...");
                    });
                }
                let mut clicked: Option<String> = None;
                ui.horizontal(|ui| {
                    ui.label("Ped:");
                    let r = egui::ComboBox::from_id_salt("ped_name")
                        .selected_text(self.selected.as_str())
                        .width(200.0)
                        .height(360.0)
                        .show_ui(ui, |ui| {
                            // type to narrow the list (the combo of CodeWalker auto-completes)
                            ui.add(
                                egui::TextEdit::singleline(&mut self.filter)
                                    .hint_text("Type to search")
                                    .desired_width(180.0),
                            )
                            .request_focus();
                            if let Some(cat) = &self.catalog {
                                let f = self.filter.to_ascii_lowercase();
                                let list: Vec<&PedInitData> = cat
                                    .peds
                                    .iter()
                                    .filter(|p| {
                                        f.is_empty() || p.name.to_ascii_lowercase().contains(&f)
                                    })
                                    .collect();
                                egui::ScrollArea::vertical()
                                    .id_salt("pedlist")
                                    .max_height(300.0)
                                    .show_rows(ui, 18.0, list.len(), |ui, range| {
                                        for p in &list[range] {
                                            if ui
                                                .selectable_label(
                                                    p.name.eq_ignore_ascii_case(&self.selected),
                                                    &p.name,
                                                )
                                                .clicked()
                                            {
                                                clicked = Some(p.name.clone());
                                            }
                                        }
                                    });
                            }
                        });
                    if r.inner.is_none() {
                        self.filter.clear();
                    }
                });
                if let Some(n) = clicked {
                    self.start_load(&ctx, &n);
                }
                if self.load.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Loading ped...");
                    });
                }
                if let Some(e) = &self.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                }
                ui.separator();

                let mut set_comp: Option<(usize, Option<usize>)> = None;
                if let Some(st) = &self.ped {
                    ui.label("Components:");
                    {
                        for (c, cname) in COMPONENT_TYPE_NAMES.iter().enumerate() {
                            let items = &st.items[c];
                            let cur = st.selected[c];
                            let text = cur
                                .and_then(|i| items.get(i))
                                .map(|i| i.label.clone())
                                .unwrap_or_default();
                            ui.horizontal(|ui| {
                                ui.label(format!("{cname}:"));
                                ui.add_enabled_ui(!items.is_empty(), |ui| {
                                    egui::ComboBox::from_id_salt(("comp", c))
                                        .selected_text(text)
                                        .width(190.0)
                                        .height(320.0)
                                        .show_ui(ui, |ui| {
                                            if ui.selectable_label(cur.is_none(), " ").clicked() {
                                                set_comp = Some((c, None));
                                            }
                                            egui::ScrollArea::vertical()
                                                .id_salt("peds_scroll_2")
                                                .max_height(300.0)
                                                .show_rows(ui, 18.0, items.len(), |ui, range| {
                                                    for i in range {
                                                        if ui
                                                            .selectable_label(
                                                                cur == Some(i),
                                                                &items[i].label,
                                                            )
                                                            .clicked()
                                                        {
                                                            set_comp = Some((c, Some(i)));
                                                        }
                                                    }
                                                });
                                        });
                                });
                            });
                        }
                    }
                }
                if let Some((c, s)) = set_comp {
                    self.set_component(&ctx, c, s);
                }

                // props
                let mut add_prop: Option<(usize, String, String)> = None;
                let mut clear_props = false;
                if let Some(st) = &self.ped
                    && let Some(vi) = &st.assets.variation
                {
                    ui.collapsing(format!("Props ({})", vi.props.len()), |ui| {
                        if ui.button("Remove all props").clicked() {
                            clear_props = true;
                        }
                        for (anchor, aname) in PROP_ANCHOR_NAMES.iter().enumerate() {
                            let list: Vec<(usize, &cw_formats::peds::PedPropMetaData)> = vi
                                .props
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| p.anchor_id as usize == anchor)
                                .collect();
                            if list.is_empty() {
                                continue;
                            }
                            let cur = st.prop_selected.get(&anchor).copied();
                            ui.horizontal(|ui| {
                                ui.label(format!("{aname}:"));
                                egui::ComboBox::from_id_salt(("prop", anchor))
                                    .selected_text(cur.map(|i| format!("#{i}")).unwrap_or_default())
                                    .height(300.0)
                                    .show_ui(ui, |ui| {
                                        egui::ScrollArea::vertical()
                                            .id_salt("peds_scroll_3")
                                            .max_height(280.0)
                                            .show(ui, |ui| {
                                                for (n, (_, p)) in list.iter().enumerate() {
                                                    for alt in 0..=p.num_alternatives as usize {
                                                        let dn = p.drawable_name(n, alt);
                                                        let tn = p.texture_name(n, 0);
                                                        if ui
                                                            .selectable_label(
                                                                false,
                                                                format!("{dn} + a"),
                                                            )
                                                            .clicked()
                                                        {
                                                            add_prop =
                                                                Some((anchor, dn, tn.clone()));
                                                        }
                                                    }
                                                }
                                            });
                                    });
                            });
                        }
                    });
                }
                if clear_props && let Some(st) = self.ped.as_mut() {
                    if let Some(r) = cx.renderer.as_deref_mut() {
                        for (_, p) in st.props.iter_mut() {
                            p.free(r);
                        }
                    }
                    st.props.clear();
                    st.prop_selected.clear();
                }
                if let Some((anchor, dn, tn)) = add_prop
                    && let Some(st) = self.ped.as_mut()
                {
                    // one prop per anchor
                    if let Some(r) = cx.renderer.as_deref_mut() {
                        for (a, p) in st.props.iter_mut() {
                            if *a == anchor {
                                p.free(r);
                            }
                        }
                    }
                    st.props.retain(|(a, _)| *a != anchor);
                    st.prop_selected.insert(anchor, 0);
                    let assets = st.assets.clone();
                    let bc = self.ocx.supports_bc;
                    self.prop_jobs.push((
                        anchor,
                        Pending::spawn(&ctx, "loading prop", move || {
                            load_prop(&assets, &dn, &tn, anchor, bc)
                        }),
                    ));
                }
                ui.separator();

                // animations
                let mut load_dict: Option<String> = None;
                let mut dict_changed = false;
                ui.label("Animation:");
                ui.horizontal(|ui| {
                    ui.label("Clip Dict:");
                    let r = ui.text_edit_singleline(&mut self.dict_text);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        dict_changed = true;
                    }
                });
                if let Some(cat) = &self.catalog {
                    let t = self.dict_text.to_ascii_lowercase();
                    if !t.is_empty() && !cat.ycds.contains(&t) {
                        let matches: Vec<&String> =
                            cat.ycds.iter().filter(|y| y.contains(&t)).take(8).collect();
                        for m in matches {
                            if ui.small_button(m).clicked() {
                                self.dict_text = m.clone();
                                dict_changed = true;
                            }
                        }
                    }
                }
                if dict_changed {
                    load_dict = Some(self.dict_text.clone());
                }
                if let Some(n) = load_dict {
                    self.load_clip_dict(&ctx, &n);
                }
                if self.clip_job.is_some() {
                    ui.spinner();
                }
                if let Some(st) = self.ped.as_mut() {
                    match st.anim.clips.clone() {
                        Some(c) => {
                            let cur = st
                                .anim
                                .selected
                                .and_then(|h| c.clips.iter().find(|x| x.0 == h))
                                .map(|x| x.1.clone())
                                .unwrap_or_default();
                            ui.horizontal(|ui| {
                                ui.label("Clip:");
                                egui::ComboBox::from_id_salt("clip")
                                    .selected_text(cur.as_str())
                                    .height(300.0)
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_label(st.anim.selected.is_none(), " ")
                                            .clicked()
                                        {
                                            st.anim.selected = None;
                                            st.anim.dirty = true;
                                            st.repose = true;
                                        }
                                        egui::ScrollArea::vertical()
                                            .id_salt("peds_scroll_4")
                                            .max_height(280.0)
                                            .show_rows(ui, 18.0, c.clips.len(), |ui, range| {
                                                for i in range {
                                                    let (h, label) = &c.clips[i];
                                                    if ui
                                                        .selectable_label(
                                                            st.anim.selected == Some(*h),
                                                            label,
                                                        )
                                                        .clicked()
                                                    {
                                                        st.anim.selected = Some(*h);
                                                        st.anim.time = 0.0;
                                                        st.anim.dirty = true;
                                                        st.repose = true;
                                                    }
                                                }
                                            });
                                    });
                            });
                            if ui
                                .checkbox(&mut st.anim.root_motion, "Enable root motion")
                                .changed()
                            {
                                st.anim.dirty = true;
                                st.repose = true;
                            }
                            if st.pose.is_none() {
                                ui.weak("The ped has no skeleton (.yft): nothing to animate.");
                            } else if st.anim.selected.is_some() {
                                ui.collapsing("Playback", |ui| st.anim.controls_ui(ui));
                            }
                        }
                        None => {
                            ui.label("(no clip dictionary loaded)");
                        }
                    }
                }
            }
            if tab == Tab::Options {
                let line = cx
                    .renderer
                    .as_ref()
                    .is_some_and(|r| r.supports_polygon_line());
                self.venv.lighting_ui(ui);
                ui.add_space(4.0);
                self.venv
                    .render_ui(ui, &mut self.viewport.options.wireframe, line, "ped", None);
                ui.separator();
                if ui.button("Reset camera").clicked() {
                    self.framed = false;
                    self.viewport.camera.set_mode(CameraMode::Orbit);
                }
            }
            if tab == Tab::Models
                && let Some(st) = self.ped.as_mut()
            {
                // `UpdateModelsUI`: the models of every component drawable; the checked
                // detail level is the one drawn
                for (c, part) in st.parts.iter_mut().enumerate() {
                    let Some(part) = part else { continue };
                    let cname = COMPONENT_TYPE_NAMES.get(c).copied().unwrap_or("");
                    for (lod, lod_name) in LOD_NAMES.iter().enumerate() {
                        for (mi, m) in part.conv.lods[lod].iter().enumerate() {
                            let n = m.geometries.len();
                            let mut on = part.visible && part.lod == lod;
                            let label = format!(
                                "{cname}: {lod_name} {} ({n} geometr{})",
                                mi + 1,
                                if n != 1 { "ies" } else { "y" }
                            );
                            let id = ui.make_persistent_id(("ped_model_node", c, lod, mi));
                            let mut changed = false;
                            egui::collapsing_header::CollapsingState::load_with_default_open(
                                ui.ctx(),
                                id,
                                lod == 0,
                            )
                            .show_header(ui, |ui| {
                                changed = ui.checkbox(&mut on, label).changed();
                            })
                            .body(|ui| {
                                for g in &m.geometries {
                                    ui.label(format!(
                                        "{} verts, {}",
                                        g.info.vertices, g.info.shader
                                    ));
                                }
                            });
                            if changed {
                                if on {
                                    part.lod = lod;
                                }
                                part.visible = on;
                                st.repose = true;
                            }
                        }
                    }
                }
            }
            if tab == Tab::Textures
                && let Some(st) = &self.ped
            {
                for (c, part) in st.parts.iter().enumerate() {
                    let Some(part) = part else { continue };
                    let cname = COMPONENT_TYPE_NAMES.get(c).copied().unwrap_or("");
                    for (lod, lod_name) in LOD_NAMES.iter().enumerate() {
                        for (mi, m) in part.conv.lods[lod].iter().enumerate() {
                            egui::CollapsingHeader::new(format!("{cname}: {lod_name} {}", mi + 1))
                                .id_salt(("ped_tex_node", c, lod, mi))
                                .default_open(lod == 0)
                                .show(ui, |ui| {
                                    for g in &m.geometries {
                                        ui.label(format!(
                                            "{} verts, {}",
                                            g.info.vertices, g.info.shader
                                        ));
                                        ui.indent(("ped_tex_geom", c, lod, mi), |ui| {
                                            for (p, t, found) in &g.info.textures {
                                                if *found {
                                                    ui.label(format!("{p}: {t}"));
                                                } else {
                                                    ui.colored_label(
                                                        egui::Color32::LIGHT_RED,
                                                        format!("{p}: {t}"),
                                                    );
                                                }
                                            }
                                        });
                                    }
                                });
                        }
                    }
                }
            }
            if tab == Tab::Details
                && let Some(st) = &self.ped
            {
                {
                    ui.label(format!(
                        "{} - ymt: {}, ydd: {}, ytd: {}, skeleton: {} bones",
                        st.assets.name,
                        st.assets.variation.is_some(),
                        st.assets.ydd.is_some(),
                        st.assets.ytd.is_some(),
                        st.assets.bone_count
                    ));
                    ui.label(format!(
                        "Files: {} drawables, {} textures, {} props",
                        st.assets.drawable_files.len(),
                        st.assets.texture_files.len(),
                        st.assets.prop_drawable_files.len()
                    ));
                    ui.label(format!(
                        "ymt: {}",
                        st.assets.ymt_paths.last().cloned().unwrap_or_default()
                    ));
                    let i = &st.assets.init;
                    for (k, v) in [
                        ("Props", &i.props_name),
                        ("Clip dictionary", &i.clip_dictionary_name),
                        ("Expression dictionary", &i.expression_dictionary_name),
                        ("Expression", &i.expression_name),
                        ("Ped type", &i.ped_type),
                        ("Movement clip set", &i.movement_clip_set),
                        ("Capsule", &i.ped_capsule_name),
                        ("Component set", &i.ped_component_set_name),
                        ("Cloth", &i.ped_component_cloth_name),
                    ] {
                        ui.label(format!("{k}: {v}"));
                    }
                }
            }
        });
    }
}

impl Viewer for PedsViewer {
    fn select(&mut self, name: &str) {
        self.select_ped(name);
    }

    fn title(&self) -> String {
        "Ped Viewer".to_string()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, cx);
        let dt = ui.input(|i| i.stable_dt) as f64;
        if let Some(st) = self.ped.as_mut() {
            if st.anim.tick(dt) {
                st.repose = true;
            }
            if st.anim.playing && st.anim.clip().is_some() {
                ctx.request_repaint();
            }
        }
        if let Some(e) = self.venv.poll(&ctx, &self.ocx, cx.renderer.as_deref_mut()) {
            self.error = Some(e);
        }
        self.venv.apply(&mut self.viewport.options);
        if self.venv.opts.status_bar {
            egui::Panel::bottom("peds_status").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(if self.load.is_some() {
                        "Loading..."
                    } else {
                        self.selected.as_str()
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(format!("Drawn: {} geom", self.drawn));
                    });
                });
            });
        }
        if self.venv.opts.error_console {
            egui::Panel::bottom("peds_console")
                .resizable(true)
                .default_size(90.0)
                .show(ui, |ui| {
                    ui.label(self.error.as_deref().unwrap_or(""));
                });
        }
        if self.panel_visible {
            egui::Panel::right("peds_side")
                .resizable(true)
                .default_size(330.0)
                .size_range(220.0..=900.0)
                .show(ui, |ui| self.side_panel(ui, cx));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(renderer) = cx.renderer.as_deref_mut() else {
                ui.label("3D rendering is not available (no wgpu device).");
                return;
            };
            if self.ocx.manager.is_none() {
                ui.label("No game loaded: load a game folder to browse peds.");
                return;
            }
            self.scene.clear();
            let mut bounds = Aabb::EMPTY;
            let white = |_: &str| [1.0f32; 4];
            if let Some(st) = self.ped.as_mut() {
                let mut repose = std::mem::take(&mut st.repose);
                for p in st
                    .parts
                    .iter_mut()
                    .flatten()
                    .chain(st.props.iter_mut().map(|(_, p)| p))
                {
                    repose |= !p.is_uploaded();
                    p.ensure_uploaded(renderer);
                }
                if repose && let Some(pose) = st.pose.as_mut() {
                    // evaluate the clip, skin the components, move the props with their bones
                    st.anim.apply(pose);
                    let palette = pose.skin().to_vec();
                    skin_parts(renderer, st.parts.iter().flatten(), &palette);
                    for (anchor, p) in st.props.iter_mut() {
                        if let Some(&b) = st.assets.bone_index.get(prop_bone(*anchor))
                            && let Some(m) = pose.abs().get(b)
                        {
                            p.transform = *m;
                        }
                    }
                }
                for p in st.parts.iter_mut().flatten() {
                    p.add_to_scene(
                        renderer,
                        &mut self.scene,
                        Mat4::IDENTITY,
                        &white,
                        &mut bounds,
                    );
                }
                for (_, p) in st.props.iter_mut() {
                    p.add_to_scene(
                        renderer,
                        &mut self.scene,
                        Mat4::IDENTITY,
                        &white,
                        &mut bounds,
                    );
                }
                if self.venv.opts.skeletons {
                    match &st.pose {
                        Some(p) => {
                            for i in 0..p.len() {
                                if let Some(par) = p.parent_of(i) {
                                    self.scene.add_line(
                                        p.abs()[par].w_axis.truncate(),
                                        p.abs()[i].w_axis.truncate(),
                                        [255, 120, 255, 255],
                                    );
                                }
                            }
                        }
                        None => {
                            for (a, b) in &st.assets.skeleton_lines {
                                self.scene.add_line(*a, *b, [255, 120, 255, 255]);
                            }
                        }
                    }
                }
            }
            if !self.framed && bounds.is_valid() {
                self.framed = true;
                frame(&mut self.viewport, &bounds);
            }
            self.drawn = self.scene.instances.len();
            self.venv.add_grid(&mut self.scene);
            let out = self
                .venv
                .show(ui, &mut self.viewport, renderer, &self.scene);
            if !self.panel_visible {
                egui::Area::new(egui::Id::unique("peds_show_tools"))
                    .fixed_pos(egui::pos2(out.rect.max.x - 34.0, out.rect.min.y + 6.0))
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
        self.free_ped(renderer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_render::{Camera, Instance, ViewOptions, wgpu};
    use glam::Vec3;
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: Future>(f: F) -> F::Output {
        let mut f = Box::pin(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }

    fn headless() -> Option<Renderer> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = cw_render::test_adapter(&instance)?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: cw_render::optional_features() & adapter.features(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .ok()?;
        Some(Renderer::from_device(device, queue))
    }

    #[test]
    fn ped_textures_of_the_same_name_are_kept_apart() {
        let a = override_key("a_m_y_hipster_01", "uppr_diff_000_a_uni");
        let b = override_key("s_m_y_cop_01", "uppr_diff_000_a_uni");
        assert_ne!(a, b);
        assert_eq!(a, override_key("A_M_Y_Hipster_01", "UPPR_diff_000_a_uni"));
    }

    fn manager() -> Option<RpfManager> {
        let game = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
        if !std::path::Path::new(&game).is_dir() {
            return None;
        }
        let cache = match std::env::var("CW_KEYS") {
            Ok(k) => std::path::PathBuf::from(k),
            Err(_) => std::path::PathBuf::from(std::env::var("APPDATA").ok()?)
                .join("codewalker-rs")
                .join("keys.bin"),
        };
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

    /// The sarong of `a_f_y_beach_01` is a cloth (`ped_cloth` shader): its vertices are bound
    /// to the cloth vertices of `a_f_y_beach_01.yld`, not to bones, and have to end up around
    /// the hips instead of the spikes the blend data gives when read as bone weights.
    #[test]
    #[ignore = "needs the game"]
    fn beach_ped_cloth_sits_on_the_hips() {
        let Some(mgr) = manager() else { return };
        let init = PedInitData {
            name: "a_f_y_beach_01".into(),
            ..Default::default()
        };
        let loaded = load_ped(&mgr, &init, true);
        assert!(!loaded.assets.cloth_files.is_empty(), "the ped's yld");
        let (_, _, part) = loaded
            .defaults
            .iter()
            .find(|(_, i, _)| i.drawable_name.starts_with("accs_"))
            .expect("the accs component");
        let mut cloth = 0;
        for g in part.conv.lods[0].iter().flat_map(|m| &m.geometries) {
            if g.info.shader != "ped_cloth" {
                continue;
            }
            cloth += 1;
            let me = &g.mesh;
            assert!(me.blend_indices.iter().all(|b| b[2] != 255));
            for (p, w) in me.positions.iter().zip(&me.blend_weights) {
                // around the hips: within 0.45 m of the axis, between the knees and the waist
                assert!(
                    p.truncate().length() < 0.45 && p.z > -0.75 && p.z < 0.3,
                    "{p}"
                );
                assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-3);
            }
        }
        assert!(cloth > 0, "a ped_cloth geometry");
    }

    /// Real game data on the GPU: `player_zero` plays a walk clip; the skinned meshes of the
    /// rendered frames differ between times and the posed bounds stay plausible. Writes PNGs to
    /// `$PED_PNG_DIR` when set.
    #[test]
    #[ignore = "needs the game and a GPU"]
    fn player_zero_walk_renders_posed() {
        let (Some(mgr), Some(mut r)) = (manager(), headless()) else {
            eprintln!("no game or no GPU; skipping");
            return;
        };
        let init = PedInitData {
            name: std::env::var("PED_NAME").unwrap_or_else(|_| "a_m_y_beach_01".into()),
            ..Default::default()
        };
        let mut loaded = load_ped(&mgr, &init, r.supports_bc());
        println!(
            "components {} errors {:?} bones {}",
            loaded.defaults.len(),
            loaded.errors,
            loaded.assets.bone_count
        );
        println!(
            "ymt paths {:?}, variation {}, drawable files {}",
            loaded.assets.ymt_paths,
            loaded.assets.variation.is_some(),
            loaded.assets.drawable_files.len()
        );
        for e in entries_named(&mgr, &format!("{}.ymt", init.name.to_ascii_lowercase())) {
            if let Some(par) = e.parent() {
                let names: Vec<String> = par
                    .children()
                    .iter()
                    .map(|c| c.entry().name_lower.clone())
                    .filter(|n| n.contains("beach_01"))
                    .collect();
                println!("siblings with beach_01: {names:?}");
            }
            if let Ok(d) = e.extract_file() {
                println!(
                    "{}: {} bytes, head {:02x?}",
                    e.path(),
                    d.len(),
                    &d[..d.len().min(16)]
                );
            }
            match ymt_xml(&e)
                .and_then(|x| PedVariationInfo::from_xml(&x).map_err(|e| e.to_string()))
            {
                Ok(v) => println!("ymt ok: {} components", v.components.len()),
                Err(err) => println!("ymt error: {err}"),
            }
        }
        let skel = loaded.assets.skeleton.clone().expect("skeleton");
        let mut parts: Vec<Part> = loaded.defaults.drain(..).map(|(_, _, p)| p).collect();
        assert!(!parts.is_empty());
        for p in parts.iter_mut() {
            p.ensure_uploaded(&mut r);
        }
        let ids: Vec<_> = parts
            .iter()
            .flat_map(|p| p.geoms[p.lod.min(3)].iter().filter_map(|g| g.id))
            .collect();
        let skinned = ids.iter().filter(|i| r.is_skinned_model(**i)).count();
        println!("{} models, {skinned} skinned", ids.len());
        assert!(skinned > 0, "ped meshes are skinned");

        let clips = load_clips(&mgr, "move_m@generic").expect("move_m@generic");
        let (hash, name) = clips
            .clips
            .iter()
            .find(|c| c.1.contains("walk"))
            .cloned()
            .expect("walk clip");
        let clip = clips.dict.clip(hash).cloned().unwrap();
        println!("clip {name} {:.2}s", clip.duration());

        let mut pose = SkeletonPose::new(&skel);
        let (w, h) = (360u32, 480u32);
        let target = r.create_target(w, h);
        let mut scene = Scene::default();
        let cam = Camera::fly(Vec3::new(0.0, -4.5, 1.0), 0.0, 0.0);
        let opts = ViewOptions {
            show_grid: false,
            show_sky: false,
            ..Default::default()
        };
        let mut frames: Vec<Vec<u8>> = Vec::new();
        let mut bounds_list: Vec<Aabb> = Vec::new();
        for step in 0..4 {
            let t = clip.duration() as f64 * step as f64 / 4.0;
            pose.evaluate(&clip, t, None);
            let palette = pose.skin().to_vec();
            skin_parts(&mut r, parts.iter(), &palette);
            let mut b = Aabb::EMPTY;
            scene.clear();
            for id in &ids {
                scene.instances.push(Instance::new(*id, Mat4::IDENTITY));
                if let Some(bb) = r.model_aabb(*id) {
                    b = b.union(&bb);
                }
            }
            println!("t={t:.2} bounds {:?} .. {:?}", b.min, b.max);
            bounds_list.push(b);
            r.render(&target, &cam, &scene, &opts);
            frames.push(r.read_pixels(&target));
        }
        let size = bounds_list[0].max - bounds_list[0].min;
        assert!(size.z > 1.0 && size.z < 2.6, "ped height {size:?}");
        let differs = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x != y).count();
        let d01 = differs(&frames[0], &frames[1]);
        let d02 = differs(&frames[0], &frames[2]);
        println!("differing bytes between frames: {d01} {d02}");
        assert!(
            d01 > 500 && d02 > 500,
            "frames differ when the pose changes"
        );
        if let Ok(dir) = std::env::var("PED_PNG_DIR") {
            let mut img = image::RgbaImage::new(w * 4, h);
            for (i, f) in frames.iter().enumerate() {
                let fi = image::RgbaImage::from_raw(w, h, f.clone()).unwrap();
                image::imageops::replace(&mut img, &fi, (i as u32 * w) as i64, 0);
            }
            img.save(std::path::Path::new(&dir).join("player_zero_walk.png"))
                .unwrap();
        }
    }

    /// Every ped's default look has a diffuse texture on every geometry (prints the ones that
    /// do not; a few hair cards have none in the game files either).
    #[test]
    #[ignore = "needs the game"]
    fn default_peds_are_textured() {
        let Some(mgr) = manager() else { return };
        let cat = load_catalog(&mgr);
        let (mut bad, mut total) = (0, 0);
        for init in &cat.peds {
            total += 1;
            let l = load_ped(&mgr, init, true);
            let mut lines = Vec::new();
            for (_, it, p) in &l.defaults {
                let without = p.conv.lods[0]
                    .iter()
                    .flat_map(|m| &m.geometries)
                    .filter(|g| g.mesh.material.diffuse.is_none())
                    .count();
                if without > 0 {
                    lines.push(format!(
                        "  {} {:?}: {without} untextured",
                        it.drawable_name, it.texture_name
                    ));
                }
            }
            if !lines.is_empty() {
                bad += 1;
                println!("{}:\n{}", init.name, lines.join("\n"));
            }
        }
        println!("{bad} of {total} peds with untextured parts");
        assert!(bad * 50 < total, "{bad} of {total}");
    }
}
