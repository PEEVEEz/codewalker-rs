// Cloud hat layers (CloudsVS / CloudsPS of CodeWalker). Needs common.wgsl prepended.
// The layer mesh is scaled by the fragment scale * 0.05 and centred on the camera.

struct CloudGlobals {
    colour: vec4<f32>,   // rgb: cloud (sun) colour, a: opacity
    uv: vec4<f32>,       // xy: uv offset, z: scroll multiplier, w: time
    scale: vec4<f32>,    // xyz: scale * 0.05
}
struct CloudLayer {
    params: vec4<f32>,   // x: height trigger, yz: uv velocity
}

@group(1) @binding(0) var<uniform> cg: CloudGlobals;
@group(1) @binding(1) var<uniform> layer: CloudLayer;
@group(1) @binding(2) var density_tex: texture_2d<f32>;
@group(1) @binding(3) var density_samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) colour: vec4<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let world = g.camera_pos.xyz + in.pos * cg.scale.xyz;
    out.clip = g.view_proj * vec4<f32>(world, 1.0);
    // layers with a height trigger show only above that camera height
    if (max(g.camera_pos.z, 0.0) < layer.params.x) {
        out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    }
    out.uv = in.uv + cg.uv.xy + layer.params.yz * (cg.uv.z * cg.uv.w);
    out.alpha = in.colour.a;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let d = textureSample(density_tex, density_samp, in.uv);
    let dv = clamp((1.0 - d.g) * in.alpha * cg.colour.a, 0.0, 1.0);
    // HDR target (g.grid.z): keep the HDR light colour like CloudsPS (gSunColor)
    let c = select(clamp(cg.colour.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), max(cg.colour.rgb, vec3<f32>(0.0)), g.grid.z > 0.5);
    return vec4<f32>(c, dv);
}
