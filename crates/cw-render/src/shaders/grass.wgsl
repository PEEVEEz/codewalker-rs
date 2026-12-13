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

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
    @location(4) height: f32,
    @location(5) colour: vec4<f32>,
}

fn hash12(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(0.1031, 0.1030));
    q = q + dot(q, q.yx + 33.33);
    return fract((q.x + q.y) * q.x);
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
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
    return out;
}

// Deferred shading: the blades into the G-buffer with alpha to coverage (CodeWalker draws its
// instanced grass into the G-buffer with alpha to coverage too), lit by the light passes like
// every surface: the blade's vertex colour is its ambient occlusion (BasicPS Colour0), the
// instance colour and occlusion tint the albedo as in fs_main. The vertex normals view shows the
// blade normal.
@fragment
fn fs_gbuffer(in: VsOut, @builtin(front_facing) front: bool) -> GBufferOut {
    let d = textureSample(diffuse_tex, samp, in.uv);
    var base = d;
    if (g.params.z < 0.5) {
        base = vec4<f32>(0.35, 0.5, 0.2, 1.0);
    }
    let geo = normalize(in.normal);
    var n = geo;
    if (!front) {
        n = -n;
    }
    let ao = mix(0.55, 1.0, in.tint.a) * mix(0.75, 1.0, clamp(in.height, 0.0, 1.0));
    var rgb = base.rgb * mtl.tint.rgb * in.tint.rgb * ao;
    if (g.params.x > 1.5) {
        rgb = normals_colour(geo);
    }
    var o = gbuffer_out(rgb, n, n, in.colour, 0.0, 0.0, 0.0);
    // the coverage (the albedo alpha is not written, see gbuffer_coverage_targets)
    o.albedo.a = base.a * mtl.tint.a;
    return o;
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let d = textureSample(diffuse_tex, samp, in.uv);
    var base = d;
    if (g.params.z < 0.5) {
        base = vec4<f32>(0.35, 0.5, 0.2, 1.0);
    }
    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    let sun = g.sun_dir.xyz;
    // foliage is lit from both sides
    let ndl = abs(dot(n, sun)) * 0.55 + max(dot(n, sun), 0.0) * 0.45;
    let hemi = mix(g.ground.rgb, g.sky_zenith.rgb, 0.65) * g.params.w;
    let ao = mix(0.55, 1.0, in.tint.a) * mix(0.75, 1.0, clamp(in.height, 0.0, 1.0));
    let rgb = base.rgb * mtl.tint.rgb * in.tint.rgb * (hemi + g.sun_color.rgb * ndl * 0.8) * ao;
    // alpha to coverage gives soft cut-out edges
    return vec4<f32>(srgb_encode(rgb), base.a * mtl.tint.a);
}
