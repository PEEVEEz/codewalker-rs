// Shared by all shaders: per-view globals (bind group 0) and colour helpers.
// Colours handled in linear space; the offscreen target is Rgba8Unorm, so results are sRGB encoded
// manually before output (egui displays the texture as-is).

struct Globals {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    sun_dir: vec4<f32>,      // xyz: direction towards the sun (unit)
    sun_color: vec4<f32>,    // rgb linear, a unused
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    ground: vec4<f32>,
    params: vec4<f32>,       // x: shading (0 lit, 1 unlit, 2 normals), y: vertex colours, z: textured, w: ambient scale
    grid: vec4<f32>,         // x: plane z, y: opacity, z: HDR target (values above 1 kept)
    // ambient light split like CodeWalker's GlobalLighting (rgb linear): natural up / down,
    // artificial up / down, and the directional light's own ambient
    amb_nat_up: vec4<f32>,
    amb_nat_down: vec4<f32>,
    amb_art_up: vec4<f32>,
    amb_art_down: vec4<f32>,
    amb_dir: vec4<f32>,
}

@group(0) @binding(0) var<uniform> g: Globals;

// Cascaded shadow map of the directional light (shadows.rs, CodeWalker Shadowmap.hlsli).
struct CsmParams {
    cascades: array<mat4x4<f32>, 8>, // world -> (u, v, depth)
    texel: array<vec4<f32>, 8>,      // x: world units per texel, y: interval far, z: depth bias
    params: vec4<f32>,               // x: cascade count (0 = off), y: 1 / size, z: max distance, w: blend band
    params2: vec4<f32>,              // z: border padding min, w: border padding max
}

@group(0) @binding(1) var csm_map: texture_depth_2d_array;
@group(0) @binding(2) var csm_samp: sampler_comparison;
@group(0) @binding(3) var<uniform> csm: CsmParams;

fn csm_pcf(uv: vec2<f32>, depth: f32, layer: i32) -> f32 {
    let ts = csm.params.y;
    var lit = 0.0;
    for (var x = -1; x <= 1; x++) {
        for (var y = -1; y <= 1; y++) {
            let o = vec2<f32>(f32(x), f32(y)) * ts;
            lit += textureSampleCompareLevel(csm_map, csm_samp, uv + o, layer, depth);
        }
    }
    return lit / 9.0;
}

fn csm_lookup(p: vec3<f32>, n: vec3<f32>, i: i32) -> f32 {
    // normal offset of about a texel against acne
    let q = csm.cascades[i] * vec4<f32>(p + n * csm.texel[i].x * 1.5, 1.0);
    return csm_pcf(q.xy, q.z - csm.texel[i].z, i);
}

// Fraction of the directional light reaching `p` (1 = lit). `n` is the surface normal.
fn csm_shadow(p: vec3<f32>, n: vec3<f32>) -> f32 {
    let count = i32(csm.params.x);
    if (count <= 0 || distance(p, g.camera_pos.xyz) > csm.params.z) {
        return 1.0;
    }
    var found = -1;
    var tc = vec3<f32>(0.0);
    for (var i = 0; i < count; i++) {
        let c = (csm.cascades[i] * vec4<f32>(p, 1.0)).xyz;
        if (min(c.x, c.y) > csm.params2.z && max(c.x, c.y) < csm.params2.w) {
            found = i;
            tc = c;
            break;
        }
    }
    if (found < 0 || tc.z >= 1.0) {
        return 1.0;
    }
    var lit = csm_lookup(p, n, found);
    let band = min(min(tc.x, tc.y), min(1.0 - tc.x, 1.0 - tc.y));
    let bb = csm.params.w;
    if (found + 1 < count && band < bb) {
        let lit2 = csm_lookup(p, n, found + 1);
        lit = mix(lit2, lit, band / bb);
    }
    return lit;
}

// Ambient light of a surface (CodeWalker Common.hlsli GlobalLighting / AmbientLight): vertex
// colour 0 is not a surface colour but baked occlusion, red scaling the natural ambient and green
// the artificial ambient; the directional light's ambient is not scaled. With the vertex colours
// option off the colour counts as white.
fn ambient_light(nz: f32, vc0: vec4<f32>) -> vec3<f32> {
    var vc = vec2<f32>(1.0, 1.0);
    if (g.params.y > 0.5) {
        vc = vec2<f32>(vc0.r, clamp(vc0.g, 0.0, 1.0));
    }
    let t = nz * 0.5 + 0.5;
    let nat = mix(g.amb_nat_down.rgb, g.amb_nat_up.rgb, t);
    let art = mix(g.amb_art_down.rgb, g.amb_art_up.rgb, t);
    return (g.amb_dir.rgb + nat * vc.x + art * vc.y) * g.params.w;
}

// Sun / moon, ambient, fill, specular and emissive light of a lit surface (CodeWalker's
// FullLighting + BasicPS specular). Shared by the forward shaders and the deferred directional
// light pass (deferred.wgsl), so both give the same colour. `n`: shading normal; `geo_n`: the
// interpolated vertex normal (shadow normal offset); `view`: unit vector from the surface to the
// camera; `vc0`: vertex colour 0 (ambient occlusion, see ambient_light); `spec`: specular
// intensity (0 = none); `emissive`: emissive multiplier of the albedo.
fn surface_light(base: vec3<f32>, n: vec3<f32>, geo_n: vec3<f32>, wp: vec3<f32>, view: vec3<f32>, vc0: vec4<f32>, spec: f32, emissive: f32) -> vec3<f32> {
    let sun = g.sun_dir.xyz;
    var ndl = max(dot(n, sun), 0.0);
    if (ndl > 0.0) {
        // (no shadow lookups where the sun does not reach anyway)
        ndl *= csm_shadow(wp, geo_n);
    }
    let hemi = ambient_light(n.z, vc0);
    let fill = max(dot(n, -vec3<f32>(sun.x, sun.y, 0.0)), 0.0) * 0.08;
    var rgb = base * (hemi + g.sun_color.rgb * ndl + vec3<f32>(fill));
    if (spec > 0.0) {
        // BasicPS: exp(refl . light * 10) lobe scaled by the spec map
        let refl = reflect(-view, n);
        let specb = clamp(dot(refl, sun), 0.0, 1.0);
        let specp = max(exp(specb * 10.0) - 1.0, 0.0);
        rgb = rgb + g.sun_color.rgb * 0.00006 * specp * spec * ndl;
    }
    if (emissive != 0.0) {
        rgb = rgb + base * emissive;
    }
    return rgb;
}

// The selection highlight of the lit colour.
fn selected_tint(rgb: vec3<f32>) -> vec3<f32> {
    return mix(rgb, vec3<f32>(1.0, 0.55, 0.1), 0.35) + vec3<f32>(0.08, 0.03, 0.0);
}

// Octahedral encoding of a unit vector (G-buffer normals).
fn oct_encode(v: vec3<f32>) -> vec2<f32> {
    let p = v.xy / max(abs(v.x) + abs(v.y) + abs(v.z), 1e-20);
    if (v.z >= 0.0) {
        return p;
    }
    let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return (vec2<f32>(1.0) - abs(p.yx)) * s;
}

fn oct_decode(e: vec2<f32>) -> vec3<f32> {
    var v = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
    let t = max(-v.z, 0.0);
    v.x = v.x + select(t, -t, v.x >= 0.0);
    v.y = v.y + select(t, -t, v.y >= 0.0);
    return normalize(v);
}

// Deferred shading G-buffer (deferred.rs): what the directional light pass needs to light a
// surface exactly like the forward shaders.
//
// Like CodeWalker's G-buffer the alpha channel of every target is the blend weight of the
// surfaces blended into it (decals, alpha / glass, water: CodeWalker's BasicPS_Deferred /
// WaterPS_Deferred outputs with its alpha blend state, the stored alpha kept). The opaque
// surfaces (no blending) store data there instead, which the blended surfaces leave alone: the
// selection flag and the interpolated vertex normal (shadow lookup offset only).
struct GBufferOut {
    // rgb: linear albedo (sRGB target), a: selected
    @location(0) albedo: vec4<f32>,
    // xy: shading normal (octahedral), z: emissive multiplier, w: vertex normal x (octahedral)
    @location(1) normal: vec4<f32>,
    // x: vertex colour 0 red (natural ambient), y: green (artificial ambient), z: specular
    // intensity, w: vertex normal y (octahedral)
    @location(2) params: vec4<f32>,
}

// An opaque surface (pipelines without blending).
fn gbuffer_out(base: vec3<f32>, n: vec3<f32>, geo_n: vec3<f32>, vc0: vec4<f32>, spec: f32, emissive: f32, selected: f32) -> GBufferOut {
    var o: GBufferOut;
    let g2 = oct_encode(geo_n);
    o.albedo = vec4<f32>(clamp(base, vec3<f32>(0.0), vec3<f32>(1.0)), select(0.0, 1.0, selected > 0.5));
    o.normal = vec4<f32>(oct_encode(n), emissive, g2.x);
    o.params = vec4<f32>(vc0.r, vc0.g, spec, g2.y);
    return o;
}

// A surface blended over the G-buffer with weight `alpha` (pipelines with gbuffer_blend_targets:
// colour channels blended, alpha channels kept).
//
// The selection flag of the surface below is kept (the alpha channels are not written), so a
// selected blended mesh shows its highlight in the albedo it blends in: the tint of the forward
// shaders applied to the albedo.
fn gbuffer_blend(base: vec3<f32>, n: vec3<f32>, vc0: vec4<f32>, spec: f32, emissive: f32, alpha: f32, selected: f32) -> GBufferOut {
    var o: GBufferOut;
    let a = clamp(alpha, 0.0, 1.0);
    var rgb = base;
    if (selected > 0.5) {
        rgb = selected_tint(rgb);
    }
    o.albedo = vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), a);
    o.normal = vec4<f32>(oct_encode(n), emissive, a);
    o.params = vec4<f32>(vc0.r, vc0.g, spec, a);
    return o;
}

// CodeWalker's vertex normals render mode (Shading::Normals) in the G-buffer: the vertex normal
// as the colour, lit like any surface by the deferred light passes (BasicPS_Deferred
// RenderMode 1: no normal map, no specular).
fn normals_colour(geo_n: vec3<f32>) -> vec3<f32> {
    return geo_n * 0.5 + vec3<f32>(0.5);
}

fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    // HDR target: keep values above 1 for the tone mapping pass (post.rs)
    let x = select(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), max(c, vec3<f32>(0.0)), g.grid.z > 0.5);
    let lo = x * 12.92;
    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

fn view_ray_dir_unproject(ndc: vec2<f32>) -> vec3<f32> {
    // Reverse-Z infinite projection: z = 1 is the near plane.
    let p = g.inv_view_proj * vec4<f32>(ndc.x, ndc.y, 1.0, 1.0);
    return normalize(p.xyz / p.w - g.camera_pos.xyz);
}

// View ray of a pixel from the rotation part of the view-projection matrix (the x, y and w rows of
// columns 0..2). Unprojecting the near plane and subtracting the camera position loses precision
// far from the world origin (directions snap to blocks of pixels), so it is only the orthographic
// fallback.
fn view_ray_dir(ndc: vec2<f32>) -> vec3<f32> {
    let m = g.view_proj;
    let a = vec3<f32>(m[0][0], m[0][1], m[0][3]);
    let b = vec3<f32>(m[1][0], m[1][1], m[1][3]);
    let c = vec3<f32>(m[2][0], m[2][1], m[2][3]);
    let bc = cross(b, c);
    let det = dot(a, bc);
    if (abs(det) < 1e-12) {
        return view_ray_dir_unproject(ndc);
    }
    let r = vec3<f32>(ndc, 1.0);
    return normalize(vec3<f32>(dot(r, bc), dot(r, cross(c, a)), dot(r, cross(a, b))) / det);
}
