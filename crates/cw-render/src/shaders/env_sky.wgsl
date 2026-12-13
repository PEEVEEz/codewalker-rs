// Sky dome: port of CodeWalker's SkydomeVS/PS (gradient from the timecycle, mie sun glow, stars),
// the sun disc (SkySunPS) and the moon quad (SkyMoonPS), plus a procedural cloud layer.
// Colours are display space (CodeWalker renders gamma space directly), may exceed 1 in HDR mode.
// Needs common.wgsl. Group 1: sky parameters and textures.

struct SkyParams {
    azimuth_east: vec4<f32>,
    azimuth_west: vec4<f32>,
    azimuth_transition: vec4<f32>,  // rgb, w: transition position
    zenith: vec4<f32>,
    zenith_transition: vec4<f32>,
    zenith_consts: vec4<f32>,       // blend start, east blend, west blend, transition position
    misc: vec4<f32>,                // x: hdr intensity, y: starfield intensity, z: hdr enabled, w: below horizon darkening
    sun_col_hdr: vec4<f32>,         // rgb: sun colour * sun hdr
    sun_disc: vec4<f32>,            // rgb: disc colour * sun hdr, w: disc size (tangent of the radius)
    sun_consts: vec4<f32>,          // mie phase * scatter, mie scatter, range, intensity mult
    sun_dir: vec4<f32>,             // towards the sun
    moon_dir: vec4<f32>,
    moon_axis: vec4<f32>,
    moon_col: vec4<f32>,            // rgb: colour * intensity, w: intensity
    moon_params: vec4<f32>,         // x: disc size, y: moon texture present, z: starfield present, w: moon enabled
    cloud_a: vec4<f32>,             // x: enabled, y: coverage, z: scale, w: time
    cloud_light: vec4<f32>,         // rgb sunlit colour, w: opacity
    cloud_shadow: vec4<f32>,        // rgb shadowed colour, w: altitude
    cloud_wind: vec4<f32>,          // xy: wind offset
}

@group(1) @binding(0) var<uniform> sky: SkyParams;
@group(1) @binding(1) var star_tex: texture_2d<f32>;
@group(1) @binding(2) var moon_tex: texture_2d<f32>;
@group(1) @binding(3) var sky_samp: sampler;

struct SkyVsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

@vertex
fn vs_sky(@builtin(vertex_index) i: u32) -> SkyVsOut {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    var out: SkyVsOut;
    out.ndc = vec2<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0);
    out.clip = vec4<f32>(out.ndc, 0.0, 1.0);
    return out;
}

// View ray of a pixel from the rotation part of the view-projection matrix (columns 0..2 of the
// x, y and w rows). `view_ray_dir` unprojects the near plane (0.01 m) and subtracts the camera
// position, which far from the origin quantises the direction into blocks of several pixels
// (stars, sun and moon then smear into dashes).
fn sky_ray_dir(ndc: vec2<f32>) -> vec3<f32> {
    let m = g.view_proj;
    let a = vec3<f32>(m[0][0], m[0][1], m[0][3]);
    let b = vec3<f32>(m[1][0], m[1][1], m[1][3]);
    let c = vec3<f32>(m[2][0], m[2][1], m[2][3]);
    let bc = cross(b, c);
    let det = dot(a, bc);
    if (abs(det) < 1e-12) {
        return view_ray_dir_unproject(ndc); // orthographic
    }
    let r = vec3<f32>(ndc, 1.0);
    let d = vec3<f32>(dot(r, bc), dot(r, cross(c, a)), dot(r, cross(a, b))) / det;
    return normalize(d);
}

// Star map coordinates: the second uv set of the skydome mesh (skydome.ydd) is an azimuthal
// equidistant projection around the zenith turned by 45 degrees (centre (0.49, 0.497), radius
// 0.25 at the horizon); SkydomeVS samples it times 12.
fn star_uv(dir: vec3<f32>) -> vec2<f32> {
    let h = length(dir.xy);
    let n = select(vec2<f32>(0.0, 0.0), dir.xy / max(h, 1e-6), h > 1e-6);
    let r = acos(clamp(dir.z, -1.0, 1.0)) * (0.25 / 1.5707964);
    let off = r * 0.70710678 * vec2<f32>(n.y - n.x, -n.x - n.y);
    return (vec2<f32>(0.49, 0.497) + off) * 12.0;
}

// SkydomeVS: gradient colour of a direction (z up, x east).
fn sky_gradient(dir: vec3<f32>) -> vec3<f32> {
    let zc = sky.zenith_consts;
    let nz = dir.z;
    let nx = dir.x;
    let tz = abs(nz);
    var zb = clamp((tz - zc.x) / max(1.0 - zc.x, 1e-4), 0.0, 1.0);
    zb = clamp(zb / max(zc.w, 1e-4), 0.0, 1.0);
    let t = sqrt(clamp(nx * -0.5 + 0.5, 0.0, 1.0));
    let pos = max(sky.azimuth_transition.w, 1e-4);
    let w = (t - pos) / max(1.0 - pos, 1e-4);
    let west = mix(sky.azimuth_transition.rgb, sky.azimuth_west.rgb, w);
    let east = mix(sky.azimuth_east.rgb, sky.azimuth_transition.rgb, t / pos);
    let az = select(west, east, t < pos);
    let r3 = sky.zenith_transition.rgb - az;
    let zk = t * (zc.z - zc.y) + zc.y;
    let r4 = az + r3 * zk;
    let up = mix(r4, sky.zenith.rgb, zb);
    let lowk = tz / max(zc.x, 1e-4);
    let low = az + r3 * zk * lowk;
    let c = select(up, low, tz < zc.x);
    return c * sky.misc.x;
}

fn hash21(p: vec2<f32>) -> f32 {
    let q = vec3<f32>(p.x, p.y, p.x + p.y * 0.37);
    var h = fract(q * vec3<f32>(0.1031, 0.1030, 0.0973));
    h = h + dot(h, h.yzx + vec3<f32>(33.33));
    return fract((h.x + h.y) * h.z);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p0: vec2<f32>) -> f32 {
    var p = p0;
    var a = 0.5;
    var s = 0.0;
    for (var i = 0; i < 5; i = i + 1) {
        s = s + a * vnoise(p);
        p = p * 2.03 + vec2<f32>(17.1, 9.2);
        a = a * 0.5;
    }
    return s;
}

// Sky colour (without cloud and disc) for a view direction, SkydomePS.
fn sky_dome(dir: vec3<f32>, suv: vec2<f32>, sdx: vec2<f32>, sdy: vec2<f32>) -> vec3<f32> {
    let base = sky_gradient(dir);
    let cs = dot(dir, sky.sun_dir.xyz);
    let sx = sky.sun_consts.x;
    let sy = sky.sun_consts.y;
    let tt = max(abs(sy - sx * cs), 1e-4);
    let phase = (cs * cs + 1.0) / pow(tt, 1.5);
    let amount = phase * sky.sun_consts.z;
    let atten = clamp(1.0 - amount, 0.0, 1.0);
    let glow = clamp(amount, 0.0, 1.0);
    var col = base * atten + sky.sun_col_hdr.rgb * glow * sky.sun_consts.w;

    // stars
    if (sky.moon_params.z > 0.5) {
        // mip mapped like SkydomePS (Starmap.Sample): far away stars fade instead of aliasing
        var sf = textureSampleGrad(star_tex, sky_samp, suv, sdx, sdy).rgb;
        sf = clamp(sf * 2.0 - vec3<f32>(0.1), vec3<f32>(0.0), vec3<f32>(1.0));
        if (sky.misc.z < 0.5) {
            sf = sf * max(sky.misc.y, 1.25);
            if (sky.misc.x != 0.0) {
                sf = sf * clamp(1.0 / (sky.misc.x * 25.0), 0.0, 1.0);
            }
        } else {
            // SkydomePS: only the starfield intensity (not the sky hdr intensity)
            sf = sf * sky.misc.y;
        }
        col = col + sf * smoothstep(-0.05, 0.1, dir.z);
    }
    return col;
}

fn sky_clouds(dir: vec3<f32>, col: vec3<f32>) -> vec3<f32> {
    if (sky.cloud_a.x < 0.5 || dir.z < 0.01) {
        return col;
    }
    let alt = sky.cloud_shadow.w;
    let p = dir.xy / (dir.z + 0.08) * alt * 0.001;
    let uv = p * sky.cloud_a.z + sky.cloud_wind.xy;
    let cov = clamp(sky.cloud_a.y, 0.0, 1.0);
    let d0 = fbm(uv);
    let dens = smoothstep(1.0 - cov * 0.75 - 0.18, 1.0 - cov * 0.75 + 0.22, d0);
    // self shadowing towards the sun
    let sdir = normalize(sky.sun_dir.xy + vec2<f32>(0.0001, 0.0));
    let d1 = fbm(uv + sdir * 0.07);
    let lit = clamp(1.0 - (d1 - d0) * 3.5, 0.0, 1.0);
    var ccol = mix(sky.cloud_shadow.rgb, sky.cloud_light.rgb, lit);
    let horizon = smoothstep(0.0, 0.25, dir.z);
    let a = clamp(dens * sky.cloud_light.w * horizon, 0.0, 1.0);
    return mix(col, ccol * sky.misc.x, a);
}

fn sky_color(dir: vec3<f32>, suv: vec2<f32>, sdx: vec2<f32>, sdy: vec2<f32>) -> vec3<f32> {
    var col: vec3<f32>;
    if (dir.z >= 0.0) {
        col = sky_dome(dir, suv, sdx, sdy);
        col = sky_clouds(dir, col);
    } else {
        // below the horizon: the horizon colour fading to dark
        let h = vec3<f32>(dir.x, dir.y, 0.0);
        let hn = normalize(h + vec3<f32>(1e-5, 0.0, 0.0));
        let hc = sky_gradient(hn);
        col = hc * mix(1.0, sky.misc.w, smoothstep(0.0, 0.3, -dir.z));
    }

    // sun disc
    let cs = dot(dir, sky.sun_dir.xyz);
    if (cs > 0.0 && dir.z > -0.02) {
        let sn = sqrt(max(1.0 - cs * cs, 0.0)) / max(cs, 1e-4);
        let r = sky.sun_disc.w;
        let edge = smoothstep(r, r * 0.9, sn);
        col = mix(col, sky.sun_disc.rgb, edge);
    }

    // moon
    let mc = dot(dir, sky.moon_dir.xyz);
    if (sky.moon_params.w > 0.5 && mc > 0.0) {
        let f = sky.moon_dir.xyz;
        let up0 = sky.moon_axis.xyz;
        let rgt = normalize(cross(up0, f) + vec3<f32>(1e-6, 0.0, 0.0));
        let upv = cross(f, rgt);
        let pp = dir / mc - f;
        let size = max(sky.moon_params.x, 1e-4);
        let l = vec2<f32>(dot(pp, rgt), dot(pp, upv)) / size;
        if (abs(l.x) < 1.0 && abs(l.y) < 1.0) {
            let uv = l * 0.5 + vec2<f32>(0.5, 0.5);
            var m = vec4<f32>(0.9, 0.9, 0.9, 1.0);
            if (sky.moon_params.y > 0.5) {
                m = textureSampleLevel(moon_tex, sky_samp, vec2<f32>(uv.x, 1.0 - uv.y), 0.0);
            } else {
                m.a = smoothstep(1.0, 0.9, length(l));
            }
            col = mix(col, sky.moon_col.rgb * m.rgb, m.a * clamp(sky.moon_col.w * 4.0, 0.0, 1.0));
        }
    }
    return col;
}

@fragment
fn fs_sky(in: SkyVsOut) -> @location(0) vec4<f32> {
    let dir = sky_ray_dir(in.ndc);
    let suv = star_uv(dir);
    var c = sky_color(dir, suv, dpdx(suv), dpdy(suv));
    if (sky.misc.z > 0.5) {
        // HDR: raw values, tone mapped with eye adaptation by the post pass (post.rs)
        return vec4<f32>(max(c, vec3<f32>(0.0)), 1.0);
    }
    // display space values: the target already holds encoded colours
    return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
