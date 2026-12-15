//! Tools > Import FBX (`ImportFbxForm` + `FbxConverter`): convert FBX files (binary or ASCII) to `.ydr`.
//!
//! The FBX binary and ASCII formats are parsed here (a small reader of the node tree with the object
//! connections of `FbxDocument.GetSceneNodes`); `convert_to_drawable` ports `FbxConverter`:
//! every `Model` that has a geometry and at least one material becomes a `DrawableModel`, one
//! geometry per material, with the `default` (PNCT) or `normal` (PNCTX) shader.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;

use cw_core::{MetaHash, joaat_lower};
use cw_render::egui;
use cw_resource::base::Aabb;
use cw_resource::drawable::{
    Drawable, DrawableBase, DrawableGeometry, DrawableModel, DrawableModels,
};
use cw_resource::drawable_write::{DRAWABLE_VFT, GEOMETRY_VFT, MODEL_VFT};
use cw_resource::shader::{
    ShaderFx, ShaderGroup, ShaderParamValue, ShaderParameter, ShaderParametersBlock, TextureRef,
};
use cw_resource::shader_write::SHADER_GROUP_VFT;
use cw_resource::vertex::{IndexBuffer, VertexBuffer, VertexData, VertexDeclaration, decl_types};
use cw_resource::vertex_write::{INDEX_BUFFER_VFT, VERTEX_BUFFER_VFT};
use glam::{Vec2, Vec3, Vec4};

use crate::game::Pending;

// ---------------------------------------------------------------------------------------------
// Binary FBX reader
// ---------------------------------------------------------------------------------------------

/// A node property.
#[derive(Clone, Debug)]
pub enum Prop {
    /// 16 bit integer.
    #[allow(dead_code)] // kept for parity/state; not read yet
    I16(i16),
    /// Boolean or char.
    #[allow(dead_code)] // kept for parity/state; not read yet
    Bool(u8),
    /// 32 bit integer.
    #[allow(dead_code)] // kept for parity/state; not read yet
    I32(i32),
    /// Float.
    #[allow(dead_code)] // kept for parity/state; not read yet
    F32(f32),
    /// Double.
    #[allow(dead_code)] // kept for parity/state; not read yet
    F64(f64),
    /// 64 bit integer.
    I64(i64),
    /// Float array.
    F32s(Vec<f32>),
    /// Double array.
    F64s(Vec<f64>),
    /// 64 bit integer array.
    #[allow(dead_code)] // kept for parity/state; not read yet
    I64s(Vec<i64>),
    /// 32 bit integer array.
    I32s(Vec<i32>),
    /// Boolean array.
    #[allow(dead_code)] // kept for parity/state; not read yet
    Bools(Vec<u8>),
    /// String (`\0\1` separators converted to `::` and reversed, like CodeWalker).
    Str(String),
    /// Raw bytes.
    #[allow(dead_code)] // kept for parity/state; not read yet
    Raw(Vec<u8>),
}

/// An FBX node.
#[derive(Clone, Debug, Default)]
pub struct FbxNode {
    /// Node name.
    pub name: String,
    /// Properties.
    pub props: Vec<Prop>,
    /// Child nodes.
    pub nodes: Vec<FbxNode>,
}

impl FbxNode {
    /// First child with the name.
    pub fn child(&self, name: &str) -> Option<&FbxNode> {
        self.nodes.iter().find(|n| n.name == name)
    }
    /// First property as a string.
    pub fn str_value(&self) -> Option<&str> {
        match self.props.first() {
            Some(Prop::Str(s)) => Some(s),
            _ => None,
        }
    }
    /// Object id (first property as 64 bit integer).
    pub fn id(&self) -> Option<i64> {
        match self.props.first() {
            Some(Prop::I64(v)) => Some(*v),
            _ => None,
        }
    }
    fn f64s(&self, name: &str) -> Option<Vec<f64>> {
        match self.child(name)?.props.first()? {
            Prop::F64s(v) => Some(v.clone()),
            Prop::F32s(v) => Some(v.iter().map(|x| *x as f64).collect()),
            Prop::I32s(v) => Some(v.iter().map(|x| *x as f64).collect()),
            Prop::I64s(v) => Some(v.iter().map(|x| *x as f64).collect()),
            _ => None,
        }
    }
    fn i32s(&self, name: &str) -> Option<Vec<i32>> {
        match self.child(name)?.props.first()? {
            Prop::I32s(v) => Some(v.clone()),
            Prop::I64s(v) => Some(v.iter().map(|x| *x as i32).collect()),
            Prop::F64s(v) => Some(v.iter().map(|x| *x as i32).collect()),
            _ => None,
        }
    }
    fn child_str(&self, name: &str) -> Option<&str> {
        self.child(name)?.str_value()
    }
}

struct Rd<'a> {
    d: &'a [u8],
    p: usize,
}

impl Rd<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        if self.p + n > self.d.len() {
            return Err("unexpected end of FBX data".into());
        }
        let s = &self.d[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
}

const MAX_ARRAY: usize = 1 << 28;

fn read_array(r: &mut Rd<'_>, elem: usize) -> Result<Vec<u8>, String> {
    let len = r.u32()? as usize;
    let encoding = r.u32()?;
    let comp = r.u32()? as usize;
    if len > MAX_ARRAY {
        return Err("FBX array too large".into());
    }
    let raw = r.take(if encoding == 0 { len * elem } else { comp })?;
    if encoding == 0 {
        return Ok(raw.to_vec());
    }
    let mut out = Vec::with_capacity(len * elem);
    flate2::read::ZlibDecoder::new(raw)
        .read_to_end(&mut out)
        .map_err(|e| format!("FBX array decompression failed: {e}"))?;
    if out.len() < len * elem {
        return Err("FBX array data too short".into());
    }
    out.truncate(len * elem);
    Ok(out)
}

fn read_prop(r: &mut Rd<'_>) -> Result<Prop, String> {
    let t = r.u8()?;
    Ok(match t {
        b'Y' => Prop::I16(r.i16()?),
        b'C' => Prop::Bool(r.u8()?),
        b'I' => Prop::I32(r.i32()?),
        b'F' => Prop::F32(f32::from_le_bytes(r.take(4)?.try_into().unwrap())),
        b'D' => Prop::F64(f64::from_le_bytes(r.take(8)?.try_into().unwrap())),
        b'L' => Prop::I64(r.u64()? as i64),
        b'f' => Prop::F32s(
            read_array(r, 4)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect(),
        ),
        b'd' => Prop::F64s(
            read_array(r, 8)?
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| f64::from_le_bytes(*c))
                .collect(),
        ),
        b'l' => Prop::I64s(
            read_array(r, 8)?
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| i64::from_le_bytes(*c))
                .collect(),
        ),
        b'i' => Prop::I32s(
            read_array(r, 4)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| i32::from_le_bytes(*c))
                .collect(),
        ),
        b'b' => Prop::Bools(read_array(r, 1)?),
        b'S' => {
            let n = r.u32()? as usize;
            let s = String::from_utf8_lossy(r.take(n)?).into_owned();
            if s.contains("\0\u{1}") {
                let mut toks: Vec<&str> = s.split("\0\u{1}").collect();
                toks.reverse();
                Prop::Str(toks.join("::"))
            } else {
                Prop::Str(s)
            }
        }
        b'R' => {
            let n = r.u32()? as usize;
            Prop::Raw(r.take(n)?.to_vec())
        }
        _ => return Err(format!("invalid FBX property type {t}")),
    })
}

fn read_node(r: &mut Rd<'_>, wide: bool, depth: usize) -> Result<Option<FbxNode>, String> {
    if depth > 64 {
        return Err("FBX nesting too deep".into());
    }
    let (end, nprops) = if wide {
        let e = r.u64()? as usize;
        let n = r.u64()? as usize;
        r.u64()?; // property list length
        (e, n)
    } else {
        let e = r.u32()? as usize;
        let n = r.u32()? as usize;
        r.u32()?;
        (e, n)
    };
    let nl = r.u8()? as usize;
    let name = String::from_utf8_lossy(r.take(nl)?).into_owned();
    if end == 0 {
        return Ok(None);
    }
    let mut node = FbxNode {
        name,
        ..Default::default()
    };
    for _ in 0..nprops {
        node.props.push(read_prop(r)?);
    }
    if r.p < end {
        while let Some(n) = read_node(r, wide, depth + 1)? {
            node.nodes.push(n);
        }
    }
    r.p = end.max(r.p).min(r.d.len());
    Ok(Some(node))
}

/// A parsed FBX file.
pub struct FbxDocument {
    /// Top level nodes.
    pub nodes: Vec<FbxNode>,
}

impl FbxDocument {
    /// Parse an FBX file, binary or ASCII.
    pub fn read(data: &[u8]) -> Result<Self, String> {
        const MAGIC: &[u8] = b"Kaydara FBX Binary  \0";
        if data.len() < MAGIC.len() || &data[..MAGIC.len()] != MAGIC {
            return Ok(Self {
                nodes: parse_ascii(data)?,
            });
        }
        if data.len() < 27 {
            return Err("truncated FBX file".into());
        }
        let mut r = Rd { d: data, p: 23 };
        let version = r.u32()?;
        let wide = version >= 7500;
        let mut nodes = Vec::new();
        while r.p + 13 <= data.len() {
            match read_node(&mut r, wide, 0)? {
                Some(n) => nodes.push(n),
                None => break,
            }
        }
        Ok(Self { nodes })
    }

    fn top(&self, name: &str) -> Option<&FbxNode> {
        self.nodes.iter().find(|n| n.name == name)
    }
}

// ---------------------------------------------------------------------------------------------
// ASCII FBX reader
// ---------------------------------------------------------------------------------------------

struct Asc<'a> {
    d: &'a [u8],
    p: usize,
}

impl Asc<'_> {
    fn peek(&self) -> Option<u8> {
        self.d.get(self.p).copied()
    }
    /// Skip blanks, new lines and `;` comments.
    fn skip_all(&mut self) {
        while let Some(c) = self.peek() {
            if c == b';' {
                while let Some(c) = self.peek() {
                    if c == b'\n' {
                        break;
                    }
                    self.p += 1;
                }
            } else if c.is_ascii_whitespace() || c == 0xEF || c == 0xBB || c == 0xBF {
                self.p += 1;
            } else {
                break;
            }
        }
    }
    /// Skip blanks on the current line.
    fn skip_line_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r')) {
            self.p += 1;
        }
    }
    fn quoted(&mut self) -> Result<String, String> {
        self.p += 1; // opening quote
        let st = self.p;
        while let Some(c) = self.peek() {
            if c == b'"' {
                let s = String::from_utf8_lossy(&self.d[st..self.p]).replace("&quot;", "\"");
                self.p += 1;
                return Ok(s);
            }
            self.p += 1;
        }
        Err("unterminated string in ASCII FBX".into())
    }
    fn token(&mut self) -> String {
        let st = self.p;
        while let Some(c) = self.peek() {
            if c.is_ascii_whitespace() || matches!(c, b',' | b'{' | b'}' | b';') {
                break;
            }
            self.p += 1;
        }
        String::from_utf8_lossy(&self.d[st..self.p]).into_owned()
    }
}

/// One scalar of an ASCII property list.
enum AscVal {
    Num(f64),
    Int(i64),
    Text(String),
    Count,
}

fn asc_values(r: &mut Asc<'_>) -> Result<Vec<AscVal>, String> {
    let mut out = Vec::new();
    loop {
        r.skip_line_ws();
        match r.peek() {
            None | Some(b'\n' | b'{' | b'}' | b';') => return Ok(out),
            Some(b',') => {
                r.p += 1;
                r.skip_all(); // a value list continues on the next line after a comma
            }
            Some(b'"') => out.push(AscVal::Text(r.quoted()?)),
            Some(b'*') => {
                r.p += 1;
                r.token(); // element count
                out.push(AscVal::Count);
            }
            Some(_) => {
                let t = r.token();
                if t.is_empty() {
                    return Err("unexpected character in ASCII FBX".into());
                }
                if let Ok(v) = t.parse::<i64>() {
                    out.push(AscVal::Int(v));
                } else if let Ok(v) = t.parse::<f64>() {
                    out.push(AscVal::Num(v));
                } else {
                    out.push(AscVal::Text(t));
                }
            }
        }
    }
}

fn asc_node(r: &mut Asc<'_>, depth: usize) -> Result<Option<FbxNode>, String> {
    if depth > 64 {
        return Err("FBX nesting too deep".into());
    }
    r.skip_all();
    match r.peek() {
        None => return Ok(None),
        Some(b'}') => {
            r.p += 1;
            return Ok(None);
        }
        _ => {}
    }
    let name = r.token();
    let name = name
        .strip_suffix(':')
        .ok_or_else(|| format!("expected a node name, found \"{name}\""))?
        .to_string();
    let vals = asc_values(r)?;
    let mut node = FbxNode {
        name,
        ..Default::default()
    };
    let mut is_array = false;
    for v in vals {
        match v {
            AscVal::Count => is_array = true,
            AscVal::Int(i) => node.props.push(Prop::I64(i)),
            AscVal::Num(f) => node.props.push(Prop::F64(f)),
            AscVal::Text(t) => node.props.push(Prop::Str(t)),
        }
    }
    r.skip_line_ws();
    if r.peek() == Some(b'{') {
        r.p += 1;
        while let Some(c) = asc_node(r, depth + 1)? {
            node.nodes.push(c);
        }
    }
    if is_array {
        // `Vertices: *12 { a: 1,2,... }`: the `a` child holds the elements
        let a = node.nodes.iter().position(|n| n.name == "a");
        let items: Vec<Prop> = match a {
            Some(i) => node.nodes.remove(i).props,
            None => Vec::new(),
        };
        let all_int = items.iter().all(|p| matches!(p, Prop::I64(_)));
        let nums: Vec<f64> = items
            .iter()
            .filter_map(|p| match p {
                Prop::I64(v) => Some(*v as f64),
                Prop::F64(v) => Some(*v),
                _ => None,
            })
            .collect();
        // whole numbers that do not fit i32 stay doubles; ids are never arrays
        let fits = nums.iter().all(|v| v.abs() <= i32::MAX as f64);
        node.props = vec![if all_int && fits {
            Prop::I32s(nums.iter().map(|v| *v as i32).collect())
        } else {
            Prop::F64s(nums)
        }];
    }
    Ok(Some(node))
}

/// Parse an ASCII FBX file into the same node tree the binary reader produces. Strings keep
/// their `Class::Name` form; integers become 64 bit properties and arrays typed arrays.
pub fn parse_ascii(data: &[u8]) -> Result<Vec<FbxNode>, String> {
    let head = &data[..data.len().min(4096)];
    if head.contains(&0) || !String::from_utf8_lossy(head).contains(':') {
        return Err("not an FBX file".into());
    }
    let mut r = Asc { d: data, p: 0 };
    let mut nodes = Vec::new();
    while let Some(n) = asc_node(&mut r, 0)? {
        nodes.push(n);
    }
    if nodes.is_empty() {
        return Err("FBX file has no nodes".into());
    }
    Ok(nodes)
}

/// The scene: objects by id and the parent -> children connections.
struct Scene<'a> {
    objects: HashMap<i64, &'a FbxNode>,
    children: HashMap<i64, Vec<i64>>,
    roots: Vec<i64>,
}

impl<'a> Scene<'a> {
    fn new(doc: &'a FbxDocument) -> Option<Self> {
        let objs = doc.top("Objects")?;
        let conns = doc.top("Connections")?;
        let mut objects = HashMap::new();
        for n in &objs.nodes {
            if let Some(id) = n.id() {
                objects.insert(id, n);
            }
        }
        let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut roots = Vec::new();
        for c in &conns.nodes {
            if !matches!(c.str_value(), Some("OO" | "OP")) || c.props.len() < 3 {
                continue;
            }
            let (Prop::I64(cid), Prop::I64(pid)) = (&c.props[1], &c.props[2]) else {
                continue;
            };
            if !objects.contains_key(cid) {
                continue;
            }
            if objects.contains_key(pid) {
                children.entry(*pid).or_default().push(*cid);
            } else {
                roots.push(*cid);
            }
        }
        Some(Self {
            objects,
            children,
            roots,
        })
    }
    fn kids(&self, id: i64) -> impl Iterator<Item = (i64, &'a FbxNode)> + '_ {
        self.children
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|c| self.objects.get(c).map(|n| (*c, *n)))
    }
}

// ---------------------------------------------------------------------------------------------
// Conversion (FbxConverter)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct FbxVertex {
    pos: Vec3,
    normal: Option<Vec3>,
    tangent: Option<Vec3>,
    uv: Option<Vec2>,
    colour: Option<Vec4>,
}

struct ConvModel {
    name: String,
    model: DrawableModel,
    shaders: Vec<ShaderFx>,
}

fn v3(a: &[f64], i: usize) -> Vec3 {
    let g = |k: usize| a.get(i * 3 + k).copied().unwrap_or(0.0) as f32;
    Vec3::new(g(0), g(1), g(2))
}
fn v2(a: &[f64], i: usize) -> Vec2 {
    let g = |k: usize| a.get(i * 2 + k).copied().unwrap_or(0.0) as f32;
    Vec2::new(g(0), g(1))
}
fn v4(a: &[f64], i: usize) -> Vec4 {
    let g = |k: usize| a.get(i * 4 + k).copied().unwrap_or(0.0) as f32;
    Vec4::new(g(0), g(1), g(2), g(3))
}

/// A `LayerElement*` node's per-polygon-vertex data, resolved to one value index per polygon
/// vertex. `None` when the layer is not usable (not `ByPolygonVertex`, missing index array).
fn layer_indices(layer: &FbxNode, index_name: &str, count: usize) -> Option<Vec<usize>> {
    if layer.child_str("MappingInformationType") != Some("ByPolygonVertex") {
        return None;
    }
    if layer.child_str("ReferenceInformationType") == Some("IndexToDirect") {
        let idx = layer.i32s(index_name)?;
        Some(
            (0..count)
                .map(|j| idx.get(j).copied().unwrap_or(0).max(0) as usize)
                .collect(),
        )
    } else {
        Some((0..count).collect())
    }
}

fn colour_bytes(c: Vec4) -> [u8; 4] {
    let f = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u8;
    [f(c.x), f(c.y), f(c.z), f(c.w)]
}

fn put(b: &mut [u8], o: usize, vals: &[f32]) {
    for (i, v) in vals.iter().enumerate() {
        b[o + i * 4..o + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
}

fn gen_vertex_bytes(v: &FbxVertex, ex: bool) -> Vec<u8> {
    let mut b = vec![0u8; if ex { 52 } else { 36 }];
    put(&mut b, 0, &v.pos.to_array());
    put(&mut b, 12, &v.normal.unwrap_or(Vec3::Z).to_array());
    b[24..28].copy_from_slice(&colour_bytes(v.colour.unwrap_or(Vec4::ONE)));
    put(&mut b, 28, &v.uv.unwrap_or(Vec2::ZERO).to_array());
    if ex {
        let t = v.tangent.unwrap_or(Vec3::X);
        put(&mut b, 36, &[t.x, t.y, t.z, 0.0]);
    }
    b
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].to_string(),
        _ => name.to_string(),
    }
}

fn texture_param(names: &[Option<String>], index: usize) -> ShaderParameter {
    let name = names
        .get(index)
        .and_then(|n| n.clone())
        .unwrap_or_else(|| "givemechecker".to_string());
    ShaderParameter {
        data_type: 0,
        data: ShaderParamValue::Texture(TextureRef {
            name_hash: MetaHash(joaat_lower(&name)),
            name,
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn vec_param(x: f32, y: f32, z: f32, w: f32) -> ShaderParameter {
    ShaderParameter {
        data_type: 1,
        data: ShaderParamValue::Vector(Vec4::new(x, y, z, w)),
        ..Default::default()
    }
}

/// `FbxConverter.TryConvertMaterial`.
fn convert_material(scene: &Scene<'_>, mat_id: i64) -> (ShaderFx, bool) {
    let mut tex_names: Vec<Option<String>> = Vec::new();
    for (_, c) in scene.kids(mat_id) {
        if c.name == "Texture" {
            let mut name = match c.props.get(1) {
                Some(Prop::Str(s)) => Some(s.replace("Texture::", "")),
                _ => None,
            };
            if let Some(f) = c.child_str("FileName") {
                name = Some(file_stem(f));
            }
            tex_names.push(name);
        }
    }
    let normal = tex_names.len() > 1;
    let sps = if normal { "normal" } else { "default" };
    let mut params: Vec<(&str, ShaderParameter)> = Vec::new();
    if normal {
        params.push(("DiffuseSampler", texture_param(&tex_names, 0)));
        params.push(("BumpSampler", texture_param(&tex_names, 1)));
        params.push(("HardAlphaBlend", vec_param(1.0, 0.0, 0.0, 0.0)));
        params.push(("useTessellation", vec_param(0.0, 0.0, 0.0, 0.0)));
        params.push(("wetnessMultiplier", vec_param(1.0, 0.0, 0.0, 0.0)));
        params.push(("bumpiness", vec_param(1.0, 0.0, 0.0, 0.0)));
        params.push(("specularIntensityMult", vec_param(0.5, 0.0, 0.0, 0.0)));
        params.push(("specularFalloffMult", vec_param(20.0, 0.0, 0.0, 0.0)));
        params.push(("specularFresnel", vec_param(0.9, 0.0, 0.0, 0.0)));
        params.push(("globalAnimUV1", vec_param(0.0, 1.0, 0.0, 0.0)));
        params.push(("globalAnimUV0", vec_param(1.0, 0.0, 0.0, 0.0)));
    } else {
        params.push(("DiffuseSampler", texture_param(&tex_names, 0)));
        params.push(("matMaterialColorScale", vec_param(1.0, 0.0, 0.0, 1.0)));
        params.push(("HardAlphaBlend", vec_param(0.0, 0.0, 0.0, 0.0)));
        params.push(("useTessellation", vec_param(0.0, 0.0, 0.0, 0.0)));
        params.push(("wetnessMultiplier", vec_param(1.0, 0.0, 0.0, 0.0)));
        params.push(("globalAnimUV1", vec_param(0.0, 1.0, 0.0, 0.0)));
        params.push(("globalAnimUV0", vec_param(1.0, 0.0, 0.0, 0.0)));
    }
    let n = params.len();
    let mut pl = ShaderParametersBlock::default();
    for (i, (name, mut p)) in params.into_iter().enumerate() {
        if p.data_type == 0 {
            p.unknown_1h = if i > 0 { (i + 1) as u8 } else { 0 };
        } else {
            p.unknown_1h = (160 + (n - 1 - i)) as u8;
        }
        pl.hashes.push(MetaHash(joaat_lower(name)));
        pl.parameters.push(p);
    }
    let mut s = ShaderFx {
        name: MetaHash(joaat_lower(sps)),
        file_name: MetaHash(joaat_lower(&format!("{sps}.sps"))),
        unknown_12h: 32768,
        render_bucket: 0,
        render_bucket_mask: 1 | 0xFF00,
        parameter_count: n as u8,
        parameter_size: pl.parameters_size(),
        parameter_data_size: pl.parameters_data_size(),
        texture_parameters_count: pl.texture_params_count(),
        ..Default::default()
    };
    s.parameters_list = pl;
    (s, normal)
}

/// `FbxConverter.TryConvertModel`.
fn convert_model(scene: &Scene<'_>, id: i64, node: &FbxNode, invert_v: bool) -> Option<ConvModel> {
    let mut geo: Option<&FbxNode> = None;
    let mut mats: Vec<i64> = Vec::new();
    for (cid, c) in scene.kids(id) {
        match c.name.as_str() {
            "Geometry" => geo = Some(c),
            "Material" => mats.push(cid),
            _ => {}
        }
    }
    let geo = geo?;
    if mats.is_empty() {
        return None;
    }
    let verts = geo.f64s("Vertices")?;
    let pvi = geo.i32s("PolygonVertexIndex")?;

    // polygons
    let mut polys: Vec<Vec<FbxVertex>> = Vec::new();
    let mut cur: Vec<FbxVertex> = Vec::new();
    for &ix in &pvi {
        let vi = if ix < 0 {
            (-ix - 1) as usize
        } else {
            ix as usize
        };
        cur.push(FbxVertex {
            pos: v3(&verts, vi),
            ..Default::default()
        });
        if ix < 0 {
            polys.push(std::mem::take(&mut cur));
        }
    }
    let total: usize = polys.iter().map(|p| p.len()).sum();
    let layers =
        |name: &str| -> Vec<&FbxNode> { geo.nodes.iter().filter(|n| n.name == name).collect() };
    // Only the first layer of each kind reaches the vertex bytes; an unusable layer leaves
    // zeroed values, like the arrays of CodeWalker.
    macro_rules! apply {
        ($layer:expr, $data:expr, $idx:expr, $conv:expr, $field:ident) => {
            if let Some(l) = layers($layer).first() {
                let mut vals = Vec::with_capacity(total);
                let arr = l.f64s($data).unwrap_or_default();
                let ind = layer_indices(l, $idx, total);
                for j in 0..total {
                    vals.push(match &ind {
                        Some(ind) => $conv(&arr, ind[j]),
                        None => Default::default(),
                    });
                }
                let mut j = 0;
                for p in &mut polys {
                    for v in p {
                        v.$field = Some(vals[j]);
                        j += 1;
                    }
                }
            }
        };
    }
    apply!("LayerElementNormal", "Normals", "NormalIndex", v3, normal);
    apply!(
        "LayerElementTangent",
        "Tangents",
        "TangentIndex",
        v3,
        tangent
    );
    apply!(
        "LayerElementUV",
        "UV",
        "UVIndex",
        |a: &[f64], i| {
            let t = v2(a, i);
            if invert_v { Vec2::new(t.x, -t.y) } else { t }
        },
        uv
    );
    apply!("LayerElementColor", "Colors", "ColorIndex", v4, colour);

    // polygons by material
    let mut by_mat: Vec<Vec<usize>> = vec![Vec::new(); mats.len()];
    for l in layers("LayerElementMaterial") {
        let arr = l.i32s("Materials").unwrap_or_default();
        let all_same = match l.child_str("MappingInformationType") {
            Some("ByPolygon") => false,
            Some("AllSame") => true,
            _ => continue,
        };
        if l.child_str("ReferenceInformationType") != Some("IndexToDirect") {
            continue;
        }
        for j in 0..polys.len() {
            let Some(&m) = arr.get(if all_same { 0 } else { j }) else {
                continue;
            };
            if let Some(list) = by_mat.get_mut(m.max(0) as usize) {
                list.push(j);
            }
        }
    }

    let mut geoms = Vec::new();
    let mut shaders = Vec::new();
    let mut aabbs = Vec::new();
    for (mi, plist) in by_mat.iter().enumerate() {
        if plist.is_empty() {
            continue;
        }
        let (shader, ex) = convert_material(scene, mats[mi]);
        let mut decl = VertexDeclaration {
            flags: if ex { 16473 } else { 89 },
            types: decl_types::GTAV1,
            ..Default::default()
        };
        decl.update_count_and_stride();
        let stride = decl.stride as usize;
        let mut dict: HashMap<Vec<u8>, u16> = HashMap::new();
        let mut vlist: Vec<(Vec<u8>, Vec3)> = Vec::new();
        let mut ilist: Vec<u16> = Vec::new();
        for &pi in plist {
            if vlist.len() >= 65535 {
                break;
            }
            let (mut i0, mut ip) = (0u16, 0u16);
            for (v, vert) in polys[pi].iter().enumerate() {
                let bytes = gen_vertex_bytes(vert, ex);
                let inew = match dict.get(&bytes) {
                    Some(i) => *i,
                    None => {
                        let i = vlist.len() as u16;
                        dict.insert(bytes.clone(), i);
                        vlist.push((bytes, vert.pos));
                        i
                    }
                };
                if v == 0 {
                    i0 = inew;
                }
                if v < 3 {
                    ilist.push(inew);
                } else {
                    ilist.extend_from_slice(&[i0, ip, inew]);
                }
                ip = inew;
            }
        }
        let mut min = Vec4::splat(f32::MAX);
        let mut max = Vec4::splat(f32::MIN);
        let mut bytes = Vec::with_capacity(vlist.len() * stride);
        for (b, p) in &vlist {
            bytes.extend_from_slice(b);
            let v = Vec4::new(p.x, p.y, p.z, p.x);
            min = min.min(v);
            max = max.max(v);
        }
        let vc = vlist.len();
        let shader_id = shaders.len() as u16;
        let vb = VertexBuffer {
            vft: VERTEX_BUFFER_VFT,
            unknown_4h: 1,
            vertex_stride: stride as u16,
            vertex_count: vc as u32,
            info: Some(decl),
            data: Some(VertexData {
                vertex_stride: stride,
                vertex_count: vc,
                bytes,
            }),
            ..Default::default()
        };
        let ib = IndexBuffer {
            vft: INDEX_BUFFER_VFT,
            unknown_4h: 1,
            indices_count: ilist.len() as u32,
            indices: ilist.clone(),
            ..Default::default()
        };
        geoms.push(DrawableGeometry {
            vft: GEOMETRY_VFT,
            unknown_4h: 1,
            indices_count: ilist.len() as u32,
            triangles_count: (ilist.len() / 3) as u32,
            vertices_count: vc as u16,
            unknown_62h: 3,
            vertex_stride: stride as u16,
            vertex_buffer: Some(vb),
            index_buffer: Some(ib),
            shader_id,
            aabb: Aabb { min, max },
            ..Default::default()
        });
        aabbs.push(Aabb { min, max });
        shaders.push(shader);
    }
    if geoms.is_empty() {
        return None;
    }
    let mut model = DrawableModel {
        vft: MODEL_VFT,
        unknown_4h: 1,
        render_mask_flags: 0x00FF,
        ..Default::default()
    };
    model.shader_mapping = (0..geoms.len() as u16).collect();
    model.geometries = geoms;
    let name = match node.props.get(1) {
        Some(Prop::Str(s)) => s.replace("Model::", ""),
        _ => String::new(),
    };
    Some(ConvModel {
        name,
        model,
        shaders,
    })
}

fn convert_models(
    scene: &Scene<'_>,
    id: i64,
    node: &FbxNode,
    invert_v: bool,
    out: &mut Vec<ConvModel>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    if let Some(m) = convert_model(scene, id, node, invert_v) {
        out.push(m);
    }
    for (cid, c) in scene.kids(id) {
        if c.name == "Model" {
            convert_models(scene, cid, c, invert_v, out, depth + 1);
        }
    }
}

/// `FbxConverter.ConvertToYdr`: build a [`Drawable`] from a binary or ASCII FBX file.
pub fn convert_to_drawable(name: &str, fbx: &[u8]) -> Result<Drawable, String> {
    let doc = FbxDocument::read(fbx)?;
    let scene = Scene::new(&doc).ok_or("FBX file has no Objects or Connections")?;
    let mut all: Vec<ConvModel> = Vec::new();
    for &rid in &scene.roots {
        let node = scene.objects[&rid];
        if node.name == "Model" {
            convert_models(&scene, rid, node, true, &mut all, 0);
        }
    }
    if all.is_empty() {
        return Err("no models with geometry and material found".into());
    }

    let (mut high, mut med, mut low, mut vlow, mut unk) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (i, m) in all.iter().enumerate() {
        let n = m.name.to_lowercase();
        if n.ends_with("_vlow") {
            vlow.push(i);
        } else if n.ends_with("_low") {
            low.push(i);
        } else if n.ends_with("_med") {
            med.push(i);
        } else if n.ends_with("_high") {
            high.push(i);
        } else {
            unk.push(i);
        }
    }
    if high.is_empty() {
        high = unk;
    }

    // bounds of every vertex
    let (mut bb_min, mut bb_max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let mut positions = Vec::new();
    for m in &all {
        for g in &m.model.geometries {
            let Some(d) = g.vertex_buffer.as_ref().and_then(|v| v.data.as_ref()) else {
                continue;
            };
            for i in 0..d.vertex_count {
                let o = i * d.vertex_stride;
                let f = |k: usize| {
                    f32::from_le_bytes(d.bytes[o + k * 4..o + k * 4 + 4].try_into().unwrap())
                };
                let p = Vec3::new(f(0), f(1), f(2));
                positions.push(p);
                bb_min = bb_min.min(p);
                bb_max = bb_max.max(p);
            }
        }
    }
    let (mut bs_cen, mut bs_rad) = (Vec3::ZERO, 0.0f32);
    if !positions.is_empty() {
        bs_cen = (bb_min + bb_max) * 0.5;
        for p in &positions {
            bs_rad = bs_rad.max((*p - bs_cen).length());
        }
    }

    // shaders: one per geometry, in model order (high, med, low, vlow)
    let order: Vec<usize> = high
        .iter()
        .chain(&med)
        .chain(&low)
        .chain(&vlow)
        .copied()
        .collect();
    let mut shader_list: Vec<ShaderFx> = Vec::new();
    let mut take = |i: usize, all: &mut Vec<ConvModel>| -> DrawableModel {
        let m = &mut all[i];
        let mut model = m.model.clone();
        model.shader_mapping.clear();
        for (g, s) in model.geometries.iter_mut().zip(&m.shaders) {
            g.shader_id = shader_list.len() as u16;
            model.shader_mapping.push(g.shader_id);
            shader_list.push(s.clone());
        }
        model
    };
    let mut taken: HashMap<usize, DrawableModel> = HashMap::new();
    for &i in &order {
        let m = take(i, &mut all);
        taken.insert(i, m);
    }
    let collect =
        |idx: &[usize]| -> Vec<DrawableModel> { idx.iter().map(|i| taken[i].clone()).collect() };
    let models = DrawableModels {
        high: collect(&high),
        med: collect(&med),
        low: collect(&low),
        vlow: collect(&vlow),
        extra: Vec::new(),
        present: [
            !high.is_empty(),
            !med.is_empty(),
            !low.is_empty(),
            !vlow.is_empty(),
            false,
        ],
    };

    let mut base = DrawableBase::default();
    base.file_base.vft = DRAWABLE_VFT;
    base.file_base.unknown = 1;
    base.unknown_3ch = 0x7f80_0001;
    base.unknown_4ch = 0x7f80_0001;
    base.shader_group = Some(ShaderGroup {
        vft: SHADER_GROUP_VFT,
        unknown_4h: 1,
        shaders: shader_list,
        ..Default::default()
    });
    base.bounding_center = bs_cen;
    base.bounding_sphere_radius = bs_rad;
    base.bounding_box_min = bb_min;
    base.bounding_box_max = bb_max;
    base.lod_dist_high = 9998.0;
    base.lod_dist_med = 9998.0;
    base.lod_dist_low = 9998.0;
    base.lod_dist_vlow = 9998.0;
    let mask = |l: &[DrawableModel]| -> u32 {
        l.iter()
            .fold(0u32, |m, x| m | (x.render_mask_flags & 0xFF) as u32)
    };
    if !models.high.is_empty() {
        base.render_mask_flags_high = 1 | (mask(&models.high) << 8);
    }
    if !models.med.is_empty() {
        base.lod_dist_high = bs_rad * 2.0;
        base.render_mask_flags_med = 1 | (mask(&models.med) << 8);
    }
    if !models.low.is_empty() {
        base.lod_dist_med = bs_rad * 8.0;
        base.render_mask_flags_low = 1 | (mask(&models.low) << 8);
    }
    if !models.vlow.is_empty() {
        base.lod_dist_low = bs_rad * 32.0;
        base.render_mask_flags_vlow = 1 | (mask(&models.vlow) << 8);
    }
    base.models = models;
    Ok(Drawable {
        base,
        name: format!("{name}.#dr"),
        ..Default::default()
    })
}

/// FBX file bytes to `.ydr` file bytes (legacy or gen9 layout).
pub fn convert_to_ydr_bytes(name: &str, fbx: &[u8], gen9: bool) -> Result<Vec<u8>, String> {
    let d = convert_to_drawable(name, fbx)?;
    d.to_resource_bytes_as(gen9).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------------------------

/// The Tools > Import FBX window.
#[derive(Default)]
pub struct ImportFbxTool {
    /// Window open.
    pub open: bool,
    files: Vec<PathBuf>,
    out_folder: String,
    gen9: bool,
    job: Option<Pending<String>>,
    status: String,
}

impl ImportFbxTool {
    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context) {
        if let Some(j) = &mut self.job
            && let Some(r) = j.poll()
        {
            self.job = None;
            self.status = match r {
                Ok(s) => s,
                Err(e) => format!("Error: {e}"),
            };
        }
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Import FBX")
            .open(&mut open)
            .default_width(480.0)
            .min_size([300.0, 200.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("import_fbx_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label("Convert FBX files to YDR drawables.");
                        if ui.button("Add FBX files...").clicked()
                            && let Some(f) = rfd::FileDialog::new()
                                .add_filter("FBX", &["fbx"])
                                .pick_files()
                        {
                            self.files.extend(f);
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("import_fbx_files")
                            .max_height(120.0)
                            .show(ui, |ui| {
                                for f in &self.files {
                                    ui.monospace(f.to_string_lossy());
                                }
                            });
                        if !self.files.is_empty() && ui.button("Clear").clicked() {
                            self.files.clear();
                        }
                        ui.horizontal(|ui| {
                            ui.label("Output folder:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.out_folder)
                                    .desired_width(280.0),
                            );
                            if ui.button("Browse...").clicked()
                                && let Some(p) = rfd::FileDialog::new().pick_folder()
                            {
                                self.out_folder = p.to_string_lossy().into_owned();
                            }
                        });
                        ui.checkbox(&mut self.gen9, "Gen9 (Enhanced) output");
                        let running = self.job.is_some();
                        if ui
                            .add_enabled(!running, egui::Button::new("Import"))
                            .clicked()
                        {
                            self.start(ctx);
                        }
                        if running {
                            ui.spinner();
                        }
                        if !self.status.is_empty() {
                            ui.label(&self.status);
                        }
                    });
            });
        self.open = open;
    }

    fn start(&mut self, ctx: &egui::Context) {
        let folder = PathBuf::from(self.out_folder.trim());
        if self.files.is_empty() {
            self.status = "Add at least one FBX file.".into();
            return;
        }
        if folder.as_os_str().is_empty() {
            self.status = "Choose an output folder first.".into();
            return;
        }
        let files = self.files.clone();
        let gen9 = self.gen9;
        let shared = Arc::new(());
        self.job = Some(Pending::spawn_thread(ctx, "Import FBX", move || {
            let _keep = shared;
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            let (mut ok, mut fail) = (0, 0);
            let mut errs = Vec::new();
            for f in &files {
                let fname = f
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let res = std::fs::read(f)
                    .map_err(|e| e.to_string())
                    .and_then(|d| convert_to_ydr_bytes(&fname, &d, gen9))
                    .and_then(|o| {
                        std::fs::write(folder.join(format!("{fname}.ydr")), o)
                            .map_err(|e| e.to_string())
                    });
                match res {
                    Ok(()) => ok += 1,
                    Err(e) => {
                        fail += 1;
                        errs.push(format!("{fname}: {e}"));
                    }
                }
            }
            let mut s = format!("Process complete. {ok} converted, {fail} failed.");
            for e in errs {
                s.push('\n');
                s.push_str(&e);
            }
            Ok(s)
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    enum P {
        I(i32),
        L(i64),
        S(&'static str),
        D(Vec<f64>),
        Iv(Vec<i32>),
    }

    #[allow(clippy::type_complexity)] // local test helper
    fn node(buf: &mut Vec<u8>, name: &str, props: &[P], kids: &[&dyn Fn(&mut Vec<u8>)]) {
        let start = buf.len();
        buf.extend_from_slice(&[0; 12]);
        buf.push(name.len() as u8);
        buf.extend_from_slice(name.as_bytes());
        let ps = buf.len();
        for p in props {
            match p {
                P::I(v) => {
                    buf.push(b'I');
                    buf.extend_from_slice(&v.to_le_bytes());
                }
                P::L(v) => {
                    buf.push(b'L');
                    buf.extend_from_slice(&v.to_le_bytes());
                }
                P::S(s) => {
                    buf.push(b'S');
                    buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
                    buf.extend_from_slice(s.as_bytes());
                }
                P::D(v) => {
                    buf.push(b'd');
                    buf.extend_from_slice(&(v.len() as u32).to_le_bytes());
                    buf.extend_from_slice(&0u32.to_le_bytes());
                    buf.extend_from_slice(&((v.len() * 8) as u32).to_le_bytes());
                    for x in v {
                        buf.extend_from_slice(&x.to_le_bytes());
                    }
                }
                P::Iv(v) => {
                    buf.push(b'i');
                    buf.extend_from_slice(&(v.len() as u32).to_le_bytes());
                    buf.extend_from_slice(&0u32.to_le_bytes());
                    buf.extend_from_slice(&((v.len() * 4) as u32).to_le_bytes());
                    for x in v {
                        buf.extend_from_slice(&x.to_le_bytes());
                    }
                }
            }
        }
        let plen = (buf.len() - ps) as u32;
        for k in kids {
            k(buf);
        }
        if !kids.is_empty() {
            buf.extend_from_slice(&[0; 13]);
        }
        let end = buf.len() as u32;
        buf[start..start + 4].copy_from_slice(&end.to_le_bytes());
        buf[start + 4..start + 8].copy_from_slice(&(props.len() as u32).to_le_bytes());
        buf[start + 8..start + 12].copy_from_slice(&plen.to_le_bytes());
    }

    /// A one quad model with one material and one texture.
    pub(super) fn quad_fbx() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"Kaydara FBX Binary  \0\x1a\0");
        b.extend_from_slice(&7400u32.to_le_bytes());
        node(
            &mut b,
            "Objects",
            &[],
            &[
                &|b| {
                    node(
                        b,
                        "Geometry",
                        &[P::L(1), P::S("Geo\0\u{1}Geometry"), P::S("Mesh")],
                        &[
                            &|b| {
                                node(
                                    b,
                                    "Vertices",
                                    &[P::D(vec![
                                        0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 2.0, 3.0, 0.0, 0.0, 3.0, 0.0,
                                    ])],
                                    &[],
                                )
                            },
                            &|b| node(b, "PolygonVertexIndex", &[P::Iv(vec![0, 1, 2, -4])], &[]),
                            &|b| {
                                node(
                                    b,
                                    "LayerElementUV",
                                    &[P::I(0)],
                                    &[
                                        &|b| {
                                            node(
                                                b,
                                                "MappingInformationType",
                                                &[P::S("ByPolygonVertex")],
                                                &[],
                                            )
                                        },
                                        &|b| {
                                            node(
                                                b,
                                                "ReferenceInformationType",
                                                &[P::S("Direct")],
                                                &[],
                                            )
                                        },
                                        &|b| {
                                            node(
                                                b,
                                                "UV",
                                                &[P::D(vec![
                                                    0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0,
                                                ])],
                                                &[],
                                            )
                                        },
                                    ],
                                )
                            },
                            &|b| {
                                node(
                                    b,
                                    "LayerElementMaterial",
                                    &[P::I(0)],
                                    &[
                                        &|b| {
                                            node(
                                                b,
                                                "MappingInformationType",
                                                &[P::S("AllSame")],
                                                &[],
                                            )
                                        },
                                        &|b| {
                                            node(
                                                b,
                                                "ReferenceInformationType",
                                                &[P::S("IndexToDirect")],
                                                &[],
                                            )
                                        },
                                        &|b| node(b, "Materials", &[P::Iv(vec![0])], &[]),
                                    ],
                                )
                            },
                        ],
                    )
                },
                &|b| {
                    node(
                        b,
                        "Model",
                        &[P::L(2), P::S("Quad\0\u{1}Model"), P::S("Mesh")],
                        &[],
                    )
                },
                &|b| {
                    node(
                        b,
                        "Material",
                        &[P::L(3), P::S("Mat\0\u{1}Material"), P::S("")],
                        &[],
                    )
                },
                &|b| {
                    node(
                        b,
                        "Texture",
                        &[P::L(4), P::S("Tex\0\u{1}Texture"), P::S("")],
                        &[&|b| node(b, "FileName", &[P::S("C:\\art\\brick.png")], &[])],
                    )
                },
            ],
        );
        node(
            &mut b,
            "Connections",
            &[],
            &[
                &|b| node(b, "C", &[P::S("OO"), P::L(2), P::L(0)], &[]),
                &|b| node(b, "C", &[P::S("OO"), P::L(1), P::L(2)], &[]),
                &|b| node(b, "C", &[P::S("OO"), P::L(3), P::L(2)], &[]),
                &|b| {
                    node(
                        b,
                        "C",
                        &[P::S("OP"), P::L(4), P::L(3), P::S("DiffuseColor")],
                        &[],
                    )
                },
            ],
        );
        b.extend_from_slice(&[0; 13]);
        b
    }

    /// The same quad as [`quad_fbx`], as ASCII text.
    pub(super) fn quad_fbx_ascii() -> String {
        r#"; FBX 7.4.0 project file
; ------------------------------------------------------------------
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	FBXVersion: 7400
	Creator: "test"
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",1
	}
}
Objects:  {
	Geometry: 1, "Geometry::Geo", "Mesh" {
		Vertices: *12 {
			a: 0,0,0,2,0,0,2,3,0,0,
3,0
		}
		PolygonVertexIndex: *4 {
			a: 0,1,2,-4
		}
		GeometryVersion: 124
		LayerElementUV: 0 {
			Version: 101
			Name: "UVMap"
			MappingInformationType: "ByPolygonVertex"
			ReferenceInformationType: "Direct"
			UV: *8 {
				a: 0,0,1,0,1,1,0,1
			}
		}
		LayerElementMaterial: 0 {
			Version: 101
			Name: ""
			MappingInformationType: "AllSame"
			ReferenceInformationType: "IndexToDirect"
			Materials: *1 {
				a: 0
			}
		}
	}
	Model: 2, "Model::Quad", "Mesh" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",0,0,0
		}
	}
	Material: 3, "Material::Mat", "" {
		Version: 102
	}
	Texture: 4, "Texture::Tex", "" {
		FileName: "C:\art\brick.png"
	}
}
Connections:  {
	C: "OO",2,0
	C: "OO",1,2
	C: "OO",3,2
	C: "OP",4,3, "DiffuseColor"
}
"#
        .to_string()
    }

    #[test]
    fn ascii_fbx_matches_binary() {
        let bin = convert_to_drawable("quad.fbx", &quad_fbx()).unwrap();
        let asc = convert_to_drawable("quad.fbx", quad_fbx_ascii().as_bytes()).unwrap();
        let (gb, ga) = (
            &bin.base.models.high[0].geometries[0],
            &asc.base.models.high[0].geometries[0],
        );
        assert_eq!(ga.vertices_count, gb.vertices_count);
        assert_eq!(ga.indices_count, gb.indices_count);
        assert_eq!(
            ga.index_buffer.as_ref().unwrap().indices,
            gb.index_buffer.as_ref().unwrap().indices
        );
        assert_eq!(asc.base.bounding_box_max, bin.base.bounding_box_max);
        let bytes = convert_to_ydr_bytes("quad.fbx", quad_fbx_ascii().as_bytes(), false).unwrap();
        let raw = cw_resource::builder::parse_rsc7(&bytes).unwrap();
        Drawable::from_resource(&raw).unwrap();
        // not an FBX file at all
        assert!(FbxDocument::read(b"\0\x01\x02 binary garbage").is_err());
    }

    #[test]
    fn fbx_quad_to_ydr_roundtrip() {
        let fbx = quad_fbx();
        let d = convert_to_drawable("quad.fbx", &fbx).unwrap();
        assert_eq!(d.name, "quad.fbx.#dr");
        assert_eq!(d.base.models.high.len(), 1);
        let bytes = convert_to_ydr_bytes("quad.fbx", &fbx, false).unwrap();
        let raw = cw_resource::builder::parse_rsc7(&bytes).unwrap();
        let back = Drawable::from_resource(&raw).unwrap();
        let g = &back.base.models.high[0].geometries[0];
        assert_eq!(g.vertices_count, 4);
        assert_eq!(g.indices_count, 6);
        assert_eq!(
            g.index_buffer.as_ref().unwrap().indices,
            vec![0, 1, 2, 0, 2, 3]
        );
        let sg = back.base.shader_group.as_ref().unwrap();
        assert_eq!(sg.shaders.len(), 1);
        assert_eq!(sg.shaders[0].name, MetaHash(joaat_lower("default")));
        let tex = sg.shaders[0]
            .parameters_list
            .parameters
            .iter()
            .find_map(|p| match &p.data {
                ShaderParamValue::Texture(t) => Some(t.name.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(tex, "brick");
        assert_eq!(back.base.bounding_box_max, Vec3::new(2.0, 3.0, 0.0));
    }

    #[test]
    fn fbx_quad_to_gen9_ydr() {
        let fbx = quad_fbx();
        match convert_to_ydr_bytes("quad.fbx", &fbx, true) {
            Ok(bytes) => {
                let raw = cw_resource::builder::parse_rsc7(&bytes).unwrap();
                assert_eq!(raw.version, 159);
                let back = Drawable::from_resource(&raw).unwrap();
                assert_eq!(back.base.models.high[0].geometries[0].vertices_count, 4);
            }
            Err(e) => assert!(e.contains("gen9 conversion data"), "{e}"),
        }
    }
}
