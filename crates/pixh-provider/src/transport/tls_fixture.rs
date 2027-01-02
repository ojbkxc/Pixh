//! Opt-in owned local TLS proof. The reserved HTTPS name and ephemeral
//! port are bound to the actual held loopback socket. Only fixed synthetic
//! model/body/API key and one POST are permitted. This fixture's public
//! test certificate is never trusted by Transport::new or the OS.
use super::tls_fixture_material::{LEAF_DER, PUBLIC_FIXTURE_LEAF_KEY_DER, ROOT_DER};
use super::*;
use crate::{
    anthropic::{self, Message, Role},
    registry::{ModelId, protocol::FreshAnthropicCredential},
};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

const HOST: &str = "pixh-anthropic-fixture.invalid";
const PATH: &str = "/v1/messages";
const KEY: &str = "pixh-anthropic-fixture-only";
const MODEL: &str = "fixture-anthropic";
const QUESTION: &str = "fixture question";
const NEXT_QUESTION: &str = "fixture next question after denial";
const REPLY_TEXT: &str = "fixture TLS reply";
const MAX_TOKENS: u32 = 128;
const RESPONSE: &str = concat!(
    "event: message_start\r\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"role\":\"assistant\",\"model\":\"fixture-anthropic\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\r\n\r\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"fixture TLS reply\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":4}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
);
// Fixed PUBLIC synthetic test key split across actual SSE deltas. Never use
// actual user credentials or expose this fixture mode to ordinary transport.
const CREDENTIAL_ECHO_RESPONSE: &str = concat!(
    "event: message_start\r\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"role\":\"assistant\",\"model\":\"fixture-anthropic\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\r\n\r\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"prefix pixh-anthropic-\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"fixture-only suffix\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":4}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsFixtureError {
    Certificate,
    Bind,
    Thread,
    NoRequest,
    Wire,
    ExtraConnection,
}
impl std::fmt::Display for TlsFixtureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "owned synthetic TLS fixture refused: {self:?}")
    }
}
impl std::error::Error for TlsFixtureError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TlsFixtureReceipt {
    pub actual_posts: u8,
    pub request_sha256: [u8; 32],
    pub tls_request_verified: bool,
    pub no_second_connection: bool,
}

fn der(hex: &str) -> Result<Vec<u8>, TlsFixtureError> {
    fn nibble(value: u8) -> Option<u8> {
        match value {
            b'0'..=b'9' => Some(value - b'0'),
            b'a'..=b'f' => Some(value - b'a' + 10),
            _ => None,
        }
    }
    if !hex.len().is_multiple_of(2) {
        return Err(TlsFixtureError::Certificate);
    }
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let a = nibble(pair[0]).ok_or(TlsFixtureError::Certificate)?;
            let b = nibble(pair[1]).ok_or(TlsFixtureError::Certificate)?;
            Ok((a << 4) | b)
        })
        .collect()
}

fn expected_request() -> Result<Vec<u8>, TlsFixtureError> {
    expected_fixed_request(false)
}
fn expected_fixed_request(after_denial: bool) -> Result<Vec<u8>, TlsFixtureError> {
    let model = ModelId::new(MODEL).map_err(|_| TlsFixtureError::Wire)?;
    let rows = [
        Message {
            role: Role::User,
            text: QUESTION,
        },
        Message {
            role: Role::User,
            text: NEXT_QUESTION,
        },
    ];
    let count = if after_denial { 2 } else { 1 };
    let body = anthropic::request_body(&model, &rows[..count], MAX_TOKENS)
        .map_err(|_| TlsFixtureError::Wire)?;
    request_bytes(&body).map_err(|_| TlsFixtureError::Wire)
}

struct ExactResolver {
    listener: Arc<TcpListener>,
}
impl Resolve for ExactResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let exact = name.as_str() == HOST
            && self
                .listener
                .local_addr()
                .is_ok_and(|addr| addr.ip() == Ipv4Addr::LOCALHOST && addr.port() != 0);
        Box::pin(async move {
            if !exact {
                return Err(Box::new(io::Error::other("fixture resolver refused"))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(std::iter::once(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))) as Addrs)
        })
    }
}

pub(super) struct FixtureGuard {
    listener: Arc<TcpListener>,
    endpoint: String,
    body_sha256: [u8; 32],
    claimed: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}
impl FixtureGuard {
    pub(super) fn claim(&self, endpoint: &Endpoint, key: &str, body: &[u8]) -> Result<(), Failure> {
        if self.stopped.load(Ordering::Acquire)
            || endpoint.canonical_url().as_str() != self.endpoint
            || key != KEY
            || <[u8; 32]>::from(Sha256::digest(body)) != self.body_sha256
            || !self.listener.local_addr().is_ok_and(|addr| {
                addr.ip() == Ipv4Addr::LOCALHOST
                    && Some(addr.port()) == endpoint.canonical_url().port()
            })
        {
            return Err(Failure::before(FailureKind::DestinationDenied));
        }
        self.claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Failure::before(FailureKind::DestinationDenied))?;
        Ok(())
    }
}

/// Move-only factory for exactly one owned listener. The resulting client
/// contains only synthetic local trust and refuses every other egress path.
pub struct OwnedAnthropicTlsTransport {
    guard: FixtureGuard,
}
impl OwnedAnthropicTlsTransport {
    pub fn destination(&self) -> &str {
        &self.guard.endpoint
    }
    /// Known PUBLIC synthetic key only, no caller key input or readback.
    pub fn synthetic_credential(&self) -> FreshAnthropicCredential {
        FreshAnthropicCredential::from_native_input(KEY.to_owned())
    }
    pub fn model(&self) -> &'static str {
        MODEL
    }
    pub fn question(&self) -> &'static str {
        QUESTION
    }
    pub fn max_tokens(&self) -> u32 {
        MAX_TOKENS
    }
    pub fn build(self, timeouts: Timeouts) -> Result<Transport, Failure> {
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from(der(ROOT_DER).map_err(|_| {
                Failure::before(FailureKind::ClientInitialization)
            })?))
            .map_err(|_| Failure::before(FailureKind::ClientInitialization))?;
        if self.guard.stopped.load(Ordering::Acquire) {
            return Err(Failure::before(FailureKind::DestinationDenied));
        }
        let resolver = ExactResolver {
            listener: Arc::clone(&self.guard.listener),
        };
        let mut transport = Transport::with_roots_and_resolver(timeouts, resolver, roots)?;
        transport.fixture = Some(self.guard);
        Ok(transport)
    }
}

#[derive(Clone, Copy)]
enum FixtureScenario {
    Ordinary,
    AfterDenial,
    CredentialEcho,
}
pub struct OwnedAnthropicTlsFixture {
    destination: String,
    after_denial: bool,
    factory: Option<OwnedAnthropicTlsTransport>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<TlsFixtureReceipt, TlsFixtureError>>>,
}
impl OwnedAnthropicTlsFixture {
    pub fn start() -> Result<Self, TlsFixtureError> {
        Self::start_fixed(FixtureScenario::Ordinary)
    }
    /// Separate fixed synthetic case: first saved user was denied, then a
    /// new explicit user message. No arbitrary body or credential input.
    pub fn start_after_denial() -> Result<Self, TlsFixtureError> {
        Self::start_fixed(FixtureScenario::AfterDenial)
    }
    /// Fixed malicious-provider response reflecting the public synthetic
    /// key; same one owned TLS endpoint/request and no arbitrary input.
    pub fn start_credential_echo() -> Result<Self, TlsFixtureError> {
        Self::start_fixed(FixtureScenario::CredentialEcho)
    }
    fn start_fixed(scenario: FixtureScenario) -> Result<Self, TlsFixtureError> {
        let after_denial = matches!(scenario, FixtureScenario::AfterDenial);
        let response = if matches!(scenario, FixtureScenario::CredentialEcho) {
            CREDENTIAL_ECHO_RESPONSE
        } else {
            RESPONSE
        };
        let certificate = CertificateDer::from(der(LEAF_DER)?);
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der(PUBLIC_FIXTURE_LEAF_KEY_DER)?));
        #[allow(
            deprecated,
            reason = "same explicit Ring provider as the existing exact client"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|_| TlsFixtureError::Certificate)?
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .map_err(|_| TlsFixtureError::Certificate)?;
        let listener = Arc::new(
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| TlsFixtureError::Bind)?,
        );
        listener
            .set_nonblocking(true)
            .map_err(|_| TlsFixtureError::Bind)?;
        let addr = listener.local_addr().map_err(|_| TlsFixtureError::Bind)?;
        if addr.ip() != Ipv4Addr::LOCALHOST || addr.port() == 0 {
            return Err(TlsFixtureError::Bind);
        }
        let destination = format!("https://{HOST}:{}{PATH}", addr.port());
        let body = if after_denial {
            expected_fixed_request(true)?
        } else {
            expected_request()?
        };
        let body_sha256 = Sha256::digest(&body).into();
        let claimed = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let factory = OwnedAnthropicTlsTransport {
            guard: FixtureGuard {
                listener: Arc::clone(&listener),
                endpoint: destination.clone(),
                body_sha256,
                claimed: Arc::clone(&claimed),
                stopped: Arc::clone(&stopped),
            },
        };
        let thread_stopped = Arc::clone(&stopped);
        let port = addr.port();
        let thread = thread::Builder::new()
            .name("pixh-owned-anthropic-tls-fixture".into())
            .spawn(move || {
                serve(
                    listener,
                    Arc::new(tls),
                    port,
                    &body,
                    response,
                    &claimed,
                    &thread_stopped,
                )
            })
            .map_err(|_| TlsFixtureError::Thread)?;
        Ok(Self {
            destination,
            after_denial,
            factory: Some(factory),
            stopped,
            thread: Some(thread),
        })
    }
    pub fn destination(&self) -> &str {
        &self.destination
    }
    pub fn model(&self) -> &'static str {
        MODEL
    }
    pub fn question(&self) -> &'static str {
        QUESTION
    }
    pub fn followup_question(&self) -> Option<&'static str> {
        self.after_denial.then_some(NEXT_QUESTION)
    }
    pub fn reply_text(&self) -> &'static str {
        REPLY_TEXT
    }
    pub fn max_tokens(&self) -> u32 {
        MAX_TOKENS
    }
    pub fn take_transport(&mut self) -> Result<OwnedAnthropicTlsTransport, TlsFixtureError> {
        self.factory.take().ok_or(TlsFixtureError::Wire)
    }
    pub fn finish(mut self) -> Result<TlsFixtureReceipt, TlsFixtureError> {
        self.thread
            .take()
            .ok_or(TlsFixtureError::Thread)?
            .join()
            .map_err(|_| TlsFixtureError::Thread)?
    }
}
impl Drop for OwnedAnthropicTlsFixture {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn verify_request(
    stream: &mut rustls::StreamOwned<rustls::ServerConnection, TcpStream>,
    port: u16,
    expected: &[u8],
) -> Result<(), TlsFixtureError> {
    // Strictly bounded fixture HTTP/1.1 request. No raw request/header/key
    // is ever logged or returned, only a fixed error.
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut chunk).map_err(|_| TlsFixtureError::Wire)?;
        if n == 0 || raw.len().checked_add(n).is_none_or(|len| len > 32_768) {
            return Err(TlsFixtureError::Wire);
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(i) = raw.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let headers = std::str::from_utf8(&raw[..header_end - 4]).map_err(|_| TlsFixtureError::Wire)?;
    let mut lines = headers.split("\r\n");
    if lines.next() != Some("POST /v1/messages HTTP/1.1") {
        return Err(TlsFixtureError::Wire);
    }
    let mut fields = std::collections::BTreeMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(TlsFixtureError::Wire)?;
        if fields
            .insert(name.to_ascii_lowercase(), value.trim())
            .is_some()
        {
            return Err(TlsFixtureError::Wire);
        }
    }
    let host = format!("{HOST}:{port}");
    if fields.get("host") != Some(&host.as_str())
        || fields.get("x-api-key") != Some(&KEY)
        || fields.get("anthropic-version") != Some(&anthropic::API_VERSION)
        || fields.contains_key("authorization")
        || fields.contains_key("transfer-encoding")
        || fields
            .get("content-length")
            .and_then(|s| s.parse::<usize>().ok())
            != Some(expected.len())
    {
        return Err(TlsFixtureError::Wire);
    }
    let end = header_end
        .checked_add(expected.len())
        .ok_or(TlsFixtureError::Wire)?;
    while raw.len() < end {
        let n = stream.read(&mut chunk).map_err(|_| TlsFixtureError::Wire)?;
        if n == 0 || raw.len().checked_add(n).is_none_or(|len| len > end) {
            return Err(TlsFixtureError::Wire);
        }
        raw.extend_from_slice(&chunk[..n]);
    }
    if raw.len() != end || &raw[header_end..] != expected {
        return Err(TlsFixtureError::Wire);
    }
    Ok(())
}

fn serve(
    listener: Arc<TcpListener>,
    tls: Arc<rustls::ServerConfig>,
    port: u16,
    body: &[u8],
    response: &'static str,
    claimed: &AtomicBool,
    stopped: &AtomicBool,
) -> Result<TlsFixtureReceipt, TlsFixtureError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let socket = loop {
        if stopped.load(Ordering::Acquire) || std::time::Instant::now() >= deadline {
            return Err(TlsFixtureError::NoRequest);
        }
        match listener.accept() {
            Ok((socket, peer)) => {
                if !peer.ip().is_loopback() || !claimed.load(Ordering::Acquire) {
                    return Err(TlsFixtureError::Wire);
                }
                break socket;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(_) => return Err(TlsFixtureError::Wire),
        }
    };
    socket
        .set_nonblocking(false)
        .map_err(|_| TlsFixtureError::Wire)?;
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|_| TlsFixtureError::Wire)?;
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|_| TlsFixtureError::Wire)?;
    let connection =
        rustls::ServerConnection::new(tls).map_err(|_| TlsFixtureError::Certificate)?;
    let mut stream = rustls::StreamOwned::new(connection, socket);
    verify_request(&mut stream, port, body)?;
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).map_err(|_| TlsFixtureError::Wire)?;
    stream.flush().map_err(|_| TlsFixtureError::Wire)?;
    stream.conn.send_close_notify();
    stream.flush().map_err(|_| TlsFixtureError::Wire)?;
    drop(stream);
    let deadline = std::time::Instant::now() + Duration::from_millis(200);
    loop {
        match listener.accept() {
            Ok(_) => return Err(TlsFixtureError::ExtraConnection),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => return Err(TlsFixtureError::Wire),
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(TlsFixtureReceipt {
        actual_posts: 1,
        request_sha256: Sha256::digest(body).into(),
        tls_request_verified: true,
        no_second_connection: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{
        ProfileId, ProfileVersion,
        protocol::{
            AnthropicBoundOwner, AnthropicExecutionOutcome, CredentialPolicy, CurrentRoute,
            ProfileDraft, Protocol,
        },
    };

    #[tokio::test]
    async fn exact_owned_tls_fixture_refuses_wrong_route_body_key_and_second_post() {
        let mut fixture = OwnedAnthropicTlsFixture::start().unwrap();
        let factory = fixture.take_transport().unwrap();
        let credential = factory.synthetic_credential();
        assert!(fixture.take_transport().is_err());
        let transport = factory.build(Timeouts::default()).unwrap();
        let exact = Endpoint::https(fixture.destination()).unwrap();
        let wrong = Endpoint::https("https://other.invalid/v1/messages").unwrap();
        let cancellation = Cancellation::new();
        let wrong_body = request_bytes(
            &anthropic::request_body(
                &ModelId::new(MODEL).unwrap(),
                &[Message {
                    role: Role::User,
                    text: "not approved fixture text",
                }],
                MAX_TOKENS,
            )
            .unwrap(),
        )
        .unwrap();
        for (endpoint, key, bytes) in [
            (&wrong, KEY, expected_request().unwrap()),
            (
                &exact,
                "different-public-fixture-key",
                expected_request().unwrap(),
            ),
            (&exact, KEY, wrong_body),
        ] {
            let failure = transport
                .stream_anthropic_messages(endpoint, key, bytes, &cancellation, |_| {})
                .await
                .unwrap_err();
            assert_eq!(failure.kind, FailureKind::DestinationDenied);
            assert_eq!(failure.delivery, Delivery::NotAttempted);
        }
        // No normal OpenAI or probe client egress is available on this transport.
        let body = serde_json::json!({"model": MODEL, "messages":[{"role":"user","content":QUESTION}], "stream":true});
        let failure = transport
            .stream(&exact, None, &body, &cancellation, |_| {})
            .await
            .unwrap_err();
        assert_eq!(failure.kind, FailureKind::DestinationDenied);
        assert!(transport.ordinary_request_guard().is_err());

        let version = ProfileVersion::new(ProfileId::from_raw(1).unwrap(), 3).unwrap();
        let model = ModelId::new(MODEL).unwrap();
        let current = CurrentRoute {
            scope: version,
            protocol: Protocol::AnthropicMessages,
            credential_policy: CredentialPolicy::FreshAnthropicApiKey,
            destination: fixture.destination(),
            model: &model,
        };
        let binding = ProfileDraft::https(
            current.protocol,
            current.destination,
            MODEL,
            current.credential_policy,
        )
        .unwrap()
        .bind_after_native_approval(version)
        .unwrap();
        let owner = AnthropicBoundOwner::activate_https_after_native_approval(
            binding, &current, credential,
        )
        .unwrap();
        let context = [7; 32];
        let mut challenge = owner
            .dispatch_challenge(
                &current,
                context,
                &model,
                &[Message {
                    role: Role::User,
                    text: QUESTION,
                }],
                MAX_TOKENS,
            )
            .unwrap();
        let expectation = owner
            .take_completion_expectation(&mut challenge, &current, context)
            .unwrap();
        let result = owner
            .execute_bound_after_native_approval(
                challenge,
                &current,
                context,
                &transport,
                &cancellation,
            )
            .await;
        let AnthropicExecutionOutcome::Completed(evidence) = result else {
            panic!("actual TLS fixture terminal evidence missing");
        };
        assert!(expectation.matches_completion(&evidence));
        assert_eq!(evidence.body(), REPLY_TEXT);
        let failure = transport
            .stream_anthropic_messages(
                &exact,
                KEY,
                expected_request().unwrap(),
                &cancellation,
                |_| {},
            )
            .await
            .unwrap_err();
        assert_eq!(failure.kind, FailureKind::DestinationDenied);
        assert_eq!(failure.delivery, Delivery::NotAttempted);
        let proof = fixture.finish().unwrap();
        assert_eq!(proof.actual_posts, 1);
        assert!(proof.tls_request_verified && proof.no_second_connection);
        assert_eq!(proof.request_sha256, expectation.request_sha256());
    }
}
