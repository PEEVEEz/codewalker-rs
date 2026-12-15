//! Texture upload (RGBA8 and BC1-BC7, with optional CPU mip generation for RGBA8).

use eframe::wgpu;

use crate::input::{TexFormat, TextureInput};

/// An uploaded texture.
pub struct GpuTexture {
    /// The texture.
    pub texture: wgpu::Texture,
    /// Default view over all mips.
    pub view: wgpu::TextureView,
    /// Source format (needed by the normal map decode mode).
    pub format: TexFormat,
    /// Width of mip 0.
    pub width: u32,
    /// Height of mip 0.
    pub height: u32,
    /// Number of mips uploaded.
    pub mip_count: u32,
    /// GPU memory of all mips (format and size; block compressed sizes are rounded up to
    /// whole 4x4 blocks).
    pub bytes: u64,
    /// Some texel of the texture has an alpha at or below CodeWalker's alpha test (0.33), so a
    /// pass that tests the alpha (`ShadowPS`) can discard pixels of it. Textures that cannot
    /// are drawn without the test. Filtering only mixes texels, so the smaller mips cannot go
    /// below the smallest texel of mip 0.
    pub can_cut: bool,
}

/// The alpha test of CodeWalker's `BasicPS` / `ShadowPS` as an 8 bit value (`a <= 0.33`).
const CUT_ALPHA: u8 = 84;

/// Memo of [`can_cut`] by texture key (a texture is sent with its pixels once, later models
/// only refer to its key).
fn cut_memo() -> &'static std::sync::Mutex<std::collections::HashMap<u64, bool>> {
    static MEMO: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, bool>>> =
        std::sync::OnceLock::new();
    MEMO.get_or_init(Default::default)
}

/// Does the input have texels the alpha test discards? A texture with a key is scanned once;
/// a reference to a key that has not been scanned counts as such (so it is tested, never wrong).
pub fn input_can_cut(input: &TextureInput) -> bool {
    let known = input
        .key
        .and_then(|k| cut_memo().lock().ok()?.get(&k).copied());
    if let Some(c) = known {
        return c;
    }
    if input.mips.is_empty() {
        return true;
    }
    let c = scan_can_cut(input);
    if let Some(k) = input.key
        && let Ok(mut m) = cut_memo().lock()
    {
        m.insert(k, c);
    }
    c
}

/// Scan mip 0 for alpha values at or below the alpha test. Block compressed data is judged by
/// its endpoints / indices (conservative: BC7 counts as having them).
fn scan_can_cut(input: &TextureInput) -> bool {
    let Some(m0) = input.mips.first() else {
        return true;
    };
    let need = input
        .format
        .mip_size(input.width.max(1), input.height.max(1));
    let d = &m0[..m0.len().min(need)];
    match input.format {
        // no alpha channel: sampling gives 1
        TexFormat::Bc4 | TexFormat::Bc5 => false,
        TexFormat::Rgba8 => d.as_chunks::<4>().0.iter().any(|p| p[3] <= CUT_ALPHA),
        TexFormat::Bc1 => d.as_chunks::<8>().0.iter().any(|b| {
            // transparent black texels exist with colour 0 <= colour 1 and the index 3
            let c0 = u16::from_le_bytes([b[0], b[1]]);
            let c1 = u16::from_le_bytes([b[2], b[3]]);
            c0 <= c1
                && b[4..8]
                    .iter()
                    .any(|&i| (0..4).any(|k| (i >> (k * 2)) & 3 == 3))
        }),
        // 4 bit alpha: 5 / 15 is above the test, 4 / 15 is not
        TexFormat::Bc2 => d
            .as_chunks::<16>()
            .0
            .iter()
            .any(|b| b[..8].iter().any(|&v| (v & 15) <= 4 || (v >> 4) <= 4)),
        TexFormat::Bc3 => d.as_chunks::<16>().0.iter().any(|b| {
            let (a0, a1) = (b[0], b[1]);
            if a0 > a1 {
                // 8 interpolated values between the endpoints: the smallest is a1
                return a1 <= CUT_ALPHA;
            }
            // 6 interpolated values and the extremes 0 and 255, picked by the indices
            if a0 <= CUT_ALPHA {
                return true;
            }
            let bits = b[2..8]
                .iter()
                .enumerate()
                .fold(0u64, |acc, (i, &v)| acc | (v as u64) << (8 * i));
            (0..16).any(|k| {
                let idx = (bits >> (3 * k)) & 7;
                // indices 2..5 mix a0 and a1 (a1 is the larger): the smallest is above a0
                idx == 6 || (idx == 1 && a1 <= CUT_ALPHA)
            })
        }),
        TexFormat::Bc7 => true,
    }
}

/// Map our format to the wgpu format.
pub fn wgpu_format(format: TexFormat, srgb: bool) -> wgpu::TextureFormat {
    use wgpu::TextureFormat as F;
    match (format, srgb) {
        (TexFormat::Rgba8, true) => F::Rgba8UnormSrgb,
        (TexFormat::Rgba8, false) => F::Rgba8Unorm,
        (TexFormat::Bc1, true) => F::Bc1RgbaUnormSrgb,
        (TexFormat::Bc1, false) => F::Bc1RgbaUnorm,
        (TexFormat::Bc2, true) => F::Bc2RgbaUnormSrgb,
        (TexFormat::Bc2, false) => F::Bc2RgbaUnorm,
        (TexFormat::Bc3, true) => F::Bc3RgbaUnormSrgb,
        (TexFormat::Bc3, false) => F::Bc3RgbaUnorm,
        (TexFormat::Bc7, true) => F::Bc7RgbaUnormSrgb,
        (TexFormat::Bc7, false) => F::Bc7RgbaUnorm,
        (TexFormat::Bc4, _) => F::Bc4RUnorm,
        (TexFormat::Bc5, _) => F::Bc5RgUnorm,
    }
}

/// Number of mips in a full chain.
pub fn full_mip_count(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

/// Box-filter downsample of an RGBA8 image to the next mip.
pub fn downsample_rgba8(src: &[u8], w: u32, h: u32) -> Vec<u8> {
    let nw = (w / 2).max(1);
    let nh = (h / 2).max(1);
    let mut out = vec![0u8; nw as usize * nh as usize * 4];
    for y in 0..nh {
        for x in 0..nw {
            let x0 = (x * 2).min(w - 1);
            let x1 = (x * 2 + 1).min(w - 1);
            let y0 = (y * 2).min(h - 1);
            let y1 = (y * 2 + 1).min(h - 1);
            for c in 0..4 {
                let px =
                    |xx: u32, yy: u32| src[(yy as usize * w as usize + xx as usize) * 4 + c] as u32;
                let sum = px(x0, y0) + px(x1, y0) + px(x0, y1) + px(x1, y1);
                out[(y as usize * nw as usize + x as usize) * 4 + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    out
}

/// Validate and complete the mip chain of an input. Returns the mips to upload
/// (borrowed or generated) or an error message.
fn prepare_mips(input: &TextureInput) -> Result<Vec<std::borrow::Cow<'_, [u8]>>, String> {
    use std::borrow::Cow;
    if input.width == 0 || input.height == 0 {
        return Err("zero sized texture".into());
    }
    if input.mips.is_empty() {
        return Err("texture has no mip data".into());
    }
    let full = full_mip_count(input.width, input.height) as usize;
    let mut mips: Vec<Cow<[u8]>> = Vec::new();
    for (i, m) in input.mips.iter().enumerate().take(full) {
        let w = (input.width >> i).max(1);
        let h = (input.height >> i).max(1);
        let need = input.format.mip_size(w, h);
        if m.len() < need {
            if i == 0 {
                return Err(format!("mip 0 too short: {} < {}", m.len(), need));
            }
            break;
        }
        mips.push(Cow::Borrowed(&m[..need]));
    }
    if input.format == TexFormat::Rgba8 && mips.len() == 1 && full > 1 {
        let (mut w, mut h) = (input.width, input.height);
        let mut prev: Vec<u8> = mips[0].to_vec();
        for _ in 1..full {
            let next = downsample_rgba8(&prev, w, h);
            w = (w / 2).max(1);
            h = (h / 2).max(1);
            mips.push(Cow::Owned(next.clone()));
            prev = next;
        }
    }
    Ok(mips)
}

/// Upload a texture. `srgb` selects sRGB sampling of colour formats.
/// Fails (with a message) on empty data, unsupported compressed formats or bad sizes.
pub fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    supports_bc: bool,
    input: &TextureInput,
    srgb: bool,
    label: &str,
) -> Result<GpuTexture, String> {
    if input.format.is_compressed() {
        if !supports_bc {
            return Err("adapter lacks TEXTURE_COMPRESSION_BC; provide RGBA8 data".into());
        }
        if !input.width.is_multiple_of(4) || !input.height.is_multiple_of(4) {
            return Err(format!(
                "compressed texture size {}x{} not a multiple of 4",
                input.width, input.height
            ));
        }
    }
    let max = device.limits().max_texture_dimension_2d;
    if input.width > max || input.height > max {
        return Err(format!(
            "texture {}x{} exceeds device limit {}",
            input.width, input.height, max
        ));
    }
    let mips = prepare_mips(input)?;
    let format = wgpu_format(input.format, srgb);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: input.width,
            height: input.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (i, data) in mips.iter().enumerate() {
        let w = (input.width >> i).max(1);
        let h = (input.height >> i).max(1);
        let (copy_w, copy_h, bytes_per_row, rows) = if input.format.is_compressed() {
            let bw = w.div_ceil(4);
            let bh = h.div_ceil(4);
            (bw * 4, bh * 4, bw * input.format.block_bytes() as u32, bh)
        } else {
            (w, h, w * 4, h)
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: i as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width: copy_w,
                height: copy_h,
                depth_or_array_layers: 1,
            },
        );
    }
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bytes = (0..mips.len())
        .map(|i| {
            input
                .format
                .mip_size((input.width >> i).max(1), (input.height >> i).max(1)) as u64
        })
        .sum();
    Ok(GpuTexture {
        texture,
        view,
        format: input.format,
        width: input.width,
        height: input.height,
        mip_count: mips.len() as u32,
        bytes,
        can_cut: input_can_cut(input),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_counts() {
        assert_eq!(full_mip_count(1, 1), 1);
        assert_eq!(full_mip_count(256, 256), 9);
        assert_eq!(full_mip_count(512, 128), 10);
        assert_eq!(full_mip_count(5, 3), 3);
    }

    #[test]
    fn mip_sizes() {
        assert_eq!(TexFormat::Rgba8.mip_size(4, 4), 64);
        assert_eq!(TexFormat::Bc1.mip_size(4, 4), 8);
        assert_eq!(TexFormat::Bc1.mip_size(1, 1), 8);
        assert_eq!(TexFormat::Bc3.mip_size(16, 8), 128);
        assert_eq!(TexFormat::Bc7.mip_size(64, 64), 16 * 16 * 16);
    }

    #[test]
    fn downsample_averages() {
        let src = vec![
            0, 0, 0, 255, 100, 100, 100, 255, //
            200, 200, 200, 255, 100, 100, 100, 255,
        ];
        let out = downsample_rgba8(&src, 2, 2);
        assert_eq!(out, vec![100, 100, 100, 255]);
    }

    #[test]
    fn rgba_mips_generated_when_single() {
        let input = TextureInput::rgba8(None, 8, 4, vec![255; 8 * 4 * 4]);
        let mips = prepare_mips(&input).unwrap();
        assert_eq!(mips.len(), 4);
        assert_eq!(mips[1].len(), 4 * 2 * 4);
        assert_eq!(mips[3].len(), 4);
    }

    #[test]
    fn short_data_is_rejected() {
        let input = TextureInput::rgba8(None, 8, 8, vec![0; 10]);
        assert!(prepare_mips(&input).is_err());
        let empty = TextureInput::cached(1);
        assert!(prepare_mips(&empty).is_err());
    }

    #[test]
    fn truncated_mip_chain_stops() {
        let input = TextureInput {
            key: None,
            width: 8,
            height: 8,
            mips: vec![vec![0; 8 * 8 * 4], vec![0; 4 * 4 * 4], vec![0; 3]],
            format: TexFormat::Rgba8,
        };
        assert_eq!(prepare_mips(&input).unwrap().len(), 2);
    }
}
