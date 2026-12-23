//! Bidirectional control protocol wiring for the `scrcpy-server 5.0.1`
//! control socket.
//!
//! Layout:
//! - `control/outbound.rs` — outbound `ControlMessage` serializer
//!   (desktop -> server control messages).
//! - `control/inbound.rs` — inbound `DeviceMessage` parser
//!   (server -> desktop device messages).

pub mod inbound;
pub mod outbound;

pub use inbound::DeviceMessage;
pub use outbound::ControlMessage;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use crate::ScrcpyError;
use inbound::{
    DEVICE_MSG_TYPE_ACK_CLIPBOARD, DEVICE_MSG_TYPE_CLIPBOARD, DEVICE_MSG_TYPE_UHID_OUTPUT,
    MAX_CLIPBOARD_TEXT_BYTES, MAX_UHID_OUTPUT_BYTES,
};

// ---------------------------------------------------------------------------
// ControlWriter (outbound half)
// ---------------------------------------------------------------------------

/// Writer half of the control channel.
///
/// Wraps a single async write half so Magpie can push input events without
/// blocking the inbound `DeviceMessage` reader.
pub struct ControlWriter<R> {
    half: R,
}

impl<R> ControlWriter<R>
where
    R: AsyncWrite + Unpin,
{
    /// Creates a writer over the given stream half.
    pub fn new(half: R) -> Self {
        Self { half }
    }

    /// Serializes and writes one outbound control message.
    pub async fn send(&mut self, msg: &ControlMessage) -> Result<(), ScrcpyError> {
        let bytes = msg.to_wire()?;
        self.half.write_all(&bytes).await?;
        Ok(())
    }

    /// Sends a key tap: keycode down, then up.
    pub async fn send_key_tap(&mut self, keycode: i32, metastate: i32) -> Result<(), ScrcpyError> {
        let down = ControlMessage::InjectKeycode {
            action: 0,
            keycode,
            repeat: 0,
            metastate,
        };
        let up = ControlMessage::InjectKeycode {
            action: 1,
            keycode,
            repeat: 0,
            metastate,
        };
        self.send(&down).await?;
        self.send(&up).await
    }

    /// Sends a back-or-screen-on tap: down, then up.
    pub async fn send_back_or_screen_on_tap(&mut self) -> Result<(), ScrcpyError> {
        let down = ControlMessage::BackOrScreenOn { action: 0 };
        let up = ControlMessage::BackOrScreenOn { action: 1 };
        self.send(&down).await?;
        self.send(&up).await
    }

    /// Flushes the writer half.
    pub async fn flush(&mut self) -> Result<(), ScrcpyError> {
        self.half.flush().await?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// ControlReader (inbound half)
// ---------------------------------------------------------------------------

/// Reader half of the control channel.
///
/// Parses inbound `DeviceMessage` frames (phone -> desktop clipboard
/// updates, ACKs, UHID output) as they arrive on the read half.
pub struct ControlReader<R> {
    inner: BufReader<R>,
}

impl<R> ControlReader<R>
where
    R: AsyncRead + Unpin,
{
    /// Creates a reader over the given stream half.
    pub fn new(half: R) -> Self {
        Self {
            inner: BufReader::new(half),
        }
    }

    /// Reads the next inbound device message, or `None` on clean EOF.
    pub async fn next_message(&mut self) -> Result<Option<DeviceMessage>, ScrcpyError> {
        let frame = match self.read_frame_bytes().await? {
            Some(frame) => frame,
            None => return Ok(None),
        };
        let msg = DeviceMessage::parse(&frame)?;
        tracing::debug!("parsed inbound device message: {msg:?}");
        Ok(Some(msg))
    }

    /// Reads the raw bytes of the next inbound message, if any.
    async fn read_frame_bytes(&mut self) -> Result<Option<Vec<u8>>, ScrcpyError> {
        // First byte selects the message type.
        let mut type_buf = [0_u8; 1];
        if self.inner.read(&mut type_buf).await? == 0 {
            return Ok(None);
        }
        let msg_type = type_buf[0];
        let mut frame = Vec::new();
        frame.push(msg_type);
        match msg_type {
            DEVICE_MSG_TYPE_CLIPBOARD => {
                // type + u32 text length
                let mut len_buf = [0_u8; 4];
                self.inner.read_exact(&mut len_buf).await?;
                frame.extend_from_slice(&len_buf);
                let len = u32::from_be_bytes(len_buf) as usize;
                if len > MAX_CLIPBOARD_TEXT_BYTES {
                    return Err(ScrcpyError::InvalidControlMessage(format!(
                        "clipboard text length {len} exceeds maximum {MAX_CLIPBOARD_TEXT_BYTES}"
                    )));
                }
                let mut text_buf = vec![0_u8; len];
                self.inner.read_exact(&mut text_buf).await?;
                frame.extend_from_slice(&text_buf);
            }
            DEVICE_MSG_TYPE_ACK_CLIPBOARD => {
                // type + u64 sequence
                let mut seq_buf = [0_u8; 8];
                self.inner.read_exact(&mut seq_buf).await?;
                frame.extend_from_slice(&seq_buf);
            }
            DEVICE_MSG_TYPE_UHID_OUTPUT => {
                // type + u16 id + u16 data size
                let mut id_size = [0_u8; 4];
                self.inner.read_exact(&mut id_size).await?;
                frame.extend_from_slice(&id_size);
                let len = u16::from_be_bytes([id_size[2], id_size[3]]) as usize;
                if len > MAX_UHID_OUTPUT_BYTES {
                    return Err(ScrcpyError::InvalidControlMessage(format!(
                        "uhid output data length {len} exceeds maximum {MAX_UHID_OUTPUT_BYTES}"
                    )));
                }
                let mut data_buf = vec![0_u8; len];
                self.inner.read_exact(&mut data_buf).await?;
                frame.extend_from_slice(&data_buf);
            }
            other => {
                return Err(ScrcpyError::MalformedPacket(format!(
                    "unknown device message type: {other}"
                )));
            }
        }
        Ok(Some(frame))
    }
}

// ---------------------------------------------------------------------------
// ControlChannel (split writer/reader halves)
// ---------------------------------------------------------------------------

/// The control channel, split into an outbound writer half and an
/// inbound reader half over a single control socket.
pub struct ControlChannel {
    writer: ControlWriter<OwnedWriteHalf>,
    reader: ControlReader<OwnedReadHalf>,
}

impl ControlChannel {
    /// Splits a `TcpStream` into writer and reader halves.
    pub fn from_stream(stream: TcpStream) -> Self {
        let (read_half, write_half) = stream.into_split();
        Self {
            writer: ControlWriter::new(write_half),
            reader: ControlReader::new(read_half),
        }
    }

    /// Returns the writer half.
    pub fn writer(&self) -> &ControlWriter<OwnedWriteHalf> {
        &self.writer
    }

    /// Returns the reader half.
    pub fn reader(&self) -> &ControlReader<OwnedReadHalf> {
        &self.reader
    }

    /// Returns the writer half mutably.
    pub fn writer_mut(&mut self) -> &mut ControlWriter<OwnedWriteHalf> {
        &mut self.writer
    }

    /// Returns the reader half mutably.
    pub fn reader_mut(&mut self) -> &mut ControlReader<OwnedReadHalf> {
        &mut self.reader
    }

    /// Consumes the channel, yielding the writer half.
    pub fn into_writer(self) -> ControlWriter<OwnedWriteHalf> {
        self.writer
    }

    /// Consumes the channel, yielding the reader half.
    pub fn into_reader(self) -> ControlReader<OwnedReadHalf> {
        self.reader
    }
}

/// Spawns a task that forwards inbound device messages to `tx`.
///
/// The task ends when the reader hits clean EOF or `tx` is dropped.
pub fn spawn_device_message_loop(
    mut reader: ControlReader<OwnedReadHalf>,
    tx: mpsc::Sender<DeviceMessage>,
) -> JoinHandle<Result<(), ScrcpyError>> {
    tokio::spawn(async move {
        loop {
            let Some(msg) = reader.next_message().await? else {
                break;
            };
            if tx.send(msg).await.is_err() {
                break;
            }
        }
        Ok(())
    })
}
