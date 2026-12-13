//! Small helpers shared by the Meta / PSO / RBF code: C#-compatible float
//! formatting, byte-slice readers and XML escaping.

use cw_core::{Error, Result};

/// Format a float exactly like CodeWalker's `FloatUtil.ToString` (invariant culture,
/// shortest round-trip digits, `E+XX` notation for large or tiny magnitudes).
pub fn float_to_string(f: f32) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0" } else { "0" }.to_string();
    }
    // `{:e}` yields the shortest round-trip digits as "d.ddde<exp>".
    let s = format!("{:e}", f.abs());
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let neg = f < 0.0;
    let dig_pos = exp + 1; // position of the decimal point relative to the digits
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if !(-3..=7).contains(&dig_pos) {
        // scientific
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('E');
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.abs()));
    } else if dig_pos <= 0 {
        out.push_str("0.");
        for _ in 0..(-dig_pos) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let dp = dig_pos as usize;
        if digits.len() <= dp {
            out.push_str(&digits);
            for _ in 0..(dp - digits.len()) {
                out.push('0');
            }
        } else {
            out.push_str(&digits[..dp]);
            out.push('.');
            out.push_str(&digits[dp..]);
        }
    }
    out
}

/// `x="…" y="…" z="…"` style attribute strings.
pub(crate) fn xyz_attrs(x: f32, y: f32, z: f32) -> String {
    format!(
        "x=\"{}\" y=\"{}\" z=\"{}\"",
        float_to_string(x),
        float_to_string(y),
        float_to_string(z)
    )
}

/// `"a, b, c"` vector formatting (`FloatUtil.GetVector3String`).
pub(crate) fn vec3_string(x: f32, y: f32, z: f32) -> String {
    format!(
        "{}, {}, {}",
        float_to_string(x),
        float_to_string(y),
        float_to_string(z)
    )
}

/// XML-escape text like CodeWalker's `XmlEscape` (also escapes `"`).
pub fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

fn oob(off: i64, need: usize, len: usize) -> Error {
    Error::Eof {
        offset: off.max(0) as u64,
        needed: need,
        len,
    }
}

/// Bounds-checked little-endian byte slice accessors (offset may be negative -> error).
pub(crate) fn slice_at(data: &[u8], off: i64, n: usize) -> Result<&[u8]> {
    if off < 0 {
        return Err(oob(off, n, data.len()));
    }
    let o = off as usize;
    data.get(o..o.checked_add(n).ok_or_else(|| oob(off, n, data.len()))?)
        .ok_or_else(|| oob(off, n, data.len()))
}

macro_rules! le_fn {
    ($name:ident, $be:ident, $t:ty, $n:expr) => {
        pub(crate) fn $name(data: &[u8], off: i64) -> Result<$t> {
            let s = slice_at(data, off, $n)?;
            Ok(<$t>::from_le_bytes(
                s.try_into().map_err(|_| oob(off, $n, data.len()))?,
            ))
        }
        #[allow(dead_code)]
        pub(crate) fn $be(data: &[u8], off: i64) -> Result<$t> {
            let s = slice_at(data, off, $n)?;
            Ok(<$t>::from_be_bytes(
                s.try_into().map_err(|_| oob(off, $n, data.len()))?,
            ))
        }
    };
}
le_fn!(le_u16, be_u16, u16, 2);
le_fn!(le_i16, be_i16, i16, 2);
le_fn!(le_u32, be_u32, u32, 4);
le_fn!(le_i32, be_i32, i32, 4);
le_fn!(le_u64, be_u64, u64, 8);
le_fn!(le_f32, be_f32, f32, 4);

pub(crate) fn byte_at(data: &[u8], off: i64) -> Result<u8> {
    Ok(slice_at(data, off, 1)?[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_formatting_matches_csharp() {
        assert_eq!(float_to_string(0.0), "0");
        assert_eq!(float_to_string(1.0), "1");
        assert_eq!(float_to_string(-1.5), "-1.5");
        assert_eq!(float_to_string(0.1), "0.1");
        assert_eq!(float_to_string(123.456), "123.456");
        assert_eq!(float_to_string(0.0001), "0.0001");
        assert_eq!(float_to_string(0.00001), "1E-05");
        assert_eq!(float_to_string(1e10), "1E+10");
        assert_eq!(float_to_string(1234567.0), "1234567");
        assert_eq!(float_to_string(f32::NAN), "NaN");
        assert_eq!(float_to_string(0.5), "0.5");
        assert_eq!(float_to_string(100.0), "100");
        assert_eq!(float_to_string(3.4028235e38), "3.4028235E+38");
    }
}
