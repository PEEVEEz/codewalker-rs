// LOD lights and distant lights as camera facing glow sprites (additive, night only).
// Needs common.wgsl + fx_common.wgsl prepended.

@group(1) @binding(0) var<uniform> fxg: FxGlobals;

struct VsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) ipos: vec3<f32>,
    @location(1) icolour: vec4<f32>,  // rgb, a: intensity
    @location(2) isize: f32,          // world radius of the sprite (metres)
    @location(3) ikind: f32,          // 0 lod light, 1 distant light
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[in.vi % 6u];
    let to_cam = g.camera_pos.xyz - in.ipos;
    let dist = max(length(to_cam), 0.01);
    let dir = to_cam / dist;
    var right = cross(vec3<f32>(0.0, 0.0, 1.0), dir);
    if (dot(right, right) < 1e-6) {
        right = vec3<f32>(1.0, 0.0, 0.0);
    }
    right = normalize(right);
    let up = cross(dir, right);

    // keep far lights at least a pixel or two large
    let min_size = dist * 0.0016;
    var size = max(in.isize, min_size) * fxg.params.x;
    size = min(size, dist * 0.06);
    let wp = in.ipos + (right * c.x + up * c.y) * size;

    // fade out close to the camera and with the day
    let near_fade = smoothstep(8.0, 60.0, dist);
    var alpha = in.icolour.a * fxg.time.y * near_fade;
    if (in.ikind > 0.5) {
        alpha = alpha * 0.9;
    }
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(wp, 1.0);
    out.uv = c;
    out.colour = vec4<f32>(in.icolour.rgb, alpha);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let r2 = dot(in.uv, in.uv);
    if (r2 > 1.0) {
        discard;
    }
    let glow = exp(-r2 * 4.5) + 0.35 * exp(-r2 * 30.0);
    let a = clamp(in.colour.a * glow, 0.0, 1.0);
    return vec4<f32>(in.colour.rgb * 1.2, a);
}
