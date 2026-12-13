// Debug lines and debug triangles. Colours are already display (sRGB) encoded. Needs common.wgsl.

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) colour: vec4<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) colour: vec4<f32>,
    @location(1) world_pos: vec3<f32>,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(in.pos, 1.0);
    out.colour = in.colour;
    out.world_pos = in.pos;
    return out;
}

@fragment
fn fs_line(in: VsOut) -> @location(0) vec4<f32> {
    return in.colour;
}

@fragment
fn fs_tri(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(cross(dpdx(in.world_pos), dpdy(in.world_pos)));
    let shade = 0.55 + 0.45 * abs(dot(n, g.sun_dir.xyz));
    return vec4<f32>(in.colour.rgb * shade, in.colour.a);
}
