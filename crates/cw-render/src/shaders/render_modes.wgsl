// World render modes (CodeWalker "Render mode" combo: Single texture, Vertex tangents, Vertex
// colour 2, Texture coord 1/2/3). Needs common.wgsl prepended. Same lighting as mesh.wgsl: like
// CodeWalker's BasicPS the mode only replaces the surface colour, the global light still applies.
//
// Group 1: material of the mesh (diffuse, normal map). Group 2: the material extension textures
// (the variant bind group of the mesh or a grey dummy). Group 3: the mode parameters.

struct Material {
    tint: vec4<f32>,
    params: vec4<f32>, // x: alpha cutoff (< 0 = none)
}

@group(1) @binding(0) var<uniform> mtl: Material;
@group(1) @binding(1) var diffuse_tex: texture_2d<f32>;
@group(1) @binding(2) var normal_tex: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;

// Only the feature bits of the ExtUniform (binding 0) are used here (decal), the fx globals
// (binding 1) of the variant layout are not.
struct ExtFlags {
    flags: vec4<u32>,
    spec: vec4<f32>,
    spec_mask: vec4<f32>,
    misc: vec4<f32>,
    dirt_mask: vec4<f32>,
}
const F_DECAL: u32 = 8u;
const F_DIRT: u32 = 8192u;

@group(2) @binding(0) var<uniform> ext: ExtFlags;
@group(2) @binding(2) var spec_tex: texture_2d<f32>;
@group(2) @binding(3) var palette_tex: texture_2d<f32>;
@group(2) @binding(4) var layer0_tex: texture_2d<f32>;
@group(2) @binding(5) var layer1_tex: texture_2d<f32>;
@group(2) @binding(6) var layer2_tex: texture_2d<f32>;
@group(2) @binding(7) var layer3_tex: texture_2d<f32>;
@group(2) @binding(8) var lookup_tex: texture_2d<f32>;
@group(2) @binding(9) var lnorm0_tex: texture_2d<f32>;
@group(2) @binding(10) var lnorm1_tex: texture_2d<f32>;
@group(2) @binding(11) var lnorm2_tex: texture_2d<f32>;
@group(2) @binding(12) var lnorm3_tex: texture_2d<f32>;

struct Mode {
    // x: 0 single texture, 1 tangents, 2 vertex colour, 3 texture coords
    // y: colour / texcoord index (1..3), z: texture sampler (index of TEXTURE_SAMPLERS),
    // w: texcoord set used by the single texture mode (1..3)
    v: vec4<f32>,
}

@group(3) @binding(0) var<uniform> mode: Mode;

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
    @location(9) flags: vec4<f32>,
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
    @location(3) colour: vec4<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) selected: f32,
    @location(6) tangent: vec3<f32>,
    @location(7) colour1: vec4<f32>,
    @location(8) uv1: vec2<f32>,
    @location(9) uv2: vec2<f32>,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    let wp = model * vec4<f32>(in.pos, 1.0);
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
    out.tangent = c0 * in.tangent.x + c1 * in.tangent.y + c2 * in.tangent.z;
    out.colour1 = in.colour1;
    out.uv1 = in.uv1;
    out.uv2 = in.uv2;
    return out;
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let kind = i32(mode.v.x + 0.5);
    let index = i32(mode.v.y + 0.5);

    // all sampling in uniform control flow
    let uv_sel = select(select(in.uv, in.uv1, i32(mode.v.w + 0.5) == 2), in.uv2, i32(mode.v.w + 0.5) == 3);
    let diffuse = textureSample(diffuse_tex, samp, in.uv);
    let s_diffuse = textureSample(diffuse_tex, samp, uv_sel);
    let s_normal = textureSample(normal_tex, samp, uv_sel);
    let s_spec = textureSample(spec_tex, samp, uv_sel);
    let s_palette = textureSample(palette_tex, samp, uv_sel);
    let s_l0 = textureSample(layer0_tex, samp, uv_sel);
    let s_l1 = textureSample(layer1_tex, samp, uv_sel);
    let s_l2 = textureSample(layer2_tex, samp, uv_sel);
    let s_l3 = textureSample(layer3_tex, samp, uv_sel);
    let s_lookup = textureSample(lookup_tex, samp, uv_sel);
    let s_n0 = textureSample(lnorm0_tex, samp, uv_sel);
    let s_n1 = textureSample(lnorm1_tex, samp, uv_sel);
    let s_n2 = textureSample(lnorm2_tex, samp, uv_sel);
    let s_n3 = textureSample(lnorm3_tex, samp, uv_sel);

    var base = vec4<f32>(0.5, 0.5, 0.5, 1.0);
    if (kind == 0) {
        // CodeWalker picks the texture of the chosen sampler; a geometry without it stays grey
        switch i32(mode.v.z + 0.5) {
            case 0: { base = s_diffuse; }
            case 1: { base = s_spec; }
            case 2: { base = s_normal; }
            case 3: { base = s_palette; }
            case 7: { base = s_l0; }
            case 8: { base = s_n0; }
            case 10: { base = s_l1; }
            case 11: { base = s_n1; }
            case 13: { base = s_l2; }
            case 14: { base = s_n2; }
            case 16: { base = s_l3; }
            case 17: { base = s_n3; }
            case 19: { base = s_lookup; }
            default: {}
        }
    } else if (kind == 1) {
        // no tangents in the mesh: grey
        if (dot(in.tangent, in.tangent) > 1e-12) {
            base = vec4<f32>(normalize(in.tangent) * 0.5 + vec3<f32>(0.5), 1.0);
        }
    } else if (kind == 2) {
        base = vec4<f32>(select(in.colour.rgb, in.colour1.rgb, index == 2), 1.0);
    } else {
        var uv = in.uv;
        if (index == 2) {
            uv = in.uv1;
        } else if (index == 3) {
            uv = in.uv2;
        }
        base = vec4<f32>(uv, 0.0, 1.0);
    }

    // alpha like BasicPS: decals keep the texture alpha times the vertex colour alpha (drawn
    // blended), everything else is alpha tested at 0.33 and opaque
    let decal = (ext.flags.x & F_DECAL) != 0u;
    let dirt = (ext.flags.x & F_DIRT) != 0u;
    var alpha = base.a;
    if (kind != 0) {
        alpha = diffuse.a;
    }
    if (dirt) {
        // decal_dirt (BasicPS IsDecal 2): black, alpha from the DirtDecalMask channels
        let m = ext.dirt_mask * vec4<f32>(srgb_encode(diffuse.rgb), diffuse.a);
        alpha = clamp(m.r + m.g + m.b + m.a, 0.0, 1.0);
        if (kind == 0) {
            base = vec4<f32>(0.0, 0.0, 0.0, alpha);
        }
    }
    if (mtl.params.x >= 0.0 && alpha < mtl.params.x) {
        discard;
    }
    if (decal && !dirt) {
        alpha = alpha * in.colour.a;
        if (alpha <= 0.0) {
            discard;
        }
    } else if (kind == 0 && alpha <= 0.33) {
        discard;
    }

    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    var rgb = base.rgb;
    let shading = g.params.x;
    if (shading < 0.5) {
        let sun = g.sun_dir.xyz;
        let ndl = max(dot(n, sun), 0.0) * csm_shadow(in.world_pos, normalize(in.normal));
        let hemi = ambient_light(n.z, in.colour);
        let fill = max(dot(n, -vec3<f32>(sun.x, sun.y, 0.0)), 0.0) * 0.08;
        rgb = base.rgb * (hemi + g.sun_color.rgb * ndl + vec3<f32>(fill));
    }
    if (in.selected > 0.5) {
        rgb = mix(rgb, vec3<f32>(1.0, 0.55, 0.1), 0.35) + vec3<f32>(0.08, 0.03, 0.0);
    }
    var a = 1.0;
    if (decal) {
        a = alpha * mtl.tint.a * in.tint.a;
    } else if (kind != 0) {
        a = diffuse.a * mtl.tint.a * in.tint.a;
    }
    return vec4<f32>(srgb_encode(rgb), a);
}
