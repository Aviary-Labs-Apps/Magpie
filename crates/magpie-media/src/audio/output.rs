//! Headless-safe audio output engine driving cpal output.
//!
//! The cpal `Stream` is `!Send`, so the engine owns it on a dedicated
//! thread and signals shutdown through a channel on `Drop`.

use std::sync::mpsc;
use std::thread;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BuildStreamError, OutputCallbackInfo, SampleFormat, StreamConfig};

use crate::MediaError;
use crate::audio::buffer::{
    AudioControls, AudioTelemetry, EncodedAudioPacket, f32_to_i16, f32_to_u16,
};
use crate::audio::decoder::BufferedAudioPipeline;
use ringbuf::HeapCons;
use ringbuf::traits::{Consumer, Observer};

/// Command sent to the stream thread.
enum EngineCommand {
    /// Create the cpal output stream from the captured ring buffer.
    Start(StreamParams),
    /// Stop the stream thread.
    Stop,
}

/// Captured ring buffer and control handles for the cpal stream.
struct StreamParams {
    config: StreamConfig,
    sample_format: SampleFormat,
    cons: HeapCons<f32>,
    controls: AudioControls,
    telemetry: AudioTelemetry,
}

/// Audio engine owning the pipeline and driving cpal output.
pub struct AudioEngine {
    controls: AudioControls,
    telemetry: AudioTelemetry,
    pipeline: BufferedAudioPipeline,
    channel_tx: mpsc::Sender<EngineCommand>,
}

impl AudioEngine {
    /// Starts the audio engine, querying the default cpal output
    /// device for its sample rate and sample format.
    pub fn start(config: crate::audio::buffer::AudioConfig) -> Result<Self, MediaError> {
        let host = cpal::default_host();
        let device = match host.default_output_device() {
            Some(device) => device,
            None => {
                return Err(MediaError::BackendUnavailable(
                    "no audio output device available".into(),
                ));
            }
        };
        let supported = match device.default_output_config() {
            Ok(supported) => supported,
            Err(err) => return Err(MediaError::Pipeline(err.to_string())),
        };
        let sample_format = supported.sample_format();
        match sample_format {
            SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16 => {}
            other => {
                return Err(MediaError::Pipeline(format!(
                    "unsupported sample format {other:?}"
                )));
            }
        }
        let stream_config: StreamConfig = supported.into();
        let device_sample_rate = stream_config.sample_rate.0;
        let controls = AudioControls::new();
        let telemetry = AudioTelemetry::default();
        let (pipeline, cons) = BufferedAudioPipeline::new(
            config,
            device_sample_rate,
            controls.clone(),
            telemetry.clone(),
        )?;
        let (tx, rx) = mpsc::channel::<EngineCommand>();
        thread::spawn(move || run_stream_thread(rx));
        tx.send(EngineCommand::Start(StreamParams {
            config: stream_config,
            sample_format,
            cons,
            controls: controls.clone(),
            telemetry: telemetry.clone(),
        }))
        .map_err(|err| MediaError::Pipeline(err.to_string()))?;
        Ok(Self {
            controls,
            telemetry,
            pipeline,
            channel_tx: tx,
        })
    }

    /// Forwards a packet to the audio pipeline.
    pub fn push_packet(&mut self, packet: &EncodedAudioPacket) -> Result<(), MediaError> {
        self.pipeline.push_packet(packet)
    }

    /// Returns a clone of the shared volume/mute controls.
    pub fn controls(&self) -> AudioControls {
        self.controls.clone()
    }

    /// Returns a snapshot of the telemetry counters.
    pub fn telemetry(&self) -> AudioTelemetry {
        self.telemetry.clone()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        // Signal the dedicated thread to stop and drop the cpal stream.
        let _ = self.channel_tx.send(EngineCommand::Stop);
    }
}

fn run_stream_thread(rx: mpsc::Receiver<EngineCommand>) {
    let host = cpal::default_host();
    let device = host.default_output_device();
    match device {
        Some(device) => run_with_device(rx, device),
        None => {
            for command in rx {
                if matches!(command, EngineCommand::Stop) {
                    break;
                }
            }
        }
    }
}

fn run_with_device<D>(rx: mpsc::Receiver<EngineCommand>, device: D)
where
    D: DeviceTrait,
{
    let mut stream: Option<<D as DeviceTrait>::Stream> = None;
    for command in rx {
        match command {
            EngineCommand::Start(params) => {
                if stream.is_none() {
                    match params.sample_format {
                        SampleFormat::F32 => {
                            match create_stream::<_, f32>(&device, params, std::marker::PhantomData)
                            {
                                Ok(created) => stream = Some(created),
                                Err(err) => {
                                    tracing::warn!("failed to create cpal output stream: {err}");
                                }
                            }
                        }
                        SampleFormat::I16 => {
                            match create_stream::<_, i16>(&device, params, std::marker::PhantomData)
                            {
                                Ok(created) => stream = Some(created),
                                Err(err) => {
                                    tracing::warn!("failed to create cpal output stream: {err}");
                                }
                            }
                        }
                        SampleFormat::U16 => {
                            match create_stream::<_, u16>(&device, params, std::marker::PhantomData)
                            {
                                Ok(created) => stream = Some(created),
                                Err(err) => {
                                    tracing::warn!("failed to create cpal output stream: {err}");
                                }
                            }
                        }
                        _ => {
                            tracing::warn!("unsupported cpal sample format; skipping stream");
                        }
                    }
                }
            }
            EngineCommand::Stop => break,
        }
    }
}

/// Creates a cpal output stream whose data callback drains the ring
/// buffer into `data` as `T` samples.
fn create_stream<D, T>(
    device: &D,
    params: StreamParams,
    _marker: std::marker::PhantomData<T>,
) -> Result<<D as DeviceTrait>::Stream, BuildStreamError>
where
    D: DeviceTrait,
    T: RingSampleSink + cpal::SizedSample,
{
    let StreamParams {
        config,
        mut cons,
        controls,
        mut telemetry,
        ..
    } = params;
    let stream = device.build_output_stream(
        &config,
        move |data: &mut [T], _info: &OutputCallbackInfo| {
            drain_ring::<T>(&mut cons, data, &controls, &mut telemetry);
        },
        move |err| {
            let _ = err;
        },
        None,
    )?;
    let _ = stream.play();
    Ok(stream)
}

/// Converts an f32 sample in [-1.0, 1.0] to the callback sample type.
trait RingSampleSink {
    fn from_f32(sample: f32) -> Self;
}

impl RingSampleSink for f32 {
    fn from_f32(sample: f32) -> Self {
        sample
    }
}

impl RingSampleSink for i16 {
    fn from_f32(sample: f32) -> Self {
        f32_to_i16(sample)
    }
}

impl RingSampleSink for u16 {
    fn from_f32(sample: f32) -> Self {
        f32_to_u16(sample)
    }
}

/// Drains the ring buffer into the cpal callback buffer without
/// allocating: one sample is popped at a time until the buffer is
/// full or the ring is empty.
fn drain_ring<T: RingSampleSink>(
    cons: &mut HeapCons<f32>,
    data: &mut [T],
    controls: &AudioControls,
    telemetry: &mut AudioTelemetry,
) {
    for slot in data.iter_mut() {
        *slot = T::from_f32(0.0);
    }
    let mut index = 0;
    while index < data.len() {
        match cons.try_pop() {
            Some(sample) => {
                let scaled = if !sample.is_finite() {
                    0.0
                } else {
                    sample * controls.effective_gain()
                };
                data[index] = T::from_f32(scaled);
                index += 1;
            }
            None => break,
        }
    }
    telemetry.set_queued_samples_estimate(cons.occupied_len() as u64);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T: Send>() {}

    #[test]
    fn audio_engine_is_send() {
        assert_send::<AudioEngine>();
    }
}
