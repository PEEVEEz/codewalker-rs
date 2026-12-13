//! GPU memory accounting: byte counts of models and textures, shared textures freed by the LRU
//! budget only when no model uses them, references to evicted textures reported. Skips when no GPU
//! adapter exists.

use cw_render::wgpu;
use cw_render::{MaterialInput, MeshInput, ModelInput, Renderer, TextureInput};
use glam::{Vec2, Vec3};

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

/// 64x64 RGBA8: mips 64..1 (7 levels), 4 bytes per pixel.
const TEX_BYTES: u64 = (64 * 64 + 32 * 32 + 16 * 16 + 8 * 8 + 4 * 4 + 2 * 2 + 1) * 4;

fn tex(key: Option<u64>) -> TextureInput {
    TextureInput::rgba8(key, 64, 64, vec![200u8; 64 * 64 * 4])
}

fn model(diffuse: Option<TextureInput>) -> ModelInput {
    ModelInput {
        meshes: vec![MeshInput {
            positions: vec![
                Vec3::new(-1.0, 0.0, -1.0),
                Vec3::new(1.0, 0.0, -1.0),
                Vec3::new(1.0, 0.0, 1.0),
                Vec3::new(-1.0, 0.0, 1.0),
            ],
            uvs: vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
            indices: vec![0, 1, 2, 0, 2, 3],
            material: MaterialInput {
                diffuse,
                ..Default::default()
            },
            ..Default::default()
        }],
    }
}

#[test]
fn shared_textures_are_counted_once_and_freed_only_when_unused() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let base = r.gpu_memory();
    assert_eq!((base.models, base.textures, base.total()), (0, 0, 0));

    // two models share a keyed texture
    let a = r.upload_model(&model(Some(tex(Some(7)))));
    let b = r.upload_model(&model(Some(TextureInput::cached(7))));
    let m = r.gpu_memory();
    assert_eq!((m.models, m.textures), (2, 1));
    assert_eq!(m.texture_bytes, TEX_BYTES);
    assert_eq!(m.idle_textures, 0);
    // buffers, no texture: the same for both
    assert!(r.model_bytes(a).unwrap() > 0);
    assert_eq!(r.model_bytes(a), r.model_bytes(b));
    assert_eq!(
        m.model_bytes,
        r.model_bytes(a).unwrap() + r.model_bytes(b).unwrap()
    );
    assert!(r.take_missing_textures().is_empty());

    // a private (unkeyed) texture counts in its model
    let p = r.upload_model(&model(Some(tex(None))));
    assert_eq!(
        r.model_bytes(p).unwrap(),
        r.model_bytes(a).unwrap() + TEX_BYTES
    );
    assert_eq!(r.gpu_memory().textures, 1);
    r.remove_model(p);

    // a budget of zero evicts nothing a model still uses
    r.set_texture_budget(0);
    assert!(r.trim_textures().is_empty());
    r.remove_model(a);
    assert!(r.trim_textures().is_empty());
    assert_eq!(r.gpu_memory().textures, 1);
    // the last user goes: the texture is idle and the budget frees it
    r.remove_model(b);
    let m = r.gpu_memory();
    assert_eq!((m.models, m.model_bytes), (0, 0));
    assert_eq!((m.textures, m.idle_textures), (1, 1));
    assert_eq!(r.trim_textures(), vec![7]);
    let m = r.gpu_memory();
    assert_eq!((m.textures, m.texture_bytes, m.textures_evicted), (0, 0, 1));
    assert!(!r.has_texture(7));
}

#[test]
fn a_reference_to_an_evicted_texture_is_reported_and_draws_a_placeholder() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    r.set_texture_budget(0);
    // nothing cached under 9: the model gets the placeholder and the key is reported
    let id = r.upload_model(&model(Some(TextureInput::cached(9))));
    assert!(r.has_model(id));
    assert_eq!(r.take_missing_textures(), vec![9]);
    assert!(r.take_missing_textures().is_empty());
    assert_eq!(r.gpu_memory().textures, 0);
}

#[test]
fn least_recently_used_idle_texture_goes_first() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    let ids: Vec<_> = (1..=3u64)
        .map(|k| r.upload_model(&model(Some(tex(Some(k))))))
        .collect();
    for id in ids {
        r.remove_model(id);
    }
    assert_eq!(r.gpu_memory().idle_textures, 3);
    // touch texture 1 through a new model that is removed again: now 2 and 3 are older
    let again = r.upload_model(&model(Some(TextureInput::cached(1))));
    r.remove_model(again);
    r.set_texture_budget(TEX_BYTES * 2);
    // 3 textures over 2: evicts down to 90 % of the budget, so two go, the newest stays
    let evicted = r.trim_textures();
    assert_eq!(evicted, vec![2, 3]);
    assert!(r.has_texture(1));
}

#[test]
fn a_reference_before_the_pixels_in_the_same_model_is_not_missing() {
    let Some(mut r) = headless() else {
        eprintln!("no wgpu adapter; skipping");
        return;
    };
    // the converter put the pixels on the second mesh and a cached reference on the first one
    let mut m = model(Some(TextureInput::cached(5)));
    let mut second = model(Some(tex(Some(5)))).meshes.remove(0);
    second.positions.iter_mut().for_each(|p| p.y += 1.0);
    m.meshes.push(second);
    let id = r.upload_model(&m);
    assert!(r.has_model(id));
    assert!(r.has_texture(5));
    assert!(r.take_missing_textures().is_empty());
    assert_eq!(r.gpu_memory().textures, 1);
}
