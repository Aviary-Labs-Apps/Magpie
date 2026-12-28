//! Encoded stream and decoded frame types for the media pipeline.

use crate::VideoFrameSize;

/// Supported encoded video codecs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodedVideoCodec {
    H264,
    H265,
    Av1,
}

/// Pixel formats for decoded frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Nv12,
    Yuv420p,
}

/// Hardware video acceleration backends probed on the host OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwAccelBackend {
    VideoToolbox,
    D3d11va,
    Vaapi,
    Vulkan,
    Software,
}

/// A single encoded video packet.
#[derive(Debug, Clone)]
pub struct EncodedVideoPacket {
    pub data: Vec<u8>,
    pub pts_us: u64,
    pub is_keyframe: bool,
    pub is_config: bool,
}

/// Decoder configuration, including hardware backend selection.
#[derive(Debug, Clone)]
pub struct DecoderConfig {
    pub codec: EncodedVideoCodec,
    pub prefer_hardware: bool,
    pub preferred_backend: Option<HwAccelBackend>,
    pub low_latency: bool,
}

/// A decoded video frame with YUV plane storage.
///
/// Plane layout depends on `format`: `Yuv420p` stores planar U and V planes,
/// while `Nv12` stores interleaved U/V samples in `u_plane`.
#[derive(Debug, Clone)]
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    /// Real timestamp forwarded from the packet header; never fabricated.
    pub pts_us: u64,
    pub format: PixelFormat,
    pub y_plane: Vec<u8>,
    pub y_stride: usize,
    pub u_plane: Vec<u8>,
    pub u_stride: usize,
    pub v_plane: Vec<u8>,
    pub v_stride: usize,
}

impl DecodedVideoFrame {
    /// Returns the pixel dimensions of the frame.
    pub fn size(&self) -> VideoFrameSize {
        VideoFrameSize {
            width: self.width,
            height: self.height,
        }
    }

    /// Returns true when dimensions are positive and at most 16384.
    pub fn is_valid_dimensions(&self) -> bool {
        self.width > 0 && self.height > 0 && self.width <= 16384 && self.height <= 16384
    }
}

/// Hardware backend probe order for the current OS.
#[cfg(target_os = "macos")]
pub fn probe_preferred_backends() -> &'static [HwAccelBackend] {
    &[HwAccelBackend::VideoToolbox, HwAccelBackend::Software]
}

/// Hardware backend probe order for the current OS.
#[cfg(target_os = "windows")]
pub fn probe_preferred_backends() -> &'static [HwAccelBackend] {
    &[
        HwAccelBackend::D3d11va,
        HwAccelBackend::Vulkan,
        HwAccelBackend::Software,
    ]
}

/// Hardware backend probe order for the current OS.
#[cfg(target_os = "linux")]
pub fn probe_preferred_backends() -> &'static [HwAccelBackend] {
    &[
        HwAccelBackend::Vaapi,
        HwAccelBackend::Vulkan,
        HwAccelBackend::Software,
    ]
}

/// Hardware backend probe order for the current OS.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn probe_preferred_backends() -> &'static [HwAccelBackend] {
    &[HwAccelBackend::Software]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_frame(width: u32, height: u32) -> DecodedVideoFrame {
        DecodedVideoFrame {
            width,
            height,
            pts_us: 0,
            format: PixelFormat::Yuv420p,
            y_plane: Vec::new(),
            y_stride: 0,
            u_plane: Vec::new(),
            u_stride: 0,
            v_plane: Vec::new(),
            v_stride: 0,
        }
    }

    #[test]
    fn probe_prefers_os_backend_then_software() {
        let backends = probe_preferred_backends();
        assert!(backends.contains(&HwAccelBackend::Software));
        assert_eq!(backends.last(), Some(&HwAccelBackend::Software));
        let expected_first = if cfg!(target_os = "macos") {
            HwAccelBackend::VideoToolbox
        } else if cfg!(target_os = "windows") {
            HwAccelBackend::D3d11va
        } else if cfg!(target_os = "linux") {
            HwAccelBackend::Vaapi
        } else {
            HwAccelBackend::Software
        };
        assert_eq!(backends[0], expected_first);
    }

    #[test]
    fn is_valid_dimensions_checks_bounds() {
        assert!(!test_frame(0, 10).is_valid_dimensions());
        assert!(!test_frame(10, 0).is_valid_dimensions());
        assert!(!test_frame(16385, 10).is_valid_dimensions());
        assert!(!test_frame(10, 16385).is_valid_dimensions());
        assert!(test_frame(1080, 2400).is_valid_dimensions());
    }

    #[test]
    fn decoded_frame_size_returns_dimensions() {
        let frame = test_frame(640, 480);
        assert_eq!(
            frame.size(),
            VideoFrameSize {
                width: 640,
                height: 480
            }
        );
    }
}
