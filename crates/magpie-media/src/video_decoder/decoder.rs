//! Video decoder: FFmpeg-backed decoding (feature `ffmpeg`) with a clean
//! stub when the feature is disabled.

#[cfg(feature = "ffmpeg")]
use super::probe_preferred_backends;
use super::types::{DecodedVideoFrame, DecoderConfig, EncodedVideoPacket, HwAccelBackend};
#[cfg(feature = "ffmpeg")]
use super::types::{EncodedVideoCodec, PixelFormat};
use crate::MediaError;
#[cfg(feature = "ffmpeg")]
use std::sync::{Arc, Mutex};

#[cfg(feature = "ffmpeg")]
pub struct VideoDecoder {
    backend: HwAccelBackend,
    state: Option<DecoderState>,
    latest_frame: Arc<Mutex<Option<DecodedVideoFrame>>>,
    last_pts_us: u64,
}

/// State for the FFmpeg decoder instance.
#[cfg(feature = "ffmpeg")]
struct DecoderState {
    video: ffmpeg_next::codec::decoder::Video,
    scaler: Scaler,
}

/// Software scaler used when a decoded frame arrives in an unexpected
/// pixel format (for example `YUVJ420P`, `YUV422P`, or `P010LE`).
#[cfg(feature = "ffmpeg")]
struct Scaler {
    ctx: Option<ffmpeg_next::software::scaling::Context>,
    src_format: ffmpeg_next::format::Pixel,
    src_width: u32,
    src_height: u32,
}

/// Stub used when the `ffmpeg` feature is disabled.
#[cfg(not(feature = "ffmpeg"))]
pub struct VideoDecoder;

#[cfg(feature = "ffmpeg")]
impl VideoDecoder {
    pub fn new(config: DecoderConfig) -> Result<Self, MediaError> {
        crate::init_media_backend()?;
        let backend = select_backend(&config);
        tracing::info!(backend = ?backend, codec = ?config.codec, "selected video decoder backend");
        let state = DecoderState::create(&config)?;
        Ok(Self {
            backend,
            state: Some(state),
            latest_frame: Arc::new(Mutex::new(None)),
            last_pts_us: 0,
        })
    }

    pub fn active_backend(&self) -> HwAccelBackend {
        self.backend
    }

    pub fn decode(
        &mut self,
        packet: &EncodedVideoPacket,
    ) -> Result<Vec<DecodedVideoFrame>, MediaError> {
        if self.state.is_none() {
            return Err(MediaError::BackendUnavailable(
                "decoder not initialized".into(),
            ));
        }

        // `is_config` packets carry Annex-B parameter sets (SPS/PPS/VPS).
        // They are sent through the decoder like any other packet so
        // mid-stream resolution and rotation changes are applied.
        let packet_data = ffmpeg_next::codec::packet::Packet::copy(&packet.data);
        if let Some(state) = self.state.as_mut() {
            state
                .video
                .send_packet(&packet_data)
                .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        }

        let frames = self.drain_frames(packet.pts_us)?;
        self.last_pts_us = packet.pts_us;
        Ok(frames)
    }

    pub fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, MediaError> {
        if let Some(state) = self.state.as_mut() {
            state
                .video
                .send_eof()
                .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        }
        let frames = self.drain_frames(self.last_pts_us)?;
        Ok(frames)
    }

    pub fn capture_latest_snapshot(&self) -> Option<DecodedVideoFrame> {
        let guard = match self.latest_frame.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.as_ref().cloned()
    }

    fn drain_frames(&mut self, pts_us: u64) -> Result<Vec<DecodedVideoFrame>, MediaError> {
        let Some(state) = self.state.as_mut() else {
            return Err(MediaError::BackendUnavailable(
                "decoder not initialized".into(),
            ));
        };
        let mut frames = Vec::new();
        // A single frame buffer is reused across receive_frame calls.
        let mut frame = ffmpeg_next::frame::Video::empty();
        while let Ok(()) = state.video.receive_frame(&mut frame) {
            let decoded = convert_frame(&mut state.scaler, &frame, pts_us)?;
            frames.push(decoded);
        }
        if let Some(newest) = frames.last() {
            store_latest(&self.latest_frame, newest.clone());
        }
        Ok(frames)
    }
}

#[cfg(not(feature = "ffmpeg"))]
impl VideoDecoder {
    pub fn new(_config: DecoderConfig) -> Result<Self, MediaError> {
        Err(MediaError::BackendUnavailable(
            "magpie-media built without ffmpeg feature".into(),
        ))
    }

    pub fn active_backend(&self) -> HwAccelBackend {
        HwAccelBackend::Software
    }

    pub fn decode(
        &mut self,
        _packet: &EncodedVideoPacket,
    ) -> Result<Vec<DecodedVideoFrame>, MediaError> {
        Err(MediaError::BackendUnavailable(
            "magpie-media built without ffmpeg feature".into(),
        ))
    }

    pub fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, MediaError> {
        Err(MediaError::BackendUnavailable(
            "magpie-media built without ffmpeg feature".into(),
        ))
    }

    pub fn capture_latest_snapshot(&self) -> Option<DecodedVideoFrame> {
        None
    }
}

#[cfg(feature = "ffmpeg")]
impl DecoderState {
    fn create(config: &DecoderConfig) -> Result<Self, MediaError> {
        let id = match config.codec {
            EncodedVideoCodec::H264 => ffmpeg_next::codec::Id::H264,
            EncodedVideoCodec::H265 => ffmpeg_next::codec::Id::HEVC,
            EncodedVideoCodec::Av1 => ffmpeg_next::codec::Id::AV1,
        };
        let Some(codec) = ffmpeg_next::codec::decoder::find(id) else {
            return Err(MediaError::Pipeline(format!(
                "no decoder registered for codec id {id:?}"
            )));
        };
        let mut context = ffmpeg_next::codec::Context::new_with_codec(codec);
        if config.low_latency {
            // Keep the thread count low to minimize reordering latency.
            context.set_threading(ffmpeg_next::codec::threading::Config::count(1));
        }
        let video = context
            .decoder()
            .video()
            .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        Ok(Self {
            video,
            scaler: Scaler::new(),
        })
    }
}

#[cfg(feature = "ffmpeg")]
impl Scaler {
    fn new() -> Self {
        Scaler {
            ctx: None,
            src_format: ffmpeg_next::format::Pixel::None,
            src_width: 0,
            src_height: 0,
        }
    }

    fn ensure(
        &mut self,
        src_format: ffmpeg_next::format::Pixel,
        width: u32,
        height: u32,
    ) -> Result<(), MediaError> {
        if self.ctx.is_none()
            || self.src_format != src_format
            || self.src_width != width
            || self.src_height != height
        {
            let flags = ffmpeg_next::software::scaling::flag::Flags::FAST_BILINEAR;
            let ctx = ffmpeg_next::software::scaling::Context::get(
                src_format,
                width,
                height,
                ffmpeg_next::format::Pixel::YUV420P,
                width,
                height,
                flags,
            )
            .map_err(|err| MediaError::Pipeline(err.to_string()))?;
            self.ctx = Some(ctx);
            self.src_format = src_format;
            self.src_width = width;
            self.src_height = height;
        }
        Ok(())
    }

    fn context(&mut self) -> Result<&mut ffmpeg_next::software::scaling::Context, MediaError> {
        self.ctx
            .as_mut()
            .ok_or_else(|| MediaError::Pipeline("scaling context not initialized".into()))
    }
}

/// Convert a decoded FFmpeg frame into a `DecodedVideoFrame`.
///
/// Frames in `YUV420P` or `NV12` are copied directly. Any other pixel
/// format is converted to `YUV420p` via the software scaler.
#[cfg(feature = "ffmpeg")]
fn convert_frame(
    scaler: &mut Scaler,
    frame: &ffmpeg_next::frame::Video,
    pts_us: u64,
) -> Result<DecodedVideoFrame, MediaError> {
    let width = frame.width();
    let height = frame.height();
    match frame.format() {
        ffmpeg_next::format::Pixel::YUV420P => Ok(yuv420p_frame(frame, pts_us)),
        ffmpeg_next::format::Pixel::NV12 => Ok(nv12_frame(frame, pts_us)),
        other => {
            scaler.ensure(other, width, height)?;
            let mut output = ffmpeg_next::frame::Video::empty();
            {
                let ctx = scaler.context()?;
                ctx.run(frame, &mut output)
                    .map_err(|err| MediaError::Pipeline(err.to_string()))?;
            }
            Ok(yuv420p_frame(&output, pts_us))
        }
    }
}

/// Copy a `YUV420P` frame with zero color conversion.
#[cfg(feature = "ffmpeg")]
fn yuv420p_frame(frame: &ffmpeg_next::frame::Video, pts_us: u64) -> DecodedVideoFrame {
    let y_stride = frame.stride(0);
    let u_stride = frame.stride(1);
    let v_stride = frame.stride(2);
    DecodedVideoFrame {
        width: frame.width(),
        height: frame.height(),
        pts_us,
        format: PixelFormat::Yuv420p,
        y_plane: frame.data(0).to_vec(),
        y_stride,
        u_plane: frame.data(1).to_vec(),
        u_stride,
        v_plane: frame.data(2).to_vec(),
        v_stride,
    }
}

/// Copy an `NV12` frame with zero color conversion.
///
/// For `NV12` the U and V samples are interleaved in plane 1, so
/// `u_plane` holds the interleaved plane and `v_plane` is empty.
#[cfg(feature = "ffmpeg")]
fn nv12_frame(frame: &ffmpeg_next::frame::Video, pts_us: u64) -> DecodedVideoFrame {
    let y_stride = frame.stride(0);
    let u_stride = frame.stride(1);
    DecodedVideoFrame {
        width: frame.width(),
        height: frame.height(),
        pts_us,
        format: PixelFormat::Nv12,
        y_plane: frame.data(0).to_vec(),
        y_stride,
        u_plane: frame.data(1).to_vec(),
        u_stride,
        v_plane: Vec::new(),
        v_stride: 0,
    }
}

/// Store the newest decoded frame in the latest-frame snapshot slot.
#[cfg(feature = "ffmpeg")]
fn store_latest(latest: &Arc<Mutex<Option<DecodedVideoFrame>>>, frame: DecodedVideoFrame) {
    let mut guard = match latest.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *guard = Some(frame);
}

/// Select the backend, respecting `preferred_backend` and `prefer_hardware`.
///
/// The safe `ffmpeg-next` API does not expose hardware decoder creation
/// (the `AVHWDeviceType` FFI required for `av_hwdevice_*` is not wrapped),
/// so hardware backends are logged and skipped in favor of Software.
#[cfg(feature = "ffmpeg")]
fn select_backend(config: &DecoderConfig) -> HwAccelBackend {
    let candidates: Vec<HwAccelBackend> = match config.preferred_backend {
        Some(backend) => vec![backend],
        None if config.prefer_hardware => probe_preferred_backends().to_vec(),
        None => vec![HwAccelBackend::Software],
    };
    for candidate in &candidates {
        if *candidate != HwAccelBackend::Software {
            tracing::warn!(
                "hardware backend {candidate:?} requested but not available through the safe ffmpeg-next API; falling back to Software"
            );
        }
    }
    HwAccelBackend::Software
}

#[cfg(test)]
mod tests {
    use super::VideoDecoder;
    #[cfg(not(feature = "ffmpeg"))]
    use crate::MediaError;
    use crate::video_decoder::types::{DecoderConfig, EncodedVideoCodec};
    #[cfg(feature = "ffmpeg")]
    use crate::video_decoder::types::{EncodedVideoPacket, HwAccelBackend};

    fn test_config() -> DecoderConfig {
        DecoderConfig {
            codec: EncodedVideoCodec::H264,
            prefer_hardware: false,
            preferred_backend: None,
            low_latency: false,
        }
    }

    #[cfg(not(feature = "ffmpeg"))]
    #[test]
    fn stub_decoder_new_returns_backend_unavailable() {
        match VideoDecoder::new(test_config()) {
            Err(MediaError::BackendUnavailable(_)) => {}
            _ => panic!("expected BackendUnavailable"),
        }
    }

    #[cfg(feature = "ffmpeg")]
    #[test]
    fn software_h264_decoder_instantiates() {
        let decoder = VideoDecoder::new(test_config()).expect("decoder creation");
        assert_eq!(decoder.active_backend(), HwAccelBackend::Software);
    }

    #[cfg(feature = "ffmpeg")]
    #[test]
    fn empty_packet_is_handled_safely() {
        let mut decoder = VideoDecoder::new(test_config()).expect("decoder creation");
        let packet = EncodedVideoPacket {
            data: Vec::new(),
            pts_us: 0,
            is_keyframe: false,
            is_config: false,
        };
        // Either an error or an empty frame list; it must not panic.
        if let Ok(frames) = decoder.decode(&packet) {
            assert!(frames.is_empty());
        }
    }
}
