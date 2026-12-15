//! Standalone check of the renderer: `cargo run -p cw-render --example viewer`
//!
//! Orbit mode: left drag rotates, right/middle drag pans, scroll zooms.
//! Fly mode: right drag looks, WASD/QE moves, Shift boosts, scroll changes the speed.
//! Left click picks an instance (bounding box).

use cw_render::egui;
use cw_render::{
    AlphaMode, Camera, CameraMode, Instance, MaterialInput, MeshInput, ModelId, ModelInput,
    Renderer, Scene, Shading, TextureInput, Viewport3d,
};
use glam::{Mat4, Vec2, Vec3};

struct App {
    renderer: Renderer,
    orbit: Viewport3d,
    scene: Scene,
    cube: ModelId,
    pyramid: ModelId,
    picked: Option<usize>,
    spin: bool,
    time: f32,
}

fn checker(size: u32, cell: u32, a: [u8; 3], b: [u8; 3]) -> Vec<u8> {
    let mut v = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let c = if ((x / cell) + (y / cell)).is_multiple_of(2) {
                a
            } else {
                b
            };
            v.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    v
}

fn cube_mesh(material: MaterialInput) -> MeshInput {
    let mut m = MeshInput {
        material,
        ..Default::default()
    };
    // (normal, u axis, v axis)
    let faces = [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (-Vec3::X, -Vec3::Y, Vec3::Z),
        (Vec3::Y, -Vec3::X, Vec3::Z),
        (-Vec3::Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (-Vec3::Z, Vec3::X, -Vec3::Y),
    ];
    for (n, u, v) in faces {
        let base = m.positions.len() as u32;
        for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            m.positions.push(n + u * su + v * sv);
            m.normals.push(n);
            m.uvs.push(Vec2::new((su + 1.0) * 0.5, (1.0 - sv) * 0.5));
            m.colours.push([255, 255, 255, 255]);
        }
        m.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    m
}

fn pyramid_mesh() -> MeshInput {
    let apex = Vec3::new(0.0, 0.0, 1.5);
    let c = [
        Vec3::new(-1.0, -1.0, 0.0),
        Vec3::new(1.0, -1.0, 0.0),
        Vec3::new(1.0, 1.0, 0.0),
        Vec3::new(-1.0, 1.0, 0.0),
    ];
    let mut m = MeshInput::default();
    for i in 0..4 {
        let (a, b) = (c[i], c[(i + 1) % 4]);
        let base = m.positions.len() as u32;
        m.positions.extend_from_slice(&[a, b, apex]);
        m.uvs.extend_from_slice(&[
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(0.5, 1.0),
        ]);
        let col = [
            [255, 120, 120, 255],
            [120, 255, 120, 255],
            [120, 120, 255, 255],
            [255, 255, 120, 255],
        ][i];
        m.colours.extend_from_slice(&[col, col, col]);
        m.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }
    // normals left empty on purpose: generated on upload
    m
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let rs = cc.wgpu_render_state.as_ref().expect("wgpu backend");
        let mut renderer = Renderer::new(rs);
        println!(
            "adapter: {:?} | supports_bc={} polygon_line={}",
            rs.adapter.get_info().name,
            renderer.supports_bc(),
            renderer.supports_polygon_line()
        );

        let tex = TextureInput::rgba8(
            Some(1),
            128,
            128,
            checker(128, 16, [230, 230, 230], [60, 90, 200]),
        );
        let cube = renderer.upload_model(&ModelInput {
            meshes: vec![cube_mesh(MaterialInput {
                diffuse: Some(tex),
                ..Default::default()
            })],
        });
        // shares the cached texture by key
        let pyramid = renderer.upload_model(&ModelInput {
            meshes: vec![{
                let mut m = pyramid_mesh();
                m.material.diffuse = Some(TextureInput::cached(1));
                m
            }],
        });
        // semi-transparent pane (blend) and cutout fence in one model
        let fence_tex = {
            let mut px = checker(32, 4, [255, 255, 255], [0, 0, 0]);
            for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                if p[0] == 0 && (i % 7) < 7 {
                    p[3] = 0;
                }
            }
            TextureInput::rgba8(Some(2), 32, 32, px)
        };
        let fence = renderer.upload_model(&ModelInput {
            meshes: vec![MeshInput {
                positions: vec![
                    Vec3::new(-2.0, 0.0, 0.0),
                    Vec3::new(2.0, 0.0, 0.0),
                    Vec3::new(2.0, 0.0, 2.0),
                    Vec3::new(-2.0, 0.0, 2.0),
                ],
                uvs: vec![
                    Vec2::new(0.0, 1.0),
                    Vec2::new(2.0, 1.0),
                    Vec2::new(2.0, 0.0),
                    Vec2::new(0.0, 0.0),
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
                material: MaterialInput {
                    diffuse: Some(fence_tex),
                    alpha_mode: AlphaMode::Cutout,
                    ..Default::default()
                },
                ..Default::default()
            }],
        });
        let glass = renderer.upload_model(&ModelInput {
            meshes: vec![MeshInput {
                positions: vec![
                    Vec3::new(-1.5, 0.0, 0.0),
                    Vec3::new(1.5, 0.0, 0.0),
                    Vec3::new(1.5, 0.0, 2.5),
                    Vec3::new(-1.5, 0.0, 2.5),
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
                material: MaterialInput {
                    alpha_mode: AlphaMode::Blend,
                    tint: [0.3, 0.7, 1.0, 0.4],
                    ..Default::default()
                },
                ..Default::default()
            }],
        });

        let mut scene = Scene::default();
        scene.instances.push(Instance::new(
            cube,
            Mat4::from_translation(Vec3::new(0.0, 0.0, 1.0)),
        ));
        scene.instances.push(Instance::new(
            pyramid,
            Mat4::from_translation(Vec3::new(4.0, 0.0, 0.0)),
        ));
        scene.instances.push(Instance::new(
            fence,
            Mat4::from_translation(Vec3::new(-5.0, 3.0, 0.0)),
        ));
        scene.instances.push(Instance::new(
            glass,
            Mat4::from_translation(Vec3::new(-5.0, 5.0, 0.0)),
        ));
        // a field of cubes to exercise instancing and culling
        for i in 0..40 {
            for j in 0..40 {
                if i % 10 == 0 && j % 10 == 0 {
                    continue;
                }
                let p = Vec3::new(20.0 + i as f32 * 5.0, -100.0 + j as f32 * 5.0, 0.5);
                let mut inst = Instance::new(
                    cube,
                    Mat4::from_translation(p) * Mat4::from_scale(Vec3::splat(0.5)),
                );
                inst.tint = [1.0, 0.8 + 0.2 * ((i + j) % 2) as f32, 0.8, 1.0];
                scene.instances.push(inst);
            }
        }
        // debug lines: axes + bounding box + path, and a translucent triangle
        scene.add_line(Vec3::ZERO, Vec3::X * 5.0, [255, 60, 60, 255]);
        scene.add_line(Vec3::ZERO, Vec3::Y * 5.0, [60, 255, 60, 255]);
        scene.add_line(Vec3::ZERO, Vec3::Z * 5.0, [80, 120, 255, 255]);
        scene.add_aabb_lines(
            &cw_render::Aabb::new(Vec3::new(-1.0, -1.0, 0.0), Vec3::new(1.0, 1.0, 2.0)),
            [255, 255, 0, 255],
        );
        scene.add_path(
            &[
                Vec3::new(-8.0, -8.0, 0.2),
                Vec3::new(-3.0, -8.0, 2.0),
                Vec3::new(3.0, -6.0, 0.5),
                Vec3::new(8.0, -8.0, 3.0),
            ],
            [0, 255, 255, 255],
        );
        scene.add_triangle(
            Vec3::new(8.0, 4.0, 0.1),
            Vec3::new(14.0, 4.0, 0.1),
            Vec3::new(11.0, 9.0, 3.0),
            [255, 40, 40, 140],
        );
        scene.overlay_lines.push(cw_render::LineVertex::new(
            Vec3::new(0.0, 0.0, 3.0),
            [255, 0, 255, 255],
        ));
        scene.overlay_lines.push(cw_render::LineVertex::new(
            Vec3::new(4.0, 0.0, 3.0),
            [255, 0, 255, 255],
        ));

        let mut orbit = Viewport3d::new(Camera::orbit(Vec3::new(0.0, 0.0, 1.0), 14.0));
        orbit.camera.frame_aabb(&cw_render::Aabb::new(
            Vec3::new(-6.0, -6.0, 0.0),
            Vec3::new(8.0, 8.0, 3.0),
        ));

        Self {
            renderer,
            orbit,
            scene,
            cube,
            pyramid,
            picked: None,
            spin: true,
            time: 0.0,
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dt = ctx.input(|i| i.stable_dt);
        if self.spin {
            self.time += dt;
            self.scene.instances[0].transform = Mat4::from_translation(Vec3::new(0.0, 0.0, 1.0))
                * Mat4::from_rotation_z(self.time * 0.5);
            ctx.request_repaint();
        }

        egui::Panel::left("controls").show(ui, |ui| {
            ui.heading("cw-render viewer");
            let o = &mut self.orbit.options;
            ui.checkbox(&mut o.wireframe, "wireframe");
            ui.checkbox(&mut o.show_grid, "grid");
            ui.checkbox(&mut o.show_sky, "sky");
            ui.checkbox(&mut o.textured, "textures");
            ui.checkbox(&mut o.vertex_colours, "vertex colours");
            ui.checkbox(&mut o.backface_cull, "cull back faces");
            ui.checkbox(&mut self.spin, "spin cube");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut o.shading, Shading::Lit, "lit");
                ui.selectable_value(&mut o.shading, Shading::Unlit, "unlit");
                ui.selectable_value(&mut o.shading, Shading::Normals, "normals");
            });
            let mut fly = self.orbit.camera.mode == CameraMode::Fly;
            if ui
                .checkbox(&mut fly, "fly camera (WASD, right-drag)")
                .changed()
            {
                self.orbit.camera.set_mode(if fly {
                    CameraMode::Fly
                } else {
                    CameraMode::Orbit
                });
            }
            ui.separator();
            let s = self.renderer.stats;
            ui.label(format!(
                "drawn {} / culled {}",
                s.instances_drawn, s.instances_culled
            ));
            ui.label(format!("draw calls {}  tris {}", s.draw_calls, s.triangles));
            ui.label(format!("textures cached {}", self.renderer.texture_count()));
            ui.label(format!(
                "models {} (cube {:?}, pyramid {:?})",
                self.renderer.model_count(),
                self.cube,
                self.pyramid
            ));
            if let Some(i) = self.picked {
                ui.label(format!("picked instance {i}"));
            }
        });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let out = self.orbit.show(ui, &mut self.renderer, &self.scene);
                if let Some(ray) = out.clicked_ray {
                    for inst in &mut self.scene.instances {
                        inst.selected = false;
                    }
                    self.picked = self.renderer.pick(&self.scene, &ray).map(|(i, _)| i);
                    if let Some(i) = self.picked {
                        self.scene.instances[i].selected = true;
                    }
                }
            });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: cw_render::wgpu_configuration(),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 700.0])
            .with_title("cw-render viewer"),
        ..Default::default()
    };
    eframe::run_native(
        "cw-render viewer",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
