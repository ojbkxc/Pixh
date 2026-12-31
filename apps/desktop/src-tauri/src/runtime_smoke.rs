//! Explicit native runtime rehearsal only. Shared smoke custody is supplied
//! by the caller. No production app path, external provider, credential,
//! arbitrary request body or renderer-created approval.
use super::{allowed_main, local_asset_url};
use pixh_core::{RunPhase, WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_provider::{
    profile::AuthenticationMode,
    registry::{ApprovedProfile, ModelId, ProfileSummary, ProviderRegistry},
    transport::{Endpoint, Timeouts},
};
use pixh_runtime::{
    RuntimeError,
    worker::{NativeRuntimeWorker, RunTicket, WorkerError},
};
use pixh_store::{
    CatalogActor, Disposition, HostCapabilities, ModelEndReason, RequestId, TranscriptRead,
    TranscriptScope,
};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tauri::{Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub(crate) const ID: &str = "com.ojbkxc.pixh.runtime-smoke";
pub(crate) const ARG: &str = "--pixh-native-runtime-smoke";
pub(crate) const MARKER: &str = "PIXH_NATIVE_RUNTIME_SMOKE_VERIFIED_V1";
const OBSERVER: &str = include_str!("runtime-smoke.js");
const QUESTION_ONE: &str = "固定合成模型问题一";
const QUESTION_TWO: &str = "固定合成取消问题二";
const MODEL: &str = "fixture-model";

fn full_text() -> String {
    "固定合成完整回复🙂 ".repeat(300)
}
fn scope() -> TranscriptScope {
    TranscriptScope {
        workspace: WorkspaceId::new(1).unwrap(),
        epoch: WorkspaceEpoch::new(1).unwrap(),
    }
}
fn caps(runtime: bool) -> HostCapabilities {
    HostCapabilities {
        runtime,
        teams: true,
    }
}
fn refused() -> io::Error {
    io::Error::other("private runtime proof refused")
}
fn stage(code: u8) {
    eprintln!("PIXH_RUNTIME_SMOKE_STAGE_{code}");
}
fn fail(code: u8) {
    eprintln!("PIXH_RUNTIME_SMOKE_FAILURE_{code}");
}

// Synthetic fixture only, independent assertion on the actual received HTTP
// request. Bounded private literal-loopback listener, never an external URL.
struct Fixture {
    stop: Arc<AtomicBool>,
    seen: Arc<AtomicUsize>,
    thread: Option<JoinHandle<io::Result<()>>>,
}
impl Fixture {
    fn start() -> io::Result<(Self, Endpoint)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let endpoint = Endpoint::loopback_http(&format!(
            "http://{}/v1/chat/completions",
            listener.local_addr()?
        ))
        .map_err(|_| refused())?;
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(AtomicUsize::new(0));
        let s = stop.clone();
        let n = seen.clone();
        let thread=thread::Builder::new().name("pixh-runtime-fixture".into()).spawn(move||{
            let deadline=Instant::now()+Duration::from_secs(50);
            let text=full_text();
            let expected=[
                json!({"model":MODEL,"messages":[{"role":"user","content":QUESTION_ONE}],"stream":true,"n":1}),
                json!({"model":MODEL,"messages":[{"role":"user","content":QUESTION_ONE},{"role":"assistant","content":text.as_str()},{"role":"user","content":QUESTION_TWO}],"stream":true,"n":1}),
            ];
            for (index,request) in expected.into_iter().enumerate(){
                let mut socket=loop {
                    if s.load(Ordering::Acquire) || Instant::now()>=deadline {return Err(refused());}
                    match listener.accept(){
                        Ok((socket,_))=>break socket,
                        Err(e) if e.kind()==io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(10)),
                        Err(e)=>return Err(e),
                    }
                };
                if read_post(&mut socket)?!=request{return Err(refused());}
                n.store(index+1,Ordering::Release);
                if index==0 {
                    let body=format!("data: {}\n\ndata: [DONE]\n\n",json!({"choices":[{"index":0,"delta":{"role":"assistant","content":text.as_str()},"finish_reason":"stop"}]}));
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len())?;
                    socket.write_all(body.as_bytes())?;
                }else{
                    // No response or fabricated remote stop. Keep this
                    // synthetic socket until the owning worker has joined.
                    while !s.load(Ordering::Acquire){
                        if Instant::now()>=deadline{return Err(refused());}
                        thread::sleep(Duration::from_millis(10));
                    }
                }
            }
            // Worker joined before stop: no permitted additional request.
            match listener.accept(){
                Err(e) if e.kind()==io::ErrorKind::WouldBlock=>Ok(()),
                _=>Err(refused()),
            }
        })?;
        Ok((
            Self {
                stop,
                seen,
                thread: Some(thread),
            },
            endpoint,
        ))
    }
    fn finish(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.join().map_err(|_| refused())??;
        }
        if self.seen.load(Ordering::Acquire) != 2 {
            return Err(refused());
        }
        Ok(())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
fn read_post(socket: &mut TcpStream) -> io::Result<Value> {
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut header = Vec::new();
    loop {
        if header.len() >= 16 * 1024 {
            return Err(refused());
        }
        let mut byte = [0u8; 1];
        socket.read_exact(&mut byte)?;
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let header = std::str::from_utf8(&header).map_err(|_| refused())?;
    if !header.starts_with("POST /v1/chat/completions HTTP/1.1\r\n")
        || header.to_ascii_lowercase().contains("\r\nauthorization:")
    {
        return Err(refused());
    }
    let lengths = header
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>())
        })
        .collect::<Vec<_>>();
    if lengths.len() != 1 {
        return Err(refused());
    }
    let length = lengths[0].as_ref().map_err(|_| refused())?;
    if *length > 2 * 1024 * 1024 {
        return Err(refused());
    }
    let mut bytes = vec![0; *length];
    socket.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|_| refused())
}

struct Session {
    actor: Arc<CatalogActor>,
    // Worker drops/joins before fixture teardown on failure paths.
    worker: NativeRuntimeWorker,
    fixture: Fixture,
    profile: ProfileSummary,
    first: Option<RunTicket>,
    second: Option<RunTicket>,
}
#[derive(Clone)]
struct RehearsalState {
    owned: Arc<Mutex<Option<Session>>>,
    received: Arc<AtomicBool>,
}
impl RehearsalState {
    fn with<T>(&self, f: impl FnOnce(&mut Session) -> io::Result<T>) -> Result<T, &'static str> {
        let mut state = self.owned.lock().map_err(|_| "runtime proof refused")?;
        let session = state.as_mut().ok_or("runtime proof refused")?;
        f(session).map_err(|_| "runtime proof refused")
    }
    fn take(&self) -> io::Result<Session> {
        self.owned
            .lock()
            .map_err(|_| refused())?
            .take()
            .ok_or_else(refused)
    }
}
impl Session {
    fn open(app: &Path) -> io::Result<Self> {
        let actor = Arc::new(
            CatalogActor::open_with_body_storage(
                HostProfile::open(app).map_err(|_| refused())?,
                caps(true),
            )
            .map_err(|_| refused())?,
        );
        if actor.snapshot().map_err(|_| refused())?.revision != 0 {
            return Err(refused());
        }
        actor
            .create_workspace(0, scope().workspace, scope().epoch, "Runtime rehearsal", 1)
            .map_err(|_| refused())?;
        actor
            .select_workspace(1, Some(scope().workspace))
            .map_err(|_| refused())?;
        let (fixture, endpoint) = Fixture::start()?;
        let mut registry = ProviderRegistry::new();
        let profile = registry
            .create(ApprovedProfile::confirmed_by_host(
                endpoint,
                ModelId::new(MODEL).map_err(|_| refused())?,
                AuthenticationMode::Anonymous,
            ))
            .map_err(|_| refused())?;
        let worker = NativeRuntimeWorker::start(
            actor.clone(),
            registry,
            Timeouts {
                connect: Duration::from_secs(3),
                idle: Duration::from_secs(8),
                overall: Duration::from_secs(15),
            },
        )
        .map_err(|_| refused())?;
        Ok(Self {
            actor,
            worker,
            fixture,
            profile,
            first: None,
            second: None,
        })
    }
    fn send(&mut self, scenario: u8, expected: u64, text: &str) -> io::Result<Value> {
        let (question, revision) = match scenario {
            1 if self.first.is_none() && self.second.is_none() => (QUESTION_ONE, 2),
            2 if self.first.is_some() && self.second.is_none() => {
                if !first_exact(&self.actor, 5)? {
                    return Err(refused());
                }
                (QUESTION_TWO, 5)
            }
            _ => return Err(refused()),
        };
        if expected != revision || text != question {
            return Err(refused());
        }
        let receipt = self
            .actor
            .append_user_message_local(revision, scope(), question)
            .map_err(|_| refused())?;
        if receipt.revision != revision + 1
            || receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
        {
            return Err(refused());
        }
        let context = self
            .actor
            .read_model_context(scope(), receipt.request_id, receipt.revision)
            .map_err(|_| refused())?;
        let handle = self.worker.handle();
        // Fixed isolated synthetic prompt/endpoint only. No real provider
        // consent bypass exists; ordinary build cannot register this IPC.
        let approved = handle.confirmed_by_host(
            scope(),
            receipt.request_id,
            receipt.revision,
            context.sha256,
            self.profile.version,
        );
        let ticket = handle.start_run(approved).map_err(|_| refused())?;
        let admission = ticket.admission;
        if admission.key.workspace != scope().workspace
            || admission.key.epoch != scope().epoch
            || admission.user_message != receipt.request_id
            || admission.revision != revision + 2
            || admission.key.run.get() != u64::from(scenario)
        {
            return Err(refused());
        }
        if scenario == 1 {
            self.first = Some(ticket);
        } else {
            self.second = Some(ticket);
        }
        Ok(
            json!({"userMessageId":admission.user_message.get().to_string(),"runId":admission.key.run.get().to_string(),"revision":admission.revision}),
        )
    }
    fn status(&self) -> io::Result<Value> {
        let snapshot = self.actor.snapshot().map_err(|_| refused())?;
        let page = self
            .actor
            .read_transcript(TranscriptRead {
                scope: scope(),
                expected_revision: snapshot.revision,
                after_revision: 0,
                limit: 10,
            })
            .map_err(|_| refused())?;
        let read = |ticket: &RunTicket| -> io::Result<Value> {
            let status = self
                .actor
                .read_model_for_user(scope(), ticket.admission.user_message, snapshot.revision)
                .map_err(|_| refused())?
                .ok_or_else(refused)?;
            if status.binding.key != ticket.admission.key {
                return Err(refused());
            }
            let termination = match status.termination {
                None => None,
                Some(ModelEndReason::NotAttempted) => Some("not-attempted"),
                Some(ModelEndReason::RemoteOutcomeUnknown) => Some("remote-outcome-unknown"),
            };
            let phase = match status.run.phase {
                RunPhase::Queued => "queued",
                RunPhase::DispatchUncertain => "dispatch-uncertain",
                RunPhase::Running => "running",
                RunPhase::Stopping => "stopping",
                RunPhase::Closed => "closed",
            };
            Ok(
                json!({"runId":status.run.key.run.get().to_string(),"phase":phase,"cancelRequested":status.run.cancel_requested,
                "resultId":status.run.result_id.map(|id|id.get().to_string()),"termination":termination}),
            )
        };
        Ok(
            json!({"revision":snapshot.revision,"runtime":snapshot.capabilities.runtime,"messages":page.entries,
            "first":self.first.as_ref().map(&read).transpose()?,"second":self.second.as_ref().map(read).transpose()?,
            "posts":self.fixture.seen.load(Ordering::Acquire),"model":self.profile.model.as_str()}),
        )
    }
    fn cancel(&mut self, expected: u64, run: &str) -> io::Result<Value> {
        let ticket = self.second.as_ref().ok_or_else(refused)?;
        if expected != 7 || run != "2" || self.fixture.seen.load(Ordering::Acquire) != 2 {
            return Err(refused());
        }
        let receipt = self
            .worker
            .handle()
            .cancel(ticket.admission.key, expected)
            .map_err(|_| refused())?;
        if receipt.revision != 8
            || receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
        {
            return Err(refused());
        }
        Ok(json!({"runId":"2","revision":receipt.revision}))
    }
    fn verify_and_take_tickets(&mut self) -> io::Result<()> {
        if !final_exact(&self.actor, true)? || self.fixture.seen.load(Ordering::Acquire) != 2 {
            return Err(refused());
        }
        let first = self
            .first
            .take()
            .ok_or_else(refused)?
            .wait(Duration::from_secs(3))
            .map_err(|_| refused())?;
        if first.key.workspace != scope().workspace
            || first.key.epoch != scope().epoch
            || first.key.run.get() != 1
            || first.user_message.get() != 3
            || first.receipt.request_id.get() != 5
            || first.receipt.revision != 5
            || first.receipt.disposition != Disposition::Committed
            || first.receipt.intent.is_some()
        {
            return Err(refused());
        }
        let second = self
            .second
            .take()
            .ok_or_else(refused)?
            .wait(Duration::from_secs(3));
        if !matches!(second,Err(WorkerError::Runtime(RuntimeError::Ended{reason:ModelEndReason::RemoteOutcomeUnknown,receipt,provider:Some(error)})) if receipt.request_id.get()==9 && receipt.revision==9 && receipt.disposition==Disposition::Committed && receipt.intent.is_none() && error.delivery==pixh_provider::transport::Delivery::MayHaveReachedProvider)
        {
            return Err(refused());
        }
        Ok(())
    }
    fn shutdown(mut self) -> io::Result<()> {
        // Explicit actual joins, then release sole catalog/profile. Never
        // delete private root if these steps failed.
        self.worker.shutdown().map_err(|_| refused())?;
        self.fixture.finish()?;
        Arc::try_unwrap(self.actor)
            .map_err(|_| refused())?
            .shutdown()
            .map_err(|_| refused())
    }
}
fn page_at(actor: &CatalogActor, rev: u64) -> io::Result<pixh_store::TranscriptPage> {
    actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: rev,
            after_revision: 0,
            limit: 10,
        })
        .map_err(|_| refused())
}
fn first_exact(actor: &CatalogActor, rev: u64) -> io::Result<bool> {
    let page = page_at(actor, rev)?;
    let first = actor
        .read_model_for_user(scope(), RequestId::new(3).ok_or_else(refused)?, rev)
        .map_err(|_| refused())?
        .ok_or_else(refused)?;
    Ok(page.entries.len() >= 2
        && page.entries[0].id == "3"
        && page.entries[0].revision == 3
        && page.entries[0].role == "user"
        && page.entries[0].text == QUESTION_ONE
        && page.entries[1].id == "5"
        && page.entries[1].revision == 5
        && page.entries[1].role == "assistant"
        && page.entries[1].reply_to.as_deref() == Some("3")
        && page.entries[1].text == full_text()
        && first.binding.key.run.get() == 1
        && first.binding.user_message.get() == 3
        && first.binding.authorized_revision == 3
        && first.binding.selection.model == MODEL
        && first.binding.selection.profile_id == 1
        && first.binding.selection.profile_revision == 1
        && first.run.phase == RunPhase::Closed
        && first.run.result_id.is_some_and(|id| id.get() == 5)
        && !first.run.cancel_requested
        && first.termination.is_none())
}
fn final_exact(actor: &CatalogActor, runtime: bool) -> io::Result<bool> {
    let snap = actor.snapshot().map_err(|_| refused())?;
    if snap.revision != 9
        || snap.selected_workspace_id.as_deref() != Some("1")
        || snap.workspaces.len() != 1
        || snap.runs.len() != 2
        || snap.capabilities.runtime != runtime
    {
        return Ok(false);
    }
    if !first_exact(actor, 9)? {
        return Ok(false);
    }
    let page = page_at(actor, 9)?;
    let second = actor
        .read_model_for_user(scope(), RequestId::new(6).ok_or_else(refused)?, 9)
        .map_err(|_| refused())?
        .ok_or_else(refused)?;
    Ok(page.entries.len() == 3
        && page.next_after_revision.is_none()
        && page.entries[2].id == "6"
        && page.entries[2].revision == 6
        && page.entries[2].role == "user"
        && page.entries[2].text == QUESTION_TWO
        && second.binding.key.run.get() == 2
        && second.binding.user_message.get() == 6
        && second.binding.authorized_revision == 6
        && second.binding.selection.model == MODEL
        && second.binding.selection.profile_id == 1
        && second.binding.selection.profile_revision == 1
        && second.run.phase == RunPhase::Closed
        && second.run.cancel_requested
        && second.run.result_id.is_none()
        && second.termination == Some(ModelEndReason::RemoteOutcomeUnknown))
}

#[tauri::command]
async fn runtime_smoke_status(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err("runtime proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.with(|session| session.status()))
        .await
        .map_err(|_| "runtime proof refused")?
}
#[tauri::command]
async fn runtime_smoke_send(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
    scenario: u8,
    expected_revision: u64,
    text: String,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) || text.len() > 64 {
        return Err("runtime proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.with(|session| session.send(scenario, expected_revision, &text))
    })
    .await
    .map_err(|_| "runtime proof refused")?
}
#[tauri::command]
async fn runtime_smoke_cancel(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
    expected_revision: u64,
    run_id: String,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) || run_id != "2" {
        return Err("runtime proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.with(|session| session.cancel(expected_revision, &run_id))
    })
    .await
    .map_err(|_| "runtime proof refused")?
}
#[tauri::command]
fn runtime_smoke_diagnostic(
    window: WebviewWindow,
    code: u8,
    failed: bool,
) -> Result<(), &'static str> {
    if !allowed_main(&window) || !(100..=108).contains(&code) {
        return Err("runtime proof refused");
    }
    if failed {
        fail(code);
    } else {
        stage(code);
    }
    Ok(())
}
#[tauri::command]
async fn runtime_smoke_finish(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
) -> Result<(), &'static str> {
    if !allowed_main(&window) || !window.is_visible().unwrap_or(false) {
        return Err("runtime proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.with(Session::verify_and_take_tickets)?;
        state
            .received
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| "runtime proof refused")?;
        Ok::<(), &'static str>(())
    })
    .await
    .map_err(|_| "runtime proof refused")??;
    stage(8);
    #[cfg(windows)]
    window
        .destroy()
        .map_err(|_| "runtime proof window destruction refused")?;
    #[cfg(not(windows))]
    window.app_handle().exit(0);
    Ok(())
}

/// Caller must supply shared, newly created private smoke root and perform
/// shared identity/deletion verification before emitting MARKER. No arbitrary
/// caller path is exposed through commands.
pub(crate) fn rehearse(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != ARG {
        return Err(refused().into());
    }
    let context = tauri::generate_context!();
    if context.config().identifier != ID || context.config().bundle.active {
        return Err(refused().into());
    }
    let private_app = root.join("application");
    let webview = root.join("webview");
    super::rehearsal_custody::private_directory(&webview)?;
    let state = RehearsalState {
        owned: Arc::new(Mutex::new(Some(Session::open(&private_app)?))),
        received: Arc::new(AtomicBool::new(false)),
    };
    let custody = state.clone();
    let receipt = state.received.clone();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let watch = Arc::new(Mutex::new(None));
    let setup_watch = watch.clone();
    let app = tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            runtime_smoke_status,
            runtime_smoke_send,
            runtime_smoke_cancel,
            runtime_smoke_diagnostic,
            runtime_smoke_finish
        ])
        .setup(move |app| {
            let builder =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("Pixh Runtime Smoke")
                    .inner_size(1200.0, 800.0)
                    .use_https_scheme(false)
                    .on_navigation(local_asset_url)
                    .incognito(true)
                    .devtools(false)
                    .initialization_script(OBSERVER);
            #[cfg(not(target_os = "macos"))]
            let builder = builder.data_directory(webview);
            #[cfg(target_os = "macos")]
            let _ = webview;
            builder.build()?;
            stage(2);
            let handle = app.handle().clone();
            let task = thread::Builder::new()
                .name("pixh-runtime-watch".into())
                .spawn(move || {
                    if stop_rx.recv_timeout(Duration::from_secs(60)).is_err() {
                        fail(25);
                        handle.exit(2);
                    }
                })?;
            *setup_watch.lock().map_err(|_| refused())? = Some(task);
            Ok(())
        })
        .build(context)?;
    let observed_exit = Arc::new(AtomicBool::new(false));
    let exit = observed_exit.clone();
    #[cfg(windows)]
    let observed_destroy = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let destroy = observed_destroy.clone();
    let status=app.run_return(move|_,event|{
        #[cfg(windows)]
        if matches!(&event,tauri::RunEvent::WindowEvent{label,event:tauri::WindowEvent::Destroyed,..} if label=="main"){
            destroy.store(true,Ordering::SeqCst);
        }
        if matches!(event,tauri::RunEvent::Exit){exit.store(true,Ordering::SeqCst);}
    });
    let _ = stop_tx.send(());
    if let Some(task) = watch.lock().map_err(|_| refused())?.take() {
        task.join().map_err(|_| refused())?;
    }
    let verified =
        status == 0 && receipt.load(Ordering::SeqCst) && observed_exit.load(Ordering::SeqCst);
    #[cfg(windows)]
    let verified = verified && observed_destroy.load(Ordering::SeqCst);
    // Even on failed observer, revoke state and attempt actual worker join,
    // not cleanup of a still-owned private path.
    let session = custody.take()?;
    session.shutdown()?;
    stage(9);
    if !verified {
        return Err(refused().into());
    }
    let actor = CatalogActor::open(
        HostProfile::open(&private_app).map_err(|_| refused())?,
        caps(false),
    )
    .map_err(|_| refused())?;
    let exact = final_exact(&actor, false)?;
    actor.shutdown().map_err(|_| refused())?;
    if !exact {
        return Err(refused().into());
    }
    stage(10);
    Ok(())
}
