//! Async split-half tests over `tokio::io::duplex`: partial inbound
//! reads and concurrent outbound sends.

use magpie_scrcpy::control::{ControlMessage, ControlReader, ControlWriter, DeviceMessage};
use tokio::io::AsyncWriteExt;

#[tokio::test]
async fn duplex_split_partial_reads() {
    let (mut tx, rx) = tokio::io::duplex(1024);
    let writer_task = tokio::spawn(async move {
        let msg = DeviceMessage::Clipboard {
            text: "hi".to_string(),
        };
        let bytes = msg.to_wire().unwrap();
        for byte in bytes {
            tx.write_all(&[byte]).await.unwrap();
        }
    });
    let mut reader = ControlReader::new(rx);
    let first = reader.next_message().await.unwrap().unwrap();
    assert_eq!(
        first,
        DeviceMessage::Clipboard {
            text: "hi".to_string()
        }
    );
    // Clean EOF once the writer is gone.
    assert!(reader.next_message().await.unwrap().is_none());
    let _ = writer_task.await;
}

#[tokio::test]
async fn duplex_concurrent_writer_send_and_reader() {
    // Outbound messages are sent on the writer half while the reader
    // half waits for an inbound device message; neither side
    // deadlocks.
    let (tx, rx) = tokio::io::duplex(1024);
    let writer_task = tokio::spawn(async move {
        let mut writer = ControlWriter::new(tx);
        writer
            .send(&ControlMessage::SetClipboard {
                sequence: 1,
                paste: true,
                text: "hi".to_string(),
            })
            .await
            .unwrap();
        writer.send_key_tap(66, 0).await.unwrap();
        writer.send_back_or_screen_on_tap().await.unwrap();
        writer.flush().await.unwrap();
    });
    let mut reader = ControlReader::new(rx);
    // The writer's outbound bytes are not valid device messages, so
    // the reader surfaces a protocol error instead of hanging.
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), reader.next_message())
        .await
        .unwrap();
    assert!(matches!(
        result,
        Err(magpie_scrcpy::ScrcpyError::MalformedPacket(_))
    ));
    let _ = writer_task.await;
}
