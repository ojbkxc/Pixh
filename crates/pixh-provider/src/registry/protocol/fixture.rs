//! Test-only typed owner. Explicit synthetic setup/send decisions replace the
//! host dialog here; no normal application consent is claimed or bypassed.
//! The only destination is the already-admitted literal-loopback fixture.
//! No external model, real key, durable mutation, or production IPC exists.

use super::*;
use crate::{
    anthropic::{Role, Usage},
    registry::ProfileId,
    transport::{
        ANTHROPIC_FIXTURE_KEY, Cancellation, Delivery, Failure, FailureKind, Transport,
        tests::{headers, normal_transport, read_request_bytes, serve_at},
    },
};
use std::{
    io::{self, Write},
    net::TcpListener,
};
const MODEL: &str = "fixture-model";
const CONTEXT: [u8; 32] = [17; 32];
const BODY: &str = concat!(
    "event: message_start\r\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"role\":\"assistant\",\"model\":\"fixture-model\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\r\n\r\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"你好🌍\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":7}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
);

/// Real shared native-bound owner, with fixed test-only loopback setup.
type FixtureOwner = AnthropicBoundOwner;

#[derive(Debug, PartialEq, Eq)]
enum FixtureError {
    Plan(Error),
    Wire(Failure),
}
impl From<Error> for FixtureError {
    fn from(value: Error) -> Self {
        Self::Plan(value)
    }
}
impl From<Failure> for FixtureError {
    fn from(value: Failure) -> Self {
        Self::Wire(value)
    }
}

type FixtureCompletion = AnthropicCompletionEvidence;

fn scope() -> ProfileVersion {
    ProfileVersion::new(ProfileId::from_raw(7).unwrap(), 1).unwrap()
}
fn one_turn() -> [Message<'static>; 1] {
    [Message {
        role: Role::User,
        text: "fixture text",
    }]
}

impl FixtureOwner {
    // Explicit synthetic approval for exact private fixture configuration.
    // The constructor does not accept an arbitrary credential or an earlier
    // profile, and the production HTTPS constructor still refuses HTTP.
    fn after_fixture_setup_approval(endpoint: &Endpoint) -> Self {
        let binding =
            ProfileDraft::literal_loopback_fixture(endpoint.canonical_url().as_str(), MODEL)
                .unwrap()
                .bind_after_native_approval(scope())
                .unwrap();
        Self::after_fixed_fixture_setup(binding).unwrap()
    }

    fn current(&self) -> CurrentRoute<'_> {
        CurrentRoute {
            scope: self.binding.scope,
            protocol: self.binding.profile.protocol,
            credential_policy: self.binding.profile.credential_policy,
            destination: self.binding.profile.endpoint.canonical_url().as_str(),
            model: &self.binding.profile.model,
        }
    }

    fn challenge(&self) -> DispatchChallenge {
        self.binding
            .dispatch_challenge(
                &self.current(),
                CONTEXT,
                Protocol::AnthropicMessages,
                &self.binding.profile.model,
                &one_turn(),
                128,
            )
            .unwrap()
    }

    // Same opaque single-use plan and exact post-review scope check as the
    // pure production-independent candidate. The public planning receipt has
    // no execute API; this synthetic path alone immediately consumes it.
    async fn after_fixture_send_approval(
        &self,
        challenge: DispatchChallenge,
        current: &CurrentRoute<'_>,
        current_context: [u8; 32],
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<FixtureCompletion, FixtureError> {
        self.execute_after_native_approval(
            challenge,
            current,
            current_context,
            transport,
            cancellation,
        )
        .await
        .map_err(|error| match error {
            AnthropicExecutionError::Plan(plan) => FixtureError::Plan(plan),
            AnthropicExecutionError::Profile(crate::profile::ProfileError::Transport(wire))
            | AnthropicExecutionError::Reply(wire) => FixtureError::Wire(wire),
            AnthropicExecutionError::Profile(crate::profile::ProfileError::Credential(_)) => {
                panic!("fixed fixture credential refused")
            }
        })
    }
}

fn expected_body() -> Vec<u8> {
    let body = anthropic::request_body(&ModelId::new(MODEL).unwrap(), &one_turn(), 128).unwrap();
    request_bytes(&body).unwrap()
}

fn verify_wire(socket: &mut std::net::TcpStream) {
    let (header, body) = read_request_bytes(socket);
    assert!(header.starts_with("POST /v1/messages HTTP/1.1\r\n"));
    let mut key_count = 0;
    let mut version_count = 0;
    for line in header.lines().skip(1) {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("x-api-key") {
                assert_eq!(value.trim(), ANTHROPIC_FIXTURE_KEY);
                key_count += 1;
            } else if name.eq_ignore_ascii_case("anthropic-version") {
                assert_eq!(value.trim(), anthropic::API_VERSION);
                version_count += 1;
            }
            assert!(!name.eq_ignore_ascii_case("authorization"));
        }
    }
    assert_eq!((key_count, version_count), (1, 1));
    assert_eq!(body, expected_body());
}

#[tokio::test]
async fn actual_fixture_post_and_terminal_bind_exact_native_plan_and_bytes() {
    let (endpoint, task) = serve_at("/v1/messages", |mut socket| {
        verify_wire(&mut socket);
        headers(&mut socket, "text/event-stream; charset=utf-8", BODY.len());
        for fragment in BODY.as_bytes().chunks(7) {
            socket.write_all(fragment).unwrap();
        }
    });
    let owner = FixtureOwner::after_fixture_setup_approval(&endpoint);
    let mut challenge = owner.challenge();
    let review = owner
        .binding
        .dispatch_review(&challenge, &owner.current(), CONTEXT)
        .unwrap();
    let request_hash = review.request_sha256();
    let consent_hash = review.consent_sha256();
    assert_eq!(
        request_hash,
        <[u8; 32]>::from(Sha256::digest(expected_body()))
    );
    assert_eq!(
        review.profile().destination(),
        endpoint.canonical_url().as_str()
    );
    assert_eq!(
        review.profile().credential_policy(),
        CredentialPolicy::FreshAnthropicApiKey
    );
    let expectation = owner
        .take_completion_expectation(&mut challenge, &owner.current(), CONTEXT)
        .unwrap();
    assert!(matches!(
        owner.take_completion_expectation(&mut challenge, &owner.current(), CONTEXT),
        Err(AnthropicExecutionError::Plan(Error::WrongBinding))
    ));
    let mut same_bytes = owner.challenge();
    let another = owner
        .take_completion_expectation(&mut same_bytes, &owner.current(), CONTEXT)
        .unwrap();
    assert_eq!(expectation.request_sha256(), another.request_sha256());
    assert_eq!(expectation.consent_sha256(), another.consent_sha256());
    let unpolled = owner.cancel_unpolled_preparation(same_bytes).unwrap();
    assert_eq!(unpolled.delivery(), Delivery::NotAttempted);
    assert!(another.matches_terminal(&unpolled));
    assert!(!expectation.matches_terminal(&unpolled));
    let outcome = owner
        .execute_bound_after_native_approval(
            challenge,
            &owner.current(),
            CONTEXT,
            &normal_transport(),
            &Cancellation::new(),
        )
        .await;
    let AnthropicExecutionOutcome::Completed(receipt) = outcome else {
        panic!("actual terminal evidence missing");
    };
    assert!(expectation.matches_completion(&receipt));
    assert!(!another.matches_completion(&receipt));
    assert_eq!(receipt.profile, scope());
    assert_eq!(receipt.protocol, Protocol::AnthropicMessages);
    assert_eq!(receipt.model.as_str(), MODEL);
    assert_eq!(receipt.context_sha256, CONTEXT);
    assert_eq!(receipt.request_sha256, request_hash);
    assert_eq!(receipt.consent_sha256, consent_hash);
    assert_eq!(receipt.text, "你好🌍");
    assert_eq!(
        receipt.usage,
        Usage {
            input_tokens: 3,
            output_tokens: 7
        }
    );
    let discarded = receipt.discard_as_remote_unknown();
    assert_eq!(discarded.delivery(), Delivery::MayHaveReachedProvider);
    assert!(expectation.matches_terminal(&discarded));
    assert!(!another.matches_terminal(&discarded));
    task.join().unwrap(); // existing helper also checks for an unexpected second POST
}

#[tokio::test]
async fn actual_status_and_redirect_have_no_fallback_or_body_exposure() {
    let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
    redirect.set_nonblocking(true).unwrap();
    let location = format!(
        "http://{}/v1/chat/completions",
        redirect.local_addr().unwrap()
    );
    for status in [302, 429] {
        let location = location.clone();
        let (endpoint, task) = serve_at("/v1/messages", move |mut socket| {
            verify_wire(&mut socket);
            write!(socket, "HTTP/1.1 {status} Refused\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let owner = FixtureOwner::after_fixture_setup_approval(&endpoint);
        let result = owner
            .after_fixture_send_approval(
                owner.challenge(),
                &owner.current(),
                CONTEXT,
                &normal_transport(),
                &Cancellation::new(),
            )
            .await;
        assert!(
            matches!(result, Err(FixtureError::Wire(Failure { kind:FailureKind::HttpStatus(actual), delivery:Delivery::MayHaveReachedProvider })) if actual==status)
        );
        task.join().unwrap();
        assert!(matches!(redirect.accept(), Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    }
}

#[tokio::test]
async fn actual_missing_terminal_provider_error_and_wrong_mime_never_receipt() {
    let incomplete = BODY[..BODY.find("event: message_stop").unwrap()].to_owned();
    let provider_error = "event: error\ndata: {\"type\":\"error\",\"error\":{\"message\":\"private fixture detail\"}}\n\n".to_owned();
    let trailing = format!("{BODY}event: ping\ndata: {{\"type\":\"ping\"}}\n\n");
    for (content_type, body, expected) in [
        (
            "text/event-stream",
            incomplete,
            FailureKind::AnthropicDecode(anthropic::Error::Incomplete),
        ),
        (
            "text/event-stream",
            provider_error,
            FailureKind::AnthropicDecode(anthropic::Error::Provider),
        ),
        (
            "text/event-stream",
            trailing,
            FailureKind::AnthropicDecode(anthropic::Error::TrailingData),
        ),
        (
            "application/json",
            BODY.to_owned(),
            FailureKind::InvalidContentType,
        ),
    ] {
        let (endpoint, task) = serve_at("/v1/messages", move |mut socket| {
            verify_wire(&mut socket);
            headers(&mut socket, content_type, body.len());
            // The client may reject MIME before consuming this body.
            let _ = socket.write_all(body.as_bytes());
        });
        let owner = FixtureOwner::after_fixture_setup_approval(&endpoint);
        let result = owner
            .after_fixture_send_approval(
                owner.challenge(),
                &owner.current(),
                CONTEXT,
                &normal_transport(),
                &Cancellation::new(),
            )
            .await;
        assert!(
            matches!(result, Err(FixtureError::Wire(Failure { kind, delivery:Delivery::MayHaveReachedProvider })) if kind==expected)
        );
        task.join().unwrap();
    }
}

#[tokio::test]
async fn stale_context_route_or_cancel_before_dispatch_has_zero_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = Endpoint::loopback_http(&format!(
        "http://{}/v1/messages",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let owner = FixtureOwner::after_fixture_setup_approval(&endpoint);
    let replacement = FixtureOwner::after_fixture_setup_approval(&endpoint);
    let transport = normal_transport();
    let cancel = Cancellation::new();
    let result = owner
        .after_fixture_send_approval(
            owner.challenge(),
            &owner.current(),
            [18; 32],
            &transport,
            &cancel,
        )
        .await;
    assert!(matches!(
        result,
        Err(FixtureError::Plan(Error::StaleContext))
    ));
    let result = replacement
        .after_fixture_send_approval(
            owner.challenge(),
            &replacement.current(),
            CONTEXT,
            &transport,
            &cancel,
        )
        .await;
    assert!(matches!(
        result,
        Err(FixtureError::Plan(Error::WrongBinding))
    ));
    let mut route = owner.current();
    route.credential_policy = CredentialPolicy::OpenAiBearer;
    let result = owner
        .after_fixture_send_approval(owner.challenge(), &route, CONTEXT, &transport, &cancel)
        .await;
    assert!(matches!(
        result,
        Err(FixtureError::Plan(Error::WrongBinding))
    ));
    cancel.cancel();
    let result = owner
        .after_fixture_send_approval(
            owner.challenge(),
            &owner.current(),
            CONTEXT,
            &transport,
            &cancel,
        )
        .await;
    assert!(matches!(
        result,
        Err(FixtureError::Wire(Failure {
            kind: FailureKind::Cancelled,
            delivery: Delivery::NotAttempted
        }))
    ));
    assert!(matches!(listener.accept(), Err(e) if e.kind()==io::ErrorKind::WouldBlock));
}

#[tokio::test]
async fn actual_post_then_cancel_remains_remote_uncertain() {
    let cancel = Cancellation::new();
    let on_server = cancel.clone();
    let (endpoint, task) = serve_at("/v1/messages", move |mut socket| {
        verify_wire(&mut socket);
        // Confirm the actual exact POST arrived, then cancel before response.
        on_server.cancel();
    });
    let owner = FixtureOwner::after_fixture_setup_approval(&endpoint);
    let result = owner
        .after_fixture_send_approval(
            owner.challenge(),
            &owner.current(),
            CONTEXT,
            &normal_transport(),
            &cancel,
        )
        .await;
    assert!(matches!(
        result,
        Err(FixtureError::Wire(Failure {
            kind: FailureKind::Cancelled,
            delivery: Delivery::MayHaveReachedProvider
        }))
    ));
    task.join().unwrap();
}

#[tokio::test]
async fn fixture_transport_refuses_https_and_nonfixture_credential_pre_dispatch() {
    let https = Endpoint::https("https://example.test/v1/messages").unwrap();
    let result = normal_transport()
        .stream_anthropic_fixture(
            &https,
            ANTHROPIC_FIXTURE_KEY,
            expected_body(),
            &Cancellation::new(),
            |_| panic!("no external request"),
        )
        .await;
    assert!(matches!(
        result,
        Err(Failure {
            kind: FailureKind::InvalidEndpoint,
            delivery: Delivery::NotAttempted
        })
    ));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = Endpoint::loopback_http(&format!(
        "http://{}/v1/messages",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let wrong_path = Endpoint::loopback_http(&format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let result = normal_transport()
        .stream_anthropic_fixture(
            &wrong_path,
            ANTHROPIC_FIXTURE_KEY,
            expected_body(),
            &Cancellation::new(),
            |_| panic!("no cross-protocol request"),
        )
        .await;
    assert!(matches!(
        result,
        Err(Failure {
            kind: FailureKind::InvalidEndpoint,
            delivery: Delivery::NotAttempted
        })
    ));
    let result = normal_transport()
        .stream_anthropic_fixture(
            &endpoint,
            "synthetic-wrong-policy",
            expected_body(),
            &Cancellation::new(),
            |_| panic!("no request"),
        )
        .await;
    assert!(matches!(
        result,
        Err(Failure {
            kind: FailureKind::InvalidCredential,
            delivery: Delivery::NotAttempted
        })
    ));
    assert!(matches!(listener.accept(), Err(e) if e.kind()==io::ErrorKind::WouldBlock));
}
