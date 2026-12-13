//! CodeWalker XML conversion for resources (`YtdXml`, `YdrXml`, `YddXml`, `YftXml`, `YbnXml` and
//! their `Xml*` import counterparts), plus the shared writing/reading helpers (`MetaXmlBase`,
//! `Xml`, `FloatUtil`).
//!
//! Entry points: [`export`] (`MetaXml.GetXml`) and [`import`] (`XmlMeta.GetData`). Node (`.ynd`)
//! and navmesh (`.ynv`) XML live in `cw_formats::xml`, which also dispatches to this module for
//! the resource types handled here.

use std::fmt::Display;
use std::path::Path;

use cw_core::glam::{Mat4, Vec2, Vec3, Vec4};
use cw_core::{Error, JenkIndex, RawResource, Result};

/// `MetaXmlBase.XmlHeader`.
pub const XML_HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>";

/// Normalise a file type argument: `"ytd"`, `".ytd"`, `"YTD"`, `"foo.ytd"` and `"foo.ytd.xml"` all
/// give `"ytd"`.
pub fn normalize_file_type(file_type: &str) -> String {
    let mut t = file_type.trim().to_ascii_lowercase();
    if let Some(s) = t.strip_suffix(".xml") {
        t = s.to_string();
    }
    match t.rfind('.') {
        Some(i) => t[i + 1..].to_string(),
        None => t,
    }
}

/// Export a resource as CodeWalker XML (`MetaXml.GetXml`). `file_type` is the extension
/// (`ytd`, `ydr`, `ydd`, `yft`, `ybn`). Textures are written as `.dds` files into
/// `textures_out` when given.
pub fn export(file_type: &str, raw: &RawResource, textures_out: Option<&Path>) -> Result<String> {
    match normalize_file_type(file_type).as_str() {
        "ytd" => crate::texture_xml::ytd_to_xml(raw, textures_out),
        "ybn" => crate::bounds_xml::ybn_to_xml(raw),
        "ydr" => crate::drawable_xml::ydr_to_xml(raw, textures_out),
        "ydd" => crate::drawable_xml::ydd_to_xml(raw, textures_out),
        "yft" => crate::frag_xml::yft_to_xml(raw, textures_out),
        "ynd" | "ynv" => Err(Error::unsupported(
            "ynd/ynv XML is handled by cw_formats::xml::export",
        )),
        t => Err(Error::unsupported(format!("XML export for .{t}"))),
    }
}

/// Import CodeWalker XML and build the resource (`XmlMeta.GetData`). Returns the complete RSC7
/// file bytes. Textures referenced by `FileName` are loaded from `textures_dir`.
pub fn import(file_type: &str, xml: &str, textures_dir: Option<&Path>) -> Result<Vec<u8>> {
    match normalize_file_type(file_type).as_str() {
        "ytd" => crate::texture_xml::xml_to_ytd(xml, textures_dir),
        "ybn" => crate::bounds_xml::xml_to_ybn(xml),
        "ydr" => crate::drawable_xml::xml_to_ydr(xml, textures_dir),
        "ydd" => crate::drawable_xml::xml_to_ydd(xml, textures_dir),
        "yft" => crate::frag_xml::xml_to_yft(xml, textures_dir),
        "ynd" | "ynv" => Err(Error::unsupported(
            "ynd/ynv XML is handled by cw_formats::xml::import",
        )),
        t => Err(Error::unsupported(format!("XML import for .{t}"))),
    }
}

/// File types handled by [`export`] / [`import`].
pub const SUPPORTED_TYPES: &[&str] = &["ytd", "ydr", "ydd", "yft", "ybn"];

// ---------------------------------------------------------------------------------------------
// Formatting (FloatUtil / MetaXmlBase)
// ---------------------------------------------------------------------------------------------

/// Format a float like CodeWalker's `FloatUtil.ToString`: `f.ToString()` (general format with 7
/// significant digits) if that round-trips, otherwise `"G9"`. Exponents use the `E+XX` form.
pub fn f32_str(f: f32) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0" } else { "0" }.to_string();
    }
    let s = g_format(f, 7);
    if s.parse::<f32>().ok() == Some(f) {
        return s;
    }
    g_format(f, 9)
}

/// .NET "G<prec>" formatting of a finite non-zero float.
fn g_format(f: f32, prec: usize) -> String {
    let s = format!("{:.*e}", prec - 1, f.abs() as f64);
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let mut digits: String = mant.chars().filter(|c| *c != '.').collect();
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    let mut out = String::new();
    if f < 0.0 {
        out.push('-');
    }
    if exp >= prec as i32 || exp < -4 {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('E');
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.abs()));
    } else if exp < 0 {
        out.push_str("0.");
        for _ in 0..(-exp - 1) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let dp = exp as usize + 1;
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

/// `FloatUtil.GetVector2String`: `"x, y"`.
pub fn vec2_str(v: Vec2) -> String {
    format!("{}, {}", f32_str(v.x), f32_str(v.y))
}
/// `FloatUtil.GetVector3String`: `"x, y, z"`.
pub fn vec3_str(v: Vec3) -> String {
    format!("{}, {}, {}", f32_str(v.x), f32_str(v.y), f32_str(v.z))
}
/// `FloatUtil.GetVector4String`: `"x, y, z, w"`.
pub fn vec4_str(v: Vec4) -> String {
    format!(
        "{}, {}, {}, {}",
        f32_str(v.x),
        f32_str(v.y),
        f32_str(v.z),
        f32_str(v.w)
    )
}
/// `FloatUtil.GetVector2XmlString`: `x="…" y="…"`.
pub fn vec2_xml(v: Vec2) -> String {
    format!("x=\"{}\" y=\"{}\"", f32_str(v.x), f32_str(v.y))
}
/// `FloatUtil.GetVector3XmlString`: `x="…" y="…" z="…"`.
pub fn vec3_xml(v: Vec3) -> String {
    format!(
        "x=\"{}\" y=\"{}\" z=\"{}\"",
        f32_str(v.x),
        f32_str(v.y),
        f32_str(v.z)
    )
}
/// `FloatUtil.GetVector4XmlString`: `x="…" y="…" z="…" w="…"`.
pub fn vec4_xml(v: Vec4) -> String {
    format!(
        "x=\"{}\" y=\"{}\" z=\"{}\" w=\"{}\"",
        f32_str(v.x),
        f32_str(v.y),
        f32_str(v.z),
        f32_str(v.w)
    )
}

/// `MetaXmlBase.HashString(MetaHash)`: known name, `""` for 0, else `hash_XXXXXXXX`.
pub fn hash_str(h: u32) -> String {
    if h == 0 {
        return String::new();
    }
    match JenkIndex::global().get(h) {
        Some(s) => s,
        None => format!("hash_{h:08X}"),
    }
}

/// `MetaXmlBase.UintString`: `0x` + uppercase hex.
pub fn uint_str(h: u32) -> String {
    format!("0x{h:X}")
}

/// `MetaXmlBase.XmlEscape` (also escapes `"`).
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

/// `XmlMeta.GetHash`: `hash_XXXXXXXX` → value, empty → 0, otherwise joaat of the text (the name is
/// added to the global [`JenkIndex`]).
pub fn parse_hash(s: &str) -> u32 {
    let t = s.trim();
    if t.is_empty() {
        return 0;
    }
    if let Some(hex) = t.strip_prefix("hash_") {
        return u32::from_str_radix(hex, 16).unwrap_or(0);
    }
    JenkIndex::global().ensure(t)
}

/// `FloatUtil.Parse` (invariant culture; 0 on failure).
pub fn parse_f32(s: &str) -> f32 {
    let t = s.trim();
    match t {
        "NaN" => f32::NAN,
        "Infinity" | "∞" => f32::INFINITY,
        "-Infinity" | "-∞" => f32::NEG_INFINITY,
        _ => t.parse::<f32>().unwrap_or(0.0),
    }
}

/// `uint.TryParse` with CodeWalker's `0x` hex extension (0 on failure).
pub fn parse_u32(s: &str) -> u32 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u32::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<u32>().unwrap_or(0)
}

/// `ulong.TryParse` with `0x` hex extension.
pub fn parse_u64(s: &str) -> u64 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<u64>().unwrap_or(0)
}

/// `int.TryParse` (0 on failure).
pub fn parse_i32(s: &str) -> i32 {
    s.trim().parse::<i32>().unwrap_or(0)
}

/// `bool.TryParse` (case-insensitive `true`/`false`, false on failure).
pub fn parse_bool(s: &str) -> bool {
    s.trim().eq_ignore_ascii_case("true")
}

/// Format a value of a C# `[Flags]` enum like `Enum.ToString()`: comma separated member names,
/// `"0"` for zero, the number if any bit has no name.
pub fn flags_str(v: u32, names: &[(u32, &str)]) -> String {
    if v == 0 {
        return names
            .iter()
            .find(|(n, _)| *n == 0)
            .map(|(_, s)| s.to_string())
            .unwrap_or_else(|| "0".into());
    }
    if let Some((_, s)) = names.iter().find(|(n, _)| *n == v) {
        return s.to_string();
    }
    let mut rem = v;
    let mut parts = Vec::new();
    for &(n, s) in names {
        if n != 0 && rem & n == n {
            parts.push(s);
            rem &= !n;
        }
    }
    if rem != 0 {
        return v.to_string();
    }
    parts.join(", ")
}

/// Parse a C# `[Flags]` enum string (`Enum.TryParse`): number, or comma separated names
/// (unknown names give 0 like a failed `TryParse`).
pub fn parse_flags(s: &str, names: &[(u32, &str)]) -> u32 {
    let t = s.trim();
    if t.is_empty() {
        return 0;
    }
    if let Ok(v) = t.parse::<u32>() {
        return v;
    }
    let mut v = 0u32;
    for part in t.split(',') {
        let p = part.trim();
        match names.iter().find(|(_, n)| n.eq_ignore_ascii_case(p)) {
            Some((n, _)) => v |= n,
            None => return 0,
        }
    }
    v
}

/// Format a plain C# enum value: its name, or the number when undefined.
pub fn enum_str(v: u32, names: &[(u32, &str)]) -> String {
    names
        .iter()
        .find(|(n, _)| *n == v)
        .map(|(_, s)| s.to_string())
        .unwrap_or_else(|| v.to_string())
}

/// Parse a plain C# enum (`Xml.GetEnumValue`): name (case-sensitive like `Enum.TryParse`, with a
/// case-insensitive fallback), number, or `hash_XXXXXXXX`; 0 if unknown.
pub fn parse_enum(s: &str, names: &[(u32, &str)]) -> u32 {
    let t = s.trim();
    if t.is_empty() {
        return 0;
    }
    if let Some(h) = t.strip_prefix("hash_") {
        return u32::from_str_radix(h, 16).unwrap_or(0);
    }
    if let Ok(v) = t.parse::<i64>() {
        return v as u32;
    }
    if let Some((n, _)) = names.iter().find(|(_, n)| *n == t) {
        return *n;
    }
    names
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(t))
        .map(|(n, _)| *n)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Writer (MetaXmlBase)
// ---------------------------------------------------------------------------------------------

/// String builder with CodeWalker's XML tag helpers (`MetaXmlBase`). Indentation is one space
/// per level.
#[derive(Clone, Debug, Default)]
pub struct XmlWriter {
    /// The text written so far.
    pub sb: String,
}

impl XmlWriter {
    /// Empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Writer starting with [`XML_HEADER`] and a newline.
    pub fn with_header() -> Self {
        let mut w = Self::new();
        w.sb.push_str(XML_HEADER);
        w.sb.push_str("\r\n");
        w
    }

    /// Finish and return the text.
    pub fn finish(self) -> String {
        self.sb
    }

    fn nl(&mut self) {
        self.sb.push_str("\r\n");
    }

    /// `Indent`.
    pub fn indent(&mut self, n: usize) {
        for _ in 0..n {
            self.sb.push(' ');
        }
    }

    /// `OpenTag(sb, indent, name)`.
    pub fn open(&mut self, ind: usize, name: &str) {
        self.indent(ind);
        self.sb.push('<');
        self.sb.push_str(name);
        self.sb.push('>');
        self.nl();
    }

    /// `OpenTag(sb, indent, name, appendLine: false)`.
    pub fn open_inline(&mut self, ind: usize, name: &str) {
        self.indent(ind);
        self.sb.push('<');
        self.sb.push_str(name);
        self.sb.push('>');
    }

    /// `CloseTag(sb, indent, name)`.
    pub fn close(&mut self, ind: usize, name: &str) {
        self.indent(ind);
        self.sb.push_str("</");
        self.sb.push_str(name);
        self.sb.push('>');
        self.nl();
    }

    /// `ValueTag(sb, indent, name, val)`: `<name value="val" />`.
    pub fn value(&mut self, ind: usize, name: &str, val: impl Display) {
        self.value_attr(ind, name, val, "value");
    }

    /// `ValueTag` with a custom attribute name.
    pub fn value_attr(&mut self, ind: usize, name: &str, val: impl Display, attr: &str) {
        self.indent(ind);
        self.sb.push('<');
        self.sb.push_str(name);
        self.sb.push(' ');
        self.sb.push_str(attr);
        self.sb.push_str("=\"");
        self.sb.push_str(&val.to_string());
        self.sb.push_str("\" />");
        self.nl();
    }

    /// `ValueTag(sb, indent, name, FloatUtil.ToString(f))`.
    pub fn value_f32(&mut self, ind: usize, name: &str, f: f32) {
        self.value(ind, name, f32_str(f));
    }

    /// `ValueTag(sb, indent, name, val.ToString())` for booleans (`True`/`False`, C# style).
    pub fn value_bool(&mut self, ind: usize, name: &str, b: bool) {
        self.value(ind, name, if b { "True" } else { "False" });
    }

    /// `OneLineTag`: `<name>text</name>`.
    pub fn one_line(&mut self, ind: usize, name: &str, text: &str) {
        self.indent(ind);
        self.sb.push('<');
        self.sb.push_str(name);
        self.sb.push('>');
        self.sb.push_str(text);
        self.sb.push_str("</");
        self.sb.push_str(name);
        self.sb.push('>');
        self.nl();
    }

    /// `SelfClosingTag`: `<val />` (`val` may include attributes).
    pub fn self_closing(&mut self, ind: usize, val: &str) {
        self.indent(ind);
        self.sb.push('<');
        self.sb.push_str(val);
        self.sb.push_str(" />");
        self.nl();
    }

    /// `StringTag`: one-line tag, or self-closing when `text` is empty.
    pub fn string(&mut self, ind: usize, name: &str, text: &str) {
        if text.is_empty() {
            self.self_closing(ind, name);
        } else {
            self.one_line(ind, name, text);
        }
    }

    /// `<name x="…" y="…" z="…" />`.
    pub fn vec3(&mut self, ind: usize, name: &str, v: Vec3) {
        self.self_closing(ind, &format!("{name} {}", vec3_xml(v)));
    }

    /// `<name x="…" y="…" z="…" w="…" />`.
    pub fn vec4(&mut self, ind: usize, name: &str, v: Vec4) {
        self.self_closing(ind, &format!("{name} {}", vec4_xml(v)));
    }

    /// `<name x="…" y="…" />`.
    pub fn vec2(&mut self, ind: usize, name: &str, v: Vec2) {
        self.self_closing(ind, &format!("{name} {}", vec2_xml(v)));
    }

    /// `WriteRawArray`: values separated by spaces, `row` per line.
    pub fn raw_array<T>(
        &mut self,
        ind: usize,
        name: &str,
        arr: &[T],
        fmt: impl Fn(&T) -> String,
        row: usize,
    ) {
        if arr.is_empty() {
            self.self_closing(ind, name);
            return;
        }
        if arr.len() <= row {
            self.open_inline(ind, name);
            for (n, v) in arr.iter().enumerate() {
                if n > 0 {
                    self.sb.push(' ');
                }
                self.sb.push_str(&fmt(v));
            }
            self.close(0, name);
        } else {
            self.open(ind, name);
            self.raw_array_content(ind + 1, arr, fmt, row);
            self.close(ind, name);
        }
    }

    /// `WriteRawArrayContent`.
    pub fn raw_array_content<T>(
        &mut self,
        ind: usize,
        arr: &[T],
        fmt: impl Fn(&T) -> String,
        row: usize,
    ) {
        let n = arr.len();
        for (i, v) in arr.iter().enumerate() {
            let col = i % row;
            if col == 0 {
                self.indent(ind);
            }
            if col > 0 {
                self.sb.push(' ');
            }
            self.sb.push_str(&fmt(v));
            if col == row - 1 || i == n - 1 {
                self.nl();
            }
        }
    }

    /// `WriteItemArray` with a formatter: `<Item>…</Item>` lines.
    pub fn item_array<T>(&mut self, ind: usize, name: &str, arr: &[T], fmt: impl Fn(&T) -> String) {
        if arr.is_empty() {
            self.self_closing(ind, name);
            return;
        }
        self.open(ind, name);
        for v in arr {
            self.indent(ind + 1);
            self.sb.push_str("<Item>");
            self.sb.push_str(&fmt(v));
            self.sb.push_str("</Item>");
            self.nl();
        }
        self.close(ind, name);
    }

    /// `WriteHashItemArray`: one `StringTag("Item", HashString(h))` per hash.
    pub fn hash_item_array(&mut self, ind: usize, name: &str, arr: &[u32]) {
        if arr.is_empty() {
            self.self_closing(ind, name);
            return;
        }
        self.open(ind, name);
        for h in arr {
            self.string(ind + 1, "Item", &hash_str(*h));
        }
        self.close(ind, name);
    }

    /// Write a list of complex items: `<name><Item>…</Item>…</name>` (or `<name />` if empty).
    pub fn items<T>(
        &mut self,
        ind: usize,
        name: &str,
        arr: &[T],
        mut f: impl FnMut(&mut Self, usize, &T),
    ) {
        if arr.is_empty() {
            self.self_closing(ind, name);
            return;
        }
        self.open(ind, name);
        for v in arr {
            self.open(ind + 1, "Item");
            f(self, ind + 2, v);
            self.close(ind + 1, "Item");
        }
        self.close(ind, name);
    }

    /// Matrix as 4 rows of 4 floats (`WriteRawArray(sb, m.ToArray(), …, 4)` style, row-major
    /// SharpDX order = glam column arrays).
    pub fn matrix(&mut self, ind: usize, name: &str, m: &Mat4) {
        let a = m.to_cols_array();
        self.raw_array(ind, name, &a, |f| f32_str(*f), 4);
    }
}

// ---------------------------------------------------------------------------------------------
// Reader (Xml)
// ---------------------------------------------------------------------------------------------

/// Re-export of the XML DOM node type used by the importers.
pub type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

/// Parse an XML document (DTDs allowed).
pub fn parse_doc(xml: &str) -> Result<roxmltree::Document<'_>> {
    let opt = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(xml, opt)
        .map_err(|e| Error::invalid(format!("XML parse error: {e}")))
}

/// First child element named `name` (`SelectSingleNode(name)`).
pub fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

/// All child elements named `name` (`SelectNodes(name)`).
pub fn children<'a, 'i>(node: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}

/// `InnerText`: all descendant text concatenated.
pub fn inner_text(node: Node<'_, '_>) -> String {
    let mut s = String::new();
    for d in node.descendants() {
        if d.is_text()
            && let Some(t) = d.text()
        {
            s.push_str(t);
        }
    }
    s
}

/// `GetChildInnerText` (`None` if the child is missing).
pub fn child_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    child(node, name).map(inner_text)
}

/// `GetChildInnerText` with missing → empty string.
pub fn child_string(node: Node<'_, '_>, name: &str) -> String {
    child_text(node, name).unwrap_or_default()
}

/// Attribute value of the child `name` (`GetChildStringAttribute`).
pub fn child_attr<'a>(node: Node<'a, '_>, name: &str, attr: &str) -> Option<&'a str> {
    child(node, name).and_then(|c| c.attribute(attr))
}

/// `GetChildUIntAttribute(node, name, "value")`.
pub fn child_u32(node: Node<'_, '_>, name: &str) -> u32 {
    child_attr(node, name, "value").map(parse_u32).unwrap_or(0)
}
/// `GetChildULongAttribute(node, name, "value")`.
pub fn child_u64(node: Node<'_, '_>, name: &str) -> u64 {
    child_attr(node, name, "value").map(parse_u64).unwrap_or(0)
}
/// `GetChildIntAttribute(node, name, "value")`.
pub fn child_i32(node: Node<'_, '_>, name: &str) -> i32 {
    child_attr(node, name, "value").map(parse_i32).unwrap_or(0)
}
/// `GetChildFloatAttribute(node, name, "value")`.
pub fn child_f32(node: Node<'_, '_>, name: &str) -> f32 {
    child_attr(node, name, "value")
        .map(parse_f32)
        .unwrap_or(0.0)
}
/// `GetChildBoolAttribute(node, name, "value")`.
pub fn child_bool(node: Node<'_, '_>, name: &str) -> bool {
    child_attr(node, name, "value")
        .map(parse_bool)
        .unwrap_or(false)
}
/// `GetChildVector2Attributes`.
pub fn child_vec2(node: Node<'_, '_>, name: &str) -> Vec2 {
    let f = |a| child_attr(node, name, a).map(parse_f32).unwrap_or(0.0);
    Vec2::new(f("x"), f("y"))
}
/// `GetChildVector3Attributes`.
pub fn child_vec3(node: Node<'_, '_>, name: &str) -> Vec3 {
    let f = |a| child_attr(node, name, a).map(parse_f32).unwrap_or(0.0);
    Vec3::new(f("x"), f("y"), f("z"))
}
/// `GetChildVector4Attributes`.
pub fn child_vec4(node: Node<'_, '_>, name: &str) -> Vec4 {
    let f = |a| child_attr(node, name, a).map(parse_f32).unwrap_or(0.0);
    Vec4::new(f("x"), f("y"), f("z"), f("w"))
}
/// Float attribute of the node itself (`GetFloatAttribute`).
pub fn attr_f32(node: Node<'_, '_>, attr: &str) -> f32 {
    node.attribute(attr).map(parse_f32).unwrap_or(0.0)
}
/// Uint attribute of the node itself (`GetUIntAttribute`).
pub fn attr_u32(node: Node<'_, '_>, attr: &str) -> u32 {
    node.attribute(attr).map(parse_u32).unwrap_or(0)
}
/// Int attribute of the node itself (`GetIntAttribute`).
pub fn attr_i32(node: Node<'_, '_>, attr: &str) -> i32 {
    node.attribute(attr).map(parse_i32).unwrap_or(0)
}
/// Bool attribute of the node itself (`GetBoolAttribute`).
pub fn attr_bool(node: Node<'_, '_>, attr: &str) -> bool {
    node.attribute(attr).map(parse_bool).unwrap_or(false)
}

fn tokens(node: Option<Node<'_, '_>>) -> Vec<String> {
    match node {
        Some(n) => inner_text(n)
            .split_whitespace()
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    }
}

/// `GetRawFloatArray`.
pub fn raw_f32s(node: Option<Node<'_, '_>>) -> Vec<f32> {
    tokens(node).iter().map(|s| parse_f32(s)).collect()
}
/// `GetRawUshortArray`.
pub fn raw_u16s(node: Option<Node<'_, '_>>) -> Vec<u16> {
    tokens(node)
        .iter()
        .map(|s| s.parse::<u16>().unwrap_or(0))
        .collect()
}
/// `GetRawUintArray`.
pub fn raw_u32s(node: Option<Node<'_, '_>>) -> Vec<u32> {
    tokens(node)
        .iter()
        .map(|s| s.parse::<u32>().unwrap_or(0))
        .collect()
}
/// `GetRawIntArray`.
pub fn raw_i32s(node: Option<Node<'_, '_>>) -> Vec<i32> {
    tokens(node)
        .iter()
        .map(|s| s.parse::<i32>().unwrap_or(0))
        .collect()
}
/// `GetRawByteArray(node, base)`.
pub fn raw_bytes(node: Option<Node<'_, '_>>, base: u32) -> Vec<u8> {
    tokens(node)
        .iter()
        .map(|s| u8::from_str_radix(s, base).unwrap_or(0))
        .collect()
}

fn raw_vecs(node: Option<Node<'_, '_>>, n: usize) -> Vec<[f32; 4]> {
    let Some(node) = node else {
        return Vec::new();
    };
    let text = inner_text(node);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let s = line.trim();
        if s.is_empty() {
            continue;
        }
        let mut v = [0f32; 4];
        let mut c = 0;
        for ts in s.split(',') {
            let ts = ts.trim();
            if ts.is_empty() {
                continue;
            }
            if c < 4 {
                v[c] = parse_f32(ts);
            }
            c += 1;
        }
        if c >= n {
            out.push(v);
        }
    }
    out
}

/// `GetRawVector2Array`: one `x, y` per line.
pub fn raw_vec2s(node: Option<Node<'_, '_>>) -> Vec<Vec2> {
    raw_vecs(node, 2)
        .into_iter()
        .map(|v| Vec2::new(v[0], v[1]))
        .collect()
}
/// `GetRawVector3Array`: one `x, y, z` per line.
pub fn raw_vec3s(node: Option<Node<'_, '_>>) -> Vec<Vec3> {
    raw_vecs(node, 3)
        .into_iter()
        .map(|v| Vec3::new(v[0], v[1], v[2]))
        .collect()
}
/// `GetRawVector4Array`: one `x, y, z, w` per line.
pub fn raw_vec4s(node: Option<Node<'_, '_>>) -> Vec<Vec4> {
    raw_vecs(node, 4)
        .into_iter()
        .map(Vec4::from_array)
        .collect()
}

/// `GetChildMatrix`: 16 floats, identity if missing or malformed.
pub fn child_matrix(node: Node<'_, '_>, name: &str) -> Mat4 {
    let a = raw_f32s(child(node, name));
    if a.len() != 16 {
        return Mat4::IDENTITY;
    }
    let mut m = [0f32; 16];
    m.copy_from_slice(&a);
    Mat4::from_cols_array(&m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats() {
        assert_eq!(f32_str(1.0), "1");
        assert_eq!(f32_str(-0.5), "-0.5");
        assert_eq!(f32_str(1e-10), "1E-10");
        assert_eq!(f32_str(12345678.0), "12345678");
        assert_eq!(f32_str(123456790.0), "123456792");
        assert_eq!(f32_str(1e8), "1E+08");
        assert_eq!(f32_str(0.1), "0.1");
        assert_eq!(f32_str(0.00001), "1E-05");
        assert_eq!(f32_str(0.0001), "0.0001");
        assert_eq!(f32_str(1.0 / 3.0), "0.333333343");
        assert_eq!(f32_str(16777216.0), "16777216");
        for v in [0.1f32, 1.0 / 3.0, 123.456, 1e-7, 3.4e38, 0.70710677] {
            assert_eq!(parse_f32(&f32_str(v)), v);
        }
        assert_eq!(parse_f32("1E-10"), 1e-10);
        assert_eq!(parse_f32("-Infinity"), f32::NEG_INFINITY);
    }

    #[test]
    fn flags() {
        let names = [(1, "A"), (2, "B"), (4, "C")];
        assert_eq!(flags_str(3, &names), "A, B");
        assert_eq!(flags_str(0, &names), "0");
        assert_eq!(flags_str(8, &names), "8");
        assert_eq!(parse_flags("A, B", &names), 3);
        assert_eq!(parse_flags("5", &names), 5);
        assert_eq!(normalize_file_type("Foo.YTD.xml"), "ytd");
    }

    #[test]
    fn writer_reader() {
        let mut w = XmlWriter::with_header();
        w.open(0, "Root");
        w.value(1, "Width", 4);
        w.string(1, "Name", "abc");
        w.vec3(1, "Pos", Vec3::new(1.0, 2.5, -3.0));
        w.raw_array(1, "Data", &[1u16, 2, 3], |v| v.to_string(), 10);
        w.raw_array(
            1,
            "Long",
            &(0..25).collect::<Vec<u32>>(),
            |v| v.to_string(),
            10,
        );
        w.close(0, "Root");
        let s = w.finish();
        let doc = parse_doc(&s).unwrap();
        let r = doc.root_element();
        assert_eq!(child_u32(r, "Width"), 4);
        assert_eq!(child_string(r, "Name"), "abc");
        assert_eq!(child_vec3(r, "Pos"), Vec3::new(1.0, 2.5, -3.0));
        assert_eq!(raw_u16s(child(r, "Data")), vec![1, 2, 3]);
        assert_eq!(raw_u32s(child(r, "Long")).len(), 25);
    }
}
