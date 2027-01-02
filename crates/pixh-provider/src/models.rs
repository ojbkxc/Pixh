//! Single-shot bounded model listing and explicit endpoint reachability probe.
//! Uses the shared hardened `Transport` client: no URL guessing, no redirects,
//! no auto-retries, no proxy, and no plaintext secret logging.
use crate::{
    DecodeError,
    registry::ModelId,
    transport::{self, Cancellation, Endpoint, Failure, FailureKind, Transport},
};
use reqwest::header;
use serde_json::Value;
use std::collections::BTreeSet;
use tokio::time::Instant;

pub const MAX_MODELS_RESPONSE_BYTES: usize = 512 * 1024;
pub const MAX_MODELS_COUNT: usize = 512;

/// Authentication scheme for a single explicit GET probe or `/models` query.
/// Manual `Debug` impl redacts secrets so credentials never leak into logs.
pub enum ModelsProbeAuth<'a> {
    Anonymous,
    Bearer(&'a str),
    AnthropicApiKey(&'a str),
}

impl std::fmt::Debug for ModelsProbeAuth<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Anonymous => f.write_str("Anonymous"),
            Self::Bearer(_) => f.write_str("Bearer(<redacted>)"),
            Self::AnthropicApiKey(_) => f.write_str("AnthropicApiKey(<redacted>)"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelsProbeResult {
    Listed(Vec<ModelId>),
    UnsupportedOrEmpty { http_status: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndpointProbe {
    pub http_status: u16,
    pub latency_ms: u64,
}

fn build_get_request(
    transport: &Transport,
    endpoint: &Endpoint,
    auth: ModelsProbeAuth<'_>,
) -> Result<reqwest::RequestBuilder, Failure> {
    let mut builder = transport
        .client()
        .get(endpoint.canonical_url().clone())
        .header(header::ACCEPT, "application/json");
    match auth {
        ModelsProbeAuth::Anonymous => {}
        ModelsProbeAuth::Bearer(key) => {
            builder = builder.header(header::AUTHORIZATION, transport::bearer_header(key)?);
        }
        ModelsProbeAuth::AnthropicApiKey(key) => {
            builder = builder
                .header(
                    crate::anthropic::KEY_HEADER,
                    transport::anthropic_key_header(key)?,
                )
                .header(
                    crate::anthropic::VERSION_HEADER,
                    crate::anthropic::API_VERSION,
                );
        }
    }
    Ok(builder)
}

fn has_json_content_type(headers: &header::HeaderMap) -> bool {
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    first
        .to_str()
        .ok()
        .and_then(|s| s.split(';').next())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
}

fn parse_models_body(bytes: &[u8], http_status: u16) -> Result<ModelsProbeResult, Failure> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| Failure::after(FailureKind::Decode(DecodeError::InvalidJson)))?;
    let items = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| Failure::after(FailureKind::Decode(DecodeError::InvalidChunk)))?;
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for item in items {
        if models.len() >= MAX_MODELS_COUNT {
            break;
        }
        let Some(raw_id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Ok(model_id) = ModelId::new(raw_id) else {
            continue;
        };
        if seen.insert(model_id.as_str().to_owned()) {
            models.push(model_id);
        }
    }
    if models.is_empty() {
        Ok(ModelsProbeResult::UnsupportedOrEmpty { http_status })
    } else {
        Ok(ModelsProbeResult::Listed(models))
    }
}

/// Performs a single-shot bounded `GET` to the exact caller-supplied endpoint.
/// Never guesses a URL, follows redirects, or retries. Parses standard OpenAI
/// and Anthropic `{"data":[{"id":"..."}]}` model list payloads, returning
/// `UnsupportedOrEmpty` cleanly on HTTP 404/405/501 or empty/sanitized lists.
pub async fn fetch_models(
    transport: &Transport,
    endpoint: &Endpoint,
    auth: ModelsProbeAuth<'_>,
    cancellation: &Cancellation,
) -> Result<ModelsProbeResult, Failure> {
    if cancellation.is_cancelled() {
        return Err(Failure::before(FailureKind::Cancelled));
    }
    let builder = build_get_request(transport, endpoint, auth)?;
    let mut cancel = cancellation.subscribe();
    if *cancel.borrow() {
        return Err(Failure::before(FailureKind::Cancelled));
    }
    let timeouts = transport.timeouts();
    let deadline = Instant::now() + timeouts.overall;
    let mut response =
        transport::wait(builder.send(), &mut cancel, deadline, timeouts.idle).await?;
    let http_status = response.status().as_u16();
    if matches!(http_status, 404 | 405 | 501) {
        return Ok(ModelsProbeResult::UnsupportedOrEmpty { http_status });
    }
    if !response.status().is_success() {
        return Err(Failure::after(FailureKind::HttpStatus(http_status)));
    }
    if !has_json_content_type(response.headers()) {
        return Err(Failure::after(FailureKind::InvalidContentType));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_MODELS_RESPONSE_BYTES as u64)
    {
        return Err(Failure::after(FailureKind::ResponseTooLarge));
    }
    let mut body = Vec::new();
    loop {
        let chunk = transport::wait(response.chunk(), &mut cancel, deadline, timeouts.idle).await?;
        if cancellation.is_cancelled() {
            return Err(Failure::after(FailureKind::Cancelled));
        }
        if Instant::now() >= deadline {
            return Err(Failure::after(FailureKind::OverallTimeout));
        }
        let Some(chunk) = chunk else {
            break;
        };
        if chunk.len() > MAX_MODELS_RESPONSE_BYTES.saturating_sub(body.len()) {
            return Err(Failure::after(FailureKind::ResponseTooLarge));
        }
        body.extend_from_slice(&chunk);
    }
    let parsed = parse_models_body(&body, http_status)?;
    if cancellation.is_cancelled() {
        return Err(Failure::after(FailureKind::Cancelled));
    }
    Ok(parsed)
}

/// Performs a single-shot explicit `GET` probe against the exact caller-supplied
/// endpoint and returns the HTTP status code and elapsed round-trip latency in
/// milliseconds without reading the body, persisting state, or following redirects.
pub async fn probe_endpoint(
    transport: &Transport,
    endpoint: &Endpoint,
    auth: ModelsProbeAuth<'_>,
    cancellation: &Cancellation,
) -> Result<EndpointProbe, Failure> {
    if cancellation.is_cancelled() {
        return Err(Failure::before(FailureKind::Cancelled));
    }
    let builder = build_get_request(transport, endpoint, auth)?;
    let mut cancel = cancellation.subscribe();
    if *cancel.borrow() {
        return Err(Failure::before(FailureKind::Cancelled));
    }
    let timeouts = transport.timeouts();
    let deadline = Instant::now() + timeouts.overall;
    let started = Instant::now();
    let response = transport::wait(builder.send(), &mut cancel, deadline, timeouts.idle).await?;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let http_status = response.status().as_u16();
    drop(response);
    if cancellation.is_cancelled() {
        return Err(Failure::after(FailureKind::Cancelled));
    }
    Ok(EndpointProbe {
        http_status,
        latency_ms,
    })
}
