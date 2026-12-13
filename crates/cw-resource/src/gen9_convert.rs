//! Legacy -> gen9 (Enhanced) conversion of whole resources: the `EnsureGen9` methods of
//! `DrawableBase` / `Drawable` and the file level `TryConvert` of CodeWalker's `Gen9Converter`.

use cw_core::{Error, RawResource, Result};

use crate::builder::parse_rsc7;
use crate::builder::{BlockId, BlockWriter, ResourceBuilder, Segment, build_rsc7};
use crate::drawable::{Drawable, DrawableBase, DrawableDictionary};
use crate::frag::{FragGlassWindow, FragType};
use crate::gen9::{YDR_VERSION_G9, YFT_VERSION_G9, YTD_VERSION_G9};
use crate::texture::TextureDictionary;
use crate::vertex::VertexDeclarationG9;

impl DrawableBase {
    /// `DrawableBase.EnsureGen9`: set the standard VFTs and constants of the gen9 layout.
    /// (Shaders, textures and buffers are converted while they are written.)
    pub fn ensure_gen9(&mut self) {
        self.file_base.vft = 1079456120;
        self.file_base.unknown = 1;
        self.unknown_3ch = 0x7f80_0001;
        self.unknown_4ch = 0x7f80_0001;
        if let Some(sk) = &mut self.skeleton {
            sk.vft = 1080114336;
            sk.unknown_4h = 1;
            sk.bones_header_unknown = [0; 3];
        }
        if let Some(j) = &mut self.joints {
            j.vft = 1080130656;
            j.unknown_4h = 1;
        }
        if let Some(sg) = &mut self.shader_group {
            sg.vft = 1080113136;
            sg.unknown_4h = 1;
        }
        for list in [
            &mut self.models.high,
            &mut self.models.med,
            &mut self.models.low,
            &mut self.models.vlow,
            &mut self.models.extra,
        ] {
            for m in list {
                m.vft = 1080101528;
                m.unknown_4h = 1;
                for g in &mut m.geometries {
                    g.vft = 1080133528;
                    g.unknown_4h = 1;
                    if let Some(vb) = &mut g.vertex_buffer {
                        vb.vft = 1080153080;
                        vb.unknown_4h = 1;
                        if let Some(d) = &mut vb.data {
                            // gen9 vertex strides equal the legacy ones
                            vb.vertex_stride = d.vertex_stride as u16;
                        }
                    }
                    if let Some(ib) = &mut g.index_buffer {
                        ib.vft = 1080152408;
                        ib.unknown_4h = 1;
                    }
                }
            }
        }
    }
}

impl DrawableBase {
    /// Make gen9 vertex buffers describable by the legacy XML layout (expand packed
    /// `R10G10B10A2` components to floats).
    pub fn expand_gen9_vertices(&mut self) {
        for list in [
            &mut self.models.high,
            &mut self.models.med,
            &mut self.models.low,
            &mut self.models.vlow,
            &mut self.models.extra,
        ] {
            for m in list {
                for g in &mut m.geometries {
                    if let Some(vb) = &mut g.vertex_buffer {
                        vb.expand_packed_components();
                    }
                }
            }
        }
    }
}

impl Drawable {
    /// `Drawable.EnsureGen9` (also clears the light attribute unknowns).
    pub fn ensure_gen9(&mut self) {
        self.base.ensure_gen9();
        for l in &mut self.light_attributes {
            l.unknown_0h = 0;
            l.unknown_4h = 0;
        }
    }
}

impl FragType {
    /// Expand packed gen9 vertex components of every drawable (for the legacy XML layout).
    pub fn expand_gen9_vertices(&mut self) {
        if let Some(d) = &mut self.drawable {
            d.base.expand_gen9_vertices();
        }
        if let Some(d) = &mut self.drawable_cloth {
            d.base.expand_gen9_vertices();
        }
        for d in &mut self.drawable_array {
            d.base.expand_gen9_vertices();
        }
        if let Some(g) = &mut self.physics_lod_group {
            for lod in [
                &mut g.physics_lod1,
                &mut g.physics_lod2,
                &mut g.physics_lod3,
            ]
            .into_iter()
            .flatten()
            {
                for c in &mut lod.children {
                    if let Some(d) = &mut c.drawable1 {
                        d.base.expand_gen9_vertices();
                    }
                    if let Some(d) = &mut c.drawable2 {
                        d.base.expand_gen9_vertices();
                    }
                }
            }
        }
    }

    /// `FragType.EnsureGen9`.
    pub fn ensure_gen9(&mut self) {
        if let Some(d) = &mut self.drawable {
            d.base.ensure_gen9();
        }
        if let Some(d) = &mut self.drawable_cloth {
            d.base.ensure_gen9();
        }
        for d in &mut self.drawable_array {
            d.base.ensure_gen9();
        }
        if let Some(g) = &mut self.physics_lod_group {
            for lod in [
                &mut g.physics_lod1,
                &mut g.physics_lod2,
                &mut g.physics_lod3,
            ]
            .into_iter()
            .flatten()
            {
                for c in &mut lod.children {
                    if let Some(d) = &mut c.drawable1 {
                        d.base.ensure_gen9();
                    }
                    if let Some(d) = &mut c.drawable2 {
                        d.base.ensure_gen9();
                    }
                }
            }
        }
    }

    /// Build a complete `.yft` with the legacy (162) or gen9 (171) layout (`YftFile.Save`).
    pub fn to_resource_bytes_as(&self, gen9: bool) -> Result<Vec<u8>> {
        if gen9 {
            let mut f = self.clone();
            f.ensure_gen9();
            let mut b = ResourceBuilder::new_gen9();
            let root = f.write_block(&mut b, true)?;
            return build_rsc7(b, root, YFT_VERSION_G9);
        }
        let mut b = ResourceBuilder::new();
        let root = self.write_block(&mut b, true)?;
        build_rsc7(b, root, crate::frag::YFT_VERSION)
    }
}

impl FragGlassWindow {
    /// Add the 416 byte gen9 glass window block (`FragGlassWindow.Write` with `IsGen9`).
    pub(crate) fn write_block_gen9(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut w = BlockWriter::with_capacity(416);
        for i in 0..3 {
            w.vec3(self.projection_rows[i]);
            w.u32(0x7f80_0001);
        }
        for f in self.unknown_floats_30h {
            w.f32(f);
        }
        let g9 = match &self.vertex_declaration_g9 {
            Some(g) => g.clone(),
            None => VertexDeclarationG9::from_legacy_declaration(&self.vertex_declaration),
        };
        g9.write_block(&mut w);
        w.f32(self.thickness);
        w.u16(self.unknown_ushort1);
        w.u16(self.flags);
        for f in self.unknown_floats_58h {
            w.f32(f);
        }
        w.vec3(self.tangent);
        w.u32(0x7f80_0001);
        w.expect_len(416, "gen9 FragGlassWindow")?;
        Ok(b.add(Segment::System, w))
    }
}

/// Kind of resource handled by [`try_convert`].
fn kind(file_type: &str) -> String {
    crate::xml::normalize_file_type(file_type)
}

/// Is `version` the gen9 resource version of the given file type?
pub fn is_gen9_version(file_type: &str, version: u32) -> bool {
    match kind(file_type).as_str() {
        "ytd" => version == YTD_VERSION_G9,
        "ydr" | "ydd" => version == YDR_VERSION_G9,
        "yft" => version == YFT_VERSION_G9,
        _ => false,
    }
}

/// `Gen9Converter.TryConvert`: convert a complete legacy resource file (RSC7) to the gen9
/// layout. Returns `Ok(None)` for files that are already gen9 or not a convertible type.
pub fn try_convert(data: &[u8], file_type: &str) -> Result<Option<Vec<u8>>> {
    let ty = kind(file_type);
    if !matches!(ty.as_str(), "ytd" | "ydr" | "ydd" | "yft") {
        return Ok(None);
    }
    let raw = parse_rsc7(data)?;
    if is_gen9_version(&ty, raw.version) {
        return Ok(None);
    }
    convert_resource(&raw, &ty).map(Some)
}

/// Convert a parsed legacy resource to gen9 file bytes (`ytd`, `ydr`, `ydd`, `yft`).
pub fn convert_resource(raw: &RawResource, file_type: &str) -> Result<Vec<u8>> {
    match kind(file_type).as_str() {
        "ytd" => TextureDictionary::from_resource(raw)?.to_resource_bytes_as(true),
        "ydr" => Drawable::from_resource(raw)?.to_resource_bytes_as(true),
        "ydd" => DrawableDictionary::from_resource(raw)?.to_resource_bytes_as(true),
        "yft" => FragType::from_resource(raw)?.to_resource_bytes_as(true),
        t => Err(Error::unsupported(format!("gen9 conversion of .{t}"))),
    }
}
