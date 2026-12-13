// Shadow map depth pass (CodeWalker ShadowVS.hlsl / ShadowPS.hlsl). Standalone: does not use
// common.wgsl. Depth is standard (0 near the light, cleared to 1).

struct Cascade {
    view_proj: mat4x4<f32>,
}

@group(0) @binding(0) var<uniform> cascade: Cascade;

struct Material {
    tint: vec4<f32>,
    // x: alpha cutoff (< 0 = none)
    params: vec4<f32>,
}

@group(1) @binding(0) var<uniform> mtl: Material;
@group(1) @binding(1) var diffuse_tex: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
    @location(8) tint: vec4<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
}

fn transform(in: VsIn) -> vec4<f32> {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    return cascade.view_proj * (model * vec4<f32>(in.pos, 1.0));
}

@vertex
fn vs_main(in: VsIn) -> @builtin(position) vec4<f32> {
    return transform(in);
}

// Merged opaque geometry of a model (positions only, shadows.rs `ShadowMesh`).
struct VsPosIn {
    @location(0) pos: vec3<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
}

@vertex
fn vs_pos(in: VsPosIn) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    return cascade.view_proj * (model * vec4<f32>(in.pos, 1.0));
}

@vertex
fn vs_cutout(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = transform(in);
    out.uv = in.uv;
    out.alpha = in.tint.a;
    return out;
}

// CodeWalker ShadowPS: `if ((IsDecal == 0) && (c.a <= 0.33)) discard;`
@fragment
fn fs_cutout(in: VsOut) {
    let a = textureSample(diffuse_tex, samp, in.uv).a * mtl.tint.a * in.alpha;
    if (mtl.params.x >= 0.0 && a <= mtl.params.x) {
        discard;
    }
}
