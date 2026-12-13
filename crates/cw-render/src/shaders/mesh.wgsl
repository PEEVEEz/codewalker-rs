// Lit textured mesh, instanced. Needs common.wgsl prepended.

struct Material {
    tint: vec4<f32>,
    // x: alpha test (pixels whose diffuse alpha is at or below it are discarded; < 0 = none),
    // y: normal map mode (0 none, 1 rgb, 2 rg), z: alpha blended mesh, w unused
    params: vec4<f32>,
}

@group(1) @binding(0) var<uniform> mtl: Material;
@group(1) @binding(1) var diffuse_tex: texture_2d<f32>;
@group(1) @binding(2) var normal_tex: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;

struct VsIn {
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

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) colour: vec4<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) selected: f32,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    // cofactor matrix == inverse transpose up to scale (handles non-uniform scale)
    let c0 = in.m0.xyz;
    let c1 = in.m1.xyz;
    let c2 = in.m2.xyz;
    let n = cross(c1, c2) * in.normal.x + cross(c2, c0) * in.normal.y + cross(c0, c1) * in.normal.z;
    var out: VsOut;
    out.clip = g.view_proj * wp;
    out.world_pos = wp.xyz;
    out.normal = n;
    out.uv = in.uv;
    out.colour = in.colour;
    out.tint = in.tint;
    out.selected = in.flags.x;
    return out;
}

fn perturb_normal(n: vec3<f32>, p: vec3<f32>, uv: vec2<f32>, tn: vec3<f32>) -> vec3<f32> {
    let dp1 = dpdx(p);
    let dp2 = dpdy(p);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let invmax = inverseSqrt(max(max(dot(t, t), dot(b, b)), 1e-20));
    if (dot(t, t) < 1e-20 && dot(b, b) < 1e-20) {
        return n;
    }
    return normalize(t * invmax * tn.x + b * invmax * tn.y + n * tn.z);
}

struct Surface {
    base: vec4<f32>,
    n: vec3<f32>,
    // below the alpha cutoff (discard)
    cut: bool,
}

// Albedo and shading normal of the fragment (forward and G-buffer outputs).
fn mesh_surface(in: VsOut, front: bool) -> Surface {
    // All sampling and derivatives happen in uniform control flow.
    let d = textureSample(diffuse_tex, samp, in.uv);
    let nm = textureSample(normal_tex, samp, in.uv);

    var albedo = d;
    if (g.params.z < 0.5) {
        albedo = vec4<f32>(0.7, 0.7, 0.7, 1.0);
    }
    // vertex colour 0 is baked ambient occlusion (ambient_light), not an albedo tint
    var base = albedo * mtl.tint * in.tint;
    // the blended buckets draw with CodeWalker's DecalMode (BasicPS IsDecal 1): the alpha is
    // multiplied by the vertex colour alpha
    if (mtl.params.z > 0.5) {
        base.a = base.a * in.colour.a;
    }

    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    let mode = mtl.params.y;
    if (mode > 0.5 && g.params.z > 0.5) {
        var tn = vec3<f32>(nm.xy * 2.0 - vec2<f32>(1.0), 0.0);
        if (mode > 1.5) {
            tn.z = sqrt(max(1.0 - dot(tn.xy, tn.xy), 0.0));
        } else {
            tn.z = nm.z * 2.0 - 1.0;
        }
        n = perturb_normal(n, in.world_pos, in.uv, tn);
    }
    var s: Surface;
    s.base = base;
    s.n = n;
    // CodeWalker BasicPS: `if ((IsDecal == 0) && (c.a <= 0.33)) discard;` on the texture alpha
    // (the opaque and cutout buckets; no texture: no test)
    s.cut = mtl.params.x >= 0.0 && albedo.a <= mtl.params.x;
    return s;
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let s = mesh_surface(in, front);
    // (the vertex normals view samples no texture: no alpha test)
    if (s.cut && g.params.x < 1.5) {
        discard;
    }
    let base = s.base;
    let n = s.n;

    var rgb = base.rgb;
    let shading = g.params.x;
    let geo = normalize(in.normal);
    let view = normalize(g.camera_pos.xyz - in.world_pos);
    if (shading < 0.5) {
        rgb = surface_light(base.rgb, n, geo, in.world_pos, view, in.colour, 0.0, 0.0);
    } else if (shading > 1.5) {
        // vertex normals view, lit like CodeWalker's BasicPS RenderMode 1 (vertex normal, no
        // specular)
        rgb = surface_light(normals_colour(geo), select(-geo, geo, front), geo, in.world_pos, view, in.colour, 0.0, 0.0);
    }
    if (in.selected > 0.5) {
        rgb = selected_tint(rgb);
    }
    return vec4<f32>(srgb_encode(rgb), base.a);
}

// Deferred shading: the surface into the G-buffer (deferred.rs), lit by the directional light
// pass of deferred.wgsl.
@fragment
fn fs_gbuffer(in: VsOut, @builtin(front_facing) front: bool) -> GBufferOut {
    let s = mesh_surface(in, front);
    let geo = normalize(in.normal);
    if (g.params.x > 1.5) {
        // vertex normals view (BasicPS_Deferred RenderMode 1: no texture, so no alpha test)
        return gbuffer_out(normals_colour(geo), select(-geo, geo, front), geo, in.colour, 0.0, 0.0, in.selected);
    }
    if (s.cut) {
        discard;
    }
    return gbuffer_out(s.base.rgb, s.n, geo, in.colour, 0.0, 0.0, in.selected);
}

// Deferred shading: an alpha blended mesh blended into the G-buffer by its alpha (CodeWalker's
// alpha and glass batches, BasicPS_Deferred with the alpha blend state).
@fragment
fn fs_gbuffer_blend(in: VsOut, @builtin(front_facing) front: bool) -> GBufferOut {
    let s = mesh_surface(in, front);
    if (g.params.x > 1.5) {
        let geo = normalize(in.normal);
        return gbuffer_blend(normals_colour(geo), select(-geo, geo, front), in.colour, 0.0, 0.0, in.colour.a, in.selected);
    }
    return gbuffer_blend(s.base.rgb, s.n, in.colour, 0.0, 0.0, s.base.a, in.selected);
}
