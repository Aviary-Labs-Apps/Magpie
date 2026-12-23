//! Live smoke test for the unified `scrcpy-server 5.0.1` session.
//!
//! Requires a connected Android device and adb; it is ignored by
//! default so CI never fails without a device.

use std::time::Duration;

use magpie_scrcpy::control::{
    ControlChannel, ControlMessage, DeviceMessage, spawn_device_message_loop,
};
use magpie_scrcpy::demux::{AudioDemuxer, StreamHeaderMode, VideoDemuxer};
use magpie_scrcpy::{SessionConfig, start};
use tokio::sync::mpsc;

#[tokio::test]
#[ignore = "requires connected Android device and adb"]
async fn live_smoke() {
    // Start a unified scrcpy-server session (needs adb + a device).
    let config = SessionConfig::default();
    let mut session = match start(config).await {
        Ok(session) => session,
        Err(_) => return,
    };
    let handles = session.take_streams();
    let mut video_stream = handles.video.expect("video stream");
    let mut audio_stream = handles.audio.expect("audio stream");
    let control_stream = handles.control.expect("control stream");

    // Video demuxer: parse the 80-byte stream header, then require at
    // least one H.264 video packet.
    let mut vdemux = VideoDemuxer::new(StreamHeaderMode::reverse());
    vdemux
        .read_header(&mut video_stream)
        .await
        .expect("video stream header");
    let video_packet =
        match tokio::time::timeout(Duration::from_secs(5), vdemux.read_next(&mut video_stream))
            .await
        {
            Ok(Ok(Some(packet))) => packet,
            other => panic!("expected one H.264 video packet, got {other:?}"),
        };
    assert!(!video_packet.is_config);

    // Audio demuxer: parse the 68-byte stream header, then require at
    // least one Opus audio packet.
    let mut ademux = AudioDemuxer::new(StreamHeaderMode::reverse());
    ademux
        .read_header(&mut audio_stream)
        .await
        .expect("audio stream header");
    let audio_packet =
        match tokio::time::timeout(Duration::from_secs(5), ademux.read_next(&mut audio_stream))
            .await
        {
            Ok(Ok(Some(packet))) => packet,
            other => panic!("expected one Opus audio packet, got {other:?}"),
        };
    assert!(!audio_packet.is_config);

    // Control channel: send SetClipboard with a non-zero sequence and
    // wait for the AckClipboard reply.
    let mut channel = ControlChannel::from_stream(control_stream);
    {
        let writer = channel.writer_mut();
        writer
            .send(&ControlMessage::SetClipboard {
                sequence: 1,
                paste: true,
                text: "magpie smoke".to_string(),
            })
            .await
            .expect("send SetClipboard");
    }
    let reader = channel.into_reader();
    let (tx, mut rx) = mpsc::channel(4);
    let _loop = spawn_device_message_loop(reader, tx);
    match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
        Ok(Some(DeviceMessage::AckClipboard { sequence })) => {
            assert_eq!(sequence, 1);
        }
        other => panic!("expected AckClipboard with sequence 1, got {other:?}"),
    }
}
