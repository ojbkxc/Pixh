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
    cell::Cell,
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
    first_progress: Arc<AtomicUsize>,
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
        let first_progress = Arc::new(AtomicUsize::new(0));
        let progress = first_progress.clone();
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
                if index==0 {progress.store(1,Ordering::Release);}
                let received=read_post(&mut socket)?;
                if index==0 {progress.store(2,Ordering::Release);}
                if received!=request{return Err(refused());}
                if index==0 {progress.store(3,Ordering::Release);}
                n.store(index+1,Ordering::Release);
                if index==0 {
                    let body=format!("data: {}\n\ndata: [DONE]\n\n",json!({"choices":[{"index":0,"delta":{"role":"assistant","content":text.as_str()},"finish_reason":"stop"}]}));
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len())?;
                    progress.store(4,Ordering::Release);
                    socket.write_all(body.as_bytes())?;
                    progress.store(5,Ordering::Release);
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
                first_progress,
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
    // A nonblocking listener's accepted socket may inherit nonblocking mode
    // (notably Winsock and BSD). This fixture deliberately uses synchronous
    // bounded read_exact/write_all; normalize the accepted stream itself.
    socket.set_nonblocking(false)?;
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
    last_status_markers: Cell<[u8; 8]>,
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
            last_status_markers: Cell::new([0; 8]),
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
        // Reuse the exact existing observer reads; no extra actor query,
        // blocking wait, or observer IPC. Preserve only fixed classifications
        // of the latest observation for failure reporting after window exit.
        let mut markers = [0; 8];
        let result = (|| {
            let snapshot = match self.actor.snapshot() {
                Ok(snapshot) => snapshot,
                Err(_) => {
                    markers[0] = 131;
                    return Err(refused());
                }
            };
            markers[0] = revision_marker(snapshot.revision);
            let page = match self.actor.read_transcript(TranscriptRead {
                scope: scope(),
                expected_revision: snapshot.revision,
                after_revision: 0,
                limit: 10,
            }) {
                Ok(page) => page,
                Err(_) => {
                    markers[5] = 151;
                    return Err(refused());
                }
            };
            markers[5] = message_count_marker(page.entries.len());
            markers[6] = if page.entries.first().is_some_and(|message| {
                message.id == "3"
                    && message.revision == 3
                    && message.role == "user"
                    && message.reply_to.is_none()
                    && message.text == QUESTION_ONE
            }) {
                156
            } else {
                157
            };
            markers[7] = if page.entries.get(1).is_some_and(|message| {
                message.id == "5"
                    && message.revision == 5
                    && message.role == "assistant"
                    && message.reply_to.as_deref() == Some("3")
                    && message.text == full_text()
            }) {
                158
            } else {
                159
            };
            if self.first.is_none() {
                markers[1] = 137;
            }
            let mut read = |ticket: &RunTicket, first: bool| -> io::Result<Value> {
                let status = match self.actor.read_model_for_user(
                    scope(),
                    ticket.admission.user_message,
                    snapshot.revision,
                ) {
                    Ok(Some(status)) => status,
                    Ok(None) => {
                        if first {
                            markers[1] = 137;
                        }
                        return Err(refused());
                    }
                    Err(_) => {
                        if first {
                            markers[1] = 136;
                        }
                        return Err(refused());
                    }
                };
                if status.binding.key != ticket.admission.key {
                    if first {
                        markers[1] = 160;
                    }
                    return Err(refused());
                }
                let (termination_marker, termination) = match status.termination {
                    None => (143, None),
                    Some(ModelEndReason::NotAttempted) => (144, Some("not-attempted")),
                    Some(ModelEndReason::RemoteOutcomeUnknown) => {
                        (145, Some("remote-outcome-unknown"))
                    }
                };
                let (phase_marker, phase) = match status.run.phase {
                    RunPhase::Queued => (138, "queued"),
                    RunPhase::DispatchUncertain => (139, "dispatch-uncertain"),
                    RunPhase::Running => (140, "running"),
                    RunPhase::Stopping => (141, "stopping"),
                    RunPhase::Closed => (142, "closed"),
                };
                if first {
                    markers[1] = phase_marker;
                    markers[2] = termination_marker;
                    markers[3] = match status.run.result_id {
                        None => 146,
                        Some(id) if id.get() == 5 => 147,
                        Some(_) => 148,
                    };
                    markers[4] = if status.run.cancel_requested {
                        150
                    } else {
                        149
                    };
                }
                Ok(
                    json!({"runId":status.run.key.run.get().to_string(),"phase":phase,
                    "cancelRequested":status.run.cancel_requested,
                    "resultId":status.run.result_id.map(|id|id.get().to_string()),"termination":termination}),
                )
            };
            let first = self
                .first
                .as_ref()
                .map(|ticket| read(ticket, true))
                .transpose()?;
            let second = self
                .second
                .as_ref()
                .map(|ticket| read(ticket, false))
                .transpose()?;
            Ok(
                json!({"revision":snapshot.revision,"runtime":snapshot.capabilities.runtime,
                "messages":page.entries,"first":first,"second":second,
                "posts":self.fixture.seen.load(Ordering::Acquire),"model":self.profile.model.as_str()}),
            )
        })();
        self.last_status_markers.set(markers);
        result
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
    // Failure-only readback after the actual window exit. Emit only a fixed
    // numeric classification of owned fixture progress and durable state;
    // no message, endpoint, request body, error string or credential.
    fn diagnose_failed_rehearsal(&self) {
        stage(first_progress_marker(
            self.fixture.first_progress.load(Ordering::Acquire),
        ));
        stage(post_count_marker(self.fixture.seen.load(Ordering::Acquire)));
        // No actor call here: the real watchdog/cleanup deadlines must
        // remain untouched even when the actor is unresponsive.
        for marker in self.last_status_markers.get() {
            if marker != 0 {
                stage(marker);
            }
        }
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
// Exhaustive bounded marker maps, including impossible/out-of-scope bins.
fn first_progress_marker(progress: usize) -> u8 {
    match progress {
        0 => 120,
        1 => 121,
        2 => 122,
        3 => 123,
        4 => 124,
        5 => 125,
        _ => 126,
    }
}
fn post_count_marker(posts: usize) -> u8 {
    match posts {
        0 => 127,
        1 => 128,
        2 => 129,
        _ => 130,
    }
}
fn revision_marker(revision: u64) -> u8 {
    match revision {
        2 => 132,
        4 => 133,
        5 => 134,
        _ => 135,
    }
}
fn message_count_marker(count: usize) -> u8 {
    match count {
        0 => 152,
        1 => 153,
        2 => 154,
        _ => 155,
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
    if !allowed_main(&window)
        || !((100..=108).contains(&code) || (failed && (109..=112).contains(&code)))
    {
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
    if !verified {
        session.diagnose_failed_rehearsal();
    }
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

#[cfg(test)]
mod failure_marker_tests {
    use super::*;
    #[test]
    fn private_runtime_failure_counters_are_bounded() {
        assert_eq!(
            (0..=5).map(first_progress_marker).collect::<Vec<_>>(),
            [120, 121, 122, 123, 124, 125]
        );
        assert_eq!(first_progress_marker(usize::MAX), 126);
        assert_eq!(
            (0..=2).map(post_count_marker).collect::<Vec<_>>(),
            [127, 128, 129]
        );
        assert_eq!(post_count_marker(usize::MAX), 130);
        assert_eq!(revision_marker(2), 132);
        assert_eq!(revision_marker(4), 133);
        assert_eq!(revision_marker(5), 134);
        assert_eq!(revision_marker(u64::MAX), 135);
        assert_eq!(
            (0..=2).map(message_count_marker).collect::<Vec<_>>(),
            [152, 153, 154]
        );
        assert_eq!(message_count_marker(usize::MAX), 155);
    }
    #[test]
    fn inherited_nonblocking_fixture_stream_accepts_one_fragmented_post() {
        use std::net::Shutdown;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let mut client = TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
        client
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut socket, _) = listener.accept().unwrap();
        // Force the inherited mode even on platforms where accept clears it.
        socket.set_nonblocking(true).unwrap();
        assert_eq!(
            socket.peek(&mut [0; 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        let expected = json!({"model":MODEL,"messages":[{"role":"user","content":QUESTION_ONE}],"stream":true,"n":1});
        let body = serde_json::to_vec(&expected).unwrap();
        let header = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        // Begin with an incomplete header, then deliberately fragment the
        // remainder and body. The receiver owns only one exact loopback POST.
        let split = 12;
        client.write_all(&header.as_bytes()[..split]).unwrap();
        let writer = thread::spawn(move || -> io::Result<()> {
            thread::sleep(Duration::from_millis(50));
            client.write_all(&header.as_bytes()[split..])?;
            client.write_all(&body[..1])?;
            thread::sleep(Duration::from_millis(50));
            client.write_all(&body[1..])?;
            client.shutdown(Shutdown::Write)
        });
        let result = read_post(&mut socket);
        writer.join().unwrap().unwrap();
        assert_eq!(result.unwrap(), expected);
        assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
        listener.set_nonblocking(true).unwrap();
        assert!(matches!(
            listener.accept(),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock
        ));
    }
}
