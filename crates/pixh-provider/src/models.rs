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

/// Authentication scheme for a single explicit GET. Public unbound
/// helpers accept only Anonymous; authenticated GETs require the trusted
/// registry's exact separately approved profile/destination challenge.
/// Manual Debug redacts credentials; no raw key is returned to callers.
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

/// Native approval is operation-specific, not a generic permission to
/// send another request or to guess a nearby provider URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelsProbeOperation {
    ListModels,
    Reachability,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelsProbeOutcome {
    Models(ModelsProbeResult),
    Reachability(EndpointProbe),
}

pub(crate) fn same_origin(profile: &Endpoint, probe: &Endpoint) -> bool {
    let profile = profile.canonical_url();
    let probe = probe.canonical_url();
    profile.scheme() == probe.scheme()
        && profile.host_str() == probe.host_str()
        && profile.port_or_known_default() == probe.port_or_known_default()
}

fn build_get_request(
    transport: &Transport,
    endpoint: &Endpoint,
    auth: ModelsProbeAuth<'_>,
) -> Result<reqwest::RequestBuilder, Failure> {
    // Ordinary literal-loopback HTTP is anonymous only, including when a
    // caller has separately approved the URL. Never attach a key before this
    // check. HTTPS headers are constructed only by the bound native owner.
    if !matches!(&auth, ModelsProbeAuth::Anonymous) && endpoint.canonical_url().scheme() != "https"
    {
        return Err(Failure::before(FailureKind::InvalidCredential));
    }
    transport.ordinary_request_guard()?;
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

fn parse_models_body(
    bytes: &[u8],
    http_status: u16,
    active_key: Option<&str>,
) -> Result<ModelsProbeResult, Failure> {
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
        // The credentialed endpoint is untrusted. Never return a literal
        // reflection of the exact active key as a renderer-visible model ID.
        // This is not a guarantee against arbitrary server-side encoding.
        if active_key.is_some_and(|key| !key.is_empty() && raw_id.contains(key)) {
            return Err(Failure::after(FailureKind::Decode(
                DecodeError::InvalidChunk,
            )));
        }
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

/// Performs an anonymous-only single-shot bounded GET to the exact
/// caller-supplied endpoint. Use the native registry for credentialed GET.
/// Never guesses a URL, follows redirects, or retries. Parses standard OpenAI
/// and Anthropic `{"data":[{"id":"..."}]}` model list payloads, returning
/// `UnsupportedOrEmpty` cleanly on HTTP 404/405/501 or empty/sanitized lists.
pub async fn fetch_models(
    transport: &Transport,
    endpoint: &Endpoint,
    auth: ModelsProbeAuth<'_>,
    cancellation: &Cancellation,
) -> Result<ModelsProbeResult, Failure> {
    if !matches!(&auth, ModelsProbeAuth::Anonymous) {
        return Err(Failure::before(FailureKind::InvalidCredential));
    }
    fetch_models_bound(transport, endpoint, auth, cancellation).await
}

pub(crate) async fn fetch_models_bound(
    transport: &Transport,
    endpoint: &Endpoint,
    auth: ModelsProbeAuth<'_>,
    cancellation: &Cancellation,
) -> Result<ModelsProbeResult, Failure> {
    if cancellation.is_cancelled() {
        return Err(Failure::before(FailureKind::Cancelled));
    }
    let active_key = match &auth {
        ModelsProbeAuth::Anonymous => None,
        ModelsProbeAuth::Bearer(key) | ModelsProbeAuth::AnthropicApiKey(key) => Some(*key),
    };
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
    let parsed = parse_models_body(&body, http_status, active_key)?;
    if cancellation.is_cancelled() {
        return Err(Failure::after(FailureKind::Cancelled));
    }
    Ok(parsed)
}

/// Performs an anonymous-only single-shot explicit GET probe against the
/// exact caller-supplied endpoint. Returns status and elapsed latency in
/// milliseconds without reading the body, persisting state, or following redirects.
pub async fn probe_endpoint(
    transport: &Transport,
    endpoint: &Endpoint,
    auth: ModelsProbeAuth<'_>,
    cancellation: &Cancellation,
) -> Result<EndpointProbe, Failure> {
    if !matches!(&auth, ModelsProbeAuth::Anonymous) {
        return Err(Failure::before(FailureKind::InvalidCredential));
    }
    probe_endpoint_bound(transport, endpoint, auth, cancellation).await
}

pub(crate) async fn probe_endpoint_bound(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_reflection_never_becomes_model_metadata() {
        let payload = br#"{"data":[{"id":"normal-model"},{"id":"model-synthetic-key-tail"}]}"#;
        let failure = parse_models_body(payload, 200, Some("synthetic-key")).unwrap_err();
        assert_eq!(
            failure,
            Failure::after(FailureKind::Decode(DecodeError::InvalidChunk))
        );
        assert!(!format!("{failure:?} {failure}").contains("synthetic-key"));
        assert_eq!(
            parse_models_body(payload, 200, None).unwrap(),
            ModelsProbeResult::Listed(vec![
                ModelId::new("normal-model").unwrap(),
                ModelId::new("model-synthetic-key-tail").unwrap()
            ])
        );
    }

    #[test]
    fn https_header_build_marks_both_protocol_keys_sensitive_without_sending() {
        let endpoint = Endpoint::https("https://api.example.invalid/v1/models").unwrap();
        let transport = Transport::new(crate::transport::Timeouts::default()).unwrap();
        let bearer = build_get_request(
            &transport,
            &endpoint,
            ModelsProbeAuth::Bearer("synthetic-bearer"),
        )
        .unwrap()
        .build()
        .unwrap();
        let header = bearer.headers().get(header::AUTHORIZATION).unwrap();
        assert_eq!(header, "Bearer synthetic-bearer");
        assert!(header.is_sensitive());
        assert!(!bearer.headers().contains_key(crate::anthropic::KEY_HEADER));
        let anthropic = build_get_request(
            &transport,
            &endpoint,
            ModelsProbeAuth::AnthropicApiKey("synthetic-anthropic"),
        )
        .unwrap()
        .build()
        .unwrap();
        let header = anthropic
            .headers()
            .get(crate::anthropic::KEY_HEADER)
            .unwrap();
        assert_eq!(header, "synthetic-anthropic");
        assert!(header.is_sensitive());
        assert!(!anthropic.headers().contains_key(header::AUTHORIZATION));
        assert!(
            anthropic
                .headers()
                .contains_key(crate::anthropic::VERSION_HEADER)
        );
    }
}
