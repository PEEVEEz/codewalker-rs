// Water inside drawables (`water_*` shaders): CodeWalker's WaterVS_PNCT + WaterPS applied to a mesh.
// Appended to common.wgsl + water.wgsl (group 1 = WaterGlobals, waterbump, waterbump2, waterfog).
//
// group 2: the regular mesh material (tint, diffuse = DiffuseSampler, normal = BumpSampler)
// group 3: per mesh water data (geometry vars, FoamSampler, FlowSampler, sampler)
// vertex stream: the regular mesh vertex + instance layout (locations 0..9)

struct GMaterial {
    tint: vec4<f32>,
    params: vec4<f32>,
}

struct GeomVars {
    // x: diffuse used, y: bump texture used, z: foam texture used, w: flow texture used
    flags: vec4<u32>,
    // x: ShaderMode (0 surface, 1 river foam / water decal, 2 terrain foam)
    mode: vec4<u32>,
    // x: RippleSpeed, y: RippleScale, z: RippleBumpiness
    ripple: vec4<f32>,
    // WaveOffset, WaterHeight, WaveMovement, HeightOpacity (terrain foam)
    wave: vec4<f32>,
}

@group(2) @binding(0) var<uniform> gmtl: GMaterial;
@group(2) @binding(1) var g_diffuse: texture_2d<f32>;
@group(2) @binding(2) var g_normal: texture_2d<f32>;
@group(2) @binding(3) var g_samp: sampler;

@group(3) @binding(0) var<uniform> gv: GeomVars;
@group(3) @binding(1) var g_foam: texture_2d<f32>;
@group(3) @binding(2) var g_flow: texture_2d<f32>;
@group(3) @binding(3) var g_samp2: sampler;

struct GIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) colour: vec4<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
    @location(8) tint: vec4<f32>,
    @location(9) flags: vec4<f32>, // x: selected
}

struct GOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) colour: vec4<f32>,
    @location(4) flow: vec4<f32>,
    @location(5) selected: f32,
}

@vertex
fn vs_geom(in: GIn) -> GOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    let c0 = in.m0.xyz;
    let c1 = in.m1.xyz;
    let c2 = in.m2.xyz;
    let n = cross(c1, c2) * in.normal.x + cross(c2, c0) * in.normal.y + cross(c0, c1) * in.normal.z;
    var out: GOut;
    out.clip = g.view_proj * wp;
    out.world_pos = wp.xyz;
    out.normal = n;
    // WaterVS.hlsli GetWaterTexcoords: river foam scrolls with the scaled time
    var uv = in.uv;
    if (gv.mode.x == 1u) {
        uv = uv + vec2<f32>(wg.flags.z * 0.1 * gv.ripple.x, 0.0);
    }
    out.uv = uv;
    out.colour = in.colour;
    // GetWaterFlow: (vertex green, 0, flow xy); no flow texture: (0.02, 0.03)
    var f = vec4<f32>(in.colour.g, 0.0, 0.02, 0.03);
    if (gv.flags.w == 1u) {
        let fv = textureSampleLevel(g_flow, g_samp2, in.uv, 0.0);
        f = vec4<f32>(in.colour.g, 0.0, fv.x * 2.0 - 1.0, fv.y * 2.0 - 1.0);
    }
    out.flow = f;
    out.selected = in.flags.x;
    return out;
}

fn g_perturb(n: vec3<f32>, p: vec3<f32>, uv: vec2<f32>, tn: vec3<f32>) -> vec3<f32> {
    let dp1 = dpdx(p);
    let dp2 = dpdy(p);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    if (dot(t, t) < 1e-20 && dot(b, b) < 1e-20) {
        return n;
    }
    let invmax = inverseSqrt(max(dot(t, t), dot(b, b)));
    return normalize(t * invmax * tn.x + b * invmax * tn.y + n * tn.z);
}

// Colour, alpha and normal of a drawable water fragment (WaterPS without the lighting).
struct GeomSurface {
    c: vec4<f32>,
    norm: vec3<f32>,
    alpha: f32,
}

fn geom_surface(in: GOut) -> GeomSurface {
    // all texture reads happen in uniform control flow
    let fogtc0 = clamp((in.world_pos.xy - wg.fog.xy) * wg.fog.zw, vec2<f32>(0.0), vec2<f32>(1.0));
    let fog = textureSample(water_fog, water_samp, vec2<f32>(fogtc0.x, 1.0 - fogtc0.y));
    let dif = textureSample(g_diffuse, g_samp, in.uv);
    let nmv = textureSample(g_normal, g_samp, in.uv);
    let foam = textureSample(g_foam, g_samp2, in.uv);

    let foam_on = gv.flags.z == 1u;
    var c = vec4<f32>(pow(wg.colour.rgb, vec3<f32>(2.2)), wg.colour.w);
    if (!foam_on && wg.flags.y > 0.5) {
        c = vec4<f32>(fog.rgb, 0.9);
    }

    var norm = normalize(in.normal);
    if (!foam_on && wg.flags.x > 0.5) {
        norm = ripple_normal_p(in.world_pos, in.colour.r, norm, in.flow.zw,
                               gv.ripple.x, gv.ripple.y, gv.ripple.z);
    }

    if (gv.flags.x == 1u) {
        c = vec4<f32>(dif.rgb, c.a);
    } else if (foam_on) {
        c = foam;
    }

    if (gv.flags.y == 1u) {
        // BumpSampler normal map, bumpiness 0.5 (WaterPS.hlsl)
        let txy = (nmv.xy * 2.0 - vec2<f32>(1.0)) * 0.5;
        let tn = vec3<f32>(txy, sqrt(max(1.0 - dot(txy, txy), 0.0)));
        norm = g_perturb(norm, in.world_pos, in.uv, tn);
    }

    var alpha = c.a;
    if (gv.mode.x == 1u) {
        alpha = alpha * in.colour.g;
    } else if (gv.mode.x == 2u) {
        alpha = alpha * c.r * in.colour.r;
    }
    var s: GeomSurface;
    s.c = c;
    s.norm = norm;
    s.alpha = alpha;
    return s;
}

// Deferred shading (CodeWalker WaterPS_Deferred): blended into the G-buffer like the water quads
// (fs_gbuffer of water.wgsl).
@fragment
fn fs_geom_gbuffer(in: GOut) -> GBufferOut {
    let s = geom_surface(in);
    var rgb = s.c.rgb;
    if (g.params.x > 1.5) {
        rgb = s.norm * 0.5 + vec3<f32>(0.5);
    }
    return gbuffer_blend(rgb, s.norm, vec4<f32>(1.0, 0.0, 0.0, 1.0), sqrt(10.0 * wg.ripple.w), 0.0, s.alpha, in.selected);
}

@fragment
fn fs_geom(in: GOut) -> @location(0) vec4<f32> {
    let s = geom_surface(in);
    let c = s.c;
    let norm = s.norm;
    let alpha = s.alpha;
    let incident = normalize(in.world_pos - g.camera_pos.xyz);
    let refl = normalize(reflect(incident, norm));
    let light_dir = g.sun_dir.xyz;
    let specb = clamp(dot(refl, light_dir), 0.0, 1.0);
    let specp = max(exp(specb * 10.0) - 1.0, 0.0);
    let spec = g.sun_color.rgb * (0.00006 * specp * wg.ripple.w);

    // FullLighting without vertex colour ambient: ambient + light * N.L * shadow
    var lf = clamp(dot(norm, light_dir), 0.0, 1.0);
    let shadow = csm_shadow(in.world_pos, normalize(in.normal));
    lf = lf * shadow;
    var amb = wg.amb.rgb;
    if (wg.amb.w < 0.5) {
        amb = mix(g.ground.rgb, g.sky_zenith.rgb, 0.5) * g.params.w;
    }
    var lit = clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * (amb + g.sun_color.rgb * lf) + spec * shadow;
    if (in.selected > 0.5) {
        lit = mix(lit, vec3<f32>(1.0, 0.55, 0.1), 0.35) + vec3<f32>(0.08, 0.03, 0.0);
    }
    return vec4<f32>(srgb_encode(lit), clamp(alpha, 0.0, 1.0));
}
