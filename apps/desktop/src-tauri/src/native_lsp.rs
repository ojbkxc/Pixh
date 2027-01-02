//! Explicit Linux trusted native LSP management; one actual process owner,
//! independent root selection and document disclosure, no renderer command,
//! path, input text, env or approval. Trusted process is NOT sandboxed.
use crate::{
    host::{self, NativeHost},
    native_consent::{self, ConsentText, LspArguments, LspFileKind, NativeDecision},
    native_origin::allowed_main,
};
use language_service::{
    positions::Position,
    reviewed_host::{
        Cancellation, Error as LspError, NativeDecision as Decision, Scope, Selection, Session,
    },
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tauri::{
    State, WebviewWindow,
    ipc::{InvokeBody, Request},
};
const REFUSED: &str = "native LSP request refused";
const UNAVAILABLE: &str = "native LSP unavailable";
const BUSY: &str = "native LSP busy";
const WAIT: Duration = Duration::from_secs(80);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Selecting,
    Active,
    DocumentReview,
    DocumentReady,
    Querying,
    Stopping,
}
impl Phase {
    fn wire(self) -> &'static str {
        match self {
            Self::Selecting => "selecting",
            Self::Active => "active",
            Self::DocumentReview => "document_review",
            Self::DocumentReady => "document_ready",
            Self::Querying => "querying",
            Self::Stopping => "stopping",
        }
    }
}
#[derive(Clone)]
struct Control {
    scope: Scope,
    cancel: Cancellation,
    phase: Phase,
}
struct Active {
    session: Session,
    root: PathBuf,
    document: Option<String>,
}
struct Inner {
    operation: Mutex<()>,
    control: Mutex<Option<Control>>,
    session: Mutex<Option<Active>>,
    next: AtomicU64,
    closing: AtomicBool,
    scope_transition: AtomicBool,
    uncertain: AtomicBool,
}
#[derive(Clone)]
pub(crate) struct NativeLsp(Arc<Inner>);
pub(crate) struct WorkspaceTransition<'a> {
    _operation: MutexGuard<'a, ()>,
    flag: &'a AtomicBool,
}
impl Drop for WorkspaceTransition<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}
impl NativeLsp {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Inner {
            operation: Mutex::new(()),
            control: Mutex::new(None),
            session: Mutex::new(None),
            next: AtomicU64::new(1),
            closing: AtomicBool::new(false),
            scope_transition: AtomicBool::new(false),
            uncertain: AtomicBool::new(false),
        }))
    }
    /// Keep the status surface visible after sticky uncertainty. All
    /// operations still refuse through Inner::check; only status can report it.
    pub(crate) fn ready(&self) -> bool {
        !self.0.closing.load(Ordering::Acquire)
    }
    pub(crate) fn begin_shutdown(&self) {
        self.0.closing.store(true, Ordering::Release);
        if let Ok(control) = self.0.control.lock() {
            if let Some(active) = control.as_ref() {
                active.cancel.cancel();
            }
        } else {
            self.0.uncertain.store(true, Ordering::Release);
        }
    }
    /// The same native workspace selection owner holds this guard across the
    /// actual catalog CAS, so no new language process can start between
    /// reaping the old owner and selecting the new workspace.
    pub(crate) fn revoke_before_workspace_change(
        &self,
    ) -> Result<WorkspaceTransition<'_>, &'static str> {
        self.0
            .scope_transition
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BUSY)?;
        let result = (|| {
            {
                let mut control = self.0.control.lock().map_err(|_| UNAVAILABLE)?;
                if let Some(active) = control.as_mut() {
                    active.cancel.cancel();
                    active.phase = Phase::Stopping;
                }
            }
            let operation = self.0.operation.lock().map_err(|_| UNAVAILABLE)?;
            self.0.cleanup()?;
            Ok(WorkspaceTransition {
                _operation: operation,
                flag: &self.0.scope_transition,
            })
        })();
        if result.is_err() {
            self.0.scope_transition.store(false, Ordering::Release);
        }
        result
    }
    pub(crate) fn shutdown(&self) -> Result<(), &'static str> {
        self.begin_shutdown();
        let _operation = self.0.operation.lock().map_err(|_| UNAVAILABLE)?;
        self.0.cleanup()
    }
}
fn public_error(error: LspError) -> &'static str {
    match error {
        LspError::Denied => "native LSP approval denied",
        LspError::Cancelled => "native LSP cancelled",
        LspError::Stale | LspError::FileChanged => "native LSP scope changed",
        LspError::InvalidSelection | LspError::InvalidDocument => "native LSP selection refused",
        LspError::UnsupportedExecutable => "native LSP executable unsupported",
        _ => UNAVAILABLE,
    }
}
fn cleanup_uncertain(error: &LspError) -> bool {
    matches!(
        error,
        LspError::Transport(language_service::stdio_host::HostError::CleanupUnconfirmed)
    )
}
impl Inner {
    fn check(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        if self.closing.load(Ordering::Acquire)
            || self.scope_transition.load(Ordering::Acquire)
            || self.uncertain.load(Ordering::Acquire)
            || !allowed_main(window)
        {
            return Err(REFUSED);
        }
        Ok(())
    }
    fn lock_operation(&self, window: &WebviewWindow) -> Result<MutexGuard<'_, ()>, &'static str> {
        self.check(window)?;
        match self.operation.try_lock() {
            Ok(lock) => Ok(lock),
            Err(std::sync::TryLockError::WouldBlock) => Err(BUSY),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                self.uncertain.store(true, Ordering::Release);
                Err(UNAVAILABLE)
            }
        }
    }
    fn control(&self) -> Result<Option<Control>, &'static str> {
        self.control
            .lock()
            .map(|slot| slot.clone())
            .map_err(|_| UNAVAILABLE)
    }
    fn verify(
        &self,
        window: &WebviewWindow,
        host: &NativeHost,
        scope: Scope,
    ) -> Result<(), &'static str> {
        self.check(window)?;
        let active = self.control()?.ok_or(REFUSED)?;
        if active.scope != scope || active.cancel.is_cancelled() {
            return Err(REFUSED);
        }
        verify_scope(host, scope)
    }
    fn phase(&self, scope: Scope, phase: Phase) -> Result<(), &'static str> {
        let mut slot = self.control.lock().map_err(|_| UNAVAILABLE)?;
        let control = slot.as_mut().filter(|c| c.scope == scope).ok_or(REFUSED)?;
        if control.cancel.is_cancelled() {
            return Err(REFUSED);
        }
        control.phase = phase;
        Ok(())
    }
    fn cleanup(&self) -> Result<(), &'static str> {
        let active = self.session.lock().map_err(|_| UNAVAILABLE)?.take();
        if let Some(active) = active {
            if active.session.stop().is_err() {
                self.uncertain.store(true, Ordering::Release);
            }
        }
        *self.control.lock().map_err(|_| UNAVAILABLE)? = None;
        if self.uncertain.load(Ordering::Acquire) {
            Err(UNAVAILABLE)
        } else {
            Ok(())
        }
    }
    fn handle_error(&self, error: LspError) -> &'static str {
        if cleanup_uncertain(&error) {
            self.uncertain.store(true, Ordering::Release);
        }
        public_error(error)
    }
    fn next_scope(&self, body: &Value) -> Result<Scope, &'static str> {
        let id = self
            .next
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| v.checked_add(1))
            .map_err(|_| UNAVAILABLE)?;
        parse_scope(body, id)
    }
}
fn parse_scope(body: &Value, id: u64) -> Result<Scope, &'static str> {
    let workspace = body
        .get("workspaceId")
        .and_then(Value::as_str)
        .ok_or(REFUSED)?;
    let epoch = body
        .get("workspaceEpoch")
        .and_then(Value::as_str)
        .ok_or(REFUSED)?;
    let revision = body
        .get("expectedRevision")
        .and_then(Value::as_u64)
        .ok_or(REFUSED)?;
    host::scope(workspace, epoch, revision)?;
    Ok(Scope {
        workspace_id: host::id(workspace).ok_or(REFUSED)?,
        workspace_epoch: host::id(epoch).ok_or(REFUSED)?,
        revision,
        root_selection_id: id,
    })
}
fn verify_scope(host: &NativeHost, scope: Scope) -> Result<(), &'static str> {
    let snap = host.snapshot()?;
    let workspace = scope.workspace_id.to_string();
    let epoch = scope.workspace_epoch.to_string();
    if snap.revision != scope.revision
        || snap.selected_workspace_id.as_deref() != Some(workspace.as_str())
        || !snap
            .workspaces
            .iter()
            .any(|w| w.id == workspace && w.workspace_epoch == epoch)
    {
        return Err(REFUSED);
    }
    Ok(())
}
fn body(request: &Request<'_>, keys: &[&str]) -> Result<Value, &'static str> {
    let InvokeBody::Json(value) = request.body() else {
        return Err(REFUSED);
    };
    let obj = value.as_object().ok_or(REFUSED)?;
    if obj.len() != keys.len() || keys.iter().any(|k| !obj.contains_key(*k)) {
        return Err(REFUSED);
    }
    Ok(value.clone())
}
const SCOPE_KEYS: &[&str] = &["workspaceId", "workspaceEpoch", "expectedRevision"];
const SESSION_KEYS: &[&str] = &[
    "sessionId",
    "workspaceId",
    "workspaceEpoch",
    "expectedRevision",
];
const HOVER_KEYS: &[&str] = &[
    "sessionId",
    "workspaceId",
    "workspaceEpoch",
    "expectedRevision",
    "line",
    "character",
];
fn session_scope(value: &Value) -> Result<Scope, &'static str> {
    let id = value
        .get("sessionId")
        .and_then(Value::as_str)
        .and_then(host::id)
        .ok_or(REFUSED)?;
    parse_scope(value, id)
}
fn wire(
    control: Option<&Control>,
    uncertain: bool,
    document: Option<&str>,
    hover_supported: bool,
) -> Value {
    if uncertain {
        return json!({"phase":"unknown","sessionId":null,"workspaceId":null,"workspaceEpoch":null,"revision":null,"document":null,"hoverSupported":false});
    }
    if let Some(c) = control {
        json!({"phase":c.phase.wire(),"sessionId":c.scope.root_selection_id.to_string(),"workspaceId":c.scope.workspace_id.to_string(),"workspaceEpoch":c.scope.workspace_epoch.to_string(),"revision":c.scope.revision,"document":document,"hoverSupported":hover_supported})
    } else {
        json!({"phase":"idle","sessionId":null,"workspaceId":null,"workspaceEpoch":null,"revision":null,"document":null,"hoverSupported":false})
    }
}
fn wait<T>(
    owner: &Inner,
    window: &WebviewWindow,
    host: &NativeHost,
    scope: Scope,
    rx: mpsc::Receiver<T>,
    timeout: Duration,
) -> Result<T, &'static str> {
    let deadline = Instant::now() + timeout;
    loop {
        owner.verify(window, host, scope)?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(UNAVAILABLE)?;
        match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
            Ok(value) => {
                owner.verify(window, host, scope)?;
                if Instant::now() >= deadline {
                    return Err(UNAVAILABLE);
                }
                return Ok(value);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(UNAVAILABLE),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}
fn choose(
    owner: &Inner,
    window: &WebviewWindow,
    host: &NativeHost,
    scope: Scope,
    kind: LspFileKind,
) -> Result<PathBuf, &'static str> {
    owner.verify(window, host, scope)?;
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::request_lsp_file(
        window,
        kind,
        allowed_main,
        Box::new(move |value| {
            let _ = tx.send(value);
        }),
    );
    wait(owner, window, host, scope, rx, WAIT)?
        .map_err(|_| UNAVAILABLE)?
        .ok_or("native LSP selection canceled")
}
fn arguments(
    owner: &Inner,
    window: &WebviewWindow,
    host: &NativeHost,
    scope: Scope,
) -> Result<Vec<String>, &'static str> {
    owner.verify(window, host, scope)?;
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::request_lsp_arguments(
        window,
        allowed_main,
        Box::new(move |value| {
            let _ = tx.send(value);
        }),
    );
    match wait(owner, window, host, scope, rx, WAIT)? {
        Some(LspArguments::None) => Ok(Vec::new()),
        Some(LspArguments::Stdio) => Ok(vec!["--stdio".into()]),
        None => Err("native LSP selection canceled"),
    }
}
fn approve(
    owner: &Inner,
    window: &WebviewWindow,
    host: &NativeHost,
    scope: Scope,
    text: ConsentText,
) -> Result<Decision, &'static str> {
    owner.verify(window, host, scope)?;
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::request_dialog(
        window,
        text,
        allowed_main,
        Box::new(move |value| {
            let _ = tx.send(value);
        }),
    );
    match wait(owner, window, host, scope, rx, WAIT)? {
        NativeDecision::Approved => Ok(Decision::Approve),
        NativeDecision::Denied => Ok(Decision::Deny),
        _ => Ok(Decision::Unavailable),
    }
}
fn language_id(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "rs" => Some("rust"),
        "js" | "mjs" => Some("javascript"),
        "ts" => Some("typescript"),
        "py" => Some("python"),
        "go" => Some("go"),
        "c" | "h" => Some("c"),
        "cc" | "cpp" | "hpp" => Some("cpp"),
        "json" => Some("json"),
        "toml" => Some("toml"),
        "md" => Some("markdown"),
        "html" => Some("html"),
        "css" => Some("css"),
        _ => None,
    }
}
fn status(owner: &Inner, window: &WebviewWindow, host: &NativeHost) -> Result<Value, &'static str> {
    if !allowed_main(window) || owner.closing.load(Ordering::Acquire) {
        return Err(REFUSED);
    }
    if owner.uncertain.load(Ordering::Acquire) {
        return Ok(wire(None, true, None, false));
    }
    let _operation = match owner.operation.try_lock() {
        Ok(lock) => lock,
        Err(std::sync::TryLockError::WouldBlock) => {
            let control = owner.control()?;
            return Ok(wire(control.as_ref(), false, None, false));
        }
        Err(std::sync::TryLockError::Poisoned(_)) => {
            owner.uncertain.store(true, Ordering::Release);
            return Ok(wire(None, true, None, false));
        }
    };
    let control = owner.control()?;
    let Some(control) = control else {
        return Ok(wire(None, false, None, false));
    };
    if owner.verify(window, host, control.scope).is_err() {
        owner.cleanup()?;
        return Ok(wire(None, false, None, false));
    }
    let mut slot = owner.session.lock().map_err(|_| UNAVAILABLE)?;
    let Some(active) = slot.as_mut() else {
        drop(slot);
        owner.cleanup()?;
        return Ok(wire(None, false, None, false));
    };
    match active.session.is_live(control.scope) {
        Ok(true) => Ok(wire(
            Some(&control),
            false,
            active.document.as_deref(),
            active.session.hover_supported(),
        )),
        _ => {
            drop(slot);
            owner.cleanup()?;
            Ok(wire(None, false, None, false))
        }
    }
}
#[tauri::command]
pub(crate) async fn get_native_lsp_status(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    body(&request, &[])?;
    let owned = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || status(&owned.lsp.0, &window, &owned))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn start_native_lsp(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let body = body(&request, SCOPE_KEYS)?;
    let owned = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let owner = &owned.lsp.0;
        let _operation = owner.lock_operation(&window)?;
        if owner.control()?.is_some() {
            return Err(BUSY);
        }
        let scope = owner.next_scope(&body)?;
        verify_scope(&owned, scope)?;
        let cancel = Cancellation::default();
        *owner.control.lock().map_err(|_| UNAVAILABLE)? = Some(Control {
            scope,
            cancel: cancel.clone(),
            phase: Phase::Selecting,
        });
        let result: Result<Value, &'static str> = (|| {
            let executable = choose(owner, &window, &owned, scope, LspFileKind::Executable)?;
            let root = choose(owner, &window, &owned, scope, LspFileKind::ProjectRoot)?;
            let args = arguments(owner, &window, &owned, scope)?;
            owner.verify(&window, &owned, scope)?;
            let review = Selection::from_native_selection(&executable, &root, args, scope)
                .map_err(|e| owner.handle_error(e))?;
            let text = ConsentText::lsp_start(review.view()).ok_or(REFUSED)?;
            let decision = approve(owner, &window, &owned, scope, text)?;
            owner.verify(&window, &owned, scope)?;
            let session = Session::start(review, decision, scope, cancel)
                .map_err(|e| owner.handle_error(e))?;
            // Install actual custody before any final readback so an uncertain
            // post-start scope change always cleans the exact process.
            match owner.session.lock() {
                Ok(mut slot) => {
                    *slot = Some(Active {
                        session,
                        root,
                        document: None,
                    })
                }
                Err(_) => {
                    // A real process exists; explicitly reap it rather than
                    // dropping and misreporting an unconfirmed cleanup.
                    if session.stop().is_err() {
                        owner.uncertain.store(true, Ordering::Release);
                    }
                    return Err(UNAVAILABLE);
                }
            }
            owner.verify(&window, &owned, scope)?;
            owner.phase(scope, Phase::Active)?;
            let slot = owner.session.lock().map_err(|_| UNAVAILABLE)?;
            let active = slot.as_ref().ok_or(UNAVAILABLE)?;
            Ok(wire(
                owner.control()?.as_ref(),
                false,
                None,
                active.session.hover_supported(),
            ))
        })();
        if result.is_err() {
            owner.cleanup()?;
        }
        result
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn choose_native_lsp_document(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let body = body(&request, SESSION_KEYS)?;
    let scope = session_scope(&body)?;
    let owned = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let owner = &owned.lsp.0;
        let _operation = owner.lock_operation(&window)?;
        owner.verify(&window, &owned, scope)?;
        if owner.control()?.is_none_or(|c| c.phase != Phase::Active) {
            return Err(REFUSED);
        }
        owner.phase(scope, Phase::DocumentReview)?;
        let result: Result<Value, &'static str> = (|| {
            let selected = choose(owner, &window, &owned, scope, LspFileKind::Document)?;
            let mut slot = owner.session.lock().map_err(|_| UNAVAILABLE)?;
            let active = slot.as_mut().ok_or(UNAVAILABLE)?;
            let relative = selected.strip_prefix(&active.root).map_err(|_| REFUSED)?;
            let language = language_id(relative).ok_or(REFUSED)?;
            let review = active
                .session
                .review_document(scope, relative, language)
                .map_err(|e| owner.handle_error(e))?;
            let document = review.view().relative.clone();
            let text = ConsentText::lsp_document(review.view()).ok_or(REFUSED)?;
            drop(slot);
            let decision = approve(owner, &window, &owned, scope, text)?;
            owner.verify(&window, &owned, scope)?;
            let mut slot = owner.session.lock().map_err(|_| UNAVAILABLE)?;
            let active = slot.as_mut().ok_or(UNAVAILABLE)?;
            active
                .session
                .open_reviewed_document(scope, review, decision)
                .map_err(|e| owner.handle_error(e))?;
            owner.verify(&window, &owned, scope)?;
            active.document = Some(document);
            owner.phase(scope, Phase::DocumentReady)?;
            Ok(wire(
                owner.control()?.as_ref(),
                false,
                active.document.as_deref(),
                active.session.hover_supported(),
            ))
        })();
        if result.is_err() {
            // No implicit repeat or alternate file. The one didOpen might
            // already have crossed the transport
            // boundary: conservatively close on any error.
            owner.cleanup()?;
        }
        result
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn query_native_lsp_hover(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let body = body(&request, HOVER_KEYS)?;
    let scope = session_scope(&body)?;
    let pos = |k: &str| {
        body.get(k)
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(REFUSED)
    };
    let position = Position {
        line: pos("line")?,
        character: pos("character")?,
    };
    let owned = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move||{
        let owner=&owned.lsp.0;let _operation=owner.lock_operation(&window)?;
        owner.verify(&window,&owned,scope)?;
        if owner.control()?.is_none_or(|c|c.phase!=Phase::DocumentReady){return Err(REFUSED);}
        owner.phase(scope,Phase::Querying)?;
        let result:Result<Value,&'static str>=(||{
            let mut slot=owner.session.lock().map_err(|_|UNAVAILABLE)?;
            let active=slot.as_mut().ok_or(UNAVAILABLE)?;
            let text=active.session.hover(scope,position).map_err(|e|owner.handle_error(e))?;
            owner.verify(&window,&owned,scope)?;
            owner.phase(scope,Phase::DocumentReady)?;
            Ok(json!({"sessionId":scope.root_selection_id.to_string(),"workspaceId":scope.workspace_id.to_string(),"workspaceEpoch":scope.workspace_epoch.to_string(),"revision":scope.revision,"line":position.line,"character":position.character,"text":text}))
        })();
        if result.is_err(){owner.cleanup()?;}
        result
    }).await.map_err(|_|UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn stop_native_lsp(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let body = body(&request, SESSION_KEYS)?;
    let scope = session_scope(&body)?;
    let owned = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let owner = &owned.lsp.0;
        owner.check(&window)?;
        {
            let mut slot = owner.control.lock().map_err(|_| UNAVAILABLE)?;
            let control = slot.as_mut().filter(|c| c.scope == scope).ok_or(REFUSED)?;
            if control.phase==Phase::Stopping{return Err(BUSY);}
            control.cancel.cancel();
            control.phase = Phase::Stopping;
        }
        // Stop signals without the operation/session lock so it interrupts
        // a blocked read/write or modal wait. Wait for the same owner only.
        let _operation = owner.operation.lock().map_err(|_| UNAVAILABLE)?;
        if owner.control()?.is_some_and(|c| c.scope != scope) {
            return Err(REFUSED);
        }
        owner.cleanup()?;
        Ok(json!({"phase":"idle","stoppedSessionId":scope.root_selection_id.to_string(),"workspaceId":scope.workspace_id.to_string(),"workspaceEpoch":scope.workspace_epoch.to_string(),"revision":scope.revision,"cleanupConfirmed":true}))
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_and_status_projection_is_exact_no_path_or_process_authority() {
        let value = json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":3});
        let scope = parse_scope(&value, 9).unwrap();
        assert_eq!(
            scope,
            Scope {
                workspace_id: 1,
                workspace_epoch: 2,
                revision: 3,
                root_selection_id: 9
            }
        );
        let control = Control {
            scope,
            cancel: Cancellation::default(),
            phase: Phase::Active,
        };
        let status = wire(Some(&control), false, None, true);
        assert_eq!(
            status,
            json!({"phase":"active","sessionId":"9","workspaceId":"1","workspaceEpoch":"2","revision":3,"document":null,"hoverSupported":true})
        );
        let unknown = wire(Some(&control), true, Some("not returned"), true);
        assert_eq!(unknown["phase"], "unknown");
        assert!(unknown["sessionId"].is_null() && unknown["document"].is_null());
        assert_eq!(unknown["hoverSupported"], false);
        assert!(
            parse_scope(
                &json!({"workspaceId":"01","workspaceEpoch":"2","expectedRevision":3}),
                9
            )
            .is_err()
        );
        assert!(parse_scope(&json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":9_007_199_254_740_992u64}),9).is_err());
    }
    #[test]
    fn sticky_uncertainty_keeps_status_visible_without_cleanup_success() {
        let native = NativeLsp::new();
        native.0.uncertain.store(true, Ordering::Release);
        assert!(native.ready());
        assert_eq!(wire(None, true, None, false)["phase"], "unknown");
        assert!(native.0.cleanup().is_err());
        assert!(native.0.uncertain.load(Ordering::Acquire));
        native.begin_shutdown();
        assert!(!native.ready());
    }

    #[test]
    fn native_control_shutdown_and_workspace_revoke_use_same_generation() {
        let native = NativeLsp::new();
        let control = Control {
            scope: Scope {
                workspace_id: 1,
                workspace_epoch: 2,
                revision: 3,
                root_selection_id: 4,
            },
            cancel: Cancellation::default(),
            phase: Phase::Selecting,
        };
        let original = control.cancel.clone();
        *native.0.control.lock().unwrap() = Some(control);
        let held = native.revoke_before_workspace_change().unwrap();
        assert!(original.is_cancelled());
        assert!(native.0.control().unwrap().is_none());
        assert!(native.0.operation.try_lock().is_err());
        assert!(native.0.scope_transition.load(Ordering::Acquire));
        drop(held);
        assert!(!native.0.scope_transition.load(Ordering::Acquire));
        assert!(native.ready());
        native.begin_shutdown();
        assert!(!native.ready());
        native.shutdown().unwrap();
    }
}
