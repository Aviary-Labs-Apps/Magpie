//! Viewport geometry math, shader uniform layout, row packing, and
//! reference YUV-to-RGB color conversion helpers.

/// Row alignment used by `wgpu` for texture and buffer uploads
/// (`wgpu::COPY_BYTES_PER_ROW_ALIGNMENT`).
pub const COPY_BYTES_PER_ROW_ALIGNMENT: usize = 256;

/// A rectangle in viewport pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoRect {
    /// Left edge in viewport pixels.
    pub x: f32,
    /// Top edge in viewport pixels.
    pub y: f32,
    /// Width in viewport pixels.
    pub width: f32,
    /// Height in viewport pixels.
    pub height: f32,
}

/// Computes an aspect-preserving rect that centers `frame_w` x `frame_h`
/// inside `bounds_w` x `bounds_h`, never stretching or cropping.
///
/// Returns an all-zero rect when any bound is zero, negative, or
/// non-finite, or when the frame has zero dimensions.
pub fn compute_aspect_fit_rect(
    bounds_w: f32,
    bounds_h: f32,
    frame_w: u32,
    frame_h: u32,
) -> VideoRect {
    if !bounds_w.is_finite()
        || !bounds_h.is_finite()
        || bounds_w <= 0.0
        || bounds_h <= 0.0
        || frame_w == 0
        || frame_h == 0
    {
        return VideoRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
    }
    let scale = (bounds_w / (frame_w as f32)).min(bounds_h / (frame_h as f32));
    let width = (frame_w as f32) * scale;
    let height = (frame_h as f32) * scale;
    VideoRect {
        x: (bounds_w - width) / 2.0,
        y: (bounds_h - height) / 2.0,
        width,
        height,
    }
}

/// Supported color conversion matrices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorMatrix {
    /// BT.709 matrix (default).
    #[default]
    Bt709,
    /// BT.601 matrix.
    Bt601,
}

/// Shader uniform block, laid out to match the WGSL `struct ShaderUniforms`.
///
/// The total size is 80 bytes (multiple of 16) so it can be uploaded as a
/// single 16-byte-aligned uniform buffer.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ShaderUniforms {
    /// `0 = Yuv420p`, `1 = Nv12`.
    pub format: u32,
    /// `0 = Limited`, `1 = Full`.
    pub color_range: u32,
    /// `0 = BT.709`, `1 = BT.601`.
    pub color_matrix: u32,
    /// Corner radius in pixels; `0.0` means no corner clipping.
    pub corner_radius_px: f32,
    /// Top-left corner of the video rect in viewport pixels.
    pub rect_origin_px: [f32; 2],
    /// Size of the video rect in viewport pixels.
    pub rect_size_px: [f32; 2],
    /// Viewport size in pixels.
    pub viewport_size_px: [f32; 2],
    /// UV scale factor for stride handling.
    pub uv_scale: [f32; 2],
    /// Background color as linear RGBA floats.
    pub bg_color: [f32; 4],
    /// `1` when the render target is sRGB, `0` when UNORM.
    pub convert_srgb_to_linear: u32,
    /// Padding to keep the struct 16-byte aligned.
    pub _pad: [u32; 3],
}

/// Packs plane rows, stripping excess `src_stride > row_bytes` and
/// aligning each row to `dst_align` bytes (256 for `queue.write_texture`).
pub fn pack_rows_padded(
    src: &[u8],
    row_bytes: usize,
    src_stride: usize,
    height: usize,
    dst_align: usize,
) -> Vec<u8> {
    let align = if dst_align == 0 { 1 } else { dst_align };
    let mut out = Vec::new();
    for row in 0..height {
        let start = match row.checked_mul(src_stride) {
            Some(start) => start,
            None => break,
        };
        if start >= src.len() {
            break;
        }
        let end = (start.saturating_add(row_bytes)).min(src.len());
        out.extend_from_slice(&src[start..end]);
        while out.len() % align != 0 {
            out.push(0);
        }
    }
    out
}

/// Converts an sRGB `u32` color (R in bits 23..16, G in bits 15..8,
/// B in bits 7..0) to linear-light RGBA floats.
pub fn rgb_u32_to_linear_rgba(rgb: u32) -> [f32; 4] {
    let r = srgb_to_linear(((rgb >> 16) & 0xFF) as f32 / 255.0);
    let g = srgb_to_linear(((rgb >> 8) & 0xFF) as f32 / 255.0);
    let b = srgb_to_linear((rgb & 0xFF) as f32 / 255.0);
    [r, g, b, 1.0]
}

/// Converts an sRGB-encoded value in `0..=1` to linear light.
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn clamp_unit(value: f64) -> f32 {
    if value < 0.0 {
        0.0
    } else if value > 1.0 {
        1.0
    } else {
        value as f32
    }
}

fn srgb_encode_linear(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn yuv_linear_rgb(y: u8, u: u8, v: u8, color_range: u32, color_matrix: u32) -> [f32; 3] {
    // Range expansion: limited range offsets Y by 16/255 and scales the
    // chroma offset by 255/224; full range centers chroma on 0.5.
    let (y_lin, u_off, v_off) = if color_range == 0 {
        (
            (f64::from(y) - 16.0) / 219.0,
            (f64::from(u) - 128.0) / 224.0,
            (f64::from(v) - 128.0) / 224.0,
        )
    } else {
        (
            f64::from(y) / 255.0,
            (f64::from(u) - 127.5) / 255.0,
            (f64::from(v) - 127.5) / 255.0,
        )
    };
    // Color matrix (BT.709 default).
    let (r, g, b) = if color_matrix == 0 {
        (
            y_lin + 1.5748 * v_off,
            y_lin - 0.1873 * u_off - 0.4681 * v_off,
            y_lin + 1.8558 * u_off,
        )
    } else {
        (
            y_lin + 1.402 * v_off,
            y_lin - 0.344136 * u_off - 0.714136 * v_off,
            y_lin + 1.772 * u_off,
        )
    };
    [clamp_unit(r), clamp_unit(g), clamp_unit(b)]
}

/// Reference YUV to RGB conversion mirroring the WGSL math.
///
/// The returned channels are sRGB-encoded values in `0..=1` (alpha is
/// always 1.0); callers that target an sRGB render target decode them
/// with `srgb_to_linear`.
pub fn yuv_to_rgb_ref(y: u8, u: u8, v: u8, color_range: u32, color_matrix: u32) -> [f32; 4] {
    let linear = yuv_linear_rgb(y, u, v, color_range, color_matrix);
    [
        srgb_encode_linear(linear[0]),
        srgb_encode_linear(linear[1]),
        srgb_encode_linear(linear[2]),
        1.0,
    ]
}

/// The WGSL source for the YUV fragment/vertex shader.
pub const YUV_SHADER_WGSL: &str = include_str!("../shaders/yuv.wgsl");

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn aspect_fit_rect_portrait_in_landscape_is_centered_pillarbox() {
        let rect = compute_aspect_fit_rect(1280.0, 720.0, 1080, 2400);
        // scale = min(1280/1080, 720/2400) = 0.3 -> 324x720, centered.
        assert!((rect.x - 478.0).abs() < 1e-4);
        assert!((rect.y - 0.0).abs() < 1e-6);
        assert!((rect.width - 324.0).abs() < 1e-4);
        assert!((rect.height - 720.0).abs() < 1e-4);
        // Exact aspect ratio preserved: 324/720 == 1080/2400.
        assert!((rect.width / rect.height - 1080.0 / 2400.0).abs() < 1e-6);
    }

    #[test]
    fn aspect_fit_rect_landscape_in_portrait_is_centered_letterbox() {
        let rect = compute_aspect_fit_rect(600.0, 900.0, 2400, 1080);
        // scale = min(600/2400, 900/1080) = 0.25 -> 600x270, centered.
        assert!((rect.x - 0.0).abs() < 1e-6);
        assert!((rect.y - 315.0).abs() < 1e-4);
        assert!((rect.width - 600.0).abs() < 1e-4);
        assert!((rect.height - 270.0).abs() < 1e-4);
        assert!((rect.width / rect.height - 2400.0 / 1080.0).abs() < 1e-6);
    }

    #[test]
    fn aspect_fit_rect_exact_match_covers_bounds() {
        let rect = compute_aspect_fit_rect(640.0, 480.0, 640, 480);
        assert_eq!(rect.x, 0.0);
        assert_eq!(rect.y, 0.0);
        assert_eq!(rect.width, 640.0);
        assert_eq!(rect.height, 480.0);
    }

    #[test]
    fn aspect_fit_rect_rejects_invalid_bounds_and_frames() {
        let zero = VideoRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
        for (bw, bh, fw, fh) in [
            (0.0, 100.0, 10, 10),
            (-5.0, 100.0, 10, 10),
            (f32::NAN, 100.0, 10, 10),
            (100.0, f32::NAN, 10, 10),
            (f32::INFINITY, f32::INFINITY, 10, 10),
            (100.0, 100.0, 0, 10),
            (100.0, 100.0, 10, 0),
        ] {
            let rect = compute_aspect_fit_rect(bw, bh, fw, fh);
            assert_eq!(rect, zero, "expected zero rect for {bw}, {bh}, {fw}, {fh}");
        }
    }

    #[test]
    fn shader_uniforms_size_is_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<ShaderUniforms>() % 16, 0);
    }

    #[test]
    fn shader_uniforms_layout_matches_wgsl() {
        assert_eq!(std::mem::offset_of!(ShaderUniforms, format), 0);
        assert_eq!(std::mem::offset_of!(ShaderUniforms, color_range), 4);
        assert_eq!(std::mem::offset_of!(ShaderUniforms, color_matrix), 8);
        assert_eq!(std::mem::offset_of!(ShaderUniforms, corner_radius_px), 12);
        assert_eq!(std::mem::offset_of!(ShaderUniforms, rect_origin_px), 16);
        assert_eq!(std::mem::offset_of!(ShaderUniforms, rect_size_px), 24);
        assert_eq!(std::mem::offset_of!(ShaderUniforms, viewport_size_px), 32);
        assert_eq!(std::mem::offset_of!(ShaderUniforms, uv_scale), 40);
        assert_eq!(std::mem::offset_of!(ShaderUniforms, bg_color), 48);
        assert_eq!(
            std::mem::offset_of!(ShaderUniforms, convert_srgb_to_linear),
            64
        );
        assert_eq!(std::mem::offset_of!(ShaderUniforms, _pad), 68);
    }

    #[test]
    fn pack_rows_padded_strips_excess_stride_and_pads_rows() {
        // row_bytes=3, src_stride=5, height=2, dst_align=4.
        // Row 0 payload: [1,2,3]; the gap bytes are dropped.
        // Row 1 payload: [4,5,6]; each row is padded to a 4-byte boundary.
        let src = [1, 2, 3, 9, 9, 4, 5, 6];
        let packed = pack_rows_padded(&src, 3, 5, 2, 4);
        assert_eq!(packed, [1, 2, 3, 0, 4, 5, 6, 0]);
    }

    #[test]
    fn pack_rows_padded_tight_when_dst_align_is_one() {
        let src = [1, 2, 3, 9, 9, 4, 5, 6];
        let packed = pack_rows_padded(&src, 3, 5, 2, 1);
        assert_eq!(packed, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn pack_rows_padded_keeps_row_skew_free_with_zero_dst_align() {
        let src = [1, 2, 3, 4];
        let packed = pack_rows_padded(&src, 4, 4, 1, 0);
        assert_eq!(packed, [1, 2, 3, 4]);
    }

    #[test]
    fn pack_rows_padded_aligns_rows_to_copy_bytes_per_row_alignment() {
        // row_bytes=3, height=2, dst_align=256 -> each row padded to 256.
        let src = [1, 2, 3, 4, 5, 6];
        let packed = pack_rows_padded(&src, 3, 3, 2, COPY_BYTES_PER_ROW_ALIGNMENT);
        assert_eq!(packed.len(), 512);
        assert_eq!(&packed[..3], &[1, 2, 3]);
        assert_eq!(&packed[3..256], &[0; 253]);
        assert_eq!(&packed[256..259], &[4, 5, 6]);
        assert_eq!(&packed[259..512], &[0; 253]);
    }

    #[test]
    fn srgb_to_linear_matches_standard_transfer() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert_eq!(srgb_to_linear(1.0), 1.0);
        assert_close(srgb_to_linear(0.5), 0.2140);
        assert_close(srgb_to_linear(0.04045), 0.0031);
    }

    #[test]
    fn rgb_u32_to_linear_rgba_handles_black_white_and_primaries() {
        assert_eq!(rgb_u32_to_linear_rgba(0x000000), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(rgb_u32_to_linear_rgba(0xFFFFFFFF), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(rgb_u32_to_linear_rgba(0xFF0000), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(rgb_u32_to_linear_rgba(0x00FF00), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(rgb_u32_to_linear_rgba(0x0000FF), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn yuv_to_rgb_ref_black_white_and_mid_gray_limited_bt601() {
        // Black: Y=16, U=V=128 -> linear (0,0,0).
        assert_eq!(yuv_to_rgb_ref(16, 128, 128, 0, 1), [0.0, 0.0, 0.0, 1.0]);
        // White: Y=235 -> linear (1,1,1).
        let white = yuv_to_rgb_ref(235, 128, 128, 0, 1);
        for channel in white.iter().take(3) {
            assert_close(*channel, 1.0);
        }
        // Mid-gray: Y=128 -> linear (0.4943, 0.4943, 0.4943).
        let gray = yuv_to_rgb_ref(128, 128, 128, 0, 1);
        for channel in gray.iter().take(3) {
            assert_close(srgb_to_linear(*channel), (128.0 - 16.0) / 219.0);
        }
    }

    #[test]
    fn yuv_to_rgb_ref_full_range_black_and_white() {
        let black = yuv_to_rgb_ref(0, 128, 128, 1, 0);
        for channel in black.iter().take(3) {
            assert!(*channel < 0.1, "black should be near zero: {channel}");
        }
        let white = yuv_to_rgb_ref(255, 128, 128, 1, 0);
        for channel in white.iter().take(3) {
            assert!(*channel > 0.99, "white should be near one: {channel}");
        }
    }

    #[test]
    fn yuv_to_rgb_ref_matches_reference_math_for_primary_samples() {
        // Samples exercising both matrices and both ranges; the ref must
        // equal srgb_encode(linear) for each channel.
        for (y, u, v) in [
            (16, 128, 128),
            (235, 128, 128),
            (128, 128, 128),
            (66, 82, 236),
            (141, 66, 70),
            (41, 240, 110),
        ] {
            for color_range in [0, 1] {
                for color_matrix in [0, 1] {
                    let linear = yuv_linear_rgb(y, u, v, color_range, color_matrix);
                    let converted = yuv_to_rgb_ref(y, u, v, color_range, color_matrix);
                    for index in 0..3 {
                        assert_close(converted[index], srgb_encode_linear(linear[index]));
                    }
                }
            }
        }
    }

    #[test]
    fn yuv_shader_wgsl_contains_expected_symbols() {
        let expected = [
            "struct ShaderUniforms",
            "@group(0)",
            "@binding(0)",
            "@binding(1)",
            "@binding(2)",
            "@binding(3)",
            "@binding(4)",
            "var<uniform> params: ShaderUniforms",
            "var y_tex: texture_2d<f32>",
            "var u_or_uv_tex: texture_2d<f32>",
            "var v_tex: texture_2d<f32>",
            "var tex_sampler: sampler",
            "@vertex",
            "@fragment",
        ];
        for symbol in expected {
            assert!(YUV_SHADER_WGSL.contains(symbol), "missing symbol: {symbol}");
        }
        assert!(!YUV_SHADER_WGSL.is_empty());
        assert!(std::str::from_utf8(YUV_SHADER_WGSL.as_bytes()).is_ok());
    }
}
