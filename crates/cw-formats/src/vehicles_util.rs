//! Small helpers over `roxmltree` for the CodeWalker XML style (`<name value="..."/>`,
//! `<name>text</name>`, `<Item>` lists) used by the ped / vehicle / carcols loaders.

use roxmltree::Node;

/// First child element with the given name (case sensitive).
pub fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

/// Text of the named child (`<name>text</name>`), trimmed; empty if missing.
pub fn child_text(node: Node<'_, '_>, name: &str) -> String {
    child(node, name)
        .map(|c| c.text().unwrap_or("").trim().to_string())
        .unwrap_or_default()
}

/// Attribute `value` (or `attr`) of the named child as a string.
pub fn child_attr(node: Node<'_, '_>, name: &str, attr: &str) -> Option<String> {
    child(node, name).and_then(|c| c.attribute(attr).map(|s| s.trim().to_string()))
}

/// `<name value="1.5"/>` as f32 (0 if missing).
pub fn child_f32(node: Node<'_, '_>, name: &str) -> f32 {
    child_attr(node, name, "value")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0)
}

/// `<name value="12"/>` as i64 (0 if missing); accepts `0x` hex.
pub fn child_int(node: Node<'_, '_>, name: &str) -> i64 {
    child_attr(node, name, "value")
        .map(|s| parse_int(&s))
        .unwrap_or(0)
}

/// `<name value="true"/>` as bool.
pub fn child_bool(node: Node<'_, '_>, name: &str) -> bool {
    child_attr(node, name, "value")
        .map(|s| s.eq_ignore_ascii_case("true") || s == "1")
        .unwrap_or(false)
}

/// `<name x=".." y=".." z=".."/>` as a vector.
pub fn child_vec3(node: Node<'_, '_>, name: &str) -> glam::Vec3 {
    let Some(c) = child(node, name) else {
        return glam::Vec3::ZERO;
    };
    let f = |a: &str| {
        c.attribute(a)
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0)
    };
    glam::Vec3::new(f("x"), f("y"), f("z"))
}

/// `<name x y z w/>` as a vector.
pub fn child_vec4(node: Node<'_, '_>, name: &str) -> glam::Vec4 {
    let Some(c) = child(node, name) else {
        return glam::Vec4::ZERO;
    };
    let f = |a: &str| {
        c.attribute(a)
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0)
    };
    glam::Vec4::new(f("x"), f("y"), f("z"), f("w"))
}

/// Parse a decimal or `0x` hexadecimal integer (0 on failure).
pub fn parse_int(s: &str) -> i64 {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).unwrap_or(0)
    } else {
        s.parse::<i64>()
            .or_else(|_| s.parse::<f64>().map(|f| f as i64))
            .unwrap_or(0)
    }
}

/// The `<Item>` children (case-insensitive `item`) of the named child.
pub fn items<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Vec<Node<'a, 'i>> {
    child(node, name)
        .map(|c| {
            c.children()
                .filter(|i| i.is_element() && i.tag_name().name().eq_ignore_ascii_case("item"))
                .collect()
        })
        .unwrap_or_default()
}

/// Text of every `<Item>` of the named child, skipping empty ones.
pub fn string_items(node: Node<'_, '_>, name: &str) -> Vec<String> {
    items(node, name)
        .into_iter()
        .map(|i| i.text().unwrap_or("").trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Whitespace separated tokens of the named child's text.
pub fn tokens(node: Node<'_, '_>, name: &str) -> Vec<String> {
    child_text(node, name)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Whitespace separated floats of the named child's text.
pub fn float_list(node: Node<'_, '_>, name: &str) -> Vec<f32> {
    child_text(node, name)
        .split_whitespace()
        .filter_map(|s| s.parse().ok())
        .collect()
}

/// Hash of a name: `hash_XXXXXXXX` / `0x...` literals, otherwise joaat of the lower-cased text.
pub fn name_hash(s: &str) -> u32 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    if let Some(h) = s.strip_prefix("hash_") {
        return u32::from_str_radix(h, 16).unwrap_or(0);
    }
    if let Some(h) = s.strip_prefix("0x") {
        return u32::from_str_radix(h, 16).unwrap_or(0);
    }
    cw_core::joaat_lower(s)
}

/// Parse an XML document, tolerating a BOM and leading whitespace.
pub fn parse_doc(xml: &str) -> Result<roxmltree::Document<'_>, String> {
    let xml = xml.trim_start_matches('\u{feff}').trim_start();
    roxmltree::Document::parse(xml).map_err(|e| e.to_string())
}
