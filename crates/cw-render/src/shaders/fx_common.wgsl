// Per-frame values shared by the world effects (water, grass, lights). Needs common.wgsl first.
// group 1 (water, lights) / group 2 (grass): fx globals

struct FxGlobals {
    // x: time (seconds), y: night factor (0 day .. 1 night), zw: wind direction * strength
    time: vec4<f32>,
    // rgb: water colour (linear), w: water opacity
    water: vec4<f32>,
    // x: light size multiplier, y: grass sway multiplier
    params: vec4<f32>,
    // render mode of the grass: x 0 = regular shading, else 1 + kind (0 single texture, 1 tangents,
    // 2 vertex colour, 3 texture coordinates), y colour / texcoord index, z texture sampler, w
    // texcoord set of the single texture mode
    mode: vec4<f32>,
}
