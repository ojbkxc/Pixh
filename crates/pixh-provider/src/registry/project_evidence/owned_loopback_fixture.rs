//! Explicit Linux-only private fixture. This type owns the bound synthetic
//! HTTP endpoint and never accepts a caller URL/key/handler/request body.
use super::*;
use crate::{
    project_tool::InitialProjectRequest,
    transport::{Cancellation, Delivery, Failure, FailureKind, Transport, request_bytes},
};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
    thread,
    time::{Duration, Instant},
};

pub const FIXTURE_MODEL: &str = "fixture";
pub const FIXTURE_TASK_TITLE: &str = "Fixture initial tool task";
pub const FIXTURE_TASK_DESCRIPTION: &str = "No actual project access";
pub const FIXTURE_MEMBER_ROLE: &str = "Reviewer";
const MAX_FIXTURE_HTTP: usize = 16 * 1024;
const WAIT: Duration = Duration::from_secs(4);
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const CONTENT_TYPE: &str = "text/event-stream";

/// Only this exact owned synthetic context can be sent by the fixture.
/// The store must independently recompute the actual durable task scope
/// and context digest; this function cannot grant actor admission.
pub(super) fn fixture_request(context: [u8; 32]) -> Result<InitialProjectRequest, Error> {
    let text = serde_json::to_string(&json!({"taskTitle":FIXTURE_TASK_TITLE,
        "taskDescription":FIXTURE_TASK_DESCRIPTION,"memberRole":FIXTURE_MEMBER_ROLE,
        "dependencies":[]}))
    .map_err(|_| Error::BindingMismatch)?;
    Ok(InitialProjectRequest::prepare(
        json!({"model":FIXTURE_MODEL,"stream":true,"n":1,
        "messages":[{"role":"user","content":text}]}),
        context,
    )?)
}
fn fixture_response() -> Vec<u8> {
    let first = json!({"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[
        {"index":0,"id":"fixture-call","type":"function","function":{"name":"pixh_project_read_text","arguments":"{\"components\":[\"docs\",\"fixture.txt\"]}"}}]}}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
    format!("data: {first}\n\ndata: {finish}\n\ndata: [DONE]\n\n").into_bytes()
}

fn failed(delivery: Delivery) -> Error {
    Error::Transport(Failure {
        kind: FailureKind::Transport,
        delivery,
    })
}

/// Move-only owner of its own bound loopback socket. No arbitrary port,
/// destination, credentials, real server, or untrusted request input.
pub struct OwnedInitialLoopbackFixture {
    listener: TcpListener,
    destination: String,
    observation: Arc<AtomicU8>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitialFixtureObservation {
    Unobserved,
    UntouchedVerified,
    OnePostVerified,
}
/// Read-only actual socket/server receipt. Never grants permission, and
/// unobserved failure/drop is deliberately not reported as zero POST.
pub struct InitialFixtureObserver(Arc<AtomicU8>);
impl InitialFixtureObserver {
    pub fn observation(&self) -> InitialFixtureObservation {
        match self.0.load(Ordering::Acquire) {
            1 => InitialFixtureObservation::UntouchedVerified,
            2 => InitialFixtureObservation::OnePostVerified,
            _ => InitialFixtureObservation::Unobserved,
        }
    }
}

/// Actual confirmed provider evidence plus exact one-POST fixture receipt.
/// No local project grant, output/disclosure or continuation approval.
pub struct InitialLoopbackFixtureEvidence {
    evidence: InitialToolRequestEvidence,
    request_sha256: [u8; 32],
    posts: u8,
}
impl InitialLoopbackFixtureEvidence {
    pub fn post_count(&self) -> u8 {
        self.posts
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
    pub fn into_evidence(self) -> InitialToolRequestEvidence {
        self.evidence
    }
}

/// Move-only evidence that the exact fixture preparation has no remaining
/// local dispatch owner. No remote no-effect, stop, or refund assertion.
pub struct InitialFixtureStopEvidence {
    pub(super) witness: InitialPreparationWitness,
}
impl InitialFixtureStopEvidence {
    pub fn matches_preparation(&self, retained: &InitialPreparationWitness) -> bool {
        Arc::ptr_eq(&self.witness.incarnation, &retained.incarnation)
            && Arc::ptr_eq(&self.witness.request_identity, &retained.request_identity)
            && self.witness.binding == retained.binding
    }
}

impl OwnedInitialLoopbackFixture {
    pub fn bind() -> Result<Self, Error> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
            .map_err(|_| failed(Delivery::NotAttempted))?;
        listener
            .set_nonblocking(true)
            .map_err(|_| failed(Delivery::NotAttempted))?;
        let address = listener
            .local_addr()
            .map_err(|_| failed(Delivery::NotAttempted))?;
        let destination = format!("http://{address}/v1/chat/completions");
        Endpoint::local_model_http(&destination).map_err(Error::Transport)?;
        Ok(Self {
            listener,
            destination,
            observation: Arc::new(AtomicU8::new(0)),
        })
    }
    /// Exact native-only destination for the disposable fixture metadata.
    pub fn destination(&self) -> &str {
        &self.destination
    }
    pub fn observer(&self) -> InitialFixtureObserver {
        InitialFixtureObserver(Arc::clone(&self.observation))
    }

    /// No pending incoming connection, without opening any connection.
    pub fn untouched(self) -> Result<(), Error> {
        match self.listener.accept() {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                self.observation.store(1, Ordering::Release);
                Ok(())
            }
            _ => Err(Error::BindingMismatch),
        }
    }

    /// Only the synthetic endpoint still held by this object is reachable.
    /// Runtime's real same-actor fresh arm policy is a separate boundary;
    /// this fixture-only method itself is not a production dispatch permit.
    /// Consume the already-owned preparation and socket without sending.
    /// Even if a foreign incoming connection was observed, the exact local
    /// preparation is dropped and cannot later dispatch.
    pub fn stop_without_dispatch(
        self,
        preparation: VerifiedInitialPreparation,
    ) -> (Result<(), Error>, InitialFixtureStopEvidence) {
        let stop = InitialFixtureStopEvidence {
            witness: preparation.witness(),
        };
        drop(preparation);
        (self.untouched(), stop)
    }

    /// Stop evidence is returned only once this async operation completes,
    /// including bounded owned-server join. Dropping a future returns no
    /// proof (actor must retain uncertainty).
    pub async fn execute_once_observed(
        self,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        preparation: VerifiedInitialPreparation,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> (
        Result<InitialLoopbackFixtureEvidence, Error>,
        InitialFixtureStopEvidence,
    ) {
        let stop = InitialFixtureStopEvidence {
            witness: preparation.witness(),
        };
        let result = self
            .execute_once(
                registry,
                authority,
                required,
                preparation,
                transport,
                cancellation,
            )
            .await;
        (result, stop)
    }

    async fn execute_once(
        self,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        preparation: VerifiedInitialPreparation,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<InitialLoopbackFixtureEvidence, Error> {
        self.execute_phase(
            registry,
            authority,
            required,
            preparation,
            transport,
            cancellation,
        )
        .await
        .map(|(evidence, _listener)| evidence)
    }

    // Return the original owned descriptor only after actual joined phase
    // and exact one-POST verification. The ordinary one-shot wrapper drops it.
    pub(super) async fn execute_phase(
        self,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        preparation: VerifiedInitialPreparation,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<(InitialLoopbackFixtureEvidence, TcpListener), Error> {
        if required.canonical_destination != self.destination
            || required.transport != ProfileSetupTransport::LocalLoopbackAnonymous
            || required.authentication != AuthenticationMode::Anonymous
            || required.model.as_str() != FIXTURE_MODEL
        {
            return Err(Error::BindingMismatch);
        }
        if cancellation.is_cancelled() {
            return Err(Error::Transport(Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::NotAttempted,
            }));
        }
        let current = self
            .listener
            .local_addr()
            .map_err(|_| failed(Delivery::NotAttempted))?;
        if self.destination != format!("http://{current}/v1/chat/completions") {
            return Err(Error::BindingMismatch);
        }
        // No queued foreign connection may be mistaken for the fixture POST.
        match self.listener.accept() {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            _ => return Err(Error::BindingMismatch),
        }
        registry.verify_native_project_initial_comparison(authority, required, &preparation)?;
        let historical = fixture_request(preparation.binding().context_sha256)?;
        preparation.verify_actor_requirement(required, &historical)?;
        let body = request_bytes(historical.request()).map_err(Error::Transport)?;
        if body.len() > MAX_FIXTURE_HTTP {
            return Err(Error::BindingMismatch);
        }
        let request_sha256 = historical.request_sha256();
        let done = Arc::new(AtomicBool::new(false));
        let server_done = Arc::clone(&done);
        let listener = self.listener;
        let thread = thread::Builder::new()
            .name("pixh-private-initial-loopback".into())
            .spawn(move || serve_once(listener, &body, &server_done))
            .map_err(|_| failed(Delivery::NotAttempted))?;
        let server = ServerOwner {
            done,
            thread: Some(thread),
        };
        let result = registry
            .execute_native_initial_loopback_once(
                authority,
                required,
                PrivateInitialLoopbackDispatch {
                    verified: preparation,
                },
                transport,
                cancellation,
            )
            .await;
        let (posts, listener) = server.finish()?;
        let evidence = result?;
        if posts != 1 || evidence.binding().request_sha256 != request_sha256 {
            return Err(failed(Delivery::MayHaveReachedProvider));
        }
        self.observation.store(2, Ordering::Release);
        Ok((
            InitialLoopbackFixtureEvidence {
                evidence,
                request_sha256,
                posts,
            },
            listener,
        ))
    }
}

// Even cancellation/drop of the async caller must retire the owned server;
// accept/read/write deadlines bound the synchronous join.
pub(super) struct ServerOwner {
    done: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<Result<(u8, TcpListener), ()>>>,
}
impl ServerOwner {
    pub(super) fn finish(mut self) -> Result<(u8, TcpListener), Error> {
        self.done.store(true, Ordering::Release);
        self.thread
            .take()
            .ok_or(Error::BindingMismatch)?
            .join()
            .map_err(|_| failed(Delivery::MayHaveReachedProvider))?
            .map_err(|_| failed(Delivery::MayHaveReachedProvider))
    }
}
impl Drop for ServerOwner {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

// Owned socket, fixed route, bounded ASCII header and exact expected bytes.
// No logging, arbitrary handler, HTTP redirect, retry, chunked request or
// credential accepted. Request is synthetic and intentionally tiny.
fn read_exact_request(
    socket: &mut TcpStream,
    expected: &[u8],
    deadline: Instant,
) -> Result<(), ()> {
    socket.set_nonblocking(false).map_err(|_| ())?;
    socket.set_read_timeout(Some(IO_TIMEOUT)).map_err(|_| ())?;
    socket.set_write_timeout(Some(IO_TIMEOUT)).map_err(|_| ())?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    let end = loop {
        socket
            .set_read_timeout(Some(remaining(deadline)?))
            .map_err(|_| ())?;
        let n = socket.read(&mut chunk).map_err(|_| ())?;
        if n == 0 || n > MAX_FIXTURE_HTTP.saturating_sub(raw.len()) {
            return Err(());
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
    };
    let header = std::str::from_utf8(&raw[..end]).map_err(|_| ())?;
    let mut lines = header.split("\r\n");
    if lines.next() != Some("POST /v1/chat/completions HTTP/1.1") {
        return Err(());
    }
    let mut length = None;
    let mut content_type = false;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(())?;
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "content-length" => {
                if length.is_some() {
                    return Err(());
                }
                length = Some(value.trim().parse::<usize>().map_err(|_| ())?);
            }
            "content-type" => {
                if content_type || value.trim() != "application/json" {
                    return Err(());
                }
                content_type = true;
            }
            "transfer-encoding" | "authorization" | "proxy-authorization" => return Err(()),
            _ => {}
        }
    }
    if !content_type || length != Some(expected.len()) {
        return Err(());
    }
    let offset = end + 4;
    let total = offset
        .checked_add(expected.len())
        .filter(|n| *n <= MAX_FIXTURE_HTTP)
        .ok_or(())?;
    while raw.len() < total {
        socket
            .set_read_timeout(Some(remaining(deadline)?))
            .map_err(|_| ())?;
        let n = socket.read(&mut chunk).map_err(|_| ())?;
        if n == 0 || n > total.saturating_sub(raw.len()) {
            return Err(());
        }
        raw.extend_from_slice(&chunk[..n]);
    }
    if raw.len() != total || &raw[offset..] != expected {
        return Err(());
    }
    Ok(())
}

fn remaining(deadline: Instant) -> Result<Duration, ()> {
    let remaining = deadline.checked_duration_since(Instant::now()).ok_or(())?;
    if remaining.is_zero() {
        return Err(());
    }
    Ok(remaining.min(IO_TIMEOUT))
}
fn write_before_deadline(
    socket: &mut TcpStream,
    mut bytes: &[u8],
    deadline: Instant,
) -> Result<(), ()> {
    while !bytes.is_empty() {
        socket
            .set_write_timeout(Some(remaining(deadline)?))
            .map_err(|_| ())?;
        let n = socket.write(bytes).map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

fn serve_once(
    listener: TcpListener,
    expected: &[u8],
    done: &AtomicBool,
) -> Result<(u8, TcpListener), ()> {
    let posts = serve_phase(&listener, expected, &fixture_response(), 3, done)?;
    Ok((posts, listener))
}

#[cfg(feature = "project-continuation-e2e-rehearsal")]
pub(super) fn start_continuation_fixture_server(
    listener: TcpListener,
    expected: Vec<u8>,
    response: Vec<u8>,
) -> Result<ServerOwner, Error> {
    let done = Arc::new(AtomicBool::new(false));
    let server_done = Arc::clone(&done);
    let thread = thread::Builder::new()
        .name("pixh-private-continuation-loopback".into())
        .spawn(move || {
            let posts = serve_phase(
                &listener,
                &expected,
                &response,
                response.len().max(1),
                &server_done,
            )?;
            Ok((posts, listener))
        })
        .map_err(|_| failed(Delivery::NotAttempted))?;
    Ok(ServerOwner {
        done,
        thread: Some(thread),
    })
}

fn serve_phase(
    listener: &TcpListener,
    expected: &[u8],
    body: &[u8],
    fragment_bytes: usize,
    done: &AtomicBool,
) -> Result<u8, ()> {
    let deadline = Instant::now() + WAIT;
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, peer)) if peer.ip().is_loopback() => break socket,
            Ok(_) => return Err(()),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if done.load(Ordering::Acquire) {
                    return Ok(0);
                }
                if Instant::now() >= deadline {
                    return Err(());
                }
                thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return Err(()),
        }
    };
    read_exact_request(&mut socket, expected, deadline)?;
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {CONTENT_TYPE}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    write_before_deadline(&mut socket, header.as_bytes(), deadline)?;
    for chunk in body.chunks(fragment_bytes) {
        write_before_deadline(&mut socket, chunk, deadline)?;
    }
    drop(socket);
    // Keep the same listener until the calling future actually returns.
    while !done.load(Ordering::Acquire) {
        match listener.accept() {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            _ => return Err(()),
        }
        if Instant::now() >= deadline {
            return Err(());
        }
        thread::sleep(Duration::from_millis(2));
    }
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(1),
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{ActivationCredential, ApprovedProfile};
    use crate::transport::tests::normal_transport;

    #[tokio::test]
    async fn owned_fixture_only_exact_synthetic_request_one_post() {
        let fixture = OwnedInitialLoopbackFixture::bind().unwrap();
        let destination = fixture.destination().to_owned();
        let model = ModelId::new(FIXTURE_MODEL).unwrap();
        let profile =
            ProfileVersion::new(crate::registry::ProfileId::from_raw(1).unwrap(), 3).unwrap();
        let registry = ProviderRegistry::from_persisted_activation(
            profile,
            ApprovedProfile::confirmed_by_host(
                Endpoint::local_model_http(&destination).unwrap(),
                model.clone(),
                AuthenticationMode::Anonymous,
            ),
            ActivationCredential::from_native_input(None),
        )
        .unwrap();
        let required = ProjectProviderRequirement {
            profile,
            model: &model,
            protocol: Protocol::OpenAiChatCompletions,
            authentication: AuthenticationMode::Anonymous,
            transport: ProfileSetupTransport::LocalLoopbackAnonymous,
            canonical_destination: &destination,
        };
        let authority = registry.bind_native_project_authority(&required).unwrap();
        let initial = fixture_request([1; 32]).unwrap();
        let challenge = registry
            .initial_project_tool_challenge(
                profile,
                model.clone(),
                fixture_request([1; 32]).unwrap(),
            )
            .unwrap();
        let prepared = registry
            .confirm_initial_project_tool_by_host(challenge)
            .unwrap();
        let expected = prepared.binding();
        let verified = registry
            .verify_native_project_initial_preparation(
                &authority,
                &required,
                prepared,
                initial,
                expected.clone(),
            )
            .unwrap();
        let witness = verified.witness();
        let challenge = registry
            .initial_project_tool_challenge(
                profile,
                model.clone(),
                fixture_request([1; 32]).unwrap(),
            )
            .unwrap();
        let second = registry
            .confirm_initial_project_tool_by_host(challenge)
            .unwrap();
        let other = registry
            .verify_native_project_initial_preparation(
                &authority,
                &required,
                second,
                fixture_request([1; 32]).unwrap(),
                expected.clone(),
            )
            .unwrap();
        let other_witness = other.witness();
        let result = fixture
            .execute_once(
                &registry,
                &authority,
                &required,
                verified,
                &normal_transport(),
                &Cancellation::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.post_count(), 1);
        assert_eq!(result.request_sha256(), expected.request_sha256);
        let evidence = result.into_evidence();
        assert_eq!(evidence.call().id(), "fixture-call");
        assert!(evidence.binding() == expected);
        let verified = registry
            .verify_native_project_authorized_evidence(
                &authority,
                &required,
                evidence,
                fixture_request([1; 32]).unwrap(),
                expected,
            )
            .unwrap();
        assert!(verified.matches_preparation_witness(&witness));
        assert!(!verified.matches_preparation_witness(&other_witness));
    }
    #[test]
    fn owned_fixture_binding_is_literal_distinct_and_no_request() {
        let first = OwnedInitialLoopbackFixture::bind().unwrap();
        let second = OwnedInitialLoopbackFixture::bind().unwrap();
        assert_ne!(first.destination(), second.destination());
        first.untouched().unwrap();
        second.untouched().unwrap();
    }
}
