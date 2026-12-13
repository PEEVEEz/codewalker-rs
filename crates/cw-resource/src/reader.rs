//! Pointer-resolving reader for RSC7 resources.

use cw_core::glam::{Mat4, Vec2, Vec3, Vec4};
use cw_core::{Error, RawResource, Result};

pub const SYSTEM_BASE: u64 = 0x5000_0000;
pub const GRAPHICS_BASE: u64 = 0x6000_0000;

/// Read-only view of a resource's two memory segments.
#[derive(Clone, Copy)]
pub struct ResourceReader<'a> {
    pub system: &'a [u8],
    pub graphics: &'a [u8],
    pub version: u32,
    /// True when reading GTA V Enhanced (gen9) resources, whose layouts differ
    /// for some blocks (textures, shaders, vertex buffers).
    pub gen9: bool,
}

impl<'a> ResourceReader<'a> {
    pub fn new(res: &'a RawResource) -> Self {
        Self {
            system: &res.system,
            graphics: &res.graphics,
            version: res.version,
            gen9: false,
        }
    }

    pub fn from_parts(system: &'a [u8], graphics: &'a [u8], version: u32) -> Self {
        Self {
            system,
            graphics,
            version,
            gen9: false,
        }
    }

    /// Set the gen9 (Enhanced edition) layout flag.
    pub fn with_gen9(mut self, gen9: bool) -> Self {
        self.gen9 = gen9;
        self
    }

    /// Map a virtual address to (segment, offset).
    #[inline]
    pub fn resolve(&self, addr: u64) -> Result<(&'a [u8], usize)> {
        if addr & GRAPHICS_BASE == GRAPHICS_BASE {
            Ok((self.graphics, (addr & !GRAPHICS_BASE) as usize))
        } else if addr & SYSTEM_BASE == SYSTEM_BASE {
            Ok((self.system, (addr & !SYSTEM_BASE) as usize))
        } else {
            Err(Error::BadPointer(addr))
        }
    }

    /// Borrow `len` bytes at a virtual address.
    pub fn slice(&self, addr: u64, len: usize) -> Result<&'a [u8]> {
        let (seg, off) = self.resolve(addr)?;
        seg.get(off..off.checked_add(len).ok_or(Error::BadPointer(addr))?)
            .ok_or(Error::Eof {
                offset: addr,
                needed: len,
                len: seg.len(),
            })
    }

    /// A cursor positioned at the start of the system segment (root block).
    pub fn root(&self) -> ResCursor<'a> {
        ResCursor {
            r: *self,
            addr: SYSTEM_BASE,
        }
    }

    /// A cursor at an arbitrary virtual address.
    pub fn at(&self, addr: u64) -> ResCursor<'a> {
        ResCursor { r: *self, addr }
    }

    /// Read a block at `addr`; `None` if the pointer is null.
    pub fn read_at<T: ResRead>(&self, addr: u64) -> Result<Option<T>> {
        if addr == 0 {
            return Ok(None);
        }
        let mut c = self.at(addr);
        T::read(&mut c).map(Some)
    }

    /// Read a block at a non-null `addr`.
    pub fn read_req<T: ResRead>(&self, addr: u64) -> Result<T> {
        if addr == 0 {
            return Err(Error::BadPointer(0));
        }
        let mut c = self.at(addr);
        T::read(&mut c)
    }

    /// Read `count` consecutive blocks starting at `addr` (an inline array).
    pub fn read_array<T: ResRead>(&self, addr: u64, count: usize) -> Result<Vec<T>> {
        if addr == 0 || count == 0 {
            return Ok(Vec::new());
        }
        let mut c = self.at(addr);
        (0..count).map(|_| T::read(&mut c)).collect()
    }

    /// Read `count` pointers at `addr` and then the block each points to.
    /// Null pointers are skipped.
    pub fn read_pointer_array<T: ResRead>(&self, addr: u64, count: usize) -> Result<Vec<T>> {
        let ptrs = self.u64s(addr, count)?;
        let mut out = Vec::with_capacity(ptrs.len());
        for p in ptrs {
            if let Some(v) = self.read_at::<T>(p)? {
                out.push(v);
            }
        }
        Ok(out)
    }

    /// Like [`Self::read_pointer_array`] but keeps nulls as `None` (index-preserving).
    pub fn read_pointer_array_opt<T: ResRead>(
        &self,
        addr: u64,
        count: usize,
    ) -> Result<Vec<Option<T>>> {
        let ptrs = self.u64s(addr, count)?;
        ptrs.into_iter().map(|p| self.read_at::<T>(p)).collect()
    }

    /// Null-terminated string at `addr` (empty if null).
    pub fn string_at(&self, addr: u64) -> Result<String> {
        if addr == 0 {
            return Ok(String::new());
        }
        let (seg, off) = self.resolve(addr)?;
        let rest = seg.get(off..).ok_or(Error::BadPointer(addr))?;
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
    }

    pub fn bytes(&self, addr: u64, len: usize) -> Result<Vec<u8>> {
        if addr == 0 || len == 0 {
            return Ok(Vec::new());
        }
        Ok(self.slice(addr, len)?.to_vec())
    }

    pub fn u16s(&self, addr: u64, count: usize) -> Result<Vec<u16>> {
        self.prims(addr, count, 2, |b| u16::from_le_bytes([b[0], b[1]]))
    }
    pub fn i16s(&self, addr: u64, count: usize) -> Result<Vec<i16>> {
        self.prims(addr, count, 2, |b| i16::from_le_bytes([b[0], b[1]]))
    }
    pub fn u32s(&self, addr: u64, count: usize) -> Result<Vec<u32>> {
        self.prims(addr, count, 4, |b| {
            u32::from_le_bytes(b.try_into().unwrap())
        })
    }
    pub fn u64s(&self, addr: u64, count: usize) -> Result<Vec<u64>> {
        self.prims(addr, count, 8, |b| {
            u64::from_le_bytes(b.try_into().unwrap())
        })
    }
    pub fn f32s(&self, addr: u64, count: usize) -> Result<Vec<f32>> {
        self.prims(addr, count, 4, |b| {
            f32::from_le_bytes(b.try_into().unwrap())
        })
    }

    fn prims<T>(
        &self,
        addr: u64,
        count: usize,
        size: usize,
        f: impl Fn(&[u8]) -> T,
    ) -> Result<Vec<T>> {
        if addr == 0 || count == 0 {
            return Ok(Vec::new());
        }
        let s = self.slice(addr, count * size)?;
        Ok(s.chunks_exact(size).map(f).collect())
    }
}

/// Sequential reader at a virtual address inside a resource.
#[derive(Clone, Copy)]
pub struct ResCursor<'a> {
    pub r: ResourceReader<'a>,
    pub addr: u64,
}

macro_rules! cur_prim {
    ($name:ident, $t:ty, $n:expr) => {
        #[inline]
        pub fn $name(&mut self) -> Result<$t> {
            let s = self.r.slice(self.addr, $n)?;
            self.addr += $n;
            Ok(<$t>::from_le_bytes(s.try_into().unwrap()))
        }
    };
}

impl<'a> ResCursor<'a> {
    pub fn reader(&self) -> ResourceReader<'a> {
        self.r
    }
    pub fn version(&self) -> u32 {
        self.r.version
    }
    pub fn skip(&mut self, n: u64) {
        self.addr += n;
    }
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = self.r.slice(self.addr, n)?;
        self.addr += n as u64;
        Ok(s)
    }
    #[inline]
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    #[inline]
    pub fn i8(&mut self) -> Result<i8> {
        Ok(self.u8()? as i8)
    }
    cur_prim!(u16, u16, 2);
    cur_prim!(i16, i16, 2);
    cur_prim!(u32, u32, 4);
    cur_prim!(i32, i32, 4);
    cur_prim!(u64, u64, 8);
    cur_prim!(i64, i64, 8);
    cur_prim!(f32, f32, 4);

    pub fn vec2(&mut self) -> Result<Vec2> {
        Ok(Vec2::new(self.f32()?, self.f32()?))
    }
    pub fn vec3(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    pub fn vec4(&mut self) -> Result<Vec4> {
        Ok(Vec4::new(
            self.f32()?,
            self.f32()?,
            self.f32()?,
            self.f32()?,
        ))
    }
    /// 16 floats; same memory layout as SharpDX `Matrix` (translation in M41..M43
    /// = glam column 3).
    pub fn mat4(&mut self) -> Result<Mat4> {
        let mut m = [0f32; 16];
        for v in &mut m {
            *v = self.f32()?;
        }
        Ok(Mat4::from_cols_array(&m))
    }

    /// Read a nested block inline at the current position.
    pub fn read<T: ResRead>(&mut self) -> Result<T> {
        T::read(self)
    }

    /// Read a u64 pointer at the current position and follow it.
    pub fn read_ptr<T: ResRead>(&mut self) -> Result<Option<T>> {
        let p = self.u64()?;
        self.r.read_at(p)
    }

    /// Read a u64 string pointer and resolve it.
    pub fn read_string_ptr(&mut self) -> Result<String> {
        let p = self.u64()?;
        self.r.string_at(p)
    }
}

/// A block that can be read from a resource, mirroring CodeWalker's
/// `IResourceBlock.Read`. Implementations read their fields in order from the
/// cursor and follow pointers via `c.r`.
pub trait ResRead: Sized {
    fn read(c: &mut ResCursor<'_>) -> Result<Self>;
}

macro_rules! prim_resread {
    ($($t:ty => $m:ident),*) => { $(impl ResRead for $t { fn read(c: &mut ResCursor<'_>) -> Result<Self> { c.$m() } })* };
}
prim_resread!(u8 => u8, u16 => u16, u32 => u32, u64 => u64, i16 => i16, i32 => i32, f32 => f32,
    Vec2 => vec2, Vec3 => vec3, Vec4 => vec4, Mat4 => mat4);
