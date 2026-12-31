//! Single-shot text completion admission and evidence for a trusted host.
//! No store dependency, automatic replay, provider/tool execution, or UI IPC.
//! The host must verify a durable transcript's context fingerprint and authorize
//! the exact request before preparing. Context and actual HTTP-body hashes are
//! separate: this module cannot reconstruct durable transcript state.
use super::{Approval, ModelId, Operation, ProfileVersion, ProviderRegistry, RegistryError};
use crate::{
    Event,
    profile::ProfileError,
    transport::{Cancellation, Delivery, Failure, Transport, request_bytes},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const MAX_ASSISTANT_BODY_BYTES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyError {
    UnexpectedChoice,
    UnexpectedRole,
    UnsupportedContent,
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
    scope: ProfileVersion,
    model: ModelId,
    context_sha256: [u8; 32],
    request_sha256: [u8; 32],
    request: Value,
}
impl PreparedExecution {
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

/// Created only by execute after valid assistant text, one choice index zero,
/// stop finish, explicit Done marker, and successful clean HTTP EOF.
/// No Clone, Debug, Serialize or public constructor; never a network replay
/// token. The trusted owner must verify all binding fields before publishing
/// or atomically committing into its own durable journal.
pub struct CompletionEvidence {
    incarnation: Arc<()>,
    scope: ProfileVersion,
    model: ModelId,
    context_sha256: [u8; 32],
    request_sha256: [u8; 32],
    body: String,
}
impl CompletionEvidence {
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
    /// Consume only after the owner verifies exact durable binding.
    pub fn into_body(self) -> String {
        self.body
    }
}

#[derive(Default)]
struct Collector {
    body: String,
    finished: bool,
    done: bool,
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
                // This first durable adapter is assistant-text only. Never
                // silently discard an unsupported response or execute tools.
                if delta.refusal.is_some() || delta.reasoning.is_some() || !delta.tools.is_empty() {
                    return Err(ReplyError::UnsupportedContent);
                }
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
                if self.finished || reason != "stop" {
                    return Err(ReplyError::InvalidFinish);
                }
                self.finished = true;
            }
            Event::Usage(_) => {
                // Usage is not persisted in this slice. The underlying parser
                // already validates its shape and refuses duplicate records.
            }
            Event::Done => {
                if !self.finished {
                    return Err(ReplyError::InvalidTerminal);
                }
                if self.body.trim().is_empty() {
                    return Err(ReplyError::InvalidText);
                }
                self.done = true;
            }
        }
        Ok(())
    }
    fn complete(self) -> Result<String, ReplyError> {
        if !self.finished || !self.done {
            return Err(ReplyError::InvalidTerminal);
        }
        Ok(self.body)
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
        let id = self
            .checked(approval, Operation::Dispatch)
            .map_err(ExecutionFailure::registry)?;
        let entry = self.entries.get(&id).ok_or_else(|| {
            ExecutionFailure::before(ExecutionErrorKind::Registry(RegistryError::MissingProfile))
        })?;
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
        // Reuse exact bounded HTTP serialization; no alternative JSON order/
        // normalization. Future transport may consume prepared bytes directly
        // to avoid the second serialization at dispatch.
        let bytes = request_bytes(&request).map_err(|failure| ExecutionFailure {
            kind: ExecutionErrorKind::Transport(failure),
            delivery: failure.delivery,
        })?;
        let request_sha256 = Sha256::digest(bytes).into();
        Ok(PreparedExecution {
            incarnation: Arc::clone(&self.incarnation),
            scope,
            model,
            context_sha256,
            request_sha256,
            request,
        })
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
            scope,
            model,
            context_sha256,
            request_sha256,
            request,
        } = prepared;
        let inner = Cancellation::new();
        let mut collector = Collector::default();
        let mut rejected = None;
        // Revalidation through registry.stream rejects stale profile revision
        // or model at dispatch. Use an internal cancellation signal for
        // protocol faults so the caller's user-cancel token is not mutated.
        let result = tokio::select! {
            biased;
            _=cancellation.cancelled()=>{
                inner.cancel();
                return Err(ExecutionFailure::after(ExecutionErrorKind::Cancelled));
            }
            result=self.stream(
                Approval{scope,operation:Operation::Dispatch,incarnation: Arc::clone(&incarnation)},
                transport,&request,&inner,
                |event|{
                    if rejected.is_none() && let Err(err) = collector.accept(event) {
                        rejected = Some(err);
                        inner.cancel();
                    }
                }
            ) => result,
        };
        if let Some(error) = rejected {
            return Err(ExecutionFailure::after(ExecutionErrorKind::Reply(error)));
        }
        result.map_err(ExecutionFailure::registry)?;
        let body = collector
            .complete()
            .map_err(|error| ExecutionFailure::after(ExecutionErrorKind::Reply(error)))?;
        // Publish completion at this final cancellation boundary. A later
        // cancellation belongs to the already-completed execution.
        if cancellation.is_cancelled() {
            return Err(ExecutionFailure::after(ExecutionErrorKind::Cancelled));
        }
        Ok(CompletionEvidence {
            incarnation,
            scope,
            model,
            context_sha256,
            request_sha256,
            body,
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
            Endpoint, Timeouts,
            tests::{headers, normal_transport, read_request, serve},
        },
    };
    use std::io::Write;

    fn delta(index: u32, text: &str) -> Event {
        Event::Delta(Delta {
            index,
            role: Some("assistant".into()),
            content: Some(text.into()),
            refusal: None,
            reasoning: None,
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
        let Event::Delta(mut refusal) = delta(0, "ignored") else {
            unreachable!()
        };
        refusal.refusal = Some("refused".into());
        assert_eq!(
            c.accept(Event::Delta(refusal)),
            Err(ReplyError::UnsupportedContent)
        );
        let Event::Delta(mut reasoning) = delta(0, "ignored") else {
            unreachable!()
        };
        reasoning.reasoning = Some("unsupported".into());
        assert_eq!(
            c.accept(Event::Delta(reasoning)),
            Err(ReplyError::UnsupportedContent)
        );
        c.accept(delta(0, &"x".repeat(MAX_ASSISTANT_BODY_BYTES)))
            .unwrap();
        assert_eq!(c.accept(delta(0, "x")), Err(ReplyError::BodyTooLarge));
        assert_eq!(
            c.accept(Event::Finish {
                index: 0,
                reason: "length".into()
            }),
            Err(ReplyError::InvalidFinish)
        );
        assert_eq!(c.accept(Event::Done), Err(ReplyError::InvalidTerminal));
        c.accept(Event::Finish {
            index: 0,
            reason: "stop".into(),
        })
        .unwrap();
        c.accept(Event::Done).unwrap();
        assert_eq!(c.complete().unwrap().len(), MAX_ASSISTANT_BODY_BYTES);
        let mut blank = Collector::default();
        blank.accept(delta(0, " \n")).unwrap();
        blank
            .accept(Event::Finish {
                index: 0,
                reason: "stop".into(),
            })
            .unwrap();
        assert_eq!(blank.accept(Event::Done), Err(ReplyError::InvalidText));
        assert_eq!(
            Collector::default().complete(),
            Err(ReplyError::InvalidTerminal)
        );
    }

    #[tokio::test]
    async fn actual_loopback_terminal_evidence_binds_exact_context_and_request() {
        let body = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hello \"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"世界\"},\"finish_reason\":\"stop\"}]}\n\n",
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
        let evidence = registry
            .execute(prepared, &normal_transport(), &Cancellation::new())
            .await
            .unwrap();
        assert!(evidence.belongs_to(&registry));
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
    async fn no_durable_evidence_for_incomplete_or_nonstop_stream() {
        for (body, expected) in [
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"stop\"}]}\n\n",
                None,
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
                Some(ReplyError::InvalidFinish),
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
        let cancelled = registry
            .prepare_execution(
                approved(&registry, &updated),
                [0; 32],
                updated.model.clone(),
                request(),
            )
            .unwrap();
        let cancel = Cancellation::new();
        cancel.cancel();
        assert!(matches!(
            registry.execute(cancelled, &transport, &cancel).await,
            Err(ExecutionFailure {
                kind: ExecutionErrorKind::Cancelled,
                delivery: Delivery::NotAttempted
            })
        ));
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }
}
