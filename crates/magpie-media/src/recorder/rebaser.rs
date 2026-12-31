//! Recorder configuration, state, and timestamp rebasing foundations.
//!
//! This module is feature-independent: it builds and passes tests on
//! headless CI without FFmpeg, libavformat, or sound cards.

use std::path::{Path, PathBuf};

use crate::MediaError;
use crate::audio::EncodedAudioCodec;
use crate::video_decoder::EncodedVideoCodec;

/// Supported output container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerFormat {
    Mp4,
    Mkv,
}

impl ContainerFormat {
    /// Parses the container from the path extension (case-insensitive).
    pub fn from_path(path: &Path) -> Result<Self, MediaError> {
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref()
        {
            Some("mp4") => Ok(ContainerFormat::Mp4),
            Some("mkv") => Ok(ContainerFormat::Mkv),
            _ => Err(unsupported_container(path)),
        }
    }
}

fn unsupported_container(path: &Path) -> MediaError {
    MediaError::Pipeline(format!("unsupported container format: {}", path.display()))
}

/// Recorder configuration for the local MP4/MKV muxer.
#[derive(Debug, Clone)]
pub struct RecorderConfig {
    pub output_path: PathBuf,
    pub format: ContainerFormat,
    pub video_codec: EncodedVideoCodec,
    pub width: u32,
    pub height: u32,
    pub audio_codec: Option<EncodedAudioCodec>,
    pub audio_sample_rate: u32,
    pub audio_channels: u16,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            output_path: PathBuf::new(),
            format: ContainerFormat::Mp4,
            video_codec: EncodedVideoCodec::H264,
            width: 0,
            height: 0,
            audio_codec: None,
            audio_sample_rate: 48_000,
            audio_channels: 2,
        }
    }
}

impl RecorderConfig {
    /// Validates dimensions and audio codec selection.
    pub fn validate(&self) -> Result<(), MediaError> {
        if self.width == 0 || self.height == 0 {
            return Err(MediaError::Pipeline(format!(
                "invalid dimensions: width={}, height={}",
                self.width, self.height
            )));
        }
        if self.audio_codec == Some(EncodedAudioCodec::Raw) {
            return Err(MediaError::Pipeline(
                "audio codec Raw requires a compressed audio codec (Opus or Aac)".to_string(),
            ));
        }
        Ok(())
    }
}

/// Recorder lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderState {
    WaitingForConfig,
    WaitingForKeyframe,
    Recording,
    Finalized,
}

/// Snapshot of recorder counters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecorderStats {
    pub video_packets: u64,
    pub audio_packets: u64,
    pub duration_us: u64,
    pub bytes_written: u64,
}

/// Pure timestamp rebaser for the recorder muxer.
///
/// The rebaser anchors on the first keyframe (`start_at_keyframe`) and maps
/// every packet timestamp to an offset relative to that anchor. The first
/// rebased packet (the keyframe itself) maps to `0`; later outputs are
/// strictly increasing, so `libavformat` never sees duplicate or
/// non-monotonic packet timestamps.
#[derive(Debug, Clone, Default)]
pub struct TimestampRebaser {
    base_pts_us: Option<u64>,
    last_video_pts_us: Option<i64>,
    last_audio_pts_us: Option<i64>,
    duration_us: u64,
}

impl TimestampRebaser {
    /// Starts rebasing at the given keyframe PTS.
    ///
    /// Returns `0`, the rebased position of the keyframe anchor.
    pub fn start_at_keyframe(&mut self, keyframe_pts_us: u64) -> i64 {
        self.base_pts_us = Some(keyframe_pts_us);
        0
    }

    /// Rebases a video packet PTS and returns the new output PTS.
    ///
    /// Returns `None` if no keyframe anchor has been set yet.
    pub fn rebase_video(&mut self, pts_us: u64) -> Option<i64> {
        let base = self.base_pts_us?;
        let out = rebase_pts(&mut self.last_video_pts_us, pts_us, base)?;
        self.track_duration(pts_us, base);
        Some(out)
    }

    /// Rebases an audio packet PTS and returns the new output PTS.
    ///
    /// Returns `None` if no anchor is set or if the packet predates the
    /// keyframe (pre-keyframe audio is dropped so A/V stays tightly synced).
    pub fn rebase_audio(&mut self, pts_us: u64) -> Option<i64> {
        let base = self.base_pts_us?;
        if pts_us < base {
            return None;
        }
        let out = rebase_pts(&mut self.last_audio_pts_us, pts_us, base)?;
        self.track_duration(pts_us, base);
        Some(out)
    }

    /// Returns the tracked recording duration in microseconds.
    pub fn duration_us(&self) -> u64 {
        self.duration_us
    }

    /// Extends the tracked duration to cover `pts_us` (measured from the
    /// keyframe anchor).
    fn track_duration(&mut self, pts_us: u64, base: u64) {
        if pts_us > base {
            let delta = pts_us - base;
            if delta > self.duration_us {
                self.duration_us = delta;
            }
        }
    }
}

/// Assigns a monotonic output PTS to the stream tracker.
///
/// The first rebase uses the raw offset from the anchor; every later
/// rebase must be strictly greater than the previous output, so duplicate
/// or out-of-order input timestamps are bumped to `prev + 1`.
fn rebase_pts(last: &mut Option<i64>, pts_us: u64, base: u64) -> Option<i64> {
    let raw = (pts_us.saturating_sub(base)) as i64;
    match last {
        None => {
            *last = Some(raw);
            Some(raw)
        }
        Some(prev) => {
            let prev = *prev;
            let out = if raw > prev { raw } else { prev + 1 };
            *last = Some(out);
            Some(out)
        }
    }
}

/// Builds a standard 19-byte RFC 7845 `OpusHead` header.
///
/// Layout: `b"OpusHead"` (8), version (1), channel count (1), pre-skip
/// (2, LE, `312`), input sample rate (4, LE), output gain (2, LE, `0`),
/// mapping family (1, `0`).
pub fn build_opus_head_extradata(sample_rate: u32, channels: u16) -> Result<Vec<u8>, MediaError> {
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(channels.min(255) as u8);
    head.extend_from_slice(&312u16.to_le_bytes());
    head.extend_from_slice(&sample_rate.to_le_bytes());
    head.extend_from_slice(&0u16.to_le_bytes());
    head.push(0);
    Ok(head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn test_config(
        width: u32,
        height: u32,
        audio_codec: Option<EncodedAudioCodec>,
    ) -> RecorderConfig {
        RecorderConfig {
            output_path: PathBuf::from("out.mp4"),
            format: ContainerFormat::Mp4,
            video_codec: EncodedVideoCodec::H264,
            width,
            height,
            audio_codec,
            audio_sample_rate: 48_000,
            audio_channels: 2,
        }
    }

    #[test]
    fn container_format_from_path_matches_known_extensions() {
        assert!(matches!(
            ContainerFormat::from_path(Path::new("rec.mp4")),
            Ok(ContainerFormat::Mp4)
        ));
        assert!(matches!(
            ContainerFormat::from_path(Path::new("rec.MP4")),
            Ok(ContainerFormat::Mp4)
        ));
        assert!(matches!(
            ContainerFormat::from_path(Path::new("rec.mkv")),
            Ok(ContainerFormat::Mkv)
        ));
        assert!(matches!(
            ContainerFormat::from_path(Path::new("rec.MKV")),
            Ok(ContainerFormat::Mkv)
        ));
    }

    #[test]
    fn container_format_from_path_rejects_unknown_extensions() {
        assert!(matches!(
            ContainerFormat::from_path(Path::new("rec.txt")),
            Err(MediaError::Pipeline(_))
        ));
        assert!(matches!(
            ContainerFormat::from_path(Path::new("rec")),
            Err(MediaError::Pipeline(_))
        ));
    }

    #[test]
    fn recorder_config_validate_rejects_zero_dimensions() {
        assert!(matches!(
            test_config(0, 720, None).validate(),
            Err(MediaError::Pipeline(_))
        ));
        assert!(matches!(
            test_config(1280, 0, None).validate(),
            Err(MediaError::Pipeline(_))
        ));
    }

    #[test]
    fn recorder_config_validate_rejects_raw_audio() {
        assert!(matches!(
            test_config(1280, 720, Some(EncodedAudioCodec::Raw)).validate(),
            Err(MediaError::Pipeline(_))
        ));
    }

    #[test]
    fn recorder_config_validate_accepts_compressed_and_none_audio() {
        assert!(test_config(1280, 720, None).validate().is_ok());
        assert!(
            test_config(1280, 720, Some(EncodedAudioCodec::Opus))
                .validate()
                .is_ok()
        );
        assert!(
            test_config(1280, 720, Some(EncodedAudioCodec::Aac))
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn rebaser_drops_pre_keyframe_audio() {
        let mut rebaser = TimestampRebaser::default();
        assert!(rebaser.rebase_audio(500).is_none());
        rebaser.start_at_keyframe(1000);
        assert!(rebaser.rebase_audio(900).is_none());
        assert!(rebaser.rebase_audio(1000).is_some());
    }

    #[test]
    fn rebaser_rebases_first_keyframe_to_zero() {
        let mut rebaser = TimestampRebaser::default();
        assert!(rebaser.rebase_video(500).is_none());
        rebaser.start_at_keyframe(1000);
        assert_eq!(rebaser.rebase_video(1000), Some(0));
    }

    #[test]
    fn rebaser_monotonic_progression_across_duplicates_and_out_of_order() {
        let mut rebaser = TimestampRebaser::default();
        rebaser.start_at_keyframe(1000);
        assert_eq!(rebaser.rebase_video(1000), Some(0));
        assert_eq!(rebaser.rebase_video(1000), Some(1));
        assert_eq!(rebaser.rebase_video(1500), Some(500));
        assert_eq!(rebaser.rebase_video(1200), Some(501));
        assert_eq!(rebaser.rebase_video(3000), Some(2000));
    }

    #[test]
    fn rebaser_tracks_duration_us() {
        let mut rebaser = TimestampRebaser::default();
        rebaser.start_at_keyframe(1000);
        rebaser.rebase_video(1000);
        rebaser.rebase_video(2500);
        assert_eq!(rebaser.duration_us(), 1500);
    }

    #[test]
    fn build_opus_head_extradata_matches_rfc_7845() {
        let head = build_opus_head_extradata(48_000, 2).unwrap();
        assert_eq!(head.len(), 19);
        assert_eq!(&head[..8], b"OpusHead");
        assert_eq!(head[8], 1);
        assert_eq!(head[9], 2);
        assert_eq!(&head[10..12], &312u16.to_le_bytes());
        assert_eq!(&head[12..16], &48_000u32.to_le_bytes());
        assert_eq!(&head[16..18], &0u16.to_le_bytes());
        assert_eq!(head[18], 0);
    }
}
