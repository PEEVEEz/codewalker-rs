// Per-frame values shared by the world effects (water, grass, lights). Needs common.wgsl first.
// group 1 (water, lights) / group 2 (grass): fx globals

struct FxGlobals {
    // x: time (seconds), y: night factor (0 day .. 1 night), zw: wind direction * strength
    time: vec4<f32>,
    // rgb: water colour (linear), w: water opacity
    water: vec4<f32>,
    // x: light size multiplier, y: grass sway multiplier
    params: vec4<f32>,
}
