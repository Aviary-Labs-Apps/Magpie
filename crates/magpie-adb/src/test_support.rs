//! Test-only helpers for mock ADB smart-socket servers.
//!
//! These helpers encode and decode the wire formats used by the mock
//! servers: the 4-hex-byte ASCII framing for smart-socket requests and
//! responses, and the raw `sync:` request/reply framing.

use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

use crate::AdbError;

/// Reads one framed smart-socket request: 4 ASCII hex length bytes,
/// then the payload of that length.
pub async fn read_frame(stream: &mut TcpStream) -> Result<String, AdbError> {
    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(AdbError::Io)?;
    let hex = std::str::from_utf8(&len_buf)
        .map_err(|e| AdbError::Protocol(format!("invalid frame length: {}", e)))?;
    let len = u32::from_str_radix(hex, 16)
        .map_err(|e| AdbError::Protocol(format!("invalid hex length: {}", e)))?
        as usize;
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload).await?;
    }
    Ok(String::from_utf8_lossy(&payload).into_owned())
}

/// Reads one `sync:` request frame: id (4 bytes) + length (u32 LE) + payload.
pub async fn read_sync_request(stream: &mut TcpStream) -> Result<(String, Vec<u8>), AdbError> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header).await?;
    let id = String::from_utf8_lossy(&header[0..4]).into_owned();
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload).await?;
    }
    Ok((id, payload))
}

/// Encodes a smart-socket response with status `OKAY` and a payload.
pub fn frame_okay_payload(payload: &str) -> Vec<u8> {
    let mut out = b"OKAY".to_vec();
    out.extend_from_slice(&format!("{:04x}", payload.len()).into_bytes());
    out.extend_from_slice(payload.as_bytes());
    out
}

/// Encodes a bare smart-socket response: `OKAY` with no payload prefix.
pub fn frame_okay_no_payload() -> Vec<u8> {
    b"OKAY".to_vec()
}

/// Encodes a smart-socket response with status `FAIL` and a message.
pub fn frame_fail_payload(message: &str) -> Vec<u8> {
    let mut out = b"FAIL".to_vec();
    out.extend_from_slice(&format!("{:04x}", message.len()).into_bytes());
    out.extend_from_slice(message.as_bytes());
    out
}

/// Encodes a `STAT` reply: id `STAT` + mode/size/mtime (u32 LE each).
pub fn stat_reply(mode: u32, size: u32, mtime: u32) -> Vec<u8> {
    let mut out = b"STAT".to_vec();
    out.extend_from_slice(&mode.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&mtime.to_le_bytes());
    out
}

/// Encodes a `DENT` list entry: id `DENT` + 16 bytes (mode, size, mtime,
/// name_len) + the entry name.
pub fn dent_entry(name: &str, mode: u32, size: u32, mtime: u32) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let mut out = b"DENT".to_vec();
    out.extend_from_slice(&mode.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&mtime.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(name_bytes);
    out
}

/// Encodes the list terminator: id `DONE` + 16 ignored bytes.
pub fn list_done_reply() -> Vec<u8> {
    let mut out = b"DONE".to_vec();
    out.extend_from_slice(&[0u8; 16]);
    out
}

/// Encodes a `DATA` message: id `DATA` + length (u32 LE) + payload.
pub fn data_message(payload: &[u8]) -> Vec<u8> {
    let mut out = b"DATA".to_vec();
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Encodes a `DONE` message: id `DONE` + length 0.
pub fn done_message() -> Vec<u8> {
    let mut out = b"DONE".to_vec();
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

/// Encodes a `FAIL` message: id `FAIL` + length (u32 LE) + message.
pub fn fail_message(message: &str) -> Vec<u8> {
    let mut out = b"FAIL".to_vec();
    out.extend_from_slice(&(message.len() as u32).to_le_bytes());
    out.extend_from_slice(message.as_bytes());
    out
}

/// Encodes a final `OKAY` reply: id `OKAY` + 4 zero bytes.
pub fn final_okay() -> Vec<u8> {
    let mut out = b"OKAY".to_vec();
    out.extend_from_slice(&[0u8; 4]);
    out
}

/// Encodes a final `FAIL` reply: id `FAIL` + message length (u32 LE) + message.
pub fn final_fail(message: &str) -> Vec<u8> {
    let mut out = b"FAIL".to_vec();
    out.extend_from_slice(&(message.len() as u32).to_le_bytes());
    out.extend_from_slice(message.as_bytes());
    out
}
