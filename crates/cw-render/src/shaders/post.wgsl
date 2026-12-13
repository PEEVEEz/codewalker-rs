// HDR post processing (CodeWalker PostProcessor.cs: PPReduceTo1DCS, PPReduceTo0DCS,
// PPLumBlendCS, PPBloomFilterBPHCS, PPBloomFilterVCS, PPFinalPassPS). Standalone, done with
// fragment passes instead of compute shaders. The scene target holds display space colours
// (sRGB encoded, not clamped in HDR mode), which is the space CodeWalker tone maps in.

struct Post {
    // x: luminance blend factor, y: HDR on, z: bloom on, w unused
    params: vec4<f32>,
}

@group(0) @binding(0) var tex_a: texture_2d<f32>;
@group(0) @binding(1) var tex_b: texture_2d<f32>;
@group(0) @binding(2) var tex_c: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var<uniform> post: Post;

const MIDDLE_GRAY: f32 = 0.72;
const LUM_WHITE: f32 = 1.5;
const BRIGHT_THRESHOLD: f32 = 50.0;
const LUM_VECTOR: vec3<f32> = vec3<f32>(0.299, 0.587, 0.114);
// size of the luminance sample grid (CodeWalker ToneMappingTexSize = 3^4)
const LUM_GRID: f32 = 81.0;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> VsOut {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    var out: VsOut;
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

fn load_clamped(t: texture_2d<f32>, p: vec2<i32>) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(t)) - vec2<i32>(1);
    return textureLoad(t, clamp(p, vec2<i32>(0), d), 0);
}

fn tone_map(c: vec3<f32>, lum: f32) -> vec3<f32> {
    var v = c * (MIDDLE_GRAY / (lum + 0.001));
    v = v * (vec3<f32>(1.0) + v / LUM_WHITE);
    return v / (vec3<f32>(1.0) + v);
}

// Luminance of an 81x81 grid of scene samples (PPReduceTo1DCS without full pixel reduction).
@fragment
fn fs_lum_sample(in: VsOut) -> @location(0) vec4<f32> {
    let dim = vec2<f32>(textureDimensions(tex_a));
    let cell = floor(in.pos.xy);
    let p = vec2<i32>(floor(cell / LUM_GRID * dim));
    let s = load_clamped(tex_a, p).rgb;
    return vec4<f32>(max(dot(s, LUM_VECTOR), 0.0), 0.0, 0.0, 1.0);
}

// Average of 3x3 texels (PPReduceTo0DCS).
@fragment
fn fs_lum_reduce(in: VsOut) -> @location(0) vec4<f32> {
    let base = vec2<i32>(floor(in.pos.xy)) * 3;
    var sum = 0.0;
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            sum += load_clamped(tex_a, base + vec2<i32>(x, y)).r;
        }
    }
    return vec4<f32>(sum / 9.0, 0.0, 0.0, 1.0);
}

// Eye adaptation: blend the previous luminance towards the new average (PPLumBlendCS).
@fragment
fn fs_lum_adapt(in: VsOut) -> @location(0) vec4<f32> {
    let t = max(textureLoad(tex_a, vec2<i32>(0), 0).r, 0.0);
    let c = max(textureLoad(tex_b, vec2<i32>(0), 0).r, 0.0);
    return vec4<f32>(c + (t - c) * post.params.x, 0.0, 0.0, 1.0);
}

fn gauss_weight(i: i32) -> f32 {
    // GetSampleWeights(3.0, 1.25): centre weight 1, the others times 1.25
    let rho = 3.0;
    let x = f32(i);
    let g = exp(-(x * x) / (2.0 * rho * rho)) / sqrt(2.0 * 3.14159265 * rho * rho);
    return select(1.25 * g, g, i == 0);
}

// Bright pass of an 1/8 size grid of the scene plus horizontal blur (PPBloomFilterBPHCS).
@fragment
fn fs_bloom_h(in: VsOut) -> @location(0) vec4<f32> {
    let lum = max(textureLoad(tex_b, vec2<i32>(0), 0).r, 0.75);
    let o = vec2<i32>(floor(in.pos.xy));
    var acc = vec3<f32>(0.0);
    for (var i = -7; i <= 7; i++) {
        let p = vec2<i32>(o.x + i, o.y) * 8 + vec2<i32>(4, 3);
        let c = max(load_clamped(tex_a, p).rgb - vec3<f32>(BRIGHT_THRESHOLD), vec3<f32>(0.0));
        acc += tone_map(c, lum) * gauss_weight(i);
    }
    return vec4<f32>(acc, 1.0);
}

// Vertical blur (PPBloomFilterVCS).
@fragment
fn fs_bloom_v(in: VsOut) -> @location(0) vec4<f32> {
    let o = vec2<i32>(floor(in.pos.xy));
    var acc = vec3<f32>(0.0);
    for (var i = -7; i <= 7; i++) {
        acc += load_clamped(tex_a, vec2<i32>(o.x, o.y + i)).rgb * gauss_weight(i);
    }
    return vec4<f32>(acc, 1.0);
}

// Tone mapping with the adapted luminance plus bloom (PPFinalPassPS); a plain copy without HDR.
@fragment
fn fs_final(in: VsOut) -> @location(0) vec4<f32> {
    let p = vec2<i32>(floor(in.pos.xy));
    var c = load_clamped(tex_a, p).rgb;
    let bloom = textureSampleLevel(tex_c, samp, in.uv, 0.0).rgb;
    if (post.params.y > 0.5) {
        let lum = min(max(textureLoad(tex_b, vec2<i32>(0), 0).r, 0.2), 10.0);
        c = tone_map(max(c, vec3<f32>(0.0)), lum);
        if (post.params.z > 0.5) {
            c += 0.6 * bloom;
        }
    }
    return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
