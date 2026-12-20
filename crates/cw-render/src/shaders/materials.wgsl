// Material variants: terrain 4-layer blending, tint palettes, specular, emissive, decals.
// Needs common.wgsl prepended. Port of the relevant parts of CodeWalker's BasicPS / TerrainPS.
//
// group 1: the regular mesh material (tint/params uniform, diffuse, normal, sampler)
// group 2: the extension (uniform, fx globals, spec, tint palette, 4 layers, lookup, 4 layer normals,
//          livery, second diffuse)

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

struct Ext {
    // x: feature bits, y: tint source (0 none, 1 vertex colour, 2 diffuse alpha), z: vertex colour mode, w: kind
    flags: vec4<u32>,
    // x: specular intensity, y: specular falloff, z: bumpiness, w: emissive strength
    spec: vec4<f32>,
    spec_mask: vec4<f32>,
    // x: tint palette height in rows, yzw: billboard up axis (treeLod2Normal)
    misc: vec4<f32>,
    // DirtDecalMask of decal_dirt (F_DIRT)
    dirt_mask: vec4<f32>,
}

struct FxGlobals {
    // x: time (seconds), y: night factor 0..1
    time: vec4<f32>,
}

@group(2) @binding(0) var<uniform> ext: Ext;
@group(2) @binding(1) var<uniform> fxg: FxGlobals;
@group(2) @binding(2) var spec_tex: texture_2d<f32>;
@group(2) @binding(3) var palette_tex: texture_2d<f32>;
@group(2) @binding(4) var layer0_tex: texture_2d<f32>;
@group(2) @binding(5) var layer1_tex: texture_2d<f32>;
@group(2) @binding(6) var layer2_tex: texture_2d<f32>;
@group(2) @binding(7) var layer3_tex: texture_2d<f32>;
@group(2) @binding(8) var lookup_tex: texture_2d<f32>;
@group(2) @binding(9) var layer0_nrm: texture_2d<f32>;
@group(2) @binding(10) var layer1_nrm: texture_2d<f32>;
@group(2) @binding(11) var layer2_nrm: texture_2d<f32>;
@group(2) @binding(12) var layer3_nrm: texture_2d<f32>;
@group(2) @binding(13) var livery_tex: texture_2d<f32>;
// DiffuseSampler2 / DiffuseExtraSampler (BasicPS Colourmap2, texture coordinates 1)
@group(2) @binding(14) var diffuse2_tex: texture_2d<f32>;

const F_SPEC: u32 = 1u;
const F_TINT: u32 = 2u;
const F_EMISSIVE: u32 = 4u;
const F_DECAL: u32 = 8u;
const F_TERRAIN: u32 = 16u;
const F_LAYER_NORMALS: u32 = 32u;
const F_LOOKUP: u32 = 64u;
const F_EMISSIVE_NIGHT: u32 = 128u;
const F_LAYER0: u32 = 256u;
const F_LAYER1: u32 = 512u;
const F_LAYER2: u32 = 1024u;
const F_LAYER3: u32 = 2048u;
const F_LIVERY: u32 = 4096u;
const F_DIRT: u32 = 8192u;
const F_DIFFUSE2: u32 = 16384u;
const F_BILLBOARD: u32 = 32768u;
// BasicPS IsDecal 3 / 4 (decal_normal_only, mirror_decal, reflect_decal / decal_spec_only,
// spec_decal): the forward shader leaves the vertex colour alpha alone
const F_DECAL_ALT: u32 = 65536u;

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
    @location(9) flags: vec4<f32>, // x: selected, y: tint palette row
}

struct VsInTerrain {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) colour: vec4<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
    @location(8) tint: vec4<f32>,
    @location(9) flags: vec4<f32>,
    @location(10) colour1: vec4<f32>,
    @location(11) uv1: vec2<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) colour: vec4<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) selected: f32,
    @location(6) colour1: vec4<f32>,
    @location(7) uv1: vec2<f32>,
    @location(8) tint_row: f32,
}

fn transform(pos: vec3<f32>, normal: vec3<f32>, m0: vec4<f32>, m1: vec4<f32>, m2: vec4<f32>, m3: vec4<f32>) -> VsOut {
    let model = mat4x4<f32>(m0, m1, m2, m3);
    let wp = model * vec4<f32>(pos, 1.0);
    let c0 = m0.xyz;
    let c1 = m1.xyz;
    let c2 = m2.xyz;
    let n = cross(c1, c2) * normal.x + cross(c2, c0) * normal.y + cross(c0, c1) * normal.z;
    var out: VsOut;
    out.clip = g.view_proj * wp;
    out.world_pos = wp.xyz;
    out.normal = n;
    return out;
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out = transform(in.pos, in.normal, in.m0, in.m1, in.m2, in.m3);
    out.uv = in.uv;
    out.colour = in.colour;
    out.tint = in.tint;
    out.selected = in.flags.x;
    out.colour1 = in.colour;
    out.uv1 = in.uv;
    out.tint_row = in.flags.y;
    return out;
}

// trees_lod2 billboards (CodeWalker TreesLodVS): `pos` is the base point, the normal holds the
// baked offset (side, up) in metres; the quad faces the camera around the up axis
// `treeLod2Normal` (ext.misc.yzw, world Z when the shader has none) and is lit with a normal
// pointing at the camera.
@vertex
fn vs_billboard(in: VsIn) -> VsOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var wp = (model * vec4<f32>(in.pos, 1.0)).xyz;
    var up = ext.misc.yzw;
    if (dot(up, up) < 1e-8) {
        up = vec3<f32>(0.0, 0.0, 1.0);
    }
    let dir = normalize(wp - g.camera_pos.xyz);
    var side = cross(dir, up);
    if (dot(side, side) < 1e-12) {
        // looking along the up axis: any perpendicular will do
        side = cross(vec3<f32>(1.0, 0.0, 0.0), up);
    }
    side = normalize(side);
    wp = wp + side * in.normal.x + up * in.normal.y;
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(wp, 1.0);
    out.world_pos = wp;
    out.normal = normalize(g.camera_pos.xyz - wp);
    out.uv = in.uv;
    out.colour = in.colour;
    out.tint = in.tint;
    out.selected = in.flags.x;
    out.colour1 = in.colour;
    out.uv1 = in.uv;
    out.tint_row = in.flags.y;
    return out;
}

@vertex
fn vs_terrain(in: VsInTerrain) -> VsOut {
    var out = transform(in.pos, in.normal, in.m0, in.m1, in.m2, in.m3);
    out.uv = in.uv;
    out.colour = in.colour;
    out.tint = in.tint;
    out.selected = in.flags.x;
    out.colour1 = in.colour1;
    out.uv1 = in.uv1;
    out.tint_row = in.flags.y;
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

fn unpack_normal(nm: vec4<f32>, mode: f32) -> vec3<f32> {
    var tn = vec3<f32>(nm.xy * 2.0 - vec2<f32>(1.0), 0.0);
    if (mode > 1.5) {
        tn.z = sqrt(max(1.0 - dot(tn.xy, tn.xy), 0.0));
    } else {
        tn.z = nm.z * 2.0 - 1.0;
    }
    return tn;
}

struct VSurface {
    base: vec4<f32>,
    n: vec3<f32>,
    // vertex colour 0 as used for the ambient light
    vc0: vec4<f32>,
    // specular intensity (0 = none) and emissive multiplier
    spec: f32,
    emissive: f32,
    // below the alpha cutoff (discard)
    cut: bool,
}

// Albedo, normal, specular and emissive of the fragment (forward and G-buffer outputs).
fn variant_surface(in: VsOut, front: bool, deferred: bool) -> VSurface {
    let fl = ext.flags.x;
    let kind_terrain = (fl & F_TERRAIN) != 0u;

    // All sampling happens in uniform control flow.
    let d1 = textureSample(diffuse_tex, samp, in.uv);
    let nm = textureSample(normal_tex, samp, in.uv);
    let sm = textureSample(spec_tex, samp, in.uv);
    let c1 = textureSample(layer0_tex, samp, in.uv);
    let c2 = textureSample(layer1_tex, samp, in.uv);
    let c3 = textureSample(layer2_tex, samp, in.uv);
    let c4 = textureSample(layer3_tex, samp, in.uv);
    let mask = textureSample(lookup_tex, samp, in.uv1);
    let b1 = textureSample(layer0_nrm, samp, in.uv);
    let b2 = textureSample(layer1_nrm, samp, in.uv);
    let b3 = textureSample(layer2_nrm, samp, in.uv);
    let b4 = textureSample(layer3_nrm, samp, in.uv);
    let lv = textureSample(livery_tex, samp, in.uv);
    let d2 = textureSample(diffuse2_tex, samp, in.uv1);

    // BasicPS: the second diffuse layer over the first by its alpha, before anything else
    // (`c = c2.a * c2 + (1 - c2.a) * c`, EnableTexture 2+)
    var d = d1;
    if ((fl & F_DIFFUSE2) != 0u) {
        d = d2.a * d2 + (1.0 - d2.a) * d1;
    }
    // the alpha the alpha test looks at (BasicPS c.a after the layers; no texture: none)
    var tex_a = d.a;
    if (g.params.z < 0.5) {
        tex_a = 1.0;
    }

    var base = d;
    var nrm_tex = nm;
    var normal_mode = mtl.params.y;
    if (g.params.z < 0.5) {
        base = vec4<f32>(0.7, 0.7, 0.7, 1.0);
    }

    if (kind_terrain) {
        let grey = vec4<f32>(0.5, 0.5, 0.5, 1.0);
        let l1 = select(grey, c1, (fl & F_LAYER0) != 0u);
        let l2 = select(grey, c2, (fl & F_LAYER1) != 0u);
        let l3 = select(grey, c3, (fl & F_LAYER2) != 0u);
        let l4 = select(grey, c4, (fl & F_LAYER3) != 0u);
        var m = in.colour1;
        if ((fl & F_LOOKUP) != 0u) {
            // vc1 = m*(1 - vc0.a) + vc1*vc0.a  (TerrainPS.hlsl)
            m = mask * (1.0 - in.colour.a) + in.colour1 * in.colour.a;
            if (ext.flags.w == 2u) { m = mask; } // "cm" variants use the mask directly
        }
        let t1 = l1 * (1.0 - m.b) + l2 * m.b;
        let t2 = l3 * (1.0 - m.b) + l4 * m.b;
        var tv = t1 * (1.0 - m.g) + t2 * m.g;
        if ((fl & F_LAYER0) == 0u && (fl & F_LAYER1) == 0u && (fl & F_LAYER2) == 0u && (fl & F_LAYER3) == 0u) {
            tv = d;
        }
        if (g.params.z < 0.5) {
            tv = vec4<f32>(0.7, 0.7, 0.7, 1.0);
        }
        base = vec4<f32>(tv.rgb, 1.0);
        // TerrainPS has no alpha test
        tex_a = 1.0;
        if ((fl & F_LAYER_NORMALS) != 0u) {
            let n1 = b1 * (1.0 - m.b) + b2 * m.b;
            let n2 = b3 * (1.0 - m.b) + b4 * m.b;
            nrm_tex = n1 * (1.0 - m.g) + n2 * m.g;
            normal_mode = 2.0;
        }
    }

    // tint palette
    if ((fl & F_TINT) != 0u) {
        // CodeWalker samples the palette with point filtering (`texsamplertnt`): fetch the exact
        // texel, a filtered sample blends column 0 with the unused (magenta) last column.
        let dims = vec2<i32>(textureDimensions(palette_tex));
        var u = in.colour.b;
        var col: i32;
        if (ext.flags.y == 2u) {
            u = (round(d.a * 255.01) - 32.0) * 0.0078125;
            // weapon palettes: the alpha was the palette column (BasicPS c.a = 1)
            tex_a = 1.0;
            let c = i32(floor(u * f32(dims.x)));
            col = ((c % dims.x) + dims.x) % dims.x;
        } else {
            col = clamp(i32(floor(u * f32(dims.x))), 0, dims.x - 1);
        }
        let row = (max(i32(in.tint_row), 0)) % max(dims.y, 1);
        let pal = textureLoad(palette_tex, vec2<i32>(col, row), 0);
        base = vec4<f32>(base.rgb * pal.rgb, base.a);
    }

    base = base * mtl.tint * in.tint;
    // vehicle_paint3: the livery sampler is its own layer over the paint colour (the tint)
    if ((fl & F_LIVERY) != 0u) {
        base = vec4<f32>(mix(base.rgb, lv.rgb, lv.a), base.a);
    }
    // vertex colour 0 scales the ambient light (ambient_light; mode 2 ignores it), it does not
    // tint the albedo
    var vc0 = in.colour;
    if (ext.flags.z == 2u) {
        vc0 = vec4<f32>(1.0);
    }
    if ((fl & F_DIRT) != 0u) {
        // decal_dirt (BasicPS IsDecal 2): the mask picks the dirt channels of the texture (stored
        // values, so undo the sRGB decode of the colour channels), the colour is black
        let raw = vec4<f32>(srgb_encode(d.rgb), d.a);
        let m = ext.dirt_mask * raw;
        base = vec4<f32>(0.0, 0.0, 0.0, clamp(m.r + m.g + m.b + m.a, 0.0, 1.0));
    } else if (((fl & F_DECAL) != 0u || mtl.params.z > 0.5) && ((fl & F_DECAL_ALT) == 0u || deferred)) {
        // BasicPS `if (IsDecal == 1) c.a *= Colour0.a` (BasicPS_Deferred: also IsDecal >= 3); the
        // alpha blended and glass buckets draw with DecalMode too
        base.a = base.a * in.colour.a;
    }

    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    if (normal_mode > 0.5 && g.params.z > 0.5) {
        var tn = unpack_normal(nrm_tex, normal_mode);
        let bump = max(ext.spec.z, 0.001);
        tn = vec3<f32>(tn.xy * bump, tn.z);
        n = perturb_normal(n, in.world_pos, in.uv, normalize(tn));
    }

    var s: VSurface;
    s.base = base;
    s.n = n;
    s.vc0 = vc0;
    // CodeWalker BasicPS: `if ((IsDecal == 0) && (c.a <= 0.33)) discard;` (opaque and cutout
    // buckets), TreesLodPS (billboards): `if (c.a <= 0.25) discard;`
    var test = mtl.params.x;
    if (test >= 0.0 && (fl & F_BILLBOARD) != 0u) {
        test = 0.25;
    }
    s.cut = test >= 0.0 && tex_a <= test;
    // specular (BasicPS: exp(refl . light * 10) lobe scaled by the spec map)
    s.spec = 0.0;
    if ((fl & F_SPEC) != 0u && ext.spec.x > 0.0) {
        let sv = sm.rgb * sm.rgb;
        s.spec = dot(sv, ext.spec_mask.xyz) * ext.spec.x;
    }
    s.emissive = 0.0;
    if ((fl & F_EMISSIVE) != 0u) {
        var k = ext.spec.w;
        if ((fl & F_EMISSIVE_NIGHT) != 0u) {
            k = k * fxg.time.y;
        }
        s.emissive = k;
    }
    return s;
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let s = variant_surface(in, front, false);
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
        rgb = surface_light(base.rgb, n, geo, in.world_pos, view, s.vc0, s.spec, s.emissive);
    } else if (shading > 1.5) {
        // vertex normals view, lit like CodeWalker's BasicPS RenderMode 1 (vertex normal, no
        // specular)
        rgb = surface_light(normals_colour(geo), select(-geo, geo, front), geo, in.world_pos, view, s.vc0, 0.0, 0.0);
    }
    if (in.selected > 0.5) {
        rgb = selected_tint(rgb);
    }
    return vec4<f32>(srgb_encode(rgb), base.a);
}

// Deferred shading: the opaque / cutout variant surface into the G-buffer (deferred.rs).
@fragment
fn fs_gbuffer(in: VsOut, @builtin(front_facing) front: bool) -> GBufferOut {
    let s = variant_surface(in, front, true);
    let geo = normalize(in.normal);
    if (g.params.x > 1.5) {
        // vertex normals view (BasicPS_Deferred / TerrainPS_Deferred RenderMode 1: no texture,
        // so no alpha test)
        return gbuffer_out(normals_colour(geo), select(-geo, geo, front), geo, s.vc0, 0.0, 0.0, in.selected);
    }
    if (s.cut) {
        discard;
    }
    return gbuffer_out(s.base.rgb, s.n, geo, s.vc0, s.spec, s.emissive, in.selected);
}

// Deferred shading: a blended variant (decals, emissive alpha, glass ...) blended into the
// G-buffer by its alpha (CodeWalker's decal, alpha and glass batches, BasicPS_Deferred).
@fragment
fn fs_gbuffer_blend(in: VsOut, @builtin(front_facing) front: bool) -> GBufferOut {
    let s = variant_surface(in, front, true);
    if (g.params.x > 1.5) {
        let geo = normalize(in.normal);
        var a = in.colour.a;
        if ((ext.flags.x & F_DIRT) != 0u) {
            a = 1.0;
        }
        return gbuffer_blend(normals_colour(geo), select(-geo, geo, front), s.vc0, 0.0, 0.0, a, in.selected);
    }
    if (s.cut) {
        discard;
    }
    // decal_normal_only / decal_spec_only (BasicPS_Deferred IsDecal 3 / 4) write one G-buffer
    // target only: the pipeline's write masks keep the others (see gbuffer_decal_targets)
    return gbuffer_blend(s.base.rgb, s.n, s.vc0, s.spec, s.emissive, s.base.a, in.selected);
}
