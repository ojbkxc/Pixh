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
    // Darwin/BSD can inherit the listener's nonblocking mode on accept.
    // This fixture reads synchronously with bounded socket timeouts: make
    // accepted streams explicitly blocking without changing the listener
    // used for the zero/one-connection assertions.
    socket.set_nonblocking(false).unwrap();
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
#[test]
fn synchronous_fixture_reads_delayed_post_from_inherited_nonblocking_stream() {
    let listen = listener();
    let (ready_tx, ready_rx) = mpsc::channel();
    let task = serve_once(&listen, move |mut socket| {
        // Force the Darwin/BSD accepted-stream condition on every target.
        socket.set_nonblocking(true).unwrap();
        let mut probe = [0u8; 1];
        assert!(
            matches!(socket.peek(&mut probe),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock)
        );
        ready_tx.send(()).unwrap();
        assert_eq!(read_post(&mut socket), fixed_request());
    });
    let mut client = TcpStream::connect(listen.local_addr().unwrap()).unwrap();
    client
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    // No complete request exists when the synchronous reader enters.
    // Fragment header/body across two actual writes so WouldBlock must
    // wait, not be mistaken for a fatal provider transport failure.
    thread::sleep(Duration::from_millis(50));
    let body = fixed_request().to_string();
    write!(
        client,
        "POST /v1/chat/completions HTTP/1.1\r\nContent-Length: {}\r\n",
        body.len()
    )
    .unwrap();
    thread::sleep(Duration::from_millis(25));
    write!(client, "\r\n{body}").unwrap();
    task.join().unwrap();
    no_request(&listen);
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

// The provider may stream optional hidden reasoning/usage alongside ordinary
// assistant text. Only the latter is admitted to the durable transcript.
#[tokio::test]
async fn reasoning_metadata_and_usage_preserve_multilingual_reply_once() {
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let transport = transport();
    let expected = "你好，世界！ مرحبا 🌍\nこんにちは";
    let chunks = [
        json!({"choices":[{"index":0,"delta":{"role":"assistant","content":null,
            "reasoning_content":"private synthetic reasoning"},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{"reasoning":"another hidden fragment",
            "content":"你好，世界！ "},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{"content":"مرحبا 🌍\nこんにちは",
            "reasoning_content":null},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":13,
            "total_tokens":20}}),
    ];
    let body = chunks
        .iter()
        .map(|chunk| format!("data: {chunk}\n\n"))
        .collect::<String>()
        + "data: [DONE]\n\n";
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        respond(&mut socket, &body);
    });
    let result = {
        let owner = RuntimeOwner::new(&actor, &registry, &transport);
        owner
            .admit(approved(&actor, &registry, &p, user, 2))
            .unwrap()
            .execute()
            .await
            .unwrap()
    };
    task.join().unwrap();
    no_request(&listen);
    assert_eq!(result.receipt.revision, 4);
    assert_eq!(result.user_message, user);
    actor.shutdown().unwrap();

    let actor = CatalogActor::open(scratch.profile(), caps()).unwrap();
    assert_eq!(actor.snapshot().unwrap().revision, 4);
    let stored = actor
        .read_model_for_user(scope(), user, 4)
        .unwrap()
        .unwrap();
    assert_eq!(stored.run.phase, RunPhase::Closed);
    assert_eq!(stored.termination, None);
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
    assert_eq!(page.entries[0].text, "fixed user question");
    assert_eq!(
        page.entries[1].id,
        result.receipt.request_id.get().to_string()
    );
    assert_eq!(page.entries[1].text, expected);
    assert!(actor.read_model_context(scope(), user, 4).is_err());
    no_request(&listen);
    actor.shutdown().unwrap();
}

#[tokio::test]
async fn refused_truncated_filtered_or_tool_reply_never_persists_partial_text() {
    use pixh_provider::registry::execution::{ExecutionErrorKind, ReplyError};
    let cases = [
        (
            json!({"index":0,"delta":{"refusal":"synthetic refusal"},"finish_reason":"stop"}),
            ReplyError::Refused,
        ),
        (
            json!({"index":0,"delta":{},"finish_reason":"length"}),
            ReplyError::Incomplete,
        ),
        (
            json!({"index":0,"delta":{},"finish_reason":"content_filter"}),
            ReplyError::Filtered,
        ),
        (
            json!({"index":0,"delta":{"tool_calls":[{"index":0,"id":"fixture-call",
                "type":"function","function":{"name":"fixture","arguments":"{}"}}]},
                "finish_reason":"tool_calls"}),
            ReplyError::UnsupportedContent,
        ),
    ];
    for (terminal, expected_error) in cases {
        let scratch = Scratch::new();
        let (actor, user) = initialize(&scratch);
        let listen = listener();
        let (registry, p) = profile(&listen);
        let transport = transport();
        let partial = json!({"choices":[{"index":0,"delta":{"role":"assistant",
            "content":"synthetic partial, never a durable reply"},"finish_reason":null}]});
        let body = format!(
            "data: {partial}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[terminal]})
        );
        let task = serve_once(&listen, move |mut socket| {
            assert_eq!(read_post(&mut socket), fixed_request());
            respond(&mut socket, &body);
        });
        {
            let owner = RuntimeOwner::new(&actor, &registry, &transport);
            let result = owner
                .admit(approved(&actor, &registry, &p, user, 2))
                .unwrap()
                .execute()
                .await;
            assert!(matches!(
                result,
                Err(RuntimeError::Ended {
                    reason: ModelEndReason::RemoteOutcomeUnknown,
                    receipt,
                    provider: Some(error),
                }) if receipt.revision == 4
                    && error.delivery == Delivery::MayHaveReachedProvider
                    && error.kind == ExecutionErrorKind::Reply(expected_error)
            ));
            task.join().unwrap();
            no_request(&listen);
            assert!(matches!(
                owner.admit(approved(&actor, &registry, &p, user, 4)),
                Err(RuntimeError::Store(_))
            ));
            no_request(&listen);
        }
        actor.shutdown().unwrap();

        let actor = CatalogActor::open(scratch.profile(), caps()).unwrap();
        assert_eq!(actor.snapshot().unwrap().revision, 4);
        let stored = actor
            .read_model_for_user(scope(), user, 4)
            .unwrap()
            .unwrap();
        assert_eq!(stored.run.phase, RunPhase::Closed);
        assert_eq!(
            stored.termination,
            Some(ModelEndReason::RemoteOutcomeUnknown)
        );
        assert!(stored.run.result_id.is_none());
        let page = actor
            .read_transcript(TranscriptRead {
                scope: scope(),
                expected_revision: 4,
                after_revision: 0,
                limit: 10,
            })
            .unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].id, user.get().to_string());
        assert_eq!(page.entries[0].text, "fixed user question");
        no_request(&listen);
        actor.shutdown().unwrap();
    }
}

#[cfg(feature = "native-worker")]
fn worker_timeouts() -> Timeouts {
    Timeouts {
        connect: Duration::from_secs(3),
        idle: Duration::from_secs(8),
        overall: Duration::from_secs(12),
    }
}

#[cfg(feature = "native-worker")]
#[test]
fn threaded_worker_actual_post_result_and_real_join_releases_profile() {
    use pixh_runtime::worker::{NativeRuntimeWorker, WorkerError};
    use std::sync::Arc;
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let actor = Arc::new(actor);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let full = "native worker synthetic 🙂".repeat(200);
    let body = full_response(&full);
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        respond(&mut socket, &body);
    });
    let worker = NativeRuntimeWorker::start(actor.clone(), registry, worker_timeouts()).unwrap();
    let handle = worker.handle();
    let profiles = handle.profiles().unwrap();
    assert_eq!(profiles, vec![p.clone()]);
    let context = actor.read_model_context(scope(), user, 2).unwrap();
    let approved = handle.confirmed_by_host(scope(), user, 2, context.sha256, p.version);
    let ticket = handle.start_run(approved).unwrap();
    assert_eq!(ticket.admission.revision, 3);
    let result = ticket.wait(Duration::from_secs(20)).unwrap();
    assert_eq!(result.receipt.revision, 4);
    task.join().unwrap();
    no_request(&listen);
    worker.shutdown().unwrap();
    assert!(matches!(handle.profiles(), Err(WorkerError::Closed)));
    assert_eq!(Arc::strong_count(&actor), 1);
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    let actor = CatalogActor::open(scratch.profile(), caps()).unwrap();
    let page = actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: 4,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(page.entries.len(), 2);
    assert_eq!(page.entries[1].text, full);
    assert_eq!(
        page.entries[1].id,
        result.receipt.request_id.get().to_string()
    );
    actor.shutdown().unwrap();
}

#[cfg(feature = "native-worker")]
#[test]
fn threaded_worker_busy_wrong_run_cancel_and_known_local_terminal() {
    use pixh_runtime::worker::{NativeRuntimeWorker, WorkerError};
    use std::sync::Arc;
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let actor = Arc::new(actor);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let (seen_tx, seen_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        seen_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(15)).unwrap();
    });
    let worker = NativeRuntimeWorker::start(actor.clone(), registry, worker_timeouts()).unwrap();
    let handle = worker.handle();
    let ctx = actor.read_model_context(scope(), user, 2).unwrap();
    let ticket = handle
        .start_run(handle.confirmed_by_host(scope(), user, 2, ctx.sha256, p.version))
        .unwrap();
    seen_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let ctx = actor.read_model_context(scope(), user, 3).unwrap();
    assert!(matches!(
        handle.start_run(handle.confirmed_by_host(scope(), user, 3, ctx.sha256, p.version)),
        Err(WorkerError::Busy)
    ));
    let key = ticket.admission.key;
    let foreign = pixh_core::RunKey {
        run: pixh_core::RunId::new(key.run.get() + 1).unwrap(),
        ..key
    };
    assert!(matches!(
        handle.cancel(foreign, 3),
        Err(WorkerError::Inactive)
    ));
    assert_eq!(actor.snapshot().unwrap().revision, 3);
    let cancel = handle.cancel(key, 3).unwrap();
    assert_eq!(cancel.revision, 4);
    release_tx.send(()).unwrap();
    assert!(
        matches!(ticket.wait(Duration::from_secs(20)),Err(WorkerError::Runtime(RuntimeError::Ended{reason:ModelEndReason::RemoteOutcomeUnknown,receipt,..})) if receipt.revision==5)
    );
    task.join().unwrap();
    no_request(&listen);
    let status = actor
        .read_model_for_user(scope(), user, 5)
        .unwrap()
        .unwrap();
    assert_eq!(status.run.phase, RunPhase::Closed);
    assert!(status.run.cancel_requested);
    assert!(status.run.result_id.is_none());
    assert_eq!(
        status.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    assert!(matches!(handle.cancel(key, 5), Err(WorkerError::Inactive)));
    worker.shutdown().unwrap();
    assert_eq!(Arc::strong_count(&actor), 1);
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
}

#[cfg(feature = "native-worker")]
#[test]
fn threaded_worker_shutdown_active_post_joins_before_profile_release() {
    use pixh_runtime::worker::{NativeRuntimeWorker, WorkerError};
    use std::sync::Arc;
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let actor = Arc::new(actor);
    let listen = listener();
    let (registry, p) = profile(&listen);
    let (seen_tx, seen_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        seen_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(20)).unwrap();
    });
    let worker = NativeRuntimeWorker::start(actor.clone(), registry, worker_timeouts()).unwrap();
    let handle = worker.handle();
    let ctx = actor.read_model_context(scope(), user, 2).unwrap();
    let ticket = handle
        .start_run(handle.confirmed_by_host(scope(), user, 2, ctx.sha256, p.version))
        .unwrap();
    seen_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(HostProfile::open(&scratch.0).is_err());
    worker.shutdown().unwrap();
    release_tx.send(()).unwrap();
    task.join().unwrap();
    assert!(
        matches!(ticket.wait(Duration::from_secs(5)),Err(WorkerError::Runtime(RuntimeError::Ended{reason:ModelEndReason::RemoteOutcomeUnknown,receipt,..})) if receipt.revision==5)
    );
    assert!(matches!(handle.profiles(), Err(WorkerError::Closed)));
    no_request(&listen);
    assert_eq!(Arc::strong_count(&actor), 1);
    let status = actor
        .read_model_for_user(scope(), user, 5)
        .unwrap()
        .unwrap();
    assert_eq!(
        status.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    assert!(status.run.result_id.is_none());
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    let actor = CatalogActor::open(scratch.profile(), caps()).unwrap();
    assert_eq!(
        actor
            .read_model_for_user(scope(), user, 5)
            .unwrap()
            .unwrap(),
        status
    );
    actor.shutdown().unwrap();
}

#[cfg(feature = "native-worker")]
#[test]
fn threaded_worker_default_runtime_refused_and_foreign_marker_never_admitted() {
    use pixh_runtime::worker::{NativeRuntimeWorker, WorkerError};
    use std::sync::Arc;
    let default_scratch = Scratch::new();
    let default = Arc::new(
        CatalogActor::open(default_scratch.profile(), HostCapabilities::default()).unwrap(),
    );
    let default_listener = listener();
    let (registry, _) = profile(&default_listener);
    assert!(matches!(
        NativeRuntimeWorker::start(default.clone(), registry, worker_timeouts()),
        Err(WorkerError::RuntimeDisabled)
    ));
    no_request(&default_listener);
    Arc::try_unwrap(default).ok().unwrap().shutdown().unwrap();

    let a = Scratch::new();
    let b = Scratch::new();
    let (actor_a, user_a) = initialize(&a);
    let (actor_b, user_b) = initialize(&b);
    assert_eq!(user_a, user_b);
    let actor_a = Arc::new(actor_a);
    let actor_b = Arc::new(actor_b);
    let listen_a = listener();
    let listen_b = listener();
    let (registry_a, p) = profile(&listen_a);
    let (registry_b, q) = profile(&listen_b);
    assert_eq!(p.version, q.version);
    let worker_a =
        NativeRuntimeWorker::start(actor_a.clone(), registry_a, worker_timeouts()).unwrap();
    let worker_b =
        NativeRuntimeWorker::start(actor_b.clone(), registry_b, worker_timeouts()).unwrap();
    let handle_a = worker_a.handle();
    let handle_b = worker_b.handle();
    let ctx = actor_a.read_model_context(scope(), user_a, 2).unwrap();
    let foreign = handle_a.confirmed_by_host(scope(), user_a, 2, ctx.sha256, p.version);
    assert!(matches!(
        handle_b.start_run(foreign),
        Err(WorkerError::WrongWorker)
    ));
    assert!(actor_b.snapshot().unwrap().runs.is_empty());
    assert_eq!(actor_b.snapshot().unwrap().revision, 2);
    no_request(&listen_a);
    no_request(&listen_b);
    worker_a.shutdown().unwrap();
    worker_b.shutdown().unwrap();
    Arc::try_unwrap(actor_a).ok().unwrap().shutdown().unwrap();
    Arc::try_unwrap(actor_b).ok().unwrap().shutdown().unwrap();
}

#[cfg(feature = "native-worker")]
#[test]
fn native_consent_preview_dismiss_stale_and_exact_single_post() {
    use pixh_runtime::worker::{NativeRuntimeWorker, WorkerError};
    use std::sync::Arc;
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let actor = Arc::new(actor);
    let mut revision = 2;
    if actor.snapshot().unwrap().selected_workspace_id.as_deref() != Some("1") {
        revision = actor
            .select_workspace(revision, Some(scope().workspace))
            .unwrap();
    }
    let listen = listener();
    let (registry, p) = profile(&listen);
    let worker = NativeRuntimeWorker::start(actor.clone(), registry, worker_timeouts()).unwrap();
    let handle = worker.handle();
    let prompt = handle
        .preview_consent(scope(), user, revision, p.version)
        .unwrap();
    let view = prompt.display();
    assert_eq!(view.scope, scope());
    assert_eq!(view.revision, revision);
    assert_eq!(view.user_message, user);
    assert_eq!(view.profile, p.version);
    assert_eq!(view.scheme, "http");
    assert_eq!(view.host, "127.0.0.1");
    assert_eq!(view.port, listen.local_addr().unwrap().port());
    assert_eq!(view.path, "/v1/chat/completions");
    assert_eq!(view.model, "fixture-model");
    assert_eq!(view.message_count, 1);
    assert_eq!(view.content_bytes, "fixed user question".len());
    assert_eq!(
        view.context_sha256,
        actor
            .read_model_context(scope(), user, revision)
            .unwrap()
            .sha256
    );
    assert_eq!(
        view.credential_status,
        pixh_provider::profile::CredentialStatus::Anonymous
    );
    assert_ne!(view.request_sha256, [0; 32]);
    assert!(matches!(
        handle.preview_consent(scope(), user, revision, p.version),
        Err(WorkerError::Busy)
    ));
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    no_request(&listen);
    handle.dismiss_consent(prompt).unwrap();
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    no_request(&listen);

    let stale = handle
        .preview_consent(scope(), user, revision, p.version)
        .unwrap();
    let next = actor
        .append_user_message_local(revision, scope(), "follow-up")
        .unwrap();
    revision = next.revision;
    assert!(matches!(
        handle.approve_consent_by_host(stale),
        Err(WorkerError::Runtime(_))
    ));
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    assert!(
        actor
            .read_model_for_user(scope(), user, revision)
            .unwrap()
            .is_none()
    );
    no_request(&listen);
    let prompt = handle
        .preview_consent(scope(), next.request_id, revision, p.version)
        .unwrap();
    let expected = json!({"model":"fixture-model","messages":[{"role":"user","content":"fixed user question"},{"role":"user","content":"follow-up"}],"stream":true,"n":1});
    assert_eq!(prompt.display().message_count, 2);
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), expected);
        respond(&mut socket, &full_response("approved exact reply"));
    });
    let ticket = handle.approve_consent_by_host(prompt).unwrap();
    assert_eq!(ticket.admission.revision, revision + 1);
    assert_eq!(
        ticket
            .wait(Duration::from_secs(20))
            .unwrap()
            .receipt
            .revision,
        revision + 2
    );
    task.join().unwrap();
    no_request(&listen);
    worker.shutdown().unwrap();
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    let actor = CatalogActor::open(scratch.profile(), caps()).unwrap();
    let page = actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: revision + 2,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(page.entries.len(), 3);
    assert_eq!(page.entries[2].text, "approved exact reply");
    actor.shutdown().unwrap();
}

#[cfg(feature = "native-worker")]
#[test]
fn native_consent_foreign_prompt_cannot_consume_matching_numeric_scope() {
    use pixh_runtime::worker::{NativeRuntimeWorker, WorkerError};
    use std::sync::Arc;
    let a = Scratch::new();
    let b = Scratch::new();
    let (actor_a, user_a) = initialize(&a);
    let (actor_b, user_b) = initialize(&b);
    let actor_a = Arc::new(actor_a);
    let actor_b = Arc::new(actor_b);
    let mut revision = 2;
    if actor_a.snapshot().unwrap().selected_workspace_id.as_deref() != Some("1") {
        revision = actor_a
            .select_workspace(2, Some(scope().workspace))
            .unwrap();
        assert_eq!(
            actor_b
                .select_workspace(2, Some(scope().workspace))
                .unwrap(),
            revision
        );
    }
    let listen_a = listener();
    let listen_b = listener();
    let (reg_a, p_a) = profile(&listen_a);
    let (reg_b, p_b) = profile(&listen_b);
    assert_eq!(p_a.version, p_b.version);
    let worker_a = NativeRuntimeWorker::start(actor_a.clone(), reg_a, worker_timeouts()).unwrap();
    let worker_b = NativeRuntimeWorker::start(actor_b.clone(), reg_b, worker_timeouts()).unwrap();
    let handle_a = worker_a.handle();
    let handle_b = worker_b.handle();
    let prompt_a = handle_a
        .preview_consent(scope(), user_a, revision, p_a.version)
        .unwrap();
    let prompt_b = handle_b
        .preview_consent(scope(), user_b, revision, p_b.version)
        .unwrap();
    assert!(matches!(
        handle_a.approve_consent_by_host(prompt_b),
        Err(WorkerError::WrongWorker)
    ));
    assert!(matches!(
        handle_a.preview_consent(scope(), user_a, revision, p_a.version),
        Err(WorkerError::Busy)
    ));
    handle_a.dismiss_consent(prompt_a).unwrap();
    assert_eq!(actor_a.snapshot().unwrap().revision, revision);
    assert_eq!(actor_b.snapshot().unwrap().revision, revision);
    no_request(&listen_a);
    no_request(&listen_b);
    worker_a.shutdown().unwrap();
    worker_b.shutdown().unwrap();
    Arc::try_unwrap(actor_a).ok().unwrap().shutdown().unwrap();
    Arc::try_unwrap(actor_b).ok().unwrap().shutdown().unwrap();
}

#[cfg(all(
    target_os = "linux",
    any(
        feature = "native-project-storage-ordinary-model",
        feature = "native-project-initial-product"
    )
))]
fn v7_scope() -> pixh_store::team_domain::Scope {
    pixh_store::team_domain::Scope {
        workspace: scope().workspace,
        epoch: scope().epoch,
    }
}
#[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
fn open_model_v7(app_root: &std::path::Path, revision: u64) -> CatalogActor {
    let profile = HostProfile::open(app_root).unwrap();
    assert!(profile.root().join("catalog-v2.sqlite3").is_file());
    assert!(
        profile
            .root()
            .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
            .is_file()
    );
    let p = CatalogActor::preview_compatible_v7_model_open(profile, v7_scope(), revision).unwrap();
    assert_eq!(p.view().kind, pixh_store::CompatibleV7OpenKind::Model);
    assert_eq!(p.view().revision, revision);
    CatalogActor::open_compatible_v7(p.approve_by_host()).unwrap()
}
#[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
fn migrate_fixture_v7(
    app_root: &std::path::Path,
    actor: CatalogActor,
    revision: u64,
) -> (CatalogActor, Vec<u8>) {
    let before = migrate_fixture_storage_v7(app_root, actor, revision);
    (open_model_v7(app_root, revision), before)
}
#[cfg(all(
    target_os = "linux",
    any(
        feature = "native-project-storage-ordinary-model",
        feature = "native-project-initial-product"
    )
))]
fn migrate_fixture_storage_v7(
    app_root: &std::path::Path,
    actor: CatalogActor,
    revision: u64,
) -> Vec<u8> {
    if !actor.team_catalog_setup_state().unwrap().team_enabled {
        actor.enable_team_catalog(revision).unwrap();
    }
    if !actor
        .team_execution_setup_state()
        .unwrap()
        .execution_enabled
    {
        actor.enable_team_execution(revision).unwrap();
    }
    actor.shutdown().unwrap();
    let profile = HostProfile::open(app_root).unwrap();
    let profile_root = profile.root().to_owned();
    let before = fs::read(profile_root.join("catalog-v2.sqlite3")).unwrap();
    let actor = CatalogActor::open(profile, HostCapabilities::default()).unwrap();
    let p = actor
        .preview_project_storage_migration(v7_scope(), revision)
        .unwrap();
    assert_eq!(
        actor
            .commit_project_storage_migration(p.approve_by_host())
            .unwrap()
            .schema_version,
        7
    );
    actor.shutdown().unwrap();
    assert_eq!(
        fs::read(profile_root.join("catalog-v5.pre-project-tool-product-backup.sqlite3")).unwrap(),
        before
    );
    before
}
#[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-team"))]
fn open_team_v7(app_root: &std::path::Path, revision: u64) -> CatalogActor {
    let profile = HostProfile::open(app_root).unwrap();
    assert!(profile.root().join("catalog-v2.sqlite3").is_file());
    assert!(
        profile
            .root()
            .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
            .is_file()
    );
    let preview =
        CatalogActor::preview_compatible_v7_team_open(profile, v7_scope(), revision).unwrap();
    assert_eq!(preview.view().kind, pixh_store::CompatibleV7OpenKind::Team);
    CatalogActor::open_compatible_v7(preview.approve_by_host()).unwrap()
}
#[cfg(all(feature = "native-worker", feature = "native-profile-activation"))]
#[test]
fn persisted_actor_activation_consent_and_exact_reply_without_second_lease() {
    persisted_actor_lifecycle(false);
}
#[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
#[test]
fn compatible_v7_model_actor_activation_consent_reply_cancel_and_reopen() {
    persisted_actor_lifecycle(true);
}
#[cfg(all(feature = "native-worker", feature = "native-profile-activation"))]
fn persisted_actor_lifecycle(v7: bool) {
    use pixh_provider::registry::ActivationCredential;
    use pixh_runtime::{
        profile_activation::{ActivationError, activate_current_profile_worker},
        worker::WorkerError,
    };
    use pixh_store::{ApprovedProviderMetadata, ProfileMode, ProfileState, StoreError};
    use std::sync::Arc;

    let scratch = Scratch::new();
    // This is the real ordinary v2 path, not the pre-admitted body fixture.
    // Native-only calls below stand for the isolated test harness's explicit
    // decisions. They do not claim an actual user-facing OS dialog.
    let owned_profile = scratch.profile();
    let profile_root = owned_profile.root().to_path_buf();
    let actor = Arc::new(CatalogActor::open(owned_profile, HostCapabilities::default()).unwrap());
    actor
        .create_workspace(0, scope().workspace, scope().epoch, "Fixture", 1)
        .unwrap();
    let user = actor
        .append_user_message_local(1, scope(), "fixed user question")
        .unwrap()
        .request_id;
    let mut revision = 2;
    if actor.snapshot().unwrap().selected_workspace_id.as_deref() != Some("1") {
        revision = actor
            .select_workspace(revision, Some(scope().workspace))
            .unwrap();
    }
    let (actor, compatible_preimage) = if v7 {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
        {
            let (compatible, before) =
                migrate_fixture_v7(&scratch.0, Arc::try_unwrap(actor).ok().unwrap(), revision);
            (Arc::new(compatible), Some(before))
        }
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-model")))]
        unreachable!("test-only feature")
    } else {
        (actor, None::<Vec<u8>>)
    };
    let listen = listener();
    let endpoint = format!(
        "http://{}/v1/chat/completions",
        listen.local_addr().unwrap()
    );
    let metadata = || {
        ApprovedProviderMetadata::confirmed_by_host(
            &endpoint,
            "fixture-model",
            ProfileMode::Anonymous,
        )
        .unwrap()
    };

    let setup = actor.model_runtime_setup_state().unwrap();
    assert_eq!(setup.revision, revision);
    assert_eq!(setup.body_storage, v7);
    assert!(!setup.runtime_enabled);
    assert!(matches!(
        actor.provider_snapshot(),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert!(matches!(
        actor.create_provider_profile(0, metadata()),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert!(matches!(
        actor.enable_model_runtime(revision - 1),
        Err(StoreError::RevisionConflict)
    ));
    let backup = profile_root.join(if v7 {
        "catalog-v5.pre-project-tool-product-backup.sqlite3"
    } else {
        "catalog-v2.pre-runtime-backup.sqlite3"
    });
    let v2_bytes = if let Some(before) = compatible_preimage {
        assert_eq!(fs::read(&backup).unwrap(), before);
        before
    } else {
        assert!(!backup.exists());
        fs::read(profile_root.join("catalog-v2.sqlite3")).unwrap()
    };
    assert_eq!(actor.model_runtime_setup_state().unwrap(), setup);
    no_request(&listen);

    let admitted = actor.enable_model_runtime(revision).unwrap();
    assert!(admitted.body_storage && admitted.runtime_enabled);
    assert_eq!(admitted.revision, revision);
    assert_eq!(fs::read(&backup).unwrap(), v2_bytes);
    assert!(actor.snapshot().unwrap().capabilities.runtime);
    assert!(HostProfile::open(&scratch.0).is_err());
    let old_user = actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: revision,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(old_user.entries.len(), 1);
    assert_eq!(old_user.entries[0].id, user.get().to_string());
    assert_eq!(old_user.entries[0].text, "fixed user question");
    no_request(&listen);

    let created = actor.create_provider_profile(0, metadata()).unwrap();
    assert_eq!(created.state, ProfileState::Disabled);
    assert!(matches!(
        activate_current_profile_worker(
            actor.clone(),
            created.catalog_revision,
            created.version,
            ActivationCredential::from_native_input(None),
            worker_timeouts()
        ),
        Err(ActivationError::Store(_))
    ));
    assert_eq!(
        actor.provider_snapshot().unwrap().revision,
        created.catalog_revision
    );
    let enabled = actor
        .set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )
        .unwrap();

    assert!(matches!(
        activate_current_profile_worker(
            actor.clone(),
            created.catalog_revision,
            enabled.version,
            ActivationCredential::from_native_input(None),
            worker_timeouts()
        ),
        Err(ActivationError::Store(StoreError::RevisionConflict))
    ));
    assert!(matches!(
        activate_current_profile_worker(
            actor.clone(),
            enabled.catalog_revision,
            enabled.version,
            ActivationCredential::from_native_input(None),
            Timeouts {
                connect: Duration::ZERO,
                ..worker_timeouts()
            }
        ),
        Err(ActivationError::Worker(WorkerError::InvalidTimeout))
    ));
    assert_eq!(
        actor.provider_snapshot().unwrap().revision,
        enabled.catalog_revision
    );
    no_request(&listen);
    let worker = activate_current_profile_worker(
        actor.clone(),
        enabled.catalog_revision,
        enabled.version,
        ActivationCredential::from_native_input(None),
        worker_timeouts(),
    )
    .unwrap();
    assert_eq!(worker.catalog_revision(), enabled.catalog_revision + 1);
    assert_eq!(worker.profile_version().id().get(), enabled.version.id);
    assert_eq!(
        worker.profile_version().revision(),
        enabled.version.revision + 1
    );
    assert_eq!(
        worker.summary().credential_status,
        pixh_provider::profile::CredentialStatus::Anonymous
    );
    assert_eq!(worker.summary().model.as_str(), "fixture-model");
    assert!(HostProfile::open(&scratch.0).is_err());
    let handle = worker.handle();
    let context = actor.read_model_context(scope(), user, revision).unwrap();
    let legacy = handle.confirmed_by_host(
        scope(),
        user,
        revision,
        context.sha256,
        worker.profile_version(),
    );
    assert!(matches!(
        handle.start_run(legacy),
        Err(WorkerError::ConsentInactive)
    ));
    let stale = handle
        .preview_consent(scope(), user, revision, worker.profile_version())
        .unwrap();
    assert_eq!(stale.display().model, "fixture-model");
    // A real metadata CAS while a prompt is open must invalidate it even
    // though transcript revision and profile's numeric version are unchanged.
    let other = actor
        .create_provider_profile(worker.catalog_revision(), metadata())
        .unwrap();
    assert!(matches!(
        handle.approve_consent_by_host(stale),
        Err(WorkerError::Store(_))
    ));
    assert!(matches!(
        handle.preview_consent(scope(), user, revision, worker.profile_version()),
        Err(WorkerError::Store(_))
    ));
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    assert!(
        actor
            .read_model_for_user(scope(), user, revision)
            .unwrap()
            .is_none()
    );
    no_request(&listen);
    let current = pixh_store::ProviderVersion {
        id: worker.profile_version().id().get(),
        revision: worker.profile_version().revision(),
    };
    worker.shutdown().unwrap();
    assert!(matches!(handle.profiles(), Err(WorkerError::Closed)));

    // Fresh explicit approval advances a generation on the original actor.
    let worker = activate_current_profile_worker(
        actor.clone(),
        other.catalog_revision,
        current,
        ActivationCredential::from_native_input(None),
        worker_timeouts(),
    )
    .unwrap();
    assert_eq!(worker.profile_version().revision(), current.revision + 1);
    let handle = worker.handle();
    let prompt = handle
        .preview_consent(scope(), user, revision, worker.profile_version())
        .unwrap();
    assert_eq!(prompt.display().scheme, "http");
    assert_eq!(prompt.display().host, "127.0.0.1");
    assert_eq!(prompt.display().port, listen.local_addr().unwrap().port());
    assert_eq!(prompt.display().path, "/v1/chat/completions");
    no_request(&listen);
    // Dismiss a real pending worker prompt before any HTTP effect or run.
    handle.dismiss_consent(prompt).unwrap();
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    assert!(
        actor
            .read_model_for_user(scope(), user, revision)
            .unwrap()
            .is_none()
    );
    no_request(&listen);
    let prompt = handle
        .preview_consent(scope(), user, revision, worker.profile_version())
        .unwrap();
    let task = serve_once(&listen, |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        let body = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"configured "},"finish_reason":null}]}),
            json!({"choices":[{"index":0,"delta":{"content":"exact reply 🙂"},"finish_reason":"stop"}]})
        );
        // Multiple actual TCP writes, including split UTF-8/SSE bytes; the
        // receiver may of course coalesce network reads.
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
        for part in body.as_bytes().chunks(7) {
            socket.write_all(part).unwrap();
        }
    });
    let ticket = handle.approve_consent_by_host(prompt).unwrap();
    let key = ticket.admission.key;
    let completed = ticket.wait(Duration::from_secs(20)).unwrap();
    assert_eq!(completed.key, key);
    assert_eq!(completed.receipt.revision, revision + 2);
    task.join().unwrap();
    no_request(&listen);
    let status = actor
        .read_model_for_user(scope(), user, revision + 2)
        .unwrap()
        .unwrap();
    assert_eq!(
        status.binding.selection.profile_id,
        worker.profile_version().id().get()
    );
    assert_eq!(
        status.binding.selection.profile_revision,
        worker.profile_version().revision()
    );
    assert_eq!(status.run.phase, RunPhase::Closed);
    assert!(status.run.result_id.is_some());
    let first_page = actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: revision + 2,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(first_page.entries.len(), 2);
    assert_eq!(
        first_page.entries[1].id,
        completed.receipt.request_id.get().to_string()
    );
    assert_eq!(
        first_page.entries[1].reply_to.as_deref(),
        Some(first_page.entries[0].id.as_str())
    );
    assert_eq!(first_page.entries[1].text, "configured exact reply 🙂");

    let follow = actor
        .append_user_message_local(revision + 2, scope(), "cancel this question")
        .unwrap();
    let prompt = handle
        .preview_consent(
            scope(),
            follow.request_id,
            follow.revision,
            worker.profile_version(),
        )
        .unwrap();
    assert_eq!(prompt.display().message_count, 3);
    let (seen_tx, seen_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(
            read_post(&mut socket),
            json!({"model":"fixture-model","messages":[
            {"role":"user","content":"fixed user question"},
            {"role":"assistant","content":"configured exact reply 🙂"},
            {"role":"user","content":"cancel this question"}
        ],"stream":true,"n":1})
        );
        // Keep this exact request outstanding until actual native cancellation.
        seen_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    let ticket = handle.approve_consent_by_host(prompt).unwrap();
    let admission = ticket.admission;
    assert_eq!(admission.revision, follow.revision + 1);
    seen_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let cancel = handle.cancel(admission.key, admission.revision).unwrap();
    assert_eq!(cancel.revision, admission.revision + 1);
    release_tx.send(()).unwrap();
    let final_revision = cancel.revision + 1;
    assert!(matches!(
        ticket.wait(Duration::from_secs(20)),
        Err(WorkerError::Runtime(RuntimeError::Ended {
            reason: ModelEndReason::RemoteOutcomeUnknown, receipt, ..
        })) if receipt.revision == final_revision
    ));
    task.join().unwrap();
    no_request(&listen);
    let canceled = actor
        .read_model_for_user(scope(), follow.request_id, final_revision)
        .unwrap()
        .unwrap();
    assert!(canceled.run.cancel_requested);
    assert_eq!(canceled.run.phase, RunPhase::Closed);
    assert_eq!(
        canceled.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    assert!(canceled.run.result_id.is_none());
    let persisted_catalog = actor.provider_snapshot().unwrap();
    worker.shutdown().unwrap();
    assert!(matches!(handle.profiles(), Err(WorkerError::Closed)));
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();

    // A subsequent ordinary startup reads the same body journal but does not
    // silently regrant runtime or create/activate a provider worker.
    let reopened = if v7 {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
        {
            open_model_v7(&scratch.0, final_revision)
        }
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-model")))]
        unreachable!("test-only feature")
    } else {
        CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap()
    };
    let setup = reopened.model_runtime_setup_state().unwrap();
    assert_eq!(setup.revision, final_revision);
    assert!(setup.body_storage && !setup.runtime_enabled);
    assert!(matches!(
        reopened.provider_snapshot(),
        Err(StoreError::CapabilitiesDisabled)
    ));
    no_request(&listen);
    let page = reopened
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: final_revision,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(page.entries.len(), 3);
    assert_eq!(page.entries[..2], first_page.entries[..]);
    assert_eq!(page.entries[2].id, follow.request_id.get().to_string());
    assert_eq!(page.entries[2].text, "cancel this question");
    assert!(page.entries[2].reply_to.is_none());
    assert_eq!(
        reopened
            .read_model_for_user(scope(), follow.request_id, final_revision)
            .unwrap()
            .unwrap(),
        canceled
    );
    let admitted = reopened.enable_model_runtime(final_revision).unwrap();
    assert!(admitted.runtime_enabled && admitted.body_storage);
    assert_eq!(reopened.provider_snapshot().unwrap(), persisted_catalog);
    assert_eq!(fs::read(&backup).unwrap(), v2_bytes);
    // Anonymous test fixture never received any key; no implicit activation
    // or replay is allowed. Explicit runtime grant alone performs no HTTP.
    no_request(&listen);
    reopened.shutdown().unwrap();
}

#[cfg(all(feature = "native-worker", feature = "native-profile-activation"))]
const PRIOR_CRASH_ROOT: &str = "PIXH_RUNTIME_PRIOR_CRASH_ROOT";
#[cfg(all(feature = "native-worker", feature = "native-profile-activation"))]
const PRIOR_CRASH_PARENT: &str = "PIXH_RUNTIME_PRIOR_CRASH_PARENT";
#[cfg(all(feature = "native-worker", feature = "native-profile-activation"))]
const PRIOR_CRASH_MARKER: &str = "prior-model-runtime-fixture";

#[cfg(all(feature = "native-worker", feature = "native-profile-activation"))]
#[test]
fn prior_session_crash_child_fixture_only() {
    use pixh_core::Intent;
    use pixh_store::ModelSelection;
    // The ordinary test invocation does no work. Only the parent test's
    // exclusive temporary fixture is admitted to this deliberate exit path.
    let Some(root) = std::env::var_os(PRIOR_CRASH_ROOT).map(PathBuf::from) else {
        return;
    };
    let parent: u32 = std::env::var(PRIOR_CRASH_PARENT).unwrap().parse().unwrap();
    assert!(parent > 0);
    assert_eq!(
        root.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert_eq!(root.canonicalize().unwrap(), root);
    let name = root.file_name().unwrap().to_str().unwrap();
    let prefix = format!("pixh-runtime-fixture-{parent}-");
    assert!(
        name.strip_prefix(&prefix)
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
    );
    let marker = root.join(PRIOR_CRASH_MARKER);
    assert!(fs::symlink_metadata(&marker).unwrap().file_type().is_file());
    let marker_bytes = fs::read(&marker).unwrap();
    #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
    let v7 = marker_bytes == b"owned synthetic prior-runtime v7 fixture";
    #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-model")))]
    let v7 = false;
    assert!(v7 || marker_bytes == b"owned synthetic prior-runtime fixture");
    let actor = if v7 {
        CatalogActor::open(
            HostProfile::open(&root).unwrap(),
            HostCapabilities::default(),
        )
        .unwrap()
    } else {
        CatalogActor::open_with_body_storage(HostProfile::open(&root).unwrap(), caps()).unwrap()
    };
    actor
        .create_workspace(0, scope().workspace, scope().epoch, "Prior fixture", 1)
        .unwrap();
    assert_eq!(
        actor.select_workspace(1, Some(scope().workspace)).unwrap(),
        2
    );
    let user = if v7 {
        actor
            .append_user_message_local(2, scope(), "prior question")
            .unwrap()
    } else {
        actor
            .append_user_message_body_local(2, scope(), "prior question")
            .unwrap()
    };
    assert_eq!(user.revision, 3);
    let actor = if v7 {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
        {
            let (actor, _) = migrate_fixture_v7(&root, actor, user.revision);
            actor.enable_model_runtime(user.revision).unwrap();
            actor
        }
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-model")))]
        unreachable!("test-only feature")
    } else {
        actor
    };
    let selection = ModelSelection {
        profile_id: 17,
        profile_revision: 3,
        model: "fixture-model".to_owned(),
        context_sha256: actor
            .read_model_context(scope(), user.request_id, user.revision)
            .unwrap()
            .sha256,
    };
    let admission = actor
        .admit_model_run(user.revision, scope(), user.request_id, selection)
        .unwrap();
    assert_eq!(admission.revision, 4);
    assert!(matches!(admission.intent, Some(Intent::Launch { .. })));
    // Real process exits with SQLite admission durable and no local owner
    // reconstructed. The next process must still classify remote outcome as
    // unknown; this fixture's local knowledge is not transferable authority.
    std::process::exit(79);
}

#[cfg(all(feature = "native-worker", feature = "native-profile-activation"))]
#[test]
fn prior_session_recovery_never_replays_and_new_user_gets_exact_reply() {
    prior_session_recovery(false);
}
#[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
#[test]
fn compatible_v7_prior_session_recovery_never_replays_and_new_user_gets_exact_reply() {
    prior_session_recovery(true);
}
#[cfg(all(feature = "native-worker", feature = "native-profile-activation"))]
fn prior_session_recovery(v7: bool) {
    use pixh_provider::registry::ActivationCredential;
    use pixh_runtime::profile_activation::activate_current_profile_worker;
    use pixh_store::{
        ApprovedProviderMetadata, Disposition, ProfileMode, ProfileState, StoreError,
    };
    use std::{process::Command, sync::Arc};

    let scratch = Scratch::new();
    fs::write(
        scratch.0.join(PRIOR_CRASH_MARKER),
        if v7 {
            b"owned synthetic prior-runtime v7 fixture".as_slice()
        } else {
            b"owned synthetic prior-runtime fixture".as_slice()
        },
    )
    .unwrap();
    let listen = listener();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.env_clear();
    // Required executable/system/temp resolution only, no inherited provider
    // credential or model execution environment.
    for key in ["PATH", "SystemRoot", "SYSTEMROOT", "TEMP", "TMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command
        .arg("--exact")
        .arg("prior_session_crash_child_fixture_only")
        .env(PRIOR_CRASH_ROOT, &scratch.0)
        .env(PRIOR_CRASH_PARENT, std::process::id().to_string())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("prior crash fixture did not exit");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(79));
    no_request(&listen);
    let backup = if v7 {
        let profile = scratch.profile();
        Some(
            fs::read(
                profile
                    .root()
                    .join("catalog-v5.pre-project-tool-product-backup.sqlite3"),
            )
            .unwrap(),
        )
    } else {
        None
    };
    #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
    if v7 {
        // Local-only C4a cannot claim authority over this prior fenced model.
        assert!(
            CatalogActor::preview_compatible_v7_open(scratch.profile(), v7_scope(), 4).is_err()
        );
    }

    // A real new exclusive lease begins runtime-disabled.
    let actor = Arc::new(if v7 {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
        {
            open_model_v7(&scratch.0, 4)
        }
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-model")))]
        unreachable!("test-only feature")
    } else {
        CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap()
    });
    let setup = actor.model_runtime_setup_state().unwrap();
    assert_eq!(setup.revision, 4);
    assert!(setup.body_storage && !setup.runtime_enabled);
    let candidates = actor.prior_model_recovery_candidates(scope(), 4).unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].revision, 4);
    let key = candidates[0].key;
    let user = candidates[0].user_message;
    let prior = actor
        .read_model_for_user(scope(), user, 4)
        .unwrap()
        .unwrap();
    assert_eq!(prior.run.phase, RunPhase::DispatchUncertain);
    assert!(prior.termination.is_none() && prior.run.result_id.is_none());
    assert_eq!(candidates[0].profile_id, 17);
    assert_eq!(candidates[0].profile_revision, 3);
    assert_eq!(actor.snapshot().unwrap().revision, 4); // candidate read was read-only
    assert!(matches!(
        actor.enable_model_runtime(4),
        Err(StoreError::Unavailable)
    ));

    // The actual captured user is no longer the tail; never target the
    // subsequent local note, stale revision or another workspace/run.
    let later = actor
        .append_user_message_body_local(4, scope(), "later local note")
        .unwrap();
    let snapshot = actor
        .prior_model_recovery_candidates(scope(), later.revision)
        .unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].key, key);
    assert_eq!(snapshot[0].user_message, user);
    assert_eq!(snapshot[0].revision, later.revision);
    assert!(matches!(
        actor.reconcile_prior_model(scope(), 4, key.run, user),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        actor.reconcile_prior_model(scope(), later.revision, key.run, later.request_id),
        Err(StoreError::RequestConflict)
    ));
    let before = actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: later.revision,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    let closed = actor
        .reconcile_prior_model(scope(), later.revision, key.run, user)
        .unwrap();
    assert_eq!(closed.disposition, Disposition::Committed);
    assert!(closed.intent.is_none());
    assert_eq!(closed.revision, later.revision + 1);
    let recovered = actor
        .read_model_for_user(scope(), user, closed.revision)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.binding, prior.binding);
    assert_eq!(recovered.run.key, key);
    assert_eq!(recovered.run.fence, prior.run.fence);
    assert_eq!(recovered.run.phase, RunPhase::Closed);
    assert_eq!(
        recovered.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    assert!(recovered.run.result_id.is_none());
    assert_eq!(
        actor
            .read_transcript(TranscriptRead {
                scope: scope(),
                expected_revision: closed.revision,
                after_revision: 0,
                limit: 10
            })
            .unwrap()
            .entries,
        before.entries
    );
    assert!(
        actor
            .prior_model_recovery_candidates(scope(), closed.revision)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        actor.reconcile_prior_model(scope(), closed.revision, key.run, user),
        Err(StoreError::InvalidInput)
    ));
    assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
    no_request(&listen);

    // Only a fresh explicit grant and exact new persistent profile activation
    // may dispatch. Historical identity cannot be reused or reconstructed.
    let enabled = actor.enable_model_runtime(closed.revision).unwrap();
    assert!(enabled.runtime_enabled && enabled.body_storage);
    assert_eq!(enabled.revision, closed.revision);
    let metadata = ApprovedProviderMetadata::confirmed_by_host(
        &format!(
            "http://{}/v1/chat/completions",
            listen.local_addr().unwrap()
        ),
        "fixture-model",
        ProfileMode::Anonymous,
    )
    .unwrap();
    let created = actor.create_provider_profile(0, metadata).unwrap();
    assert!(created.version.id > prior.binding.selection.profile_id);
    let provider = actor
        .set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )
        .unwrap();
    let worker = activate_current_profile_worker(
        actor.clone(),
        provider.catalog_revision,
        provider.version,
        ActivationCredential::from_native_input(None),
        worker_timeouts(),
    )
    .unwrap();
    let handle = worker.handle();
    assert!(
        handle
            .preview_consent(scope(), user, closed.revision, worker.profile_version())
            .is_err()
    );
    assert!(
        actor
            .read_model_for_user(scope(), later.request_id, closed.revision)
            .unwrap()
            .is_none()
    );
    no_request(&listen);

    let new_user = actor
        .append_user_message_body_local(closed.revision, scope(), "new deliberate question")
        .unwrap();
    let prompt = handle
        .preview_consent(
            scope(),
            new_user.request_id,
            new_user.revision,
            worker.profile_version(),
        )
        .unwrap();
    assert_eq!(prompt.display().message_count, 3);
    let task = serve_once(&listen, |mut socket| {
        assert_eq!(
            read_post(&mut socket),
            json!({
                "model":"fixture-model", "messages":[
                    {"role":"user","content":"prior question"},
                    {"role":"user","content":"later local note"},
                    {"role":"user","content":"new deliberate question"}
                ], "stream":true, "n":1
            })
        );
        respond(&mut socket, &full_response("fresh deliberate reply"));
    });
    let ticket = handle.approve_consent_by_host(prompt).unwrap();
    assert_ne!(ticket.admission.key, key);
    assert_eq!(ticket.admission.user_message, new_user.request_id);
    let result = ticket.wait(Duration::from_secs(20)).unwrap();
    assert_eq!(result.receipt.revision, new_user.revision + 2);
    assert_eq!(result.user_message, new_user.request_id);
    task.join().unwrap();
    no_request(&listen);
    let final_revision = result.receipt.revision;
    assert_eq!(
        actor
            .read_model_for_user(scope(), user, final_revision)
            .unwrap()
            .unwrap()
            .termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    worker.shutdown().unwrap();
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();

    let reopened = if v7 {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-model"))]
        {
            open_model_v7(&scratch.0, final_revision)
        }
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-model")))]
        unreachable!("test-only feature")
    } else {
        CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap()
    };
    assert!(
        !reopened
            .model_runtime_setup_state()
            .unwrap()
            .runtime_enabled
    );
    assert!(
        reopened
            .prior_model_recovery_candidates(scope(), final_revision)
            .unwrap()
            .is_empty()
    );
    let page = reopened
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: final_revision,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(page.entries.len(), 4);
    assert_eq!(
        page.entries[3].reply_to.as_deref(),
        Some(new_user.request_id.get().to_string().as_str())
    );
    assert_eq!(page.entries[3].text, "fresh deliberate reply");
    no_request(&listen);
    reopened.shutdown().unwrap();
    if let Some(before) = backup {
        let profile = scratch.profile();
        assert_eq!(
            fs::read(
                profile
                    .root()
                    .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
            )
            .unwrap(),
            before
        );
    }
}

#[cfg(feature = "native-team-execution-rehearsal")]
fn team_fixture_setup(
    scratch: &Scratch,
) -> (
    CatalogActor,
    pixh_store::team_domain::Scope,
    pixh_store::team_domain::TaskId,
    pixh_store::team_domain::TaskId,
    u64,
) {
    use pixh_store::{
        TeamAction,
        team_domain::{Command as T, MemberKind, Scope, TaskKind},
    };
    let scope = Scope {
        workspace: scope().workspace,
        epoch: scope().epoch,
    };
    let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
    actor
        .create_workspace(0, scope.workspace, scope.epoch, "Private team fixture", 2)
        .unwrap();
    actor.select_workspace(1, Some(scope.workspace)).unwrap();
    actor.enable_team_catalog(2).unwrap();
    let member = actor
        .mutate_team(
            scope,
            2,
            TeamAction::CreateMember {
                kind: MemberKind::AgentSeat,
                name: "Fixture seat".into(),
                role_label: "Reviewer".into(),
            },
        )
        .unwrap()
        .snapshot
        .members[0]
        .id;
    let first = actor
        .mutate_team(
            scope,
            3,
            TeamAction::CreateTask {
                kind: TaskKind::PlannedExecution,
                title: "First synthetic task".into(),
                description: "Local fixture".into(),
                dependencies: vec![],
            },
        )
        .unwrap()
        .snapshot
        .tasks[0]
        .task
        .clone();
    let tasks = actor
        .mutate_team(
            scope,
            4,
            TeamAction::CreateTask {
                kind: TaskKind::PlannedExecution,
                title: "Dependent synthetic task".into(),
                description: "Local fixture".into(),
                dependencies: vec![first.id],
            },
        )
        .unwrap()
        .snapshot
        .tasks;
    let second = tasks
        .iter()
        .find(|r| r.task.id != first.id)
        .unwrap()
        .task
        .clone();
    actor
        .mutate_team(
            scope,
            5,
            TeamAction::Change(T::Assign {
                task: first.id,
                expected_assignment_revision: first.assignment_revision,
                member: Some(member),
            }),
        )
        .unwrap();
    actor
        .mutate_team(
            scope,
            6,
            TeamAction::Change(T::Assign {
                task: second.id,
                expected_assignment_revision: second.assignment_revision,
                member: Some(member),
            }),
        )
        .unwrap();
    (actor, scope, first.id, second.id, 7)
}

#[cfg(feature = "native-team-execution-rehearsal")]
fn team_fixture(
    scratch: &Scratch,
) -> (
    CatalogActor,
    pixh_store::team_domain::Scope,
    pixh_store::team_domain::TaskId,
    pixh_store::team_domain::TaskId,
    u64,
) {
    let fixture = team_fixture_setup(scratch);
    fixture.0.enable_team_queue_fixture(fixture.4).unwrap();
    fixture
}

#[cfg(feature = "native-team-execution-rehearsal")]
#[tokio::test(flavor = "current_thread")]
async fn actual_private_team_request_persists_result_and_review_unlocks_dependency() {
    use pixh_core::Review;
    use pixh_provider::transport::Cancellation;
    use pixh_runtime::team_rehearsal::{execute_confirmed_fixture, prepare_fixture};
    use pixh_store::{TeamFencedTarget, TeamSettlement};
    let scratch = Scratch::new();
    let (actor, scope, first, second, rev) = team_fixture(&scratch);
    let listen = listener();
    let (registry, profile) = profile(&listen);
    assert!(prepare_fixture(&actor, &registry, scope, second, rev, profile.version).is_err());
    no_request(&listen);
    let draft = prepare_fixture(&actor, &registry, scope, first, rev, profile.version).unwrap();
    assert_eq!(draft.queued_revision(), rev + 1);
    let queued = actor
        .team_execution_read_fixture(scope, rev + 1, first)
        .unwrap()
        .unwrap();
    assert_eq!(queued.run.phase, RunPhase::Queued);
    assert!(queued.run.fence.is_none());
    no_request(&listen);
    let task = serve_once(&listen, move |mut socket| {
        let request = read_post(&mut socket);
        assert_eq!(request["model"], "fixture-model");
        assert_eq!(request["stream"], true);
        assert_eq!(request["n"], 1);
        let message = request["messages"][0]["content"].as_str().unwrap();
        let context: Value = serde_json::from_str(message).unwrap();
        assert_eq!(context["taskTitle"], "First synthetic task");
        assert_eq!(context["dependencies"], json!([]));
        respond(&mut socket, &full_response("Actual synthetic team result"));
    });
    let done = execute_confirmed_fixture(&transport(), &Cancellation::new(), draft)
        .await
        .unwrap();
    task.join().unwrap();
    no_request(&listen);
    assert_eq!(done.run.phase, RunPhase::Closed);
    assert_eq!(done.run.review, Review::Unreviewed);
    assert!(done.termination.is_none());
    let result = done.result.as_ref().unwrap();
    assert_eq!(result.body, "Actual synthetic team result");
    assert_eq!(done.run.result_id, Some(result.id));
    assert!(
        prepare_fixture(
            &actor,
            &registry,
            scope,
            second,
            done.revision,
            profile.version
        )
        .is_err()
    );
    no_request(&listen);
    let reviewed = actor
        .team_settle_fixture(
            done.revision,
            TeamSettlement::Review {
                target: TeamFencedTarget::from_binding(&done.binding, done.run.fence.unwrap()),
                result: result.id,
                accept: true,
            },
        )
        .unwrap();
    assert!(reviewed.intent.is_none());
    let accepted = actor
        .team_execution_read_fixture(scope, reviewed.revision, first)
        .unwrap()
        .unwrap();
    assert!(matches!(accepted.run.review, Review::Accepted(_)));
    assert_eq!(
        accepted.result.as_ref().unwrap().body,
        "Actual synthetic team result"
    );
    let second_draft = prepare_fixture(
        &actor,
        &registry,
        scope,
        second,
        reviewed.revision,
        profile.version,
    )
    .unwrap();
    let second_rev = second_draft.queued_revision();
    let second_key = second_draft.binding().key;
    drop(second_draft);
    no_request(&listen);
    let canceled = actor
        .team_queue_cancel_fixture(second_rev, second_key)
        .unwrap();
    assert!(canceled.intent.is_none());
    actor.shutdown().unwrap();
    let reopened = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
    let readback = reopened
        .team_execution_read_fixture(scope, canceled.revision, first)
        .unwrap()
        .unwrap();
    assert_eq!(readback.result, accepted.result);
    assert_eq!(readback.run.review, accepted.run.review);
    assert!(!reopened.team_catalog_setup_state().unwrap().team_enabled);
    no_request(&listen);
    reopened.shutdown().unwrap();
}

#[cfg(feature = "native-team-execution-rehearsal")]
#[tokio::test(flavor = "current_thread")]
async fn actual_private_team_incomplete_response_is_unknown_no_dependency_or_retry() {
    use pixh_provider::transport::Cancellation;
    use pixh_runtime::team_rehearsal::{execute_confirmed_fixture, prepare_fixture};
    let scratch = Scratch::new();
    let (actor, scope, first, second, rev) = team_fixture(&scratch);
    let listen = listener();
    let (registry, profile) = profile(&listen);
    let draft = prepare_fixture(&actor, &registry, scope, first, rev, profile.version).unwrap();
    no_request(&listen);
    let task = serve_once(&listen, move |mut socket| {
        let request = read_post(&mut socket);
        assert_eq!(request["model"], "fixture-model");
        respond(
            &mut socket,
            &format!(
                "data: {}\n\n",
                json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"partial"}}]})
            ),
        );
    });
    let ended = execute_confirmed_fixture(&transport(), &Cancellation::new(), draft)
        .await
        .unwrap();
    task.join().unwrap();
    assert_eq!(ended.run.phase, RunPhase::Closed);
    assert_eq!(
        ended.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    assert!(ended.result.is_none() && ended.run.result_id.is_none());
    assert!(
        prepare_fixture(
            &actor,
            &registry,
            scope,
            second,
            ended.revision,
            profile.version
        )
        .is_err()
    );
    assert!(
        prepare_fixture(
            &actor,
            &registry,
            scope,
            first,
            ended.revision,
            profile.version
        )
        .is_err()
    );
    no_request(&listen);
    actor.shutdown().unwrap();
    let reopened = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
    let status = reopened
        .team_execution_read_fixture(scope, ended.revision, first)
        .unwrap()
        .unwrap();
    assert_eq!(status, ended);
    no_request(&listen);
    reopened.shutdown().unwrap();
}

// Actual product-owned registry/actor/worker path, literal loopback only.
// This is a trusted synthetic decision seam, not evidence of an OS modal.
#[cfg(feature = "native-team-execution-product")]
#[test]
fn product_team_worker_dispatches_once_from_bound_active_seat() {
    product_team_worker_lifecycle(false);
}
#[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-team"))]
#[test]
fn compatible_v7_team_product_worker_result_review_dependency_cancel_reopen() {
    product_team_worker_lifecycle(true);
}
#[cfg(feature = "native-team-execution-product")]
fn product_team_worker_lifecycle(v7: bool) {
    use pixh_provider::registry::ActivationCredential;
    use pixh_runtime::{
        profile_activation::activate_current_profile_worker, team_product::TeamConsentRequest,
    };
    use pixh_store::{
        ApprovedProviderMetadata, ProfileMode, ProfileState, ProviderVersion,
        TeamMemberProfileRequest,
    };
    use std::sync::Arc;
    let scratch = Scratch::new();
    let (actor, scope, task, dependent, revision) = team_fixture_setup(&scratch);
    let (actor, predecessor): (CatalogActor, Option<Vec<u8>>) = if v7 {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-team"))]
        {
            let before = migrate_fixture_storage_v7(&scratch.0, actor, revision);
            let actor = open_team_v7(&scratch.0, revision);
            let setup = actor.team_execution_setup_state().unwrap();
            assert!(
                setup.execution_storage
                    && !setup.team_enabled
                    && !setup.execution_enabled
                    && !setup.runtime_enabled
            );
            assert!(actor.enable_team_execution(revision).is_err());
            assert!(actor.provider_snapshot().is_err());
            actor.enable_team_catalog(revision).unwrap();
            (actor, Some(before))
        }
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-team")))]
        unreachable!("test-only feature")
    } else {
        (actor, None::<Vec<u8>>)
    };
    let actor = Arc::new(actor);
    actor.enable_team_execution(revision).unwrap();
    actor.enable_model_runtime(revision).unwrap();
    let listen = listener();
    let created = actor
        .create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_by_host(
                &format!(
                    "http://{}/v1/chat/completions",
                    listen.local_addr().unwrap()
                ),
                "fixture-model",
                ProfileMode::Anonymous,
            )
            .unwrap(),
        )
        .unwrap();
    let enabled = actor
        .set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )
        .unwrap();
    let worker = activate_current_profile_worker(
        actor.clone(),
        enabled.catalog_revision,
        enabled.version,
        ActivationCredential::from_native_input(None),
        worker_timeouts(),
    )
    .unwrap();
    let version = worker.profile_version();
    let team = actor.read_team(scope, revision).unwrap();
    let member = &team.members[0];
    let preview = actor
        .preview_team_member_profile(TeamMemberProfileRequest {
            scope,
            expected_revision: revision,
            member: member.id,
            member_revision: member.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: worker.catalog_revision(),
            profile: ProviderVersion {
                id: version.id().get(),
                revision: version.revision(),
            },
        })
        .unwrap();
    let (binding_receipt, binding) = actor.bind_team_member_profile(preview).unwrap();
    let request = TeamConsentRequest {
        scope,
        task,
        expected_revision: binding_receipt.revision,
        binding_revision: binding.binding_revision,
    };
    let handle = worker.handle();
    assert!(
        handle
            .preview_team_consent(TeamConsentRequest {
                task: dependent,
                ..request
            })
            .is_err()
    );
    let mut wrong = request;
    wrong.binding_revision -= 1;
    assert!(handle.preview_team_consent(wrong).is_err());
    let prompt = handle.preview_team_consent(request).unwrap();
    assert_eq!(prompt.display().task_title, "First synthetic task");
    assert_eq!(prompt.display().model, "fixture-model");
    assert_eq!(prompt.display().host, "127.0.0.1");
    assert_eq!(prompt.display().profile, version);
    assert!(handle.preview_team_consent(request).is_err());
    no_request(&listen);
    handle.dismiss_team_consent(prompt).unwrap();
    assert!(actor.snapshot().unwrap().runs.is_empty());
    no_request(&listen);
    let prompt = handle.preview_team_consent(request).unwrap();
    let task_server = serve_once(&listen, move |mut socket| {
        let request = read_post(&mut socket);
        assert_eq!(request["model"], "fixture-model");
        let context: Value =
            serde_json::from_str(request["messages"][0]["content"].as_str().unwrap()).unwrap();
        assert_eq!(context["taskTitle"], "First synthetic task");
        assert_eq!(context["taskDescription"], "Local fixture");
        assert_eq!(context["dependencies"], json!([]));
        respond(
            &mut socket,
            &full_response("actual team worker fixture result"),
        );
    });
    let ticket = handle.approve_team_consent_by_host(prompt).unwrap();
    assert_eq!(ticket.task, task);
    assert_eq!(ticket.revision, binding_receipt.revision + 2);
    let result = ticket.wait(Duration::from_secs(15)).unwrap();
    task_server.join().unwrap();
    assert_eq!(result.run.phase, RunPhase::Closed);
    let body = result.result.as_ref().unwrap();
    assert_eq!(body.body, "actual team worker fixture result");
    assert!(
        handle
            .preview_team_consent(TeamConsentRequest {
                task: dependent,
                expected_revision: result.revision,
                ..request
            })
            .is_err()
    );
    no_request(&listen);
    let reviewed = actor
        .review_team_execution(scope, result.revision, task, body.id, true)
        .unwrap();
    let accepted = actor
        .read_team_execution(scope, reviewed.revision, task)
        .unwrap()
        .unwrap();
    assert!(matches!(
        accepted.run.review,
        pixh_core::Review::Accepted(_)
    ));
    let before = actor.read_team(scope, reviewed.revision).unwrap();
    let bound_task = &before
        .tasks
        .iter()
        .find(|r| r.task.id == task)
        .unwrap()
        .task;
    assert!(
        actor
            .mutate_team(
                scope,
                reviewed.revision,
                pixh_store::TeamAction::Change(pixh_store::team_domain::Command::EditTask {
                    task,
                    expected_task_revision: bound_task.modified_revision,
                    title: "Cannot alter prior result input".into(),
                    description: "".into()
                })
            )
            .is_err()
    );
    let next = actor
        .mutate_team(
            scope,
            reviewed.revision,
            pixh_store::TeamAction::CreateTask {
                kind: pixh_store::team_domain::TaskKind::PlannedExecution,
                title: "New task after result".into(),
                description: "Depends on accepted result".into(),
                dependencies: vec![task],
            },
        )
        .unwrap();
    let fresh = next
        .snapshot
        .tasks
        .iter()
        .find(|row| row.task.title == "New task after result")
        .unwrap();
    let assigned = actor
        .mutate_team(
            scope,
            next.receipt.revision,
            pixh_store::TeamAction::Change(pixh_store::team_domain::Command::Assign {
                task: fresh.task.id,
                expected_assignment_revision: fresh.task.assignment_revision,
                member: Some(member.id),
            }),
        )
        .unwrap();
    let prompt = handle
        .preview_team_consent(TeamConsentRequest {
            scope,
            task: fresh.task.id,
            expected_revision: assigned.receipt.revision,
            binding_revision: binding.binding_revision,
        })
        .unwrap();
    assert_eq!(prompt.display().dependency_count, 1);
    handle.dismiss_team_consent(prompt).unwrap();
    assert!(result.termination.is_none());
    assert!(handle.preview_team_consent(request).is_err()); // stale + no replay
    assert!(
        handle
            .preview_team_consent(TeamConsentRequest {
                expected_revision: assigned.receipt.revision,
                ..request
            })
            .is_err()
    ); // fresh revision still cannot replay a retained task
    no_request(&listen);
    let cancellation = if v7 {
        let prompt = handle
            .preview_team_consent(TeamConsentRequest {
                scope,
                task: dependent,
                expected_revision: assigned.receipt.revision,
                binding_revision: binding.binding_revision,
            })
            .unwrap();
        assert_eq!(prompt.display().dependency_count, 1);
        let (seen_tx, seen_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let task_server = serve_once(&listen, move |mut socket| {
            let request = read_post(&mut socket);
            let context: Value =
                serde_json::from_str(request["messages"][0]["content"].as_str().unwrap()).unwrap();
            assert_eq!(context["taskTitle"], "Dependent synthetic task");
            assert_eq!(context["dependencies"].as_array().unwrap().len(), 1);
            assert_eq!(
                context["dependencies"][0]["acceptedResult"],
                "actual team worker fixture result"
            );
            seen_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        let ticket = handle.approve_team_consent_by_host(prompt).unwrap();
        seen_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let cancel = handle.cancel(ticket.key, ticket.revision).unwrap();
        release_tx.send(()).unwrap();
        let ended = ticket.wait(Duration::from_secs(20)).unwrap();
        task_server.join().unwrap();
        assert_eq!(ended.revision, cancel.revision + 1);
        assert_eq!(ended.run.phase, RunPhase::Closed);
        assert!(
            ended.run.cancel_requested && ended.result.is_none() && ended.run.result_id.is_none()
        );
        assert_eq!(
            ended.termination,
            Some(ModelEndReason::RemoteOutcomeUnknown)
        );
        assert!(
            handle
                .preview_team_consent(TeamConsentRequest {
                    task: dependent,
                    expected_revision: ended.revision,
                    ..request
                })
                .is_err()
        );
        no_request(&listen);
        Some(ended)
    } else {
        None
    };
    worker.shutdown().unwrap();
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    if let Some(ended) = cancellation {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-team"))]
        let reopened = open_team_v7(&scratch.0, ended.revision);
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-team")))]
        let reopened = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let setup = reopened.team_execution_setup_state().unwrap();
        assert!(!setup.team_enabled && !setup.execution_enabled && !setup.runtime_enabled);
        assert_eq!(
            reopened
                .read_team_execution(scope, ended.revision, dependent)
                .unwrap()
                .unwrap(),
            ended
        );
        let retained = reopened
            .read_team_execution(scope, ended.revision, task)
            .unwrap()
            .unwrap();
        assert_eq!(retained.result, accepted.result);
        assert_eq!(retained.run.review, accepted.run.review);
        assert!(
            reopened
                .prior_team_candidates(scope, ended.revision)
                .unwrap()
                .is_empty()
        );
        assert!(reopened.provider_snapshot().is_err());
        reopened.shutdown().unwrap();
        let profile = scratch.profile();
        assert_eq!(
            fs::read(
                profile
                    .root()
                    .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
            )
            .unwrap(),
            predecessor.unwrap()
        );
        no_request(&listen);
    }
}

#[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-team"))]
#[test]
fn compatible_v7_team_prior_dropped_arm_reopens_unknown_without_replay() {
    use pixh_core::Intent;
    use pixh_provider::registry::{ActivationCredential, ProfileId, ProfileVersion};
    use pixh_store::{
        ApprovedProviderMetadata, ModelSelection, ProfileMode, ProfileState,
        TeamMemberProfileRequest,
    };
    let scratch = Scratch::new();
    let (actor, scope, task, _, revision) = team_fixture_setup(&scratch);
    let before = migrate_fixture_storage_v7(&scratch.0, actor, revision);
    let actor = open_team_v7(&scratch.0, revision);
    actor.enable_team_catalog(revision).unwrap();
    actor.enable_team_execution(revision).unwrap();
    actor.enable_model_runtime(revision).unwrap();
    let listen = listener();
    let endpoint = format!(
        "http://{}/v1/chat/completions",
        listen.local_addr().unwrap()
    );
    let created = actor
        .create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_by_host(
                &endpoint,
                "fixture-model",
                ProfileMode::Anonymous,
            )
            .unwrap(),
        )
        .unwrap();
    let enabled = actor
        .set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )
        .unwrap();
    let version = ProfileVersion::new(
        ProfileId::from_raw(enabled.version.id).unwrap(),
        enabled.version.revision + 1,
    )
    .unwrap();
    // Native persistence-boundary fixture: one actual immutable provider
    // preparation, explicitly confirmed by this synthetic host only.
    // Never poll transport; discard the returned Launch to reproduce a
    // durable arm whose local ownership did not survive the lease.
    let registry = ProviderRegistry::from_persisted_activation(
        version,
        ApprovedProfile::confirmed_by_host(
            Endpoint::loopback_http(&endpoint).unwrap(),
            ModelId::new("fixture-model").unwrap(),
            AuthenticationMode::Anonymous,
        ),
        ActivationCredential::from_native_input(None),
    )
    .unwrap();
    let active = actor
        .activate_provider_profile(enabled.catalog_revision, enabled.version)
        .unwrap();
    assert_eq!(active.version.id, version.id().get());
    assert_eq!(active.version.revision, version.revision());
    assert_eq!(
        actor
            .enabled_provider_metadata(active.catalog_revision, active.version)
            .unwrap()
            .destination(),
        endpoint
    );
    let team = actor.read_team(scope, revision).unwrap();
    let member = &team.members[0];
    let preview = actor
        .preview_team_member_profile(TeamMemberProfileRequest {
            scope,
            expected_revision: revision,
            member: member.id,
            member_revision: member.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: active.catalog_revision,
            profile: active.version,
        })
        .unwrap();
    let (bound, configured) = actor.bind_team_member_profile(preview).unwrap();
    let rev = bound.revision;
    let snapshot = actor.read_team(scope, rev).unwrap();
    let context = pixh_store::team_request_context(&snapshot, scope, task, rev, |id| {
        actor.read_team_execution(scope, rev, id)
    })
    .unwrap();
    let request = json!({"model":"fixture-model","stream":true,"n":1,"messages":[{"role":"user","content":context.text}]});
    let challenge = registry
        .dispatch_consent_challenge(
            version,
            context.digest,
            ModelId::new("fixture-model").unwrap(),
            request,
        )
        .unwrap();
    let view = registry.dispatch_consent_view(&challenge).unwrap();
    assert_eq!(view.host(), "127.0.0.1");
    let prepared = registry.confirm_dispatch_by_host(challenge).unwrap();
    let selection = ModelSelection {
        profile_id: active.version.id,
        profile_revision: active.version.revision,
        model: "fixture-model".into(),
        context_sha256: prepared.context_sha256(),
    };
    let request_sha256 = prepared.request_sha256();
    let (receipt, armed) = actor
        .admit_team_execution(
            rev,
            context.task.clone(),
            configured.clone(),
            selection.clone(),
            request_sha256,
        )
        .unwrap();
    assert!(matches!(receipt.intent,Some(Intent::Launch { key,.. }) if key==armed.binding.key));
    assert_eq!(armed.run.phase, RunPhase::DispatchUncertain);
    drop(prepared);
    drop(registry);
    actor.shutdown().unwrap();
    no_request(&listen);
    assert!(
        CatalogActor::preview_compatible_v7_model_open(scratch.profile(), scope, receipt.revision)
            .is_err()
    );
    let actor = open_team_v7(&scratch.0, receipt.revision);
    let candidates = actor
        .prior_team_candidates(scope, receipt.revision)
        .unwrap();
    assert_eq!(candidates, vec![armed.clone()]);
    assert!(actor.enable_model_runtime(receipt.revision).is_err());
    assert!(actor.enable_team_catalog(receipt.revision).is_err());
    assert!(
        actor
            .reconcile_prior_team(scope, receipt.revision - 1, task, armed.binding.key)
            .is_err()
    );
    let mut foreign = armed.binding.key;
    foreign.run = pixh_core::RunId::new(foreign.run.get() + 1).unwrap();
    assert!(
        actor
            .reconcile_prior_team(scope, receipt.revision, task, foreign)
            .is_err()
    );
    let closed = actor
        .reconcile_prior_team(scope, receipt.revision, task, armed.binding.key)
        .unwrap();
    assert!(closed.intent.is_none());
    assert_eq!(closed.revision, receipt.revision + 1);
    let state = actor
        .read_team_execution(scope, closed.revision, task)
        .unwrap()
        .unwrap();
    assert_eq!(state.binding, armed.binding);
    assert_eq!(state.run.fence, armed.run.fence);
    assert_eq!(state.run.phase, RunPhase::Closed);
    assert_eq!(
        state.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    assert!(state.result.is_none() && state.run.result_id.is_none());
    assert!(
        actor
            .prior_team_candidates(scope, closed.revision)
            .unwrap()
            .is_empty()
    );
    assert!(
        actor
            .reconcile_prior_team(scope, closed.revision, task, armed.binding.key)
            .is_err()
    );
    assert!(actor.provider_snapshot().is_err());
    actor.enable_team_catalog(closed.revision).unwrap();
    actor.enable_team_execution(closed.revision).unwrap();
    actor.enable_model_runtime(closed.revision).unwrap();
    assert!(
        actor
            .admit_team_execution(
                closed.revision,
                context.task,
                configured,
                selection,
                request_sha256
            )
            .is_err()
    );
    assert_eq!(actor.snapshot().unwrap().revision, closed.revision);
    no_request(&listen);
    actor.shutdown().unwrap();
    let profile = scratch.profile();
    assert_eq!(
        fs::read(
            profile
                .root()
                .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
        )
        .unwrap(),
        before
    );
    drop(profile);
    let reopened = open_team_v7(&scratch.0, closed.revision);
    assert_eq!(
        reopened
            .read_team_execution(scope, closed.revision, task)
            .unwrap()
            .unwrap(),
        state
    );
    assert!(
        reopened
            .prior_team_candidates(scope, closed.revision)
            .unwrap()
            .is_empty()
    );
    reopened.shutdown().unwrap();
    no_request(&listen);
}

#[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
#[test]
fn project_initial_setup_activates_exact_native_worker_without_ordinary_dispatch() {
    use pixh_provider::registry::{ActivationCredential, ProfileSetupTransport};
    use pixh_runtime::{
        profile_activation::activate_current_profile_worker_for_transport_with_purge,
        team_product::TeamConsentRequest,
    };
    use pixh_store::{
        ApprovedProviderMetadata, ProfileMode, ProfileState, ProviderVersion,
        TeamMemberProfileRequest, purge::PurgeSettings,
    };
    use std::sync::{Arc, RwLock};
    let scratch = Scratch::new();
    let (actor, team_scope, task, _, revision) = team_fixture_setup(&scratch);
    let user = actor
        .append_user_message_body_local(revision, scope(), "historical synthetic user question")
        .unwrap();
    let revision = user.revision;
    let backup = migrate_fixture_storage_v7(&scratch.0, actor, revision);
    let preview =
        CatalogActor::preview_project_initial_v7_open(scratch.profile(), team_scope, revision)
            .unwrap();
    assert_eq!(
        preview.view().kind,
        pixh_store::CompatibleV7OpenKind::ProjectInitial
    );
    let actor = Arc::new(CatalogActor::open_project_initial_v7(preview.approve_by_host()).unwrap());
    let dormant = actor
        .project_initial_product_mode_readback(team_scope, revision)
        .unwrap();
    assert!(!dormant.runtime_enabled && !dormant.team_enabled && !dormant.execution_enabled);
    assert!(actor.enable_model_runtime(revision).is_err());
    assert!(actor.enable_team_execution(revision).is_err());
    assert!(actor.provider_snapshot().is_err());
    actor.enable_team_catalog(revision).unwrap();
    assert!(actor.enable_model_runtime(revision).is_err());
    actor.enable_team_execution(revision).unwrap();
    assert!(actor.provider_snapshot().is_err());
    actor.enable_model_runtime(revision).unwrap();
    let listen = listener();
    let endpoint = format!(
        "http://{}/v1/chat/completions",
        listen.local_addr().unwrap()
    );
    let created = actor
        .create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_by_host(
                &endpoint,
                "fixture-model",
                ProfileMode::Anonymous,
            )
            .unwrap(),
        )
        .unwrap();
    let enabled = actor
        .set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )
        .unwrap();
    let purge = Arc::new(RwLock::new(PurgeSettings::default()));
    // Same fixed loopback metadata cannot be activated as public HTTPS.
    assert!(
        activate_current_profile_worker_for_transport_with_purge(
            actor.clone(),
            enabled.catalog_revision,
            enabled.version,
            ActivationCredential::from_native_input(None),
            worker_timeouts(),
            purge.clone(),
            ProfileSetupTransport::PublicHttps
        )
        .is_err()
    );
    assert_eq!(
        actor.provider_snapshot().unwrap().revision,
        enabled.catalog_revision
    );
    no_request(&listen);
    let worker = activate_current_profile_worker_for_transport_with_purge(
        actor.clone(),
        enabled.catalog_revision,
        enabled.version,
        ActivationCredential::from_native_input(None),
        worker_timeouts(),
        purge,
        ProfileSetupTransport::LocalLoopbackAnonymous,
    )
    .unwrap();
    assert_eq!(
        worker.setup_transport(),
        Some(ProfileSetupTransport::LocalLoopbackAnonymous)
    );
    let version = worker.profile_version();
    let handle = worker.handle();
    assert_eq!(handle.profiles().unwrap()[0].version, version);
    assert!(HostProfile::open(&scratch.0).is_err());
    let team = actor.read_team(team_scope, revision).unwrap();
    let member = &team.members[0];
    let preview = actor
        .preview_team_member_profile(TeamMemberProfileRequest {
            scope: team_scope,
            expected_revision: revision,
            member: member.id,
            member_revision: member.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: worker.catalog_revision(),
            profile: ProviderVersion {
                id: version.id().get(),
                revision: version.revision(),
            },
        })
        .unwrap();
    let (bound, binding) = actor.bind_team_member_profile(preview).unwrap();
    let revision = bound.revision;
    let ready = actor
        .project_initial_product_mode_readback(team_scope, revision)
        .unwrap();
    assert!(
        ready.team_enabled
            && ready.execution_enabled
            && ready.runtime_enabled
            && ready.initial_mode_open
    );
    assert!(!ready.local_admission_enabled);
    assert_eq!(
        actor.team_member_profiles(team_scope, revision).unwrap(),
        vec![binding.clone()]
    );
    // Even a genuine persisted worker + real synthetic affirmative
    // ordinary consent cannot produce a generic model/team Launch here.
    // An actual read-only preview is insufficient: explicit ordinary
    // approval fails at the dedicated actor gate, not a fake provider error.
    let prompt = handle
        .preview_consent(scope(), user.request_id, revision, version)
        .unwrap();
    assert!(matches!(
        handle.approve_consent_by_host(prompt),
        Err(pixh_runtime::worker::WorkerError::Runtime(
            RuntimeError::Store(pixh_store::StoreError::CapabilitiesDisabled)
        ))
    ));
    no_request(&listen);
    let prompt = handle
        .preview_team_consent(TeamConsentRequest {
            scope: team_scope,
            task,
            expected_revision: revision,
            binding_revision: binding.binding_revision,
        })
        .unwrap();
    assert!(matches!(
        handle.approve_team_consent_by_host(prompt),
        Err(pixh_runtime::worker::WorkerError::Runtime(
            RuntimeError::Store(pixh_store::StoreError::CapabilitiesDisabled)
        ))
    ));
    no_request(&listen);
    assert!(actor.snapshot().unwrap().runs.is_empty());
    assert_eq!(
        actor
            .project_initial_product_mode_readback(team_scope, revision)
            .unwrap(),
        ready
    );
    worker.shutdown().unwrap();
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    let profile = scratch.profile();
    assert_eq!(
        fs::read(
            profile
                .root()
                .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
        )
        .unwrap(),
        backup
    );
    let reopened = CatalogActor::open_project_initial_v7(
        CatalogActor::preview_project_initial_v7_open(profile, team_scope, revision)
            .unwrap()
            .approve_by_host(),
    )
    .unwrap();
    let ready = reopened
        .project_initial_product_mode_readback(team_scope, revision)
        .unwrap();
    assert!(!ready.runtime_enabled && !ready.team_enabled && !ready.execution_enabled);
    assert!(reopened.snapshot().unwrap().runs.is_empty());
    assert!(reopened.provider_snapshot().is_err());
    reopened.shutdown().unwrap();
    no_request(&listen);
}

#[cfg(feature = "native-worker")]
#[test]
fn ticket_streams_only_visible_text_before_durable_completion() {
    ticket_preview_fixture(true);
}

#[cfg(feature = "native-worker")]
#[test]
fn ticket_discards_incomplete_preview_without_persisting_or_replay() {
    ticket_preview_fixture(false);
}

#[cfg(feature = "native-worker")]
fn ticket_preview_fixture(complete: bool) {
    use pixh_runtime::worker::{NativeRuntimeWorker, WorkerError};
    use std::sync::Arc;
    let scratch = Scratch::new();
    let (actor, user) = initialize(&scratch);
    let actor = Arc::new(actor);
    let listen = listener();
    let (registry, profile) = profile(&listen);
    let (go, resume) = mpsc::sync_channel(1);
    let task = serve_once(&listen, move |mut socket| {
        assert_eq!(read_post(&mut socket), fixed_request());
        let head = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"你好\",\"reasoning_content\":\"private\"}}]}\n\n";
        let tail = full_response("，世界");
        let tail = if complete {
            tail.as_str()
        } else {
            tail.strip_suffix("data: [DONE]\n\n").unwrap()
        };
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{head}", head.len()+tail.len()).unwrap();
        socket.flush().unwrap();
        resume.recv_timeout(Duration::from_secs(10)).unwrap();
        socket.write_all(tail.as_bytes()).unwrap();
    });
    let worker = NativeRuntimeWorker::start(actor.clone(), registry, worker_timeouts()).unwrap();
    let handle = worker.handle();
    let context = actor.read_model_context(scope(), user, 2).unwrap();
    let ticket = handle
        .start_run(handle.confirmed_by_host(scope(), user, 2, context.sha256, profile.version))
        .unwrap();
    let start = Instant::now();
    while ticket.preview().is_none() && start.elapsed() < Duration::from_secs(4) {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(ticket.preview().as_deref(), Some("你好"));
    assert_eq!(actor.snapshot().unwrap().revision, 3);
    let before = actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: 3,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(before.entries.len(), 1);
    assert_eq!(before.entries[0].text, "fixed user question");
    go.send(()).unwrap();
    let start = Instant::now();
    while ticket.preview().is_some() && start.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        ticket.preview().is_none(),
        "terminal preview must be cleared"
    );
    let outcome = ticket.wait(Duration::from_secs(10));
    if complete {
        outcome.unwrap();
    } else {
        assert!(matches!(
            outcome,
            Err(WorkerError::Runtime(RuntimeError::Ended {
                reason: ModelEndReason::RemoteOutcomeUnknown,
                ..
            }))
        ));
    }
    let page = actor
        .read_transcript(TranscriptRead {
            scope: scope(),
            expected_revision: 4,
            after_revision: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(page.entries.len(), if complete { 2 } else { 1 });
    if complete {
        assert_eq!(page.entries[1].text, "你好，世界");
    } else {
        let stored = actor
            .read_model_for_user(scope(), user, 4)
            .unwrap()
            .unwrap();
        assert_eq!(stored.run.phase, RunPhase::Closed);
        assert_eq!(
            stored.termination,
            Some(ModelEndReason::RemoteOutcomeUnknown)
        );
        assert!(stored.run.result_id.is_none());
    }
    worker.shutdown().unwrap();
    task.join().unwrap();
    no_request(&listen);
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
}

#[cfg(feature = "native-model-discovery")]
#[test]
fn native_models_probe_uses_persisted_worker_and_one_exact_reviewed_get() {
    use pixh_provider::{
        models::ModelsProbeResult,
        registry::{ActivationCredential, ProfileSetupTransport},
    };
    use pixh_runtime::{
        profile_activation::activate_current_profile_worker_for_transport_with_purge,
        worker::{ModelsProbeRequest, WorkerError},
    };
    use pixh_store::{ApprovedProviderMetadata, ProfileMode, ProfileState, purge::PurgeSettings};
    use std::sync::{Arc, RwLock};

    let scratch = Scratch::new();
    let actor =
        Arc::new(CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap());
    actor.enable_model_runtime(0).unwrap();
    let listen = listener();
    let chat = format!(
        "http://{}/v1/chat/completions",
        listen.local_addr().unwrap()
    );
    let endpoint = format!("http://{}/explicit/models", listen.local_addr().unwrap());
    let created = actor
        .create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_by_host(
                &chat,
                "fixture-model",
                ProfileMode::Anonymous,
            )
            .unwrap(),
        )
        .unwrap();
    let enabled = actor
        .set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )
        .unwrap();
    let worker = activate_current_profile_worker_for_transport_with_purge(
        actor.clone(),
        enabled.catalog_revision,
        enabled.version,
        ActivationCredential::from_native_input(None),
        worker_timeouts(),
        Arc::new(RwLock::new(PurgeSettings::default())),
        ProfileSetupTransport::LocalLoopbackAnonymous,
    )
    .unwrap();
    let handle = worker.handle();
    let catalog_revision = worker.catalog_revision();
    let profile = worker.profile_version();
    let before = actor.snapshot().unwrap();
    let before_catalog = actor.provider_snapshot().unwrap();
    let request = || ModelsProbeRequest {
        catalog_revision,
        profile,
        destination: endpoint.clone(),
    };
    let stale = ModelsProbeRequest {
        catalog_revision: catalog_revision - 1,
        ..request()
    };
    assert!(matches!(
        handle.preview_models_probe(stale),
        Err(WorkerError::ConsentInactive)
    ));
    let different_origin = ModelsProbeRequest {
        destination: "https://example.invalid/models".into(),
        ..request()
    };
    assert!(handle.preview_models_probe(different_origin).is_err());
    let denied = handle.preview_models_probe(request()).unwrap();
    assert_eq!(denied.display().profile_destination, chat);
    assert_eq!(denied.display().probe_destination, endpoint);
    assert_eq!(denied.display().catalog_revision, catalog_revision);
    assert_eq!(denied.display().profile, profile);
    assert!(matches!(
        handle.preview_models_probe(request()),
        Err(WorkerError::Busy)
    ));
    handle.dismiss_models_probe(denied).unwrap();
    no_request(&listen);
    assert_eq!(actor.snapshot().unwrap(), before);
    assert_eq!(actor.provider_snapshot().unwrap(), before_catalog);

    let server_listener = listen.try_clone().unwrap();
    let approved = handle.preview_models_probe(request()).unwrap();
    no_request(&listen);
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match server_listener.accept() {
                Ok((s, _)) => break s,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("fixture accept: {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            stream.read_exact(&mut b).unwrap();
            bytes.push(b[0]);
            assert!(bytes.len() < 8192);
        }
        let header = String::from_utf8(bytes).unwrap();
        assert!(header.starts_with("GET /explicit/models HTTP/1.1\r\n"));
        assert!(!header.to_ascii_lowercase().contains("authorization:"));
        let body =
            r#"{"data":[{"id":"fixture-model"},{"id":"fixture-model"},{"id":"second-model"}]}"#;
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    let result = handle.approve_models_probe_by_host(approved).unwrap();
    let ModelsProbeResult::Listed(ids) = result else {
        panic!("expected list");
    };
    assert_eq!(
        ids.iter().map(ModelId::as_str).collect::<Vec<_>>(),
        ["fixture-model", "second-model"]
    );
    server.join().unwrap();
    no_request(&listen);
    assert_eq!(actor.snapshot().unwrap(), before);
    assert_eq!(actor.provider_snapshot().unwrap(), before_catalog);

    // Independent durable profile change after preview invalidates the
    // exact worker generation before any second wire request.
    let stale = handle.preview_models_probe(request()).unwrap();
    actor
        .set_provider_profile_state(
            catalog_revision,
            pixh_store::ProviderVersion {
                id: profile.id().get(),
                revision: profile.revision(),
            },
            ProfileState::Disabled,
        )
        .unwrap();
    assert!(handle.approve_models_probe_by_host(stale).is_err());
    worker.shutdown().unwrap();
    no_request(&listen);
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
}

#[cfg(feature = "native-model-discovery")]
#[test]
fn native_models_probe_refuses_credentialed_profiles_before_prompt() {
    use pixh_provider::registry::{ActivationCredential, ProfileSetupTransport};
    use pixh_runtime::{
        profile_activation::activate_current_profile_worker_for_transport_with_purge,
        worker::{ModelsProbeRequest, WorkerError},
    };
    use pixh_store::{ApprovedProviderMetadata, ProfileMode, ProfileState, purge::PurgeSettings};
    use std::sync::{Arc, RwLock};
    let scratch = Scratch::new();
    let actor =
        Arc::new(CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap());
    actor.enable_model_runtime(0).unwrap();
    let created = actor
        .create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_by_host(
                "https://example.invalid/chat",
                "fixture-model",
                ProfileMode::BearerRequired,
            )
            .unwrap(),
        )
        .unwrap();
    let enabled = actor
        .set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )
        .unwrap();
    let worker = activate_current_profile_worker_for_transport_with_purge(
        actor.clone(),
        enabled.catalog_revision,
        enabled.version,
        ActivationCredential::from_native_input(Some("fixture-not-real-credential".to_owned())),
        worker_timeouts(),
        Arc::new(RwLock::new(PurgeSettings::default())),
        ProfileSetupTransport::PublicHttps,
    )
    .unwrap();
    let before = actor.provider_snapshot().unwrap();
    let handle = worker.handle();
    assert!(matches!(
        handle.preview_models_probe(ModelsProbeRequest {
            catalog_revision: worker.catalog_revision(),
            profile: worker.profile_version(),
            destination: "https://example.invalid/models".into()
        }),
        Err(WorkerError::ConsentInactive)
    ));
    assert_eq!(actor.provider_snapshot().unwrap(), before);
    worker.shutdown().unwrap();
    Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
}

#[cfg(feature = "native-team-wave-rehearsal")]
type NativeWaveFixture = (
    std::sync::Arc<CatalogActor>,
    pixh_runtime::profile_activation::ActivatedProfileWorker,
    pixh_store::team_domain::Scope,
    Vec<pixh_runtime::team_product::TeamConsentRequest>,
    pixh_store::team_domain::TaskId,
    Option<Vec<u8>>,
);

#[cfg(feature = "native-team-wave-rehearsal")]
fn native_wave_fixture(
    scratch: &Scratch,
    listen: &TcpListener,
    count: usize,
    v7: bool,
) -> NativeWaveFixture {
    use pixh_provider::registry::ActivationCredential;
    use pixh_runtime::{
        profile_activation::activate_current_profile_worker, team_product::TeamConsentRequest,
    };
    use pixh_store::{
        ApprovedProviderMetadata, ProfileMode, ProfileState, ProviderVersion, TeamAction,
        TeamMemberProfileRequest,
        team_domain::{Command as T, MemberKind, Scope, TaskKind},
    };
    let scope = Scope {
        workspace: scope().workspace,
        epoch: scope().epoch,
    };
    let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
    actor
        .create_workspace(0, scope.workspace, scope.epoch, "Native wave", 6)
        .unwrap();
    actor.select_workspace(1, Some(scope.workspace)).unwrap();
    actor.enable_team_catalog(2).unwrap();
    let created = actor
        .mutate_team(
            scope,
            2,
            TeamAction::CreateMember {
                kind: MemberKind::AgentSeat,
                name: "Wave fixture seat".into(),
                role_label: "Reviewer".into(),
            },
        )
        .unwrap();
    let member = created.snapshot.members[0].clone();
    let mut revision = created.receipt.revision;
    let mut ids = Vec::new();
    for i in 0..=count {
        let title = if i == count {
            "Dependent wave fixture".into()
        } else {
            format!("Wave fixture {i}")
        };
        let deps = if i == count { vec![ids[1]] } else { vec![] };
        let created = actor
            .mutate_team(
                scope,
                revision,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: title.clone(),
                    description: "Synthetic loopback only".into(),
                    dependencies: deps,
                },
            )
            .unwrap();
        let task = &created
            .snapshot
            .tasks
            .iter()
            .find(|row| row.task.title == title)
            .unwrap()
            .task;
        let assigned = actor
            .mutate_team(
                scope,
                created.receipt.revision,
                TeamAction::Change(T::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member.id),
                }),
            )
            .unwrap();
        revision = assigned.receipt.revision;
        ids.push(task.id);
    }
    let dependent = ids.pop().unwrap();
    let (actor, predecessor): (CatalogActor, Option<Vec<u8>>) = if v7 {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-team"))]
        {
            let before = migrate_fixture_storage_v7(&scratch.0, actor, revision);
            let actor = open_team_v7(&scratch.0, revision);
            assert!(actor.team_wave_supported(revision).unwrap());
            assert!(!actor.team_execution_setup_state().unwrap().team_enabled);
            assert!(actor.enable_team_execution(revision).is_err());
            actor.enable_team_catalog(revision).unwrap();
            (actor, Some(before))
        }
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-team")))]
        unreachable!("test-only v7 team feature")
    } else {
        (actor, None)
    };
    let actor = std::sync::Arc::new(actor);
    actor.enable_team_execution(revision).unwrap();
    actor.enable_model_runtime(revision).unwrap();
    let profile = actor
        .create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_by_host(
                &format!(
                    "http://{}/v1/chat/completions",
                    listen.local_addr().unwrap()
                ),
                "fixture-model",
                ProfileMode::Anonymous,
            )
            .unwrap(),
        )
        .unwrap();
    let profile = actor
        .set_provider_profile_state(
            profile.catalog_revision,
            profile.version,
            ProfileState::Enabled,
        )
        .unwrap();
    let worker = activate_current_profile_worker(
        actor.clone(),
        profile.catalog_revision,
        profile.version,
        ActivationCredential::from_native_input(None),
        worker_timeouts(),
    )
    .unwrap();
    let version = worker.profile_version();
    let preview = actor
        .preview_team_member_profile(TeamMemberProfileRequest {
            scope,
            expected_revision: revision,
            member: member.id,
            member_revision: member.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: worker.catalog_revision(),
            profile: ProviderVersion {
                id: version.id().get(),
                revision: version.revision(),
            },
        })
        .unwrap();
    let (receipt, configured) = actor.bind_team_member_profile(preview).unwrap();
    let requests = ids
        .into_iter()
        .map(|task| TeamConsentRequest {
            scope,
            task,
            expected_revision: receipt.revision,
            binding_revision: configured.binding_revision,
        })
        .collect();
    (actor, worker, scope, requests, dependent, predecessor)
}

#[cfg(feature = "native-team-wave-rehearsal")]
#[test]
fn actual_native_worker_wave_six_posts_before_any_response_one_cancel_and_review() {
    native_worker_wave_lifecycle(false);
}
#[cfg(all(
    target_os = "linux",
    feature = "native-team-wave-rehearsal",
    feature = "native-project-storage-ordinary-team"
))]
#[test]
fn actual_compatible_v7_native_wave_six_posts_cancel_review_reopen() {
    native_worker_wave_lifecycle(true);
}
#[cfg(feature = "native-team-wave-rehearsal")]
fn native_worker_wave_lifecycle(v7: bool) {
    let scratch = Scratch::new();
    let listen = listener();
    let (actor, worker, scope, requests, dependent, predecessor) =
        native_wave_fixture(&scratch, &listen, 6, v7);
    let handle = worker.handle();
    assert!(
        handle
            .preview_team_wave(vec![requests[0], requests[0]])
            .is_err()
    );
    let prompt = handle.preview_team_wave(requests.clone()).unwrap();
    assert_eq!(prompt.displays().len(), 6);
    no_request(&listen);
    handle.dismiss_team_wave(prompt).unwrap();
    assert!(actor.snapshot().unwrap().runs.is_empty());
    let prompt = handle.preview_team_wave(requests.clone()).unwrap();
    for (i, display) in prompt.displays().iter().enumerate() {
        assert_eq!(display.task_title, format!("Wave fixture {i}"));
        assert_eq!(display.model, "fixture-model");
        assert_eq!(display.dependency_count, 0);
    }
    let pending = handle.approve_team_wave_by_host(prompt).unwrap();
    assert_eq!(pending.revision(), requests[0].expected_revision + 12);
    assert_eq!(pending.runs().len(), 6);
    no_request(&listen);
    let canceled_key = pending
        .runs()
        .iter()
        .find(|r| r.task == requests[0].task)
        .unwrap()
        .key;
    let (seen_tx, seen_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let server_listener = listen.try_clone().unwrap();
    let server = thread::spawn(move || {
        let mut held = std::collections::BTreeMap::new();
        let deadline = Instant::now() + Duration::from_secs(15);
        // A serialized worker cannot satisfy this barrier: no response is
        // written until all six actual complete HTTP request bodies arrive.
        while held.len() < 6 {
            match server_listener.accept() {
                Ok((mut socket, _)) => {
                    let wire = read_post(&mut socket);
                    assert_eq!(wire["model"], "fixture-model");
                    let context: Value =
                        serde_json::from_str(wire["messages"][0]["content"].as_str().unwrap())
                            .unwrap();
                    assert_eq!(context["dependencies"], json!([]));
                    let title = context["taskTitle"].as_str().unwrap().to_owned();
                    assert!(held.insert(title, socket).is_none());
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "all six actual requests must arrive before response"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("fixture listener: {error}"),
            }
        }
        seen_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        for (title, mut socket) in held {
            if title == "Wave fixture 0" {
                continue;
            }
            respond(
                &mut socket,
                &full_response(&format!("actual result {title}")),
            );
        }
    });
    let ticket = pending.acknowledge().unwrap();
    seen_rx.recv_timeout(Duration::from_secs(12)).unwrap();
    // While all six real requests are still active, no ordinary single task
    // or new batch may acquire another worker slot.
    assert!(matches!(
        handle.preview_team_consent(requests[0]),
        Err(pixh_runtime::worker::WorkerError::Busy)
    ));
    assert!(matches!(
        handle.preview_team_wave(requests.clone()),
        Err(pixh_runtime::worker::WorkerError::Busy)
    ));
    assert!(matches!(
        handle.preview_consent(
            TranscriptScope {
                workspace: scope.workspace,
                epoch: scope.epoch
            },
            RequestId::new(1).unwrap(),
            ticket.revision,
            worker.profile_version()
        ),
        Err(pixh_runtime::worker::WorkerError::Busy)
    ));
    // A stale cancel cannot set the local signal or durable latch. This
    // proves the classified refusal used by the native host even with all
    // six actual provider requests outstanding. A fresh explicit click is
    // a separate request, never an automatic retry.
    assert!(matches!(
        handle.cancel(canceled_key, ticket.revision - 1),
        Err(pixh_runtime::worker::WorkerError::Store(
            pixh_store::StoreError::RevisionConflict
        ))
    ));
    assert_eq!(actor.snapshot().unwrap().revision, ticket.revision);
    assert!(
        !actor
            .read_team_execution(scope, ticket.revision, requests[0].task)
            .unwrap()
            .unwrap()
            .run
            .cancel_requested
    );
    let canceled = handle.cancel(canceled_key, ticket.revision).unwrap();
    release_tx.send(()).unwrap();
    let results = ticket.wait(Duration::from_secs(20)).unwrap();
    server.join().unwrap();
    assert_eq!(results.len(), 6);
    let revision = actor.snapshot().unwrap().revision;
    assert_eq!(revision, canceled.revision + 6);
    for (i, request) in requests.iter().enumerate() {
        let actual = actor
            .read_team_execution(scope, revision, request.task)
            .unwrap()
            .unwrap();
        assert_eq!(actual.run.phase, RunPhase::Closed);
        if i == 0 {
            assert!(actual.run.cancel_requested && actual.result.is_none());
            assert_eq!(
                actual.termination,
                Some(ModelEndReason::RemoteOutcomeUnknown)
            );
        } else {
            assert_eq!(
                actual.result.as_ref().unwrap().body,
                format!("actual result Wave fixture {i}")
            );
            assert!(actual.termination.is_none());
            assert_eq!(actual.run.review, pixh_core::Review::Unreviewed);
        }
    }
    // The completed run no longer has a matching active cancellation
    // target. Inactive is a concrete no-write response, not a lost ACK.
    assert!(matches!(
        handle.cancel(canceled_key, revision),
        Err(pixh_runtime::worker::WorkerError::Inactive)
    ));
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    let blocked = pixh_runtime::team_product::TeamConsentRequest {
        task: dependent,
        expected_revision: revision,
        ..requests[1]
    };
    assert!(handle.preview_team_wave(vec![blocked]).is_err());
    let first = actor
        .read_team_execution(scope, revision, requests[1].task)
        .unwrap()
        .unwrap();
    let reviewed = actor
        .review_team_execution(
            scope,
            revision,
            requests[1].task,
            first.result.unwrap().id,
            true,
        )
        .unwrap();
    let prompt = handle
        .preview_team_wave(vec![pixh_runtime::team_product::TeamConsentRequest {
            expected_revision: reviewed.revision,
            ..blocked
        }])
        .unwrap();
    assert_eq!(prompt.displays()[0].dependency_count, 1);
    handle.dismiss_team_wave(prompt).unwrap();
    no_request(&listen);
    worker.shutdown().unwrap();
    std::sync::Arc::try_unwrap(actor)
        .ok()
        .unwrap()
        .shutdown()
        .unwrap();
    let reopened = if v7 {
        #[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-team"))]
        {
            open_team_v7(&scratch.0, reviewed.revision)
        }
        #[cfg(not(all(target_os = "linux", feature = "native-project-storage-ordinary-team")))]
        unreachable!("test-only v7 team feature")
    } else {
        CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap()
    };
    assert_eq!(reopened.snapshot().unwrap().revision, reviewed.revision);
    let result = reopened
        .read_team_execution(scope, reviewed.revision, requests[1].task)
        .unwrap()
        .unwrap();
    assert!(matches!(result.run.review, pixh_core::Review::Accepted(_)));
    assert_eq!(result.result.unwrap().body, "actual result Wave fixture 1");
    reopened.shutdown().unwrap();
    if let Some(before) = predecessor {
        assert_eq!(
            fs::read(
                scratch
                    .0
                    .join("profile-v1")
                    .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
            )
            .unwrap(),
            before
        );
    }
}

#[cfg(feature = "native-team-wave-rehearsal")]
#[test]
fn actual_native_wave_lost_receipt_ack_never_polls_provider() {
    native_wave_lost_ack(false);
}
#[cfg(all(
    target_os = "linux",
    feature = "native-team-wave-rehearsal",
    feature = "native-project-storage-ordinary-team"
))]
#[test]
fn actual_compatible_v7_wave_lost_ack_zero_provider_requests() {
    native_wave_lost_ack(true);
}
#[cfg(feature = "native-team-wave-rehearsal")]
fn native_wave_lost_ack(v7: bool) {
    let scratch = Scratch::new();
    let listen = listener();
    let (actor, worker, scope, requests, _, _) = native_wave_fixture(&scratch, &listen, 2, v7);
    let handle = worker.handle();
    let prompt = handle.preview_team_wave(requests.clone()).unwrap();
    let pending = handle.approve_team_wave_by_host(prompt).unwrap();
    let armed = pending.revision();
    no_request(&listen);
    // Real live wave owns two arms in a capacity-six workspace. Generic
    // requests would otherwise have room to change selection or add a run.
    assert!(matches!(
        actor.select_workspace(armed, None),
        Err(pixh_store::StoreError::CapabilitiesDisabled)
    ));
    assert!(matches!(
        actor.queue_local(scope.workspace, scope.epoch, armed),
        Err(pixh_store::StoreError::CapabilitiesDisabled)
    ));
    let version = worker.profile_version();
    assert!(matches!(
        actor.admit_model_run(
            armed,
            TranscriptScope {
                workspace: scope.workspace,
                epoch: scope.epoch
            },
            RequestId::new(1).unwrap(),
            pixh_store::ModelSelection {
                profile_id: version.id().get(),
                profile_revision: version.revision(),
                model: "fixture-model".into(),
                context_sha256: [1; 32]
            }
        ),
        Err(pixh_store::StoreError::CapabilitiesDisabled)
    ));
    assert!(matches!(
        actor.provider_snapshot(),
        Err(pixh_store::StoreError::CapabilitiesDisabled)
    ));
    assert_eq!(actor.snapshot().unwrap().revision, armed);
    no_request(&listen);
    drop(pending);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let snapshot = actor.snapshot().unwrap();
        if snapshot.revision == armed + 2 {
            for request in &requests {
                let closed = actor
                    .read_team_execution(scope, snapshot.revision, request.task)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    closed.termination,
                    Some(ModelEndReason::RemoteOutcomeUnknown)
                );
                assert!(closed.result.is_none());
            }
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    no_request(&listen);
    assert!(handle.preview_team_wave(requests).is_err());
    worker.shutdown().unwrap();
    std::sync::Arc::try_unwrap(actor)
        .ok()
        .unwrap()
        .shutdown()
        .unwrap();
}

#[cfg(all(
    target_os = "linux",
    feature = "native-team-wave-rehearsal",
    feature = "native-project-storage-ordinary-team"
))]
#[test]
fn actual_compatible_v7_six_prior_wave_arms_recover_unknown_without_replay() {
    use pixh_provider::registry::ActivationCredential;
    use pixh_store::{ProviderVersion, TeamWaveEntry};
    let scratch = Scratch::new();
    let listen = listener();
    let (actor, worker, scope, requests, _, before) =
        native_wave_fixture(&scratch, &listen, 6, true);
    let version = worker.profile_version();
    let catalog_revision = worker.catalog_revision();
    worker.shutdown().unwrap();
    let revision = requests[0].expected_revision;
    let metadata = actor
        .enabled_provider_metadata(
            catalog_revision,
            ProviderVersion {
                id: version.id().get(),
                revision: version.revision(),
            },
        )
        .unwrap();
    let endpoint = metadata.destination();
    assert_eq!(
        endpoint,
        format!(
            "http://{}/v1/chat/completions",
            listen.local_addr().unwrap()
        )
    );
    let registry = ProviderRegistry::from_persisted_activation(
        version,
        ApprovedProfile::confirmed_by_host(
            Endpoint::loopback_http(endpoint).unwrap(),
            ModelId::new(metadata.model()).unwrap(),
            AuthenticationMode::Anonymous,
        ),
        ActivationCredential::from_native_input(None),
    )
    .unwrap();
    let snapshot = actor.read_team(scope, revision).unwrap();
    let bindings = actor.team_member_profiles(scope, revision).unwrap();
    let entries=requests.iter().map(|request|{
        let context=pixh_store::team_request_context(&snapshot,scope,request.task,revision,|id|actor.read_team_execution(scope,revision,id)).unwrap();
        let configured=bindings.iter().find(|binding|binding.member==context.task.member&&binding.binding_revision==request.binding_revision).unwrap().clone();
        let wire=json!({"model":metadata.model(),"stream":true,"n":1,"messages":[{"role":"user","content":context.text}]});
        let challenge=registry.dispatch_consent_challenge(version,context.digest,ModelId::new(metadata.model()).unwrap(),wire).unwrap();
        let prepared=registry.confirm_dispatch_by_host(challenge).unwrap();
        TeamWaveEntry{task:request.task,configured,prepared}
    }).collect();
    let wave = actor.admit_team_wave(scope, revision, entries).unwrap();
    let armed_revision = wave.revision();
    assert_eq!(armed_revision, revision + 12);
    let arms = wave.into_arms();
    let targets = arms.iter().map(|arm| arm.target()).collect::<Vec<_>>();
    assert_eq!(targets.len(), 6);
    // Deliberate prior-owner loss before any dispatch, but no retained live
    // token can prove no-effect after restart. Cold actor must close unknown.
    drop(arms);
    drop(registry);
    std::sync::Arc::try_unwrap(actor)
        .ok()
        .unwrap()
        .shutdown()
        .unwrap();
    no_request(&listen);
    assert!(
        CatalogActor::preview_compatible_v7_model_open(scratch.profile(), scope, armed_revision)
            .is_err()
    );
    // Exercise the actual native startup classifier/approval seam, not just
    // the lower-level compatible Team opener, with six unresolved prior arms.
    let database = scratch.0.join("profile-v1").join("catalog-v2.sqlite3");
    let persisted = fs::read(&database).unwrap();
    let preview = match CatalogActor::prepare_native_v7_startup(scratch.profile()).unwrap() {
        pixh_store::NativeV7Startup::Compatible(preview) => preview,
        pixh_store::NativeV7Startup::Ordinary(_) => {
            panic!("prior Team arms require compatible startup")
        }
    };
    let view = preview.view();
    assert_eq!(view.scope.workspace, scope.workspace);
    assert_eq!(view.scope.epoch, scope.epoch);
    assert_eq!(view.revision, armed_revision);
    assert!(view.team_available);
    #[cfg(feature = "native-project-initial-product")]
    assert!(!view.project_initial_available);
    assert!(HostProfile::open(&scratch.0).is_err());
    assert_eq!((*preview).deny(), view);
    assert_eq!(fs::read(&database).unwrap(), persisted);
    no_request(&listen);
    let preview = match CatalogActor::prepare_native_v7_startup(scratch.profile()).unwrap() {
        pixh_store::NativeV7Startup::Compatible(preview) => preview,
        pixh_store::NativeV7Startup::Ordinary(_) => {
            panic!("prior Team arms require compatible startup")
        }
    };
    assert_eq!(preview.view(), view);
    assert!(HostProfile::open(&scratch.0).is_err());
    let reopened =
        CatalogActor::open_compatible_v7((*preview).approve_team_by_host().unwrap()).unwrap();
    assert_eq!(
        reopened.native_v7_startup_mode(armed_revision).unwrap(),
        Some(pixh_store::CompatibleV7OpenKind::Team)
    );
    assert!(HostProfile::open(&scratch.0).is_err());
    let setup = reopened.team_execution_setup_state().unwrap();
    assert!(!setup.team_enabled && !setup.execution_enabled && !setup.runtime_enabled);
    assert!(reopened.team_wave_supported(armed_revision).unwrap());
    assert!(reopened.enable_team_catalog(armed_revision).is_err());
    assert!(reopened.enable_model_runtime(armed_revision).is_err());
    let prior = reopened
        .prior_team_candidates(scope, armed_revision)
        .unwrap();
    assert_eq!(prior.len(), 6);
    let first = &prior[0];
    assert!(
        reopened
            .reconcile_prior_team(
                scope,
                armed_revision - 1,
                first.binding.task.task,
                first.binding.key
            )
            .is_err()
    );
    let mut foreign = first.binding.key;
    foreign.run = pixh_core::RunId::new(foreign.run.get() + 100).unwrap();
    assert!(
        reopened
            .reconcile_prior_team(scope, armed_revision, first.binding.task.task, foreign)
            .is_err()
    );
    let mut rev = armed_revision;
    for row in prior {
        let target = targets
            .iter()
            .find(|target| target.key == row.binding.key)
            .unwrap();
        assert_eq!(row.run.phase, RunPhase::DispatchUncertain);
        assert_eq!(row.run.fence, Some(target.fence));
        assert!(row.result.is_none());
        let receipt = reopened
            .reconcile_prior_team(scope, rev, row.binding.task.task, row.binding.key)
            .unwrap();
        assert!(receipt.intent.is_none());
        rev = receipt.revision;
        let closed = reopened
            .read_team_execution(scope, rev, row.binding.task.task)
            .unwrap()
            .unwrap();
        assert_eq!(closed.binding, row.binding);
        assert_eq!(closed.run.fence, Some(target.fence));
        assert_eq!(
            closed.termination,
            Some(ModelEndReason::RemoteOutcomeUnknown)
        );
        assert!(closed.result.is_none());
    }
    assert_eq!(rev, armed_revision + 6);
    assert!(
        reopened
            .prior_team_candidates(scope, rev)
            .unwrap()
            .is_empty()
    );
    reopened.shutdown().unwrap();
    assert_eq!(
        fs::read(
            scratch
                .0
                .join("profile-v1")
                .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
        )
        .unwrap(),
        before.unwrap()
    );
    no_request(&listen);
}

#[cfg(all(target_os = "linux", feature = "native-project-storage-ordinary-team"))]
#[test]
fn native_v7_bootstrap_retains_same_lease_denies_without_write_and_team_starts_dormant() {
    use pixh_store::{CompatibleV7OpenKind, NativeV7Startup};
    let scratch = Scratch::new();
    let profile = scratch.profile();
    let root = profile.root().to_owned();
    match CatalogActor::prepare_native_v7_startup(profile).unwrap() {
        NativeV7Startup::Ordinary(held) => {
            assert_eq!(held.root(), root);
            assert!(HostProfile::open(&scratch.0).is_err());
            let actor = CatalogActor::open(held, HostCapabilities::default()).unwrap();
            assert_eq!(actor.native_v7_startup_mode(0).unwrap(), None);
            actor.shutdown().unwrap();
        }
        NativeV7Startup::Compatible(_) => panic!("fresh ordinary profile must not activate v7"),
    }
    let (actor, scope, _, _, revision) = team_fixture_setup(&scratch);
    let predecessor = migrate_fixture_storage_v7(&scratch.0, actor, revision);
    let database = root.join("catalog-v2.sqlite3");
    let before = fs::read(&database).unwrap();
    let preview = match CatalogActor::prepare_native_v7_startup(scratch.profile()).unwrap() {
        NativeV7Startup::Compatible(value) => value,
        NativeV7Startup::Ordinary(_) => panic!("verified v7 must not fall back to ordinary"),
    };
    let view = preview.view();
    assert_eq!(view.scope, scope);
    assert_eq!(view.revision, revision);
    assert_eq!(view.schema_version, 7);
    assert!(view.team_available);
    #[cfg(feature = "native-project-initial-product")]
    assert!(view.project_initial_available);
    assert!(HostProfile::open(&scratch.0).is_err());
    assert_eq!((*preview).deny(), view);
    assert_eq!(fs::read(&database).unwrap(), before);
    assert_eq!(
        fs::read(root.join("catalog-v5.pre-project-tool-product-backup.sqlite3")).unwrap(),
        predecessor
    );

    let preview = match CatalogActor::prepare_native_v7_startup(scratch.profile()).unwrap() {
        NativeV7Startup::Compatible(value) => value,
        NativeV7Startup::Ordinary(_) => panic!("verified v7 must not fall back"),
    };
    let actor =
        CatalogActor::open_compatible_v7((*preview).approve_team_by_host().unwrap()).unwrap();
    assert_eq!(
        actor.native_v7_startup_mode(revision).unwrap(),
        Some(CompatibleV7OpenKind::Team)
    );
    assert!(actor.native_v7_startup_mode(revision - 1).is_err());
    let setup = actor.team_execution_setup_state().unwrap();
    assert!(
        setup.execution_storage
            && !setup.team_enabled
            && !setup.execution_enabled
            && !setup.runtime_enabled
    );
    assert!(actor.enable_team_execution(revision).is_err());
    assert!(actor.provider_snapshot().is_err());
    assert!(HostProfile::open(&scratch.0).is_err());
    actor.shutdown().unwrap();
    assert_eq!(fs::read(&database).unwrap(), before);
    assert_eq!(
        fs::read(root.join("catalog-v5.pre-project-tool-product-backup.sqlite3")).unwrap(),
        predecessor
    );

    #[cfg(feature = "native-project-initial-product")]
    {
        let preview = match CatalogActor::prepare_native_v7_startup(scratch.profile()).unwrap() {
            NativeV7Startup::Compatible(value) => value,
            NativeV7Startup::Ordinary(_) => panic!("verified v7 must not fall back"),
        };
        assert!(preview.view().project_initial_available);
        let actor = CatalogActor::open_project_initial_v7(
            (*preview).approve_project_initial_by_host().unwrap(),
        )
        .unwrap();
        assert_eq!(
            actor.native_v7_startup_mode(revision).unwrap(),
            Some(CompatibleV7OpenKind::ProjectInitial)
        );
        let setup = actor.team_execution_setup_state().unwrap();
        assert!(!setup.team_enabled && !setup.execution_enabled && !setup.runtime_enabled);
        #[cfg(feature = "native-team-wave-rehearsal")]
        assert!(!actor.team_wave_supported(revision).unwrap());
        actor.shutdown().unwrap();
        assert_eq!(fs::read(&database).unwrap(), before);
        assert_eq!(
            fs::read(root.join("catalog-v5.pre-project-tool-product-backup.sqlite3")).unwrap(),
            predecessor
        );
    }
}

#[cfg(feature = "native-team-profile-set-worker")]
#[test]
fn actual_set_worker_claim_reads_two_profiles_updates_bindings_and_joins_without_post() {
    use pixh_provider::registry::{ActivationCredential, ProfileSetupDraft, ProfileSetupTransport};
    use pixh_runtime::{
        team_product::TeamConsentRequest,
        worker::{NativeRuntimeWorker, WorkerError},
    };
    use pixh_store::{
        ApprovedProviderMetadata, ProfileState, ProviderVersion, StoreError, TeamAction,
        TeamMemberProfileRequest,
        team_domain::{Command as T, MemberKind},
    };
    let scratch = Scratch::new();
    let listeners = [listener(), listener()];
    let (actor, scope, first, dependent, revision) = team_fixture_setup(&scratch);
    let actor = std::sync::Arc::new(actor);
    actor.enable_team_execution(revision).unwrap();
    actor.enable_model_runtime(revision).unwrap();
    let mut catalog_revision = 0;
    let mut versions = Vec::new();
    for (index, listen) in listeners.iter().enumerate() {
        let endpoint = format!(
            "http://{}/v1/chat/completions",
            listen.local_addr().unwrap()
        );
        let model = format!("fixture-model-{index}");
        let created = actor
            .create_provider_profile(
                catalog_revision,
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(&endpoint, &model)
                    .unwrap(),
            )
            .unwrap();
        let enabled = actor
            .set_provider_profile_state(
                created.catalog_revision,
                created.version,
                ProfileState::Enabled,
            )
            .unwrap();
        catalog_revision = enabled.catalog_revision;
        versions.push(enabled.version);
    }
    let entries = versions
        .iter()
        .copied()
        .zip(listeners.iter())
        .enumerate()
        .map(|(index, (version, listen))| {
            let endpoint = format!(
                "http://{}/v1/chat/completions",
                listen.local_addr().unwrap()
            );
            let model = format!("fixture-model-{index}");
            (
                version,
                ProfileSetupDraft::local_anonymous_with_credential(
                    &endpoint,
                    &model,
                    ActivationCredential::from_native_input(None),
                )
                .unwrap()
                .into_parts_after_native_approval(),
            )
        })
        .collect();
    let activated = actor
        .activate_team_profile_set(scope, revision, catalog_revision, entries)
        .unwrap();
    let final_catalog = activated.catalog_revision();
    assert_eq!(final_catalog, catalog_revision + 2);
    let summaries = activated.profiles();
    let profiles = summaries
        .iter()
        .map(|summary| ProviderVersion {
            id: summary.version.id().get(),
            revision: summary.version.revision(),
        })
        .collect::<Vec<_>>();
    let worker =
        NativeRuntimeWorker::start_team_profile_set(actor.clone(), activated, worker_timeouts())
            .unwrap();
    let handle = worker.handle();
    let read = handle
        .read_claimed_team_profile_set(scope, revision)
        .unwrap();
    assert_eq!(read.profiles, summaries);
    assert_eq!(
        read.transports,
        profiles
            .iter()
            .copied()
            .map(|version| (version, ProfileSetupTransport::LocalLoopbackAnonymous))
            .collect::<Vec<_>>()
    );
    assert_eq!(read.catalog_revision, final_catalog);
    assert_eq!(handle.profiles().unwrap(), summaries);
    let mut foreign = scope;
    foreign.epoch = pixh_core::WorkspaceEpoch::new(scope.epoch.get() + 1).unwrap();
    assert!(
        handle
            .read_claimed_team_profile_set(foreign, revision)
            .is_err()
    );
    assert!(
        handle
            .read_claimed_team_profile_set(scope, revision - 1)
            .is_err()
    );
    // Neither the previous single-profile worker nor generic catalog
    // dispatch can enter this claimed read-only set; status remains usable.
    assert!(matches!(
        actor.activate_provider_profile(final_catalog, profiles[0]),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert!(matches!(
        actor.select_workspace(revision, None),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert!(matches!(
        actor.append_user_message_body_local(
            revision,
            TranscriptScope {
                workspace: scope.workspace,
                epoch: scope.epoch
            },
            "no generic append"
        ),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    let team = actor.read_team(scope, revision).unwrap();
    let one = team.members.first().unwrap().clone();
    let first_binding = actor
        .preview_team_member_profile(TeamMemberProfileRequest {
            scope,
            expected_revision: revision,
            member: one.id,
            member_revision: one.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: final_catalog,
            profile: profiles[0],
        })
        .unwrap();
    let (first_receipt, first_binding) = actor.bind_team_member_profile(first_binding).unwrap();
    let created = actor
        .mutate_team(
            scope,
            first_receipt.revision,
            TeamAction::CreateMember {
                kind: MemberKind::AgentSeat,
                name: "Second fixture seat".into(),
                role_label: "Writer".into(),
            },
        )
        .unwrap();
    let two = created
        .snapshot
        .members
        .iter()
        .find(|member| member.id != one.id)
        .unwrap();
    let dependent_row = created
        .snapshot
        .tasks
        .iter()
        .find(|row| row.task.id == dependent)
        .unwrap();
    let assigned = actor
        .mutate_team(
            scope,
            created.receipt.revision,
            TeamAction::Change(T::Assign {
                task: dependent,
                expected_assignment_revision: dependent_row.task.assignment_revision,
                member: Some(two.id),
            }),
        )
        .unwrap();
    let second_binding = actor
        .preview_team_member_profile(TeamMemberProfileRequest {
            scope,
            expected_revision: assigned.receipt.revision,
            member: two.id,
            member_revision: two.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: final_catalog,
            profile: profiles[1],
        })
        .unwrap();
    let (second_receipt, second_binding) = actor.bind_team_member_profile(second_binding).unwrap();
    let current = second_receipt.revision;
    assert_eq!(first_binding.profile, profiles[0]);
    assert_eq!(second_binding.profile, profiles[1]);
    assert!(
        handle
            .read_claimed_team_profile_set(scope, revision)
            .is_err()
    );
    assert_eq!(
        handle
            .read_claimed_team_profile_set(scope, current)
            .unwrap()
            .profiles,
        summaries
    );
    let request = TeamConsentRequest {
        scope,
        task: first,
        expected_revision: current,
        binding_revision: first_binding.binding_revision,
    };
    assert!(matches!(
        handle.preview_team_consent(request),
        Err(WorkerError::RuntimeDisabled)
    ));
    #[cfg(feature = "native-team-wave-rehearsal")]
    assert!(matches!(
        handle.preview_team_wave(vec![request]),
        Err(WorkerError::RuntimeDisabled)
    ));
    assert!(matches!(
        handle.preview_consent(
            TranscriptScope {
                workspace: scope.workspace,
                epoch: scope.epoch
            },
            RequestId::new(1).unwrap(),
            current,
            summaries[0].version
        ),
        Err(WorkerError::RuntimeDisabled)
    ));
    assert!(actor.snapshot().unwrap().runs.is_empty());
    for listen in &listeners {
        no_request(listen);
    }
    worker.shutdown().unwrap(); // actual thread join and actor release ACK
    assert!(
        handle
            .read_claimed_team_profile_set(scope, current)
            .is_err()
    );
    let changed = actor
        .activate_provider_profile(final_catalog, profiles[0])
        .unwrap();
    assert_eq!(changed.catalog_revision, final_catalog + 1);
    assert_eq!(actor.snapshot().unwrap().revision, current);
    for listen in &listeners {
        no_request(listen);
    }
    std::sync::Arc::try_unwrap(actor)
        .ok()
        .unwrap()
        .shutdown()
        .unwrap();
}

#[cfg(feature = "native-team-mixed-wave")]
type MixedWaveFixture = (
    std::sync::Arc<CatalogActor>,
    pixh_runtime::worker::NativeRuntimeWorker,
    pixh_store::team_domain::Scope,
    Vec<pixh_runtime::team_product::TeamConsentRequest>,
    Vec<pixh_store::ProviderVersion>,
    u64,
);
#[cfg(feature = "native-team-mixed-wave")]
fn actual_mixed_wave_fixture(scratch: &Scratch, listeners: &[TcpListener; 2]) -> MixedWaveFixture {
    use pixh_provider::registry::{ActivationCredential, ProfileSetupDraft};
    use pixh_runtime::{team_product::TeamConsentRequest, worker::NativeRuntimeWorker};
    use pixh_store::{
        ApprovedProviderMetadata, ProfileState, ProviderVersion, TeamAction,
        TeamMemberProfileRequest,
        team_domain::{Command as T, MemberKind},
    };
    let (actor, scope, first, second, revision) = team_fixture_setup(scratch);
    // Both selected tasks must have satisfied prerequisites BEFORE the
    // batch; no automatic dependency scheduling inside this wave.
    let setup = actor.read_team(scope, revision).unwrap();
    let original = setup.members[0].clone();
    let second_row = setup
        .tasks
        .iter()
        .find(|row| row.task.id == second)
        .unwrap();
    let cleared = actor
        .mutate_team(
            scope,
            revision,
            TeamAction::Change(T::SetDependencies {
                task: second,
                expected_dependency_revision: second_row.task.dependency_revision,
                dependencies: vec![],
            }),
        )
        .unwrap();
    let created = actor
        .mutate_team(
            scope,
            cleared.receipt.revision,
            TeamAction::CreateMember {
                kind: MemberKind::AgentSeat,
                name: "Second mixed seat".into(),
                role_label: "Writer".into(),
            },
        )
        .unwrap();
    let second_member = created
        .snapshot
        .members
        .iter()
        .find(|member| member.id != original.id)
        .unwrap()
        .clone();
    let row = created
        .snapshot
        .tasks
        .iter()
        .find(|row| row.task.id == second)
        .unwrap();
    let assigned = actor
        .mutate_team(
            scope,
            created.receipt.revision,
            TeamAction::Change(T::Assign {
                task: second,
                expected_assignment_revision: row.task.assignment_revision,
                member: Some(second_member.id),
            }),
        )
        .unwrap();
    let revision = assigned.receipt.revision;
    let actor = std::sync::Arc::new(actor);
    actor.enable_team_execution(revision).unwrap();
    actor.enable_model_runtime(revision).unwrap();
    let mut provider_revision = 0;
    let mut entries = Vec::new();
    for (index, listen) in listeners.iter().enumerate() {
        let endpoint = format!(
            "http://{}/v1/chat/completions",
            listen.local_addr().unwrap()
        );
        let model = format!("mixed-model-{index}");
        let created = actor
            .create_provider_profile(
                provider_revision,
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(&endpoint, &model)
                    .unwrap(),
            )
            .unwrap();
        let enabled = actor
            .set_provider_profile_state(
                created.catalog_revision,
                created.version,
                ProfileState::Enabled,
            )
            .unwrap();
        provider_revision = enabled.catalog_revision;
        entries.push((
            enabled.version,
            ProfileSetupDraft::local_anonymous_with_credential(
                &endpoint,
                &model,
                ActivationCredential::from_native_input(None),
            )
            .unwrap()
            .into_parts_after_native_approval(),
        ));
    }
    let activation = actor
        .activate_team_profile_set(scope, revision, provider_revision, entries)
        .unwrap();
    let catalog = activation.catalog_revision();
    let profiles = activation
        .profiles()
        .iter()
        .map(|summary| ProviderVersion {
            id: summary.version.id().get(),
            revision: summary.version.revision(),
        })
        .collect::<Vec<_>>();
    let worker =
        NativeRuntimeWorker::start_team_profile_set(actor.clone(), activation, worker_timeouts())
            .unwrap();
    let mut revision = revision;
    let mut requests = Vec::new();
    for (index, (task, member)) in [(first, original), (second, second_member)]
        .into_iter()
        .enumerate()
    {
        let binding = actor
            .preview_team_member_profile(TeamMemberProfileRequest {
                scope,
                expected_revision: revision,
                member: member.id,
                member_revision: member.config_revision,
                expected_binding_revision: None,
                provider_catalog_revision: catalog,
                profile: profiles[index],
            })
            .unwrap();
        let (receipt, binding) = actor.bind_team_member_profile(binding).unwrap();
        revision = receipt.revision;
        requests.push(TeamConsentRequest {
            scope,
            task,
            expected_revision: revision,
            binding_revision: binding.binding_revision,
        });
    }
    for request in &mut requests {
        request.expected_revision = revision;
    }
    (actor, worker, scope, requests, profiles, catalog)
}
#[cfg(feature = "native-team-mixed-wave")]
#[test]
fn actual_mixed_team_wave_two_distinct_literal_posts_cancel_and_durable_review() {
    use pixh_provider::{profile::CredentialStatus, registry::ProfileSetupTransport};
    use pixh_runtime::worker::WorkerError;
    let scratch = Scratch::new();
    let listeners = [listener(), listener()];
    let (actor, worker, scope, requests, profiles, catalog) =
        actual_mixed_wave_fixture(&scratch, &listeners);
    let handle = worker.handle();
    let prior = actor.snapshot().unwrap();
    let mut stale = requests.clone();
    stale[0].expected_revision -= 1;
    assert!(handle.preview_mixed_team_wave(stale).is_err());
    let mut foreign = requests.clone();
    foreign[0].scope.epoch = pixh_core::WorkspaceEpoch::new(scope.epoch.get() + 1).unwrap();
    assert!(handle.preview_mixed_team_wave(foreign).is_err());
    let prompt = handle.preview_mixed_team_wave(requests.clone()).unwrap();
    assert_eq!(prompt.catalog_revision(), catalog);
    assert_eq!(prompt.displays().len(), 2);
    for (index, display) in prompt.displays().iter().enumerate() {
        assert_eq!(display.task.profile.id().get(), profiles[index].id);
        assert_eq!(display.task.profile.revision(), profiles[index].revision);
        assert_eq!(display.task.model, format!("mixed-model-{index}"));
        assert_eq!(display.task.host, "127.0.0.1");
        assert_eq!(
            display.task.port,
            listeners[index].local_addr().unwrap().port()
        );
        assert_eq!(display.task.dependency_count, 0);
        assert_eq!(
            display.transport,
            ProfileSetupTransport::LocalLoopbackAnonymous
        );
        assert_eq!(display.credential_status, CredentialStatus::Anonymous);
    }
    for listener in &listeners {
        no_request(listener);
    }
    handle.dismiss_mixed_team_wave(prompt).unwrap();
    assert_eq!(actor.snapshot().unwrap(), prior);
    let prompt = handle.preview_mixed_team_wave(requests.clone()).unwrap();
    let pending = handle.approve_mixed_team_wave_by_host(prompt).unwrap();
    assert_eq!(pending.revision(), prior.revision + 4);
    assert_eq!(pending.catalog_revision(), catalog);
    assert_eq!(pending.profiles(), profiles.as_slice());
    let canceled_key = pending.runs()[0].key;
    for listener in &listeners {
        no_request(listener);
    }
    let (seen_tx, seen_rx) = mpsc::channel();
    let mut release = Vec::new();
    let mut servers = Vec::new();
    for (index, listen) in listeners.iter().enumerate() {
        let tx = seen_tx.clone();
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        release.push(release_tx);
        let task_title = ["First synthetic task", "Dependent synthetic task"][index];
        servers.push(serve_once(listen, move |mut socket| {
            let wire = read_post(&mut socket);
            assert_eq!(wire["model"], format!("mixed-model-{index}"));
            let context: Value =
                serde_json::from_str(wire["messages"][0]["content"].as_str().unwrap()).unwrap();
            assert_eq!(context["taskTitle"], task_title);
            assert_eq!(context["dependencies"], json!([]));
            tx.send(index).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            if index == 1 {
                respond(&mut socket, &full_response("actual second profile result"));
            }
        }));
    }
    drop(seen_tx);
    let ticket = pending.acknowledge().unwrap();
    let mut actual = [
        seen_rx.recv_timeout(Duration::from_secs(12)).unwrap(),
        seen_rx.recv_timeout(Duration::from_secs(12)).unwrap(),
    ];
    actual.sort_unstable();
    // Both distinct provider POSTs arrived before ANY response.
    assert_eq!(actual, [0, 1]);
    assert!(matches!(
        handle.preview_team_wave(requests.clone()),
        Err(WorkerError::Busy)
    ));
    let canceled = handle.cancel(canceled_key, ticket.revision()).unwrap();
    for sender in release {
        sender.send(()).unwrap();
    }
    let results = ticket.wait(Duration::from_secs(20)).unwrap();
    for server in servers {
        server.join().unwrap();
    }
    assert_eq!(results.len(), 2);
    let revision = actor.snapshot().unwrap().revision;
    assert_eq!(revision, canceled.revision + 2);
    let first = actor
        .read_team_execution(scope, revision, requests[0].task)
        .unwrap()
        .unwrap();
    assert!(first.run.cancel_requested && first.result.is_none());
    assert_eq!(
        first.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    let second = actor
        .read_team_execution(scope, revision, requests[1].task)
        .unwrap()
        .unwrap();
    assert_eq!(second.binding.selection.profile_id, profiles[1].id);
    assert_eq!(
        second.result.as_ref().unwrap().body,
        "actual second profile result"
    );
    let result_id = second.result.unwrap().id;
    let reviewed = actor
        .review_team_execution(scope, revision, requests[1].task, result_id, true)
        .unwrap();
    let after = actor
        .read_team_execution(scope, reviewed.revision, requests[1].task)
        .unwrap()
        .unwrap();
    assert!(matches!(after.run.review, pixh_core::Review::Accepted(_)));
    assert_eq!(after.result.unwrap().id, result_id);
    let mut replay = requests.clone();
    for request in &mut replay {
        request.expected_revision = reviewed.revision;
    }
    assert!(handle.preview_mixed_team_wave(replay).is_err());
    for listener in &listeners {
        no_request(listener);
    }
    worker.shutdown().unwrap();
    std::sync::Arc::try_unwrap(actor)
        .ok()
        .unwrap()
        .shutdown()
        .unwrap();
    let reopened = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
    let read = reopened
        .read_team_execution(scope, reviewed.revision, requests[1].task)
        .unwrap()
        .unwrap();
    assert!(matches!(read.run.review, pixh_core::Review::Accepted(_)));
    assert_eq!(read.result.unwrap().body, "actual second profile result");
    reopened.shutdown().unwrap();
    for listener in &listeners {
        no_request(listener);
    }
}
#[cfg(feature = "native-team-mixed-wave")]
#[test]
fn actual_mixed_team_wave_dropped_receipt_ack_closes_unknown_zero_posts() {
    let scratch = Scratch::new();
    let listeners = [listener(), listener()];
    let (actor, worker, scope, requests, profiles, catalog) =
        actual_mixed_wave_fixture(&scratch, &listeners);
    let handle = worker.handle();
    let prompt = handle.preview_mixed_team_wave(requests.clone()).unwrap();
    let pending = handle.approve_mixed_team_wave_by_host(prompt).unwrap();
    let armed = pending.revision();
    assert_eq!(pending.catalog_revision(), catalog);
    assert_eq!(pending.profiles(), profiles.as_slice());
    for listener in &listeners {
        no_request(listener);
    }
    drop(pending);
    let deadline = Instant::now() + Duration::from_secs(8);
    let closed = loop {
        let snapshot = actor.snapshot().unwrap();
        if snapshot.revision == armed + 2 {
            break snapshot.revision;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    };
    for request in &requests {
        let row = actor
            .read_team_execution(scope, closed, request.task)
            .unwrap()
            .unwrap();
        assert_eq!(row.run.phase, RunPhase::Closed);
        assert_eq!(row.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
        assert!(row.result.is_none());
    }
    for listener in &listeners {
        no_request(listener);
    }
    worker.shutdown().unwrap();
    std::sync::Arc::try_unwrap(actor)
        .ok()
        .unwrap()
        .shutdown()
        .unwrap();
    for listener in &listeners {
        no_request(listener);
    }
}
