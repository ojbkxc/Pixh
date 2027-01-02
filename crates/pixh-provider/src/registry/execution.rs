//! Single-shot text completion admission and evidence for a trusted host.
//! No store dependency, automatic replay, provider/tool execution, or UI IPC.
//! The host must verify a durable transcript's context fingerprint and authorize
//! the exact request before preparing. Context and actual HTTP-body hashes are
//! separate: this module cannot reconstruct durable transcript state.
use super::{Approval, ModelId, Operation, ProfileVersion, ProviderRegistry, RegistryError};
use crate::{
    Event, FinishReason,
    profile::ProfileError,
    transport::{Cancellation, Delivery, Failure, PreparedRequestBody, Transport},
};
use serde_json::Value;
#[cfg(test)]
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const MAX_ASSISTANT_BODY_BYTES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyError {
    UnexpectedChoice,
    UnexpectedRole,
    UnsupportedContent,
    Refused,
    Filtered,
    Incomplete,
    UnsupportedFinish,
    InvalidText,
    BodyTooLarge,
    InvalidFinish,
    InvalidTerminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionErrorKind {
    InvalidRequest,
    Registry(RegistryError),
    Transport(Failure),
    Reply(ReplyError),
    Cancelled,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionFailure {
    pub kind: ExecutionErrorKind,
    pub delivery: Delivery,
}
impl std::fmt::Display for ExecutionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} ({:?})", self.kind, self.delivery)
    }
}
impl std::error::Error for ExecutionFailure {}
impl ExecutionFailure {
    fn before(kind: ExecutionErrorKind) -> Self {
        Self {
            kind,
            delivery: Delivery::NotAttempted,
        }
    }
    fn after(kind: ExecutionErrorKind) -> Self {
        Self {
            kind,
            delivery: Delivery::MayHaveReachedProvider,
        }
    }
    fn registry(error: RegistryError) -> Self {
        match error {
            RegistryError::Profile(ProfileError::Transport(failure)) => Self {
                kind: ExecutionErrorKind::Transport(failure),
                delivery: failure.delivery,
            },
            _ => Self::before(ExecutionErrorKind::Registry(error)),
        }
    }
}

/// Single-use, owned request authorized for one exact profile/model/context.
/// No Clone, Debug, Serialize or public constructor.
pub struct PreparedExecution {
    incarnation: Arc<()>,
    preparation_identity: Arc<()>,
    scope: ProfileVersion,
    model: ModelId,
    context_sha256: [u8; 32],
    request_sha256: [u8; 32],
    body: PreparedRequestBody,
}
/// Opaque current-process comparison witness. It cannot execute or be serialized.
pub struct PreparedCompletionWitness(Arc<()>);

impl PreparedExecution {
    pub fn completion_witness(&self) -> PreparedCompletionWitness {
        PreparedCompletionWitness(self.preparation_identity.clone())
    }
    pub fn belongs_to(&self, registry: &ProviderRegistry) -> bool {
        Arc::ptr_eq(&self.incarnation, &registry.incarnation)
    }
    #[cfg(feature = "persisted-team-profile-set")]
    pub fn matches_team_profile_set(&self, witness: &super::TeamProfileSetRegistryWitness) -> bool {
        witness.matches_prepared_identity(&self.incarnation, self.scope)
    }
    pub fn profile_version(&self) -> ProfileVersion {
        self.scope
    }
    pub fn model(&self) -> &ModelId {
        &self.model
    }
    pub fn context_sha256(&self) -> [u8; 32] {
        self.context_sha256
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
}

/// Native consent prompt, holding exact validated request privately. No
/// Clone, Debug, Display, Serialize, public constructor or IPC token. Drop
/// on denial/cancellation. It cannot dispatch until consumed by the trusted
/// native owner after real human confirmation.
pub struct DispatchConsentChallenge {
    prepared: PreparedExecution,
    message_count: usize,
    content_bytes: usize,
}

/// Borrowed destination and scope exclusively for a trusted native consent
/// dialog. The URL path itself may be private; never log or marshal this view
/// to a renderer. No credential/header/body or mutable endpoint is exposed.
/// Host names and paths use the exact HTTP client's canonical representation;
/// no DNS lookup occurs here.
pub struct DispatchConsentView<'a> {
    destination: &'a reqwest::Url,
    prepared: &'a PreparedExecution,
    credential_status: super::CredentialStatus,
    message_count: usize,
    content_bytes: usize,
}
impl DispatchConsentView<'_> {
    pub fn scheme(&self) -> &str {
        self.destination.scheme()
    }
    pub fn host(&self) -> &str {
        self.destination.host_str().expect("validated endpoint")
    }
    pub fn port(&self) -> u16 {
        self.destination
            .port_or_known_default()
            .expect("validated scheme")
    }
    pub fn path(&self) -> &str {
        self.destination.path()
    }
    pub fn profile_version(&self) -> ProfileVersion {
        self.prepared.profile_version()
    }
    pub fn model(&self) -> &ModelId {
        self.prepared.model()
    }
    pub fn context_sha256(&self) -> [u8; 32] {
        self.prepared.context_sha256()
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.prepared.request_sha256()
    }
    pub fn credential_status(&self) -> super::CredentialStatus {
        self.credential_status
    }
    pub fn message_count(&self) -> usize {
        self.message_count
    }
    pub fn content_bytes(&self) -> usize {
        self.content_bytes
    }
}

/// Initially support only the native durable transcript's exact text shape.
/// Unknown fields (even null) must not silently add outbound instructions
/// outside the content scope reviewed by the native consent dialog.
pub(crate) fn consent_content_scope(request: &Value) -> Result<(usize, usize), ExecutionFailure> {
    let invalid = || ExecutionFailure::before(ExecutionErrorKind::InvalidRequest);
    let object = request.as_object().ok_or_else(invalid)?;
    if object
        .keys()
        .any(|k| !matches!(k.as_str(), "model" | "stream" | "n" | "messages"))
    {
        return Err(invalid());
    }
    let messages = object
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    if messages.is_empty() || messages.len() > 1024 {
        return Err(invalid());
    }
    let mut content_bytes = 0usize;
    for message in messages {
        let item = message.as_object().ok_or_else(invalid)?;
        if item.len() != 2
            || !matches!(
                item.get("role").and_then(Value::as_str),
                Some("user" | "assistant")
            )
        {
            return Err(invalid());
        }
        let content = item
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        if content.trim().is_empty() || content.contains('\0') {
            return Err(invalid());
        }
        content_bytes = content_bytes
            .checked_add(content.len())
            .ok_or_else(invalid)?;
        if content_bytes > 1024 * 1024 {
            return Err(invalid());
        }
    }
    if messages
        .last()
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
        != Some("user")
    {
        return Err(invalid());
    }
    Ok((messages.len(), content_bytes))
}

/// Created only by execute after valid assistant text, one choice index zero,
/// stop finish, explicit Done marker, and successful clean HTTP EOF.
/// No Clone, Debug, Serialize or public constructor; never a network replay
/// token. The trusted owner must verify all binding fields before publishing
/// or atomically committing into its own durable journal.
pub struct CompletionEvidence {
    incarnation: Arc<()>,
    preparation_identity: Arc<()>,
    scope: ProfileVersion,
    model: ModelId,
    context_sha256: [u8; 32],
    request_sha256: [u8; 32],
    body: String,
    usage: Option<crate::Usage>,
}
impl CompletionEvidence {
    pub fn matches_preparation(&self, witness: &PreparedCompletionWitness) -> bool {
        Arc::ptr_eq(&self.preparation_identity, &witness.0)
    }
    /// Verify process-local registry identity only; caller must additionally
    /// match the durable run/fence/selection and request/context digests.
    pub fn belongs_to(&self, registry: &ProviderRegistry) -> bool {
        Arc::ptr_eq(&self.incarnation, &registry.incarnation)
    }
    pub fn profile_version(&self) -> ProfileVersion {
        self.scope
    }
    pub fn model(&self) -> &ModelId {
        &self.model
    }
    pub fn context_sha256(&self) -> [u8; 32] {
        self.context_sha256
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
    pub fn body(&self) -> &str {
        &self.body
    }
    /// Verified token usage emitted by the upstream stream, if provided.
    /// Returns `None` when the upstream omitted usage; never fabricated.
    pub fn usage(&self) -> Option<&crate::Usage> {
        self.usage.as_ref()
    }
    /// Consume only after the owner verifies exact durable binding.
    pub fn into_body(self) -> String {
        self.body
    }
}

#[derive(Default)]
struct Collector {
    body: String,
    usage: Option<crate::Usage>,
    finished: bool,
    done: bool,
    refusal: bool,
    non_success: Option<ReplyError>,
}
impl Collector {
    fn accept(&mut self, event: Event) -> Result<(), ReplyError> {
        if self.done {
            return Err(ReplyError::InvalidTerminal);
        }
        match event {
            Event::Delta(delta) => {
                if delta.index != 0 {
                    return Err(ReplyError::UnexpectedChoice);
                }
                if self.finished {
                    return Err(ReplyError::InvalidFinish);
                }
                if delta
                    .role
                    .as_deref()
                    .is_some_and(|role| role != "assistant")
                {
                    return Err(ReplyError::UnexpectedRole);
                }
                // Known reasoning metadata is shape-checked and discarded by
                // the decoder. A structured refusal is not an assistant reply.
                // Preserve validation through the real finish, Done and EOF.
                if !delta.tools.is_empty() {
                    return Err(ReplyError::UnsupportedContent);
                }
                self.refusal |= delta.refusal;
                if let Some(text) = delta.content {
                    if text.contains('\0') {
                        return Err(ReplyError::InvalidText);
                    }
                    if text.len() > MAX_ASSISTANT_BODY_BYTES.saturating_sub(self.body.len()) {
                        return Err(ReplyError::BodyTooLarge);
                    }
                    self.body.push_str(&text);
                }
            }
            Event::Finish { index, reason } => {
                if index != 0 {
                    return Err(ReplyError::UnexpectedChoice);
                }
                if self.finished {
                    return Err(ReplyError::InvalidFinish);
                }
                self.non_success = match reason {
                    FinishReason::Stop if self.refusal => Some(ReplyError::Refused),
                    FinishReason::Stop => None,
                    FinishReason::Length => Some(ReplyError::Incomplete),
                    FinishReason::ContentFilter => Some(ReplyError::Filtered),
                    FinishReason::ToolCalls | FinishReason::FunctionCall => {
                        Some(ReplyError::UnsupportedContent)
                    }
                    FinishReason::Other => Some(ReplyError::UnsupportedFinish),
                };
                self.finished = true;
            }
            Event::Usage(usage) => {
                // Arithmetic is decoder-validated. Product receipts may
                // claim final upstream usage only AFTER the real choice
                // finish (including the same finish+usage chunk). Early
                // partial usage must not become a fabricated final count.
                if !self.finished || self.usage.is_some() {
                    return Err(ReplyError::InvalidTerminal);
                }
                self.usage = Some(usage);
            }
            Event::Done => {
                if !self.finished {
                    return Err(ReplyError::InvalidTerminal);
                }
                if self.non_success.is_none() && self.body.trim().is_empty() {
                    return Err(ReplyError::InvalidText);
                }
                self.done = true;
            }
        }
        Ok(())
    }
    fn complete(self) -> Result<(String, Option<crate::Usage>), ReplyError> {
        if !self.finished || !self.done {
            return Err(ReplyError::InvalidTerminal);
        }
        if let Some(error) = self.non_success {
            return Err(error);
        }
        Ok((self.body, self.usage))
    }
}

impl ProviderRegistry {
    /// Consumes one host-attested dispatch approval and validates model and
    /// exact request shape before any transport operation. The context digest
    /// must originate in a durable transcript admission, not a renderer value.
    pub fn prepare_execution(
        &self,
        approval: Approval,
        context_sha256: [u8; 32],
        model: ModelId,
        request: Value,
    ) -> Result<PreparedExecution, ExecutionFailure> {
        let scope = approval.scope;
        self.checked(approval, Operation::Dispatch)
            .map_err(ExecutionFailure::registry)?;
        self.prepare_for_scope(scope, context_sha256, model, request)
    }

    fn prepare_for_scope(
        &self,
        scope: ProfileVersion,
        context_sha256: [u8; 32],
        model: ModelId,
        request: Value,
    ) -> Result<PreparedExecution, ExecutionFailure> {
        let entry = self.entries.get(&scope.id()).ok_or_else(|| {
            ExecutionFailure::before(ExecutionErrorKind::Registry(RegistryError::MissingProfile))
        })?;
        if entry.version != scope {
            return Err(ExecutionFailure::registry(RegistryError::StaleRevision));
        }
        if entry.model != model
            || request.get("model").and_then(Value::as_str) != Some(model.as_str())
        {
            return Err(ExecutionFailure::before(ExecutionErrorKind::Registry(
                RegistryError::ModelMismatch,
            )));
        }
        if !request.is_object()
            || request.get("n").is_some_and(|n| n.as_u64() != Some(1))
            || [
                "tools",
                "tool_choice",
                "functions",
                "function_call",
                "audio",
                "modalities",
            ]
            .iter()
            .any(|field| request.get(field).is_some_and(|v| !v.is_null()))
        {
            return Err(ExecutionFailure::before(ExecutionErrorKind::InvalidRequest));
        }
        // Hash the exact validated bytes once and retain that move-only
        // buffer through native consent. Dispatch uses these very bytes.
        let body =
            PreparedRequestBody::from_request(&request).map_err(|failure| ExecutionFailure {
                kind: ExecutionErrorKind::Transport(failure),
                delivery: failure.delivery,
            })?;
        let request_sha256 = body.sha256();
        Ok(PreparedExecution {
            incarnation: Arc::clone(&self.incarnation),
            preparation_identity: Arc::new(()),
            scope,
            model,
            context_sha256,
            request_sha256,
            body,
        })
    }

    /// Create a private single-use challenge for actual native confirmation.
    /// The owner must obtain authorized durable context and construct the
    /// request itself, not accept arbitrary destination or request from IPC.
    /// This validates scope without minting approval or attempting transport.
    pub fn dispatch_consent_challenge(
        &self,
        scope: ProfileVersion,
        context_sha256: [u8; 32],
        model: ModelId,
        request: Value,
    ) -> Result<DispatchConsentChallenge, ExecutionFailure> {
        let (message_count, content_bytes) = consent_content_scope(&request)?;
        let prepared = self.prepare_for_scope(scope, context_sha256, model, request)?;
        let challenge = DispatchConsentChallenge {
            prepared,
            message_count,
            content_bytes,
        };
        self.dispatch_consent_view(&challenge)?;
        Ok(challenge)
    }

    /// This view is intentionally not IPC-safe. The native owner shows the
    /// canonical host/path/port and exact content scope to the user and keeps
    /// the opaque challenge itself in native memory until a decision.
    pub fn dispatch_consent_view<'a>(
        &'a self,
        challenge: &'a DispatchConsentChallenge,
    ) -> Result<DispatchConsentView<'a>, ExecutionFailure> {
        let prepared = &challenge.prepared;
        if !Arc::ptr_eq(&self.incarnation, &prepared.incarnation) {
            return Err(ExecutionFailure::registry(RegistryError::WrongRegistry));
        }
        let entry = self
            .entries
            .get(&prepared.scope.id())
            .ok_or_else(|| ExecutionFailure::registry(RegistryError::MissingProfile))?;
        if entry.version != prepared.scope {
            return Err(ExecutionFailure::registry(RegistryError::StaleRevision));
        }
        if entry.model != prepared.model {
            return Err(ExecutionFailure::registry(RegistryError::ModelMismatch));
        }
        let credential_status = entry.profile.credential_status();
        if credential_status == super::CredentialStatus::Missing {
            return Err(ExecutionFailure::registry(RegistryError::Credential(
                crate::profile::CredentialError::MissingBearer,
            )));
        }
        Ok(DispatchConsentView {
            destination: entry.profile.endpoint().canonical_url(),
            prepared,
            credential_status,
            message_count: challenge.message_count,
            content_bytes: challenge.content_bytes,
        })
    }

    /// Trusted native attestation only: call *after* the actual user approved
    /// the exact view and durable context, never from an unconditional IPC
    /// command. A stale/replaced profile requires a new challenge. No network
    /// is attempted and the host must still atomically admit the durable run.
    pub fn confirm_dispatch_by_host(
        &self,
        challenge: DispatchConsentChallenge,
    ) -> Result<PreparedExecution, ExecutionFailure> {
        self.dispatch_consent_view(&challenge)?;
        Ok(challenge.prepared)
    }

    /// The prepared execution is moved in, consumed once and never returned.
    /// After dispatch, errors/cancel/protocol violations remain ambiguous
    /// remote effects. No retries or alternative channels are attempted.
    pub async fn execute(
        &self,
        prepared: PreparedExecution,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<CompletionEvidence, ExecutionFailure> {
        self.execute_observed(prepared, transport, cancellation, |_| {})
            .await
    }

    // Sealed non-fixture candidate. No generic public continuation producer:
    // the original registry incarnation survives into the existing collector.
    #[cfg(feature = "project-product-wire-preparation")]
    pub(in crate::registry) async fn execute_project_product_continuation(
        &self,
        dispatch: super::project_evidence::product_wire::ProductContinuationDispatch,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<CompletionEvidence, ExecutionFailure> {
        let (incarnation, binding, body) = dispatch.into_payload();
        if !Arc::ptr_eq(&incarnation, &self.incarnation)
            || body.sha256() != binding.continuation.request_sha256
        {
            return Err(ExecutionFailure::before(ExecutionErrorKind::InvalidRequest));
        }
        self.execute(
            PreparedExecution {
                incarnation,
                preparation_identity: Arc::new(()),
                scope: binding.initial.profile,
                model: binding.initial.model,
                context_sha256: binding.continuation.context_sha256,
                request_sha256: binding.continuation.request_sha256,
                body,
            },
            transport,
            cancellation,
        )
        .await
    }

    // Only the private provider continuation rehearsal owns a verified
    // immutable synthetic fixture body here. The trusted v7 actor/runtime
    // must separately prove fresh admission and acknowledgement.
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub(super) async fn execute_project_fixture_continuation(
        &self,
        dispatch: super::project_evidence::owned_continuation_fixture::FixtureContinuationDispatch,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<CompletionEvidence, ExecutionFailure> {
        let (binding, body) = dispatch.into_payload();
        if body.sha256() != binding.request_sha256 {
            return Err(ExecutionFailure::before(ExecutionErrorKind::InvalidRequest));
        }
        self.execute(
            PreparedExecution {
                incarnation: Arc::clone(&self.incarnation),
                preparation_identity: Arc::new(()),
                scope: binding.profile,
                model: binding.model,
                context_sha256: binding.context_sha256,
                request_sha256: binding.request_sha256,
                body,
            },
            transport,
            cancellation,
        )
        .await
    }

    async fn stream_prepared_text(
        &self,
        approval: Approval,
        transport: &Transport,
        model: &ModelId,
        body: PreparedRequestBody,
        cancellation: &Cancellation,
        emit: impl FnMut(Event),
    ) -> Result<(), RegistryError> {
        // Same registry authorization as public direct stream; the model
        // was matched to the exact body before serialization and is still
        // separately checked against the current scoped profile revision.
        let id = self.checked(approval, Operation::Dispatch)?;
        let entry = self.entries.get(&id).ok_or(RegistryError::MissingProfile)?;
        if model != &entry.model {
            return Err(RegistryError::ModelMismatch);
        }
        entry
            .profile
            .stream_prepared(transport, body, cancellation, emit)
            .await
            .map_err(RegistryError::Profile)
    }

    /// Report only newly accepted assistant text. These fragments carry no
    /// completion authority. Never persist them or use them as context.
    pub async fn execute_observed(
        &self,
        prepared: PreparedExecution,
        transport: &Transport,
        cancellation: &Cancellation,
        mut observe: impl FnMut(&str),
    ) -> Result<CompletionEvidence, ExecutionFailure> {
        if !Arc::ptr_eq(&self.incarnation, &prepared.incarnation) {
            return Err(ExecutionFailure::before(ExecutionErrorKind::Registry(
                RegistryError::WrongRegistry,
            )));
        }
        if cancellation.is_cancelled() {
            return Err(ExecutionFailure::before(ExecutionErrorKind::Cancelled));
        }
        let PreparedExecution {
            incarnation,
            preparation_identity,
            scope,
            model,
            context_sha256,
            request_sha256,
            body,
        } = prepared;
        let inner = Cancellation::new();
        let mut collector = Collector::default();
        let mut rejected = None;
        // Revalidation through the private registry prepared stream rejects
        // stale profile revision or model at dispatch. Use an internal cancellation signal for
        // protocol faults so the caller's user-cancel token is not mutated.
        let result = tokio::select! {
            biased;
            _=cancellation.cancelled()=>{
                inner.cancel();
                return Err(ExecutionFailure::after(ExecutionErrorKind::Cancelled));
            }
            result=self.stream_prepared_text(
                Approval{scope,operation:Operation::Dispatch,incarnation: Arc::clone(&incarnation)},
                transport,&model,body,&inner,
                |event|{
                    if rejected.is_some() { return; }
                    let offset = collector.body.len();
                    if let Err(err) = collector.accept(event) {
                        rejected = Some(err);
                        inner.cancel();
                    } else if !collector.refusal && !cancellation.is_cancelled() && collector.body.len() > offset {
                        observe(&collector.body[offset..]);
                    }
                }
            ) => result,
        };
        if let Some(error) = rejected {
            return Err(ExecutionFailure::after(ExecutionErrorKind::Reply(error)));
        }
        result.map_err(ExecutionFailure::registry)?;
        let (body, usage) = collector
            .complete()
            .map_err(|error| ExecutionFailure::after(ExecutionErrorKind::Reply(error)))?;
        // Publish completion at this final cancellation boundary. A later
        // cancellation belongs to the already-completed execution.
        if cancellation.is_cancelled() {
            return Err(ExecutionFailure::after(ExecutionErrorKind::Cancelled));
        }
        Ok(CompletionEvidence {
            incarnation,
            preparation_identity,
            scope,
            model,
            context_sha256,
            request_sha256,
            body,
            usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Delta,
        profile::AuthenticationMode,
        registry::{ApprovedProfile, ProfileSummary},
        transport::{
            Endpoint, Timeouts, request_bytes, test_request_serializations,
            tests::{headers, normal_transport, read_request, read_request_bytes, serve},
        },
    };
    use std::io::Write;

    fn consent_request() -> Value {
        serde_json::json!({"model":"fixture","stream":true,"n":1,"messages":[
            {"role":"assistant","content":"old reply"},
            {"role":"user","content":"你好"}
        ]})
    }

    #[test]
    fn native_consent_view_uses_same_canonical_destination_and_exact_content_scope() {
        let mut registry = ProviderRegistry::new();
        let first = registry
            .create(ApprovedProfile::confirmed_by_host(
                Endpoint::https("HTTPS://ExAmPlE.org:443/a/../v1/%E4%BD%A0").unwrap(),
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::BearerRequired,
            ))
            .unwrap();
        let request = consent_request();
        let context = [17; 32];
        assert!(matches!(
            registry.dispatch_consent_challenge(
                first.version,
                context,
                first.model.clone(),
                request.clone()
            ),
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Registry(RegistryError::Credential(
                    crate::profile::CredentialError::MissingBearer
                )),
                delivery: Delivery::NotAttempted
            })
        ));
        let ready = registry
            .set_bearer(
                registry.confirmed_approval(first.version, Operation::SetBearer),
                "synthetic-private-key".into(),
            )
            .unwrap();
        let challenge = registry
            .dispatch_consent_challenge(
                ready.version,
                context,
                ready.model.clone(),
                request.clone(),
            )
            .unwrap();
        let expected_hash: [u8; 32] = Sha256::digest(request_bytes(&request).unwrap()).into();
        {
            let view = registry.dispatch_consent_view(&challenge).unwrap();
            assert_eq!(view.scheme(), "https");
            assert_eq!(view.host(), "example.org");
            assert_eq!(view.port(), 443);
            assert_eq!(view.path(), "/v1/%E4%BD%A0");
            assert_eq!(view.profile_version(), ready.version);
            assert_eq!(view.model(), &ready.model);
            assert_eq!(view.context_sha256(), context);
            assert_eq!(view.request_sha256(), expected_hash);
            assert_eq!(view.message_count(), 2);
            assert_eq!(view.content_bytes(), 15);
            assert_eq!(
                view.credential_status(),
                super::super::CredentialStatus::Ready
            );
        }
        let public_readback = format!("{:?}", registry.list());
        for forbidden in [
            "synthetic-private-key",
            "example.org",
            "/v1/",
            "old reply",
            "你好",
        ] {
            assert!(!public_readback.contains(forbidden));
        }
        let prepared = registry.confirm_dispatch_by_host(challenge).unwrap();
        assert_eq!(prepared.profile_version(), ready.version);
        assert_eq!(prepared.model(), &ready.model);
        assert_eq!(prepared.context_sha256(), context);
        assert_eq!(prepared.request_sha256(), expected_hash);
    }

    #[test]
    fn native_consent_refuses_stale_wrong_registry_and_hidden_content() {
        let mut a = ProviderRegistry::new();
        let mut b = ProviderRegistry::new();
        let other = b
            .create(ApprovedProfile::confirmed_by_host(
                Endpoint::loopback_http("http://[::1]:19081/v1").unwrap(),
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::BearerRequired,
            ))
            .unwrap();
        let other = b
            .set_bearer(
                b.confirmed_approval(other.version, Operation::SetBearer),
                "different-key".into(),
            )
            .unwrap();
        let first = a
            .create(ApprovedProfile::confirmed_by_host(
                Endpoint::loopback_http("http://[::1]:19080/v1").unwrap(),
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::BearerRequired,
            ))
            .unwrap();
        let first = a
            .set_bearer(
                a.confirmed_approval(first.version, Operation::SetBearer),
                "fixture-key".into(),
            )
            .unwrap();
        let request = consent_request();
        let make = |registry: &ProviderRegistry| {
            registry
                .dispatch_consent_challenge(
                    first.version,
                    [2; 32],
                    first.model.clone(),
                    request.clone(),
                )
                .unwrap()
        };
        let challenge = make(&a);
        let view = a.dispatch_consent_view(&challenge).unwrap();
        assert_eq!(view.host(), "[::1]");
        assert_eq!(view.port(), 19080);
        assert_eq!(view.scheme(), "http");
        assert_eq!(other.version, first.version);
        assert!(matches!(
            b.dispatch_consent_view(&challenge),
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Registry(RegistryError::WrongRegistry),
                delivery: Delivery::NotAttempted
            })
        ));
        assert!(matches!(
            b.confirm_dispatch_by_host(challenge),
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Registry(RegistryError::WrongRegistry),
                delivery: Delivery::NotAttempted
            })
        ));
        let stale = make(&a);
        let rotated = a
            .set_bearer(
                a.confirmed_approval(first.version, Operation::SetBearer),
                "rotated-key".into(),
            )
            .unwrap();
        assert!(matches!(
            a.dispatch_consent_view(&stale),
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Registry(RegistryError::StaleRevision),
                delivery: Delivery::NotAttempted
            })
        ));
        assert!(matches!(
            a.confirm_dispatch_by_host(stale),
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Registry(RegistryError::StaleRevision),
                delivery: Delivery::NotAttempted
            })
        ));
        for bad in [
            serde_json::json!({"model":"fixture","stream":true,"messages":[]}),
            serde_json::json!({"model":"fixture","stream":true,"messages":[{"role":"user","content":[{"type":"text","text":"not counted"}]}]}),
            serde_json::json!({"model":"fixture","stream":true,"messages":[{"role":"system","content":"hidden"}]}),
            serde_json::json!({"model":"fixture","stream":true,"messages":[{"role":"user","content":"text","extra":"hidden"}]}),
            serde_json::json!({"model":"fixture","stream":true,"messages":[{"role":"user","content":"text"}],"metadata":"hidden"}),
            serde_json::json!({"model":"fixture","stream":true,"messages":[{"role":"user","content":"text"},{"role":"assistant","content":"wrong ending"}]}),
            serde_json::json!({"model":"fixture","stream":true,"messages":[{"role":"user","content":"a".repeat(1024*1024+1)}]}),
        ] {
            assert!(matches!(
                a.dispatch_consent_challenge(rotated.version, [2; 32], rotated.model.clone(), bad),
                Err(ExecutionFailure {
                    kind: ExecutionErrorKind::InvalidRequest,
                    delivery: Delivery::NotAttempted
                })
            ));
        }
    }

    fn delta(index: u32, text: &str) -> Event {
        Event::Delta(Delta {
            index,
            role: Some("assistant".into()),
            content: Some(text.into()),
            refusal: false,
            reasoning: false,
            tools: Vec::new(),
        })
    }
    fn registry(endpoint: Endpoint) -> (ProviderRegistry, ProfileSummary) {
        let mut registry = ProviderRegistry::new();
        let profile = registry
            .create(ApprovedProfile::confirmed_by_host(
                endpoint,
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::Anonymous,
            ))
            .unwrap();
        (registry, profile)
    }
    fn approved(registry: &ProviderRegistry, summary: &ProfileSummary) -> Approval {
        registry.confirmed_approval(summary.version, Operation::Dispatch)
    }
    fn request() -> Value {
        serde_json::json!({"model":"fixture","messages":[{"role":"user","content":"fixed"}],"stream":true,"n":1})
    }

    #[test]
    fn collector_limits_choice_finish_role_and_text() {
        let mut c = Collector::default();
        assert_eq!(
            c.accept(delta(1, "wrong")),
            Err(ReplyError::UnexpectedChoice)
        );
        let Event::Delta(mut role) = delta(0, "text") else {
            unreachable!()
        };
        role.role = Some("user".into());
        assert_eq!(
            c.accept(Event::Delta(role)),
            Err(ReplyError::UnexpectedRole)
        );
        assert_eq!(c.accept(delta(0, "nul\0")), Err(ReplyError::InvalidText));
        let Event::Delta(mut reasoning) = delta(0, "") else {
            unreachable!()
        };
        reasoning.reasoning = true;
        c.accept(Event::Delta(reasoning)).unwrap();
        c.accept(delta(0, &"x".repeat(MAX_ASSISTANT_BODY_BYTES)))
            .unwrap();
        assert_eq!(c.accept(delta(0, "x")), Err(ReplyError::BodyTooLarge));
        assert_eq!(c.accept(Event::Done), Err(ReplyError::InvalidTerminal));
        c.accept(Event::Finish {
            index: 0,
            reason: FinishReason::Stop,
        })
        .unwrap();
        c.accept(Event::Done).unwrap();
        assert_eq!(c.complete().unwrap().0.len(), MAX_ASSISTANT_BODY_BYTES);
        let mut blank = Collector::default();
        blank.accept(delta(0, " \n")).unwrap();
        blank
            .accept(Event::Finish {
                index: 0,
                reason: FinishReason::Stop,
            })
            .unwrap();
        assert_eq!(blank.accept(Event::Done), Err(ReplyError::InvalidText));
        assert_eq!(
            Collector::default().complete(),
            Err(ReplyError::InvalidTerminal)
        );
    }

    #[tokio::test]
    async fn actual_early_usage_is_not_a_final_completion_receipt() {
        let body = concat!(
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":0,\"total_tokens\":1}}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"later text\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let (endpoint, task) = serve(move |mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "text/event-stream", body.len());
            let _ = socket.write_all(body.as_bytes());
        });
        let (registry, profile) = registry(endpoint);
        let prepared = registry
            .prepare_execution(
                approved(&registry, &profile),
                [1; 32],
                profile.model.clone(),
                request(),
            )
            .unwrap();
        let result = registry
            .execute(prepared, &normal_transport(), &Cancellation::new())
            .await;
        assert_eq!(
            result.err(),
            Some(ExecutionFailure {
                kind: ExecutionErrorKind::Reply(ReplyError::InvalidTerminal),
                delivery: Delivery::MayHaveReachedProvider
            })
        );
        task.join().unwrap();
    }

    #[tokio::test]
    async fn actual_loopback_terminal_evidence_binds_exact_context_and_request() {
        let body = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\",\"reasoning_content\":\"synthetic hidden\"}}],\"usage\":null}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello \",\"reasoning_content\":null,\"refusal\":\"\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"世界\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\n",
            "data: [DONE]\n\n"
        );
        let (endpoint, task) = serve(move |mut socket| {
            let (_, actual) = read_request(&mut socket);
            assert_eq!(actual, request());
            headers(&mut socket, "text/event-stream", body.len());
            socket.write_all(body.as_bytes()).unwrap();
        });
        let (registry, profile) = registry(endpoint);
        let context = [7u8; 32];
        let prepared = registry
            .prepare_execution(
                approved(&registry, &profile),
                context,
                profile.model.clone(),
                request(),
            )
            .unwrap();
        let digest: [u8; 32] = Sha256::digest(request_bytes(&request()).unwrap()).into();
        assert_eq!(prepared.request_sha256(), digest);
        let witness = prepared.completion_witness();
        let separately_prepared = registry
            .prepare_execution(
                approved(&registry, &profile),
                context,
                profile.model.clone(),
                request(),
            )
            .unwrap();
        assert_eq!(separately_prepared.request_sha256(), digest);
        assert_eq!(separately_prepared.context_sha256(), context);
        let foreign_witness = separately_prepared.completion_witness();
        drop(separately_prepared);
        let evidence = registry
            .execute(prepared, &normal_transport(), &Cancellation::new())
            .await
            .unwrap();
        assert!(evidence.belongs_to(&registry));
        assert!(evidence.matches_preparation(&witness));
        assert!(!evidence.matches_preparation(&foreign_witness));
        let (other, other_profile) =
            self::registry(Endpoint::https("https://other.invalid/v1").unwrap());
        assert_eq!(other_profile.version, profile.version);
        assert_eq!(other_profile.model, profile.model);
        assert!(!evidence.belongs_to(&other));
        assert_eq!(evidence.profile_version(), profile.version);
        assert_eq!(evidence.model(), &profile.model);
        assert_eq!(evidence.context_sha256(), context);
        assert_eq!(evidence.request_sha256(), digest);
        assert_eq!(evidence.into_body(), "hello 世界");
        task.join().unwrap();
    }

    #[tokio::test]
    async fn approved_large_body_is_serialized_once_and_exact_bytes_reach_one_http_post() {
        let request = serde_json::json!({
            "model":"fixture","stream":true,"n":1,
            "messages":[{"role":"user","content":"x".repeat(1024 * 1024)}]
        });
        // Independent old serializer expectation; start the counter AFTER
        // computing expected bytes. Actual preparation and transport must
        // add exactly one serialization total.
        let expected = request_bytes(&request).unwrap();
        let expected_digest: [u8; 32] = Sha256::digest(&expected).into();
        let before = test_request_serializations();
        let reply = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let (endpoint, thread) = serve(move |mut socket| {
            let (header, actual) = read_request_bytes(&mut socket);
            assert!(header.starts_with("POST /v1/chat/completions "));
            assert_eq!(actual, expected);
            headers(&mut socket, "text/event-stream", reply.len());
            socket.write_all(reply.as_bytes()).unwrap();
        });
        let (registry, profile) = registry(endpoint);
        let challenge = registry
            .dispatch_consent_challenge(profile.version, [9; 32], profile.model.clone(), request)
            .unwrap();
        assert_eq!(test_request_serializations(), before + 1);
        let consent = registry.dispatch_consent_view(&challenge).unwrap();
        assert_eq!(consent.request_sha256(), expected_digest);
        assert_eq!(consent.content_bytes(), 1024 * 1024);
        let prepared = registry.confirm_dispatch_by_host(challenge).unwrap();
        assert_eq!(prepared.request_sha256(), expected_digest);
        let evidence = registry
            .execute(prepared, &normal_transport(), &Cancellation::new())
            .await
            .unwrap();
        assert_eq!(test_request_serializations(), before + 1);
        assert_eq!(evidence.request_sha256(), expected_digest);
        assert_eq!(evidence.into_body(), "ok");
        thread.join().unwrap();
    }

    #[tokio::test]
    async fn no_durable_evidence_for_incomplete_or_nonstop_stream() {
        for (body, expected) in [
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"stop\"}]}\n\n",
                None,
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
                Some(ReplyError::Incomplete),
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"refusal\":\"synthetic refusal\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                Some(ReplyError::Refused),
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"content_filter\"}]}\n\ndata: [DONE]\n\n",
                Some(ReplyError::Filtered),
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n",
                Some(ReplyError::UnsupportedContent),
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"unknown-private-metadata\"}]}\n\ndata: [DONE]\n\n",
                Some(ReplyError::UnsupportedFinish),
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"synthetic hidden\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                Some(ReplyError::InvalidText),
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"synthetic\"}}]}}]}\n\n",
                Some(ReplyError::UnsupportedContent),
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"function_call\":{}},\"finish_reason\":\"function_call\"}]}\n\ndata: [DONE]\n\n",
                None,
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"audio\":{}}}]}\n\n",
                None,
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"refusal\":\"synthetic\"},\"finish_reason\":\"stop\"}]}\n\n",
                None,
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\ntrailing",
                None,
            ),
        ] {
            let (endpoint, task) = serve(move |mut socket| {
                let _ = read_request(&mut socket);
                headers(&mut socket, "text/event-stream", body.len());
                let _ = socket.write_all(body.as_bytes());
            });
            let (registry, profile) = registry(endpoint);
            let prepared = registry
                .prepare_execution(
                    approved(&registry, &profile),
                    [1; 32],
                    profile.model.clone(),
                    request(),
                )
                .unwrap();
            let error = registry
                .execute(prepared, &normal_transport(), &Cancellation::new())
                .await
                .err()
                .unwrap();
            assert_eq!(error.delivery, Delivery::MayHaveReachedProvider);
            if let Some(reply) = expected {
                assert_eq!(error.kind, ExecutionErrorKind::Reply(reply));
            } else {
                assert!(matches!(error.kind, ExecutionErrorKind::Transport(_)));
            }
            task.join().unwrap();
        }
    }

    #[tokio::test]
    async fn cancellation_after_actual_post_is_uncertain_without_evidence() {
        let cancel = Cancellation::new();
        let server_cancel = cancel.clone();
        let (endpoint, task) = serve(move |mut socket| {
            let (_, actual) = read_request(&mut socket);
            assert_eq!(actual, request());
            server_cancel.cancel();
        });
        let (registry, profile) = registry(endpoint);
        let prepared = registry
            .prepare_execution(
                approved(&registry, &profile),
                [2; 32],
                profile.model.clone(),
                request(),
            )
            .unwrap();
        assert!(matches!(
            registry
                .execute(prepared, &normal_transport(), &cancel)
                .await,
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Cancelled,
                delivery: Delivery::MayHaveReachedProvider,
            })
        ));
        task.join().unwrap();
    }

    #[tokio::test]
    async fn prepared_execution_cannot_cross_equal_profile_versions_between_registries() {
        let a_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let b_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        a_listener.set_nonblocking(true).unwrap();
        b_listener.set_nonblocking(true).unwrap();
        let (a, a_profile) = registry(
            Endpoint::loopback_http(&format!("http://{}", a_listener.local_addr().unwrap()))
                .unwrap(),
        );
        let (b, b_profile) = registry(
            Endpoint::loopback_http(&format!("http://{}", b_listener.local_addr().unwrap()))
                .unwrap(),
        );
        assert_eq!(a_profile.version, b_profile.version);
        assert_eq!(a_profile.model, b_profile.model);
        let wrong_approval = a.confirmed_approval(a_profile.version, Operation::Dispatch);
        assert!(matches!(
            b.prepare_execution(wrong_approval, [1; 32], b_profile.model.clone(), request()),
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Registry(RegistryError::WrongRegistry),
                delivery: Delivery::NotAttempted
            })
        ));
        let prepared = a
            .prepare_execution(
                approved(&a, &a_profile),
                [1; 32],
                a_profile.model.clone(),
                request(),
            )
            .unwrap();
        assert!(matches!(
            b.execute(prepared, &normal_transport(), &Cancellation::new())
                .await,
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Registry(RegistryError::WrongRegistry),
                delivery: Delivery::NotAttempted
            })
        ));
        assert!(matches!(a_listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        assert!(matches!(b_listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }

    #[tokio::test]
    async fn stale_prepared_request_cancel_and_unsupported_config_never_dispatch() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let (mut registry, profile) = registry(
            Endpoint::loopback_http(&format!("http://{}", listener.local_addr().unwrap())).unwrap(),
        );
        let mut invalid = request();
        invalid["n"] = 2.into();
        assert!(matches!(
            registry.prepare_execution(
                approved(&registry, &profile),
                [0; 32],
                profile.model.clone(),
                invalid
            ),
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::InvalidRequest,
                delivery: Delivery::NotAttempted
            })
        ));
        let prepared = registry
            .prepare_execution(
                approved(&registry, &profile),
                [0; 32],
                profile.model.clone(),
                request(),
            )
            .unwrap();
        let after_preparation = test_request_serializations();
        let transport = Transport::new(Timeouts::default()).unwrap();
        let updated = registry
            .clear_bearer(registry.confirmed_approval(profile.version, Operation::ClearBearer))
            .unwrap();
        assert!(matches!(
            registry
                .execute(prepared, &transport, &Cancellation::new())
                .await,
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Registry(RegistryError::StaleRevision),
                delivery: Delivery::NotAttempted
            })
        ));
        assert_eq!(test_request_serializations(), after_preparation);
        let cancelled = registry
            .prepare_execution(
                approved(&registry, &updated),
                [0; 32],
                updated.model.clone(),
                request(),
            )
            .unwrap();
        let after_cancel_preparation = test_request_serializations();
        let cancel = Cancellation::new();
        cancel.cancel();
        assert!(matches!(
            registry.execute(cancelled, &transport, &cancel).await,
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Cancelled,
                delivery: Delivery::NotAttempted
            })
        ));
        assert_eq!(test_request_serializations(), after_cancel_preparation);
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }
}
