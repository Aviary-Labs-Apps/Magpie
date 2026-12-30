//! Audio decoder pipeline: Raw PCM passthrough and FFmpeg-backed
//! Opus/AAC decoding into interleaved f32 stereo.

use ringbuf::HeapCons;
use ringbuf::HeapProd;
use ringbuf::HeapRb;
use ringbuf::traits::{Producer, Split};

use crate::MediaError;
use crate::audio::buffer::{
    AudioConfig, AudioControls, AudioTelemetry, DriftTrimmer, EncodedAudioCodec,
    EncodedAudioPacket, HARD_MAX_LATENCY_MS, RING_BUFFER_CAPACITY_MS, TARGET_CHANNELS,
    TARGET_SAMPLE_RATE,
};

/// Ring buffer capacity in f32 samples: the configured capacity in
/// milliseconds, sampled at the target rate across all channels.
fn ring_buffer_capacity_samples() -> usize {
    RING_BUFFER_CAPACITY_MS as usize * TARGET_SAMPLE_RATE as usize / 1000 * TARGET_CHANNELS
}

/// Latency budget in stereo frames for a given latency in milliseconds.
fn latency_frame_count(latency_ms: u32) -> usize {
    latency_ms as usize * TARGET_SAMPLE_RATE as usize / 1000 / TARGET_CHANNELS
}

/// Converts a Raw PCM packet (interleaved i16 LE stereo) into
/// interleaved f32 stereo samples in [-1.0, 1.0].
fn raw_packet_to_f32(data: &[u8], channels: u16) -> Result<Vec<f32>, MediaError> {
    if channels == 0 {
        return Err(MediaError::Pipeline(
            "raw audio requires a positive channel count".into(),
        ));
    }
    let frame_len = channels as usize * 2;
    if !data.len().is_multiple_of(frame_len) {
        return Err(MediaError::Pipeline(
            "raw audio packet has a truncated frame".into(),
        ));
    }
    let mut out = Vec::with_capacity(data.len() / 2);
    for frame in data.chunks_exact(frame_len) {
        for channel in 0..channels as usize {
            let sample = i16::from_le_bytes([frame[channel * 2], frame[channel * 2 + 1]]);
            out.push(sample as f32 / 32768.0);
        }
    }
    Ok(out)
}

/// Streaming pipeline that decodes packets into interleaved f32 stereo
/// samples and pushes them into a ring buffer.
pub struct BufferedAudioPipeline {
    config: AudioConfig,
    output_sample_rate: u32,
    prod: HeapProd<f32>,
    trimmer: DriftTrimmer,
    controls: AudioControls,
    telemetry: AudioTelemetry,
    #[cfg(feature = "ffmpeg")]
    decoder: Option<FfmpegAudioDecoder>,
}

impl BufferedAudioPipeline {
    /// Creates a pipeline with a ring buffer sized for
    /// `RING_BUFFER_CAPACITY_MS` and returns the pipeline plus the
    /// ring buffer consumer half.
    pub fn new(
        config: AudioConfig,
        output_sample_rate: u32,
        controls: AudioControls,
        telemetry: AudioTelemetry,
    ) -> Result<(Self, HeapCons<f32>), MediaError> {
        let capacity = ring_buffer_capacity_samples();
        if capacity == 0 {
            return Err(MediaError::Pipeline(
                "ring buffer capacity must be positive".into(),
            ));
        }
        let rb: HeapRb<f32> = HeapRb::new(capacity);
        let (prod, cons) = rb.split();
        let target_frames = latency_frame_count(config.target_latency_ms);
        let hard_max_frames = latency_frame_count(HARD_MAX_LATENCY_MS);
        let trimmer = DriftTrimmer::new(target_frames, hard_max_frames);
        Ok((
            Self {
                config,
                output_sample_rate,
                prod,
                trimmer,
                controls,
                telemetry,
                #[cfg(feature = "ffmpeg")]
                decoder: None,
            },
            cons,
        ))
    }

    /// The output sample rate the pipeline targets.
    pub fn output_sample_rate(&self) -> u32 {
        self.output_sample_rate
    }

    /// Pushes one encoded packet into the pipeline. Decoding errors are
    /// returned to the caller; the ring buffer never blocks.
    pub fn push_packet(&mut self, packet: &EncodedAudioPacket) -> Result<(), MediaError> {
        let samples = self.decode_packet(packet)?;
        let gain = self.controls.effective_gain();
        let mut gained: Vec<f32> = Vec::with_capacity(samples.len());
        for sample in samples {
            if !sample.is_finite() {
                gained.push(0.0);
            } else {
                let scaled = sample * gain;
                gained.push(if scaled.is_finite() { scaled } else { 0.0 });
            }
        }
        // Drift trimming: drop or skip whole stereo frames.
        let trimmed = self.trimmer.apply(&gained, TARGET_CHANNELS);
        // push_slice never blocks; when the ring is full the excess
        // incoming samples are dropped.
        let pushed = self.prod.push_slice(&trimmed);
        let dropped_samples = trimmed.len() - pushed;
        let dropped_frames = dropped_samples / TARGET_CHANNELS;
        for _ in 0..dropped_frames {
            self.telemetry.record_dropped_frame();
        }
        Ok(())
    }

    fn decode_packet(&mut self, packet: &EncodedAudioPacket) -> Result<Vec<f32>, MediaError> {
        match self.config.codec {
            EncodedAudioCodec::Raw => raw_packet_to_f32(&packet.data, self.config.channels),
            EncodedAudioCodec::Opus | EncodedAudioCodec::Aac => self.decode_ffmpeg_packet(packet),
        }
    }
}

#[cfg(not(feature = "ffmpeg"))]
impl BufferedAudioPipeline {
    fn decode_ffmpeg_packet(
        &mut self,
        _packet: &EncodedAudioPacket,
    ) -> Result<Vec<f32>, MediaError> {
        Err(MediaError::BackendUnavailable(
            "magpie-media built without ffmpeg feature".into(),
        ))
    }
}

#[cfg(feature = "ffmpeg")]
impl BufferedAudioPipeline {
    fn decode_ffmpeg_packet(
        &mut self,
        packet: &EncodedAudioPacket,
    ) -> Result<Vec<f32>, MediaError> {
        if self.decoder.is_none() {
            let codec_id = match self.config.codec {
                EncodedAudioCodec::Opus => ffmpeg_next::codec::Id::OPUS,
                EncodedAudioCodec::Aac => ffmpeg_next::codec::Id::AAC,
                EncodedAudioCodec::Raw => {
                    return Err(MediaError::BackendUnavailable(
                        "magpie-media built without ffmpeg feature".into(),
                    ));
                }
            };
            // Parameter set packets (OpusHead, AudioSpecificConfig, ...)
            // are carried as extradata on the first packet.
            let extradata = if packet.is_config {
                Some(packet.data.as_slice())
            } else {
                None
            };
            let decoder = FfmpegAudioDecoder::create(codec_id, extradata)?;
            self.decoder = Some(decoder);
        }
        let Some(decoder) = self.decoder.as_mut() else {
            return Err(MediaError::Pipeline("audio decoder state missing".into()));
        };
        decoder.send_packet(packet)?;
        decoder.receive_frames(self.output_sample_rate)
    }
}

#[cfg(feature = "ffmpeg")]
struct FfmpegAudioDecoder {
    audio: ffmpeg_next::codec::decoder::Audio,
}

#[cfg(feature = "ffmpeg")]
impl FfmpegAudioDecoder {
    fn create(
        codec_id: ffmpeg_next::codec::Id,
        extradata: Option<&[u8]>,
    ) -> Result<Self, MediaError> {
        let Some(codec) = ffmpeg_next::codec::decoder::find(codec_id) else {
            return Err(MediaError::Pipeline(format!(
                "no decoder registered for codec id {codec_id:?}"
            )));
        };
        let mut context = ffmpeg_next::codec::Context::new_with_codec(codec);
        if let Some(data) = extradata {
            context.set_extradata(Some(data));
        }
        let decoder = context.decoder();
        let opened = decoder
            .open()
            .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        let audio = opened
            .audio()
            .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        Ok(Self { audio })
    }

    fn send_packet(&mut self, packet: &EncodedAudioPacket) -> Result<(), MediaError> {
        let packet = ffmpeg_next::codec::packet::Packet::copy(&packet.data);
        self.audio
            .send_packet(&packet)
            .map_err(|err| MediaError::Pipeline(err.to_string()))
    }

    fn receive_frames(&mut self, output_sample_rate: u32) -> Result<Vec<f32>, MediaError> {
        let mut frames: Vec<f32> = Vec::new();
        let mut frame = ffmpeg_next::frame::Audio::empty();
        while self.audio.receive_frame(&mut frame).is_ok() {
            frames.extend(resample_frame_to_f32(&frame, output_sample_rate)?);
        }
        Ok(frames)
    }
}

#[cfg(feature = "ffmpeg")]
/// Resamples one decoded audio frame to `output_sample_rate` and
/// converts it into interleaved f32 stereo samples.
fn resample_frame_to_f32(
    frame: &ffmpeg_next::frame::Audio,
    output_sample_rate: u32,
) -> Result<Vec<f32>, MediaError> {
    if frame.rate() == output_sample_rate {
        return frame_samples_to_f32(frame);
    }
    let mut resampler = ffmpeg_next::software::resampling::Context::get(
        frame.format(),
        frame.channel_layout(),
        frame.rate(),
        ffmpeg_next::format::Sample::F32(ffmpeg_next::format::sample::Type::Packed),
        ffmpeg_next::ChannelLayout::STEREO,
        output_sample_rate,
    )
    .map_err(|err| MediaError::Pipeline(err.to_string()))?;
    let mut output_frame = ffmpeg_next::frame::Audio::empty();
    resampler
        .run(frame, &mut output_frame)
        .map_err(|err| MediaError::Pipeline(err.to_string()))?;
    frame_samples_to_f32(&output_frame)
}

#[cfg(feature = "ffmpeg")]
fn frame_samples_to_f32(frame: &ffmpeg_next::frame::Audio) -> Result<Vec<f32>, MediaError> {
    match frame.format() {
        ffmpeg_next::format::Sample::F32(_) => {
            if frame.format().is_packed() {
                Ok(frame.plane::<f32>(0).to_vec())
            } else {
                // Planar f32: interleave one plane per channel.
                let channels = frame.channels() as usize;
                let frame_count = frame.samples();
                let mut out = Vec::with_capacity(frame_count * channels);
                for index in 0..frame_count {
                    for channel in 0..channels {
                        out.push(frame.plane::<f32>(channel)[index]);
                    }
                }
                Ok(out)
            }
        }
        other => Err(MediaError::Pipeline(format!(
            "unsupported decoded audio sample format {other:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TARGET_LATENCY_MS;
    use ringbuf::traits::Consumer;

    fn raw_config() -> AudioConfig {
        AudioConfig {
            codec: EncodedAudioCodec::Raw,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: TARGET_CHANNELS as u16,
            target_latency_ms: TARGET_LATENCY_MS,
        }
    }

    #[cfg(feature = "ffmpeg")]
    fn opus_config() -> AudioConfig {
        AudioConfig {
            codec: EncodedAudioCodec::Opus,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: TARGET_CHANNELS as u16,
            target_latency_ms: TARGET_LATENCY_MS,
        }
    }

    #[test]
    fn raw_packet_converts_i16_le_stereo_to_f32() {
        let (mut pipeline, mut cons) = BufferedAudioPipeline::new(
            raw_config(),
            TARGET_SAMPLE_RATE,
            AudioControls::new(),
            AudioTelemetry::default(),
        )
        .expect("pipeline creation");
        // i16 LE stereo frames: [16384, -16384] and [8192, 8192].
        let packet = EncodedAudioPacket {
            data: vec![0x00, 0x40, 0x00, 0xC0, 0x00, 0x20, 0x00, 0x20],
            pts_us: 0,
            is_config: false,
        };
        pipeline.push_packet(&packet).expect("push packet");
        let mut buf = [0.0f32; 4];
        let count = cons.pop_slice(&mut buf);
        assert_eq!(count, 4);
        assert_eq!(&buf, &[0.5, -0.5, 0.25, 0.25]);
    }

    #[test]
    fn raw_packet_with_odd_byte_buffer_returns_err() {
        let (mut pipeline, _cons) = BufferedAudioPipeline::new(
            raw_config(),
            TARGET_SAMPLE_RATE,
            AudioControls::new(),
            AudioTelemetry::default(),
        )
        .expect("pipeline creation");
        let packet = EncodedAudioPacket {
            data: vec![0x00],
            pts_us: 0,
            is_config: false,
        };
        assert!(pipeline.push_packet(&packet).is_err());
    }

    #[test]
    fn raw_packet_with_partial_frame_returns_err() {
        let (mut pipeline, _cons) = BufferedAudioPipeline::new(
            raw_config(),
            TARGET_SAMPLE_RATE,
            AudioControls::new(),
            AudioTelemetry::default(),
        )
        .expect("pipeline creation");
        let packet = EncodedAudioPacket {
            data: vec![0x00, 0x40],
            pts_us: 0,
            is_config: false,
        };
        assert!(pipeline.push_packet(&packet).is_err());
    }

    #[cfg(feature = "ffmpeg")]
    #[test]
    fn ffmpeg_malformed_opus_packet_is_safe() {
        let (mut pipeline, _cons) = BufferedAudioPipeline::new(
            opus_config(),
            TARGET_SAMPLE_RATE,
            AudioControls::new(),
            AudioTelemetry::default(),
        )
        .expect("pipeline creation");
        let packet = EncodedAudioPacket {
            data: vec![0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            pts_us: 0,
            is_config: false,
        };
        // Either an error or an empty result is acceptable; it must not
        // panic.
        let _ = pipeline.push_packet(&packet);
    }
}
