//! Actual private SQLite and literal loopback fixtures; no external service.
use pixh_core::{RunPhase, WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_provider::{
    profile::AuthenticationMode,
    registry::{ApprovedProfile, ModelId, Operation, ProfileSummary, ProviderRegistry},
    transport::{Delivery, Endpoint, Timeouts, Transport},
};
use pixh_runtime::{ApprovedRun, RuntimeError, RuntimeOwner};
use pixh_store::{
    CatalogActor, HostCapabilities, ModelEndReason, RequestId, TranscriptRead, TranscriptScope,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        loop {
            let path = temp.join(format!(
                "pixh-runtime-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let builder = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut b = fs::DirBuilder::new();
                    b.mode(0o700);
                    b
                }
                #[cfg(not(unix))]
                {
                    fs::DirBuilder::new()
                }
            };
            match builder.create(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("fixture unavailable: {e}"),
            }
        }
    }
    fn profile(&self) -> HostProfile {
        HostProfile::open(&self.0).unwrap()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn caps() -> HostCapabilities {
    HostCapabilities {
        runtime: true,
        teams: true,
    }
}
fn scope() -> TranscriptScope {
    TranscriptScope {
        workspace: WorkspaceId::new(1).unwrap(),
        epoch: WorkspaceEpoch::new(1).unwrap(),
    }
}
fn initialize(s: &Scratch) -> (CatalogActor, RequestId) {
    let actor = CatalogActor::open_with_body_storage(s.profile(), caps()).unwrap();
    actor
        .create_workspace(0, scope().workspace, scope().epoch, "Fixture", 1)
        .unwrap();
    let user = actor
        .append_user_message_local(1, scope(), "fixed user question")
        .unwrap()
        .request_id;
    (actor, user)
}
fn profile(listener: &TcpListener) -> (ProviderRegistry, ProfileSummary) {
    let endpoint = Endpoint::loopback_http(&format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let mut registry = ProviderRegistry::new();
    let profile = registry
        .create(ApprovedProfile::confirmed_by_host(
            endpoint,
            ModelId::new("fixture-model").unwrap(),
            AuthenticationMode::Anonymous,
        ))
        .unwrap();
    (registry, profile)
}
fn listener() -> TcpListener {
    let listen = TcpListener::bind("127.0.0.1:0").unwrap();
    listen.set_nonblocking(true).unwrap();
    listen
}
fn no_request(listener: &TcpListener) {
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
}
fn approved(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    p: &ProfileSummary,
    user: RequestId,
    revision: u64,
) -> ApprovedRun {
    let context = actor.read_model_context(scope(), user, revision).unwrap();
    ApprovedRun::confirmed_by_host(
        scope(),
        user,
        revision,
        context.sha256,
        p.version,
        registry.confirmed_approval(p.version, Operation::Dispatch),
    )
}
fn transport() -> Transport {
    Transport::new(Timeouts {
        connect: Duration::from_secs(3),
        idle: Duration::from_secs(5),
        overall: Duration::from_secs(10),
    })
    .unwrap()
}
fn read_post(socket: &mut TcpStream) -> Value {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut header = Vec::new();
    loop {
        assert!(header.len() < 16 * 1024);
        let mut byte = [0u8; 1];
        socket.read_exact(&mut byte).unwrap();
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let header = std::str::from_utf8(&header).unwrap();
    assert!(header.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    assert!(!header.to_ascii_lowercase().contains("\r\nauthorization:"));
    let lengths = header
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap())
        })
        .collect::<Vec<_>>();
    assert_eq!(lengths.len(), 1);
    assert!(lengths[0] <= 2 * 1024 * 1024);
    let mut request = vec![0; lengths[0]];
    socket.read_exact(&mut request).unwrap();
    serde_json::from_slice(&request).unwrap()
}
fn fixed_request() -> Value {
    json!({"model":"fixture-model","messages":[{"role":"user","content":"fixed user question"}],"stream":true,"n":1})
}
fn serve_once(
    listener: &TcpListener,
    handle: impl FnOnce(TcpStream) + Send + 'static,
) -> thread::JoinHandle<()> {
    let listener = listener.try_clone().unwrap();
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    handle(socket);
                    return;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "fixture did not receive expected request"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("fixture accept unavailable: {e}"),
            }
        }
    })
}
fn respond(socket: &mut TcpStream, body: &str) {
    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
    socket.write_all(body.as_bytes()).unwrap();
}
fn full_response(text: &str) -> String {
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"role":"assistant","content":text},"finish_reason":"stop"}]})
    )
}
#[tokio::test]
async fn actual_post_once_and_long_reply_durable_after_reopen() {
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let transport = transport();
    let text = "真实合成回复🙂".repeat(1000);
    let body = full_response(&text);
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        respond(&mut socket, &body);
    });
    let result = {
        let owner = RuntimeOwner::new(&actor, &registry, &transport);
        let run = owner
            .admit(approved(&actor, &registry, &p, user, 2))
            .unwrap();
        assert_eq!(run.admission_revision(), 3);
        run.execute().await.unwrap()
    };
    task.join().unwrap();
    no_request(&listen);
    assert_eq!(result.receipt.revision, 4);
    assert_eq!(result.user_message, user);
    actor.shutdown().unwrap();
    let actor = CatalogActor::open(scratch.profile(), caps()).unwrap();
    let stored = actor
        .read_model_for_user(scope(), user, 4)
        .unwrap()
        .unwrap();
    assert_eq!(stored.run.phase, RunPhase::Closed);
    assert_eq!(
        stored.run.result_id.unwrap().get(),
        result.receipt.request_id.get()
    );
    let page = actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: 4,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(page.entries.len(), 2);
    assert_eq!(
        page.entries[1].id,
        result.receipt.request_id.get().to_string()
    );
    assert_eq!(page.entries[1].text, text);
    assert!(actor.read_model_context(scope(), user, 4).is_err());
    no_request(&listen);
    actor.shutdown().unwrap();
}

#[tokio::test]
async fn stale_or_foreign_registry_approval_does_not_admit_or_send() {
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let first = listener();
    let second = listener();
    let (original, p) = profile(&first);
    let (registry, q) = profile(&second);
    assert_eq!(p.version, q.version);
    assert_eq!(p.model, q.model);
    let transport = transport();
    let owner = RuntimeOwner::new(&actor, &registry, &transport);
    let wrong = approved(&actor, &original, &p, user, 2);
    assert!(
        matches!(owner.admit(wrong),Err(RuntimeError::Provider(error)) if error.delivery==Delivery::NotAttempted)
    );
    let mut wrong_hash = actor.read_model_context(scope(), user, 2).unwrap().sha256;
    wrong_hash[0] ^= 1;
    let wrong = ApprovedRun::confirmed_by_host(
        scope(),
        user,
        2,
        wrong_hash,
        q.version,
        registry.confirmed_approval(q.version, Operation::Dispatch),
    );
    assert!(matches!(
        owner.admit(wrong),
        Err(RuntimeError::BindingMismatch)
    ));
    let stale = approved(&actor, &registry, &q, user, 2);
    actor.select_workspace(2, Some(scope().workspace)).unwrap();
    assert!(matches!(owner.admit(stale), Err(RuntimeError::Store(_))));
    assert_eq!(actor.snapshot().unwrap().revision, 3);
    assert!(actor.snapshot().unwrap().runs.is_empty());
    no_request(&first);
    no_request(&second);
    actor.shutdown().unwrap();
}

#[tokio::test]
async fn dropped_admission_restart_remains_uncertain_no_second_post() {
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let transport = transport();
    {
        let owner = RuntimeOwner::new(&actor, &registry, &transport);
        let run = owner
            .admit(approved(&actor, &registry, &p, user, 2))
            .unwrap();
        assert_eq!(run.admission_revision(), 3);
        drop(run);
    }
    no_request(&listen);
    actor.shutdown().unwrap();
    let actor = CatalogActor::open(scratch.profile(), caps()).unwrap();
    let read = actor
        .read_model_for_user(scope(), user, 3)
        .unwrap()
        .unwrap();
    assert_eq!(read.run.phase, RunPhase::DispatchUncertain);
    let other = listener();
    let (fresh, q) = profile(&other);
    assert_eq!(p.version, q.version);
    let owner = RuntimeOwner::new(&actor, &fresh, &transport);
    assert!(matches!(
        owner.admit(approved(&actor, &fresh, &q, user, 3)),
        Err(RuntimeError::Store(_))
    ));
    assert_eq!(actor.snapshot().unwrap().revision, 3);
    no_request(&listen);
    no_request(&other);
    actor.shutdown().unwrap();
}

#[tokio::test]
async fn cancellation_before_execution_persists_latch_without_post() {
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let transport = transport();
    let owner = RuntimeOwner::new(&actor, &registry, &transport);
    let run = owner
        .admit(approved(&actor, &registry, &p, user, 2))
        .unwrap();
    let cancel = run.cancel_handle();
    let receipt = cancel.cancel(3).unwrap();
    assert_eq!(receipt.revision, 4);
    assert!(
        matches!(run.execute().await,Err(RuntimeError::Ended{reason:ModelEndReason::NotAttempted,receipt,provider:None}) if receipt.revision==5)
    );
    let read = actor
        .read_model_for_user(scope(), user, 5)
        .unwrap()
        .unwrap();
    assert!(read.run.cancel_requested);
    assert_eq!(read.run.phase, RunPhase::Closed);
    assert_eq!(read.termination, Some(ModelEndReason::NotAttempted));
    no_request(&listen);
    actor.shutdown().unwrap();
}

#[tokio::test]
async fn durable_cancel_by_another_actor_before_first_poll_ends_not_attempted() {
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let transport = transport();
    let owner = RuntimeOwner::new(&actor, &registry, &transport);
    let run = owner
        .admit(approved(&actor, &registry, &p, user, 2))
        .unwrap();
    // No CancelHandle, signal or provider poll: the exact durable latch
    // originates independently, while this unique ActiveRun is still Ready.
    let cancel = actor.cancel_model_admission(3, run.key()).unwrap();
    assert_eq!(cancel.revision, 4);
    assert!(matches!(
        run.execute().await,
        Err(RuntimeError::Ended {
            reason: ModelEndReason::NotAttempted,
            receipt,
            provider: None,
        }) if receipt.revision == 5
    ));
    let read = actor
        .read_model_for_user(scope(), user, 5)
        .unwrap()
        .unwrap();
    assert!(read.run.cancel_requested);
    assert_eq!(read.run.phase, RunPhase::Closed);
    assert_eq!(read.termination, Some(ModelEndReason::NotAttempted));
    assert!(read.run.result_id.is_none());
    no_request(&listen);
    actor.shutdown().unwrap();
}

#[tokio::test]
async fn cancellation_after_actual_post_preserves_remote_uncertainty() {
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let transport = transport();
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        seen_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    let owner = RuntimeOwner::new(&actor, &registry, &transport);
    let run = owner
        .admit(approved(&actor, &registry, &p, user, 2))
        .unwrap();
    let cancel = run.cancel_handle();
    let (out, receipt) = tokio::join!(run.execute(), async {
        seen_rx.await.unwrap();
        let receipt = cancel.cancel(3).unwrap();
        release_tx.send(()).unwrap();
        receipt
    });
    assert_eq!(receipt.revision, 4);
    assert!(
        matches!(out,Err(RuntimeError::Ended{reason:ModelEndReason::RemoteOutcomeUnknown,receipt,provider:Some(error)}) if receipt.revision==5 && error.delivery==Delivery::MayHaveReachedProvider)
    );
    task.join().unwrap();
    no_request(&listen);
    let stored = actor
        .read_model_for_user(scope(), user, 5)
        .unwrap()
        .unwrap();
    assert!(stored.run.cancel_requested);
    assert_eq!(stored.run.phase, RunPhase::Closed);
    assert_eq!(
        stored.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    assert!(stored.run.result_id.is_none());
    assert_eq!(
        actor
            .read_transcript(TranscriptRead {
                scope: scope(),
                expected_revision: 5,
                after_revision: 0,
                limit: 10
            })
            .unwrap()
            .entries
            .len(),
        1
    );
    actor.shutdown().unwrap();
}

#[tokio::test]
async fn incomplete_actual_stream_never_creates_reply_or_retries() {
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let transport = transport();
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        respond(
            &mut socket,
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"stop\"}]}\n\n",
        );
    });
    let owner = RuntimeOwner::new(&actor, &registry, &transport);
    let run = owner
        .admit(approved(&actor, &registry, &p, user, 2))
        .unwrap();
    assert!(
        matches!(run.execute().await,Err(RuntimeError::Ended{reason:ModelEndReason::RemoteOutcomeUnknown,receipt,provider:Some(error)}) if receipt.revision==4 && error.delivery==Delivery::MayHaveReachedProvider)
    );
    task.join().unwrap();
    no_request(&listen);
    assert_eq!(actor.snapshot().unwrap().revision, 4);
    let read = actor
        .read_model_for_user(scope(), user, 4)
        .unwrap()
        .unwrap();
    assert!(read.run.result_id.is_none());
    assert_eq!(read.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
    assert_eq!(read.run.phase, RunPhase::Closed);
    assert!(matches!(
        owner.admit(approved(&actor, &registry, &p, user, 4)),
        Err(RuntimeError::Store(_))
    ));
    no_request(&listen);
    actor.shutdown().unwrap();
}
