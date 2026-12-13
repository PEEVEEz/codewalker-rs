// Water quads as CodeWalker's WaterVS_PCT / WaterPS draw them. Needs common.wgsl prepended.
// Ripple normal from two scrolling lookups of waterbump / waterbump2, colour from the waterfog
// texture over the map, directional light + shadow + specular. No reflection.

struct WaterGlobals {
    flow: vec4<f32>,    // gFlowParams
    fog: vec4<f32>,     // xy: base location, zw: inverse size
    ripple: vec4<f32>,  // x RippleSpeed, y RippleScale, z RippleBumpiness, w SpecularIntensity
    flags: vec4<f32>,   // x: bump textures ready, y: fog texture ready
    // render mode: x 0 = regular shading, else 1 + kind (0 single texture, 1 tangents,
    // 2 vertex colour, 3 texture coordinates)
    mode: vec4<f32>,
    amb: vec4<f32>,     // rgb light ambient (linear), w: 1 when set
    colour: vec4<f32>,  // rgb default colour (display space), w default alpha
}

@group(1) @binding(0) var<uniform> wg: WaterGlobals;
@group(1) @binding(1) var water_bump: texture_2d<f32>;
@group(1) @binding(2) var water_bump2: texture_2d<f32>;
@group(1) @binding(3) var water_fog: texture_2d<f32>;
@group(1) @binding(4) var water_samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) value: f32,   // vertex colour a / 255 (Colour0.r)
    @location(2) uv: vec2<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) value: f32,
    @location(2) uv: vec2<f32>,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(in.pos, 1.0);
    out.world_pos = in.pos;
    out.value = in.value;
    out.uv = in.uv;
    return out;
}

// WaterPS.hlsli RippleNormal. `norm` is the surface normal the ripples perturb, `flow_zw` the flow
// direction (vertex `Flow.zw`; water quads have no flow texture: 0.02, 0.03), `v2w` the vertex
// red channel scaling the bumps.
fn ripple_normal_p(world: vec3<f32>, v2w: f32, norm: vec3<f32>, flow_zw: vec2<f32>,
                   ripple_speed: f32, ripple_scale: f32, bumpiness: f32) -> vec3<f32> {
    let gf = wg.flow;

    let r0xy = flow_zw * ripple_speed;
    let p0 = world.xy - r0xy * gf.x;
    let p1 = world.xy - r0xy * gf.y;
    let m = min(length(r0xy), 1.0);
    let uv_a = p0 * ripple_scale * 2.3;
    let uv_b = (p1 * ripple_scale + vec2<f32>(0.5)) * 2.3;
    var r2 = textureSample(water_bump2, water_samp, uv_a);
    var r3 = textureSample(water_bump, water_samp, uv_a);
    let r4 = textureSample(water_bump2, water_samp, uv_b);
    let r1b = textureSample(water_bump, water_samp, uv_b);
    r3 = vec4<f32>(r3.xy, r1b.xy);
    r2 = vec4<f32>(r2.xy, r4.xy);
    let sum = r2 + r3;
    let base = r3 + vec4<f32>(0.5);
    let mixed = (sum - base) * m + base;
    var r0 = mixed * 2.0 - vec4<f32>(2.0);
    r0 = r0 * vec4<f32>(gf.z, gf.z, gf.w, gf.w);
    let xy = r0.xy + r0.zw;
    let zw = xy * bumpiness;
    let n = vec3<f32>(zw * v2w + norm.xy, norm.z);
    return normalize(n);
}

// Water quad: flat normal, no flow texture, the global ripple parameters.
fn ripple_normal(world: vec3<f32>, v2w: f32) -> vec3<f32> {
    return ripple_normal_p(world, v2w, vec3<f32>(0.0, 0.0, 1.0), vec2<f32>(0.02, 0.03),
                           wg.ripple.x, wg.ripple.y, wg.ripple.z);
}

// Colour (fog texture or the default colour) and ripple normal of a water quad fragment.
struct WaterSurface {
    c: vec4<f32>,
    norm: vec3<f32>,
    // a render mode: no specular (WaterPS `if (RenderMode == 0)`)
    mode: bool,
}

fn water_surface(in: VsOut) -> WaterSurface {
    // all texture reads happen in uniform control flow
    let fogtc0 = clamp((in.world_pos.xy - wg.fog.xy) * wg.fog.zw, vec2<f32>(0.0), vec2<f32>(1.0));
    let fogtc = vec2<f32>(fogtc0.x, 1.0 - fogtc0.y);
    let fog = textureSample(water_fog, water_samp, fogtc);

    var s: WaterSurface;
    s.c = vec4<f32>(pow(wg.colour.rgb, vec3<f32>(2.2)), wg.colour.w);
    if (wg.flags.y > 0.5) {
        s.c = vec4<f32>(fog.rgb, 0.9);
    }
    s.norm = vec3<f32>(0.0, 0.0, 1.0);
    if (wg.flags.x > 0.5) {
        s.norm = ripple_normal(in.world_pos, in.value);
    }
    // WaterPS render modes: tangents (the quad's tangent is (1, 0, 0)), vertex colour (the corner
    // value as a grey), texture coordinates (a single texture keeps the colour: the quad has none)
    let kind = i32(wg.mode.x + 0.5) - 1;
    s.mode = kind >= 0;
    if (kind == 1) {
        s.c = vec4<f32>(vec3<f32>(1.0, 0.5, 0.5), s.c.a);
    } else if (kind == 2) {
        s.c = vec4<f32>(vec3<f32>(in.value), s.c.a);
    } else if (kind == 3) {
        s.c = vec4<f32>(in.uv, 0.0, s.c.a);
    }
    return s;
}

// Deferred shading (CodeWalker WaterPS_Deferred): the water blended into the G-buffer by its
// alpha, lit by the light passes with the natural ambient only (Irradiance (1, 0)) and the water
// specular intensity. The vertex normals view shows the ripple normal.
@fragment
fn fs_gbuffer(in: VsOut) -> GBufferOut {
    let s = water_surface(in);
    var rgb = s.c.rgb;
    if (g.params.x > 1.5) {
        rgb = s.norm * 0.5 + vec3<f32>(0.5);
    }
    // WaterPS_Deferred writes `spec.xy = sqrt(10 * SpecularIntensity)` (the specular the light
    // pass reads); a render mode has none
    var spec = sqrt(10.0 * wg.ripple.w);
    if (s.mode) {
        spec = 0.0;
    }
    return gbuffer_blend(rgb, s.norm, vec4<f32>(1.0, 0.0, 0.0, 1.0), spec, 0.0, s.c.a, 0.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let s = water_surface(in);
    var c = s.c;
    let norm = s.norm;
    if (g.params.x > 1.5) {
        // the vertex normals view
        c = vec4<f32>(norm * 0.5 + vec3<f32>(0.5), c.a);
    }

    let incident = normalize(in.world_pos - g.camera_pos.xyz);
    let refl = normalize(reflect(incident, norm));
    let light_dir = g.sun_dir.xyz;
    let specb = clamp(dot(refl, light_dir), 0.0, 1.0);
    let specp = max(exp(specb * 10.0) - 1.0, 0.0);
    var spec = g.sun_color.rgb * (0.00006 * specp * wg.ripple.w);
    if (s.mode) {
        spec = vec3<f32>(0.0);
    }

    // FullLighting with no vertex colour ambient: ambient colour + light * N.L * shadow
    var lf = clamp(dot(norm, light_dir), 0.0, 1.0);
    let shadow = csm_shadow(in.world_pos, vec3<f32>(0.0, 0.0, 1.0));
    lf = lf * shadow;
    var amb = wg.amb.rgb;
    if (wg.amb.w < 0.5) {
        amb = mix(g.ground.rgb, g.sky_zenith.rgb, 0.5) * g.params.w;
    }
    var lit = clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * (amb + g.sun_color.rgb * lf) + spec * shadow;
    if (g.params.x > 0.5 && g.params.x < 1.5) {
        // unlit shading shows the colour
        lit = c.rgb;
    }
    return vec4<f32>(srgb_encode(lit), clamp(c.a, 0.0, 1.0));
}
