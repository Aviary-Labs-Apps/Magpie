//! Audio buffer constants, control types, drift trimming, and the
//! real-time ring-buffer fill helper.
//!
//! This module is feature-independent and hardware-independent: it builds
//! and passes tests on headless CI without sound cards or FFmpeg.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use ringbuf::HeapCons;
use ringbuf::traits::{Consumer, Observer};

// Constants

/// Target sample rate for decoded audio.
pub const TARGET_SAMPLE_RATE: u32 = 48_000;

/// Target channel count (stereo).
pub const TARGET_CHANNELS: usize = 2;

/// Target latency ceiling in milliseconds.
pub const TARGET_LATENCY_MS: u32 = 80;

/// Hard maximum latency ceiling in milliseconds.
pub const HARD_MAX_LATENCY_MS: u32 = 160;

/// Capacity of the internal ring buffer in milliseconds.
pub const RING_BUFFER_CAPACITY_MS: u32 = 500;

// Encoded audio types

/// Supported encoded audio codecs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodedAudioCodec {
    Opus,
    Aac,
    Raw,
}

/// A single encoded audio packet.
#[derive(Debug, Clone)]
pub struct EncodedAudioPacket {
    pub data: Vec<u8>,
    pub pts_us: u64,
    pub is_config: bool,
}

/// Audio configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioConfig {
    pub codec: EncodedAudioCodec,
    pub sample_rate: u32,
    pub channels: u16,
    pub target_latency_ms: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            codec: EncodedAudioCodec::Opus,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: TARGET_CHANNELS as u16,
            target_latency_ms: TARGET_LATENCY_MS,
        }
    }
}

// Atomic controls and telemetry

/// Volume/mute control shared across threads.
#[derive(Debug, Clone)]
pub struct AudioControls {
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
}

impl AudioControls {
    /// Creates controls with full volume and unmuted.
    pub fn new() -> Self {
        Self {
            volume_bits: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            muted: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Sets the volume, clamped to the inclusive range 0.0..=1.0.
    /// NaN values are ignored so no panic can occur.
    pub fn set_volume(&self, value: f32) {
        if value.is_nan() {
            return;
        }
        let clamped = value.clamp(0.0, 1.0);
        self.volume_bits.store(clamped.to_bits(), Ordering::Relaxed);
    }

    /// Returns the current volume.
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    /// Sets the muted flag.
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    /// Returns whether muted.
    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    /// Toggles the mute flag and returns the new state.
    pub fn toggle_mute(&self) -> bool {
        let next = !self.is_muted();
        self.set_muted(next);
        next
    }

    /// Effective gain: zero when muted, otherwise the volume.
    pub fn effective_gain(&self) -> f32 {
        if self.is_muted() { 0.0 } else { self.volume() }
    }
}

impl Default for AudioControls {
    fn default() -> Self {
        Self::new()
    }
}

/// Snapshot of the audio telemetry counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioTelemetrySnapshot {
    pub underrun_count: u64,
    pub dropped_frames: u64,
    pub queued_samples_estimate: u64,
}

/// Atomic telemetry for audio output.
#[derive(Debug, Default)]
pub struct AudioTelemetry {
    underrun_count: AtomicU64,
    dropped_frames: AtomicU64,
    queued_samples_estimate: AtomicU64,
}

impl Clone for AudioTelemetry {
    fn clone(&self) -> Self {
        Self {
            underrun_count: AtomicU64::new(self.underrun_count.load(Ordering::Relaxed)),
            dropped_frames: AtomicU64::new(self.dropped_frames.load(Ordering::Relaxed)),
            queued_samples_estimate: AtomicU64::new(
                self.queued_samples_estimate.load(Ordering::Relaxed),
            ),
        }
    }
}

impl AudioTelemetry {
    /// Returns a snapshot of the current counters.
    pub fn snapshot(&self) -> AudioTelemetrySnapshot {
        AudioTelemetrySnapshot {
            underrun_count: self.underrun_count.load(Ordering::Relaxed),
            dropped_frames: self.dropped_frames.load(Ordering::Relaxed),
            queued_samples_estimate: self.queued_samples_estimate.load(Ordering::Relaxed),
        }
    }

    /// Records one underrun.
    pub fn record_underrun(&self) {
        self.underrun_count.fetch_add(1, Ordering::Relaxed);
    }

    /// Records one dropped frame.
    pub fn record_dropped_frame(&self) {
        self.dropped_frames.fetch_add(1, Ordering::Relaxed);
    }

    /// Sets the queued samples estimate.
    pub fn set_queued_samples_estimate(&self, estimate: u64) {
        self.queued_samples_estimate
            .store(estimate, Ordering::Relaxed);
    }

    /// Returns the underrun count.
    pub fn underrun_count(&self) -> u64 {
        self.underrun_count.load(Ordering::Relaxed)
    }

    /// Returns the dropped frame count.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }

    /// Returns the queued samples estimate.
    pub fn queued_samples_estimate(&self) -> u64 {
        self.queued_samples_estimate.load(Ordering::Relaxed)
    }
}

// Drift trimming

/// Action to take when the queued frame count exceeds the latency budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimAction {
    /// The queue is within the target budget.
    None,
    /// Skip whole frames at a gentle rate; `stride_frames` is the skip stride.
    GentleSkip { stride_frames: usize },
    /// Drop the oldest frames; the payload is the number of frames to drop.
    DropOldest(usize),
}

/// Computes the trim action for a queue of `queued_frames` frames.
///
/// - `queued_frames <= target_frames` -> `None`.
/// - `queued_frames > hard_max_frames` -> `DropOldest(queued_frames - target_frames)`.
/// - between target and hard max -> `GentleSkip` with a skip stride chosen
///   so that the queue is brought back down to the target level.
pub fn compute_trim_action(
    queued_frames: usize,
    target_frames: usize,
    hard_max_frames: usize,
) -> TrimAction {
    if queued_frames <= target_frames {
        TrimAction::None
    } else if queued_frames > hard_max_frames {
        TrimAction::DropOldest(queued_frames - target_frames)
    } else {
        let stride_frames = gentle_skip_stride(queued_frames, target_frames);
        TrimAction::GentleSkip { stride_frames }
    }
}

/// Stride for the gentle skip: skipping every `stride_frames`-th frame
/// sheds roughly `queued_frames - target_frames` frames.
fn gentle_skip_stride(queued_frames: usize, target_frames: usize) -> usize {
    let skip_count = queued_frames - target_frames;
    if skip_count == 0 {
        return 1;
    }
    queued_frames.div_ceil(skip_count)
}

/// Adaptive drift trimmer bound to target and hard-max frame budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriftTrimmer {
    target_frames: usize,
    hard_max_frames: usize,
}

impl DriftTrimmer {
    /// Creates a trimmer for the given target and hard-max frame counts.
    pub fn new(target_frames: usize, hard_max_frames: usize) -> Self {
        Self {
            target_frames,
            hard_max_frames,
        }
    }

    /// Computes the trim action for a queue of `queued_frames` frames.
    pub fn compute_action(&self, queued_frames: usize) -> TrimAction {
        compute_trim_action(queued_frames, self.target_frames, self.hard_max_frames)
    }

    /// Applies the trim for an interleaved input and returns the trimmed
    /// samples. Whole multi-channel frames are preserved.
    pub fn apply(&self, input: &[f32], channels: usize) -> Vec<f32> {
        if channels == 0 || input.len() < channels {
            return input.to_vec();
        }
        let queued_frames = input.len() / channels;
        match self.compute_action(queued_frames) {
            TrimAction::None => input.to_vec(),
            TrimAction::GentleSkip { stride_frames } => {
                resample_skip_interleaved(input, channels, stride_frames)
            }
            TrimAction::DropOldest(drop) => {
                let drop = drop.min(queued_frames);
                resample_skip_interleaved(&input[drop * channels..], channels, 1)
            }
        }
    }
}

/// Skips whole multi-channel frames when `skip_every_n_frames`-th frames
/// are to be skipped, so L/R stereo channels never swap.
///
/// A frame at index `i` is skipped when `i % skip_every_n_frames == skip_every_n_frames - 1`.
pub fn resample_skip_interleaved(
    input: &[f32],
    channels: usize,
    skip_every_n_frames: usize,
) -> Vec<f32> {
    if channels == 0 || skip_every_n_frames <= 1 || input.len() < channels {
        return input.to_vec();
    }
    let frame_count = input.len() / channels;
    let mut out = Vec::with_capacity(input.len());
    for frame in 0..frame_count {
        if frame % skip_every_n_frames == skip_every_n_frames - 1 {
            continue;
        }
        out.extend_from_slice(&input[frame * channels..(frame + 1) * channels]);
    }
    out
}

// Real-time ring-buffer fill helper

/// Real-time consumer helper: pulls queued samples from the ring buffer
/// consumer into `output`, multiplies them by the effective gain, clamps
/// non-finite values to zero, zero-pads the underrun tail, and updates
/// telemetry.
///
/// Returns the number of samples written into `output`.
pub fn fill_output_buffer(
    ring: &mut HeapCons<f32>,
    output: &mut [f32],
    controls: &AudioControls,
    telemetry: &mut AudioTelemetry,
) -> usize {
    let count = ring.pop_slice(output);
    for value in output.iter_mut().skip(count) {
        *value = 0.0;
    }
    if count < output.len() {
        telemetry.record_underrun();
    }
    let gain = controls.effective_gain();
    for value in output.iter_mut().take(count) {
        let sample = *value;
        if !sample.is_finite() {
            *value = 0.0;
        } else {
            let scaled = sample * gain;
            *value = if scaled.is_finite() { scaled } else { 0.0 };
        }
    }
    telemetry.set_queued_samples_estimate(ring.occupied_len() as u64);
    count
}

/// Converts an `f32` sample in [-1.0, 1.0] to `i16`.
pub fn f32_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let value = sample.clamp(-1.0, 1.0);
    (value * 32767.0).round() as i16
}

/// Converts an `f32` sample in [0.0, 1.0] to `u16`.
pub fn f32_to_u16(sample: f32) -> u16 {
    if !sample.is_finite() {
        return 0;
    }
    let value = sample.clamp(0.0, 1.0);
    (value * 65535.0).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use ringbuf::traits::{Producer, Split};
    use std::sync::Arc;

    fn latency_frames(latency_ms: u32) -> usize {
        (latency_ms * TARGET_SAMPLE_RATE / 1000 / TARGET_CHANNELS as u32) as usize
    }

    fn make_ring(capacity: usize) -> (ringbuf::HeapProd<f32>, ringbuf::HeapCons<f32>) {
        let rb: ringbuf::HeapRb<f32> = ringbuf::HeapRb::new(capacity);
        let (prod, cons) = rb.split();
        (prod, cons)
    }

    // AudioControls tests

    #[test]
    fn audio_controls_clamps_volume_and_ignores_nan() {
        let controls = AudioControls::new();
        assert_eq!(controls.volume(), 1.0);
        controls.set_volume(1.5);
        assert_eq!(controls.volume(), 1.0);
        controls.set_volume(-0.5);
        assert_eq!(controls.volume(), 0.0);
        controls.set_volume(f32::NAN);
        assert_eq!(controls.volume(), 0.0);
        controls.set_volume(0.5);
        assert_eq!(controls.volume(), 0.5);
        controls.set_volume(f32::NAN);
        assert_eq!(controls.volume(), 0.5);
        assert_eq!(controls.effective_gain(), 0.5);
    }

    #[test]
    fn audio_controls_toggle_mute() {
        let controls = AudioControls::new();
        assert!(!controls.is_muted());
        assert!(controls.toggle_mute());
        assert!(controls.is_muted());
        assert_eq!(controls.effective_gain(), 0.0);
        assert!(!controls.toggle_mute());
        assert!(!controls.is_muted());
        assert_eq!(controls.effective_gain(), 1.0);
    }

    #[test]
    fn audio_controls_volume_shared_across_threads() {
        let controls = Arc::new(AudioControls::new());
        let controls_clone = Arc::clone(&controls);
        let handle = std::thread::spawn(move || {
            controls_clone.set_volume(0.25);
            controls_clone.set_muted(true);
        });
        handle.join().unwrap();
        assert_eq!(controls.volume(), 0.25);
        assert!(controls.is_muted());
        assert_eq!(controls.effective_gain(), 0.0);
    }

    // DriftTrimmer / trim action tests

    #[test]
    fn compute_trim_action_below_target_returns_none() {
        let target = latency_frames(TARGET_LATENCY_MS);
        let hard_max = latency_frames(HARD_MAX_LATENCY_MS);
        assert_eq!(
            compute_trim_action(latency_frames(40), target, hard_max),
            TrimAction::None
        );
    }

    #[test]
    fn compute_trim_action_between_target_and_hard_max_returns_gentle_skip() {
        let target = latency_frames(TARGET_LATENCY_MS);
        let hard_max = latency_frames(HARD_MAX_LATENCY_MS);
        let queued = latency_frames(110);
        match compute_trim_action(queued, target, hard_max) {
            TrimAction::GentleSkip { stride_frames } => {
                assert!(stride_frames > 1);
            }
            other => panic!("expected GentleSkip, got {:?}", other),
        }
    }

    #[test]
    fn compute_trim_action_above_hard_max_returns_drop_oldest() {
        let target = latency_frames(TARGET_LATENCY_MS);
        let hard_max = latency_frames(HARD_MAX_LATENCY_MS);
        let queued = latency_frames(250);
        assert_eq!(
            compute_trim_action(queued, target, hard_max),
            TrimAction::DropOldest(queued - target)
        );
    }

    #[test]
    fn resample_skip_interleaved_skips_whole_frames_only() {
        // Five stereo frames: [0,1] [2,3] [4,5] [6,7] [8,9]
        let input: Vec<f32> = (0..10).map(|i| i as f32).collect();
        let out = resample_skip_interleaved(&input, TARGET_CHANNELS, 2);
        // Frames 1 and 3 are skipped (i % 2 == 1).
        assert_eq!(out.len(), 6);
        assert_eq!(&out[..TARGET_CHANNELS], &[0.0, 1.0]);
        assert_eq!(&out[TARGET_CHANNELS..2 * TARGET_CHANNELS], &[4.0, 5.0]);
        assert_eq!(&out[2 * TARGET_CHANNELS..], &[8.0, 9.0]);
        assert_eq!(out.len() % TARGET_CHANNELS, 0);
    }

    #[test]
    fn drift_trimmer_apply_reduces_length_and_preserves_channels() {
        let target = latency_frames(TARGET_LATENCY_MS);
        let hard_max = latency_frames(HARD_MAX_LATENCY_MS);
        let trimmer = DriftTrimmer::new(target, hard_max);
        // Queue of 110 ms (2640 frames) is between target and hard max.
        let frames = latency_frames(110);
        let input: Vec<f32> = (0..frames * TARGET_CHANNELS).map(|i| i as f32).collect();
        let out = trimmer.apply(&input, TARGET_CHANNELS);
        assert!(out.len() < input.len());
        assert_eq!(out.len() % TARGET_CHANNELS, 0);
    }

    #[test]
    fn drift_trimmer_apply_drop_oldest_restores_target() {
        let target = latency_frames(TARGET_LATENCY_MS);
        let hard_max = latency_frames(HARD_MAX_LATENCY_MS);
        let trimmer = DriftTrimmer::new(target, hard_max);
        // Queue of 250 ms (6000 frames) is above hard max.
        let frames = latency_frames(250);
        let input: Vec<f32> = (0..frames * TARGET_CHANNELS).map(|i| i as f32).collect();
        let out = trimmer.apply(&input, TARGET_CHANNELS);
        assert_eq!(out.len(), target * TARGET_CHANNELS);
    }

    #[test]
    fn sustained_plus_one_percent_drift_stays_bounded() {
        let target = latency_frames(TARGET_LATENCY_MS);
        let hard_max = latency_frames(HARD_MAX_LATENCY_MS);
        let trimmer = DriftTrimmer::new(target, hard_max);
        // Producer emits 24 frames per millisecond (48000 frames/s / 2 channels).
        let frames_per_ms = (TARGET_SAMPLE_RATE / 1000 / TARGET_CHANNELS as u32) as usize;
        let mut queued = 0usize;
        let mut max_queued = 0usize;
        for _ in 0..10_000 {
            queued += frames_per_ms;
            if queued > max_queued {
                max_queued = queued;
            }
            // Drain through the trimmer using a synthetic buffer of `queued` frames.
            let input: Vec<f32> = (0..queued * TARGET_CHANNELS).map(|i| i as f32).collect();
            queued = trimmer.apply(&input, TARGET_CHANNELS).len() / TARGET_CHANNELS;
        }
        assert!(max_queued <= hard_max);
        assert!(max_queued >= target);
    }

    // fill_output_buffer tests

    #[test]
    fn fill_output_buffer_applies_volume_scaling() {
        let (mut prod, mut cons) = make_ring(16);
        prod.push_slice(&[0.5, -0.5, 0.25, -0.25, 1.0, -1.0, 0.5, -0.5]);
        let mut output = [0.0; 4];
        let controls = AudioControls::new();
        controls.set_volume(0.5);
        let mut telemetry = AudioTelemetry::default();
        let count = fill_output_buffer(&mut cons, &mut output, &controls, &mut telemetry);
        assert_eq!(count, 4);
        assert_eq!(output, [0.25, -0.25, 0.125, -0.125]);
        assert_eq!(telemetry.queued_samples_estimate(), 4);
    }

    #[test]
    fn fill_output_buffer_mute_yields_exact_zeros() {
        let (mut prod, mut cons) = make_ring(16);
        prod.push_slice(&[0.5, -0.5, 0.25, -0.25, 1.0, -1.0, 0.5, -0.5]);
        let mut output = [0.0; 4];
        let controls = AudioControls::new();
        controls.set_muted(true);
        let mut telemetry = AudioTelemetry::default();
        let count = fill_output_buffer(&mut cons, &mut output, &controls, &mut telemetry);
        assert_eq!(count, 4);
        assert_eq!(output, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn fill_output_buffer_pads_underrun_tail_with_silence() {
        let (mut prod, mut cons) = make_ring(16);
        prod.push_slice(&[0.5, -0.5, 0.25, -0.25]);
        let mut output = [9.0; 6];
        let controls = AudioControls::new();
        let mut telemetry = AudioTelemetry::default();
        let count = fill_output_buffer(&mut cons, &mut output, &controls, &mut telemetry);
        assert_eq!(count, 4);
        assert_eq!(&output[..4], &[0.5, -0.5, 0.25, -0.25]);
        assert_eq!(&output[4..], &[0.0, 0.0]);
        assert_eq!(telemetry.underrun_count(), 1);
    }

    #[test]
    fn fill_output_buffer_preserves_lr_interleaving_on_partial_read() {
        let (mut prod, mut cons) = make_ring(16);
        prod.push_slice(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
        let mut output = [0.0; 4];
        let controls = AudioControls::new();
        let mut telemetry = AudioTelemetry::default();
        let count = fill_output_buffer(&mut cons, &mut output, &controls, &mut telemetry);
        assert_eq!(count, 4);
        assert_eq!(&output[..4], &[0.1, 0.2, 0.3, 0.4]);
        assert_eq!(output.len() % TARGET_CHANNELS, 0);
        // The ring still holds the remaining two samples.
        assert_eq!(telemetry.queued_samples_estimate(), 2);
    }

    #[test]
    fn fill_output_buffer_clamps_non_finite_samples() {
        let (mut prod, mut cons) = make_ring(16);
        prod.push_slice(&[f32::NAN, f32::INFINITY, 1.0, -1.0]);
        let mut output = [0.0; 4];
        let controls = AudioControls::new();
        let mut telemetry = AudioTelemetry::default();
        let count = fill_output_buffer(&mut cons, &mut output, &controls, &mut telemetry);
        assert_eq!(count, 4);
        assert_eq!(output, [0.0, 0.0, 1.0, -1.0]);
    }

    // Pure converters

    #[test]
    fn f32_to_i16_and_u16_clamp_and_convert() {
        assert_eq!(f32_to_i16(0.5), 16384);
        assert_eq!(f32_to_i16(-0.5), -16384);
        assert_eq!(f32_to_i16(1.0), 32767);
        assert_eq!(f32_to_i16(-1.0), -32767);
        assert_eq!(f32_to_i16(f32::NAN), 0);
        assert_eq!(f32_to_u16(0.5), 32768);
        assert_eq!(f32_to_u16(1.0), 65535);
        assert_eq!(f32_to_u16(-0.5), 0);
        assert_eq!(f32_to_u16(f32::INFINITY), 0);
    }
}
