// Deferred shading (CodeWalker DeferredScene.cs, DirLightPS_MS.hlsl, LightVS.hlsl,
// LightPS_MS.hlsl, LightPS.hlsli). Needs common.wgsl prepended (group 0 = globals).
//
// The opaque surfaces are in a multisampled G-buffer (GBufferOut in common.wgsl, written by
// fs_gbuffer of mesh.wgsl / materials.wgsl). fs_dir lights every sample with the sun / moon,
// ambient and shadows (surface_light, the same function as the forward shaders) and fs_light adds
// each point / spot / capsule light with CodeWalker's `DeferredLight`. Both run once per pixel
// over the samples, writing the average to the covered samples (sample mask), so the resolve
// gives the same antialiased edges as forward rendering.

struct DeferredParams {
    // inverse view-projection of the camera relative space (world position - camera position)
    inv_view_proj_rel: mat4x4<f32>,
}

@group(1) @binding(0) var gb_albedo: texture_multisampled_2d<f32>;
@group(1) @binding(1) var gb_normal: texture_multisampled_2d<f32>;
@group(1) @binding(2) var gb_params: texture_multisampled_2d<f32>;
@group(1) @binding(3) var gb_depth: texture_depth_multisampled_2d;
@group(1) @binding(4) var<uniform> dp: DeferredParams;
// nearest and farthest depth of each pixel's drawn samples (fs_bounds; 0 = only sky)
@group(1) @binding(5) var gb_bounds: texture_2d<f32>;

// Standard sample positions (WebGPU / D3D) of 4x MSAA, in the pixel.
fn sample_offset(i: u32) -> vec2<f32> {
    switch (i) {
        case 0u: { return vec2<f32>(0.375, 0.125); }
        case 1u: { return vec2<f32>(0.875, 0.375); }
        case 2u: { return vec2<f32>(0.125, 0.625); }
        case 3u: { return vec2<f32>(0.625, 0.875); }
        default: { return vec2<f32>(0.5, 0.5); }
    }
}

// Position of sample `i` in its pixel.
fn sample_pos(i: u32, ns: u32) -> vec2<f32> {
    if (ns == 4u) {
        return sample_offset(i);
    }
    return vec2<f32>(0.5);
}

// Camera relative position at `o` in pixel `px` with depth `depth`.
fn rel_pos(px: vec2<i32>, o: vec2<f32>, depth: f32) -> vec3<f32> {
    let dim = vec2<f32>(textureDimensions(gb_depth));
    let uv = (vec2<f32>(px) + o) / dim;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let r = dp.inv_view_proj_rel * vec4<f32>(ndc, depth, 1.0);
    return r.xyz / r.w;
}

fn sample_count() -> u32 {
    return min(textureNumSamples(gb_depth), 4u);
}

// ---------------------------------------------------------------- directional light

struct FsOut {
    @location(0) colour: vec4<f32>,
    @builtin(sample_mask) mask: u32,
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(p * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

// The lit colour of one G-buffer sample, display encoded like the forward shaders' output.
fn dir_shade(px: vec2<i32>, o: vec2<f32>, depth: f32, a: vec4<f32>, nn: vec4<f32>, pr: vec4<f32>) -> vec3<f32> {
    var rgb = a.rgb;
    if (g.params.x < 0.5 || g.params.x > 1.5) {
        // lit (also the vertex normals view, CodeWalker lights its render modes); unlit shading
        // shows the albedo
        let rel = rel_pos(px, o, depth);
        let wp = g.camera_pos.xyz + rel;
        let n = oct_decode(nn.xy);
        let geo_n = oct_decode(vec2<f32>(nn.w, pr.w));
        let view = normalize(-rel);
        rgb = surface_light(a.rgb, n, geo_n, wp, view, vec4<f32>(pr.x, pr.y, 1.0, 1.0), pr.z, nn.z);
    }
    if (a.a > 0.5) {
        rgb = selected_tint(rgb);
    }
    return srgb_encode(rgb);
}

// CodeWalker DirLightPS_MS: every covered sample lit, the average written to them. The samples
// of one fragment (same G-buffer values: MSAA runs the surface shader once per pixel and
// triangle) are lit once, at the mean of their positions and depths (depth is affine in screen
// space, so for a fully covered pixel that is the pixel centre, where the forward shaders light).
@fragment
fn fs_dir(@builtin(position) pos: vec4<f32>) -> FsOut {
    let px = vec2<i32>(floor(pos.xy));
    let ns = sample_count();
    if (ns == 4u) {
        // the inside of a triangle (most pixels): all samples written by one fragment, lit once
        // at the pixel centre (the mean of the sample positions)
        let d = vec4<f32>(
            textureLoad(gb_depth, px, 0),
            textureLoad(gb_depth, px, 1),
            textureLoad(gb_depth, px, 2),
            textureLoad(gb_depth, px, 3),
        );
        if (all(d > vec4<f32>(0.0))) {
            let a = textureLoad(gb_albedo, px, 0);
            let nn = textureLoad(gb_normal, px, 0);
            if (all(textureLoad(gb_normal, px, 1) == nn) && all(textureLoad(gb_normal, px, 2) == nn)
                && all(textureLoad(gb_normal, px, 3) == nn) && all(textureLoad(gb_albedo, px, 1) == a)
                && all(textureLoad(gb_albedo, px, 2) == a) && all(textureLoad(gb_albedo, px, 3) == a)) {
                let pr = textureLoad(gb_params, px, 0);
                var out: FsOut;
                out.colour = vec4<f32>(dir_shade(px, vec2<f32>(0.5), dot(d, vec4<f32>(0.25)), a, nn, pr), 1.0);
                out.mask = 0xfu;
                return out;
            }
        }
    }
    // edges: the samples grouped by fragment
    var ka: array<vec4<f32>, 4>;
    var kn: array<vec4<f32>, 4>;
    var kp: array<vec4<f32>, 4>;
    var kd: array<f32, 4>;
    var ko: array<vec2<f32>, 4>;
    var kw: array<f32, 4>;
    var nk = 0u;
    var mask = 0u;
    var count = 0.0;
    for (var i = 0u; i < ns; i++) {
        let depth = textureLoad(gb_depth, px, i32(i));
        if (depth <= 0.0) {
            continue; // nothing drawn at this sample (sky)
        }
        let a = textureLoad(gb_albedo, px, i32(i));
        let nn = textureLoad(gb_normal, px, i32(i));
        let pr = textureLoad(gb_params, px, i32(i));
        var k = 0u;
        for (; k < nk; k++) {
            if (all(ka[k] == a) && all(kn[k] == nn) && all(kp[k] == pr)) {
                break;
            }
        }
        if (k == nk) {
            ka[k] = a;
            kn[k] = nn;
            kp[k] = pr;
            kd[k] = 0.0;
            ko[k] = vec2<f32>(0.0);
            kw[k] = 0.0;
            nk += 1u;
        }
        kd[k] += depth;
        ko[k] += sample_pos(i, ns);
        kw[k] += 1.0;
        mask |= 1u << i;
        count += 1.0;
    }
    if (mask == 0u) {
        discard;
    }
    var sum = vec3<f32>(0.0);
    for (var k = 0u; k < nk; k++) {
        sum += dir_shade(px, ko[k] / kw[k], kd[k] / kw[k], ka[k], kn[k], kp[k]) * kw[k];
    }
    var out: FsOut;
    out.colour = vec4<f32>(sum / count, 1.0);
    out.mask = mask;
    return out;
}

// ---------------------------------------------------------------- lights

// Nearest and farthest depth of the samples of each pixel (reverse Z: the farthest is 0 when a
// sample shows the sky), so the light shader can drop the pixels a light cannot reach, and light
// the inside of a surface, with one load instead of every sample's (single sampled target,
// drawn before the lighting pass when there are lights).
@fragment
fn fs_bounds(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(floor(pos.xy));
    var near = 0.0;
    var far = 2.0;
    for (var i = 0u; i < sample_count(); i++) {
        let d = textureLoad(gb_depth, px, i32(i));
        near = max(near, d);
        far = min(far, d);
    }
    return vec4<f32>(near, far, 0.0, 0.0);
}

struct LightIn {
    @builtin(vertex_index) vi: u32,
    @location(0) pos_falloff: vec4<f32>,  // xyz world position, w falloff (range)
    @location(1) colour: vec4<f32>,       // rgb colour including intensity
    @location(2) dir_exp: vec4<f32>,      // xyz direction, w falloff exponent
    @location(3) cone: vec4<f32>,         // x inner angle, y outer angle, z capsule extent, w type
}

struct LightOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) pos_falloff: vec4<f32>,
    @location(1) @interpolate(flat) colour: vec4<f32>,
    @location(2) @interpolate(flat) dir_exp: vec4<f32>,
    @location(3) @interpolate(flat) cone: vec4<f32>,
}

// Screen rectangle covering the light's bounds (the whole screen when the camera is near or
// inside them), instead of CodeWalker's light volume meshes.
@vertex
fn vs_light(in: LightIn) -> LightOut {
    let p = in.pos_falloff.xyz;
    let r = in.pos_falloff.w + abs(in.cone.z) * 0.5;
    var mn = vec2<f32>(-1.0);
    var mx = vec2<f32>(1.0);
    var lo = vec2<f32>(1e9);
    var hi = vec2<f32>(-1e9);
    var behind = false;
    // corners outside each half-space of the view volume (x >= -w, x <= w, y >= -w, y <= w,
    // w > 0): when all are outside one, the light cannot reach a visible surface
    var outc = vec4<u32>(0u);
    var out_w = 0u;
    for (var i = 0u; i < 8u; i++) {
        let s = vec3<f32>(f32(i & 1u), f32((i >> 1u) & 1u), f32((i >> 2u) & 1u)) * 2.0 - vec3<f32>(1.0);
        let c = g.view_proj * vec4<f32>(p + s * r, 1.0);
        outc += select(vec4<u32>(0u), vec4<u32>(1u), vec4<bool>((c.x < -c.w), (c.x > c.w), (c.y < -c.w), (c.y > c.w)));
        if (c.w <= 0.0) {
            out_w += 1u;
        }
        if (c.w <= 1e-4) {
            behind = true;
        } else {
            let q = c.xy / c.w;
            lo = min(lo, q);
            hi = max(hi, q);
        }
    }
    if (any(outc == vec4<u32>(8u)) || out_w == 8u) {
        mn = vec2<f32>(2.0);
        mx = vec2<f32>(2.0);
    } else if (distance(p, g.camera_pos.xyz) > r * 1.75 && !behind) {
        mn = max(lo, vec2<f32>(-1.0));
        mx = min(hi, vec2<f32>(1.0));
    }
    // two triangles
    let corner = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    var k = corner[0];
    switch (in.vi % 6u) {
        case 1u: { k = corner[1]; }
        case 2u: { k = corner[2]; }
        case 3u: { k = corner[3]; }
        case 4u: { k = corner[4]; }
        case 5u: { k = corner[5]; }
        default: {}
    }
    // depth of the far side of the bounds (the depth test skips the surfaces behind them): the
    // view direction is the last row of a perspective view-projection, and against the depth
    // row of an orthographic one (reverse Z)
    let row3 = vec3<f32>(g.view_proj[0].w, g.view_proj[1].w, g.view_proj[2].w);
    let row2 = vec3<f32>(g.view_proj[0].z, g.view_proj[1].z, g.view_proj[2].z);
    var z = 0.0;
    var fwd = vec3<f32>(0.0);
    if (dot(row3, row3) > 1e-12) {
        fwd = normalize(row3);
    } else if (dot(row2, row2) > 1e-20) {
        fwd = -normalize(row2);
    }
    let cf = g.view_proj * vec4<f32>(p + fwd * r, 1.0);
    if (cf.w > 1e-4 && any(fwd != vec3<f32>(0.0))) {
        z = clamp(cf.z / cf.w, 0.0, 1.0);
    }
    var out: LightOut;
    out.clip = vec4<f32>(mix(mn, mx, k), z, 1.0);
    out.pos_falloff = in.pos_falloff;
    out.colour = in.colour;
    out.dir_exp = in.dir_exp;
    out.cone = in.cone;
    return out;
}

fn attenuation(ldist: f32, falloff: f32, exponent: f32) -> f32 {
    let d = ldist / falloff;
    return clamp((1.0 - d) / (1.0 + d * d * exponent), 0.0, 1.0);
}

// Vector from the nearest point of the segment a..b to v, and its length.
fn segment_nearest(v: vec3<f32>, a: vec3<f32>, b: vec3<f32>) -> vec4<f32> {
    let ab = b - a;
    let av = v - a;
    if (dot(av, ab) <= 0.0) {
        return vec4<f32>(av, length(av));
    }
    let bv = v - b;
    if (dot(bv, ab) >= 0.0) {
        return vec4<f32>(bv, length(bv));
    }
    let t = dot(av, ab) / dot(ab, ab);
    let d = av - ab * t;
    return vec4<f32>(d, length(d));
}

// Light reaching the surface at `rel` (camera relative) with normal `n`, times the albedo.
fn light_shade(in: LightOut, rel: vec3<f32>, n: vec3<f32>, albedo: vec3<f32>) -> vec3<f32> {
    let falloff = in.pos_falloff.w;
    let kind = u32(in.cone.w + 0.5);
    var srpos = (in.pos_falloff.xyz - g.camera_pos.xyz) - rel; // light position relative to the surface
    var ldist = length(srpos);
    if (kind == 4u) {
        let ext = in.dir_exp.xyz * (in.cone.z * 0.5);
        let lsn = segment_nearest(srpos, ext, -ext);
        ldist = lsn.w;
        srpos = lsn.xyz;
    }
    if (ldist > falloff || ldist <= 0.0) {
        return vec3<f32>(0.0);
    }
    let ldir = srpos / ldist;
    var pclit = clamp(dot(ldir, n), 0.0, 1.0);
    var lamt = attenuation(ldist, falloff, in.dir_exp.w);
    if (kind == 2u) {
        let ang = acos(clamp(-dot(ldir, in.dir_exp.xyz), -1.0, 1.0));
        let iang = in.cone.x;
        let oang = in.cone.y;
        if (ang > oang) {
            return vec3<f32>(0.0);
        }
        lamt *= clamp(1.0 - (ang - iang) / max(oang - iang, 1e-4), 0.0, 1.0);
    }
    pclit *= lamt;
    if (pclit <= 0.0) {
        return vec3<f32>(0.0);
    }
    return in.colour.rgb * albedo * pclit;
}

// CodeWalker LightPS_MS: the light at every covered sample, the average added to them. Pixels
// the light cannot reach are dropped after one load of the depth bounds; a pixel whose samples are all
// at (nearly) one depth is lit once at its centre, others per surface (samples grouped like
// fs_dir).
@fragment
fn fs_light(in: LightOut) -> FsOut {
    let px = vec2<i32>(floor(in.clip.xy));
    let ns = sample_count();
    // nearest point of the view ray between the nearest and the farthest surface of the pixel
    // that the depth test lets through (not sky, not behind the light's bounds) to the light,
    // against its reach plus the size of the pixel there
    let bounds = textureLoad(gb_bounds, px, 0).xy;
    if (bounds.x <= 0.0 || bounds.x < in.clip.z) {
        discard;
    }
    let dfar = max(bounds.y, in.clip.z);
    let ra = rel_pos(px, vec2<f32>(0.5), bounds.x);
    let rb = rel_pos(px, vec2<f32>(0.5), dfar);
    let margin = distance(rel_pos(px, vec2<f32>(0.0), dfar), rb);
    let lc = in.pos_falloff.xyz - g.camera_pos.xyz;
    let ab = rb - ra;
    let t = clamp(dot(lc - ra, ab) / max(dot(ab, ab), 1e-12), 0.0, 1.0);
    if (distance(lc, ra + ab * t) > in.pos_falloff.w + abs(in.cone.z) * 0.5 + margin) {
        discard;
    }
    if (bounds.y > 0.0 && bounds.y >= in.clip.z && bounds.x - bounds.y <= bounds.x * 0.002) {
        // one surface under the whole pixel: lit once at the pixel centre (its depth is the mean
        // of the samples', about the middle of the bounds)
        let rel = rel_pos(px, vec2<f32>(0.5), (bounds.x + bounds.y) * 0.5);
        let n = oct_decode(textureLoad(gb_normal, px, 0).xy);
        let a = srgb_encode(textureLoad(gb_albedo, px, 0).rgb);
        let c = light_shade(in, rel, n, a);
        if (all(c <= vec3<f32>(0.0))) {
            discard;
        }
        var out: FsOut;
        out.colour = vec4<f32>(c, 1.0);
        out.mask = 0xfu;
        return out;
    }
    // edges: the samples the light can reach (not sky, and not behind the light's bounds, which
    // fail the depth test), grouped by surface
    var kn: array<vec4<f32>, 4>;
    var ka: array<vec4<f32>, 4>;
    var kd: array<f32, 4>;
    var ko: array<vec2<f32>, 4>;
    var kw: array<f32, 4>;
    var nk = 0u;
    var mask = 0u;
    var count = 0.0;
    var d0 = 0.0;
    for (var i = 0u; i < ns; i++) {
        let depth = textureLoad(gb_depth, px, i32(i));
        if (depth <= 0.0 || depth < in.clip.z) {
            continue;
        }
        var k = 0u;
        if (nk == 0u) {
            d0 = depth;
            kn[0] = textureLoad(gb_normal, px, i32(i));
            ka[0] = textureLoad(gb_albedo, px, i32(i));
            kd[0] = 0.0;
            ko[0] = vec2<f32>(0.0);
            kw[0] = 0.0;
            nk = 1u;
        } else if (abs(depth - d0) > d0 * 0.002) {
            let nn = textureLoad(gb_normal, px, i32(i));
            let a = textureLoad(gb_albedo, px, i32(i));
            for (; k < nk; k++) {
                if (all(kn[k] == nn) && all(ka[k] == a)) {
                    break;
                }
            }
            if (k == nk) {
                kn[k] = nn;
                ka[k] = a;
                kd[k] = 0.0;
                ko[k] = vec2<f32>(0.0);
                kw[k] = 0.0;
                nk += 1u;
            }
        }
        kd[k] += depth;
        ko[k] += sample_pos(i, ns);
        kw[k] += 1.0;
        mask |= 1u << i;
        count += 1.0;
    }
    var sum = vec3<f32>(0.0);
    for (var k = 0u; k < nk; k++) {
        let rel = rel_pos(px, ko[k] / kw[k], kd[k] / kw[k]);
        // the albedo as the forward shaders output it (display encoded)
        sum += light_shade(in, rel, oct_decode(kn[k].xy), srgb_encode(ka[k].rgb)) * kw[k];
    }
    if (all(sum <= vec3<f32>(0.0))) {
        discard;
    }
    var out: FsOut;
    out.colour = vec4<f32>(sum / count, 1.0);
    out.mask = mask;
    return out;
}
