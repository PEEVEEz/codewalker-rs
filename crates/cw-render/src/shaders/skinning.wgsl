// Linear blend skinning compute pass. Reads the bind pose vertices of a mesh and writes the
// skinned position and normal into the mesh's vertex buffer (36 byte vertices = 9 words:
// pos xyz, normal xyz, uv, colour).

struct Src {
    pos: vec4<f32>,
    nrm: vec4<f32>,
    w: vec4<f32>,
    idx: vec4<u32>,
}

struct Params {
    count: u32,
    _a: u32,
    _b: u32,
    _c: u32,
}

@group(0) @binding(0) var<storage, read> src: array<Src>;
@group(0) @binding(1) var<storage, read> bones: array<mat4x4<f32>>;
@group(0) @binding(2) var<storage, read_write> out: array<u32>;
@group(0) @binding(3) var<uniform> params: Params;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= params.count) {
        return;
    }
    let s = src[i];
    let nb = arrayLength(&bones);
    var p = vec3<f32>(0.0);
    var n = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var k = 0u; k < 4u; k = k + 1u) {
        let w = s.w[k];
        let bi = s.idx[k];
        if (w > 0.0 && bi < nb) {
            let m = bones[bi];
            p = p + w * (m * vec4<f32>(s.pos.xyz, 1.0)).xyz;
            n = n + w * (m * vec4<f32>(s.nrm.xyz, 0.0)).xyz;
            wsum = wsum + w;
        }
    }
    if (wsum <= 0.0) {
        p = s.pos.xyz;
        n = s.nrm.xyz;
    } else {
        p = p / wsum;
        let l = length(n);
        if (l > 1e-12) {
            n = n / l;
        } else {
            n = s.nrm.xyz;
        }
    }
    let o = i * 9u;
    out[o + 0u] = bitcast<u32>(p.x);
    out[o + 1u] = bitcast<u32>(p.y);
    out[o + 2u] = bitcast<u32>(p.z);
    out[o + 3u] = bitcast<u32>(n.x);
    out[o + 4u] = bitcast<u32>(n.y);
    out[o + 5u] = bitcast<u32>(n.z);
}
