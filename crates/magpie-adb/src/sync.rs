//! Native ADB `sync:` sub-protocol client.
//!
//! This module implements the `sync:` sub-protocol over the device
//! transport socket: `STAT`, `LIST`, `SEND` (64 KB `DATA` chunks plus
//! `DONE`), and `RECV` with byte-progress reporting and cooperative
//! cancellation.

use crate::AdbError;
use crate::transport;
use crate::transport::AdbConfig;
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

/// Maximum size of a single `DATA` chunk in the `sync:` protocol.
pub const SYNC_DATA_MAX: usize = 64 * 1024;

/// Default file mode for files pushed via `SEND` (`0o100644`).
pub const DEFAULT_FILE_MODE: u32 = 0o100644;

/// Maximum payload accepted for a single `DENT` name or error message.
const MAX_SYNC_NAME: usize = 1024 * 1024;

/// Maximum payload accepted for a `FAIL` message in a final reply.
const MAX_SYNC_MSG: usize = 1024 * 1024;

/// Metadata for a remote filesystem entry, from `STAT` or `LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStat {
    /// File mode bits (for example `0o100644`).
    pub mode: u32,
    /// File size in bytes.
    pub size: u32,
    /// Modification time in seconds.
    pub mtime: u32,
}

impl SyncStat {
    /// Returns true if this entry is a directory.
    pub fn is_dir(&self) -> bool {
        (self.mode & 0o170000) == 0o040000
    }

    /// Returns true if this entry is a regular file.
    pub fn is_file(&self) -> bool {
        (self.mode & 0o170000) == 0o100000
    }
}

/// A directory entry returned by `LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncEntry {
    /// Entry name (file name or directory name).
    pub name: String,
    /// File mode bits.
    pub mode: u32,
    /// File size in bytes.
    pub size: u32,
    /// Modification time in seconds.
    pub mtime: u32,
}

impl SyncEntry {
    /// Returns true if this entry is a directory.
    pub fn is_dir(&self) -> bool {
        (self.mode & 0o170000) == 0o040000
    }

    /// Returns true if this entry is a regular file.
    pub fn is_file(&self) -> bool {
        (self.mode & 0o170000) == 0o100000
    }
}

/// Progress of a transfer, reported through the `on_progress` callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferProgress {
    /// Bytes transferred so far.
    pub bytes_transferred: u64,
    /// Total bytes expected, when known.
    pub total_bytes: Option<u64>,
}

/// A `sync:` final reply for `SEND`: either `OKAY` or `FAIL`.
enum SyncFinalReply {
    Okay,
    Fail(String),
}

/// Client for the ADB `sync:` sub-protocol.
pub struct SyncClient {
    stream: TcpStream,
}

impl SyncClient {
    /// Connects to the ADB server and performs the transport handshake.
    ///
    /// This connects to `config.addr`, sends `host:transport:<serial>`
    /// (expecting a bare `OKAY`), then sends `sync:` (expecting a bare
    /// `OKAY`), all on the same TCP stream.
    pub async fn connect(config: &AdbConfig, serial: &str) -> Result<Self, AdbError> {
        let stream = tokio::net::TcpStream::connect(config.addr)
            .await
            .map_err(|e| {
                AdbError::DaemonUnavailable(format!(
                    "Failed to connect to ADB server at {}: {}",
                    config.addr, e
                ))
            })?;
        let mut stream = stream;
        transport::send_request_expect_okay(&mut stream, &format!("host:transport:{}", serial))
            .await?;
        transport::send_request_expect_okay(&mut stream, "sync:").await?;
        Ok(Self { stream })
    }

    /// Creates a `SyncClient` from an existing stream (for tests and
    /// already-switched transports).
    pub fn from_stream(stream: TcpStream) -> Self {
        Self { stream }
    }

    /// Queries a remote path.
    ///
    /// Returns `Ok(None)` when the path does not exist.
    pub async fn stat(&mut self, remote_path: &str) -> Result<Option<SyncStat>, AdbError> {
        write_sync_request(&mut self.stream, b"STAT", remote_path.as_bytes()).await?;
        let stat = read_sync_stat(&mut self.stream).await?;
        if stat.mode == 0 && stat.size == 0 && stat.mtime == 0 {
            Ok(None)
        } else {
            Ok(Some(stat))
        }
    }

    /// Lists entries in a remote directory.
    pub async fn list(&mut self, remote_dir: &str) -> Result<Vec<SyncEntry>, AdbError> {
        write_sync_request(&mut self.stream, b"LIST", remote_dir.as_bytes()).await?;
        read_sync_list(&mut self.stream).await
    }

    /// Uploads a local file to the remote path via `SEND`.
    pub async fn send_file<F>(
        &mut self,
        local_path: &Path,
        remote_path: &str,
        mode: u32,
        cancel: &watch::Receiver<bool>,
        on_progress: F,
    ) -> Result<u64, AdbError>
    where
        F: FnMut(TransferProgress),
    {
        let mut file = tokio::fs::File::open(local_path)
            .await
            .map_err(AdbError::Io)?;
        let total = file.metadata().await.map_err(AdbError::Io)?.len() as u64;
        self.send_reader(
            &mut file,
            remote_path,
            mode,
            0,
            Some(total),
            cancel,
            on_progress,
        )
        .await
    }

    /// Streams data from a reader into the remote path via `SEND`.
    ///
    /// The reader is read in chunks of at most `SYNC_DATA_MAX` bytes.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_reader<R, F>(
        &mut self,
        reader: &mut R,
        remote_path: &str,
        mode: u32,
        mtime_secs: u32,
        total_bytes: Option<u64>,
        cancel: &watch::Receiver<bool>,
        mut on_progress: F,
    ) -> Result<u64, AdbError>
    where
        R: tokio::io::AsyncRead + Unpin,
        F: FnMut(TransferProgress),
    {
        validate_remote_path(remote_path)?;
        // The remote spec is "path,mode" with a decimal mode.
        let spec = format!("{},{}", remote_path, mode);
        write_sync_request(&mut self.stream, b"SEND", spec.as_bytes()).await?;

        let mut transferred: u64 = 0;
        let mut chunk = vec![0u8; SYNC_DATA_MAX];
        loop {
            if is_cancelled(cancel) {
                return Err(AdbError::Cancelled);
            }
            let read = reader.read(&mut chunk).await.map_err(AdbError::Io)?;
            if read == 0 {
                break;
            }
            write_sync_request(&mut self.stream, b"DATA", &chunk[..read]).await?;
            transferred += read as u64;
            on_progress(TransferProgress {
                bytes_transferred: transferred,
                total_bytes,
            });
        }
        // End of file: send DONE with the modification time.
        let done_payload = mtime_secs.to_le_bytes();
        write_sync_request(&mut self.stream, b"DONE", &done_payload).await?;
        match read_sync_final_reply(&mut self.stream).await? {
            SyncFinalReply::Okay => Ok(transferred),
            SyncFinalReply::Fail(msg) => Err(AdbError::CommandFailed(msg)),
        }
    }

    /// Receives a file from the remote path into a writer.
    pub async fn recv_writer<W, F>(
        &mut self,
        remote_path: &str,
        writer: &mut W,
        total_bytes: Option<u64>,
        cancel: &watch::Receiver<bool>,
        mut on_progress: F,
    ) -> Result<u64, AdbError>
    where
        W: tokio::io::AsyncWrite + Unpin,
        F: FnMut(TransferProgress),
    {
        write_sync_request(&mut self.stream, b"RECV", remote_path.as_bytes()).await?;
        let mut total: u64 = 0;
        loop {
            if is_cancelled(cancel) {
                return Err(AdbError::Cancelled);
            }
            // Read an 8-byte message header: id ([u8; 4]) + length (u32 LE).
            let mut header = [0u8; 8];
            self.stream.read_exact(&mut header).await?;
            let id = String::from_utf8_lossy(&header[0..4]).into_owned();
            let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
            match id.as_str() {
                "DATA" => {
                    if len > SYNC_DATA_MAX {
                        return Err(AdbError::Protocol(format!("DATA chunk too large: {}", len)));
                    }
                    let mut data = vec![0u8; len];
                    if len > 0 {
                        self.stream.read_exact(&mut data).await?;
                    }
                    writer.write_all(&data).await?;
                    total += data.len() as u64;
                    on_progress(TransferProgress {
                        bytes_transferred: total,
                        total_bytes,
                    });
                }
                "DONE" => {
                    writer.flush().await?;
                    return Ok(total);
                }
                "FAIL" => {
                    let mut msg_buf = vec![0u8; len];
                    if len > 0 {
                        self.stream.read_exact(&mut msg_buf).await?;
                    }
                    return Err(AdbError::CommandFailed(
                        String::from_utf8_lossy(&msg_buf).into_owned(),
                    ));
                }
                other => {
                    return Err(AdbError::Protocol(format!(
                        "unexpected reply id: {}",
                        other
                    )));
                }
            }
        }
    }

    /// Receives a file from the remote path into a sibling `.part` file
    /// and renames it into place only on `DONE`.
    pub async fn recv_file<F>(
        &mut self,
        remote_path: &str,
        local_path: &Path,
        total_bytes: Option<u64>,
        cancel: &watch::Receiver<bool>,
        on_progress: F,
    ) -> Result<u64, AdbError>
    where
        F: FnMut(TransferProgress),
    {
        // Write to a sibling ".part" file and rename on DONE so a
        // cancelled or failed transfer never leaves a partial file at
        // the requested destination.
        let mut part_path = local_path.to_path_buf();
        if let Some(name) = local_path.file_name() {
            let mut file_name = name.to_os_string();
            file_name.push(".part");
            part_path.set_file_name(file_name);
        }
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&part_path)
            .await
            .map_err(AdbError::Io)?;
        match self
            .recv_writer(remote_path, &mut file, total_bytes, cancel, on_progress)
            .await
        {
            Ok(total) => {
                tokio::fs::rename(&part_path, local_path)
                    .await
                    .map_err(AdbError::Io)?;
                Ok(total)
            }
            Err(e) => {
                // Remove any partial output on cancellation or failure.
                let _ = tokio::fs::remove_file(&part_path).await;
                Err(e)
            }
        }
    }

    /// Gracefully closes the `sync:` connection.
    #[allow(unused_mut)]
    pub async fn quit(mut self) -> Result<(), AdbError> {
        let mut stream = self.stream;
        let mut frame = Vec::with_capacity(8);
        frame.extend_from_slice(b"QUIT");
        frame.extend_from_slice(&0u32.to_le_bytes());
        stream.write_all(&frame).await?;
        let _ = stream.shutdown().await;
        Ok(())
    }
}

/// Validates a remote path used in a `SEND` spec.
fn validate_remote_path(remote_path: &str) -> Result<(), AdbError> {
    if remote_path.contains(',') || remote_path.contains('\0') {
        return Err(AdbError::Protocol(format!(
            "invalid remote path: {}",
            remote_path
        )));
    }
    Ok(())
}

/// Returns true when the cancellation token has fired.
fn is_cancelled(cancel: &watch::Receiver<bool>) -> bool {
    *cancel.borrow()
}

/// Writes a `sync:` request frame: id (4 bytes) + length (u32 LE) + payload.
async fn write_sync_request(
    stream: &mut TcpStream,
    id: &[u8; 4],
    payload: &[u8],
) -> Result<(), AdbError> {
    let mut frame = Vec::with_capacity(8 + payload.len());
    frame.extend_from_slice(id);
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    stream.write_all(&frame).await?;
    Ok(())
}

/// Reads a `STAT` reply: id (4 bytes) + mode/size/mtime (u32 LE each).
async fn read_sync_stat(stream: &mut TcpStream) -> Result<SyncStat, AdbError> {
    let mut buf = [0u8; 16];
    stream.read_exact(&mut buf).await?;
    let id = std::str::from_utf8(&buf[0..4])
        .map_err(|e| AdbError::Protocol(format!("invalid stat reply id encoding: {}", e)))?;
    if id != "STAT" {
        return Err(AdbError::Protocol(format!(
            "unexpected stat reply id: {}",
            id
        )));
    }
    let mode = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let size = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
    let mtime = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
    Ok(SyncStat { mode, size, mtime })
}

/// Reads the `LIST` reply loop: `DENT` entries, terminated by `DONE`.
async fn read_sync_list(stream: &mut TcpStream) -> Result<Vec<SyncEntry>, AdbError> {
    let mut entries = Vec::new();
    loop {
        let mut id_buf = [0u8; 4];
        stream.read_exact(&mut id_buf).await?;
        let id = String::from_utf8_lossy(&id_buf).into_owned();
        match id.as_str() {
            "DENT" => {
                let mut buf = [0u8; 16];
                stream.read_exact(&mut buf).await?;
                let mode = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                let size = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                let mtime = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
                let name_len = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]) as usize;
                if name_len > MAX_SYNC_NAME {
                    return Err(AdbError::Protocol(format!(
                        "DENT name too large: {}",
                        name_len
                    )));
                }
                let mut name_buf = vec![0u8; name_len];
                if name_len > 0 {
                    stream.read_exact(&mut name_buf).await?;
                }
                let name = String::from_utf8_lossy(&name_buf).into_owned();
                entries.push(SyncEntry {
                    name,
                    mode,
                    size,
                    mtime,
                });
            }
            "DONE" => {
                // Remaining 16 bytes are ignored.
                let mut tail = [0u8; 16];
                stream.read_exact(&mut tail).await?;
                break;
            }
            "FAIL" => {
                let mut len_buf = [0u8; 4];
                stream.read_exact(&mut len_buf).await?;
                let msg_len =
                    u32::from_le_bytes([len_buf[0], len_buf[1], len_buf[2], len_buf[3]]) as usize;
                if msg_len > MAX_SYNC_MSG {
                    return Err(AdbError::Protocol(format!(
                        "FAIL message too large: {}",
                        msg_len
                    )));
                }
                let mut msg_buf = vec![0u8; msg_len];
                if msg_len > 0 {
                    stream.read_exact(&mut msg_buf).await?;
                }
                return Err(AdbError::CommandFailed(
                    String::from_utf8_lossy(&msg_buf).into_owned(),
                ));
            }
            other => {
                return Err(AdbError::Protocol(format!(
                    "unexpected list reply id: {}",
                    other
                )));
            }
        }
    }
    Ok(entries)
}

/// Reads the final `OKAY`/`FAIL` reply after `DONE` in a `SEND`.
async fn read_sync_final_reply(stream: &mut TcpStream) -> Result<SyncFinalReply, AdbError> {
    let mut id_buf = [0u8; 4];
    stream.read_exact(&mut id_buf).await?;
    let id = std::str::from_utf8(&id_buf)
        .map_err(|e| AdbError::Protocol(format!("invalid final reply id encoding: {}", e)))?;
    match id {
        "OKAY" => {
            let mut tail = [0u8; 4];
            stream.read_exact(&mut tail).await?;
            if tail != [0u8; 4] {
                return Err(AdbError::Protocol(
                    "OKAY final reply tail must be zero".to_string(),
                ));
            }
            Ok(SyncFinalReply::Okay)
        }
        "FAIL" => {
            let mut len_buf = [0u8; 4];
            stream.read_exact(&mut len_buf).await?;
            let msg_len =
                u32::from_le_bytes([len_buf[0], len_buf[1], len_buf[2], len_buf[3]]) as usize;
            if msg_len > MAX_SYNC_MSG {
                return Err(AdbError::Protocol(format!(
                    "FAIL message too large: {}",
                    msg_len
                )));
            }
            let mut msg_buf = vec![0u8; msg_len];
            if msg_len > 0 {
                stream.read_exact(&mut msg_buf).await?;
            }
            Ok(SyncFinalReply::Fail(
                String::from_utf8_lossy(&msg_buf).into_owned(),
            ))
        }
        other => Err(AdbError::Protocol(format!(
            "unexpected final reply id: {}",
            other
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        data_message, dent_entry, done_message, fail_message, final_fail, final_okay,
        frame_okay_no_payload, list_done_reply, read_frame, read_sync_request, stat_reply,
    };
    use crate::transport::AdbConfig;
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::watch;

    /// Performs the `host:transport:<serial>` / `sync:` handshake on a
    /// mock server stream and returns the stream for sync: traffic.
    async fn handshake_stream(mut stream: TcpStream) -> TcpStream {
        let cmd = read_frame(&mut stream).await.unwrap();
        assert!(cmd.starts_with("host:transport:"));
        stream.write_all(&frame_okay_no_payload()).await.unwrap();
        let cmd = read_frame(&mut stream).await.unwrap();
        assert_eq!(cmd, "sync:");
        stream.write_all(&frame_okay_no_payload()).await.unwrap();
        stream
    }

    /// Creates a `SyncClient` connected to a mock server bound at `addr`.
    async fn connect_mock(addr: std::net::SocketAddr) -> SyncClient {
        let config = AdbConfig { addr };
        SyncClient::connect(&config, "serial1").await.unwrap()
    }

    fn collect_progress() -> (
        std::sync::Arc<std::sync::Mutex<Vec<TransferProgress>>>,
        impl Fn(TransferProgress),
    ) {
        let progress = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = progress.clone();
        let callback = move |p: TransferProgress| {
            sink.lock().unwrap().push(p);
        };
        (progress, callback)
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[tokio::test]
    async fn stat_returns_stat_for_existing_file() {
        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "STAT");
                assert_eq!(payload, b"/sdcard/foo.bin");
                stream.write_all(&stat_reply(33188, 5, 123)).await.unwrap();
            });
            addr
        };
        let mut client = connect_mock(addr).await;
        let stat = client.stat("/sdcard/foo.bin").await.unwrap().unwrap();
        assert_eq!(stat.mode, 33188);
        assert_eq!(stat.size, 5);
        assert_eq!(stat.mtime, 123);
        assert!(stat.is_file());
    }

    #[tokio::test]
    async fn stat_returns_none_for_missing_file() {
        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (_id, _payload) = read_sync_request(&mut stream).await.unwrap();
                stream.write_all(&stat_reply(0, 0, 0)).await.unwrap();
            });
            addr
        };
        let mut client = connect_mock(addr).await;
        let stat = client.stat("/sdcard/missing").await.unwrap();
        assert!(stat.is_none());
    }

    #[tokio::test]
    async fn stat_reports_directory_mode() {
        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (_id, _payload) = read_sync_request(&mut stream).await.unwrap();
                stream.write_all(&stat_reply(0o040755, 0, 0)).await.unwrap();
            });
            addr
        };
        let mut client = connect_mock(addr).await;
        let stat = client.stat("/sdcard").await.unwrap().unwrap();
        assert!(stat.is_dir());
        assert!(!stat.is_file());
    }

    #[tokio::test]
    async fn list_parses_dent_entries_and_done() {
        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "LIST");
                assert_eq!(payload, b"/sdcard");
                stream
                    .write_all(&dent_entry("file.txt", 33188, 5, 1))
                    .await
                    .unwrap();
                stream
                    .write_all(&dent_entry("日本語", 16877, 0, 2))
                    .await
                    .unwrap();
                stream.write_all(&list_done_reply()).await.unwrap();
            });
            addr
        };
        let mut client = connect_mock(addr).await;
        let entries = client.list("/sdcard").await.unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "file.txt");
        assert!(entries[0].is_file());
        assert_eq!(entries[1].name, "日本語");
        assert!(entries[1].is_dir());
    }

    #[tokio::test]
    async fn list_returns_fail_error() {
        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (_id, _payload) = read_sync_request(&mut stream).await.unwrap();
                stream.write_all(&fail_message("boom")).await.unwrap();
            });
            addr
        };
        let mut client = connect_mock(addr).await;
        let err = client.list("/sdcard").await.unwrap_err();
        assert!(matches!(err, AdbError::CommandFailed(ref m) if m == "boom"));
    }

    #[tokio::test]
    async fn send_file_streams_64k_chunks_with_progress() {
        // 150000 bytes -> 65536 + 65536 + 18928 DATA chunks.
        let data = pattern(150000);
        let path = std::env::temp_dir().join("magpie_sync_send_test.bin");
        tokio::fs::write(&path, &data).await.unwrap();

        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "SEND");
                assert_eq!(payload, b"/sdcard/foo.bin,33188");
                for expected_len in [65536usize, 65536, 18928] {
                    let (id, payload) = read_sync_request(&mut stream).await.unwrap();
                    assert_eq!(id, "DATA");
                    assert_eq!(payload.len(), expected_len);
                }
                let (id, payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "DONE");
                assert_eq!(payload.len(), 4);
                stream.write_all(&final_okay()).await.unwrap();
            });
            addr
        };

        let (_progress, on_progress) = collect_progress();
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let mut client = connect_mock(addr).await;
        let total = client
            .send_file(
                &path,
                "/sdcard/foo.bin",
                DEFAULT_FILE_MODE,
                &cancel_rx,
                on_progress,
            )
            .await
            .unwrap();
        assert_eq!(total, 150000);
        let progress = _progress.lock().unwrap();
        assert_eq!(progress.len(), 3);
        assert_eq!(progress[0].bytes_transferred, 65536);
        assert_eq!(progress[0].total_bytes, Some(150000));
        assert_eq!(progress[1].bytes_transferred, 131072);
        assert_eq!(progress[2].bytes_transferred, 150000);
    }

    #[tokio::test]
    async fn send_file_returns_fail_on_final_reply() {
        let path = std::env::temp_dir().join("magpie_sync_send_fail.bin");
        tokio::fs::write(&path, b"0123456789").await.unwrap();

        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, _payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "SEND");
                let (id, payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "DATA");
                assert_eq!(payload.len(), 10);
                let (id, _payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "DONE");
                stream.write_all(&final_fail("boom")).await.unwrap();
            });
            addr
        };

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let mut client = connect_mock(addr).await;
        let err = client
            .send_file(
                &path,
                "/sdcard/foo.bin",
                DEFAULT_FILE_MODE,
                &cancel_rx,
                |_p: TransferProgress| {},
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AdbError::CommandFailed(ref m) if m == "boom"));
    }

    #[tokio::test]
    async fn send_file_cancelled_mid_transfer() {
        // 300000 bytes; cancellation fires after the first chunk.
        let data = pattern(300000);
        let path = std::env::temp_dir().join("magpie_sync_send_cancel.bin");
        tokio::fs::write(&path, &data).await.unwrap();

        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, _payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "SEND");
                let (id, payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "DATA");
                assert_eq!(payload.len(), 65536);
                // Do not send further DATA or DONE; hold the stream open.
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            });
            addr
        };

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let tx_for_cancel = cancel_tx.clone();
        let on_progress = move |p: TransferProgress| {
            if p.bytes_transferred == 65536 {
                let _ = tx_for_cancel.send(true);
            }
        };
        let mut client = connect_mock(addr).await;
        let err = client
            .send_file(
                &path,
                "/sdcard/foo.bin",
                DEFAULT_FILE_MODE,
                &cancel_rx,
                on_progress,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AdbError::Cancelled));
    }

    #[tokio::test]
    async fn recv_writer_writes_multi_chunk_data() {
        // 66536 bytes -> 65536 + 1000 DATA chunks, then DONE.
        let data = pattern(66536);
        let path = std::env::temp_dir().join("magpie_sync_recv_writer_test.bin");
        let _ = std::fs::remove_file(&path);

        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let mock_data = data.clone();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, _payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "RECV");
                stream
                    .write_all(&data_message(&mock_data[..65536]))
                    .await
                    .unwrap();
                stream
                    .write_all(&data_message(&mock_data[65536..]))
                    .await
                    .unwrap();
                stream.write_all(&done_message()).await.unwrap();
            });
            addr
        };

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let (progress, on_progress) = collect_progress();
        let mut file = tokio::fs::File::create(&path).await.unwrap();
        let mut client = connect_mock(addr).await;
        let total = client
            .recv_writer(
                "/sdcard/file.bin",
                &mut file,
                Some(66536),
                &cancel_rx,
                on_progress,
            )
            .await
            .unwrap();
        assert_eq!(total, 66536);
        let content = tokio::fs::read(&path).await.unwrap();
        assert_eq!(content, data);
        let progress = progress.lock().unwrap();
        assert_eq!(progress.len(), 2);
        assert_eq!(progress[0].bytes_transferred, 65536);
        assert_eq!(progress[0].total_bytes, Some(66536));
        assert_eq!(progress[1].bytes_transferred, 66536);
    }

    #[tokio::test]
    async fn recv_file_writes_byte_for_byte() {
        let data = pattern(66536);
        let path = std::env::temp_dir().join("magpie_sync_recv_file_test.bin");

        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let mock_data = data.clone();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, _payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "RECV");
                stream
                    .write_all(&data_message(&mock_data[..65536]))
                    .await
                    .unwrap();
                stream
                    .write_all(&data_message(&mock_data[65536..]))
                    .await
                    .unwrap();
                stream.write_all(&done_message()).await.unwrap();
            });
            addr
        };

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let (progress, on_progress) = collect_progress();
        let mut client = connect_mock(addr).await;
        let total = client
            .recv_file(
                "/sdcard/file.bin",
                &path,
                Some(66536),
                &cancel_rx,
                on_progress,
            )
            .await
            .unwrap();
        assert_eq!(total, 66536);
        let content = tokio::fs::read(&path).await.unwrap();
        assert_eq!(content, data);
        let progress = progress.lock().unwrap();
        assert_eq!(progress.len(), 2);
        assert_eq!(progress[1].bytes_transferred, 66536);
    }

    #[tokio::test]
    async fn recv_writer_returns_fail_error() {
        let path = std::env::temp_dir().join("magpie_sync_recv_fail_test.bin");
        let _ = std::fs::remove_file(&path);

        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, _payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "RECV");
                stream.write_all(&fail_message("boom")).await.unwrap();
            });
            addr
        };

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let mut file = tokio::fs::File::create(&path).await.unwrap();
        let mut client = connect_mock(addr).await;
        let err = client
            .recv_writer(
                "/sdcard/file.bin",
                &mut file,
                Some(0),
                &cancel_rx,
                |_p: TransferProgress| {},
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AdbError::CommandFailed(ref m) if m == "boom"));
    }

    #[tokio::test]
    async fn recv_writer_unexpected_id_protocol_error() {
        let path = std::env::temp_dir().join("magpie_sync_recv_bogus.bin");
        let _ = std::fs::remove_file(&path);

        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, _payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "RECV");
                let mut bogus = b"BOGUS".to_vec();
                bogus.extend_from_slice(&0u32.to_le_bytes());
                stream.write_all(&bogus).await.unwrap();
            });
            addr
        };

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let mut file = tokio::fs::File::create(&path).await.unwrap();
        let mut client = connect_mock(addr).await;
        let err = client
            .recv_writer(
                "/sdcard/file.bin",
                &mut file,
                Some(0),
                &cancel_rx,
                |_p: TransferProgress| {},
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AdbError::Protocol(_)));
    }

    #[tokio::test]
    async fn recv_file_cancelled_removes_partial() {
        // One DATA chunk is sent, then the mock holds the stream open;
        // cancellation fires from the progress callback.
        let data = pattern(65536);
        let path = std::env::temp_dir().join("magpie_sync_recv_cancel.bin");
        let mut part_path = path.clone();
        if let Some(name) = path.file_name() {
            let mut s = name.to_os_string();
            s.push(".part");
            part_path.set_file_name(s);
        }

        let addr = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = handshake_stream(stream).await;
                let (id, _payload) = read_sync_request(&mut stream).await.unwrap();
                assert_eq!(id, "RECV");
                stream
                    .write_all(&data_message(&data[..65536]))
                    .await
                    .unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            });
            addr
        };

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let tx_for_cancel = cancel_tx.clone();
        let on_progress = move |p: TransferProgress| {
            if p.bytes_transferred == 65536 {
                let _ = tx_for_cancel.send(true);
            }
        };
        let mut client = connect_mock(addr).await;
        let err = client
            .recv_file(
                "/sdcard/file.bin",
                &path,
                Some(65536),
                &cancel_rx,
                on_progress,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AdbError::Cancelled));
        assert!(!part_path.exists());
    }
}
