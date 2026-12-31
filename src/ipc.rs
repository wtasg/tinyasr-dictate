use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const IPC_PROTOCOL_VERSION: u32 = 1;
pub const MAX_IPC_LINE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum DaemonState {
    #[default]
    Idle,
    Loading,
    Listening,
    Stopping,
    Finalizing,
    Uploading,
    Error,
}

impl DaemonState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Loading => "loading",
            Self::Listening => "listening",
            Self::Stopping => "stopping",
            Self::Finalizing => "finalizing",
            Self::Uploading => "uploading",
            Self::Error => "error",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Loading | Self::Listening | Self::Stopping | Self::Finalizing | Self::Uploading
        )
    }

    /// Return whether transitioning from `self` to `next` is valid.
    pub fn can_transition_to(self, next: Self) -> bool {
        if self == next {
            return true;
        }
        match self {
            Self::Idle => matches!(next, Self::Loading | Self::Listening | Self::Error),
            Self::Loading => matches!(next, Self::Listening | Self::Idle | Self::Error),
            Self::Listening => matches!(next, Self::Stopping | Self::Finalizing | Self::Error),
            Self::Stopping => matches!(next, Self::Finalizing | Self::Uploading | Self::Idle | Self::Error),
            Self::Finalizing => matches!(next, Self::Idle | Self::Error),
            Self::Uploading => matches!(next, Self::Idle | Self::Error),
            Self::Error => matches!(next, Self::Idle | Self::Loading),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StatusSnapshot {
    pub protocol_version: u32,
    pub state: DaemonState,
    pub profile: String,
    pub lang: String,
    pub detected_lang: Option<String>,
    pub elapsed_secs: f32,
    pub partial: String,
    pub last_error: Option<String>,
    pub injector: String,
    pub queue_depth: usize,
}

impl StatusSnapshot {
    pub fn new(profile: impl Into<String>, lang: impl Into<String>, injector: impl Into<String>) -> Self {
        Self {
            protocol_version: IPC_PROTOCOL_VERSION,
            state: DaemonState::Idle,
            profile: profile.into(),
            lang: lang.into(),
            detected_lang: None,
            elapsed_secs: 0.0,
            partial: String::new(),
            last_error: None,
            injector: injector.into(),
            queue_depth: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcCommand {
    Toggle,
    Start,
    Stop,
    Status,
    SwitchProfile { name: String },
    SetLang { lang: String },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IpcRequest {
    pub protocol_version: u32,
    #[serde(flatten)]
    pub command: IpcCommand,
}

impl IpcRequest {
    pub fn new(command: IpcCommand) -> Self {
        Self {
            protocol_version: IPC_PROTOCOL_VERSION,
            command,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IpcResponse {
    pub protocol_version: u32,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusSnapshot>,
}

impl IpcResponse {
    pub fn ok_msg(msg: impl Into<String>, status: Option<StatusSnapshot>) -> Self {
        Self {
            protocol_version: IPC_PROTOCOL_VERSION,
            ok: true,
            message: Some(msg.into()),
            error: None,
            status,
        }
    }

    pub fn ok_status(status: StatusSnapshot) -> Self {
        Self {
            protocol_version: IPC_PROTOCOL_VERSION,
            ok: true,
            message: None,
            error: None,
            status: Some(status),
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            protocol_version: IPC_PROTOCOL_VERSION,
            ok: false,
            message: None,
            error: Some(msg.into()),
            status: None,
        }
    }
}

/// Resolve the default Unix socket path inside a dedicated directory under `$XDG_RUNTIME_DIR`.
pub fn default_socket_path(configured: Option<&Path>) -> PathBuf {
    if let Some(p) = configured
        && !p.as_os_str().is_empty()
    {
        return p.to_path_buf();
    }
    if let Some(dir) = dirs::runtime_dir() {
        return dir.join("tinyasr-dictate").join("daemon.sock");
    }
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg)
            .join("tinyasr-dictate")
            .join("daemon.sock");
    }
    let uid = current_uid();
    PathBuf::from(format!("/tmp/tinyasr-dictate-{uid}"))
        .join("daemon.sock")
}

fn current_uid() -> String {
    std::env::var("UID")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::process::Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "0".to_string())
}

/// Ensure the parent directory of `socket_path` exists with strict `0700` permissions.
pub fn ensure_socket_dir(socket_path: &Path) -> Result<()> {
    let parent = socket_path
        .parent()
        .context("socket path has no parent directory")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create socket dir {}", parent.display()))?;
    let mut perms = fs::metadata(parent)?.permissions();
    perms.set_mode(0o700);
    fs::set_permissions(parent, perms)
        .with_context(|| format!("failed to chmod 0700 {}", parent.display()))?;
    Ok(())
}

/// Guard holding the daemon's bound Unix socket, exclusive lock file, and PID file.
pub struct BoundSocket {
    pub listener: UnixListener,
    pub path: PathBuf,
    _lock: fs::File,
}

impl Drop for BoundSocket {
    fn drop(&mut self) {
        cleanup_socket(&self.path);
    }
}

/// Bind the daemon Unix socket with an exclusive lock file, safely removing a stale socket
/// only after acquiring the lock and confirming connect fails.
pub fn bind_socket(socket_path: &Path) -> Result<BoundSocket> {
    ensure_socket_dir(socket_path)?;
    let lock_path = socket_path.with_extension("lock");
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open lock file {}", lock_path.display()))?;
    lock_file.try_lock().with_context(|| {
        format!(
            "another tinyasr-dictate daemon holds lock {}",
            lock_path.display()
        )
    })?;

    if socket_path.exists() {
        match UnixStream::connect(socket_path) {
            Ok(_) => {
                bail!(
                    "another tinyasr-dictate daemon is already listening on {}",
                    socket_path.display()
                );
            }
            Err(_) => {
                let _ = fs::remove_file(socket_path);
            }
        }
    }
    let listener = UnixListener::bind(socket_path)
        .with_context(|| format!("failed to bind Unix socket {}", socket_path.display()))?;
    let mut perms = fs::metadata(socket_path)?.permissions();
    perms.set_mode(0o600);
    let _ = fs::set_permissions(socket_path, perms);
    let pid_path = socket_path.with_extension("pid");
    let _ = fs::write(&pid_path, format!("{}\n", std::process::id()));
    Ok(BoundSocket {
        listener,
        path: socket_path.to_path_buf(),
        _lock: lock_file,
    })
}

pub fn cleanup_socket(socket_path: &Path) {
    let _ = fs::remove_file(socket_path);
    let _ = fs::remove_file(socket_path.with_extension("pid"));
}

/// Parse one newline-delimited JSON IPC request, enforcing max line length and protocol version.
pub fn parse_request_line(line: &str) -> Result<IpcRequest> {
    if line.len() > MAX_IPC_LINE_BYTES {
        bail!("IPC request exceeds max line size ({MAX_IPC_LINE_BYTES} bytes)");
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        bail!("empty IPC request");
    }
    let req: IpcRequest = serde_json::from_str(trimmed).context("invalid IPC JSON request")?;
    if req.protocol_version != IPC_PROTOCOL_VERSION {
        bail!(
            "unsupported IPC protocol version {} (expected {})",
            req.protocol_version,
            IPC_PROTOCOL_VERSION
        );
    }
    Ok(req)
}

/// Read one bounded newline-delimited line from a stream.
pub fn read_bounded_line(reader: &mut impl BufRead) -> Result<String> {
    let mut buf = Vec::with_capacity(256);
    let mut limited = reader.take((MAX_IPC_LINE_BYTES + 1) as u64);
    limited.read_until(b'\n', &mut buf)?;
    if buf.len() > MAX_IPC_LINE_BYTES {
        bail!("IPC request exceeds max line size ({MAX_IPC_LINE_BYTES} bytes)");
    }
    String::from_utf8(buf).context("IPC request is not valid UTF-8")
}

/// Send one IPC command to a running daemon and return its response.
pub fn send_command(socket_path: &Path, command: IpcCommand) -> Result<IpcResponse> {
    let mut stream = UnixStream::connect(socket_path).with_context(|| {
        format!(
            "could not connect to daemon at {} (is `tinyasr-dictate daemon` running?)",
            socket_path.display()
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let req = IpcRequest::new(command);
    let encoded = serde_json::to_string(&req)?;
    stream.write_all(encoded.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let line = read_bounded_line(&mut reader)?;
    let resp: IpcResponse =
        serde_json::from_str(line.trim()).context("invalid IPC response from daemon")?;
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_sock(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        PathBuf::from(format!("/tmp/tinyasr-ipc-test-{label}-{nanos}/daemon.sock"))
    }

    #[test]
    fn state_transitions_and_idempotency() {
        assert!(DaemonState::Idle.can_transition_to(DaemonState::Idle));
        assert!(DaemonState::Idle.can_transition_to(DaemonState::Loading));
        assert!(DaemonState::Loading.can_transition_to(DaemonState::Listening));
        assert!(DaemonState::Listening.can_transition_to(DaemonState::Stopping));
        assert!(DaemonState::Stopping.can_transition_to(DaemonState::Finalizing));
        assert!(DaemonState::Finalizing.can_transition_to(DaemonState::Idle));
        assert!(DaemonState::Error.can_transition_to(DaemonState::Idle));
        assert!(!DaemonState::Idle.can_transition_to(DaemonState::Uploading));
        assert!(!DaemonState::Uploading.can_transition_to(DaemonState::Listening));
    }

    #[test]
    fn status_json_snapshot_contains_version_and_fields() {
        let snap = StatusSnapshot::new("local", "en", "clipboard_only");
        let val = serde_json::to_value(&snap).unwrap();
        assert_eq!(val["protocol_version"], IPC_PROTOCOL_VERSION);
        assert_eq!(val["state"], "idle");
        assert_eq!(val["profile"], "local");
        assert_eq!(val["lang"], "en");
        assert!(val["detected_lang"].is_null());
        assert_eq!(val["elapsed_secs"], 0.0);
        assert_eq!(val["partial"], "");
        assert!(val["last_error"].is_null());
        assert_eq!(val["injector"], "clipboard_only");
        assert_eq!(val["queue_depth"], 0);
    }

    #[test]
    fn parse_request_validates_version_json_and_size() {
        let ok = serde_json::to_string(&IpcRequest::new(IpcCommand::Toggle)).unwrap();
        assert_eq!(parse_request_line(&ok).unwrap().command, IpcCommand::Toggle);

        let bad_ver = r#"{"protocol_version":99,"cmd":"status"}"#;
        assert!(parse_request_line(bad_ver).is_err());

        assert!(parse_request_line("not json").is_err());

        let huge = "x".repeat(MAX_IPC_LINE_BYTES + 10);
        assert!(parse_request_line(&huge).is_err());
    }

    #[test]
    fn bind_socket_protects_live_and_cleans_stale() {
        let sock = unique_sock("bind");
        let bound = bind_socket(&sock).unwrap();
        let mode = fs::metadata(sock.parent().unwrap()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(sock.with_extension("pid").exists());
        assert!(sock.with_extension("lock").exists());

        // Live daemon must not be overwritten.
        assert!(bind_socket(&sock).is_err());
        drop(bound);
        assert!(!sock.exists());

        // Stale socket file without holder can be safely replaced.
        let _ = fs::write(&sock, b"stale");
        let bound2 = bind_socket(&sock).unwrap();
        drop(bound2);
        let _ = fs::remove_dir_all(sock.parent().unwrap());
    }
}
