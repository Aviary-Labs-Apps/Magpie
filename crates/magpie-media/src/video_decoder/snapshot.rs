//! Pure Rust snapshot helpers: YUV to RGBA conversion and PNG encoding.

use super::types::{DecodedVideoFrame, PixelFormat};
use crate::MediaError;
use std::borrow::Cow;
use std::path::Path;

/// Converts a decoded frame into an RGBA8 buffer with alpha 255.
///
/// Plane strides are respected: sample `(x, y)` of the Y plane is read at
/// `y * y_stride + x`, so hardware/aligned decoders with padded rows do not
/// introduce row skew.
pub fn frame_to_rgba(frame: &DecodedVideoFrame) -> Result<Vec<u8>, MediaError> {
    validate_frame(frame)?;
    let width = frame.width as usize;
    let height = frame.height as usize;
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let y_val = frame.y_plane[y * frame.y_stride + x];
            let (u, v) = match frame.format {
                PixelFormat::Yuv420p => {
                    let uv_y = y / 2;
                    (
                        frame.u_plane[uv_y * frame.u_stride + x],
                        frame.v_plane[uv_y * frame.v_stride + x],
                    )
                }
                PixelFormat::Nv12 => {
                    let uv_index = y * frame.u_stride + x * 2;
                    (frame.u_plane[uv_index], frame.u_plane[uv_index + 1])
                }
            };
            let rgb = yuv_to_rgb8(y_val, u, v);
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    Ok(rgba)
}

/// Encodes a frame as a PNG, converting through RGBA8 first.
pub fn encode_frame_png(frame: &DecodedVideoFrame) -> Result<Vec<u8>, MediaError> {
    let rgba = frame_to_rgba(frame)?;
    let image = image::RgbaImage::from_raw(frame.width, frame.height, rgba).ok_or_else(|| {
        MediaError::Pipeline("rgba buffer does not match frame dimensions".to_string())
    })?;
    let mut target = std::io::Cursor::new(Vec::<u8>::new());
    image
        .write_to(&mut target, image::ImageFormat::Png)
        .map_err(|err| MediaError::Pipeline(err.to_string()))?;
    Ok(target.into_inner())
}

/// Saves a frame as a PNG file, creating the parent directory if needed.
pub fn save_snapshot_png(frame: &DecodedVideoFrame, dest_path: &Path) -> Result<(), MediaError> {
    let png = encode_frame_png(frame)?;
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|err| MediaError::SnapshotWrite(err.to_string()))?;
    }
    std::fs::write(dest_path, png).map_err(|err| MediaError::SnapshotWrite(err.to_string()))?;
    tracing::debug!("saved snapshot to {}", dest_path.display());
    Ok(())
}

/// Copies a frame to the system clipboard as an image.
///
/// Returns an error in headless environments where no clipboard is available.
pub fn copy_snapshot_to_clipboard(frame: &DecodedVideoFrame) -> Result<(), MediaError> {
    let rgba = frame_to_rgba(frame)?;
    let image_data = arboard::ImageData {
        width: frame.width as usize,
        height: frame.height as usize,
        bytes: Cow::Owned(rgba),
    };
    let mut clipboard = arboard::Clipboard::new()
        .map_err(|err| MediaError::ClipboardUnavailable(err.to_string()))?;
    clipboard
        .set_image(image_data)
        .map_err(|err| MediaError::ClipboardUnavailable(err.to_string()))?;
    Ok(())
}

/// Validates frame dimensions and plane buffer bounds.
fn validate_frame(frame: &DecodedVideoFrame) -> Result<(), MediaError> {
    if !frame.is_valid_dimensions() {
        return Err(MediaError::Pipeline(
            "frame dimensions must be positive and at most 16384".to_string(),
        ));
    }
    let width = frame.width as usize;
    let height = frame.height as usize;
    if frame.y_stride < width || frame.y_plane.len() < frame.y_stride * height {
        return Err(MediaError::Pipeline(
            "y plane buffer is truncated".to_string(),
        ));
    }
    match frame.format {
        PixelFormat::Yuv420p => {
            if !width.is_multiple_of(2) || !height.is_multiple_of(2) {
                return Err(MediaError::Pipeline(
                    "yuv420p frames require even width and height".to_string(),
                ));
            }
            let uv_rows = height / 2;
            if frame.u_stride < width
                || frame.v_stride < width
                || frame.u_plane.len() < frame.u_stride * uv_rows
                || frame.v_plane.len() < frame.v_stride * uv_rows
            {
                return Err(MediaError::Pipeline(
                    "uv plane buffer is truncated".to_string(),
                ));
            }
        }
        PixelFormat::Nv12 => {
            if frame.u_stride < width * 2 || frame.u_plane.len() < frame.u_stride * height {
                return Err(MediaError::Pipeline(
                    "nv12 uv plane buffer is truncated".to_string(),
                ));
            }
        }
    }
    Ok(())
}

/// Converts one limited-range BT.601 YUV sample to an RGB8 triple.
///
/// Limited range means Y is offset by 16 and scaled to 219/255, while U and
/// V are centered on 128.
fn yuv_to_rgb8(y: u8, u: u8, v: u8) -> [u8; 3] {
    let y_full = (f64::from(y) - 16.0) * (255.0 / 219.0);
    let u_offset = f64::from(u) - 128.0;
    let v_offset = f64::from(v) - 128.0;
    let red = y_full + 1.402 * v_offset;
    let green = y_full - 0.344136 * u_offset - 0.714136 * v_offset;
    let blue = y_full + 1.772 * u_offset;
    [
        clamp_channel(red),
        clamp_channel(green),
        clamp_channel(blue),
    ]
}

fn clamp_channel(value: f64) -> u8 {
    value.clamp(0.0, 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FrameSpec {
        width: usize,
        height: usize,
        format: PixelFormat,
        y_stride: usize,
        u_stride: usize,
        v_stride: usize,
        y_plane: Vec<u8>,
        u_plane: Vec<u8>,
        v_plane: Vec<u8>,
    }

    fn frame_from_spec(spec: FrameSpec) -> DecodedVideoFrame {
        DecodedVideoFrame {
            width: spec.width as u32,
            height: spec.height as u32,
            pts_us: 0,
            format: spec.format,
            y_plane: spec.y_plane,
            y_stride: spec.y_stride,
            u_plane: spec.u_plane,
            u_stride: spec.u_stride,
            v_plane: spec.v_plane,
            v_stride: spec.v_stride,
        }
    }

    /// All-black Yuv420p frame: Y=16, U=V=128 everywhere.
    fn black_yuv420p_frame(width: usize, height: usize) -> DecodedVideoFrame {
        let y_plane = vec![16; width * height];
        let u_plane = vec![128; width * (height / 2)];
        let v_plane = vec![128; width * (height / 2)];
        frame_from_spec(FrameSpec {
            width,
            height,
            format: PixelFormat::Yuv420p,
            y_stride: width,
            u_stride: width,
            v_stride: width,
            y_plane,
            u_plane,
            v_plane,
        })
    }

    /// Two rows of two pixels, where each row has a black pixel then a white
    /// pixel.
    fn mixed_yuv420p_frame() -> DecodedVideoFrame {
        frame_from_spec(FrameSpec {
            width: 2,
            height: 2,
            format: PixelFormat::Yuv420p,
            y_stride: 2,
            u_stride: 2,
            v_stride: 2,
            y_plane: vec![16, 235, 16, 235],
            u_plane: vec![128, 128],
            v_plane: vec![128, 128],
        })
    }

    /// Same as `mixed_yuv420p_frame` but with a padded y stride (4 > width 2).
    fn mixed_yuv420p_frame_padded_stride() -> DecodedVideoFrame {
        frame_from_spec(FrameSpec {
            width: 2,
            height: 2,
            format: PixelFormat::Yuv420p,
            y_stride: 4,
            u_stride: 2,
            v_stride: 2,
            y_plane: vec![16, 235, 0, 0, 16, 235, 0, 0],
            u_plane: vec![128, 128],
            v_plane: vec![128, 128],
        })
    }

    /// Same as `mixed_yuv420p_frame` but in Nv12 with a padded y stride.
    fn mixed_nv12_frame_padded_stride() -> DecodedVideoFrame {
        frame_from_spec(FrameSpec {
            width: 2,
            height: 2,
            format: PixelFormat::Nv12,
            y_stride: 4,
            u_stride: 4,
            v_stride: 0,
            y_plane: vec![16, 235, 0, 0, 16, 235, 0, 0],
            u_plane: vec![128, 128, 128, 128, 128, 128, 128, 128],
            v_plane: Vec::new(),
        })
    }

    fn assert_black_white_rgba(rgba: &[u8]) {
        // Pixels: (0,0) black, (1,0) white, (0,1) black, (1,1) white.
        let expected = [
            0, 0, 0, 255, //
            255, 255, 255, 255, //
            0, 0, 0, 255, //
            255, 255, 255, 255, //
        ];
        assert_eq!(rgba, &expected);
    }

    #[test]
    fn frame_to_rgba_converts_synthetic_yuv420p() {
        let frame = mixed_yuv420p_frame();
        let rgba = frame_to_rgba(&frame).unwrap();
        assert_black_white_rgba(&rgba);
    }

    #[test]
    fn frame_to_rgba_handles_padded_stride_without_row_skew() {
        let frame = mixed_yuv420p_frame_padded_stride();
        let rgba = frame_to_rgba(&frame).unwrap();
        assert_black_white_rgba(&rgba);
    }

    #[test]
    fn frame_to_rgba_converts_nv12_frame_with_padded_stride() {
        let frame = mixed_nv12_frame_padded_stride();
        let rgba = frame_to_rgba(&frame).unwrap();
        assert_black_white_rgba(&rgba);
    }

    #[test]
    fn frame_to_rgba_rejects_truncated_plane_buffers() {
        let frame = black_yuv420p_frame(2, 2);
        let mut truncated = frame.clone();
        truncated.y_plane.truncate(3);
        assert!(frame_to_rgba(&truncated).is_err());

        let mut truncated = frame.clone();
        truncated.u_plane.truncate(1);
        assert!(frame_to_rgba(&truncated).is_err());

        let mut truncated = frame.clone();
        truncated.v_plane.clear();
        assert!(frame_to_rgba(&truncated).is_err());

        let mut invalid = frame;
        invalid.width = 0;
        assert!(frame_to_rgba(&invalid).is_err());
    }

    #[test]
    fn encode_frame_png_produces_valid_png_bytes() {
        let frame = black_yuv420p_frame(2, 2);
        let png = encode_frame_png(&frame).unwrap();
        assert_eq!(
            &png[0..8],
            &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        );
        let dynamic = image::load_from_memory(&png).unwrap();
        assert_eq!((dynamic.width(), dynamic.height()), (2, 2));
    }

    #[test]
    fn save_snapshot_png_writes_to_unique_temp_dir() {
        let frame = black_yuv420p_frame(2, 2);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("magpie-p3-1a-{}", nanos));
        let dest = dir.join("snapshot.png");
        save_snapshot_png(&frame, &dest).unwrap();
        assert!(dest.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_snapshot_to_clipboard_does_not_panic() {
        let frame = black_yuv420p_frame(2, 2);
        // Headless CI has no clipboard; either outcome is acceptable here.
        let _ = copy_snapshot_to_clipboard(&frame);
    }
}
