//! Integration tests against real local TCP loopback HTTP servers covering:
//! - Live Anthropic Messages SSE streaming and `AnthropicProfile` custody
//! - Single-shot bounded `/v1/models` listing and `probe_endpoint`
//! - Real upstream `Usage` propagation (and honest `None`) on OpenAI execution
use pixh_provider::{
    Usage,
    anthropic::{self, API_VERSION, Event as AnthropicEvent, Message, Role},
    models::{
        MAX_MODELS_COUNT, MAX_MODELS_RESPONSE_BYTES, ModelsProbeAuth, ModelsProbeResult,
        fetch_models, probe_endpoint,
    },
    profile::{
        AnthropicProfile, AuthenticationMode, CredentialError, CredentialStatus, ProfileError,
    },
    registry::{
        ApprovedProfile, ModelId, Operation, ProviderRegistry,
        protocol::{CredentialPolicy, ProfileDraft, Protocol},
    },
    transport::{Cancellation, Delivery, Endpoint, Failure, FailureKind, Timeouts, Transport},
};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

const TEST_ANTHROPIC_KEY: &str = "sk-ant-loopback-only-secret-key";
const TEST_OPENAI_KEY: &str = "sk-openai-loopback-only-secret-key";

const ANTHROPIC_OK_SSE: &str = concat!(
    "event: message_start\r\n",
    "data: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-fixture-1\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":11,\"output_tokens\":0}}}\r\n\r\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello \"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Anthropic!\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\n",
    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":19}}\n\n",
    "event: message_stop\n",
    "data: {\"type\":\"message_stop\"}\n\n",
);

fn test_transport() -> Transport {
    Transport::new(Timeouts {
        connect: Duration::from_secs(1),
        idle: Duration::from_secs(2),
        overall: Duration::from_secs(5),
    })
    .unwrap()
}

fn read_http_request(socket: &mut TcpStream) -> (String, Vec<u8>) {
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut data = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        let n = socket.read(&mut buf).unwrap();
        assert!(n > 0, "unexpected EOF while reading HTTP request");
        data.extend_from_slice(&buf[..n]);
        if let Some(header_end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let header = String::from_utf8(data[..header_end].to_vec()).unwrap();
            let content_length: usize = header
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap_or(0);
            let initial = &data[header_end + 4..];
            let mut body = Vec::with_capacity(content_length);
            body.extend_from_slice(initial);
            if body.len() < content_length {
                let start = body.len();
                body.resize(content_length, 0);
                socket.read_exact(&mut body[start..]).unwrap();
            } else {
                body.truncate(content_length);
            }
            return (header, body);
        }
        assert!(data.len() < 16 * 1024, "request header too large");
    }
}

fn header_values<'a>(header: &'a str, target: &str) -> Vec<&'a str> {
    header
        .lines()
        .skip(1)
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case(target).then(|| value.trim())
        })
        .collect()
}

fn serve_once(
    path: &str,
    handler: impl FnOnce(TcpStream) + Send + 'static,
) -> (Endpoint, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}{path}", listener.local_addr().unwrap());
    let endpoint = Endpoint::loopback_http(&url).unwrap();
    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    socket.set_nonblocking(false).unwrap();
                    handler(socket);
                    // Brief grace window to catch any accidental auto-retry.
                    thread::sleep(Duration::from_millis(20));
                    assert!(
                        matches!(listener.accept(), Err(ref e) if e.kind() == io::ErrorKind::WouldBlock),
                        "unexpected second HTTP request (auto-retry?)"
                    );
                    return;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => panic!("loopback server received no request before deadline"),
            }
        }
    });
    (endpoint, handle)
}

fn write_response(socket: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    socket.write_all(body).unwrap();
}

fn anthropic_request_bytes() -> Vec<u8> {
    let model = ModelId::new("claude-fixture-1").unwrap();
    let turns = [Message {
        role: Role::User,
        text: "ping",
    }];
    let value = anthropic::request_body(&model, &turns, 64).unwrap();
    serde_json::to_vec(&value).unwrap()
}

#[tokio::test]
async fn anthropic_messages_live_streaming_headers_text_and_usage() {
    let expected_body = anthropic_request_bytes();
    let expected_wire = expected_body.clone();
    let (endpoint, handle) = serve_once("/v1/messages", move |mut socket| {
        let (header, body) = read_http_request(&mut socket);
        assert!(header.starts_with("POST /v1/messages HTTP/1.1\r\n"));
        assert_eq!(
            header_values(&header, "x-api-key"),
            vec![TEST_ANTHROPIC_KEY]
        );
        assert_eq!(
            header_values(&header, "anthropic-version"),
            vec![API_VERSION]
        );
        assert!(header_values(&header, "authorization").is_empty());
        assert_eq!(body, expected_wire);
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            ANTHROPIC_OK_SSE.len()
        )
        .unwrap();
        for chunk in ANTHROPIC_OK_SSE.as_bytes().chunks(13) {
            socket.write_all(chunk).unwrap();
        }
    });

    let mut text = String::new();
    let mut terminal = None;
    let usage = test_transport()
        .stream_anthropic_messages(
            &endpoint,
            TEST_ANTHROPIC_KEY,
            expected_body,
            &Cancellation::new(),
            |event| match event {
                AnthropicEvent::Text(delta) => text.push_str(&delta),
                AnthropicEvent::Terminal(u) => terminal = Some(u),
            },
        )
        .await
        .unwrap();
    assert_eq!(text, "Hello Anthropic!");
    assert_eq!(
        usage,
        anthropic::Usage {
            input_tokens: 11,
            output_tokens: 19,
        }
    );
    assert_eq!(terminal, Some(usage));
    handle.join().unwrap();
}

#[tokio::test]
async fn anthropic_profile_custody_and_streaming_isolation() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/messages", listener.local_addr().unwrap());
    let wrong_url = format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    );
    assert!(matches!(
        AnthropicProfile::loopback_http(&wrong_url),
        Err(ProfileError::Transport(Failure {
            kind: FailureKind::InvalidEndpoint,
            delivery: Delivery::NotAttempted,
        }))
    ));
    drop(listener);

    // Draft helper produces a fresh empty profile bound to the same destination.
    let draft = ProfileDraft::https(
        Protocol::AnthropicMessages,
        "https://api.example.test/v1/messages",
        "claude-fixture-1",
        CredentialPolicy::FreshAnthropicApiKey,
    )
    .unwrap();
    let mut empty = draft.empty_anthropic_profile().unwrap();
    assert_eq!(empty.credential_status(), CredentialStatus::Missing);
    empty.set_api_key(TEST_ANTHROPIC_KEY.into()).unwrap();
    assert_eq!(empty.credential_status(), CredentialStatus::Ready);
    // Invalid replacement preserves prior key rather than silently clearing it.
    assert_eq!(
        empty.set_api_key("bad\nkey".into()),
        Err(CredentialError::InvalidBearer)
    );
    assert_eq!(empty.credential_status(), CredentialStatus::Ready);
    empty.clear_api_key();
    assert_eq!(empty.credential_status(), CredentialStatus::Missing);

    let (endpoint, handle) = serve_once("/v1/messages", |mut socket| {
        let (header, _) = read_http_request(&mut socket);
        assert_eq!(
            header_values(&header, "x-api-key"),
            vec![TEST_ANTHROPIC_KEY]
        );
        assert!(header_values(&header, "authorization").is_empty());
        write_response(
            &mut socket,
            "200 OK",
            "text/event-stream",
            ANTHROPIC_OK_SSE.as_bytes(),
        );
    });
    let mut profile = AnthropicProfile::new(endpoint).unwrap();
    assert_eq!(
        profile
            .stream_messages(
                &test_transport(),
                anthropic_request_bytes(),
                &Cancellation::new(),
                |_| panic!("missing key must not dispatch"),
            )
            .await,
        Err(ProfileError::Credential(CredentialError::MissingBearer))
    );
    profile.set_api_key(TEST_ANTHROPIC_KEY.into()).unwrap();
    let mut collected = String::new();
    let usage = profile
        .stream_messages(
            &test_transport(),
            anthropic_request_bytes(),
            &Cancellation::new(),
            |event| {
                if let AnthropicEvent::Text(chunk) = event {
                    collected.push_str(&chunk);
                }
            },
        )
        .await
        .unwrap();
    assert_eq!(collected, "Hello Anthropic!");
    assert_eq!(usage.input_tokens, 11);
    assert_eq!(usage.output_tokens, 19);
    // Check unused `url` binding avoids dead code warning by verifying loopback_http ctor.
    assert!(AnthropicProfile::loopback_http(&url).is_ok());
    handle.join().unwrap();
}

#[tokio::test]
async fn anthropic_pre_dispatch_refusals_and_mid_stream_cancel() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = Endpoint::loopback_http(&format!("http://{addr}/v1/messages")).unwrap();
    let bad_path = Endpoint::loopback_http(&format!("http://{addr}/v1/chat/completions")).unwrap();
    let transport = test_transport();

    assert_eq!(
        transport
            .stream_anthropic_messages(
                &bad_path,
                TEST_ANTHROPIC_KEY,
                anthropic_request_bytes(),
                &Cancellation::new(),
                |_| {},
            )
            .await,
        Err(Failure {
            kind: FailureKind::InvalidEndpoint,
            delivery: Delivery::NotAttempted,
        })
    );
    assert_eq!(
        transport
            .stream_anthropic_messages(
                &endpoint,
                "",
                anthropic_request_bytes(),
                &Cancellation::new(),
                |_| {},
            )
            .await,
        Err(Failure {
            kind: FailureKind::InvalidCredential,
            delivery: Delivery::NotAttempted,
        })
    );
    assert_eq!(
        transport
            .stream_anthropic_messages(
                &endpoint,
                TEST_ANTHROPIC_KEY,
                Vec::new(),
                &Cancellation::new(),
                |_| {},
            )
            .await,
        Err(Failure {
            kind: FailureKind::InvalidRequest,
            delivery: Delivery::NotAttempted,
        })
    );
    let pre_cancel = Cancellation::new();
    pre_cancel.cancel();
    assert_eq!(
        transport
            .stream_anthropic_messages(
                &endpoint,
                TEST_ANTHROPIC_KEY,
                anthropic_request_bytes(),
                &pre_cancel,
                |_| {},
            )
            .await,
        Err(Failure {
            kind: FailureKind::Cancelled,
            delivery: Delivery::NotAttempted,
        })
    );
    assert!(matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));

    // Mid-stream cancellation after receiving the first text delta.
    let (endpoint, handle) = serve_once("/v1/messages", |mut socket| {
        let _ = read_http_request(&mut socket);
        write_response(
            &mut socket,
            "200 OK",
            "text/event-stream",
            ANTHROPIC_OK_SSE.as_bytes(),
        );
    });
    let cancel = Cancellation::new();
    let mut seen_events = 0usize;
    let err = transport
        .stream_anthropic_messages(
            &endpoint,
            TEST_ANTHROPIC_KEY,
            anthropic_request_bytes(),
            &cancel,
            |_| {
                seen_events += 1;
                cancel.cancel();
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        Failure {
            kind: FailureKind::Cancelled,
            delivery: Delivery::MayHaveReachedProvider,
        }
    );
    assert_eq!(seen_events, 1);
    handle.join().unwrap();
}

#[tokio::test]
async fn anthropic_http_statuses_truncated_and_invalid_event() {
    for (status_line, code) in [
        ("401 Unauthorized", 401u16),
        ("403 Forbidden", 403u16),
        ("429 Too Many Requests", 429u16),
        ("500 Internal Server Error", 500u16),
    ] {
        let (endpoint, handle) = serve_once("/v1/messages", move |mut socket| {
            let _ = read_http_request(&mut socket);
            write_response(
                &mut socket,
                status_line,
                "application/json",
                br#"{"error":"nope"}"#,
            );
        });
        let err = test_transport()
            .stream_anthropic_messages(
                &endpoint,
                TEST_ANTHROPIC_KEY,
                anthropic_request_bytes(),
                &Cancellation::new(),
                |_| panic!("non-2xx must not emit events"),
            )
            .await
            .unwrap_err();
        assert_eq!(
            err,
            Failure {
                kind: FailureKind::HttpStatus(code),
                delivery: Delivery::MayHaveReachedProvider,
            }
        );
        assert!(!format!("{err} {err:?}").contains(TEST_ANTHROPIC_KEY));
        handle.join().unwrap();
    }

    // Truncated stream (EOF before message_stop).
    let truncated = ANTHROPIC_OK_SSE
        .split("event: message_stop")
        .next()
        .unwrap()
        .to_owned();
    let (endpoint, handle) = serve_once("/v1/messages", move |mut socket| {
        let _ = read_http_request(&mut socket);
        write_response(
            &mut socket,
            "200 OK",
            "text/event-stream",
            truncated.as_bytes(),
        );
    });
    let err = test_transport()
        .stream_anthropic_messages(
            &endpoint,
            TEST_ANTHROPIC_KEY,
            anthropic_request_bytes(),
            &Cancellation::new(),
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        Failure {
            kind: FailureKind::AnthropicDecode(anthropic::Error::Incomplete),
            delivery: Delivery::MayHaveReachedProvider,
        }
    );
    handle.join().unwrap();

    // Invalid event ordering (content_block_stop before message_start).
    let invalid_sse =
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n";
    let (endpoint, handle) = serve_once("/v1/messages", move |mut socket| {
        let _ = read_http_request(&mut socket);
        write_response(
            &mut socket,
            "200 OK",
            "text/event-stream",
            invalid_sse.as_bytes(),
        );
    });
    let err = test_transport()
        .stream_anthropic_messages(
            &endpoint,
            TEST_ANTHROPIC_KEY,
            anthropic_request_bytes(),
            &Cancellation::new(),
            |_| panic!("invalid event must not emit"),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        Failure {
            kind: FailureKind::AnthropicDecode(anthropic::Error::InvalidEvent),
            delivery: Delivery::MayHaveReachedProvider,
        }
    );
    handle.join().unwrap();
}

#[tokio::test]
async fn models_fetch_openai_and_anthropic_shapes_sanitize_and_cap() {
    assert!(!format!("{:?}", ModelsProbeAuth::Bearer(TEST_OPENAI_KEY)).contains(TEST_OPENAI_KEY));
    assert!(
        !format!("{:?}", ModelsProbeAuth::AnthropicApiKey(TEST_ANTHROPIC_KEY))
            .contains(TEST_ANTHROPIC_KEY)
    );

    // OpenAI shape with duplicates and an invalid model ID to be sanitized out.
    let (endpoint, handle) = serve_once("/v1/models", |mut socket| {
        let (header, body) = read_http_request(&mut socket);
        assert!(header.starts_with("GET /v1/models HTTP/1.1\r\n"));
        assert!(header_values(&header, "authorization").is_empty());
        assert!(header_values(&header, "x-api-key").is_empty());
        assert!(body.is_empty());
        let payload = serde_json::json!({
            "object": "list",
            "data": [
                { "id": "gpt-4o-mini" },
                { "id": "invalid model with spaces" },
                { "id": "gpt-4o-mini" },
                { "id": "o3-mini" },
                { "no_id": true }
            ]
        });
        write_response(
            &mut socket,
            "200 OK",
            "application/json; charset=utf-8",
            payload.to_string().as_bytes(),
        );
    });
    let result = fetch_models(
        &test_transport(),
        &endpoint,
        ModelsProbeAuth::Anonymous,
        &Cancellation::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        result,
        ModelsProbeResult::Listed(vec![
            ModelId::new("gpt-4o-mini").unwrap(),
            ModelId::new("o3-mini").unwrap(),
        ])
    );
    handle.join().unwrap();

    // Anthropic response shape also parses on the anonymous local fixture.
    let (endpoint, handle) = serve_once("/v1/models", |mut socket| {
        let (header, _) = read_http_request(&mut socket);
        assert!(header_values(&header, "x-api-key").is_empty());
        assert!(header_values(&header, "anthropic-version").is_empty());
        assert!(header_values(&header, "authorization").is_empty());
        let payload = serde_json::json!({
            "data": [
                { "type": "model", "id": "claude-sonnet-4-20250514", "display_name": "Claude" }
            ],
            "has_more": false
        });
        write_response(
            &mut socket,
            "200 OK",
            "application/json",
            payload.to_string().as_bytes(),
        );
    });
    let result = fetch_models(
        &test_transport(),
        &endpoint,
        ModelsProbeAuth::Anonymous,
        &Cancellation::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        result,
        ModelsProbeResult::Listed(vec![ModelId::new("claude-sonnet-4-20250514").unwrap()])
    );
    handle.join().unwrap();

    // Cap at MAX_MODELS_COUNT (512).
    let (endpoint, handle) = serve_once("/v1/models", |mut socket| {
        let _ = read_http_request(&mut socket);
        let data: Vec<_> = (0..(MAX_MODELS_COUNT + 25))
            .map(|i| serde_json::json!({ "id": format!("model-{i}") }))
            .collect();
        let payload = serde_json::json!({ "data": data });
        write_response(
            &mut socket,
            "200 OK",
            "application/json",
            payload.to_string().as_bytes(),
        );
    });
    let result = fetch_models(
        &test_transport(),
        &endpoint,
        ModelsProbeAuth::Anonymous,
        &Cancellation::new(),
    )
    .await
    .unwrap();
    match result {
        ModelsProbeResult::Listed(models) => assert_eq!(models.len(), MAX_MODELS_COUNT),
        other => panic!("expected Listed capped at {MAX_MODELS_COUNT}, got {other:?}"),
    }
    handle.join().unwrap();
}

#[tokio::test]
async fn models_fetch_unsupported_empty_oversize_auth_cancel_and_probe() {
    for (status_line, code) in [
        ("404 Not Found", 404u16),
        ("405 Method Not Allowed", 405u16),
        ("501 Not Implemented", 501u16),
    ] {
        let (endpoint, handle) = serve_once("/v1/models", move |mut socket| {
            let _ = read_http_request(&mut socket);
            write_response(&mut socket, status_line, "application/json", br#"{}"#);
        });
        assert_eq!(
            fetch_models(
                &test_transport(),
                &endpoint,
                ModelsProbeAuth::Anonymous,
                &Cancellation::new(),
            )
            .await
            .unwrap(),
            ModelsProbeResult::UnsupportedOrEmpty { http_status: code }
        );
        handle.join().unwrap();
    }

    // Empty data array reports UnsupportedOrEmpty { http_status: 200 }.
    let (endpoint, handle) = serve_once("/v1/models", |mut socket| {
        let _ = read_http_request(&mut socket);
        write_response(&mut socket, "200 OK", "application/json", br#"{"data":[]}"#);
    });
    assert_eq!(
        fetch_models(
            &test_transport(),
            &endpoint,
            ModelsProbeAuth::Anonymous,
            &Cancellation::new(),
        )
        .await
        .unwrap(),
        ModelsProbeResult::UnsupportedOrEmpty { http_status: 200 }
    );
    handle.join().unwrap();

    // Oversized Content-Length rejected cleanly.
    let (endpoint, handle) = serve_once("/v1/models", |mut socket| {
        let _ = read_http_request(&mut socket);
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_MODELS_RESPONSE_BYTES + 1
        )
        .unwrap();
    });
    assert_eq!(
        fetch_models(
            &test_transport(),
            &endpoint,
            ModelsProbeAuth::Anonymous,
            &Cancellation::new(),
        )
        .await,
        Err(Failure {
            kind: FailureKind::ResponseTooLarge,
            delivery: Delivery::MayHaveReachedProvider,
        })
    );
    handle.join().unwrap();

    // HTTP 401 rejected with exact status and no retry.
    let (endpoint, handle) = serve_once("/v1/models", |mut socket| {
        let _ = read_http_request(&mut socket);
        write_response(
            &mut socket,
            "401 Unauthorized",
            "application/json",
            br#"{"error":"unauthorized"}"#,
        );
    });
    assert_eq!(
        fetch_models(
            &test_transport(),
            &endpoint,
            ModelsProbeAuth::Anonymous,
            &Cancellation::new(),
        )
        .await,
        Err(Failure {
            kind: FailureKind::HttpStatus(401),
            delivery: Delivery::MayHaveReachedProvider,
        })
    );
    handle.join().unwrap();

    // Pre-dispatch cancellation sends zero requests.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = Endpoint::loopback_http(&format!(
        "http://{}/v1/models",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let cancel = Cancellation::new();
    cancel.cancel();
    assert_eq!(
        fetch_models(
            &test_transport(),
            &endpoint,
            ModelsProbeAuth::Anonymous,
            &cancel,
        )
        .await,
        Err(Failure {
            kind: FailureKind::Cancelled,
            delivery: Delivery::NotAttempted,
        })
    );
    assert!(matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));

    // probe_endpoint returns exact status and measured latency without following redirects.
    let redirect_target = TcpListener::bind("127.0.0.1:0").unwrap();
    redirect_target.set_nonblocking(true).unwrap();
    let location = format!("http://{}/elsewhere", redirect_target.local_addr().unwrap());
    let (endpoint, handle) = serve_once("/v1/models", move |mut socket| {
        let _ = read_http_request(&mut socket);
        thread::sleep(Duration::from_millis(10));
        write!(
            socket,
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
    });
    let probe = probe_endpoint(
        &test_transport(),
        &endpoint,
        ModelsProbeAuth::Anonymous,
        &Cancellation::new(),
    )
    .await
    .unwrap();
    assert_eq!(probe.http_status, 307);
    assert!(
        probe.latency_ms >= 5,
        "expected real latency, got {}ms",
        probe.latency_ms
    );
    assert!(matches!(redirect_target.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    handle.join().unwrap();
}

#[tokio::test]
async fn openai_execution_surfaces_real_usage_or_none_when_omitted() {
    let request = serde_json::json!({
        "model": "gpt-fixture",
        "stream": true,
        "n": 1,
        "messages": [{"role": "user", "content": "hi"}]
    });

    // Case 1: upstream emits validated usage.
    let with_usage = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hello\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":5,\"total_tokens\":12}}\n\n",
        "data: [DONE]\n\n",
    );
    let (endpoint, handle) = serve_once("/v1/chat/completions", move |mut socket| {
        let _ = read_http_request(&mut socket);
        write_response(
            &mut socket,
            "200 OK",
            "text/event-stream",
            with_usage.as_bytes(),
        );
    });
    let mut registry = ProviderRegistry::new();
    let profile = registry
        .create(ApprovedProfile::confirmed_by_host(
            endpoint,
            ModelId::new("gpt-fixture").unwrap(),
            AuthenticationMode::Anonymous,
        ))
        .unwrap();
    let prepared = registry
        .prepare_execution(
            registry.confirmed_approval(profile.version, Operation::Dispatch),
            [1; 32],
            profile.model.clone(),
            request.clone(),
        )
        .unwrap();
    let evidence = registry
        .execute(prepared, &test_transport(), &Cancellation::new())
        .await
        .unwrap();
    assert_eq!(evidence.body(), "hello");
    assert_eq!(
        evidence.usage(),
        Some(&Usage {
            prompt_tokens: 7,
            completion_tokens: 5,
            total_tokens: 12,
        })
    );
    handle.join().unwrap();

    // Case 2: upstream omits usage -> honest None.
    let without_usage = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"world\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let (endpoint, handle) = serve_once("/v1/chat/completions", move |mut socket| {
        let _ = read_http_request(&mut socket);
        write_response(
            &mut socket,
            "200 OK",
            "text/event-stream",
            without_usage.as_bytes(),
        );
    });
    let mut registry = ProviderRegistry::new();
    let profile = registry
        .create(ApprovedProfile::confirmed_by_host(
            endpoint,
            ModelId::new("gpt-fixture").unwrap(),
            AuthenticationMode::Anonymous,
        ))
        .unwrap();
    let prepared = registry
        .prepare_execution(
            registry.confirmed_approval(profile.version, Operation::Dispatch),
            [2; 32],
            profile.model.clone(),
            request,
        )
        .unwrap();
    let evidence = registry
        .execute(prepared, &test_transport(), &Cancellation::new())
        .await
        .unwrap();
    assert_eq!(evidence.body(), "world");
    assert_eq!(evidence.usage(), None);
    handle.join().unwrap();
}

#[cfg(feature = "persisted-activation")]
#[tokio::test]
async fn reviewed_local_listing_gets_only_the_exact_anonymous_route() {
    use pixh_provider::registry::{
        ActivationCredential, ProfileSetupTransport, model_listing::ModelListing,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let query = ModelListing::review(
        &format!("{base}/chat/completions"),
        &format!("{base}/models"),
        ProfileSetupTransport::LocalLoopbackAnonymous,
        ActivationCredential::from_native_input(None),
    )
    .unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    listener.set_nonblocking(false).unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let (header, body) = read_http_request(&mut socket);
        assert!(header.starts_with("GET /v1/models HTTP/1.1\r\n"));
        assert!(header_values(&header, "authorization").is_empty());
        assert!(header_values(&header, "x-api-key").is_empty());
        assert!(body.is_empty());
        write_response(
            &mut socket,
            "200 OK",
            "application/json",
            br#"{"data":[{"id":"fixture"},{"id":"fixture"},{"id":"bad id"}]}"#,
        );
    });
    let models = query.fetch_after_native_approval().await.unwrap();
    server.join().unwrap();
    assert_eq!(models, vec![ModelId::new("fixture").unwrap()]);
}

#[tokio::test]
async fn unbound_model_queries_refuse_all_keys_before_network_io() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = Endpoint::local_model_http(&format!(
        "http://{}/v1/models",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let client = test_transport();
    let cancel = Cancellation::new();
    for auth in [
        ModelsProbeAuth::Bearer(TEST_OPENAI_KEY),
        ModelsProbeAuth::AnthropicApiKey(TEST_ANTHROPIC_KEY),
    ] {
        let error = fetch_models(&client, &endpoint, auth, &cancel)
            .await
            .unwrap_err();
        assert_eq!(error.kind, FailureKind::InvalidCredential);
        assert_eq!(error.delivery, Delivery::NotAttempted);
    }
    let error = probe_endpoint(
        &client,
        &endpoint,
        ModelsProbeAuth::Bearer(TEST_OPENAI_KEY),
        &cancel,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind, FailureKind::InvalidCredential);
    assert_eq!(error.delivery, Delivery::NotAttempted);
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}
