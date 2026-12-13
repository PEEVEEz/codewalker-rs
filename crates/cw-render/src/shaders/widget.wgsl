// Transform widget overlay (CodeWalker WidgetVS.hlsl / WidgetPS.hlsl). Drawn after tone mapping into
// the displayed target: colours are written as they are, nothing lights or tints them.
// Self contained: it does not use common.wgsl.

struct WidgetUniform {
    view_proj: mat4x4<f32>,
}

@group(0) @binding(0) var<uniform> u: WidgetUniform;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) cull: f32,
    @location(2) colour: vec4<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) colour: vec4<f32>,
    @location(1) cull: f32,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = u.view_proj * vec4<f32>(in.pos, 1.0);
    out.colour = in.colour;
    out.cull = in.cull;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // the arcs of the rotation widget hide the part behind the centre (WidgetPS.hlsl)
    if (in.cull < -0.18) {
        discard;
    }
    return in.colour;
}
