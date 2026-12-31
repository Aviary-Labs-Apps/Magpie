//! Hardware video decoding, GPU frame bridging, audio output, and local MP4 muxing.

use thiserror::Error;

pub mod audio;
pub mod recorder;
pub mod video_decoder;
pub mod video_renderer;

/// Errors raised by video decoding, audio playback, or container muxing.
#[derive(Debug, Error)]
pub enum MediaError {
    /// Requested FFmpeg codec or muxer backend is unavailable.
    #[error("media backend unavailable: {0}")]
    BackendUnavailable(String),

    /// Decoder or muxer initialization failed.
    #[error("media pipeline error: {0}")]
    Pipeline(String),

    /// A snapshot file could not be written.
    #[error("snapshot file write failed: {0}")]
    SnapshotWrite(String),

    /// Clipboard access is unavailable in the current environment.
    #[error("clipboard unavailable: {0}")]
    ClipboardUnavailable(String),
}

/// Pixel dimensions of a decoded video frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFrameSize {
    pub width: u32,
    pub height: u32,
}

/// Initializes the active media backend when the `ffmpeg` feature is enabled.
pub fn init_media_backend() -> Result<bool, MediaError> {
    #[cfg(feature = "ffmpeg")]
    {
        ffmpeg_next::init().map_err(|err| MediaError::Pipeline(err.to_string()))?;
        Ok(true)
    }

    #[cfg(not(feature = "ffmpeg"))]
    {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_init_succeeds_without_panicking() {
        let result = init_media_backend();
        assert!(result.is_ok());
    }
}
