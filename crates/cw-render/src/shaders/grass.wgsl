// Instanced grass: the batch's archetype drawable drawn once per instance.
// Needs common.wgsl + fx_common.wgsl prepended.
//
// group 1: regular mesh material of the grass drawable (diffuse etc.)
// group 2: fx globals

struct Material {
    tint: vec4<f32>,
    params: vec4<f32>,
}

@group(1) @binding(0) var<uniform> mtl: Material;
@group(1) @binding(1) var diffuse_tex: texture_2d<f32>;
@group(1) @binding(2) var normal_tex: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;
@group(2) @binding(0) var<uniform> fxg: FxGlobals;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) colour: vec4<f32>,
    // instance
    @location(4) ipos: vec3<f32>,
    @location(5) iscale: f32,
    @location(6) icolour: vec4<f32>,   // rgb tint, a: ambient occlusion
    @location(7) inormal: vec4<f32>,   // snorm xyz (terrain normal)
    @location(8) ifade: vec2<f32>,     // fade start / end distance
}

// The render modes also read the blade's extra streams (tangent, colour 1, texture coordinates
// 1 and 2, the vertex buffer of render_modes.rs) in a third vertex buffer.
struct VsInRm {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) colour: vec4<f32>,
    @location(4) ipos: vec3<f32>,
    @location(5) iscale: f32,
    @location(6) icolour: vec4<f32>,
    @location(7) inormal: vec4<f32>,
    @location(8) ifade: vec2<f32>,
    @location(10) tangent: vec4<f32>,
    @location(11) colour1: vec4<f32>,
    @location(12) uv1: vec2<f32>,
    @location(13) uv2: vec2<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
    @location(4) height: f32,
    @location(5) colour: vec4<f32>,
    // render modes (zero in the regular vertex shader)
    @location(6) tangent: vec3<f32>,
    @location(7) colour1: vec4<f32>,
    @location(8) uv1: vec2<f32>,
    @location(9) uv2: vec2<f32>,
}

fn hash12(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(0.1031, 0.1030));
    q = q + dot(q, q.yx + 33.33);
    return fract((q.x + q.y) * q.x);
}

struct Blade {
    pos: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    colour: vec4<f32>,
    ipos: vec3<f32>,
    iscale: f32,
    icolour: vec4<f32>,
    inormal: vec4<f32>,
    ifade: vec2<f32>,
}

fn place(in: Blade) -> VsOut {
    let d = distance(g.camera_pos.xyz, in.ipos);
    let fade = 1.0 - smoothstep(in.ifade.x, max(in.ifade.y, in.ifade.x + 1.0), d);
    let s = in.iscale * fade;

    var up = normalize(in.inormal.xyz);
    if (!(abs(up.z) > 1e-3 || abs(up.x) > 1e-3 || abs(up.y) > 1e-3)) {
        up = vec3<f32>(0.0, 0.0, 1.0);
    }
    let yaw = hash12(in.ipos.xy) * 6.2831853;
    var right = cross(vec3<f32>(0.0, 1.0, 0.0), up);
    if (dot(right, right) < 1e-4) {
        right = vec3<f32>(1.0, 0.0, 0.0);
    }
    right = normalize(right);
    let fwd = cross(up, right);
    let r2 = right * cos(yaw) + fwd * sin(yaw);
    let f2 = cross(up, r2);

    // wind sway grows with the height above the root
    let t = fxg.time.x;
    let h = clamp(in.pos.z, 0.0, 3.0);
    let sway_phase = t * 1.9 + in.ipos.x * 0.37 + in.ipos.y * 0.23;
    let sway = vec3<f32>(sin(sway_phase), cos(sway_phase * 0.83), 0.0)
        * (0.04 + 0.03 * length(fxg.time.zw)) * h * h * fxg.params.y * s;

    let local = vec3<f32>(in.pos.x, in.pos.y, in.pos.z);
    let wp = in.ipos + (r2 * local.x + f2 * local.y + up * local.z) * s + sway;
    let n = normalize(r2 * in.normal.x + f2 * in.normal.y + up * in.normal.z);

    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(wp, 1.0);
    out.world_pos = wp;
    out.normal = n;
    out.uv = in.uv;
    out.tint = in.icolour;
    out.height = h;
    out.colour = in.colour;
    out.tangent = vec3<f32>(0.0);
    out.colour1 = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.uv1 = vec2<f32>(0.0);
    out.uv2 = vec2<f32>(0.0);
    return out;
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    return place(Blade(in.pos, in.normal, in.uv, in.colour, in.ipos, in.iscale, in.icolour, in.inormal, in.ifade));
}

@vertex
fn vs_rm(in: VsInRm) -> VsOut {
    var out = place(Blade(in.pos, in.normal, in.uv, in.colour, in.ipos, in.iscale, in.icolour, in.inormal, in.ifade));
    out.tangent = in.tangent.xyz;
    out.colour1 = in.colour1;
    out.uv1 = in.uv1;
    out.uv2 = in.uv2;
    return out;
}

// The grass blade surface: its albedo, coverage and normals, with CodeWalker's render modes
// (BasicPS with the instanced grass pass: DecalMode and AlphaScale 7). fxg.mode: x 0 = regular
// shading, otherwise 1 + kind (0 single texture, 1 tangents, 2 vertex colour, 3 texture
// coordinates), y colour / texture coordinate index, z texture sampler, w the single texture's
// texture coordinate set.
struct GSurface {
    rgb: vec3<f32>,
    // alpha to coverage: `saturate(c.a * AlphaScale)`, times the vertex colour alpha (IsDecal 1)
    alpha: f32,
    // facing normal
    n: vec3<f32>,
    // a render mode (lit like the other meshes) instead of the foliage look
    mode: bool,
}

fn grass_surface(in: VsOut, front: bool) -> GSurface {
    // all sampling in uniform control flow
    let kind = i32(fxg.mode.x + 0.5) - 1;
    let index = i32(fxg.mode.y + 0.5);
    let coord = i32(fxg.mode.w + 0.5);
    let uv_sel = select(select(in.uv, in.uv1, coord == 2), in.uv2, coord == 3);
    let d = textureSample(diffuse_tex, samp, in.uv);
    let sd = textureSample(diffuse_tex, samp, uv_sel);
    let sn = textureSample(normal_tex, samp, uv_sel);

    let geo = normalize(in.normal);
    var s: GSurface;
    s.n = select(-geo, geo, front);
    s.mode = kind >= 0;
    var base = d;
    if (g.params.z < 0.5) {
        base = vec4<f32>(0.35, 0.5, 0.2, 1.0);
    }
    var a = base.a * mtl.tint.a;
    if (kind < 0) {
        let ao = mix(0.55, 1.0, in.tint.a) * mix(0.75, 1.0, clamp(in.height, 0.0, 1.0));
        s.rgb = base.rgb * mtl.tint.rgb * in.tint.rgb * ao;
    } else if (kind == 0) {
        // single texture: the texture of the chosen sampler (the others are grey), tinted by the
        // instance colour (BasicPS EnableTint 1)
        var c = vec4<f32>(0.5, 0.5, 0.5, 1.0);
        switch i32(fxg.mode.z + 0.5) {
            case 0: { c = sd; }
            case 2: { c = sn; }
            default: {}
        }
        s.rgb = c.rgb * in.tint.rgb;
        a = c.a;
    } else {
        a = 1.0;
        if (kind == 1) {
            s.rgb = vec3<f32>(0.5);
            if (dot(in.tangent, in.tangent) > 1e-12) {
                s.rgb = normalize(in.tangent) * 0.5 + vec3<f32>(0.5);
            }
        } else if (kind == 2) {
            s.rgb = select(in.colour.rgb, in.colour1.rgb, index == 2);
        } else {
            var uv = in.uv;
            if (index == 2) {
                uv = in.uv1;
            } else if (index == 3) {
                uv = in.uv2;
            }
            s.rgb = vec3<f32>(uv, 0.0);
        }
    }
    if (g.params.x > 1.5) {
        // the vertex normals view
        s.rgb = normals_colour(geo);
    }
    // AlphaScale 7 (the instanced grass alpha scale), and IsDecal 1: the vertex colour alpha
    s.alpha = clamp(a * 7.0, 0.0, 1.0) * in.colour.a;
    return s;
}

// Deferred shading: the blades into the G-buffer with alpha to coverage (CodeWalker draws its
// instanced grass into the G-buffer with alpha to coverage too), lit by the light passes like
// every surface: the blade's vertex colour is its ambient occlusion (BasicPS Colour0), the
// instance colour and occlusion tint the albedo as in fs_main. The render modes and the vertex
// normals view show their colours.
@fragment
fn fs_gbuffer(in: VsOut, @builtin(front_facing) front: bool) -> GBufferOut {
    let s = grass_surface(in, front);
    var o = gbuffer_out(s.rgb, s.n, s.n, in.colour, 0.0, 0.0, 0.0);
    // the coverage (the albedo alpha is not written, see gbuffer_coverage_targets)
    o.albedo.a = s.alpha;
    return o;
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let s = grass_surface(in, front);
    var rgb = s.rgb;
    if (s.mode || g.params.x > 1.5) {
        // render modes and the vertex normals view: lit like the other meshes (unlit: the colour)
        if (g.params.x < 0.5 || g.params.x > 1.5) {
            let view = normalize(g.camera_pos.xyz - in.world_pos);
            rgb = surface_light(s.rgb, s.n, s.n, in.world_pos, view, in.colour, 0.0, 0.0);
        }
    } else if (g.params.x < 0.5) {
        let sun = g.sun_dir.xyz;
        // foliage is lit from both sides
        let ndl = abs(dot(s.n, sun)) * 0.55 + max(dot(s.n, sun), 0.0) * 0.45;
        let hemi = mix(g.ground.rgb, g.sky_zenith.rgb, 0.65) * g.params.w;
        rgb = s.rgb * (hemi + g.sun_color.rgb * ndl * 0.8);
    }
    // alpha to coverage gives soft cut-out edges
    return vec4<f32>(srgb_encode(rgb), s.alpha);
}
