//! Trusted native LSP stdio child-process host. Linux uses directly held
//! nonblocking pipes and an owned process group; this is NOT an OS sandbox.
//! Untrusted programs/renderer-selected paths remain unavailable. Other
//! platforms refuse until cancellable pipes and race-free owned process
//! lifetime are implemented. A deliberately escaped descendant is outside
//! process-group containment, but cannot block this parent's pipe cleanup.
use crate::documents::PositionEncoding;
use crate::jsonrpc::{parse, Id, Message, Outcome, ParseError};
use crate::lifecycle::{Flow, Observation, Phase, Reply, StateError, Tracker};
use crate::{encode, Decoder, FrameError};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
#[path = "stdio_linux.rs"]
mod platform;
#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;
    fn unsupported() -> std::io::Error {
        std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "native LSP host unavailable",
        )
    }
    pub(super) fn configure(_: &mut Command) -> std::io::Result<()> {
        Err(unsupported())
    }
    pub(super) fn prepare_pipes(_: &ChildStdin, _: &ChildStdout) -> std::io::Result<()> {
        Err(unsupported())
    }
    pub(super) fn wait_pipes(
        _: Option<&ChildStdin>,
        _: Option<&ChildStdout>,
        _: Instant,
    ) -> std::io::Result<(bool, bool)> {
        Err(unsupported())
    }
    pub(super) fn exited(_: &Child) -> std::io::Result<bool> {
        Err(unsupported())
    }
    pub(super) fn kill_and_reap(_: Child, _: Instant) -> std::io::Result<ExitStatus> {
        Err(unsupported())
    }
}

/// Maximum unread framed messages; aggregate payload is separately bounded.
pub const MAX_READER_QUEUE: usize = 256;
/// Maximum buffered `textDocument/publishDiagnostics` notifications.
pub const MAX_DIAGNOSTICS_QUEUE: usize = 256;
/// Reader scratch buffer size.
const READ_CHUNK_BYTES: usize = 8 * 1024;
const MAX_READER_BYTES: usize = 8 * 1024 * 1024;
const MAX_DIAGNOSTICS_BYTES: usize = 8 * 1024 * 1024;
const MAX_DRAIN_CHUNKS: usize = 256;
const CLEANUP_WAIT: Duration = Duration::from_secs(2);
const MAX_REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
/// Grace sleep between `try_wait()` polls during clean exit.
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Declarative specification for a trusted native LSP executable. This
/// validation is not a filesystem/process/network sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env_allowlist: Vec<(String, String)>,
    pub request_timeout: Duration,
}

/// Captured `textDocument/publishDiagnostics` notification payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedDiagnostics {
    pub uri: String,
    pub version: Option<i64>,
    pub diagnostics: Value,
    pub raw: Value,
}

/// Errors returned by [`LspClient`] validation, transport, or protocol enforcement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    InvalidSpec(&'static str),
    SpawnFailed(String),
    Io(String),
    Frame(FrameError),
    Json(ParseError),
    Lifecycle(StateError),
    InvalidParams(&'static str),
    InvalidResponse(&'static str),
    RpcError { code: i32, message: String },
    Timeout,
    Disconnected,
    Closed,
    IdExhausted,
    UnsupportedPlatform,
    BufferLimit,
    UnsupportedServerRequest,
    CleanupUnconfirmed,
    Cancelled,
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSpec(reason) => write!(f, "invalid LSP server spec: {reason}"),
            Self::SpawnFailed(reason) => write!(f, "failed to spawn LSP server: {reason}"),
            Self::Io(reason) => write!(f, "LSP stdio I/O error: {reason}"),
            Self::Frame(err) => write!(f, "LSP framing error: {err:?}"),
            Self::Json(err) => write!(f, "LSP JSON-RPC parse error: {err:?}"),
            Self::Lifecycle(err) => write!(f, "LSP lifecycle error: {err:?}"),
            Self::InvalidParams(reason) => write!(f, "invalid LSP request params: {reason}"),
            Self::InvalidResponse(reason) => write!(f, "invalid LSP response: {reason}"),
            Self::RpcError { code, message } => {
                write!(f, "LSP RPC error ({code}): {message}")
            }
            Self::Timeout => f.write_str("LSP request timed out"),
            Self::Disconnected => f.write_str("LSP server disconnected"),
            Self::Closed => f.write_str("LSP client is closed"),
            Self::IdExhausted => f.write_str("LSP request ID space exhausted"),
            Self::UnsupportedPlatform => {
                f.write_str("native LSP stdio host unavailable on this platform")
            }
            Self::BufferLimit => f.write_str("LSP buffered frame budget exceeded"),
            Self::UnsupportedServerRequest => {
                f.write_str("unsupported server initiated LSP request")
            }
            Self::CleanupUnconfirmed => f.write_str("LSP process cleanup unconfirmed"),
            Self::Cancelled => f.write_str("LSP session cancelled"),
        }
    }
}

impl std::error::Error for HostError {}

enum ReaderEvent {
    Frame(String),
    Eof,
}

fn has_nul(bytes: &[u8]) -> bool {
    bytes.contains(&0)
}

fn is_disallowed_shell(program: &Path) -> bool {
    let Some(name) = program.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        "sh" | "bash" | "cmd" | "cmd.exe" | "powershell" | "powershell.exe"
    )
}

/// Validates an [`LspServerSpec`] without spawning any process.
pub fn validate_spec(spec: &LspServerSpec) -> Result<(), HostError> {
    if spec.program.as_os_str().is_empty() {
        return Err(HostError::InvalidSpec("program path is empty"));
    }
    if has_nul(spec.program.as_os_str().as_encoded_bytes()) {
        return Err(HostError::InvalidSpec("program path contains NUL byte"));
    }
    if !spec.program.is_absolute() {
        return Err(HostError::InvalidSpec("program must be absolute"));
    }
    if is_disallowed_shell(&spec.program) {
        return Err(HostError::InvalidSpec("shell executables are forbidden"));
    }
    let prog_meta = fs::symlink_metadata(&spec.program)
        .map_err(|_| HostError::InvalidSpec("program cannot be inspected"))?;
    if prog_meta.file_type().is_symlink() {
        return Err(HostError::InvalidSpec("program must not be a symlink"));
    }
    if !prog_meta.file_type().is_file() {
        return Err(HostError::InvalidSpec("program must be a regular file"));
    }

    if spec.cwd.as_os_str().is_empty() {
        return Err(HostError::InvalidSpec("cwd path is empty"));
    }
    if has_nul(spec.cwd.as_os_str().as_encoded_bytes()) {
        return Err(HostError::InvalidSpec("cwd path contains NUL byte"));
    }
    if !spec.cwd.is_absolute() {
        return Err(HostError::InvalidSpec("cwd must be absolute"));
    }
    let cwd_meta = fs::symlink_metadata(&spec.cwd)
        .map_err(|_| HostError::InvalidSpec("cwd cannot be inspected"))?;
    if cwd_meta.file_type().is_symlink() {
        return Err(HostError::InvalidSpec("cwd must not be a symlink"));
    }
    if !cwd_meta.file_type().is_dir() {
        return Err(HostError::InvalidSpec("cwd must be a directory"));
    }

    for arg in &spec.args {
        if has_nul(arg.as_bytes()) {
            return Err(HostError::InvalidSpec("argument contains NUL byte"));
        }
    }
    for (key, value) in &spec.env_allowlist {
        if key.is_empty() || key.contains('=') || has_nul(key.as_bytes()) {
            return Err(HostError::InvalidSpec("invalid environment variable key"));
        }
        if has_nul(value.as_bytes()) {
            return Err(HostError::InvalidSpec(
                "environment value contains NUL byte",
            ));
        }
    }
    if spec.request_timeout.is_zero() || spec.request_timeout > MAX_REQUEST_TIMEOUT {
        return Err(HostError::InvalidSpec(
            "request_timeout outside bounded range",
        ));
    }
    Ok(())
}

/// Real OS stdio client for a trusted, selected Linux LSP executable.
/// No reader thread, shell dispatch, sandbox claim or arbitrary IPC.
pub struct LspClient {
    child: Option<Child>,
    child_id: u32,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    decoder: Decoder,
    frames: VecDeque<ReaderEvent>,
    framed_bytes: usize,
    tracker: Tracker,
    diagnostics: VecDeque<(PublishedDiagnostics, usize)>,
    diagnostics_bytes: usize,
    request_timeout: Duration,
    start: Instant,
    last_tick: u64,
    next_id: i32,
    closed: bool,
    terminal_error: Option<HostError>,
    cancellation: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
impl LspClient {
    /// Spawn a trusted native executable with direct nonblocking owned
    /// Linux pipes. Caller validates executable authority; no OS sandbox.
    pub fn spawn(spec: LspServerSpec) -> Result<Self, HostError> {
        if !cfg!(target_os = "linux") {
            return Err(HostError::UnsupportedPlatform);
        }
        validate_spec(&spec)?;
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env_allowlist.iter().map(|(k, v)| (k, v)));
        Self::spawn_command(command, spec.request_timeout, None)
    }

    pub(crate) fn spawn_command(
        mut command: Command,
        request_timeout: Duration,
        cancellation: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<Self, HostError> {
        if cancellation
            .as_ref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err(HostError::Cancelled);
        }
        platform::configure(&mut command).map_err(|err| HostError::SpawnFailed(err.to_string()))?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command
            .spawn()
            .map_err(|err| HostError::SpawnFailed(err.to_string()))?;
        let child_id = child.id();
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            if platform::kill_and_reap(child, Instant::now() + CLEANUP_WAIT).is_err() {
                return Err(HostError::CleanupUnconfirmed);
            }
            return Err(HostError::SpawnFailed(
                "failed to attach stdio pipes".to_owned(),
            ));
        };
        if let Err(err) = platform::prepare_pipes(&stdin, &stdout) {
            drop(stdin);
            drop(stdout);
            if platform::kill_and_reap(child, Instant::now() + CLEANUP_WAIT).is_err() {
                return Err(HostError::CleanupUnconfirmed);
            }
            return Err(HostError::SpawnFailed(err.to_string()));
        }
        Ok(Self {
            child: Some(child),
            child_id,
            stdin: Some(stdin),
            stdout: Some(stdout),
            decoder: Decoder::new(),
            frames: VecDeque::new(),
            framed_bytes: 0,
            tracker: Tracker::new(),
            diagnostics: VecDeque::new(),
            diagnostics_bytes: 0,
            request_timeout,
            start: Instant::now(),
            last_tick: 0,
            next_id: 1,
            closed: false,
            terminal_error: None,
            cancellation,
        })
    }

    pub fn child_id(&self) -> u32 {
        self.child_id
    }

    /// Observe without reaping the owned process-group leader, so later
    /// group cleanup cannot accidentally signal a recycled identifier.
    pub fn is_alive(&mut self) -> bool {
        self.child
            .as_ref()
            .is_some_and(|child| matches!(platform::exited(child), Ok(false)))
    }

    /// Sticky fatal transport error, including failures discovered while
    /// draining diagnostics. Existing diagnostics API remains unchanged.
    pub fn terminal_error(&self) -> Option<&HostError> {
        self.terminal_error.as_ref()
    }

    /// Returns the current lifecycle phase tracked by [`Tracker`].
    pub fn phase(&self) -> Phase {
        self.tracker.phase()
    }

    /// Returns the negotiated position encoding after successful `initialize`.
    pub fn negotiated_encoding(&self) -> Option<PositionEncoding> {
        self.tracker.negotiated_encoding()
    }

    /// Sends an `initialize` request with a JSON object value and awaits its response.
    pub fn initialize(&mut self, params: &Value) -> Result<Value, HostError> {
        let params_json =
            serde_json::to_string(params).map_err(|_| HostError::InvalidParams("not JSON"))?;
        self.initialize_raw(&params_json)
    }

    /// Sends an `initialize` request preserving exact JSON key order and awaits its response.
    pub fn initialize_raw(&mut self, params_json: &str) -> Result<Value, HostError> {
        self.send_and_wait("initialize", Some(params_json))
    }

    /// Sends the `initialized` notification after a successful `initialize` response.
    pub fn send_initialized(&mut self) -> Result<(), HostError> {
        self.send_notification("initialized", Some("{}"))
    }

    /// Sends a `textDocument/didOpen` notification with exact LSP field ordering.
    pub fn did_open(
        &mut self,
        uri: &str,
        language_id: &str,
        version: i32,
        text: &str,
    ) -> Result<(), HostError> {
        let uri_json = serde_json::to_string(uri)
            .map_err(|_| HostError::InvalidParams("invalid uri string"))?;
        let lang_json = serde_json::to_string(language_id)
            .map_err(|_| HostError::InvalidParams("invalid languageId string"))?;
        let text_json = serde_json::to_string(text)
            .map_err(|_| HostError::InvalidParams("invalid text string"))?;
        let params = format!(
            r#"{{"textDocument":{{"uri":{uri_json},"languageId":{lang_json},"version":{version},"text":{text_json}}}}}"#
        );
        self.send_notification("textDocument/didOpen", Some(&params))
    }

    /// Sends a full-text `textDocument/didChange` notification.
    pub fn did_change(&mut self, uri: &str, version: i32, text: &str) -> Result<(), HostError> {
        let text_json = serde_json::to_string(text)
            .map_err(|_| HostError::InvalidParams("invalid text string"))?;
        let changes = format!(r#"[{{"text":{text_json}}}]"#);
        self.did_change_raw(uri, version, &changes)
    }

    /// Sends a `textDocument/didChange` notification with caller-formatted `contentChanges` JSON.
    pub fn did_change_raw(
        &mut self,
        uri: &str,
        version: i32,
        content_changes_json: &str,
    ) -> Result<(), HostError> {
        let uri_json = serde_json::to_string(uri)
            .map_err(|_| HostError::InvalidParams("invalid uri string"))?;
        let params = format!(
            r#"{{"textDocument":{{"uri":{uri_json},"version":{version}}},"contentChanges":{content_changes_json}}}"#
        );
        self.send_notification("textDocument/didChange", Some(&params))
    }

    /// Sends an LSP request with optional JSON value params and awaits the matching response.
    pub fn request(&mut self, method: &str, params: Option<&Value>) -> Result<Value, HostError> {
        let owned = match params {
            Some(value) => Some(
                serde_json::to_string(value).map_err(|_| HostError::InvalidParams("not JSON"))?,
            ),
            None => None,
        };
        self.send_and_wait(method, owned.as_deref())
    }

    /// Sends an LSP request preserving exact caller JSON params and awaits the matching response.
    pub fn request_raw(
        &mut self,
        method: &str,
        params_json: Option<&str>,
    ) -> Result<Value, HostError> {
        self.send_and_wait(method, params_json)
    }

    /// Drains at most one bounded batch of inbound diagnostics. The first
    /// fatal error is sticky and observable via terminal_error or the next
    /// request; previously accepted diagnostic entries remain available.
    pub fn take_diagnostics(&mut self) -> Vec<PublishedDiagnostics> {
        if !self.closed {
            if let Err(err) = self.drain_ready() {
                self.mark_terminal(err);
            }
        }
        self.diagnostics_bytes = 0;
        self.diagnostics.drain(..).map(|(entry, _)| entry).collect()
    }

    /// Protocol shutdown+exit followed by bounded direct child/group
    /// cleanup. If cleanup is not positively confirmed, report uncertainty.
    pub fn shutdown_and_exit(&mut self) -> Result<ExitStatus, HostError> {
        if self.closed {
            return Err(self.closed_error());
        }
        if let Err(err) = self.send_and_wait("shutdown", None) {
            return Err(self.mark_terminal(err));
        }
        if let Err(err) = self.send_notification("exit", None) {
            return Err(self.mark_terminal(err));
        }
        self.stdin.take();
        let deadline = Instant::now() + self.request_timeout;
        loop {
            let Some(child) = self.child.as_ref() else {
                return Err(self.mark_terminal(HostError::Disconnected));
            };
            match platform::exited(child) {
                Ok(true) => break,
                Ok(false) => {}
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) => return Err(self.mark_terminal(HostError::Io(err.to_string()))),
            }
            // Drain bounded chunks while the peer exits; no pipe deadlock.
            if let Err(err) = self.drain_ready() {
                if err != HostError::Disconnected {
                    return Err(self.mark_terminal(err));
                }
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(self.mark_terminal(HostError::Timeout));
            };
            thread::sleep(remaining.min(EXIT_POLL_INTERVAL));
        }
        // Check one final bounded batch after observing leader exit.
        // Descendants retaining stdout cannot force an EOF wait here.
        if let Err(err) = self.drain_ready() {
            if err != HostError::Disconnected {
                return Err(self.mark_terminal(err));
            }
        }
        self.closed = true;
        self.stdout.take();
        self.tracker.transport_closed();
        let child = self.child.take().ok_or(HostError::Disconnected)?;
        match platform::kill_and_reap(child, Instant::now() + CLEANUP_WAIT) {
            Ok(status) => Ok(status),
            Err(_) => {
                self.terminal_error = Some(HostError::CleanupUnconfirmed);
                Err(HostError::CleanupUnconfirmed)
            }
        }
    }

    fn current_tick(&mut self) -> u64 {
        let elapsed_ms = self.start.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let next = elapsed_ms.max(self.last_tick.saturating_add(1));
        self.last_tick = next;
        next
    }

    fn timeout_ms(&self) -> u64 {
        self.request_timeout.as_millis().clamp(1, u64::MAX as u128) as u64
    }

    fn closed_error(&self) -> HostError {
        self.terminal_error.clone().unwrap_or(HostError::Closed)
    }

    /// Read one nonblocking chunk; Decoder's individual frame and the
    /// aggregate queued payload have independent bounds.
    fn read_once(&mut self) -> Result<bool, HostError> {
        let Some(stdout) = self.stdout.as_mut() else {
            return Ok(false);
        };
        let mut buf = [0u8; READ_CHUNK_BYTES];
        let n = match stdout.read(&mut buf) {
            Ok(0) => {
                self.stdout.take();
                self.decoder.finish().map_err(HostError::Frame)?;
                self.frames.push_back(ReaderEvent::Eof);
                return Ok(true);
            }
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return Ok(false),
            Err(e) => return Err(HostError::Io(e.to_string())),
        };
        let mut overflow = false;
        self.decoder
            .push(&buf[..n], |body| {
                if overflow
                    || self.frames.len() >= MAX_READER_QUEUE
                    || self.framed_bytes.saturating_add(body.len()) > MAX_READER_BYTES
                {
                    overflow = true;
                    return;
                }
                self.framed_bytes += body.len();
                self.frames.push_back(ReaderEvent::Frame(body.to_owned()));
            })
            .map_err(HostError::Frame)?;
        if overflow {
            return Err(HostError::BufferLimit);
        }
        Ok(true)
    }

    fn pop_frame(&mut self) -> Option<ReaderEvent> {
        let event = self.frames.pop_front()?;
        if let ReaderEvent::Frame(ref body) = event {
            self.framed_bytes -= body.len();
        }
        Some(event)
    }

    fn check_cancel(&self) -> Result<(), HostError> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err(HostError::Cancelled);
        }
        Ok(())
    }

    fn poll_deadline(&self, deadline: Instant) -> Instant {
        if self.cancellation.is_some() {
            deadline.min(Instant::now() + Duration::from_millis(20))
        } else {
            deadline
        }
    }

    fn next_event(&mut self, deadline: Instant) -> Result<ReaderEvent, HostError> {
        loop {
            self.check_cancel()?;
            if Instant::now() >= deadline {
                return Err(HostError::Timeout);
            }
            if let Some(event) = self.pop_frame() {
                return Ok(event);
            }
            if self.stdout.is_none() {
                return Err(HostError::Disconnected);
            }
            let (_, ready) =
                platform::wait_pipes(None, self.stdout.as_ref(), self.poll_deadline(deadline))
                    .map_err(|e| HostError::Io(e.to_string()))?;
            if !ready {
                continue;
            }
            self.read_once()?;
        }
    }

    fn write_frame(&mut self, body: &str, deadline: Instant) -> Result<(), HostError> {
        let frame = encode(body).map_err(HostError::Frame)?;
        let mut sent = 0;
        while sent < frame.len() {
            self.check_cancel()?;
            if Instant::now() >= deadline {
                return Err(HostError::Timeout);
            }
            let stdin = self
                .stdin
                .as_mut()
                .ok_or_else(|| self.terminal_error.clone().unwrap_or(HostError::Closed))?;
            match stdin.write(&frame[sent..]) {
                Ok(0) => return Err(HostError::Disconnected),
                Ok(n) => {
                    sent += n;
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(HostError::Io(e.to_string())),
            }
            // Read while blocked on write: the server may produce output
            // before consuming more input. Aggregate limits fail closed.
            let (writable, readable) = platform::wait_pipes(
                self.stdin.as_ref(),
                self.stdout.as_ref(),
                self.poll_deadline(deadline),
            )
            .map_err(|e| HostError::Io(e.to_string()))?;
            if !writable && !readable {
                continue;
            }
            if readable {
                self.read_once()?;
                if self.stdout.is_none() {
                    return Err(HostError::Disconnected);
                }
            }
        }
        Ok(())
    }

    fn send_notification(
        &mut self,
        method: &str,
        params_json: Option<&str>,
    ) -> Result<(), HostError> {
        if self.closed {
            return Err(self.closed_error());
        }
        let deadline = Instant::now() + self.request_timeout;
        let method_json = serde_json::to_string(method)
            .map_err(|_| HostError::InvalidParams("invalid method string"))?;
        let body = match params_json {
            Some(params) => {
                format!(r#"{{"jsonrpc":"2.0","method":{method_json},"params":{params}}}"#)
            }
            None => format!(r#"{{"jsonrpc":"2.0","method":{method_json}}}"#),
        };
        let message = parse(&body).map_err(HostError::Json)?;
        let tick = self.current_tick();
        self.tracker.advance(tick).map_err(HostError::Lifecycle)?;
        self.tracker
            .observe(Flow::ClientToServer, &message, None)
            .map_err(HostError::Lifecycle)?;
        if let Err(err) = self.write_frame(&body, deadline) {
            return Err(self.mark_terminal(err));
        }
        Ok(())
    }

    fn send_and_wait(
        &mut self,
        method: &str,
        params_json: Option<&str>,
    ) -> Result<Value, HostError> {
        if self.closed {
            return Err(self.closed_error());
        }
        let wall_deadline = Instant::now() + self.request_timeout;
        let id = self.next_id;
        let next_id = id.checked_add(1).ok_or(HostError::IdExhausted)?;
        let method_json = serde_json::to_string(method)
            .map_err(|_| HostError::InvalidParams("invalid method string"))?;
        let body = match params_json {
            Some(params) => {
                format!(r#"{{"jsonrpc":"2.0","id":{id},"method":{method_json},"params":{params}}}"#)
            }
            None => format!(r#"{{"jsonrpc":"2.0","id":{id},"method":{method_json}}}"#),
        };
        let message = parse(&body).map_err(HostError::Json)?;
        let tick = self.current_tick();
        let deadline_tick = tick.saturating_add(self.timeout_ms());
        self.tracker.advance(tick).map_err(HostError::Lifecycle)?;
        self.tracker
            .observe(Flow::ClientToServer, &message, Some(deadline_tick))
            .map_err(HostError::Lifecycle)?;
        self.next_id = next_id;
        let target_id = Id::Number(id);
        if let Err(err) = self.write_frame(&body, wall_deadline) {
            self.tracker.cancel(Flow::ClientToServer, &target_id);
            return Err(self.mark_terminal(err));
        }
        loop {
            match self.next_event(wall_deadline) {
                Ok(ReaderEvent::Frame(frame_body)) => {
                    match self.handle_inbound(&frame_body, Some(&target_id)) {
                        Ok(Some(result)) => return result,
                        Ok(None) => {}
                        Err(err) => return Err(self.mark_terminal(err)),
                    }
                }
                Ok(ReaderEvent::Eof) => return Err(self.mark_terminal(HostError::Disconnected)),
                Err(HostError::Timeout) => {
                    let _ = self.tracker.advance(deadline_tick);
                    self.tracker.cancel(Flow::ClientToServer, &target_id);
                    // A timed-out server is not silently reused.
                    return Err(self.mark_terminal(HostError::Timeout));
                }
                Err(err) => return Err(self.mark_terminal(err)),
            }
        }
    }

    fn drain_ready(&mut self) -> Result<(), HostError> {
        let mut frames = 0;
        let mut chunks = 0;
        while frames < MAX_READER_QUEUE && chunks < MAX_DRAIN_CHUNKS {
            self.check_cancel()?;
            if let Some(event) = self.pop_frame() {
                frames += 1;
                match event {
                    ReaderEvent::Frame(body) => {
                        self.handle_inbound(&body, None)?;
                    }
                    ReaderEvent::Eof => return Err(HostError::Disconnected),
                }
            } else {
                chunks += 1;
                if !self.read_once()? {
                    break;
                }
            }
        }
        Ok(())
    }

    fn handle_inbound(
        &mut self,
        body: &str,
        waiting_for: Option<&Id>,
    ) -> Result<Option<Result<Value, HostError>>, HostError> {
        let message = parse(body).map_err(HostError::Json)?;
        let observed = self
            .tracker
            .observe(Flow::ServerToClient, &message, None)
            .map_err(HostError::Lifecycle)?;
        match message {
            Message::Notification { method, params } => {
                if method == "textDocument/publishDiagnostics" {
                    if let Some(raw_params) = params {
                        if let Ok(raw_value) = serde_json::from_str::<Value>(raw_params.get()) {
                            let uri = raw_value
                                .get("uri")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            let version = raw_value.get("version").and_then(Value::as_i64);
                            let diagnostics = raw_value
                                .get("diagnostics")
                                .cloned()
                                .unwrap_or_else(|| Value::Array(Vec::new()));
                            let bytes = body.len();
                            while self.diagnostics.len() >= MAX_DIAGNOSTICS_QUEUE
                                || self.diagnostics_bytes.saturating_add(bytes)
                                    > MAX_DIAGNOSTICS_BYTES
                            {
                                let Some((_, removed)) = self.diagnostics.pop_front() else {
                                    break;
                                };
                                self.diagnostics_bytes -= removed;
                            }
                            self.diagnostics_bytes += bytes;
                            self.diagnostics.push_back((
                                PublishedDiagnostics {
                                    uri,
                                    version,
                                    diagnostics,
                                    raw: raw_value,
                                },
                                bytes,
                            ));
                        }
                    }
                }
                Ok(None)
            }
            Message::Response { id, outcome } => {
                if waiting_for == Some(&id) {
                    if matches!(
                        observed,
                        Observation::Matched {
                            reply: Reply::InvalidLifecycleResult,
                            ..
                        }
                    ) {
                        return Ok(Some(Err(HostError::InvalidResponse(
                            "invalid lifecycle result payload",
                        ))));
                    }
                    if matches!(observed, Observation::Matched { .. }) {
                        return match outcome {
                            Outcome::Success(raw) => {
                                let value =
                                    serde_json::from_str::<Value>(raw.get()).map_err(|_| {
                                        HostError::InvalidResponse("response result is not JSON")
                                    })?;
                                Ok(Some(Ok(value)))
                            }
                            Outcome::Failure(err) => Ok(Some(Err(HostError::RpcError {
                                code: err.code,
                                message: err.message,
                            }))),
                        };
                    }
                }
                Ok(None)
            }
            Message::Request { .. } => Err(HostError::UnsupportedServerRequest),
            Message::UncorrelatedError(_) => Ok(None),
        }
    }

    fn mark_terminal(&mut self, error: HostError) -> HostError {
        if self.terminal_error.is_none() {
            self.terminal_error = Some(error);
        }
        self.force_cleanup();
        self.closed_error()
    }

    #[cfg(all(feature = "native-reviewed-host", target_os = "linux"))]
    pub(crate) fn cancel_and_reap(&mut self) -> Result<(), HostError> {
        self.force_cleanup();
        if self.terminal_error == Some(HostError::CleanupUnconfirmed) {
            Err(HostError::CleanupUnconfirmed)
        } else {
            Ok(())
        }
    }

    fn force_cleanup(&mut self) {
        self.closed = true;
        self.stdin.take();
        self.stdout.take();
        self.frames.clear();
        self.framed_bytes = 0;
        self.tracker.transport_closed();
        if let Some(child) = self.child.take() {
            if platform::kill_and_reap(child, Instant::now() + CLEANUP_WAIT).is_err() {
                self.terminal_error = Some(HostError::CleanupUnconfirmed);
            }
        }
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        self.force_cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct ScratchDir(PathBuf);
    impl ScratchDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "pixh-lsp-spec-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn validate_spec_rejects_unsafe_inputs() {
        let dir = ScratchDir::new("validate");
        let bin = dir.0.join("fake-lsp");
        fs::write(&bin, b"not-executed").unwrap();

        let base = LspServerSpec {
            program: bin.clone(),
            args: Vec::new(),
            cwd: dir.0.clone(),
            env_allowlist: vec![("LANG".to_owned(), "C".to_owned())],
            request_timeout: Duration::from_secs(1),
        };
        assert!(validate_spec(&base).is_ok());

        // Empty program
        let mut s = base.clone();
        s.program = PathBuf::new();
        assert!(matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))));

        // Non-file program (directory)
        let mut s = base.clone();
        s.program = dir.0.clone();
        assert!(matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))));

        // Shell executables rejected regardless of casing
        for shell in [
            "/bin/sh",
            "/bin/bash",
            "cmd",
            "CMD.EXE",
            "powershell",
            "PowerShell.exe",
        ] {
            let mut s = base.clone();
            s.program = PathBuf::from(shell);
            assert!(
                matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))),
                "expected shell rejection for {shell}"
            );
        }

        // Non-dir cwd (regular file)
        let mut s = base.clone();
        s.cwd = bin.clone();
        assert!(matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))));

        // NUL bytes in args and env
        let mut s = base.clone();
        s.args = vec!["bad\0arg".to_owned()];
        assert!(matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))));

        let mut s = base.clone();
        s.env_allowlist = vec![("KEY\0".to_owned(), "val".to_owned())];
        assert!(matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))));

        let mut s = base.clone();
        s.env_allowlist = vec![("KEY".to_owned(), "val\0".to_owned())];
        assert!(matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))));

        let mut s = base.clone();
        s.env_allowlist = vec![("A=B".to_owned(), "val".to_owned())];
        assert!(matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))));

        // Zero timeout
        let mut s = base;
        s.request_timeout = Duration::ZERO;
        assert!(matches!(validate_spec(&s), Err(HostError::InvalidSpec(_))));
    }

    #[cfg(unix)]
    #[test]
    fn validate_spec_rejects_symlinks() {
        let dir = ScratchDir::new("symlink");
        let real_bin = dir.0.join("real-lsp");
        let link_bin = dir.0.join("link-lsp");
        let real_dir = dir.0.join("real-cwd");
        let link_dir = dir.0.join("link-cwd");
        fs::write(&real_bin, b"not-executed").unwrap();
        fs::create_dir(&real_dir).unwrap();
        std::os::unix::fs::symlink(&real_bin, &link_bin).unwrap();
        std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();

        let symlink_prog = LspServerSpec {
            program: link_bin,
            args: Vec::new(),
            cwd: real_dir.clone(),
            env_allowlist: Vec::new(),
            request_timeout: Duration::from_secs(1),
        };
        assert!(matches!(
            validate_spec(&symlink_prog),
            Err(HostError::InvalidSpec(_))
        ));

        let symlink_cwd = LspServerSpec {
            program: real_bin,
            args: Vec::new(),
            cwd: link_dir,
            env_allowlist: Vec::new(),
            request_timeout: Duration::from_secs(1),
        };
        assert!(matches!(
            validate_spec(&symlink_cwd),
            Err(HostError::InvalidSpec(_))
        ));
    }
}
