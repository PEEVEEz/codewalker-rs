//! The per-frame description of what to draw.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use crate::aabb::Aabb;

/// Handle of an uploaded model (see [`Renderer::upload_model`](crate::Renderer::upload_model)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelId(pub u32);

/// One placed model.
#[derive(Clone, Copy, Debug)]
pub struct Instance {
    /// Model to draw.
    pub model: ModelId,
    /// Model -> world transform.
    pub transform: Mat4,
    /// Linear RGBA multiplier.
    pub tint: [f32; 4],
    /// Draw highlighted (and with a selection box if enabled in the view options).
    pub selected: bool,
    /// Row of the tint palette used by tinted materials (the entity's `tintValue`).
    pub tint_index: u32,
    /// Drawn into the sun shadow map (CodeWalker `CastShadow`: entities inside interiors do not
    /// cast sun shadows).
    pub cast_shadow: bool,
}

impl Instance {
    /// Instance with white tint, not selected.
    pub fn new(model: ModelId, transform: Mat4) -> Self {
        Self {
            model,
            transform,
            tint: [1.0; 4],
            selected: false,
            tint_index: 0,
            cast_shadow: true,
        }
    }
}

/// Vertex of debug lines and debug triangles.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct LineVertex {
    /// World position.
    pub position: [f32; 3],
    /// RGBA8 colour (sRGB encoded, straight alpha).
    pub color: [u8; 4],
}

impl LineVertex {
    /// New vertex.
    pub fn new(position: Vec3, color: [u8; 4]) -> Self {
        Self {
            position: position.to_array(),
            color,
        }
    }
}

/// Vertex of the transform widget overlay (`WidgetShaderVertex` of CodeWalker, plus the cull value
/// the arc vertex shader computes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct WidgetVertex {
    /// World position.
    pub position: [f32; 3],
    /// Pixels with an interpolated value below -0.18 are discarded (1 = never culled).
    pub cull: f32,
    /// Display colour (what ends up in the image), straight alpha.
    pub color: [f32; 4],
}

impl WidgetVertex {
    /// New vertex that is never culled.
    pub fn new(position: Vec3, color: [f32; 4]) -> Self {
        Self {
            position: position.to_array(),
            cull: 1.0,
            color,
        }
    }
}

/// The transform widget (CodeWalker `Widget`): drawn after tone mapping on top of the image, unlit,
/// with colours exactly as given. Lines first, then the triangles over them.
#[derive(Clone, Debug, Default)]
pub struct WidgetOverlay {
    /// Line list (pairs of vertices).
    pub lines: Vec<WidgetVertex>,
    /// Triangle list, alpha blended.
    pub triangles: Vec<WidgetVertex>,
    /// Triangle list drawn after the lines and before [`Self::triangles`]: the thick versions
    /// of the lines and the faint plane handles.
    pub ribbons: Vec<WidgetVertex>,
    /// Test against the widget's own depth (position and scale widgets); the rotation widget draws
    /// without depth test.
    pub depth_test: bool,
}

impl WidgetOverlay {
    /// Remove everything.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.triangles.clear();
        self.ribbons.clear();
        self.depth_test = false;
    }

    /// True when there is nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.triangles.is_empty() && self.ribbons.is_empty()
    }
}

/// Everything to draw in one view.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// Model instances.
    pub instances: Vec<Instance>,
    /// Debug line list (pairs of vertices), depth tested.
    pub lines: Vec<LineVertex>,
    /// Debug line list drawn on top of everything (no depth test).
    pub overlay_lines: Vec<LineVertex>,
    /// Debug triangle list (triples of vertices) with alpha, depth tested, not depth written
    /// (collision, navmesh, ...).
    pub triangles: Vec<LineVertex>,
    /// The transform widget, drawn last on the displayed image.
    pub widget: WidgetOverlay,
}

impl Scene {
    /// Empty the scene (keeps allocations).
    pub fn clear(&mut self) {
        self.instances.clear();
        self.lines.clear();
        self.overlay_lines.clear();
        self.triangles.clear();
        self.widget.clear();
    }

    /// Add the 12 edges of a box.
    pub fn add_aabb_lines(&mut self, b: &Aabb, color: [u8; 4]) {
        for (a, c) in b.edges() {
            self.lines.push(LineVertex::new(a, color));
            self.lines.push(LineVertex::new(c, color));
        }
    }

    /// Add the 12 edges of a box placed by `transform`.
    pub fn add_box_lines(&mut self, b: &Aabb, transform: &Mat4, color: [u8; 4]) {
        for (a, c) in b.edges() {
            self.lines
                .push(LineVertex::new(transform.transform_point3(a), color));
            self.lines
                .push(LineVertex::new(transform.transform_point3(c), color));
        }
    }

    /// Add one line segment.
    pub fn add_line(&mut self, a: Vec3, b: Vec3, color: [u8; 4]) {
        self.lines.push(LineVertex::new(a, color));
        self.lines.push(LineVertex::new(b, color));
    }

    /// Add a poly-line (connected segments).
    pub fn add_path(&mut self, points: &[Vec3], color: [u8; 4]) {
        for w in points.windows(2) {
            self.add_line(w[0], w[1], color);
        }
    }

    /// Add one debug triangle.
    pub fn add_triangle(&mut self, a: Vec3, b: Vec3, c: Vec3, color: [u8; 4]) {
        self.triangles.push(LineVertex::new(a, color));
        self.triangles.push(LineVertex::new(b, color));
        self.triangles.push(LineVertex::new(c, color));
    }
}
