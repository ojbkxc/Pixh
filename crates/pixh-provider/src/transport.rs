//! Shared async HTTP transport for Chat Completions SSE.
//! No retry/failover, redirect, automatic proxy or credential logging. Only
//! admitted HTTPS endpoints (or explicit literal loopback HTTP) may receive
//! a request. The caller owns endpoint authorization and credential custody.
use crate::{
    DecodeError, Decoder, Event,
    endpoint_admission::{PublicResolver, public_host},
};
use reqwest::{Client, Url, header};
use serde_json::Value;
use std::{future::Future, io, net::IpAddr, time::Duration};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

#[cfg(feature = "anthropic-worker-tls-fixture")]
mod tls_fixture;
#[cfg(feature = "anthropic-worker-tls-fixture")]
mod tls_fixture_material;
#[cfg(feature = "anthropic-worker-tls-fixture")]
pub use tls_fixture::{
    OwnedAnthropicTlsFixture, OwnedAnthropicTlsTransport, TlsFixtureError, TlsFixtureReceipt,
};

const MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_WALL_TIME: Duration = Duration::from_secs(900);
#[cfg(test)]
pub(crate) const ANTHROPIC_FIXTURE_KEY: &str = "pixh-anthropic-fixture-only";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    pub connect: Duration,
    /// Maximum wait for response headers or next body chunk.
    pub idle: Duration,
    pub overall: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            idle: Duration::from_secs(60),
            overall: Duration::from_secs(300),
        }
    }
}

impl Timeouts {
    fn valid(self) -> bool {
        !self.connect.is_zero()
            && self.connect <= self.idle
            && self.idle <= self.overall
            && self.overall <= MAX_WALL_TIME
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    NotAttempted,
    /// A POST was admitted to the HTTP client. It may have reached the service
    /// even if no response arrived. Never automatically retry on this basis.
    MayHaveReachedProvider,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    InvalidConfiguration,
    InvalidEndpoint,
    DestinationDenied,
    InvalidRequest,
    InvalidCredential,
    ClientInitialization,
    Cancelled,
    ConnectTimeout,
    IdleTimeout,
    OverallTimeout,
    Transport,
    HttpStatus(u16),
    InvalidContentType,
    ResponseTooLarge,
    Decode(DecodeError),
    AnthropicDecode(crate::anthropic::Error),
    #[cfg(all(
        feature = "project-tool-response",
        any(test, feature = "persisted-activation")
    ))]
    ProjectToolDecode(crate::project_tool::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub delivery: Delivery,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} ({:?})", self.kind, self.delivery)
    }
}
impl std::error::Error for Failure {}

impl Failure {
    pub(crate) fn before(kind: FailureKind) -> Self {
        Self {
            kind,
            delivery: Delivery::NotAttempted,
        }
    }
    pub(crate) fn after(kind: FailureKind) -> Self {
        Self {
            kind,
            delivery: Delivery::MayHaveReachedProvider,
        }
    }
}

/// No Debug implementation: a supplied endpoint can contain private data.
pub struct Endpoint(Url);
impl Endpoint {
    // No public raw URL getter. Only the native registry consent view may
    // disclose its canonical scheme/host/port/path to the trusted owner.
    pub(crate) fn canonical_url(&self) -> &Url {
        &self.0
    }
    pub fn https(url: &str) -> Result<Self, Failure> {
        Self::parse(url, false)
    }

    /// Explicit local-only transport. DNS names such as localhost are refused:
    /// the URL must contain a literal IPv4 or IPv6 loopback address.
    pub fn loopback_http(url: &str) -> Result<Self, Failure> {
        Self::parse(url, true)
    }

    /// Product local-model mode is more specific than the existing legacy
    /// loopback test/transport constructor. The user chooses this mode and
    /// enters the exact literal URL, including a nondefault port and path.
    /// Do not silently normalize alternate address forms or guess a route.
    pub fn local_model_http(input: &str) -> Result<Self, Failure> {
        let endpoint = Self::loopback_http(input)?;
        let url = endpoint.canonical_url();
        if url.as_str() != input
            || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
            || url.port().is_none()
            || url.path() == "/"
        {
            return Err(Failure::before(FailureKind::InvalidEndpoint));
        }
        Ok(endpoint)
    }

    fn parse(input: &str, local: bool) -> Result<Self, Failure> {
        let invalid = || Failure::before(FailureKind::InvalidEndpoint);
        if input.len() > 4096
            || input.trim() != input
            || input.bytes().any(|b| b.is_ascii_control() || b == b'\\')
        {
            return Err(invalid());
        }
        let url = Url::parse(input).map_err(|_| invalid())?;
        let host = url.host_str().ok_or_else(invalid)?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || host.is_empty()
            || url.port() == Some(0)
        {
            return Err(invalid());
        }
        let accepted = if local {
            url.scheme() == "http"
                && host
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        } else {
            url.scheme() == "https" && public_host(host)
        };
        if !accepted {
            return Err(invalid());
        }
        Ok(Self(url))
    }
}

/// Explicit reusable cancellation signal for one logical request. A caller
/// should create a fresh signal for every independently authorized request.
#[derive(Clone)]
pub struct Cancellation(watch::Sender<bool>);
impl Default for Cancellation {
    fn default() -> Self {
        Self(watch::channel(false).0)
    }
}
impl Cancellation {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }
    pub(crate) async fn cancelled(&self) {
        let mut rx = self.0.subscribe();
        let _ = rx.wait_for(|flag| *flag).await;
    }
    pub(crate) fn subscribe(&self) -> watch::Receiver<bool> {
        self.0.subscribe()
    }
}

struct Limited(Vec<u8>);
impl io::Write for Limited {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_REQUEST_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other("request limit"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Only the actual validated streaming serializer can construct this
// move-only payload; no public byte constructor or request accessor.
pub(crate) struct PreparedRequestBody(Vec<u8>);

impl PreparedRequestBody {
    pub(crate) fn from_request(request: &Value) -> Result<Self, Failure> {
        request_bytes(request).map(Self)
    }

    pub(crate) fn sha256(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        Sha256::digest(&self.0).into()
    }
}

#[cfg(test)]
std::thread_local! {
    static REQUEST_SERIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn test_request_serializations() -> usize {
    REQUEST_SERIALIZATIONS.with(std::cell::Cell::get)
}

pub(crate) fn request_bytes(request: &Value) -> Result<Vec<u8>, Failure> {
    if !request.is_object() || request.get("stream").and_then(Value::as_bool) != Some(true) {
        return Err(Failure::before(FailureKind::InvalidRequest));
    }
    #[cfg(test)]
    REQUEST_SERIALIZATIONS.with(|n| n.set(n.get() + 1));
    let mut body = Limited(Vec::new());
    serde_json::to_writer(&mut body, request)
        .map_err(|_| Failure::before(FailureKind::InvalidRequest))?;
    Ok(body.0)
}

pub(crate) fn bearer_header(key: &str) -> Result<header::HeaderValue, Failure> {
    if !crate::custody::valid_bearer(key) {
        return Err(Failure::before(FailureKind::InvalidCredential));
    }
    // Scrub the temporary owned formatted header; the request's header copy
    // is still controlled by the HTTP stack, not by credential custody.
    let formatted = zeroize::Zeroizing::new(format!("Bearer {key}"));
    let mut value = header::HeaderValue::from_str(&formatted)
        .map_err(|_| Failure::before(FailureKind::InvalidCredential))?;
    value.set_sensitive(true);
    Ok(value)
}

pub(crate) fn anthropic_key_header(api_key: &str) -> Result<header::HeaderValue, Failure> {
    if !crate::custody::valid_bearer(api_key) {
        return Err(Failure::before(FailureKind::InvalidCredential));
    }
    let mut value = header::HeaderValue::from_str(api_key)
        .map_err(|_| Failure::before(FailureKind::InvalidCredential))?;
    value.set_sensitive(true);
    Ok(value)
}

fn auth_header(key: Option<&str>) -> Result<Option<header::HeaderValue>, Failure> {
    key.map(bearer_header).transpose()
}

/// The client pools connections; there is no process-per-stream or
/// platform-specific HTTP implementation.
pub struct Transport {
    client: Client,
    timeouts: Timeouts,
    #[cfg(feature = "anthropic-worker-tls-fixture")]
    fixture: Option<tls_fixture::FixtureGuard>,
}

/// The HTTP body driver owns framing lifecycle, cancellation and error
/// attribution, while the protocol decoder alone defines event semantics.
/// A protocol implementation cannot construct or change its HTTP destination.
trait BodyDecoder {
    type Event;
    fn feed_body(&mut self, chunk: &[u8], emit: impl FnMut(Self::Event))
    -> Result<(), FailureKind>;
    fn finish_body(&mut self) -> Result<(), FailureKind>;
    fn cancel_body(&mut self);
}
impl BodyDecoder for Decoder {
    type Event = Event;
    fn feed_body(&mut self, chunk: &[u8], emit: impl FnMut(Event)) -> Result<(), FailureKind> {
        self.feed(chunk, emit).map_err(FailureKind::Decode)
    }
    fn finish_body(&mut self) -> Result<(), FailureKind> {
        self.eof().map_err(FailureKind::Decode)
    }
    fn cancel_body(&mut self) {
        self.cancel();
    }
}
impl BodyDecoder for crate::anthropic::StreamingDecoder {
    type Event = crate::anthropic::Event;
    fn feed_body(
        &mut self,
        chunk: &[u8],
        emit: impl FnMut(Self::Event),
    ) -> Result<(), FailureKind> {
        self.feed(chunk, emit).map_err(FailureKind::AnthropicDecode)
    }
    fn finish_body(&mut self) -> Result<(), FailureKind> {
        self.eof().map_err(FailureKind::AnthropicDecode)
    }
    fn cancel_body(&mut self) {
        self.cancel();
    }
}

#[cfg(all(
    feature = "project-tool-response",
    any(test, feature = "persisted-activation")
))]
impl BodyDecoder for crate::project_tool::ProjectToolDecoder {
    type Event = ();
    fn feed_body(&mut self, chunk: &[u8], _emit: impl FnMut(())) -> Result<(), FailureKind> {
        self.feed(chunk).map_err(FailureKind::ProjectToolDecode)
    }
    fn finish_body(&mut self) -> Result<(), FailureKind> {
        self.check_eof().map_err(FailureKind::ProjectToolDecode)
    }
    fn cancel_body(&mut self) {
        self.cancel();
    }
}
impl Transport {
    pub fn new(timeouts: Timeouts) -> Result<Self, Failure> {
        Self::with_resolver(timeouts, PublicResolver::system())
    }

    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    pub(crate) fn timeouts(&self) -> Timeouts {
        self.timeouts
    }

    fn with_resolver(timeouts: Timeouts, resolver: PublicResolver) -> Result<Self, Failure> {
        if !timeouts.valid() {
            return Err(Failure::before(FailureKind::InvalidConfiguration));
        }
        // Normal public trust and resolver remain exactly as before.
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Self::with_roots_and_resolver(timeouts, resolver, roots)
    }

    // Private shared client construction. The only alternate roots/resolver
    // are an explicitly compiled owned synthetic loopback TLS fixture.
    fn with_roots_and_resolver(
        timeouts: Timeouts,
        resolver: impl reqwest::dns::Resolve + 'static,
        roots: rustls::RootCertStore,
    ) -> Result<Self, Failure> {
        if !timeouts.valid() {
            return Err(Failure::before(FailureKind::InvalidConfiguration));
        }
        // reqwest 0.13 has no WebPKI-only feature. Provide an explicit pinned
        // rustls config instead of accepting OS roots or adding a second TLS
        // backend. Ring is selected per client, not globally.
        // Ring is already shared by PIXH's other dependencies. Rustls 0.23.49
        // warns because this provider has no post-quantum algorithms, not
        // because conventional verified TLS 1.2/1.3 is disabled. Revisit
        // provider selection once a single PQ backend is selected for PIXH.
        #[allow(
            deprecated,
            reason = "explicit shared Ring provider; no post-quantum claim"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|_| Failure::before(FailureKind::ClientInitialization))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let client = Client::builder()
            .tls_backend_preconfigured(tls)
            .connect_timeout(timeouts.connect)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .dns_resolver(resolver)
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .http1_only()
            .pool_max_idle_per_host(4)
            .build()
            .map_err(|_| Failure::before(FailureKind::ClientInitialization))?;
        Ok(Self {
            client,
            timeouts,
            #[cfg(feature = "anthropic-worker-tls-fixture")]
            fixture: None,
        })
    }

    /// The alternate owned fixture client is never an ordinary GET/OpenAI/
    /// project transport. Reject before constructing any outbound request.
    pub(crate) fn ordinary_request_guard(&self) -> Result<(), Failure> {
        #[cfg(feature = "anthropic-worker-tls-fixture")]
        if self.fixture.is_some() {
            return Err(Failure::before(FailureKind::DestinationDenied));
        }
        Ok(())
    }

    /// Returns success only on valid stream terminal marker followed by clean
    /// HTTP body EOF, under all bounds. Event::Done is observation, not proof
    /// of successful transport completion. The event callback must be quick
    /// and nonblocking. Cancellation drops the in-flight client future/body;
    /// it does not prove that a remote provider stopped execution or billing.
    pub async fn stream(
        &self,
        endpoint: &Endpoint,
        key: Option<&str>,
        request: &Value,
        cancellation: &Cancellation,
        emit: impl FnMut(Event),
    ) -> Result<(), Failure> {
        if cancellation.is_cancelled() {
            return Err(Failure::before(FailureKind::Cancelled));
        }
        let body = request_bytes(request)?;
        self.stream_serialized(endpoint, key, body, cancellation, emit)
            .await
    }

    /// Only internal text PreparedExecution callers may move the original
    /// approved bytes. Public direct streams keep their existing serializer.
    pub(crate) async fn stream_prepared(
        &self,
        endpoint: &Endpoint,
        key: Option<&str>,
        prepared: PreparedRequestBody,
        cancellation: &Cancellation,
        emit: impl FnMut(Event),
    ) -> Result<(), Failure> {
        if cancellation.is_cancelled() {
            return Err(Failure::before(FailureKind::Cancelled));
        }
        self.stream_serialized(endpoint, key, prepared.0, cancellation, emit)
            .await
    }

    async fn stream_serialized(
        &self,
        endpoint: &Endpoint,
        key: Option<&str>,
        body: Vec<u8>,
        cancellation: &Cancellation,
        emit: impl FnMut(Event),
    ) -> Result<(), Failure> {
        self.ordinary_request_guard()?;
        let auth = auth_header(key)?;
        let mut builder = self.post_sse(endpoint, body);
        if let Some(auth) = auth {
            builder = builder.header(header::AUTHORIZATION, auth);
        }
        self.drive_body(builder, cancellation, &mut Decoder::new(), emit)
            .await
    }

    fn post_sse(&self, endpoint: &Endpoint, body: Vec<u8>) -> reqwest::RequestBuilder {
        self.client
            .post(endpoint.0.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "text/event-stream")
            .body(body)
    }

    /// Streams an Anthropic Messages SSE response over an already-admitted
    /// HTTPS or explicit loopback-only `Endpoint` whose path ends with
    /// `/messages`. Sends `x-api-key` (marked sensitive) and
    /// `anthropic-version: 2023-06-01`, with no redirects or auto-retries.
    pub async fn stream_anthropic_messages(
        &self,
        endpoint: &Endpoint,
        api_key: &str,
        prepared_bytes: Vec<u8>,
        cancellation: &Cancellation,
        emit: impl FnMut(crate::anthropic::Event),
    ) -> Result<crate::anthropic::Usage, Failure> {
        if cancellation.is_cancelled() {
            return Err(Failure::before(FailureKind::Cancelled));
        }
        // Re-verify endpoint admission so only public HTTPS or explicit literal
        // loopback HTTP destinations can ever receive an Anthropic API key.
        let url = endpoint.canonical_url();
        match url.scheme() {
            "https" => {
                Endpoint::https(url.as_str())?;
            }
            "http" => {
                Endpoint::loopback_http(url.as_str())?;
            }
            _ => {
                return Err(Failure::before(FailureKind::InvalidEndpoint));
            }
        }
        if !url.path().ends_with("/messages") {
            return Err(Failure::before(FailureKind::InvalidEndpoint));
        }
        if prepared_bytes.is_empty() || prepared_bytes.len() > MAX_REQUEST_BYTES {
            return Err(Failure::before(FailureKind::InvalidRequest));
        }
        // Low-level legacy callers cannot bypass the exact text-only body
        // grammar with arbitrary JSON. Native typed plans use these bytes.
        crate::anthropic::validate_request_bytes(&prepared_bytes)
            .map_err(|_| Failure::before(FailureKind::InvalidRequest))?;
        #[cfg(feature = "anthropic-worker-tls-fixture")]
        if let Some(guard) = &self.fixture {
            // Exact reserved host, owned port/path, fixed synthetic key and
            // single approved POST. No other request reaches this client.
            guard.claim(endpoint, api_key, &prepared_bytes)?;
        }
        let key = anthropic_key_header(api_key)?;
        let builder = self
            .post_sse(endpoint, prepared_bytes)
            .header(crate::anthropic::KEY_HEADER, key)
            .header(
                crate::anthropic::VERSION_HEADER,
                crate::anthropic::API_VERSION,
            );
        let mut decoder = crate::anthropic::StreamingDecoder::new();
        self.drive_body(builder, cancellation, &mut decoder, emit)
            .await?;
        decoder.verified_usage().ok_or_else(|| {
            Failure::after(FailureKind::AnthropicDecode(
                crate::anthropic::Error::Incomplete,
            ))
        })
    }

    /// Private literal-loopback synthetic fixture only. This API and its
    /// protocol-specific authentication header are absent in normal builds.
    /// No caller can use it for HTTPS, DNS/LAN or real provider credentials.
    #[cfg(test)]
    pub(crate) async fn stream_anthropic_fixture(
        &self,
        endpoint: &Endpoint,
        fixture_key: &str,
        prepared_bytes: Vec<u8>,
        cancellation: &Cancellation,
        emit: impl FnMut(crate::anthropic::Event),
    ) -> Result<crate::anthropic::Usage, Failure> {
        if cancellation.is_cancelled() {
            return Err(Failure::before(FailureKind::Cancelled));
        }
        // Reuse the existing, literal-loopback-only admission gate without
        // an implicit exception in the HTTPS path.
        Endpoint::loopback_http(endpoint.canonical_url().as_str())?;
        // Deliberately accept the fixed fixture key only. There is no real API
        // key input, no Bearer reuse or arbitrary header selection.
        if fixture_key != ANTHROPIC_FIXTURE_KEY {
            return Err(Failure::before(FailureKind::InvalidCredential));
        }
        self.stream_anthropic_messages(endpoint, fixture_key, prepared_bytes, cancellation, emit)
            .await
    }

    /// Test-only anonymous literal-loopback request. No product registry,
    /// arbitrary request, credential, local IO, or external dispatch API.
    #[cfg(all(test, feature = "project-tool-response"))]
    pub(crate) async fn stream_project_tool_fixture(
        &self,
        endpoint: &Endpoint,
        cancellation: &Cancellation,
    ) -> Result<crate::project_tool::ParsedCall, Failure> {
        self.stream_project_tool_prepared_loopback(
            endpoint,
            &project_tool_fixture_request(),
            cancellation,
        )
        .await
    }

    /// Private exact anonymous loopback body driver. Compiled for the
    /// private registry proof boundary, not exposed to runtime/renderer;
    /// no arbitrary endpoint, credential, public HTTPS or continuation.
    #[cfg(all(
        feature = "project-tool-response",
        any(test, feature = "persisted-activation")
    ))]
    pub(crate) async fn stream_project_tool_prepared_loopback(
        &self,
        endpoint: &Endpoint,
        prepared: &crate::project_tool::InitialProjectRequest,
        cancellation: &Cancellation,
    ) -> Result<crate::project_tool::ParsedCall, Failure> {
        use sha2::{Digest, Sha256};
        if cancellation.is_cancelled() {
            return Err(Failure::before(FailureKind::Cancelled));
        }
        Endpoint::loopback_http(endpoint.canonical_url().as_str())?;
        let url = endpoint.canonical_url();
        if url.host_str() != Some("127.0.0.1")
            || url.port().is_none()
            || url.path() != "/v1/chat/completions"
        {
            return Err(Failure::before(FailureKind::InvalidEndpoint));
        }
        let body = request_bytes(prepared.request())?;
        if <[u8; 32]>::from(Sha256::digest(&body)) != prepared.request_sha256() {
            return Err(Failure::before(FailureKind::InvalidRequest));
        }
        self.stream_project_tool_serialized(endpoint, None, body, cancellation)
            .await
    }

    /// Actual product wire path, confined to a native profile with a checked
    /// transport policy. No public entrypoint or dispatch authority here.
    #[cfg(feature = "project-product-wire-preparation")]
    #[allow(dead_code)] // no actor-issued product dispatch caller yet
    pub(crate) async fn stream_product_project_tool(
        &self,
        endpoint: &Endpoint,
        key: Option<&str>,
        policy: crate::registry::ProfileSetupTransport,
        prepared: PreparedRequestBody,
        expected_sha256: [u8; 32],
        cancellation: &Cancellation,
    ) -> Result<crate::project_tool::ParsedCall, Failure> {
        if cancellation.is_cancelled() {
            return Err(Failure::before(FailureKind::Cancelled));
        }
        use crate::registry::ProfileSetupTransport;
        let admitted = match policy {
            ProfileSetupTransport::PublicHttps => {
                Endpoint::https(endpoint.canonical_url().as_str())?
            }
            ProfileSetupTransport::LocalLoopbackAnonymous => {
                if key.is_some() {
                    return Err(Failure::before(FailureKind::InvalidCredential));
                }
                Endpoint::local_model_http(endpoint.canonical_url().as_str())?
            }
        };
        if admitted.canonical_url() != endpoint.canonical_url()
            || expected_sha256 == [0; 32]
            || prepared.sha256() != expected_sha256
        {
            return Err(Failure::before(FailureKind::InvalidRequest));
        }
        self.stream_project_tool_serialized(endpoint, key, prepared.0, cancellation)
            .await
    }

    #[cfg(all(
        feature = "project-tool-response",
        any(test, feature = "persisted-activation")
    ))]
    async fn stream_project_tool_serialized(
        &self,
        endpoint: &Endpoint,
        key: Option<&str>,
        body: Vec<u8>,
        cancellation: &Cancellation,
    ) -> Result<crate::project_tool::ParsedCall, Failure> {
        self.ordinary_request_guard()?;
        let auth = auth_header(key)?;
        let mut builder = self.post_sse(endpoint, body);
        if let Some(auth) = auth {
            builder = builder.header(header::AUTHORIZATION, auth);
        }
        let mut decoder = crate::project_tool::ProjectToolDecoder::new();
        self.drive_body(builder, cancellation, &mut decoder, |_| {})
            .await?;
        decoder
            .finish()
            .map_err(|error| Failure::after(FailureKind::ProjectToolDecode(error)))
    }

    async fn drive_body<D: BodyDecoder>(
        &self,
        builder: reqwest::RequestBuilder,
        cancellation: &Cancellation,
        decoder: &mut D,
        mut emit: impl FnMut(D::Event),
    ) -> Result<(), Failure> {
        let mut cancel = cancellation.0.subscribe();
        if *cancel.borrow() {
            return Err(Failure::before(FailureKind::Cancelled));
        }
        let deadline = Instant::now() + self.timeouts.overall;
        // Conservatively ambiguous once dispatch is attempted, even on DNS or
        // timeout. Do not expose reqwest errors: their URLs can be sensitive.
        let mut response = wait(builder.send(), &mut cancel, deadline, self.timeouts.idle).await?;
        if !response.status().is_success() {
            return Err(Failure::after(FailureKind::HttpStatus(
                response.status().as_u16(),
            )));
        }
        // Content-Type is a singleton: never silently choose one of two
        // conflicting header values.
        let content_types = response.headers().get_all(header::CONTENT_TYPE);
        let mut content_types = content_types.iter();
        if !content_types
            .next()
            .and_then(|x| x.to_str().ok())
            .and_then(|x| x.split(';').next())
            .is_some_and(|x| x.trim().eq_ignore_ascii_case("text/event-stream"))
            || content_types.next().is_some()
        {
            return Err(Failure::after(FailureKind::InvalidContentType));
        }
        // Refuse a known oversized response before exposing any delta. For
        // chunked/unknown-length responses, keep the existing running cap.
        if response
            .content_length()
            .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
        {
            return Err(Failure::after(FailureKind::ResponseTooLarge));
        }
        let mut bytes = 0usize;
        // The async timeout cannot interrupt synchronous decoding or a
        // callback. Use the same cancellation priority as wait() at each
        // handoff, including multiple events from one buffered SSE record.
        let check_progress = || {
            if cancellation.is_cancelled() {
                Err(Failure::after(FailureKind::Cancelled))
            } else if Instant::now() >= deadline {
                Err(Failure::after(FailureKind::OverallTimeout))
            } else {
                Ok(())
            }
        };
        loop {
            let chunk = wait(response.chunk(), &mut cancel, deadline, self.timeouts.idle).await?;
            check_progress().inspect_err(|_| decoder.cancel_body())?;
            let Some(chunk) = chunk else {
                return decoder.finish_body().map_err(Failure::after);
            };
            if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(bytes) {
                return Err(Failure::after(FailureKind::ResponseTooLarge));
            }
            bytes += chunk.len();
            let result = decoder.feed_body(&chunk, |event| {
                if check_progress().is_ok() {
                    emit(event);
                }
            });
            check_progress().inspect_err(|_| decoder.cancel_body())?;
            result.map_err(Failure::after)?;
        }
    }
}

pub(crate) async fn wait<T>(
    operation: impl Future<Output = Result<T, reqwest::Error>>,
    cancellation: &mut watch::Receiver<bool>,
    deadline: Instant,
    idle: Duration,
) -> Result<T, Failure> {
    let idle_deadline = Instant::now() + idle;
    tokio::select! {
        biased;
        _ = cancellation.wait_for(|v| *v) => Err(Failure::after(FailureKind::Cancelled)),
        _ = sleep_until(deadline) => Err(Failure::after(FailureKind::OverallTimeout)),
        _ = sleep_until(idle_deadline) => Err(Failure::after(FailureKind::IdleTimeout)),
        result = operation => result.map_err(|e| {
            let kind = if e.is_connect() && e.is_timeout() {FailureKind::ConnectTimeout} else if e.is_dns() {FailureKind::DestinationDenied} else {FailureKind::Transport};
            Failure::after(kind)
        }),
    }
}

/// Fixed synthetic request only. The later native registry must separately
/// validate and approve exact tool definitions before production transport.
#[cfg(all(test, feature = "project-tool-response"))]
fn project_tool_fixture_request() -> crate::project_tool::InitialProjectRequest {
    crate::project_tool::InitialProjectRequest::prepare(
        serde_json::json!({"model":"fixture","messages":[{"role":"user","content":"Fixed synthetic project tool request"}],"stream":true,"n":1}),
        [1;32],
    ).expect("fixed pure tool fixture")
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Usage;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        thread,
    };

    const BODY: &str = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3}}\n\n",
        "data: [DONE]\n\n"
    );
    fn request() -> Value {
        serde_json::json!({"model":"fixture", "messages":[{"role":"user","content":"fixed"}], "stream":true})
    }
    pub(crate) fn read_request(socket: &mut TcpStream) -> (String, Value) {
        let (header, body) = read_request_bytes(socket);
        (header, serde_json::from_slice(&body).unwrap())
    }
    pub(crate) fn read_request_bytes(socket: &mut TcpStream) -> (String, Vec<u8>) {
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut data = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = socket.read(&mut buf).unwrap();
            assert!(n > 0);
            data.extend_from_slice(&buf[..n]);
            if let Some(header_end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                assert!(header_end < 4096);
                let header = String::from_utf8(data[..header_end].to_vec()).unwrap();
                let len: usize = header
                    .lines()
                    .find_map(|l| {
                        let (key, val) = l.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| val.trim().parse().unwrap())
                    })
                    .unwrap();
                // Test fixture only: exact bounded body read, not a
                // quadratic rescan of the header or a 4KiB body limit.
                assert!(len <= MAX_REQUEST_BYTES);
                let initial = &data[header_end + 4..];
                assert!(initial.len() <= len);
                let mut body = Vec::with_capacity(len);
                body.extend_from_slice(initial);
                body.resize(len, 0);
                socket.read_exact(&mut body[initial.len()..]).unwrap();
                return (header, body);
            }
            assert!(data.len() < 4096);
        }
    }
    pub(crate) fn serve(
        handler: impl FnOnce(TcpStream) + Send + 'static,
    ) -> (Endpoint, thread::JoinHandle<()>) {
        serve_at("/v1/chat/completions", handler)
    }
    pub(crate) fn serve_at(
        path: &str,
        handler: impl FnOnce(TcpStream) + Send + 'static,
    ) -> (Endpoint, thread::JoinHandle<()>) {
        assert!(matches!(path, "/v1/chat/completions" | "/v1/messages"));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint =
            Endpoint::loopback_http(&format!("http://{}{path}", listener.local_addr().unwrap()))
                .unwrap();
        let task = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                match listener.accept() {
                    Ok((socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        handler(socket);
                        assert!(
                            matches!(listener.accept(),Err(ref x) if x.kind()==io::ErrorKind::WouldBlock),
                            "unexpected second POST"
                        );
                        return;
                    }
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(_) => panic!("fixture received no request"),
                }
            }
        });
        (endpoint, task)
    }
    pub(crate) fn headers(socket: &mut TcpStream, content_type: &str, len: usize) {
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n").unwrap();
    }
    pub(crate) fn normal_transport() -> Transport {
        Transport::new(Timeouts {
            connect: Duration::from_secs(1),
            idle: Duration::from_secs(2),
            overall: Duration::from_secs(4),
        })
        .unwrap()
    }
    #[test]
    fn validates_policy_without_network() {
        for url in [
            "http://example.test/api",
            "https://user:secret@host.test/api",
            "https://host.test/api?token=secret",
            "https://host.test/api#part",
            "file:///tmp/a",
        ] {
            assert!(matches!(
                Endpoint::https(url),
                Err(Failure {
                    kind: FailureKind::InvalidEndpoint,
                    ..
                })
            ));
        }
        assert!(Endpoint::loopback_http("http://localhost:80/v1").is_err());
        assert!(Endpoint::loopback_http("http://192.0.2.1/v1").is_err());
        assert!(Endpoint::loopback_http("http://[::1]:80/v1").is_ok());
        assert!(Endpoint::https("https://example.test/v1").is_ok());
        assert!(auth_header(Some("not\nvalid")).is_err());
        assert!(
            auth_header(Some("fixture"))
                .unwrap()
                .unwrap()
                .is_sensitive()
        );
        assert!(request_bytes(&serde_json::json!({"stream":false})).is_err());
        assert!(
            request_bytes(&serde_json::json!({"stream":true,"text":"x".repeat(MAX_REQUEST_BYTES)}))
                .is_err()
        );
        assert!(
            Transport::new(Timeouts {
                connect: Duration::ZERO,
                ..Timeouts::default()
            })
            .is_err()
        );
    }
    #[test]
    fn public_endpoint_literal_and_raw_url_admission() {
        for url in [
            "https://127.0.0.1/v1",
            "https://2130706433/v1",
            "https://0x7f000001/v1",
            "https://0177.0.0.1/v1",
            "https://169.254.169.254/latest",
            "https://10.0.0.1/v1",
            "https://[::1]/v1",
            "https://[::ffff:127.0.0.1]/v1",
            "https://localhost/v1",
            "https://name.local/v1",
            "https://device.home.arpa/v1",
            " https://fixture.invalid/v1",
            "https://fixture.invalid/v1\n",
            "https://fixture.invalid\\v1",
            "https://fixture.invalid:0/v1",
        ] {
            assert!(Endpoint::https(url).is_err(), "unexpected admission");
        }
        assert!(Endpoint::https("https://8.8.8.8/v1").is_ok());
        assert!(Endpoint::https("https://[2606:4700::1111]/v1").is_ok());
        assert!(Endpoint::https("https://fixture.invalid/custom/v1").is_ok());
        assert!(Endpoint::loopback_http("http://127.0.0.1:1/v1").is_ok());
        assert!(Endpoint::loopback_http("http://[::1]:1/v1").is_ok());
        assert!(Endpoint::loopback_http("http://8.8.8.8/v1").is_err());
    }

    #[tokio::test]
    async fn actual_connector_refuses_rebound_loopback_before_tcp() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::https(&format!(
            "https://fixture.invalid:{}/v1",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let resolver = PublicResolver::fixture(Arc::new(move |host| {
            assert_eq!(host, "fixture.invalid");
            seen.fetch_add(1, Ordering::SeqCst);
            // Test resolver is injected at the connector boundary. Even a
            // regression can only attempt the controlled loopback listener.
            Box::pin(async { Ok(vec!["127.0.0.1:0".parse().unwrap()]) })
        }));
        let transport = Transport::with_resolver(
            Timeouts {
                connect: Duration::from_millis(100),
                idle: Duration::from_millis(200),
                overall: Duration::from_secs(1),
            },
            resolver,
        )
        .unwrap();
        assert_eq!(
            transport
                .stream(
                    &endpoint,
                    None,
                    &request(),
                    &Cancellation::new(),
                    |_| panic!("denied endpoint received data")
                )
                .await,
            Err(Failure::after(FailureKind::DestinationDenied))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    }

    #[tokio::test]
    async fn actual_loopback_post_stream_and_eof() {
        let (endpoint, task) = serve(|mut socket| {
            let (header, body) = read_request(&mut socket);
            assert!(header.starts_with("POST /v1/chat/completions HTTP/1.1"));
            assert!(
                header
                    .to_ascii_lowercase()
                    .contains("authorization: bearer fixture-key")
            );
            assert_eq!(body, request());
            headers(&mut socket, "text/event-stream; charset=utf-8", BODY.len());
            for fragment in BODY.as_bytes().chunks(7) {
                socket.write_all(fragment).unwrap();
            }
        });
        let mut events = Vec::new();
        normal_transport()
            .stream(
                &endpoint,
                Some("fixture-key"),
                &request(),
                &Cancellation::new(),
                |e| events.push(e),
            )
            .await
            .unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(
            events[2],
            Event::Usage(Usage {
                prompt_tokens: 1,
                completion_tokens: 2,
                total_tokens: 3
            })
        );
        assert_eq!(events[3], Event::Done);
        task.join().unwrap();
    }
    #[tokio::test]
    async fn http_redirect_is_not_followed_and_error_is_sanitized() {
        let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
        redirect.set_nonblocking(true).unwrap();
        let location = format!("http://{}/secret", redirect.local_addr().unwrap());
        let (endpoint, task) = serve(move |mut socket| {
            let _ = read_request(&mut socket);
            write!(socket,"HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let err = normal_transport()
            .stream(
                &endpoint,
                Some("fixture-key"),
                &request(),
                &Cancellation::new(),
                |_| panic!("unexpected event"),
            )
            .await
            .unwrap_err();
        assert_eq!(err, Failure::after(FailureKind::HttpStatus(307)));
        assert!(!format!("{err} {err:?}").contains("fixture-key"));
        assert!(matches!(redirect.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
        task.join().unwrap();
    }
    #[tokio::test]
    async fn ambiguous_content_type_and_known_oversize_refuse_before_events() {
        let (endpoint, task) = serve(|mut socket| {
            let _ = read_request(&mut socket);
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}", BODY.len()).unwrap();
        });
        assert_eq!(
            normal_transport()
                .stream(
                    &endpoint,
                    None,
                    &request(),
                    &Cancellation::new(),
                    |_| panic!("ambiguous media type exposed an event")
                )
                .await,
            Err(Failure::after(FailureKind::InvalidContentType))
        );
        task.join().unwrap();

        let (endpoint, task) = serve(|mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "text/event-stream", MAX_RESPONSE_BYTES + 1);
            // Sending a prefix of a large response may otherwise allow valid
            // SSE records to escape before the running cap is reached.
            let _ = socket.write_all(BODY.as_bytes());
        });
        assert_eq!(
            normal_transport()
                .stream(
                    &endpoint,
                    None,
                    &request(),
                    &Cancellation::new(),
                    |_| panic!("oversized body exposed an event")
                )
                .await,
            Err(Failure::after(FailureKind::ResponseTooLarge))
        );
        task.join().unwrap();
    }

    #[tokio::test]
    async fn incomplete_and_wrong_content_type_refuse_success() {
        let (endpoint, task) = serve(|mut socket| {
            let _ = read_request(&mut socket);
            let body = BODY.split("data: [DONE]").next().unwrap();
            headers(&mut socket, "text/event-stream", body.len());
            socket.write_all(body.as_bytes()).unwrap();
        });
        let err = normal_transport()
            .stream(&endpoint, None, &request(), &Cancellation::new(), |_| {})
            .await
            .unwrap_err();
        assert_eq!(
            err,
            Failure::after(FailureKind::Decode(DecodeError::Incomplete))
        );
        task.join().unwrap();
        let (endpoint, task) = serve(|mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "application/json", 0);
        });
        assert_eq!(
            normal_transport()
                .stream(
                    &endpoint,
                    None,
                    &request(),
                    &Cancellation::new(),
                    |_| panic!("bad type")
                )
                .await,
            Err(Failure::after(FailureKind::InvalidContentType))
        );
        task.join().unwrap();
    }
    #[tokio::test]
    async fn cancellation_prevents_dispatch_or_later_emissions() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint =
            Endpoint::loopback_http(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let cancel = Cancellation::new();
        cancel.cancel();
        assert_eq!(
            normal_transport()
                .stream(&endpoint, None, &request(), &cancel, |_| panic!(
                    "cancelled"
                ))
                .await,
            Err(Failure::before(FailureKind::Cancelled))
        );
        assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
        let (endpoint, task) = serve(|mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "text/event-stream", BODY.len());
            socket.write_all(BODY.as_bytes()).unwrap();
        });
        let cancel = Cancellation::new();
        let mut count = 0;
        assert_eq!(
            normal_transport()
                .stream(&endpoint, None, &request(), &cancel, |_| {
                    count += 1;
                    cancel.cancel();
                })
                .await,
            Err(Failure::after(FailureKind::Cancelled))
        );
        assert_eq!(count, 1);
        task.join().unwrap();
    }
    async fn slow_callback_result(cancel: bool) -> Failure {
        // A single record produces both Delta and Finish regardless of how
        // the socket partitions the response.
        const FINAL: &str = concat!(
            r#"data: {"choices":[{"index":0,"delta":{"content":"last"},"finish_reason":"stop"}]}"#,
            "\n\ndata: [DONE]\n\n",
        );
        let (endpoint, task) = serve(|mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "text/event-stream", FINAL.len());
            socket.write_all(FINAL.as_bytes()).unwrap();
        });
        let overall = Duration::from_secs(1);
        let transport = Transport::new(Timeouts {
            connect: overall,
            idle: overall,
            overall,
        })
        .unwrap();
        let cancellation = Cancellation::new();
        let mut events = Vec::new();
        let result = transport
            .stream(&endpoint, None, &request(), &cancellation, |event| {
                events.push(event);
                if events.len() == 1 {
                    thread::sleep(overall);
                    if cancel {
                        cancellation.cancel();
                    }
                }
            })
            .await;
        task.join().unwrap();
        assert!(matches!(events.as_slice(), [Event::Delta(_)]));
        result.unwrap_err()
    }
    #[tokio::test]
    async fn slow_callback_suppresses_finish_after_deadline() {
        assert_eq!(
            slow_callback_result(false).await,
            Failure::after(FailureKind::OverallTimeout)
        );
    }
    #[tokio::test]
    async fn slow_callback_preserves_cancellation_priority() {
        assert_eq!(
            slow_callback_result(true).await,
            Failure::after(FailureKind::Cancelled)
        );
    }
    #[tokio::test]
    async fn idle_timeout_drops_stalled_body() {
        let (endpoint, task) = serve(|mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "text/event-stream", BODY.len());
            thread::sleep(Duration::from_millis(300));
        });
        let transport = Transport::new(Timeouts {
            connect: Duration::from_millis(50),
            idle: Duration::from_millis(100),
            overall: Duration::from_secs(1),
        })
        .unwrap();
        assert_eq!(
            transport
                .stream(
                    &endpoint,
                    None,
                    &request(),
                    &Cancellation::new(),
                    |_| panic!("unexpected body")
                )
                .await,
            Err(Failure::after(FailureKind::IdleTimeout))
        );
        task.join().unwrap();
    }
    #[tokio::test]
    async fn heartbeat_does_not_extend_overall_deadline() {
        let (endpoint, task) = serve(|mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "text/event-stream", 10000);
            for _ in 0..45 {
                if socket.write_all(b": heartbeat\n\n").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
        });
        let transport = Transport::new(Timeouts {
            connect: Duration::from_millis(200),
            idle: Duration::from_millis(450),
            overall: Duration::from_millis(700),
        })
        .unwrap();
        assert_eq!(
            transport
                .stream(
                    &endpoint,
                    None,
                    &request(),
                    &Cancellation::new(),
                    |_| panic!("unexpected event")
                )
                .await,
            Err(Failure::after(FailureKind::OverallTimeout))
        );
        task.join().unwrap();
    }
}
