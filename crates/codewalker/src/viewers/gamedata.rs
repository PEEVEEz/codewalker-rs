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

/// The entry to use for `name`: DLC / update archives win over the base game (the last match in
/// archive order of the DLC archives, otherwise the last match overall).
pub fn best_entry(mgr: &RpfManager, name: &str) -> Option<EntryRef> {
    let all = entries_named(mgr, name);
    let is_dlc = |e: &EntryRef| {
        mgr.dlc_rpfs
            .iter()
            .any(|r| std::ptr::eq(r.as_ref(), e.file.as_ref()))
    };
    all.iter()
        .rev()
        .find(|e| is_dlc(e))
        .or_else(|| all.last())
        .cloned()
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
    #[allow(dead_code)] // kept for parity/state; not read yet
    pub model: usize,
}

/// A converted drawable with a placement, uploaded to the GPU on first use.
pub struct Part {
    /// Display name.
    pub name: String,
    /// Free text tag for the owner (`mod:spoiler`, `wheel`, `component:3`...).
    pub tag: String,
    /// The converted data (meshes are taken on upload).
    pub conv: ConvertedDrawable,
    /// LOD shown.
    pub lod: usize,
    /// Model -> viewer space.
    pub transform: Mat4,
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
            visible: true,
            geoms: Default::default(),
            uploaded: [false; 4],
        }
    }

    /// Show the best available LOD at or after `want`.
    pub fn set_lod(&mut self, want: usize) {
        if let Some(l) = self.conv.best_lod(want.min(3)) {
            self.lod = l;
        }
    }

    /// Upload the meshes of the current LOD (once).
    pub fn ensure_uploaded(&mut self, renderer: &mut Renderer) {
        let lod = self.lod.min(3);
        if self.uploaded[lod] {
            return;
        }
        self.uploaded[lod] = true;
        for (mi, m) in self.conv.lods[lod].iter_mut().enumerate() {
            for g in &mut m.geometries {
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
        let m = world * self.transform;
        for g in &self.geoms[self.lod.min(3)] {
            let Some(id) = g.id else { continue };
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
