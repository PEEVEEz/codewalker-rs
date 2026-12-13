//! Writing textures and texture dictionaries (the `Write` / `GetReferences` side of CodeWalker's
//! `Texture.cs`).

use cw_core::{Error, Result, joaat_lower};

use crate::base::ResourceFileBase;
use crate::builder::{BlockId, BlockWriter, ResWrite, ResourceBuilder, Segment, build_rsc7};
use crate::texture::{Texture, TextureBase, TextureDictionary, YTD_VERSION_GEN9};

/// Resource version of legacy `.ytd` files.
pub const YTD_VERSION: u32 = 13;

impl TextureBase {
    /// Write the 80 byte legacy `TextureBase` block inline (`TextureBase.Write`), adding the name
    /// string block. Used by textures and by shader-parameter texture references.
    pub fn write_base(&self, w: &mut BlockWriter, b: &mut ResourceBuilder) -> Result<()> {
        if b.gen9 {
            // TODO(gen9): Enhanced texture headers (block count/stride computation, SRVs).
            return Err(Error::unsupported("writing gen9 textures"));
        }
        let name = b.opt_string(&self.name);
        let start = w.pos();
        w.u32(self.vft);
        w.u32(self.unknown_4h);
        w.u32(self.unknown_8h);
        w.u32(self.unknown_ch);
        w.u32(self.unknown_10h);
        w.u32(self.unknown_14h);
        w.u32(self.unknown_18h);
        w.u32(self.unknown_1ch);
        w.u32(self.unknown_20h);
        w.u32(self.unknown_24h);
        w.ptr(name);
        w.u16(self.unknown_30h);
        w.u16(self.unknown_32h);
        w.u32(self.unknown_34h);
        w.u32(self.unknown_38h);
        w.u32(self.unknown_3ch);
        w.u32(self.usage_data);
        w.u32(self.unknown_44h);
        w.u32(self.extra_flags);
        w.u32(self.unknown_4ch);
        debug_assert_eq!(w.pos() - start, 80);
        Ok(())
    }
}

impl ResWrite for TextureBase {
    fn write(&self, w: &mut BlockWriter, b: &mut ResourceBuilder) -> Result<()> {
        self.write_base(w, b)
    }
}

impl ResWrite for Texture {
    /// `Texture.Write`: base + 64 byte tail (144 bytes); the pixel data becomes a graphics block.
    fn write(&self, w: &mut BlockWriter, b: &mut ResourceBuilder) -> Result<()> {
        let start = w.pos();
        self.base.write_base(w, b)?;
        let data = b.opt_bytes(Segment::Graphics, self.data.clone());
        w.u16(self.width);
        w.u16(self.height);
        w.u16(self.depth);
        w.u16(self.stride);
        w.u32(self.format.to_u32());
        w.u8(self.unknown_5ch);
        w.u8(self.levels);
        w.u16(self.unknown_5eh);
        w.u32(self.unknown_60h);
        w.u32(self.unknown_64h);
        w.u32(self.unknown_68h);
        w.u32(self.unknown_6ch);
        w.ptr(data);
        w.u32(self.unknown_78h);
        w.u32(self.unknown_7ch);
        w.u32(self.unknown_80h);
        w.u32(self.unknown_84h);
        w.u32(self.unknown_88h);
        w.u32(self.unknown_8ch);
        debug_assert_eq!(w.pos() - start, 144);
        Ok(())
    }
}

impl Texture {
    /// Add this texture as its own block.
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        if b.gen9 {
            return self.write_block_gen9(b);
        }
        b.add_block(self)
    }

    /// Fill in the fields CodeWalker sets for a texture created from XML/DDS (`new Texture()`
    /// defaults: `Unknown_4h = 1`, `Unknown_30h = 1`, `Depth = 1`) and the name hash.
    pub fn set_name_and_hash(&mut self, name: &str) {
        self.name = name.to_string();
        self.name_hash = if name.is_empty() {
            0
        } else {
            cw_core::JenkIndex::global().insert(joaat_lower(name), name);
            joaat_lower(name)
        };
    }
}

impl TextureDictionary {
    /// Write the dictionary block (`TextureDictionary.Write`). `root` controls whether the
    /// pages-info pointer is written (only the resource root has one; embedded dictionaries in
    /// drawables write 0).
    pub fn write_dict(
        &self,
        w: &mut BlockWriter,
        b: &mut ResourceBuilder,
        root: bool,
    ) -> Result<()> {
        let start = w.pos();
        let hashes = b.add_u32s(&self.hashes);
        let mut ptrs = Vec::with_capacity(self.textures.len());
        for t in &self.textures {
            ptrs.push(Some(t.write_block(b)?));
        }
        let texs = b.add_pointer_array(&ptrs);
        let base = ResourceFileBase {
            // `TextureDictionary.EnsureGen9`: FileVFT = 0, FileUnknown = 1
            vft: if b.gen9 { 0 } else { self.header.base.vft },
            unknown: if b.gen9 { 1 } else { self.header.base.unknown },
            pages_info_ptr: 0,
        };
        if root {
            w.file_base(b, &base);
        } else {
            w.u32(base.vft);
            w.u32(base.unknown);
            w.u64(0);
        }
        w.u32(self.header.unknown_10h);
        w.u32(self.header.unknown_14h);
        w.u32(self.header.unknown_18h);
        w.u32(self.header.unknown_1ch);
        w.list(hashes, self.hashes.len());
        w.list(texs, self.textures.len());
        debug_assert_eq!(w.pos() - start, 64);
        Ok(())
    }

    /// Add the dictionary as a block (`root` as in [`Self::write_dict`]).
    pub fn write_block(&self, b: &mut ResourceBuilder, root: bool) -> Result<BlockId> {
        let mut w = BlockWriter::with_capacity(64);
        self.write_dict(&mut w, b, root)?;
        Ok(b.add(Segment::System, w))
    }

    /// Build a complete `.ytd` file (`YtdFile.Save`, legacy version 13).
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        self.to_resource_bytes_as(self.gen9 || crate::gen9::output_gen9())
    }

    /// Build a complete `.ytd` file with the legacy (version 13) or the gen9 (version 5) layout
    /// (`YtdFile.Save` with `RpfManager.IsGen9` set accordingly).
    pub fn to_resource_bytes_as(&self, gen9: bool) -> Result<Vec<u8>> {
        let mut b = if gen9 {
            ResourceBuilder::new_gen9()
        } else {
            ResourceBuilder::new()
        };
        let root = self.write_block(&mut b, true)?;
        build_rsc7(b, root, if gen9 { YTD_VERSION_GEN9 } else { YTD_VERSION })
    }

    /// `BuildFromTextureList`: sort textures by name hash and rebuild the hash list.
    pub fn from_textures(mut textures: Vec<Texture>) -> Self {
        textures.sort_by_key(|t| t.name_hash);
        let mut d = Self::new_empty();
        d.hashes = textures.iter().map(|t| t.name_hash).collect();
        d.textures = textures;
        d
    }

    /// A new empty dictionary with CodeWalker's default header values
    /// (`FileUnknown = 1`, `Unknown_18h = 1`).
    pub fn new_empty() -> Self {
        let mut d = Self::default();
        d.header.base.unknown = 1;
        d.header.unknown_18h = 1;
        d
    }

    /// `true` if this dictionary uses the gen9 layout (resource version 5).
    pub fn is_gen9_version(version: u32) -> bool {
        version == YTD_VERSION_GEN9
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::parse_rsc7;
    use crate::texture::TextureFormat;

    pub(crate) fn sample_texture(name: &str, w: u16, h: u16) -> Texture {
        let mut t = Texture::default();
        t.set_name_and_hash(name);
        t.width = w;
        t.height = h;
        t.depth = 1;
        t.levels = 2;
        t.format = TextureFormat::Dxt1;
        t.stride = (w / 4) * 8;
        t.usage_data = 1 | (1 << 29);
        let full = t.stride as usize * h as usize;
        let full = full + full / 4;
        t.data = (0..full).map(|i| (i * 7) as u8).collect();
        t
    }

    #[test]
    fn ytd_roundtrip() {
        let d = TextureDictionary::from_textures(vec![
            sample_texture("zeta", 16, 16),
            sample_texture("alpha", 32, 8),
        ]);
        let bytes = d.to_resource_bytes().unwrap();
        let raw = parse_rsc7(&bytes).unwrap();
        assert_eq!(raw.version, 13);
        let d2 = TextureDictionary::from_resource(&raw).unwrap();
        assert_eq!(d2.hashes, d.hashes);
        assert_eq!(d2.textures.len(), 2);
        for (a, b) in d.textures.iter().zip(&d2.textures) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.width, b.width);
            assert_eq!(a.height, b.height);
            assert_eq!(a.format, b.format);
            assert_eq!(a.levels, b.levels);
            assert_eq!(a.usage_data, b.usage_data);
            assert_eq!(a.data, b.data);
        }
        assert_ne!(d2.header.base.pages_info_ptr, 0);
    }
}
