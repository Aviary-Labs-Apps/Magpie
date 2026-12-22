//! ADB smart-socket transport layer for communicating with the ADB daemon.

use crate::{AdbError, encode_smart_socket_frame};
use std::net::SocketAddr;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Configuration for ADB server connection.
#[derive(Debug, Clone)]
pub struct AdbConfig {
    /// The address of the ADB server.
    pub addr: SocketAddr,
}

impl Default for AdbConfig {
    fn default() -> Self {
        Self {
            addr: SocketAddr::from(([127, 0, 0, 1], 5037)),
        }
    }
}

/// Maximum payload size accepted from an ADB response hex length prefix.
const MAX_HEX_PAYLOAD: usize = 16 * 1024 * 1024;

/// Reads the 4-byte status word (`OKAY` or `FAIL`) from an ADB response stream.
///
/// The status is returned as a validated `String` containing exactly
/// `OKAY` or `FAIL`; any other 4-byte value is a protocol error.
pub async fn read_status<S>(stream: &mut S) -> Result<String, AdbError>
where
    S: AsyncRead + Unpin,
{
    let mut status = [0u8; 4];
    stream.read_exact(&mut status).await?;
    let status = std::str::from_utf8(&status)
        .map_err(|e| AdbError::Protocol(format!("invalid status encoding: {}", e)))?;
    if status != "OKAY" && status != "FAIL" {
        return Err(AdbError::Protocol(format!("unexpected status: {}", status)));
    }
    Ok(status.to_string())
}

/// Reads a response payload length prefix (4 ASCII hex bytes) followed by
/// the payload itself.
pub async fn read_hex_length_payload<S>(stream: &mut S) -> Result<Vec<u8>, AdbError>
where
    S: AsyncRead + Unpin,
{
    let mut len_bytes = [0u8; 4];
    stream.read_exact(&mut len_bytes).await?;
    let hex = std::str::from_utf8(&len_bytes)
        .map_err(|e| AdbError::Protocol(format!("invalid length encoding: {}", e)))?;
    let length = u32::from_str_radix(hex, 16)
        .map_err(|e| AdbError::Protocol(format!("invalid hex length: {}", e)))?
        as usize;
    if length > MAX_HEX_PAYLOAD {
        return Err(AdbError::Protocol(format!(
            "payload length too large: {}",
            length
        )));
    }
    let mut payload = vec![0u8; length];
    if length > 0 {
        stream.read_exact(&mut payload).await?;
    }
    Ok(payload)
}

/// Sends a framed request and expects a bare `OKAY` status without a
/// payload length prefix.
///
/// Used for commands such as `host:transport:<serial>` and `sync:` whose
/// responses carry no payload framing.
pub async fn send_request_expect_okay<S>(stream: &mut S, command: &str) -> Result<(), AdbError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let frame = encode_smart_socket_frame(command)?;
    stream.write_all(&frame).await?;
    let status = read_status(stream).await?;
    if status == "OKAY" {
        Ok(())
    } else {
        Err(AdbError::CommandFailed("ADB command failed".to_string()))
    }
}

/// An ADB smart-socket client connection.
pub struct AdbClient {
    addr: SocketAddr,
    stream: Option<tokio::net::TcpStream>,
}

impl AdbClient {
    /// Creates a new ADB client connected to the configured address.
    pub async fn connect(config: AdbConfig) -> Result<Self, AdbError> {
        let stream = tokio::net::TcpStream::connect(config.addr)
            .await
            .map_err(|e| {
                AdbError::DaemonUnavailable(format!(
                    "Failed to connect to ADB server at {}: {}",
                    config.addr, e
                ))
            })?;

        Ok(AdbClient {
            addr: config.addr,
            stream: Some(stream),
        })
    }

    /// Creates a new ADB client and switches it to a device transport.
    ///
    /// The client connects to `config.addr` and then switches to the
    /// transport for `serial`, staying on the same TCP stream.
    pub async fn connect_device(config: AdbConfig, serial: &str) -> Result<Self, AdbError> {
        let mut client = Self::connect(config).await?;
        client.switch_to_transport(serial).await?;
        Ok(client)
    }

    /// Returns the configured ADB server address.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Ensures the ADB server is running.
    ///
    /// This method probes the ADB server address. If connection fails with a
    /// ConnectionRefused error, it attempts to start the ADB server by running
    /// `adb start-server` and then retries the connection.
    pub async fn ensure_server_running(config: &AdbConfig) -> Result<(), AdbError> {
        // First try to connect to the ADB server
        match tokio::net::TcpStream::connect(config.addr).await {
            Ok(_) => return Ok(()), // Connection successful
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                // Connection refused, attempt to start the server
            }
            Err(e) => {
                return Err(AdbError::DaemonUnavailable(format!(
                    "Failed to connect to ADB server at {}: {}",
                    config.addr, e
                )));
            }
        }

        // Locate adb executable and start the server
        let adb_path = Self::find_adb_executable()?;
        let output = tokio::process::Command::new(&adb_path)
            .arg("start-server")
            .output()
            .await
            .map_err(|e| {
                AdbError::DaemonUnavailable(format!("Failed to start ADB server: {}", e))
            })?;

        if !output.status.success() {
            return Err(AdbError::DaemonUnavailable(format!(
                "ADB server failed to start: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }

        // Retry connection with a timeout
        let retry_duration = std::time::Duration::from_secs(5);
        let retry_interval = std::time::Duration::from_millis(100);
        let deadline = std::time::Instant::now() + retry_duration;

        loop {
            match tokio::net::TcpStream::connect(config.addr).await {
                Ok(_) => return Ok(()), // Connection successful
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    if std::time::Instant::now() >= deadline {
                        break;
                    }
                    tokio::time::sleep(retry_interval).await;
                }
                Err(e) => {
                    return Err(AdbError::DaemonUnavailable(format!(
                        "Failed to connect to ADB server after starting daemon: {}",
                        e
                    )));
                }
            }
        }

        Err(AdbError::DaemonUnavailable(format!(
            "ADB server did not start within {} seconds at {}",
            retry_duration.as_secs(),
            config.addr
        )))
    }

    /// Finds the adb executable in the assets directory or PATH.
    pub fn find_adb_executable() -> Result<String, AdbError> {
        // First check if adb is available in PATH
        if let Ok(path) = which::which("adb") {
            return Ok(path.to_string_lossy().to_string());
        }

        // If not found in PATH, try to locate it in assets
        #[cfg(target_os = "windows")]
        let adb_filename = "adb.exe";

        #[cfg(not(target_os = "windows"))]
        let adb_filename = "adb";

        let asset_path = format!(
            "assets/platform-tools/{}/{}",
            std::env::consts::OS,
            adb_filename
        );

        if std::path::Path::new(&asset_path).exists() {
            return Ok(asset_path);
        }

        Err(AdbError::DaemonUnavailable(
            "Could not find adb executable in PATH or assets directory".to_string(),
        ))
    }

    /// Sends a host command and reads the response.
    pub async fn send_host_command(&mut self, command: &str) -> Result<Vec<u8>, AdbError> {
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| AdbError::Protocol("Client not connected".to_string()))?;

        let frame = encode_smart_socket_frame(command)?;
        stream.write_all(&frame).await.map_err(AdbError::Io)?;

        // Read status (4 bytes)
        let mut status_bytes = [0u8; 4];
        stream
            .read_exact(&mut status_bytes)
            .await
            .map_err(|e| AdbError::Protocol(format!("Failed to read status: {}", e)))?;

        let status = std::str::from_utf8(&status_bytes)
            .map_err(|e| AdbError::Protocol(format!("Invalid status encoding: {}", e)))?;

        match status {
            "OKAY" => {
                // Read payload length (4-byte ASCII hex) then the payload.
                let payload = read_hex_length_payload(stream).await?;
                Ok(payload)
            }
            "FAIL" => {
                // Read error message length (4-byte ASCII hex) then the message.
                let error_msg = read_hex_length_payload(stream).await?;
                Err(AdbError::CommandFailed(
                    String::from_utf8_lossy(&error_msg).into_owned(),
                ))
            }
            _ => Err(AdbError::Protocol(format!("Unexpected status: {}", status))),
        }
    }

    /// Switches the connection to a device transport.
    ///
    /// This method sends a `host:transport:<serial>` command and expects a
    /// bare `OKAY` status. The ADB protocol requires staying on the same
    /// TCP stream, so no new connection is opened here.
    pub async fn switch_to_transport(&mut self, serial: &str) -> Result<(), AdbError> {
        let command = format!("host:transport:{}", serial);
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| AdbError::Protocol("Client not connected".to_string()))?;
        send_request_expect_okay(stream, &command).await
    }

    /// Returns a mutable reference to the active transport stream.
    pub fn stream_mut(&mut self) -> Result<&mut tokio::net::TcpStream, AdbError> {
        self.stream
            .as_mut()
            .ok_or_else(|| AdbError::Protocol("Client not connected".to_string()))
    }

    /// Consumes the client and returns its transport stream.
    pub fn into_stream(self) -> Result<tokio::net::TcpStream, AdbError> {
        self.stream
            .ok_or_else(|| AdbError::Protocol("Client not connected".to_string()))
    }

    /// Executes a shell command and returns stdout.
    pub async fn execute_stdout(&mut self, command: &str) -> Result<Vec<u8>, AdbError> {
        let full_command = format!("shell:{}", command);
        let response = self.send_host_command(&full_command).await?;

        // Parse shell response - first 4 bytes are exit code, rest is stdout
        if response.len() < 4 {
            return Err(AdbError::Protocol("Shell response too short".to_string()));
        }

        Ok(response[4..].to_vec())
    }

    /// Executes a shell command and returns the exit code.
    pub async fn execute_exit_code(&mut self, command: &str) -> Result<i32, AdbError> {
        let full_command = format!("shell:{}", command);
        let response = self.send_host_command(&full_command).await?;

        if response.len() < 4 {
            return Err(AdbError::Protocol("Shell response too short".to_string()));
        }

        Ok(i32::from_be_bytes([
            response[0],
            response[1],
            response[2],
            response[3],
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        frame_fail_payload, frame_okay_no_payload, frame_okay_payload, read_frame,
    };

    /// Spawns a mock ADB server that accepts a single connection, reads
    /// one framed request, and writes the given response bytes.
    async fn spawn_mock_server(response: Vec<u8>) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_frame(&mut stream).await;
            stream.write_all(&response).await.unwrap();
        });
        addr
    }

    #[tokio::test]
    async fn send_host_command_reads_hex_length_payload() {
        let payload = "some payload".to_string();
        let addr = spawn_mock_server(frame_okay_payload(&payload)).await;
        let config = AdbConfig { addr };
        let mut client = AdbClient::connect(config).await.unwrap();
        let response = client.send_host_command("host:version").await.unwrap();
        assert_eq!(response, payload.as_bytes());
    }

    #[tokio::test]
    async fn send_host_command_decodes_fail_message() {
        let addr = spawn_mock_server(frame_fail_payload("boom")).await;
        let config = AdbConfig { addr };
        let mut client = AdbClient::connect(config).await.unwrap();
        let err = client.send_host_command("host:version").await.unwrap_err();
        assert!(matches!(err, AdbError::CommandFailed(ref m) if m == "boom"));
    }

    #[tokio::test]
    async fn switch_to_transport_keeps_same_stream() {
        // The mock reads two frames: the host:transport request, then a
        // follow-up request proving the stream was not replaced.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let first = read_frame(&mut stream).await.unwrap();
            assert!(first.starts_with("host:transport:"));
            stream.write_all(&frame_okay_no_payload()).await.unwrap();
            let second = read_frame(&mut stream).await.unwrap();
            assert!(second.starts_with("host:version"));
            stream
                .write_all(&frame_okay_payload("payload"))
                .await
                .unwrap();
        });

        let config = AdbConfig { addr };
        let mut client = AdbClient::connect(config).await.unwrap();
        client.switch_to_transport("serial1").await.unwrap();
        let response = client.send_host_command("host:version").await.unwrap();
        assert_eq!(response, b"payload");
    }

    #[test]
    fn default_adb_config_addr_is_loopback_5037() {
        assert_eq!(AdbConfig::default().addr, "127.0.0.1:5037".parse().unwrap());
    }
}
