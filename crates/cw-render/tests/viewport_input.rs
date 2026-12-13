//! Drives a real egui context with synthetic input events and checks that the viewport
//! navigation behaves like CodeWalker (held keys move continuously, keyboard focus rules,
//! left-drag rotation, wheel zoom). Skips when no GPU adapter exists.

use cw_render::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};
use cw_render::wgpu;
use cw_render::{Renderer, Scene, Viewport3d};
use glam::Vec3;

fn headless() -> Option<Renderer> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: cw_render::optional_features() & adapter.features(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some(Renderer::from_device(device, queue))
}

struct Harness {
    ctx: egui::Context,
    vp: Viewport3d,
    r: Renderer,
    scene: Scene,
    text: String,
    time: f64,
    text_rect: Rect,
    view_rect: Rect,
    moving: bool,
    keyboard_active: bool,
}

const DT: f64 = 1.0 / 60.0;

impl Harness {
    fn frame(&mut self, events: Vec<Event>) {
        self.time += DT;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(700.0, 400.0))),
            time: Some(self.time),
            predicted_dt: DT as f32,
            events,
            focused: true,
            ..Default::default()
        };
        let Harness {
            ctx,
            vp,
            r,
            scene,
            text,
            text_rect,
            view_rect,
            moving,
            keyboard_active,
            ..
        } = self;
        let full = ctx.run_ui(raw, |ui| {
            ui.horizontal(|ui| {
                let t = ui.add(egui::TextEdit::singleline(text).desired_width(150.0));
                *text_rect = t.rect;
                let out = vp.show_sized(ui, egui::vec2(400.0, 300.0), r, scene);
                *view_rect = out.rect;
                *moving = out.moving;
                *keyboard_active = out.keyboard_active;
            });
        });
        full.drop_without_applying_deltas();
    }

    fn click(&mut self, p: Pos2) {
        self.frame(vec![Event::PointerMoved(p)]);
        self.frame(vec![Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        self.frame(vec![Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
    }
}

fn key(k: Key, pressed: bool) -> Event {
    Event::Key {
        key: k,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn codewalker_navigation_through_egui() {
    let Some(r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let mut h = Harness {
        ctx: egui::Context::default(),
        vp: Viewport3d::fly(Vec3::new(0.0, 0.0, 100.0)),
        r,
        scene: Scene::default(),
        text: String::new(),
        time: 0.0,
        text_rect: Rect::NOTHING,
        view_rect: Rect::NOTHING,
        moving: false,
        keyboard_active: false,
    };
    h.frame(vec![]);
    h.frame(vec![]);
    let centre = h.view_rect.center();
    let text_pos = h.text_rect.center();
    assert!(h.view_rect.width() > 300.0);

    // hover the view, hold W for 30 frames: ~0.5 s at 50 m/s = ~25 m north
    h.frame(vec![Event::PointerMoved(centre)]);
    let start = h.vp.camera.target;
    h.frame(vec![key(Key::W, true)]);
    assert!(h.keyboard_active && h.moving);
    for _ in 0..29 {
        h.frame(vec![]); // no events: the key is still held
    }
    let moved = h.vp.camera.target - start;
    assert!(moved.y > 20.0 && moved.y < 30.0, "moved {moved:?}");
    assert!(moved.x.abs() < 1e-3);
    h.frame(vec![key(Key::W, false)]);
    let p = h.vp.camera.target;
    h.frame(vec![]);
    assert_eq!(h.vp.camera.target, p, "stops when released");

    // pointer outside a never-clicked view: no keyboard
    h.frame(vec![Event::PointerMoved(Pos2::new(5.0, 390.0))]);
    h.frame(vec![key(Key::D, true)]);
    h.frame(vec![]);
    assert!(!h.keyboard_active);
    assert_eq!(h.vp.camera.target, p);
    h.frame(vec![key(Key::D, false)]);

    // after clicking the view it keeps the keyboard when the pointer leaves
    h.click(centre);
    h.frame(vec![Event::PointerMoved(Pos2::new(5.0, 390.0))]);
    h.frame(vec![key(Key::D, true)]);
    for _ in 0..5 {
        h.frame(vec![]);
    }
    assert!(h.keyboard_active);
    assert!(h.vp.camera.target.x > p.x + 1.0, "D strafes right (east)");
    h.frame(vec![key(Key::D, false)]);

    // typing in a text field does not move the camera
    h.click(text_pos);
    let p = h.vp.camera.target;
    h.frame(vec![key(Key::W, true), Event::Text("w".into())]);
    h.frame(vec![]);
    h.frame(vec![key(Key::W, false)]);
    assert!(!h.keyboard_active);
    assert_eq!(h.vp.camera.target, p);
    assert_eq!(h.text, "w");

    // clicking the view takes the focus away from the text field again
    h.click(centre);
    h.frame(vec![key(Key::S, true)]);
    h.frame(vec![]);
    h.frame(vec![key(Key::S, false)]);
    assert!(h.vp.camera.target.y < p.y, "S moves backwards");
    assert!(!h.ctx.text_edit_focused());

    // left drag 100 px to the right turns right by 100 * 0.005 rad
    let yaw0 = h.vp.camera.target_yaw;
    h.frame(vec![Event::PointerButton {
        pos: centre,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    for i in 1..=10 {
        h.frame(vec![Event::PointerMoved(
            centre + egui::vec2(10.0 * i as f32, 0.0),
        )]);
    }
    h.frame(vec![Event::PointerButton {
        pos: centre + egui::vec2(100.0, 0.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(
        (h.vp.camera.target_yaw - (yaw0 - 0.5)).abs() < 1e-3,
        "yaw {} -> {}",
        yaw0,
        h.vp.camera.target_yaw
    );
    for _ in 0..120 {
        h.frame(vec![]);
    }
    assert!(
        (h.vp.camera.yaw - h.vp.camera.target_yaw).abs() < 1e-3,
        "smoothing converges"
    );

    // mouse wheel: one notch away from the user zooms in by 1/1.1
    h.frame(vec![Event::PointerMoved(centre)]);
    let d0 = h.vp.camera.target_distance;
    h.frame(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    }]);
    assert!((h.vp.camera.target_distance - d0 / 1.1).abs() < 1e-4);
}
