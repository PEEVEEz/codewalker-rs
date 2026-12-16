//! Shared helpers of the peds / vehicles / cutscene viewers: entry lookups in the game
//! archives, meta files as XML, converted drawables ("parts") with lazy GPU upload and a camera
//! framing helper.

use std::sync::Arc;

use cw_core::joaat_lower;
use cw_render::{Aabb, Instance, ModelId, ModelInput, Renderer, Scene};
use cw_resource::texture::TextureDictionary;
use cw_rpf::{EntryRef, RpfManager};
use glam::Mat4;

use crate::convert::{ConvertedDrawable, ModelFile, TextureCtx, TextureSet, convert_drawable};

/// CodeWalker style XML of meta / PSO / RBF / plain XML bytes.
pub fn bytes_to_xml(data: &[u8]) -> Result<String, String> {
    use cw_meta::MetaFormat;
    match cw_meta::detect_format(data) {
        Some(MetaFormat::Xml) => {
            let t = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
            Ok(String::from_utf8_lossy(t).into_owned())
        }
        Some(_) => {
            let x = cw_meta::any_from_bytes(data)
                .map_err(|e| e.to_string())?
                .to_xml();
            // PSO strings can contain control characters that are invalid in XML
            Ok(x.chars()
                .filter(|&c| {
                    matches!(c, '\t' | '\n' | '\r')
                        || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
                })
                .collect())
        }
        None => Err("not a meta / PSO / XML file".into()),
    }
}

/// XML of a meta-like archive entry.
pub fn entry_xml(e: &EntryRef) -> Result<String, String> {
    let data = e.extract_file().map_err(|x| format!("{}: {x}", e.path()))?;
    bytes_to_xml(&data).map_err(|x| format!("{}: {x}", e.path()))
}

/// All file entries named exactly `name` (e.g. `adder.yft`, case insensitive).
pub fn entries_named(mgr: &RpfManager, name: &str) -> Vec<EntryRef> {
    let lname = name.to_ascii_lowercase();
    mgr.entries_by_name_hash(joaat_lower(&lname))
        .into_iter()
        .filter(|e| e.entry().name_lower == lname && !e.entry().is_directory())
        .collect()
}

/// DLC pack names in load order: the `Paths` of `update.rpf\common\data\dlclist.xml`, read once.
fn dlc_order(mgr: &RpfManager) -> &'static [String] {
    static ORDER: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    ORDER.get_or_init(|| {
        let Some(Ok(data)) = mgr.get_file_data(r"update\update.rpf\common\data\dlclist.xml") else {
            return Vec::new();
        };
        parse_dlc_list(&String::from_utf8_lossy(&data))
    })
}

/// Pack names of a `dlclist.xml`: `<Item>dlcpacks:/patchday21ng/</Item>` -> `patchday21ng`.
fn parse_dlc_list(xml: &str) -> Vec<String> {
    xml.split("<Item>")
        .skip(1)
        .filter_map(|s| s.split("</Item>").next())
        .filter_map(|s| {
            s.trim()
                .to_ascii_lowercase()
                .replace('\\', "/")
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .map(str::to_string)
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Load priority of an archive path: the base game is lowest, then the DLC packs in the order
/// of `dlclist.xml` (a later pack overrides an earlier one: `patchday21ng` wins over
/// `patchday3ng`), then `update.rpf`.
fn load_rank(order: &[String], path: &str) -> i64 {
    let p = path.to_ascii_lowercase().replace('/', "\\");
    if let Some(rest) = p.split("dlcpacks\\").nth(1) {
        let pack = rest.split('\\').next().unwrap_or("");
        return order
            .iter()
            .position(|o| o == pack)
            .map_or(0, |i| i as i64 + 1);
    }
    if p.starts_with("update\\") {
        return i64::MAX;
    }
    -1
}

/// The entry the game would use among entries with the same name: the one of the archive with
/// the highest load priority (see [`load_rank`]); the last one among equals.
pub fn pick_best(mgr: &RpfManager, all: Vec<EntryRef>) -> Option<EntryRef> {
    let order = dlc_order(mgr);
    all.into_iter()
        .enumerate()
        .max_by_key(|(i, e)| (load_rank(order, e.path()), *i))
        .map(|(_, e)| e)
}

/// The entry to use for `name`: the update and DLC archives win over the base game, a later
/// DLC pack over an earlier one.
pub fn best_entry(mgr: &RpfManager, name: &str) -> Option<EntryRef> {
    pick_best(mgr, entries_named(mgr, name))
}

/// Parse a texture dictionary entry.
pub fn load_ytd(e: &EntryRef) -> Option<Arc<TextureDictionary>> {
    let r = e.extract_resource().ok()?;
    match TextureDictionary::from_resource(&r) {
        Ok(d) => Some(Arc::new(d)),
        Err(err) => {
            log::warn!("{}: {err}", e.path());
            None
        }
    }
}

/// Texture dictionary by file name (`adder.ytd`) with its hash key.
pub fn ytd_named(mgr: &RpfManager, name: &str) -> Option<(u32, Arc<TextureDictionary>)> {
    let e = best_entry(mgr, name)?;
    Some((joaat_lower(e.path()), load_ytd(&e)?))
}

/// Texture dictionary parents, child -> parent in lower case (`GameFileCache.InitGtxds`): the
/// `CMapParentTxds` of every `gtxd.ymt` / `gtxd.meta` and the `txdRelationships` of every
/// `vehicles.meta`. Read once.
pub fn txd_parents(mgr: &RpfManager) -> &'static std::collections::HashMap<String, String> {
    static PARENTS: std::sync::OnceLock<std::collections::HashMap<String, String>> =
        std::sync::OnceLock::new();
    PARENTS.get_or_init(|| {
        let mut out = std::collections::HashMap::new();
        for n in ["gtxd.ymt", "gtxd.meta"] {
            for e in entries_named(mgr, n) {
                let Ok(data) = e.extract_file() else { continue };
                if let Ok(g) = cw_formats::gtxd::GtxdFile::from_bytes(&data) {
                    for (c, p) in &g.txd_relationships {
                        out.insert(c.to_ascii_lowercase(), p.to_ascii_lowercase());
                    }
                }
            }
        }
        for e in entries_named(mgr, "vehicles.meta") {
            if let Ok(f) = entry_xml(&e).and_then(|x| {
                cw_formats::vehicles::VehiclesFile::from_xml(&x).map_err(|e| e.to_string())
            }) {
                for (c, p) in f.txd_relationships {
                    out.insert(c.to_ascii_lowercase(), p.to_ascii_lowercase());
                }
            }
        }
        out
    })
}

/// `name` and its texture dictionary parents (`TryGetParentYtdHash`), nearest first.
pub fn txd_chain(mgr: &RpfManager, name: &str) -> Vec<String> {
    let parents = txd_parents(mgr);
    let mut chain = vec![name.to_ascii_lowercase()];
    while chain.len() < 16 {
        match parents.get(chain.last().unwrap()) {
            Some(p) if !chain.contains(p) => chain.push(p.clone()),
            _ => break,
        }
    }
    chain
}

/// Parse a model entry (`ydr`, `ydd`, `yft`, `ybn`).
pub fn load_model(e: &EntryRef) -> Result<ModelFile, String> {
    let ext = e
        .entry()
        .extension()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let ext = if ext.is_empty() {
        e.name()
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    } else {
        ext
    };
    let r = e
        .extract_resource()
        .map_err(|x| format!("{}: {x}", e.path()))?;
    ModelFile::parse(&ext, &r).map_err(|x| format!("{}: {x}", e.path()))
}

/// One uploaded geometry of a [`Part`].
pub struct GpuGeom {
    /// Uploaded model (`None` for empty geometries).
    pub id: Option<ModelId>,
    /// Shader name.
    pub shader: String,
    /// Index of the model within the LOD.
    pub model: usize,
    /// Index of the geometry within the model.
    pub geom: usize,
}

/// A converted drawable with a placement, uploaded to the GPU on first use.
pub struct Part {
    /// Display name.
    #[allow(dead_code)] // kept for debugging and labels
    pub name: String,
    /// Free text tag for the owner (`mod:spoiler`, `wheel`, `component:3`...).
    pub tag: String,
    /// The converted data (meshes are taken on upload).
    pub conv: ConvertedDrawable,
    /// LOD shown.
    pub lod: usize,
    /// Model -> viewer space.
    pub transform: Mat4,
    /// Per LOD and model: model -> part space, applied after [`Self::transform`] by
    /// [`Self::add_geoms_to_scene`] (CodeWalker's `RenderableModel.Transform`). Empty: identity.
    pub model_transforms: [Vec<Mat4>; 4],
    /// Hidden parts are neither drawn nor counted for framing.
    pub visible: bool,
    /// Geometries per LOD (after upload).
    pub geoms: [Vec<GpuGeom>; 4],
    uploaded: [bool; 4],
}

impl Part {
    /// New part showing the best available LOD at or after `lod`.
    pub fn new(
        name: impl Into<String>,
        tag: impl Into<String>,
        conv: ConvertedDrawable,
        transform: Mat4,
    ) -> Self {
        let lod = conv.best_lod(0).unwrap_or(0);
        Self {
            name: name.into(),
            tag: tag.into(),
            conv,
            lod,
            transform,
            model_transforms: Default::default(),
            visible: true,
            geoms: Default::default(),
            uploaded: [false; 4],
        }
    }

    /// Upload the meshes of the current LOD (once).
    pub fn ensure_uploaded(&mut self, renderer: &mut Renderer) {
        self.ensure_lod_uploaded(renderer, self.lod);
    }

    /// Upload the meshes of one LOD (once).
    pub fn ensure_lod_uploaded(&mut self, renderer: &mut Renderer, lod: usize) {
        let lod = lod.min(3);
        if self.uploaded[lod] {
            return;
        }
        self.uploaded[lod] = true;
        for (mi, m) in self.conv.lods[lod].iter_mut().enumerate() {
            for (gi, g) in m.geometries.iter_mut().enumerate() {
                let id = if g.mesh.positions.is_empty() {
                    None
                } else {
                    let mesh = std::mem::take(&mut g.mesh);
                    Some(renderer.upload_model(&ModelInput { meshes: vec![mesh] }))
                };
                self.geoms[lod].push(GpuGeom {
                    id,
                    shader: g.info.shader.clone(),
                    model: mi,
                    geom: gi,
                });
            }
        }
    }

    /// Release the GPU models.
    pub fn free(&mut self, renderer: &mut Renderer) {
        for l in 0..4 {
            for g in self.geoms[l].drain(..) {
                if let Some(id) = g.id {
                    renderer.remove_model(id);
                }
            }
            self.uploaded[l] = false;
        }
    }

    /// Whether the meshes of the current LOD are on the GPU already.
    pub fn is_uploaded(&self) -> bool {
        self.uploaded[self.lod.min(3)]
    }

    /// Add instances of the geometries to `scene` (`world` is applied after the part transform;
    /// `tint` chooses the tint of a geometry by its shader name). Grows `bounds`.
    pub fn add_to_scene(
        &self,
        renderer: &Renderer,
        scene: &mut Scene,
        world: Mat4,
        tint: &dyn Fn(&str) -> [f32; 4],
        bounds: &mut Aabb,
    ) {
        if !self.visible {
            return;
        }
        self.add_geoms_to_scene(renderer, scene, world, self.lod, &|_, _| true, tint, bounds);
    }

    /// [`Self::add_to_scene`] for the uploaded geometries of LOD `lod` that `keep(model,
    /// geometry)` accepts (ignores [`Self::visible`]).
    #[allow(clippy::too_many_arguments)]
    pub fn add_geoms_to_scene(
        &self,
        renderer: &Renderer,
        scene: &mut Scene,
        world: Mat4,
        lod: usize,
        keep: &dyn Fn(usize, usize) -> bool,
        tint: &dyn Fn(&str) -> [f32; 4],
        bounds: &mut Aabb,
    ) {
        let base = world * self.transform;
        let lod = lod.min(3);
        for g in &self.geoms[lod] {
            if !keep(g.model, g.geom) {
                continue;
            }
            let Some(id) = g.id else { continue };
            let m = match self.model_transforms[lod].get(g.model) {
                Some(t) => base * *t,
                None => base,
            };
            let mut inst = Instance::new(id, m);
            inst.tint = tint(&g.shader);
            scene.instances.push(inst);
            if let Some(b) = renderer.model_aabb(id) {
                let c = [
                    b.min,
                    b.max,
                    glam::Vec3::new(b.min.x, b.min.y, b.max.z),
                    glam::Vec3::new(b.min.x, b.max.y, b.min.z),
                    glam::Vec3::new(b.max.x, b.min.y, b.min.z),
                    glam::Vec3::new(b.min.x, b.max.y, b.max.z),
                    glam::Vec3::new(b.max.x, b.min.y, b.max.z),
                    glam::Vec3::new(b.max.x, b.max.y, b.min.z),
                ];
                for p in c {
                    *bounds =
                        bounds.union(&Aabb::new(m.transform_point3(p), m.transform_point3(p)));
                }
            }
        }
    }
}

/// Convert all drawables of a parsed model file to parts using `set` for textures.
/// `only_lod` selects the first LOD at or after the given one (`None`: all LODs).
pub fn convert_parts(
    model: &ModelFile,
    stem: &str,
    set: &TextureSet,
    supports_bc: bool,
    with_children: bool,
    only_lod: Option<usize>,
) -> Vec<Part> {
    let sources = model.sources(stem, with_children);
    let mut tex = TextureCtx {
        set,
        supports_bc,
        emitted: Default::default(),
        sources: Default::default(),
        known: None,
    };
    sources
        .iter()
        .map(|s| {
            let shader_for = |g: &cw_resource::drawable::DrawableGeometry| s.shader_for(g);
            let conv = convert_drawable(&s.name, s.base, &shader_for, &mut tex, only_lod);
            Part::new(s.name.clone(), "", conv, Mat4::IDENTITY)
        })
        .collect()
}

/// Framing helper: set the orbit camera to look at `bounds` once.
pub fn frame(viewport: &mut cw_render::Viewport3d, bounds: &Aabb) {
    if bounds.is_valid() {
        viewport.camera.frame_aabb(bounds);
        viewport.options.grid_z = bounds.min.z;
    }
}

#[cfg(test)]
mod load_order_tests {
    use super::*;

    #[test]
    fn a_later_dlc_pack_wins_over_an_earlier_one() {
        let order = parse_dlc_list(
            "<Paths>\n<Item>dlcpacks:/patchday1ng/</Item>\n<Item>dlcpacks:/patchday3ng/</Item>\n\
             <Item>dlcpacks:\\patchday19ng\\</Item>\n<Item>dlcpacks:/patchday21NG/</Item>\n</Paths>",
        );
        assert_eq!(
            order,
            ["patchday1ng", "patchday3ng", "patchday19ng", "patchday21ng"]
        );
        let rank = |p: &str| load_rank(&order, p);
        let pack = |n: &str| {
            format!(
                "update\\x64\\dlcpacks\\{n}\\dlc.rpf\\x64\\levels\\gta5\\vehicles.rpf\\futo.yft"
            )
        };
        // not the alphabetical order of the folders
        assert!(rank(&pack("patchday21ng")) > rank(&pack("patchday3ng")));
        assert!(rank(&pack("patchday3ng")) > rank(&pack("patchday1ng")));
        assert!(
            rank(&pack("patchday1ng")) > rank("x64e.rpf\\levels\\gta5\\vehicles.rpf\\futo.yft")
        );
        assert!(rank("update\\update.rpf\\x64\\data\\x.yft") > rank(&pack("patchday21ng")));
    }
}
