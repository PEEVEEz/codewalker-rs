//! Shared resource building blocks (ports of ResourceBaseTypes.cs / ResourceFile.cs).

use cw_core::Result;
use cw_core::glam::Vec4;

use crate::reader::{ResCursor, ResRead, ResourceReader};

/// `pgBase` / CodeWalker `ResourceFileBase` (16 bytes): VFT, unknown, pages-info pointer.
#[derive(Clone, Debug, Default)]
pub struct ResourceFileBase {
    pub vft: u32,
    pub unknown: u32,
    pub pages_info_ptr: u64,
}

impl ResRead for ResourceFileBase {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            vft: c.u32()?,
            unknown: c.u32()?,
            pages_info_ptr: c.u64()?,
        })
    }
}

/// Header shared by `ResourceSimpleList64*` and `ResourcePointerList64` (16 bytes):
/// pointer, count, capacity, 4 bytes padding.
#[derive(Clone, Copy, Debug, Default)]
pub struct ListHeader {
    pub ptr: u64,
    pub count: u16,
    pub capacity: u16,
}

impl ResRead for ListHeader {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let ptr = c.u64()?;
        let count = c.u16()?;
        let capacity = c.u16()?;
        c.skip(4);
        Ok(Self {
            ptr,
            count,
            capacity,
        })
    }
}

impl ListHeader {
    pub fn len(&self) -> usize {
        self.count as usize
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0 || self.ptr == 0
    }
    /// `ResourceSimpleList64<T>`: `count` blocks stored inline at `ptr`.
    pub fn items<T: ResRead>(&self, r: &ResourceReader<'_>) -> Result<Vec<T>> {
        r.read_array(self.ptr, self.len())
    }
    /// `ResourcePointerList64<T>`: `count` pointers at `ptr`, each to a block.
    pub fn pointers<T: ResRead>(&self, r: &ResourceReader<'_>) -> Result<Vec<T>> {
        r.read_pointer_array(self.ptr, self.len())
    }
    /// Pointer list keeping null entries as `None`.
    pub fn pointers_opt<T: ResRead>(&self, r: &ResourceReader<'_>) -> Result<Vec<Option<T>>> {
        r.read_pointer_array_opt(self.ptr, self.len())
    }
    pub fn u16s(&self, r: &ResourceReader<'_>) -> Result<Vec<u16>> {
        r.u16s(self.ptr, self.len())
    }
    pub fn u32s(&self, r: &ResourceReader<'_>) -> Result<Vec<u32>> {
        r.u32s(self.ptr, self.len())
    }
    pub fn u64s(&self, r: &ResourceReader<'_>) -> Result<Vec<u64>> {
        r.u64s(self.ptr, self.len())
    }
    pub fn f32s(&self, r: &ResourceReader<'_>) -> Result<Vec<f32>> {
        r.f32s(self.ptr, self.len())
    }
    pub fn bytes(&self, r: &ResourceReader<'_>) -> Result<Vec<u8>> {
        r.bytes(self.ptr, self.len())
    }
}

/// `pgDictionary<T>` layout used by texture dictionaries, drawable dictionaries, etc.:
/// ResourceFileBase, 4×u32, hash list (u32), pointer list (T).
#[derive(Clone, Debug, Default)]
pub struct PgDictionaryHeader {
    pub base: ResourceFileBase,
    pub unknown_10h: u32,
    pub unknown_14h: u32,
    pub unknown_18h: u32,
    pub unknown_1ch: u32,
    pub hashes: ListHeader,
    pub items: ListHeader,
}

impl ResRead for PgDictionaryHeader {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            base: c.read()?,
            unknown_10h: c.u32()?,
            unknown_14h: c.u32()?,
            unknown_18h: c.u32()?,
            unknown_1ch: c.u32()?,
            hashes: c.read()?,
            items: c.read()?,
        })
    }
}

/// `AABB_s`: min and max as Vec4 (32 bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct Aabb {
    pub min: Vec4,
    pub max: Vec4,
}

impl ResRead for Aabb {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            min: c.vec4()?,
            max: c.vec4()?,
        })
    }
}

/// Build a test resource from a system buffer only (for unit tests in format crates).
pub fn test_resource(system: Vec<u8>, graphics: Vec<u8>, version: u32) -> cw_core::RawResource {
    cw_core::RawResource {
        version,
        system,
        graphics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;

    #[test]
    fn list_and_pointers() {
        // root: ListHeader -> 2 u32 at 0x20; string pointer at 0x10 -> "abc" at 0x30
        let mut w = DataWriter::new();
        w.u64(0x5000_0020);
        w.u16(2);
        w.u16(2);
        w.u32(0);
        w.u64(0x5000_0030);
        w.u64(0);
        w.u32(11);
        w.u32(22);
        w.align(16);
        w.cstring("abc");
        let res = test_resource(w.into_inner(), vec![], 1);
        let r = ResourceReader::new(&res);
        let mut c = r.root();
        let l: ListHeader = c.read().unwrap();
        assert_eq!(l.u32s(&r).unwrap(), vec![11, 22]);
        assert_eq!(c.read_string_ptr().unwrap(), "abc");
        assert!(r.read_at::<u32>(0).unwrap().is_none());
    }
}
