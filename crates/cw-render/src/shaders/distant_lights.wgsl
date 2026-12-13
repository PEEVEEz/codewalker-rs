// Distant LOD lights as CodeWalker's DistantLightsVS / DistantLightsPS draw them: camera facing
// quads of size `a * min(dist, 50) * 0.1` (at most 3 m) textured with `distant_light`
// (graphics.ytd), colour (rgb, 0.25), additive. Needs common.wgsl prepended.

@group(1) @binding(0) var light_tex: texture_2d<f32>;
@group(1) @binding(1) var light_samp: sampler;

struct VsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) ipos: vec3<f32>,
    @location(1) icolour: vec4<f32>,  // rgb, a: intensity
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    // UnitQuad corners (two triangles)
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[in.vi % 6u];
    let rel = in.ipos - g.camera_pos.xyz;
    let dist = length(rel);
    let size = in.icolour.a * min(dist, 50.0);
    let half = min(size * 0.1, 3.0);
    // camera right / up from the inverse view projection
    let fwd = view_ray_dir(vec2<f32>(0.0, 0.0));
    let rgt = view_ray_dir(vec2<f32>(1.0, 0.0)) - view_ray_dir(vec2<f32>(-1.0, 0.0));
    let right = normalize(rgt - fwd * dot(rgt, fwd));
    let up = cross(right, fwd);
    let wp = in.ipos + (right * c.x + up * c.y) * half;
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(wp, 1.0);
    out.uv = vec2<f32>((c.x + 1.0) * 0.5, (1.0 - c.y) * 0.5);
    out.colour = vec4<f32>(in.icolour.rgb, 0.25);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(light_tex, light_samp, in.uv) * in.colour;
}
