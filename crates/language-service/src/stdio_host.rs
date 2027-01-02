//! Sandboxed LSP stdio child-process host.
//!
//! Spawns a validated, non-shell executable with a cleared environment containing
//! only explicit allowlisted entries, piped `stdin`/`stdout`, and discarded `stderr`.
//! Incoming bytes are framed strictly by [`crate::Decoder`], correlated via
//! [`crate::lifecycle::Tracker`], and `textDocument/publishDiagnostics` notifications
//! are buffered in a bounded FIFO queue. On drop or error the child is forcibly killed
//! and reaped and the reader thread is joined.

use crate::documents::PositionEncoding;
use crate::jsonrpc::{parse, Id, Message, Outcome, ParseError};
use crate::lifecycle::{Flow, Observation, Phase, Reply, StateError, Tracker};
use crate::{encode, Decoder, FrameError};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Maximum queued unread messages between the reader thread and client.
pub const MAX_READER_QUEUE: usize = 256;
/// Maximum buffered `textDocument/publishDiagnostics` notifications.
pub const MAX_DIAGNOSTICS_QUEUE: usize = 256;
/// Reader scratch buffer size.
const READ_CHUNK_BYTES: usize = 8 * 1024;
/// Grace sleep between `try_wait()` polls during clean exit.
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Declarative specification for spawning a sandboxed LSP stdio server.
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
        }
    }
}

impl std::error::Error for HostError {}

enum ReaderEvent {
    Frame(String),
    Eof,
    Failed(FrameError),
    IoError(String),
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
    if spec.request_timeout.is_zero() {
        return Err(HostError::InvalidSpec("request_timeout must be non-zero"));
    }
    Ok(())
}

fn reader_loop(mut stdout: impl Read, tx: SyncSender<ReaderEvent>) {
    let mut decoder = Decoder::new();
    let mut buf = [0u8; READ_CHUNK_BYTES];
    loop {
        let n = match stdout.read(&mut buf) {
            Ok(0) => {
                let event = match decoder.finish() {
                    Ok(()) => ReaderEvent::Eof,
                    Err(err) => ReaderEvent::Failed(err),
                };
                let _ = tx.send(event);
                return;
            }
            Ok(n) => n,
            Err(err) => {
                let _ = tx.send(ReaderEvent::IoError(err.to_string()));
                return;
            }
        };
        let mut send_closed = false;
        let pushed = decoder.push(&buf[..n], |body| {
            if !send_closed && tx.send(ReaderEvent::Frame(body.to_owned())).is_err() {
                send_closed = true;
            }
        });
        if let Err(err) = pushed {
            let _ = tx.send(ReaderEvent::Failed(err));
            return;
        }
        if send_closed {
            return;
        }
    }
}

/// Real OS stdio client for a sandboxed LSP server child process.
pub struct LspClient {
    child: Child,
    stdin: Option<ChildStdin>,
    events: Option<Receiver<ReaderEvent>>,
    reader: Option<JoinHandle<()>>,
    tracker: Tracker,
    diagnostics: VecDeque<PublishedDiagnostics>,
    request_timeout: Duration,
    start: Instant,
    last_tick: u64,
    next_id: i32,
    reaped: bool,
    closed: bool,
}

impl LspClient {
    /// Validates `spec`, spawns the isolated child process, and starts the bounded reader thread.
    pub fn spawn(spec: LspServerSpec) -> Result<Self, HostError> {
        validate_spec(&spec)?;

        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env_allowlist.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = command
            .spawn()
            .map_err(|err| HostError::SpawnFailed(err.to_string()))?;

        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(HostError::SpawnFailed(
                "failed to attach stdio pipes".to_owned(),
            ));
        };

        let (tx, rx) = mpsc::sync_channel(MAX_READER_QUEUE);
        let reader = match thread::Builder::new()
            .name("pixh-lsp-reader".to_owned())
            .spawn(move || reader_loop(stdout, tx))
        {
            Ok(handle) => handle,
            Err(err) => {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                return Err(HostError::SpawnFailed(format!(
                    "failed to spawn reader thread: {err}"
                )));
            }
        };

        Ok(Self {
            child,
            stdin: Some(stdin),
            events: Some(rx),
            reader: Some(reader),
            tracker: Tracker::new(),
            diagnostics: VecDeque::new(),
            request_timeout: spec.request_timeout,
            start: Instant::now(),
            last_tick: 0,
            next_id: 1,
            reaped: false,
            closed: false,
        })
    }

    /// Returns the spawned child process OS identifier.
    pub fn child_id(&self) -> u32 {
        self.child.id()
    }

    /// Reports whether the child process has not yet exited.
    pub fn is_alive(&mut self) -> bool {
        if self.reaped {
            return false;
        }
        match self.child.try_wait() {
            Ok(Some(_)) => {
                self.reaped = true;
                false
            }
            Ok(None) => true,
            Err(_) => false,
        }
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

    /// Drains any ready inbound diagnostics notifications and returns all buffered entries.
    pub fn take_diagnostics(&mut self) -> Vec<PublishedDiagnostics> {
        self.drain_ready();
        self.diagnostics.drain(..).collect()
    }

    /// Performs protocol `shutdown` + `exit`, closes stdin, waits up to `request_timeout`,
    /// and ensures the child and reader thread are completely cleaned up.
    pub fn shutdown_and_exit(&mut self) -> Result<ExitStatus, HostError> {
        if self.closed {
            return Err(HostError::Closed);
        }
        let shutdown_res = self.send_and_wait("shutdown", None);
        if let Err(err) = shutdown_res {
            self.force_cleanup();
            return Err(err);
        }
        if let Err(err) = self.send_notification("exit", None) {
            self.force_cleanup();
            return Err(err);
        }
        // Close stdin so peers waiting for EOF exit cleanly after receiving `exit`.
        self.stdin.take();
        self.closed = true;

        let deadline = Instant::now() + self.request_timeout;
        let status = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.reaped = true;
                    break status;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        self.force_cleanup();
                        return Err(HostError::Timeout);
                    }
                    thread::sleep(EXIT_POLL_INTERVAL);
                }
                Err(err) => {
                    self.force_cleanup();
                    return Err(HostError::Io(err.to_string()));
                }
            }
        };

        self.drain_ready();
        self.events.take();
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        self.tracker.transport_closed();
        Ok(status)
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

    fn write_frame(&mut self, body: &str) -> Result<(), HostError> {
        let frame = encode(body).map_err(HostError::Frame)?;
        let stdin = self.stdin.as_mut().ok_or(HostError::Closed)?;
        stdin
            .write_all(&frame)
            .and_then(|()| stdin.flush())
            .map_err(|err| HostError::Io(err.to_string()))
    }

    fn send_notification(
        &mut self,
        method: &str,
        params_json: Option<&str>,
    ) -> Result<(), HostError> {
        if self.closed {
            return Err(HostError::Closed);
        }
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
        if let Err(err) = self.write_frame(&body) {
            self.force_cleanup();
            return Err(err);
        }
        Ok(())
    }

    fn send_and_wait(
        &mut self,
        method: &str,
        params_json: Option<&str>,
    ) -> Result<Value, HostError> {
        if self.closed {
            return Err(HostError::Closed);
        }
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

        if let Err(err) = self.write_frame(&body) {
            self.tracker.cancel(Flow::ClientToServer, &Id::Number(id));
            self.force_cleanup();
            return Err(err);
        }

        let target_id = Id::Number(id);
        let wall_deadline = Instant::now() + self.request_timeout;
        loop {
            let Some(remaining) = wall_deadline.checked_duration_since(Instant::now()) else {
                let _ = self.tracker.advance(deadline_tick);
                self.tracker.cancel(Flow::ClientToServer, &target_id);
                return Err(HostError::Timeout);
            };
            let event = {
                let Some(rx) = self.events.as_ref() else {
                    return Err(HostError::Closed);
                };
                rx.recv_timeout(remaining)
            };
            match event {
                Ok(ReaderEvent::Frame(frame_body)) => {
                    if let Some(result) = self.handle_inbound(&frame_body, Some(&target_id))? {
                        return result;
                    }
                }
                Ok(ReaderEvent::Eof) => {
                    self.tracker.cancel(Flow::ClientToServer, &target_id);
                    return Err(HostError::Disconnected);
                }
                Ok(ReaderEvent::Failed(err)) => {
                    self.force_cleanup();
                    return Err(HostError::Frame(err));
                }
                Ok(ReaderEvent::IoError(err)) => {
                    self.force_cleanup();
                    return Err(HostError::Io(err));
                }
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.tracker.advance(deadline_tick);
                    self.tracker.cancel(Flow::ClientToServer, &target_id);
                    return Err(HostError::Timeout);
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.tracker.cancel(Flow::ClientToServer, &target_id);
                    return Err(HostError::Disconnected);
                }
            }
        }
    }

    fn drain_ready(&mut self) {
        let mut frames = Vec::new();
        if let Some(rx) = self.events.as_ref() {
            while let Ok(event) = rx.try_recv() {
                if let ReaderEvent::Frame(body) = event {
                    frames.push(body);
                } else {
                    break;
                }
            }
        }
        for body in frames {
            let _ = self.handle_inbound(&body, None);
        }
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
                            if self.diagnostics.len() >= MAX_DIAGNOSTICS_QUEUE {
                                self.diagnostics.pop_front();
                            }
                            self.diagnostics.push_back(PublishedDiagnostics {
                                uri,
                                version,
                                diagnostics,
                                raw: raw_value,
                            });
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
            Message::Request { .. } | Message::UncorrelatedError(_) => Ok(None),
        }
    }

    fn force_cleanup(&mut self) {
        self.closed = true;
        self.stdin.take();
        // Drop the receiver before joining the reader thread so a full bounded
        // channel can never deadlock shutdown.
        self.events.take();
        if !self.reaped {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.reaped = true;
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        self.tracker.transport_closed();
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
