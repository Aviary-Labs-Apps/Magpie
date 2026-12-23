//! Inbound `DeviceMessage` parser for the `scrcpy-server 5.0.1`
//! control socket (server -> desktop).
//!
//! Wire format (big-endian):
//! - type `0` Clipboard: `[0]` type, `[1..5]` u32 text length,
//!   `[5..5+len]` UTF-8 text.
//! - type `1` AckClipboard: `[0]` type, `[1..9]` u64 sequence.
//! - type `2` UhidOutput: `[0]` type, `[1..3]` u16 id, `[3..5]` u16
//!   data size, `[5..5+len]` data bytes.

use crate::ScrcpyError;

// Device message type constants.
pub const DEVICE_MSG_TYPE_CLIPBOARD: u8 = 0;
pub const DEVICE_MSG_TYPE_ACK_CLIPBOARD: u8 = 1;
pub const DEVICE_MSG_TYPE_UHID_OUTPUT: u8 = 2;

/// Maximum clipboard text length (scrcpy `DEVICE_MSG_TEXT_MAX_LENGTH`
/// = `(1 << 18) - 5`).
pub const MAX_CLIPBOARD_TEXT_BYTES: usize = (1 << 18) - 5;
/// Maximum UHID output data length (scrcpy `UHID_DATA_MAX` = 4096).
pub const MAX_UHID_OUTPUT_BYTES: usize = 4096;

/// An inbound device message from `scrcpy-server`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceMessage {
    /// Phone clipboard content.
    Clipboard { text: String },
    /// ACK for a `SET_CLIPBOARD` with a non-zero sequence.
    AckClipboard { sequence: u64 },
    /// UHID output (LED state reports, etc.).
    UhidOutput { id: u16, data: Vec<u8> },
}

impl DeviceMessage {
    /// Parses one complete device message (type byte included) from
    /// `buf`. The buffer must contain the entire message.
    pub fn parse(buf: &[u8]) -> Result<Self, ScrcpyError> {
        if buf.is_empty() {
            return Err(ScrcpyError::MalformedPacket(
                "empty device message".to_string(),
            ));
        }
        match buf[0] {
            DEVICE_MSG_TYPE_CLIPBOARD => {
                if buf.len() < 5 {
                    return Err(ScrcpyError::MalformedPacket(
                        "truncated clipboard message".to_string(),
                    ));
                }
                let len = u32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]) as usize;
                if len > MAX_CLIPBOARD_TEXT_BYTES {
                    return Err(ScrcpyError::MalformedPacket(format!(
                        "clipboard text length {len} exceeds maximum {MAX_CLIPBOARD_TEXT_BYTES}"
                    )));
                }
                if buf.len() < 5 + len {
                    return Err(ScrcpyError::MalformedPacket(
                        "truncated clipboard text".to_string(),
                    ));
                }
                let text = match std::str::from_utf8(&buf[5..5 + len]) {
                    Ok(text) => text,
                    Err(_) => {
                        return Err(ScrcpyError::MalformedPacket(
                            "clipboard text is not valid UTF-8".to_string(),
                        ));
                    }
                };
                Ok(Self::Clipboard {
                    text: text.to_string(),
                })
            }
            DEVICE_MSG_TYPE_ACK_CLIPBOARD => {
                if buf.len() < 9 {
                    return Err(ScrcpyError::MalformedPacket(
                        "truncated ack clipboard message".to_string(),
                    ));
                }
                let seq_buf: [u8; 8] = buf[1..9]
                    .try_into()
                    .map_err(|_| ScrcpyError::MalformedPacket("truncated ack".to_string()))?;
                Ok(Self::AckClipboard {
                    sequence: u64::from_be_bytes(seq_buf),
                })
            }
            DEVICE_MSG_TYPE_UHID_OUTPUT => {
                if buf.len() < 5 {
                    return Err(ScrcpyError::MalformedPacket(
                        "truncated uhid output message".to_string(),
                    ));
                }
                let id = u16::from_be_bytes([buf[1], buf[2]]);
                let len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
                if len > MAX_UHID_OUTPUT_BYTES {
                    return Err(ScrcpyError::MalformedPacket(format!(
                        "uhid output data length {len} exceeds maximum {MAX_UHID_OUTPUT_BYTES}"
                    )));
                }
                if buf.len() < 5 + len {
                    return Err(ScrcpyError::MalformedPacket(
                        "truncated uhid output data".to_string(),
                    ));
                }
                Ok(Self::UhidOutput {
                    id,
                    data: buf[5..5 + len].to_vec(),
                })
            }
            other => Err(ScrcpyError::MalformedPacket(format!(
                "unknown device message type: {other}"
            ))),
        }
    }
}

impl DeviceMessage {
    /// Serializes the message into its exact `scrcpy-server 5.0.1`
    /// device message wire bytes (type byte first).
    pub fn to_wire(&self) -> Result<Vec<u8>, ScrcpyError> {
        match self {
            Self::Clipboard { text } => {
                let bytes = text.as_bytes();
                if bytes.len() > MAX_CLIPBOARD_TEXT_BYTES {
                    return Err(ScrcpyError::MalformedPacket(format!(
                        "clipboard text length {} exceeds maximum {MAX_CLIPBOARD_TEXT_BYTES}",
                        bytes.len()
                    )));
                }
                let mut buf = vec![DEVICE_MSG_TYPE_CLIPBOARD];
                buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                buf.extend_from_slice(bytes);
                Ok(buf)
            }
            Self::AckClipboard { sequence } => {
                let mut buf = vec![DEVICE_MSG_TYPE_ACK_CLIPBOARD];
                buf.extend_from_slice(&sequence.to_be_bytes());
                Ok(buf)
            }
            Self::UhidOutput { id, data } => {
                let mut buf = vec![DEVICE_MSG_TYPE_UHID_OUTPUT];
                buf.extend_from_slice(&id.to_be_bytes());
                buf.extend_from_slice(&(data.len() as u16).to_be_bytes());
                buf.extend_from_slice(data);
                Ok(buf)
            }
        }
    }
}
