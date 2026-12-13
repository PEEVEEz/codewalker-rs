//! Shared helpers of the XML importers (`XmlMeta`, `XmlPso`, `XmlRbf`): hashing of names, number
//! parsing with C# semantics and `XmlNode.InnerText`.

use cw_core::{Error, JenkIndex, Result};
use roxmltree::Node;

/// `XmlMeta.GetHash`: empty -> 0, `hash_XXXXXXXX` -> that value, else the (case sensitive) joaat
/// hash of the text (also registered in the global [`JenkIndex`]).
pub fn get_hash(s: &str) -> u32 {
    if s.is_empty() {
        return 0;
    }
    if let Some(h) = s.strip_prefix("hash_")
        && let Ok(v) = u32::from_str_radix(h, 16)
    {
        return v;
    }
    JenkIndex::global().ensure(s);
    cw_core::joaat(s)
}

/// `FloatUtil.Parse`: invariant culture floats, plus `NaN` / `Infinity`.
pub fn parse_float(s: &str) -> Result<f32> {
    let t = s.trim();
    match t {
        "NaN" => return Ok(f32::NAN),
        "Infinity" | "∞" => return Ok(f32::INFINITY),
        "-Infinity" | "-∞" => return Ok(f32::NEG_INFINITY),
        _ => {}
    }
    t.parse::<f32>()
        .map_err(|_| Error::invalid(format!("invalid float '{s}'")))
}

macro_rules! parse_int {
    ($name:ident, $t:ty) => {
        /// `Convert.ToXxx(string)` (decimal, optional sign).
        pub fn $name(s: &str) -> Result<$t> {
            let t = s.trim();
            let t = t.strip_prefix('+').unwrap_or(t);
            t.parse::<$t>()
                .map_err(|_| Error::invalid(format!("invalid number '{s}'")))
        }
    };
}
parse_int!(parse_i8, i8);
parse_int!(parse_i16, i16);
parse_int!(parse_i32, i32);
parse_int!(parse_u64, u64);

/// `Convert.ToByte`, lenient: a negative value is reinterpreted as the signed byte's bits.
pub fn parse_u8(s: &str) -> Result<u8> {
    parse_u8_strict(s).or_else(|e| parse_i8(s).map(|v| v as u8).map_err(|_| e))
}
fn parse_u8_strict(s: &str) -> Result<u8> {
    let t = s.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    t.parse::<u8>()
        .map_err(|_| Error::invalid(format!("invalid number '{s}'")))
}
/// `Convert.ToUInt16`, lenient for negative values (PSO files print some unsigned fields signed).
pub fn parse_u16(s: &str) -> Result<u16> {
    let t = s.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    t.parse::<u16>()
        .or_else(|_| t.parse::<i16>().map(|v| v as u16))
        .map_err(|_| Error::invalid(format!("invalid number '{s}'")))
}
/// `Convert.ToUInt32`, lenient for negative values (PSO files print some unsigned fields signed).
pub fn parse_u32(s: &str) -> Result<u32> {
    let t = s.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    t.parse::<u32>()
        .or_else(|_| t.parse::<i32>().map(|v| v as u32))
        .map_err(|_| Error::invalid(format!("invalid number '{s}'")))
}

/// Hexadecimal `uint` (`Convert.ToUInt32(s, 16)`), with optional `0x`.
pub fn parse_hex_u32(s: &str) -> Result<u32> {
    let t = s.trim();
    let t = t.strip_prefix("0x").unwrap_or(t);
    u32::from_str_radix(t, 16).map_err(|_| Error::invalid(format!("invalid hex number '{s}'")))
}

/// `XmlNode.InnerText`: the concatenated text of all descendants.
pub fn inner_text(n: Node<'_, '_>) -> String {
    let mut s = String::new();
    for d in n.descendants() {
        if d.is_text() {
            s.push_str(d.text().unwrap_or(""));
        }
    }
    s
}

/// Attribute value or an error naming the missing attribute.
pub fn attr<'a>(n: Node<'a, '_>, name: &str) -> Result<&'a str> {
    n.attribute(name).ok_or_else(|| {
        Error::invalid(format!(
            "<{}> is missing the '{name}' attribute",
            n.tag_name().name()
        ))
    })
}

/// `x`/`y`/`z`/`w` attribute as float.
pub fn attr_f32(n: Node<'_, '_>, name: &str) -> Result<f32> {
    parse_float(attr(n, name)?)
}

/// Element children.
pub fn elements<'a, 'b>(n: Node<'a, 'b>) -> impl Iterator<Item = Node<'a, 'b>> {
    n.children().filter(|c| c.is_element())
}

/// First element child whose name hashes to `hash` (`GetEntryNode`).
pub fn entry_node<'a, 'b>(n: Node<'a, 'b>, hash: u32) -> Option<Node<'a, 'b>> {
    elements(n).find(|c| get_hash(c.tag_name().name()) == hash)
}

/// Parse an XML document, ignoring a leading BOM.
pub fn parse_doc(xml: &str) -> Result<roxmltree::Document<'_>> {
    let x = xml.trim_start_matches('\u{feff}');
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(x, opts)
        .map_err(|e| Error::invalid(format!("XML error: {e}")))
}

/// Split into whitespace separated tokens.
pub fn tokens(s: &str) -> impl Iterator<Item = &str> {
    s.split_ascii_whitespace()
}

/// `Split(string, chunk)`: fixed-size chunks of `n` characters.
pub fn chunks(s: &str, n: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let e = (i + n).min(s.len());
        out.push(s.get(i..e).unwrap_or(""));
        i = e;
    }
    out
}
