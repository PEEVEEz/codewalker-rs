// Sky gradient and ground grid, both full screen triangles. Needs common.wgsl.

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> VsOut {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    var out: VsOut;
    out.ndc = vec2<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0);
    out.clip = vec4<f32>(out.ndc, 0.0, 1.0);
    return out;
}

@fragment
fn fs_sky(in: VsOut) -> @location(0) vec4<f32> {
    let dir = view_ray_dir(in.ndc);
    let h = dir.z;
    var col: vec3<f32>;
    if (h >= 0.0) {
        col = mix(g.sky_horizon.rgb, g.sky_zenith.rgb, pow(h, 0.45));
    } else {
        col = mix(g.sky_horizon.rgb, g.ground.rgb, smoothstep(0.0, 0.25, -h));
    }
    let s = max(dot(dir, g.sun_dir.xyz), 0.0);
    col = col + g.sun_color.rgb * (pow(s, 600.0) * 4.0 + pow(s, 12.0) * 0.12);
    return vec4<f32>(srgb_encode(col), 1.0);
}

fn grid_line(p: vec2<f32>, spacing: f32) -> f32 {
    let c = p / spacing;
    let w = max(fwidth(c), vec2<f32>(1e-6));
    let a = abs(fract(c - vec2<f32>(0.5)) - vec2<f32>(0.5)) / w;
    return 1.0 - min(min(a.x, a.y), 1.0);
}

struct GridOut {
    @location(0) colour: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

@fragment
fn fs_grid(in: VsOut) -> GridOut {
    let dir = view_ray_dir(in.ndc);
    let cam = g.camera_pos.xyz;
    let zp = g.grid.x;
    let dz = dir.z;
    var t = -1.0;
    if (abs(dz) > 1e-6) {
        t = (zp - cam.z) / dz;
    }
    let valid = t > 0.0;
    let tt = max(t, 0.0);
    let hit = cam + dir * tt;

    let h = max(abs(cam.z - zp), 1.0);
    let lod = floor(log2(h) / 3.3219281); // log10
    let f = fract(log2(h) / 3.3219281);
    let minor = pow(10.0, lod);
    let major = minor * 10.0;
    let a_minor = grid_line(hit.xy, minor) * (1.0 - f) * 0.35;
    let a_major = grid_line(hit.xy, major) * 0.5;

    let w = max(fwidth(hit.xy), vec2<f32>(1e-6));
    let ax = 1.0 - min(abs(hit.y) / w.y, 1.0); // X axis line (y = 0)
    let ay = 1.0 - min(abs(hit.x) / w.x, 1.0); // Y axis line (x = 0)

    var col = vec3<f32>(0.75);
    var a = max(a_minor, a_major);
    if (ax > 0.0) { col = mix(col, vec3<f32>(0.9, 0.25, 0.25), ax); a = max(a, ax * 0.9); }
    if (ay > 0.0) { col = mix(col, vec3<f32>(0.3, 0.85, 0.3), ay); a = max(a, ay * 0.9); }

    let fade = 1.0 - smoothstep(0.2, 1.0, length(hit - cam) / (major * 40.0));
    a = a * fade * g.grid.y;
    if (!valid) { a = 0.0; }

    let clip = g.view_proj * vec4<f32>(hit, 1.0);
    var out: GridOut;
    out.colour = vec4<f32>(srgb_encode(col), a);
    out.depth = select(0.0, clamp(clip.z / clip.w, 0.0, 1.0), valid);
    return out;
}
