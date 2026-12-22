//! Unified `scrcpy-server 5.0.1` session lifecycle: launch, monitor, and
//! cleanly tear down a single server instance per device.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncRead};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::watch;
use tokio::time::timeout;

use crate::{AudioCodec, SCRCPY_SERVER_VERSION, ScrcpyError, VideoCodec};
use magpie_adb::commands::TunnelManager;
use magpie_adb::sync::{DEFAULT_FILE_MODE, SyncClient, TransferProgress};
use magpie_adb::transport::{AdbClient, AdbConfig};

/// Remote path on the device where the server jar is pushed.
pub const SERVER_JAR_REMOTE_PATH: &str = "/data/local/tmp/scrcpy-server.jar";

/// Source of captured audio for the unified server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSource {
    Output,
    Playback,
    Mic,
}

impl AudioSource {
    /// Returns the CLI parameter value accepted by `scrcpy-server`.
    pub fn as_server_arg(self) -> &'static str {
        match self {
            Self::Output => "output",
            Self::Playback => "playback",
            Self::Mic => "mic",
        }
    }
}

/// Configuration for a unified `scrcpy-server` session.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// ADB connection configuration.
    pub adb_config: AdbConfig,
    /// Target device serial.
    pub serial: String,
    /// Path to the local `scrcpy-server.jar` to push.
    pub server_jar_path: PathBuf,
    /// Explicit adb binary path, when already resolved.
    pub adb_binary: Option<PathBuf>,
    /// Video codec for the unified server.
    pub video_codec: VideoCodec,
    /// Whether the audio capture is enabled.
    pub audio_enabled: bool,
    /// Audio codec for the unified server.
    pub audio_codec: AudioCodec,
    /// Source of the audio capture.
    pub audio_source: AudioSource,
    /// Whether the control socket is enabled.
    pub control_enabled: bool,
    /// Maximum video size (`0` = native).
    pub max_size: u32,
    /// Video bit rate.
    pub video_bit_rate: u32,
    /// Maximum frames per second.
    pub max_fps: u32,
    /// Whether to keep the device awake.
    pub stay_awake: bool,
    /// Virtual display specification (e.g., `"1280x720/240"`).
    pub new_display: Option<String>,
    /// App to launch on the device.
    pub start_app: Option<String>,
    /// Timeout for socket acceptance.
    pub accept_timeout: Duration,
    /// Maximum retained log lines.
    pub max_log_lines: usize,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            adb_config: AdbConfig::default(),
            serial: String::new(),
            server_jar_path: default_server_jar_path(),
            adb_binary: None,
            video_codec: VideoCodec::H264,
            audio_enabled: true,
            audio_codec: AudioCodec::Opus,
            audio_source: AudioSource::Output,
            control_enabled: true,
            max_size: 1600,
            video_bit_rate: 8_000_000,
            max_fps: 60,
            stay_awake: false,
            new_display: None,
            start_app: None,
            accept_timeout: Duration::from_secs(10),
            max_log_lines: 200,
        }
    }
}

/// Default server jar path relative to the current directory.
pub fn default_server_jar_path() -> PathBuf {
    PathBuf::from("assets").join("scrcpy-server.jar")
}

impl SessionConfig {
    /// Validates the configuration, e.g., that the server jar exists.
    pub fn validate(&self) -> Result<(), ScrcpyError> {
        if !self.server_jar_path.is_file() {
            return Err(ScrcpyError::InvalidConfig(format!(
                "server jar not found: {}",
                self.server_jar_path.display()
            )));
        }
        Ok(())
    }
}

/// Builds the `scrcpy-server` argument list for the given scid and config.
pub fn build_server_args(scid_hex: &str, cfg: &SessionConfig) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    args.push("-s".to_string());
    args.push(cfg.serial.clone());
    args.push("shell".to_string());
    args.push(format!("CLASSPATH={}", SERVER_JAR_REMOTE_PATH));
    args.push("app_process".to_string());
    args.push("/".to_string());
    args.push("com.genymobile.scrcpy.Server".to_string());
    args.push(SCRCPY_SERVER_VERSION.to_string());
    args.push(format!("scid={scid_hex}"));
    args.push("log_level=info".to_string());
    args.push("video=true".to_string());
    args.push(format!("video_codec={}", cfg.video_codec.as_server_arg()));
    if cfg.max_size > 0 {
        args.push(format!("max_size={}", cfg.max_size));
    }
    args.push(format!("video_bit_rate={}", cfg.video_bit_rate));
    args.push(format!("max_fps={}", cfg.max_fps));
    args.push(format!(
        "audio={}",
        if cfg.audio_enabled { "true" } else { "false" }
    ));
    args.push(format!("audio_codec={}", cfg.audio_codec.as_server_arg()));
    args.push(format!("audio_source={}", cfg.audio_source.as_server_arg()));
    args.push(format!(
        "control={}",
        if cfg.control_enabled { "true" } else { "false" }
    ));
    args.push("cleanup=true".to_string());
    if let Some(display) = &cfg.new_display {
        args.push(format!("new_display={display}"));
    }
    if let Some(app) = &cfg.start_app {
        args.push(format!("start_app={app}"));
    }
    args
}

/// Atomic counter mixed with the current time for scid generation.
static SCID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn next_scid() -> u32 {
    let counter = SCID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut seed =
        counter.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ nanos.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    loop {
        let value = (seed & 0x7fff_fffe) as u32;
        if value != 0 {
            return value;
        }
        seed = seed.wrapping_add(1);
    }
}

/// Generates a unique scid as 8 lowercase hex characters.
pub fn generate_scid() -> String {
    format!("{:08x}", next_scid())
}

/// Bounded, FIFO log buffer for child process output.
#[derive(Clone)]
pub struct ServerLogBuffer {
    max_lines: usize,
    inner: Arc<Mutex<VecDeque<String>>>,
}

fn lock_buffer(buf: &Mutex<VecDeque<String>>) -> MutexGuard<'_, VecDeque<String>> {
    match buf.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl ServerLogBuffer {
    /// Creates a buffer retaining at most `max_lines` lines.
    pub fn new(max_lines: usize) -> Self {
        Self {
            max_lines: max_lines.max(1),
            inner: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    /// Appends a line, evicting the oldest entry when at capacity.
    pub fn push(&self, line: impl Into<String>) {
        let mut buffer = lock_buffer(&self.inner);
        if buffer.len() >= self.max_lines {
            let _ = buffer.pop_front();
        }
        buffer.push_back(line.into());
    }

    /// Returns the retained lines, oldest first.
    pub async fn recent_logs(&self) -> Vec<String> {
        let buffer = lock_buffer(&self.inner);
        buffer.iter().cloned().collect()
    }

    /// Returns the most recent retained line, if any.
    pub fn last_line(&self) -> Option<String> {
        let buffer = lock_buffer(&self.inner);
        buffer.back().cloned()
    }
}

/// Streams accepted from a session, owned by the consumer.
#[derive(Debug)]
pub struct SessionHandles {
    /// Video stream (socket #1).
    pub video: Option<TcpStream>,
    /// Audio stream (socket #2, when audio is enabled).
    pub audio: Option<TcpStream>,
    /// Control stream (next socket, when control is enabled).
    pub control: Option<TcpStream>,
}

/// A unified `scrcpy-server` session for one device.
pub struct ScrcpySession {
    serial: String,
    socket_name: String,
    child: Option<Child>,
    tunnel: Option<TunnelManager>,
    video_stream: Option<TcpStream>,
    audio_stream: Option<TcpStream>,
    control_stream: Option<TcpStream>,
    log_buffer: ServerLogBuffer,
    shut_down: bool,
}

impl ScrcpySession {
    fn new(max_log_lines: usize) -> Self {
        Self {
            serial: String::new(),
            socket_name: String::new(),
            child: None,
            tunnel: None,
            video_stream: None,
            audio_stream: None,
            control_stream: None,
            log_buffer: ServerLogBuffer::new(max_log_lines),
            shut_down: false,
        }
    }

    /// The target device serial.
    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// The remote device socket path for this session.
    pub fn socket_name(&self) -> &str {
        &self.socket_name
    }

    /// Returns the accepted streams, taking ownership from the session.
    pub fn take_streams(&mut self) -> SessionHandles {
        SessionHandles {
            video: self.video_stream.take(),
            audio: self.audio_stream.take(),
            control: self.control_stream.take(),
        }
    }

    /// Returns the retained child output logs.
    pub async fn recent_logs(&self) -> Vec<String> {
        self.log_buffer.recent_logs().await
    }

    /// Runs the startup phases: jar check, adb server, jar push, targeted
    /// reverse tunnel, child spawn, and socket acceptance.
    async fn start_phase(&mut self, config: &SessionConfig) -> Result<(), ScrcpyError> {
        config.validate()?;
        AdbClient::ensure_server_running(&config.adb_config).await?;

        let scid_hex = generate_scid();
        self.socket_name = format!("localabstract:scrcpy_{scid_hex}");
        self.serial = config.serial.clone();

        // Bind an ephemeral local listener for the reverse tunnel.
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let local_addr = listener.local_addr()?;

        // Push the server jar to the device via the sync: protocol.
        let mut sync = SyncClient::connect(
            &AdbConfig {
                addr: config.adb_config.addr,
            },
            &config.serial,
        )
        .await?;
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        sync.send_file(
            &config.server_jar_path,
            SERVER_JAR_REMOTE_PATH,
            DEFAULT_FILE_MODE,
            &cancel_rx,
            |_progress: TransferProgress| {},
        )
        .await?;

        // Establish the targeted reverse tunnel over the device transport.
        let adb_client =
            AdbClient::connect_device(config.adb_config.clone(), &config.serial).await?;
        let mut tunnel_mgr = TunnelManager::new(adb_client, &config.serial);
        tunnel_mgr
            .reverse_forward(local_addr, self.socket_name.as_str())
            .await?;
        self.tunnel = Some(tunnel_mgr);

        // Spawn the single unified server child process.
        let adb_path = resolve_adb_path(&config.adb_binary)?;
        let args = build_server_args(&scid_hex, config);
        let mut command = Command::new(&adb_path);
        for arg in &args {
            command.arg(arg);
        }
        let mut child = command
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        // Drain child stdout/stderr into the bounded log buffer.
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        if let Some(out) = stdout {
            tokio::spawn(drain_child_output(out, self.log_buffer.clone(), false));
        }
        if let Some(err) = stderr {
            tokio::spawn(drain_child_output(err, self.log_buffer.clone(), true));
        }
        self.child = Some(child);

        // Accept the expected reverse sockets: video (#1), audio (#2 when
        // enabled), and control (next when enabled).
        let video = accept_stream(&listener, config.accept_timeout).await?;
        self.video_stream = Some(video);
        if config.audio_enabled {
            let audio = accept_stream(&listener, config.accept_timeout).await?;
            self.audio_stream = Some(audio);
        }
        if config.control_enabled {
            let control = accept_stream(&listener, config.accept_timeout).await?;
            self.control_stream = Some(control);
        }
        Ok(())
    }

    /// Shuts the session down: idempotent, kills the child, removes only
    /// this session's reverse tunnel, and closes the accepted streams.
    pub async fn shutdown(&mut self) -> Result<(), ScrcpyError> {
        if self.shut_down {
            return Ok(());
        }
        self.shut_down = true;
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = timeout(Duration::from_secs(2), child.wait()).await;
        }
        if let Some(tunnel) = self.tunnel.take() {
            let socket_name = self.socket_name.clone();
            let mut tunnel = tunnel;
            if tunnel.reverse_kill(&socket_name).await.is_err() {
                tracing::warn!("failed to remove scrcpy reverse tunnel: {socket_name}");
            }
        }
        // Close the accepted streams; callers may have taken them first.
        self.video_stream = None;
        self.audio_stream = None;
        self.control_stream = None;
        Ok(())
    }
}

/// Starts a session, cleaning up partial resources on failure.
pub async fn start(config: SessionConfig) -> Result<ScrcpySession, ScrcpyError> {
    let max_log_lines = config.max_log_lines;
    let mut session = ScrcpySession::new(max_log_lines);
    let result = session.start_phase(&config).await;
    match result {
        Ok(()) => Ok(session),
        Err(error) => {
            session.cleanup_partial().await;
            Err(attach_last_log(error, &session))
        }
    }
}

impl ScrcpySession {
    /// Best-effort cleanup for a failed startup: kill the child and remove
    /// only this session's reverse tunnel.
    async fn cleanup_partial(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = timeout(Duration::from_secs(2), child.wait()).await;
        }
        if let Some(tunnel) = self.tunnel.take() {
            let socket_name = self.socket_name.clone();
            let mut tunnel = tunnel;
            if tunnel.reverse_kill(&socket_name).await.is_err() {
                tracing::warn!("failed to remove scrcpy reverse tunnel: {socket_name}");
            }
        }
    }

    fn last_log_line(&self) -> Option<String> {
        self.log_buffer.last_line()
    }
}

fn attach_last_log(error: ScrcpyError, session: &ScrcpySession) -> ScrcpyError {
    if let Some(last) = session.last_log_line()
        && !error.to_string().contains(&last)
    {
        return ScrcpyError::Timeout(format!("{error} (last log: {last})"));
    }
    error
}

/// Accepts one reverse socket, applying nodelay, within the timeout.
async fn accept_stream(
    listener: &TcpListener,
    timeout: Duration,
) -> Result<TcpStream, ScrcpyError> {
    let accept = tokio::time::timeout(timeout, listener.accept());
    let (stream, _) = match accept.await {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => return Err(error.into()),
        Err(_) => {
            return Err(ScrcpyError::Timeout(format!(
                "timed out after {:?} waiting for scrcpy socket",
                timeout
            )));
        }
    };
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// Drains a child process output stream into the log buffer, logging via
/// `tracing` for diagnostics.
async fn drain_child_output(
    stream: impl AsyncRead + Unpin + Send + 'static,
    buffer: ServerLogBuffer,
    is_stderr: bool,
) {
    let mut reader = tokio::io::BufReader::new(stream);
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line).await {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
                if is_stderr {
                    tracing::warn!("scrcpy-server stderr: {trimmed}");
                } else {
                    tracing::debug!("scrcpy-server stdout: {trimmed}");
                }
                buffer.push(trimmed);
            }
            Err(_) => break,
        }
    }
}

/// Resolves the adb binary path, preferring an explicit override.
fn resolve_adb_path(adb_binary: &Option<PathBuf>) -> Result<PathBuf, ScrcpyError> {
    if let Some(path) = adb_binary {
        return Ok(path.clone());
    }
    let found = AdbClient::find_adb_executable()?;
    Ok(PathBuf::from(found))
}

impl Drop for ScrcpySession {
    fn drop(&mut self) {
        if !self.shut_down {
            if let Some(mut child) = self.child.take() {
                let _ = child.start_kill();
            }
            if let Some(tunnel) = self.tunnel.take()
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                let socket_name = self.socket_name.clone();
                handle.spawn(async move {
                    let mut tunnel = tunnel;
                    if tunnel.reverse_kill(&socket_name).await.is_err() {
                        tracing::warn!("failed to remove scrcpy reverse tunnel: {socket_name}");
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> SessionConfig {
        SessionConfig {
            adb_config: AdbConfig::default(),
            serial: "serial1".to_string(),
            server_jar_path: default_server_jar_path(),
            adb_binary: None,
            video_codec: VideoCodec::H264,
            audio_enabled: true,
            audio_codec: AudioCodec::Opus,
            audio_source: AudioSource::Output,
            control_enabled: true,
            max_size: 1600,
            video_bit_rate: 8_000_000,
            max_fps: 60,
            stay_awake: false,
            new_display: None,
            start_app: None,
            accept_timeout: Duration::from_secs(10),
            max_log_lines: 200,
        }
    }

    #[test]
    fn build_server_args_contains_unified_flags() {
        let cfg = test_config();
        let args = build_server_args("0123abcd", &cfg);
        assert!(args.contains(&"scid=0123abcd".to_string()));
        assert!(args.contains(&"video=true".to_string()));
        assert!(args.contains(&"audio=true".to_string()));
        assert!(args.contains(&"audio_codec=opus".to_string()));
        assert!(args.contains(&"control=true".to_string()));
        assert!(args.contains(&"cleanup=true".to_string()));
        assert!(args.contains(&SCRCPY_SERVER_VERSION.to_string()));
        assert!(args.contains(&"max_size=1600".to_string()));
        assert!(!args.contains(&"max_size=0".to_string()));
        assert!(args.contains(&"CLASSPATH=/data/local/tmp/scrcpy-server.jar".to_string()));
    }

    #[test]
    fn build_server_args_omits_max_size_when_zero() {
        let mut cfg = test_config();
        cfg.max_size = 0;
        let args = build_server_args("abcdef01", &cfg);
        assert!(!args.iter().any(|arg| arg.starts_with("max_size=")));
        assert!(args.contains(&"scid=abcdef01".to_string()));
    }

    #[test]
    fn build_server_args_includes_optional_display_and_start_app() {
        let mut cfg = test_config();
        cfg.new_display = Some("1280x720/240".to_string());
        cfg.start_app = Some("com.example/.Main".to_string());
        let args = build_server_args("0123abcd", &cfg);
        assert!(args.contains(&"new_display=1280x720/240".to_string()));
        assert!(args.contains(&"start_app=com.example/.Main".to_string()));
    }

    #[test]
    fn scid_generator_produces_distinct_valid_values() {
        let first = generate_scid();
        let second = generate_scid();
        for scid in [&first, &second] {
            assert_eq!(scid.len(), 8);
            assert!(
                scid.chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            );
            let value: u32 = u32::from_str_radix(scid, 16).unwrap();
            assert!((1..=0x7fff_fffe).contains(&value));
        }
        assert_ne!(first, second);
    }

    #[tokio::test]
    async fn server_log_buffer_bounds_lines() {
        let buffer = ServerLogBuffer::new(3);
        buffer.push("one");
        buffer.push("two");
        buffer.push("three");
        buffer.push("four");
        let logs = buffer.recent_logs().await;
        assert_eq!(
            logs,
            vec!["two".to_string(), "three".to_string(), "four".to_string()]
        );
    }

    #[test]
    fn session_config_rejects_missing_jar() {
        let mut cfg = test_config();
        cfg.server_jar_path = PathBuf::from("does/not/exist.jar");
        assert!(matches!(cfg.validate(), Err(ScrcpyError::InvalidConfig(_))));
    }
}
