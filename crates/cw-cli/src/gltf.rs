//! Minimal glTF 2.0 binary (`.glb`) writer and OBJ/MTL writer for decoded meshes.

use serde_json::{Value, json};

/// One mesh primitive (triangle list). Attribute arrays other than `positions` may be empty.
#[derive(Clone, Debug, Default)]
pub struct Primitive {
    /// Positions (glTF space, Y up).
    pub positions: Vec<[f32; 3]>,
    /// Normals, or empty.
    pub normals: Vec<[f32; 3]>,
    /// Texture coordinates 0, or empty.
    pub uv0: Vec<[f32; 2]>,
    /// RGBA8 vertex colours, or empty.
    pub colors: Vec<[u8; 4]>,
    /// Triangle indices.
    pub indices: Vec<u32>,
    /// Index into the material list.
    pub material: Option<usize>,
}

/// A named mesh made of primitives (one node per mesh).
#[derive(Clone, Debug, Default)]
pub struct Mesh {
    /// Mesh / node name.
    pub name: String,
    /// Primitives.
    pub primitives: Vec<Primitive>,
}

/// A material with an optional embedded PNG diffuse texture.
#[derive(Clone, Debug, Default)]
pub struct Material {
    /// Material name.
    pub name: String,
    /// Texture name (used for OBJ `map_Kd` and glTF image name).
    pub texture_name: Option<String>,
    /// PNG bytes of the diffuse texture.
    pub png: Option<Vec<u8>>,
}

/// A complete exportable scene.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// Meshes.
    pub meshes: Vec<Mesh>,
    /// Materials.
    pub materials: Vec<Material>,
}

/// Convert a GTA (Z up) point to glTF (Y up): `(x, y, z) -> (x, z, -y)`.
pub fn to_gltf_space(v: [f32; 3]) -> [f32; 3] {
    [v[0], v[2], -v[1]]
}

fn pad4(buf: &mut Vec<u8>, byte: u8) {
    while !buf.len().is_multiple_of(4) {
        buf.push(byte);
    }
}

fn f32s(buf: &mut Vec<u8>, vals: impl Iterator<Item = f32>) {
    for v in vals {
        buf.extend_from_slice(&v.to_le_bytes());
    }
}

/// Serialise a scene to a GLB container.
pub fn write_glb(scene: &Scene) -> Vec<u8> {
    let mut bin: Vec<u8> = Vec::new();
    let mut views: Vec<Value> = Vec::new();
    let mut accessors: Vec<Value> = Vec::new();
    let mut meshes: Vec<Value> = Vec::new();
    let mut nodes: Vec<Value> = Vec::new();
    let mut images: Vec<Value> = Vec::new();
    let mut textures: Vec<Value> = Vec::new();
    let mut materials: Vec<Value> = Vec::new();

    let mut add_view = |bin: &mut Vec<u8>, start: usize, target: Option<u32>| -> usize {
        let mut v = json!({"buffer": 0, "byteOffset": start, "byteLength": bin.len() - start});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        views.push(v);
        pad4(bin, 0);
        views.len() - 1
    };

    for m in &scene.materials {
        let mut mat = json!({
            "name": m.name,
            "doubleSided": true,
            "pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": 1.0}
        });
        if let Some(png) = &m.png {
            let start = bin.len();
            bin.extend_from_slice(png);
            let view = add_view(&mut bin, start, None);
            images.push(json!({
                "name": m.texture_name.clone().unwrap_or_default(),
                "mimeType": "image/png",
                "bufferView": view
            }));
            textures.push(json!({"source": images.len() - 1, "sampler": 0}));
            mat["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": textures.len() - 1});
            mat["alphaMode"] = json!("MASK");
        }
        materials.push(mat);
    }

    for mesh in &scene.meshes {
        let mut prims = Vec::new();
        for p in &mesh.primitives {
            if p.positions.is_empty() || p.indices.is_empty() {
                continue;
            }
            let n = p.positions.len();
            let mut attrs = serde_json::Map::new();

            let start = bin.len();
            f32s(&mut bin, p.positions.iter().flatten().copied());
            let view = add_view(&mut bin, start, Some(34962));
            let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
            for v in &p.positions {
                for i in 0..3 {
                    mn[i] = mn[i].min(v[i]);
                    mx[i] = mx[i].max(v[i]);
                }
            }
            accessors.push(
                json!({"bufferView": view, "componentType": 5126, "count": n,
                "type": "VEC3", "min": mn, "max": mx}),
            );
            attrs.insert("POSITION".into(), json!(accessors.len() - 1));

            if p.normals.len() == n {
                let start = bin.len();
                f32s(&mut bin, p.normals.iter().flatten().copied());
                let view = add_view(&mut bin, start, Some(34962));
                accessors.push(
                    json!({"bufferView": view, "componentType": 5126, "count": n, "type": "VEC3"}),
                );
                attrs.insert("NORMAL".into(), json!(accessors.len() - 1));
            }
            if p.uv0.len() == n {
                let start = bin.len();
                f32s(&mut bin, p.uv0.iter().flatten().copied());
                let view = add_view(&mut bin, start, Some(34962));
                accessors.push(
                    json!({"bufferView": view, "componentType": 5126, "count": n, "type": "VEC2"}),
                );
                attrs.insert("TEXCOORD_0".into(), json!(accessors.len() - 1));
            }
            if p.colors.len() == n {
                let start = bin.len();
                for c in &p.colors {
                    bin.extend_from_slice(c);
                }
                let view = add_view(&mut bin, start, Some(34962));
                accessors.push(
                    json!({"bufferView": view, "componentType": 5121, "normalized": true,
                    "count": n, "type": "VEC4"}),
                );
                attrs.insert("COLOR_0".into(), json!(accessors.len() - 1));
            }

            let start = bin.len();
            for i in &p.indices {
                bin.extend_from_slice(&i.to_le_bytes());
            }
            let view = add_view(&mut bin, start, Some(34963));
            accessors.push(
                json!({"bufferView": view, "componentType": 5125, "count": p.indices.len(),
                "type": "SCALAR"}),
            );
            let mut prim = json!({"attributes": attrs, "indices": accessors.len() - 1, "mode": 4});
            if let Some(m) = p.material
                && m < scene.materials.len()
            {
                prim["material"] = json!(m);
            }
            prims.push(prim);
        }
        if prims.is_empty() {
            continue;
        }
        meshes.push(json!({"name": mesh.name, "primitives": prims}));
        nodes.push(json!({"name": mesh.name, "mesh": meshes.len() - 1}));
    }

    let node_ids: Vec<usize> = (0..nodes.len()).collect();
    let mut root = json!({
        "asset": {"version": "2.0", "generator": "codewalker-rs cw"},
        "scene": 0,
        "scenes": [{"nodes": node_ids}],
        "nodes": nodes,
        "meshes": meshes,
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views,
        "accessors": accessors,
    });
    if !materials.is_empty() {
        root["materials"] = json!(materials);
    }
    if !images.is_empty() {
        root["images"] = json!(images);
        root["textures"] = json!(textures);
        root["samplers"] =
            json!([{"magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497}]);
    }
    // empty arrays are not allowed by the schema
    for key in ["nodes", "meshes", "bufferViews", "accessors"] {
        if root[key].as_array().is_some_and(|a| a.is_empty()) {
            root.as_object_mut().map(|o| o.remove(key));
        }
    }
    if bin.is_empty() {
        root.as_object_mut().map(|o| o.remove("buffers"));
    }

    let mut json_bytes = serde_json::to_vec(&root).unwrap_or_default();
    pad4(&mut json_bytes, b' ');
    pad4(&mut bin, 0);
    let total = 12 + 8 + json_bytes.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&0x4654_6C67u32.to_le_bytes()); // "glTF"
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes()); // "JSON"
    out.extend_from_slice(&json_bytes);
    if !bin.is_empty() {
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes()); // "BIN\0"
        out.extend_from_slice(&bin);
    }
    out
}

/// Write the scene as Wavefront OBJ text plus an MTL file text. `mtl_name` is the MTL file name
/// referenced from the OBJ. Textures are referenced as `<texture_name>.png` (written by the caller).
pub fn write_obj(scene: &Scene, mtl_name: &str) -> (String, String) {
    use std::fmt::Write;
    let mut obj = String::new();
    let _ = writeln!(obj, "# codewalker-rs cw\nmtllib {mtl_name}");
    let (mut vbase, mut tbase, mut nbase) = (1usize, 1usize, 1usize);
    for mesh in &scene.meshes {
        for (pi, p) in mesh.primitives.iter().enumerate() {
            if p.positions.is_empty() {
                continue;
            }
            let _ = writeln!(obj, "o {}_{}", mesh.name, pi);
            if let Some(m) = p.material.and_then(|m| scene.materials.get(m)) {
                let _ = writeln!(obj, "usemtl {}", m.name);
            }
            for v in &p.positions {
                let _ = writeln!(obj, "v {} {} {}", v[0], v[1], v[2]);
            }
            let has_uv = p.uv0.len() == p.positions.len();
            let has_n = p.normals.len() == p.positions.len();
            if has_uv {
                for t in &p.uv0 {
                    let _ = writeln!(obj, "vt {} {}", t[0], 1.0 - t[1]);
                }
            }
            if has_n {
                for n in &p.normals {
                    let _ = writeln!(obj, "vn {} {} {}", n[0], n[1], n[2]);
                }
            }
            for t in p.indices.as_chunks::<3>().0 {
                let f = |i: u32| {
                    let v = vbase + i as usize;
                    match (has_uv, has_n) {
                        (true, true) => {
                            format!("{v}/{}/{}", tbase + i as usize, nbase + i as usize)
                        }
                        (true, false) => format!("{v}/{}", tbase + i as usize),
                        (false, true) => format!("{v}//{}", nbase + i as usize),
                        (false, false) => format!("{v}"),
                    }
                };
                let _ = writeln!(obj, "f {} {} {}", f(t[0]), f(t[1]), f(t[2]));
            }
            vbase += p.positions.len();
            if has_uv {
                tbase += p.uv0.len();
            }
            if has_n {
                nbase += p.normals.len();
            }
        }
    }
    let mut mtl = String::from("# codewalker-rs cw\n");
    for m in &scene.materials {
        let _ = writeln!(mtl, "newmtl {}\nKd 1 1 1", m.name);
        if let (Some(t), Some(_)) = (&m.texture_name, &m.png) {
            let _ = writeln!(mtl, "map_Kd {t}.png");
        }
    }
    (obj, mtl)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri_scene(with_png: bool) -> Scene {
        Scene {
            meshes: vec![Mesh {
                name: "tri".into(),
                primitives: vec![Primitive {
                    positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    normals: vec![[0.0, 0.0, 1.0]; 3],
                    uv0: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
                    colors: vec![[255, 0, 0, 255]; 3],
                    indices: vec![0, 1, 2],
                    material: Some(0),
                }],
            }],
            materials: vec![Material {
                name: "m0".into(),
                texture_name: with_png.then(|| "tex".to_string()),
                png: with_png.then(|| vec![0x89, b'P', b'N', b'G', 1, 2, 3]),
            }],
        }
    }

    fn parse(glb: &[u8]) -> (Value, Vec<u8>) {
        assert_eq!(&glb[0..4], b"glTF");
        assert_eq!(u32::from_le_bytes(glb[4..8].try_into().unwrap()), 2);
        assert_eq!(
            u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize,
            glb.len()
        );
        let jl = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        assert_eq!(jl % 4, 0);
        assert_eq!(&glb[16..20], b"JSON");
        let json: Value = serde_json::from_slice(&glb[20..20 + jl]).unwrap();
        let rest = &glb[20 + jl..];
        let bl = u32::from_le_bytes(rest[0..4].try_into().unwrap()) as usize;
        assert_eq!(bl % 4, 0);
        assert_eq!(&rest[4..8], b"BIN\0");
        assert_eq!(rest.len(), 8 + bl);
        (json, rest[8..].to_vec())
    }

    #[test]
    fn glb_structure_is_valid() {
        let glb = write_glb(&tri_scene(true));
        assert_eq!(glb.len() % 4, 0);
        let (json, bin) = parse(&glb);
        assert_eq!(json["asset"]["version"], "2.0");
        assert_eq!(
            json["buffers"][0]["byteLength"].as_u64().unwrap() as usize,
            bin.len()
        );
        let prim = &json["meshes"][0]["primitives"][0];
        for k in ["POSITION", "NORMAL", "TEXCOORD_0", "COLOR_0"] {
            assert!(prim["attributes"][k].is_u64(), "{k}");
        }
        for v in json["bufferViews"].as_array().unwrap() {
            assert_eq!(v["byteOffset"].as_u64().unwrap() % 4, 0);
            assert!(
                v["byteOffset"].as_u64().unwrap() + v["byteLength"].as_u64().unwrap()
                    <= bin.len() as u64
            );
        }
        let pos = &json["accessors"][prim["attributes"]["POSITION"].as_u64().unwrap() as usize];
        assert_eq!(pos["count"], 3);
        assert_eq!(pos["max"][0], 1.0);
        assert_eq!(json["images"][0]["mimeType"], "image/png");
        assert_eq!(
            json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"],
            0
        );
        // index accessor reads back 0,1,2
        let ia = &json["accessors"][prim["indices"].as_u64().unwrap() as usize];
        let iv = &json["bufferViews"][ia["bufferView"].as_u64().unwrap() as usize];
        let off = iv["byteOffset"].as_u64().unwrap() as usize;
        let idx: Vec<u32> = (0..3)
            .map(|i| u32::from_le_bytes(bin[off + i * 4..off + i * 4 + 4].try_into().unwrap()))
            .collect();
        assert_eq!(idx, [0, 1, 2]);
    }

    #[test]
    fn empty_scene_is_still_valid_glb() {
        let glb = write_glb(&Scene::default());
        assert_eq!(&glb[0..4], b"glTF");
        let jl = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let json: Value = serde_json::from_slice(&glb[20..20 + jl]).unwrap();
        assert_eq!(json["asset"]["version"], "2.0");
        assert_eq!(glb.len(), 20 + jl);
    }

    #[test]
    fn obj_output() {
        let (obj, mtl) = write_obj(&tri_scene(true), "a.mtl");
        assert!(obj.contains("mtllib a.mtl"));
        assert!(obj.contains("f 1/1/1 2/2/2 3/3/3"));
        assert!(obj.contains("usemtl m0"));
        assert!(mtl.contains("map_Kd tex.png"));
    }

    #[test]
    fn axis_conversion() {
        assert_eq!(to_gltf_space([1.0, 2.0, 3.0]), [1.0, 3.0, -2.0]);
    }
}
