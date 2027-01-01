//! Zero-reencode MP4/MKV muxer built on libavformat via `ffmpeg-next`.
//!
//! The public API is identical with and without the `ffmpeg` feature; without
//! the feature, `Mp4Recorder::new` fails with
//! `MediaError::BackendUnavailable` after running `config.validate()`.
//!
//! With the `ffmpeg` feature, packets are remuxed without re-encoding:
//! parameter sets (SPS/PPS/VPS for video, OpusHead/AudioSpecificConfig for
//! audio) are collected from `is_config` packets or from parameter sets
//! prepended onto a keyframe packet, turned into stream extradata, and the
//! output header is only written once the first video keyframe has been
//! seen. Timestamps are rebased with `TimestampRebaser` (the first keyframe
//! anchors at zero) and every packet is rescaled to the output stream time
//! base before it is handed to `write_interleaved`.

use crate::MediaError;
use crate::audio::EncodedAudioPacket;
use crate::recorder::rebaser::{RecorderConfig, RecorderState, RecorderStats};
use crate::video_decoder::EncodedVideoPacket;

#[cfg(feature = "ffmpeg")]
use crate::audio::EncodedAudioCodec;
#[cfg(feature = "ffmpeg")]
use crate::recorder::annexb;
#[cfg(feature = "ffmpeg")]
use crate::recorder::rebaser::{TimestampRebaser, build_opus_head_extradata};
#[cfg(feature = "ffmpeg")]
use crate::video_decoder::EncodedVideoCodec;
#[cfg(feature = "ffmpeg")]
use ffmpeg_next::Rational;
#[cfg(feature = "ffmpeg")]
use ffmpeg_next::codec::Id;
#[cfg(feature = "ffmpeg")]
use ffmpeg_next::codec::packet::Flags;
#[cfg(feature = "ffmpeg")]
use std::collections::VecDeque;

// ---------------------------------------------------------------------------
// Non-ffmpeg stub
// ---------------------------------------------------------------------------

#[cfg(not(feature = "ffmpeg"))]
pub struct Mp4Recorder;

#[cfg(not(feature = "ffmpeg"))]
impl Mp4Recorder {
    pub fn new(config: RecorderConfig) -> Result<Self, MediaError> {
        config.validate()?;
        Err(MediaError::BackendUnavailable(
            "magpie-media built without the ffmpeg feature".to_string(),
        ))
    }

    pub fn push_video(&mut self, _packet: &EncodedVideoPacket) -> Result<(), MediaError> {
        Err(MediaError::BackendUnavailable(
            "magpie-media built without the ffmpeg feature".to_string(),
        ))
    }

    pub fn push_audio(&mut self, _packet: &EncodedAudioPacket) -> Result<(), MediaError> {
        Err(MediaError::BackendUnavailable(
            "magpie-media built without the ffmpeg feature".to_string(),
        ))
    }

    #[allow(unused_mut)]
    pub fn finish(mut self) -> Result<RecorderStats, MediaError> {
        let _ = &self;
        Err(MediaError::BackendUnavailable(
            "magpie-media built without the ffmpeg feature".to_string(),
        ))
    }

    pub fn state(&self) -> RecorderState {
        RecorderState::WaitingForConfig
    }

    pub fn stats(&self) -> RecorderStats {
        RecorderStats::default()
    }
}

// ---------------------------------------------------------------------------
// ffmpeg implementation
// ---------------------------------------------------------------------------

#[cfg(feature = "ffmpeg")]
pub struct Mp4Recorder {
    config: RecorderConfig,
    phase: MuxPhase,
    video_sets: annexb::VideoParameterSets,
    audio_extradata: Option<Vec<u8>>,
    pending_video: VecDeque<EncodedVideoPacket>,
    pending_audio: VecDeque<EncodedAudioPacket>,
    output: Option<ffmpeg_next::format::context::Output>,
    video_stream_index: Option<usize>,
    audio_stream_index: Option<usize>,
    stream_time_bases: Vec<ffmpeg_next::Rational>,
    rebaser: Option<TimestampRebaser>,
    duration_us: u64,
    video_packets: u64,
    audio_packets: u64,
    bytes_written: u64,
    finalized: bool,
}

#[cfg(feature = "ffmpeg")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MuxPhase {
    AwaitingConfig,
    AwaitingKeyframe,
    Recording,
    Finalized,
}

#[cfg(feature = "ffmpeg")]
impl Mp4Recorder {
    pub fn new(config: RecorderConfig) -> Result<Self, MediaError> {
        config.validate()?;
        crate::init_media_backend()?;
        Ok(Self {
            config,
            phase: MuxPhase::AwaitingConfig,
            video_sets: annexb::VideoParameterSets::default(),
            audio_extradata: None,
            pending_video: VecDeque::new(),
            pending_audio: VecDeque::new(),
            output: None,
            video_stream_index: None,
            audio_stream_index: None,
            stream_time_bases: Vec::new(),
            rebaser: None,
            duration_us: 0,
            video_packets: 0,
            audio_packets: 0,
            bytes_written: 0,
            finalized: false,
        })
    }

    pub fn push_video(&mut self, packet: &EncodedVideoPacket) -> Result<(), MediaError> {
        match self.phase {
            MuxPhase::AwaitingConfig | MuxPhase::AwaitingKeyframe => {
                if packet.is_config {
                    let sets = annexb::extract_video_parameter_sets(&packet.data);
                    self.merge_video_sets(sets);
                    if !self.video_sets.sps.is_empty() {
                        self.phase = MuxPhase::AwaitingKeyframe;
                    }
                    return Ok(());
                }
                let sets = annexb::extract_video_parameter_sets(&packet.data);
                self.merge_video_sets(sets);
                if !self.video_sets.sps.is_empty() {
                    self.phase = MuxPhase::AwaitingKeyframe;
                }
                self.pending_video.push_back(packet.clone());
                self.try_initialize()?;
                Ok(())
            }
            MuxPhase::Recording => self.accept_video(packet),
            MuxPhase::Finalized => Err(MediaError::Pipeline("recorder is finalized".to_string())),
        }
    }

    pub fn push_audio(&mut self, packet: &EncodedAudioPacket) -> Result<(), MediaError> {
        match self.phase {
            MuxPhase::AwaitingConfig | MuxPhase::AwaitingKeyframe => {
                if packet.is_config {
                    if let Some(extradata) = annexb::audio_extradata_from_data(&packet.data)
                        && self.audio_extradata.is_none()
                    {
                        self.audio_extradata = Some(extradata);
                    }
                    return Ok(());
                }
                if self.config.audio_codec == Some(EncodedAudioCodec::Opus)
                    && self.audio_extradata.is_none()
                {
                    // RFC 7845 OpusHead from the configured sample rate and
                    // channel count, for callers that never send a config
                    // packet.
                    let head = build_opus_head_extradata(
                        self.config.audio_sample_rate,
                        self.config.audio_channels,
                    )?;
                    self.audio_extradata = Some(head);
                }
                self.pending_audio.push_back(packet.clone());
                self.try_initialize()?;
                Ok(())
            }
            MuxPhase::Recording => self.accept_audio(packet),
            MuxPhase::Finalized => Err(MediaError::Pipeline("recorder is finalized".to_string())),
        }
    }

    pub fn finish(mut self) -> Result<RecorderStats, MediaError> {
        if !self.finalized {
            if matches!(self.phase, MuxPhase::Recording) {
                if let Some(octx) = self.output.as_mut() {
                    octx.write_trailer()
                        .map_err(|err| MediaError::Pipeline(err.to_string()))?;
                }
                self.phase = MuxPhase::Finalized;
                self.finalized = true;
            } else {
                // Stopped before the first keyframe: no header was written,
                // so remove any output file (the output context is only
                // opened lazily at initialization).
                let _ = std::fs::remove_file(&self.config.output_path);
            }
            self.bytes_written = std::fs::metadata(&self.config.output_path)
                .map(|meta| meta.len())
                .unwrap_or(0);
        }
        let stats = self.stats();
        Ok(stats)
    }

    pub fn state(&self) -> RecorderState {
        match self.phase {
            MuxPhase::AwaitingConfig => RecorderState::WaitingForConfig,
            MuxPhase::AwaitingKeyframe => RecorderState::WaitingForKeyframe,
            MuxPhase::Recording => RecorderState::Recording,
            MuxPhase::Finalized => RecorderState::Finalized,
        }
    }

    pub fn stats(&self) -> RecorderStats {
        RecorderStats {
            video_packets: self.video_packets,
            audio_packets: self.audio_packets,
            duration_us: self.duration_us,
            bytes_written: self.bytes_written,
        }
    }
}

#[cfg(feature = "ffmpeg")]
impl Drop for Mp4Recorder {
    fn drop(&mut self) {
        if !self.finalized
            && matches!(self.phase, MuxPhase::Recording)
            && let Some(octx) = self.output.as_mut()
        {
            let _ = octx.write_trailer();
        }
    }
}

#[cfg(feature = "ffmpeg")]
impl Mp4Recorder {
    fn merge_video_sets(&mut self, sets: annexb::VideoParameterSets) {
        for sps in sets.sps {
            if !self.video_sets.sps.contains(&sps) {
                self.video_sets.sps.push(sps);
            }
        }
        for pps in sets.pps {
            if !self.video_sets.pps.contains(&pps) {
                self.video_sets.pps.push(pps);
            }
        }
    }

    fn try_initialize(&mut self) -> Result<(), MediaError> {
        if !matches!(
            self.phase,
            MuxPhase::AwaitingConfig | MuxPhase::AwaitingKeyframe
        ) {
            return Ok(());
        }
        if self.video_sets.sps.is_empty() {
            return Ok(());
        }
        if self.config.audio_codec.is_some() && self.audio_extradata.is_none() {
            return Ok(());
        }
        if !self.pending_video.iter().any(|packet| packet.is_keyframe) {
            return Ok(());
        }
        self.open_output()?;
        let anchor = self
            .pending_video
            .iter()
            .find(|packet| packet.is_keyframe)
            .map(|packet| packet.pts_us)
            .unwrap_or(0);
        let mut rebaser = TimestampRebaser::default();
        rebaser.start_at_keyframe(anchor);
        self.rebaser = Some(rebaser);
        // Flush the packets that arrived before the output context was
        // opened (parameter sets were consumed as extradata).
        let pending_video = std::mem::take(&mut self.pending_video);
        for packet in pending_video {
            self.accept_video(&packet)?;
        }
        let pending_audio = std::mem::take(&mut self.pending_audio);
        for packet in pending_audio {
            self.accept_audio(&packet)?;
        }
        Ok(())
    }

    fn open_output(&mut self) -> Result<(), MediaError> {
        let path = &self.config.output_path;
        let mut octx = ffmpeg_next::format::output(path)
            .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        // Video stream: extradata is the avcC record built from the
        // collected SPS/PPS NAL payloads.
        let avcc = annexb::build_avcc(&self.video_sets.sps, &self.video_sets.pps)?;
        let video_id = video_codec_id(self.config.video_codec);
        let video_index = self.add_output_stream(&mut octx, video_id, avcc)?;
        let mut indices = vec![video_index];
        if let Some(audio_codec) = self.config.audio_codec {
            let audio_extradata = self
                .audio_extradata
                .clone()
                .ok_or_else(|| MediaError::Pipeline("missing audio extradata".to_string()))?;
            let audio_id = audio_codec_id(audio_codec);
            let audio_index = self.add_output_stream(&mut octx, audio_id, audio_extradata)?;
            indices.push(audio_index);
            self.audio_stream_index = Some(audio_index);
        }
        self.video_stream_index = Some(video_index);
        // Write the header only now: every stream has its extradata and
        // the first keyframe has been seen.
        octx.write_header()
            .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        // libavformat may change the stream time base during write_header,
        // so capture the effective time bases for packet rescaling.
        for index in indices.iter().copied() {
            if let Some(stream) = octx.stream(index) {
                let time_base = stream.time_base();
                self.stream_time_bases.push(time_base);
            }
        }
        while self.stream_time_bases.len() < indices.len() {
            self.stream_time_bases.push(Rational(1, 1_000_000));
        }
        self.output = Some(octx);
        self.phase = MuxPhase::Recording;
        Ok(())
    }

    fn add_output_stream(
        &mut self,
        octx: &mut ffmpeg_next::format::context::Output,
        codec_id: Id,
        extradata: Vec<u8>,
    ) -> Result<usize, MediaError> {
        let Some(codec) = ffmpeg_next::codec::encoder::find(codec_id) else {
            return Err(MediaError::Pipeline(format!(
                "no encoder found for codec id {codec_id:?}"
            )));
        };
        let mut ctx = ffmpeg_next::codec::Context::new_with_codec(codec);
        ctx.set_extradata(Some(extradata));
        // The stream time base is configured as (1, 1_000_000) (microsecond
        // units); packets are rescaled to the effective time base after
        // write_header.
        let mut ost = octx
            .add_stream_with(&ctx)
            .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        let index = ost.index();
        ost.set_time_base(Rational(1, 1_000_000));
        Ok(index)
    }

    fn accept_video(&mut self, packet: &EncodedVideoPacket) -> Result<(), MediaError> {
        let Some(rebaser) = self.rebaser.as_mut() else {
            return Err(MediaError::Pipeline("rebaser missing".to_string()));
        };
        let Some(out_pts) = rebaser.rebase_video(packet.pts_us) else {
            tracing::debug!("dropping pre-anchor video packet");
            return Ok(());
        };
        let is_keyframe = packet.is_keyframe;
        let Some(stream_index) = self.video_stream_index else {
            return Err(MediaError::Pipeline(
                "video stream index missing".to_string(),
            ));
        };
        let Some(out_time_base) = self.stream_time_bases.get(stream_index).copied() else {
            return Err(MediaError::Pipeline(
                "video stream time base missing".to_string(),
            ));
        };
        let mut packet = ffmpeg_next::codec::packet::Packet::copy(&packet.data);
        packet.set_stream(stream_index);
        packet.set_pts(Some(out_pts));
        packet.set_dts(Some(out_pts));
        if is_keyframe {
            packet.set_flags(Flags::KEY);
        }
        packet.rescale_ts(Rational(1, 1_000_000), out_time_base);
        let Some(octx) = self.output.as_mut() else {
            return Err(MediaError::Pipeline("output context missing".to_string()));
        };
        packet
            .write_interleaved(octx)
            .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        self.video_packets += 1;
        self.refresh_duration();
        Ok(())
    }

    fn accept_audio(&mut self, packet: &EncodedAudioPacket) -> Result<(), MediaError> {
        let Some(rebaser) = self.rebaser.as_mut() else {
            return Err(MediaError::Pipeline("rebaser missing".to_string()));
        };
        // Pre-anchor audio is dropped so A/V stay tightly synced.
        let Some(out_pts) = rebaser.rebase_audio(packet.pts_us) else {
            tracing::debug!("dropping pre-anchor audio packet");
            return Ok(());
        };
        let Some(stream_index) = self.audio_stream_index else {
            return Err(MediaError::Pipeline(
                "audio stream index missing".to_string(),
            ));
        };
        let Some(out_time_base) = self.stream_time_bases.get(stream_index).copied() else {
            return Err(MediaError::Pipeline(
                "audio stream time base missing".to_string(),
            ));
        };
        let mut packet = ffmpeg_next::codec::packet::Packet::copy(&packet.data);
        packet.set_stream(stream_index);
        packet.set_pts(Some(out_pts));
        packet.set_dts(Some(out_pts));
        packet.rescale_ts(Rational(1, 1_000_000), out_time_base);
        if let Some(octx) = self.output.as_mut() {
            packet
                .write_interleaved(octx)
                .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        }
        self.audio_packets += 1;
        self.refresh_duration();
        Ok(())
    }

    fn refresh_duration(&mut self) {
        self.duration_us = self
            .rebaser
            .as_ref()
            .map(|rebaser| rebaser.duration_us())
            .unwrap_or(0);
    }
}

#[cfg(feature = "ffmpeg")]
fn video_codec_id(codec: EncodedVideoCodec) -> Id {
    match codec {
        EncodedVideoCodec::H264 => Id::H264,
        EncodedVideoCodec::H265 => Id::HEVC,
        EncodedVideoCodec::Av1 => Id::AV1,
    }
}

#[cfg(feature = "ffmpeg")]
fn audio_codec_id(codec: EncodedAudioCodec) -> Id {
    match codec {
        EncodedAudioCodec::Opus => Id::OPUS,
        EncodedAudioCodec::Aac => Id::AAC,
        EncodedAudioCodec::Raw => Id::None,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(all(test, not(feature = "ffmpeg")))]
mod stub_tests {
    use super::*;

    fn valid_config() -> RecorderConfig {
        RecorderConfig {
            output_path: std::path::PathBuf::from("out.mp4"),
            format: crate::recorder::ContainerFormat::Mp4,
            video_codec: crate::video_decoder::EncodedVideoCodec::H264,
            width: 1280,
            height: 720,
            audio_codec: None,
            audio_sample_rate: 48_000,
            audio_channels: 2,
        }
    }

    #[test]
    fn new_returns_backend_unavailable_after_validate() {
        let config = valid_config();
        assert!(matches!(
            Mp4Recorder::new(config),
            Err(MediaError::BackendUnavailable(_))
        ));
    }

    #[test]
    fn new_runs_validate_first_for_invalid_config() {
        let mut config = valid_config();
        config.width = 0;
        assert!(matches!(
            Mp4Recorder::new(config),
            Err(MediaError::Pipeline(_))
        ));
    }
}

#[cfg(all(test, feature = "ffmpeg"))]
mod exit_gate_tests {
    use super::*;
    use crate::audio::EncodedAudioCodec;
    use crate::recorder::annexb;
    use crate::recorder::rebaser::{ContainerFormat, build_opus_head_extradata};
    use crate::video_decoder::EncodedVideoCodec;
    use std::path::Path;

    fn video_packets() -> Vec<EncodedVideoPacket> {
        let data = include_bytes!("../../tests/fixtures/video.h264");
        let nals = annexb::split_annexb(data);
        let mut packets = Vec::new();
        // Config packet: SPS + PPS NAL payloads.
        let config_data = [nals[0].payload.clone(), nals[1].payload.clone()].concat();
        packets.push(EncodedVideoPacket {
            data: config_data,
            pts_us: 0,
            is_keyframe: false,
            is_config: true,
        });
        // Keyframe packet: SEI + IDR.
        let keyframe_data = [nals[2].payload.clone(), nals[3].payload.clone()].concat();
        packets.push(EncodedVideoPacket {
            data: keyframe_data,
            pts_us: 1_000_000,
            is_keyframe: true,
            is_config: false,
        });
        // P-frame packets.
        for nal in &nals[4..] {
            packets.push(EncodedVideoPacket {
                data: nal.payload.clone(),
                pts_us: 1_100_000 + (packets.len() as u64) * 100_000,
                is_keyframe: false,
                is_config: false,
            });
        }
        packets
    }

    fn audio_packets() -> Result<Vec<EncodedAudioPacket>, MediaError> {
        let mut packets = Vec::new();
        packets.push(EncodedAudioPacket {
            data: build_opus_head_extradata(48_000, 2)?,
            pts_us: 0,
            is_config: true,
        });
        for index in 0..3u64 {
            packets.push(EncodedAudioPacket {
                data: vec![0x00, 0x01, 0x02, 0x03],
                pts_us: 500_000 + index * 500_000,
                is_config: false,
            });
        }
        Ok(packets)
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("magpie_muxer_{name}"));
        path
    }

    fn run_muxer(path: &Path) -> Result<(), MediaError> {
        let config = RecorderConfig {
            output_path: path.to_path_buf(),
            format: ContainerFormat::Mp4,
            video_codec: EncodedVideoCodec::H264,
            width: 320,
            height: 240,
            audio_codec: Some(EncodedAudioCodec::Opus),
            audio_sample_rate: 48_000,
            audio_channels: 2,
        };
        let mut recorder = Mp4Recorder::new(config)?;
        for packet in video_packets() {
            recorder.push_video(&packet)?;
        }
        for packet in audio_packets()? {
            recorder.push_audio(&packet)?;
        }
        let stats = recorder.finish()?;
        assert!(stats.video_packets > 0);
        assert!(stats.audio_packets > 0);
        assert!(stats.bytes_written > 0);
        Ok(())
    }

    #[test]
    fn exit_gate_muxes_video_and_audio_into_mp4() {
        let path = temp_path("exit_gate.mp4");
        let _ = std::fs::remove_file(&path);
        run_muxer(&path).expect("mux");
        assert!(path.exists());
        let metadata = std::fs::metadata(&path).expect("metadata");
        assert!(metadata.len() > 0);

        // Probe the output through libavformat.
        let mut input = ffmpeg_next::format::input(&path).expect("open input");
        assert_eq!(input.nb_streams(), 2);
        let stream0 = input.stream(0).expect("stream 0");
        assert_eq!(stream0.parameters().id(), ffmpeg_next::codec::Id::H264);
        let stream1 = input.stream(1).expect("stream 1");
        assert_eq!(stream1.parameters().id(), ffmpeg_next::codec::Id::OPUS);
        let mut packet_count = 0usize;
        let mut last_pts: Option<i64> = None;
        for (_stream, packet) in input.packets() {
            if let Some(pts) = packet.pts() {
                if let Some(prev) = last_pts {
                    assert!(pts >= prev, "non-monotonic pts");
                }
                last_pts = Some(pts);
            }
            packet_count += 1;
        }
        assert!(packet_count > 0, "no readable packets");
    }

    #[test]
    fn exit_gate_muxes_into_mkv() {
        let path = temp_path("exit_gate.mkv");
        let _ = std::fs::remove_file(&path);
        run_muxer(&path).expect("mux");
        assert!(path.exists());
        let input = ffmpeg_next::format::input(&path).expect("open input");
        assert_eq!(input.nb_streams(), 2);
    }

    #[test]
    fn stop_before_first_keyframe_leaves_no_file() {
        let path = temp_path("never_started.mp4");
        let _ = std::fs::remove_file(&path);
        let config = RecorderConfig {
            output_path: path.clone(),
            format: ContainerFormat::Mp4,
            video_codec: EncodedVideoCodec::H264,
            width: 320,
            height: 240,
            audio_codec: None,
            audio_sample_rate: 48_000,
            audio_channels: 2,
        };
        let mut recorder = Mp4Recorder::new(config).expect("new");
        // Push only a config packet; no keyframe, so the recorder never
        // opens the output.
        let packets = video_packets();
        recorder.push_video(&packets[0]).expect("push");
        let stats = recorder.finish().expect("finish");
        assert_eq!(stats.bytes_written, 0);
        assert!(!path.exists(), "output file must not exist");
    }
}
