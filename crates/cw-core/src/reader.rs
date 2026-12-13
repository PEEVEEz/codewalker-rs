//! Binary reader/writer over byte slices.

use glam::{Mat4, Vec2, Vec3, Vec4};

use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Endian {
    #[default]
    Little,
    Big,
}

macro_rules! read_prim {
    ($name:ident, $t:ty, $n:expr) => {
        #[inline]
        pub fn $name(&mut self) -> Result<$t> {
            let b: [u8; $n] = self.array()?;
            Ok(match self.endian {
                Endian::Little => <$t>::from_le_bytes(b),
                Endian::Big => <$t>::from_be_bytes(b),
            })
        }
    };
}

/// Sequential reader over a byte slice.
#[derive(Clone, Debug)]
pub struct DataReader<'a> {
    data: &'a [u8],
    pos: usize,
    pub endian: Endian,
}

impl<'a> DataReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            endian: Endian::Little,
        }
    }

    pub fn with_endian(data: &'a [u8], endian: Endian) -> Self {
        Self {
            data,
            pos: 0,
            endian,
        }
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }
    pub fn position(&self) -> usize {
        self.pos
    }
    pub fn set_position(&mut self, pos: usize) {
        self.pos = pos;
    }
    pub fn seek(&mut self, pos: usize) -> &mut Self {
        self.pos = pos;
        self
    }
    pub fn skip(&mut self, n: usize) {
        self.pos += n;
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// Borrow the next `n` bytes and advance.
    #[inline]
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.data.len())
            .ok_or(Error::Eof {
                offset: self.pos as u64,
                needed: n,
                len: self.data.len(),
            })?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    #[inline]
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let s = self.bytes(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(s);
        Ok(a)
    }

    #[inline]
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    #[inline]
    pub fn i8(&mut self) -> Result<i8> {
        Ok(self.u8()? as i8)
    }
    read_prim!(u16, u16, 2);
    read_prim!(i16, i16, 2);
    read_prim!(u32, u32, 4);
    read_prim!(i32, i32, 4);
    read_prim!(u64, u64, 8);
    read_prim!(i64, i64, 8);
    read_prim!(f32, f32, 4);
    read_prim!(f64, f64, 8);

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
    /// 16 floats, row-major as stored by the game (same memory layout as
    /// SharpDX `Matrix`, i.e. glam column-major with translation in the 4th column).
    pub fn mat4(&mut self) -> Result<Mat4> {
        let mut m = [0f32; 16];
        for v in &mut m {
            *v = self.f32()?;
        }
        Ok(Mat4::from_cols_array(&m))
    }

    /// Null-terminated string (lossy UTF-8).
    pub fn cstring(&mut self) -> Result<String> {
        let rest = &self.data[self.pos.min(self.data.len())..];
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        let s = String::from_utf8_lossy(&rest[..end]).into_owned();
        self.pos += (end + 1).min(rest.len().max(end));
        Ok(s)
    }

    /// Fixed-length string, trimmed at the first NUL.
    pub fn fixed_string(&mut self, n: usize) -> Result<String> {
        let b = self.bytes(n)?;
        let end = b.iter().position(|&c| c == 0).unwrap_or(n);
        Ok(String::from_utf8_lossy(&b[..end]).into_owned())
    }

    pub fn u16_vec(&mut self, count: usize) -> Result<Vec<u16>> {
        (0..count).map(|_| self.u16()).collect()
    }
    pub fn u32_vec(&mut self, count: usize) -> Result<Vec<u32>> {
        (0..count).map(|_| self.u32()).collect()
    }
    pub fn u64_vec(&mut self, count: usize) -> Result<Vec<u64>> {
        (0..count).map(|_| self.u64()).collect()
    }
    pub fn f32_vec(&mut self, count: usize) -> Result<Vec<f32>> {
        (0..count).map(|_| self.f32()).collect()
    }
}

/// Growable binary writer.
#[derive(Clone, Debug, Default)]
pub struct DataWriter {
    pub buf: Vec<u8>,
    pub endian: Endian,
}

macro_rules! write_prim {
    ($name:ident, $t:ty) => {
        #[inline]
        pub fn $name(&mut self, v: $t) {
            match self.endian {
                Endian::Little => self.buf.extend_from_slice(&v.to_le_bytes()),
                Endian::Big => self.buf.extend_from_slice(&v.to_be_bytes()),
            }
        }
    };
}

impl DataWriter {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_endian(endian: Endian) -> Self {
        Self {
            buf: Vec::new(),
            endian,
        }
    }
    pub fn len(&self) -> usize {
        self.buf.len()
    }
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
    pub fn into_inner(self) -> Vec<u8> {
        self.buf
    }
    pub fn bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    write_prim!(u16, u16);
    write_prim!(i16, i16);
    write_prim!(u32, u32);
    write_prim!(i32, i32);
    write_prim!(u64, u64);
    write_prim!(i64, i64);
    write_prim!(f32, f32);
    write_prim!(f64, f64);
    pub fn vec3(&mut self, v: Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }
    pub fn vec4(&mut self, v: Vec4) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
        self.f32(v.w);
    }
    pub fn cstring(&mut self, s: &str) {
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }
    /// Pad with zeros to a multiple of `align`.
    pub fn align(&mut self, align: usize) {
        while !self.buf.len().is_multiple_of(align) {
            self.buf.push(0);
        }
    }
    /// Overwrite a u32 at an earlier offset.
    pub fn patch_u32(&mut self, offset: usize, v: u32) {
        let b = match self.endian {
            Endian::Little => v.to_le_bytes(),
            Endian::Big => v.to_be_bytes(),
        };
        self.buf[offset..offset + 4].copy_from_slice(&b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let mut w = DataWriter::new();
        w.u32(0xDEADBEEF);
        w.f32(1.5);
        w.cstring("hi");
        w.u16(7);
        let mut r = DataReader::new(&w.buf);
        assert_eq!(r.u32().unwrap(), 0xDEADBEEF);
        assert_eq!(r.f32().unwrap(), 1.5);
        assert_eq!(r.cstring().unwrap(), "hi");
        assert_eq!(r.u16().unwrap(), 7);
        assert!(r.u8().is_err());
    }
}
