//! Explicit non-default Anthropic v8 native owner, one existing worker
//! thread/mailbox, no renderer/native product registration or implicit
//! migration. All effects use the actual owned provider preparation and
//! sole CatalogActor. Ordinary Anthropic destinations remain HTTPS only.
use super::*;
use pixh_core::{DispatchFence, Intent, RunPhase};
use pixh_provider::{
    anthropic::{Message as Turn, Role},
    registry::{
        ModelId, ProfileId, ProfileVersion as WireVersion,
        protocol::{
            AnthropicBoundOwner, AnthropicCompletionExpectation, AnthropicExecutionOutcome,
            CurrentRoute, DispatchChallenge, FreshAnthropicCredential, ProfileDraft,
        },
    },
    transport::Cancellation,
};
use pixh_store::{
    Disposition, ProtocolModelAdmissionPreview, ProtocolModelAdmissionRequest,
    ProtocolModelReadback, ProtocolWorkerAuthorization, ProtocolWorkerClaim,
    ProviderCredentialPolicy, ProviderProtocol, ProviderVersion,
};
use tokio::sync::oneshot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtocolConsentRequest {
    pub scope: TranscriptScope,
    pub user_message: RequestId,
    pub expected_revision: u64,
    pub provider_catalog_revision: u64,
    pub provider: ProviderVersion,
    pub max_tokens: u32,
}

/// Native OS prompt view only: never serialize into renderer or logs.
pub struct ProtocolConsentDisplay {
    pub request: ProtocolConsentRequest,
    pub destination: String,
    pub model: String,
    pub protocol: ProviderProtocol,
    pub credential_policy: ProviderCredentialPolicy,
    pub context_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
    pub consent_sha256: [u8; 32],
    pub message_count: usize,
    pub content_bytes: usize,
}

pub struct NativeProtocolConsentPrompt {
    identity: ConsentIdentity,
    display: ProtocolConsentDisplay,
}
impl NativeProtocolConsentPrompt {
    pub fn display(&self) -> &ProtocolConsentDisplay {
        &self.display
    }
}

/// Exact positively acknowledged typed admission; no tentative text. The
/// private ACK is issued only after the real native receiver has this ticket.
pub struct ProtocolRunTicket {
    pub admission: AdmissionReceipt,
    completion: sync::Receiver<Result<ProtocolModelReadback, WorkerError>>,
    acknowledgement: Option<oneshot::Sender<()>>,
}
impl ProtocolRunTicket {
    fn acknowledge(mut self) -> Result<Self, WorkerError> {
        self.acknowledgement
            .take()
            .ok_or(WorkerError::OutcomeUnknown)?
            .send(())
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        Ok(self)
    }
    /// Returns authoritative typed readback, not necessarily a reply.
    /// Inspect termination and actual result ID. Timeout is never retry.
    pub fn wait(self, timeout: Duration) -> Result<ProtocolModelReadback, WorkerError> {
        self.completion
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)?
    }
}

pub(super) enum ProtocolMessage {
    Preview(ProtocolConsentRequest, Reply<NativeProtocolConsentPrompt>),
    Approve(ConsentIdentity, Reply<ProtocolRunTicket>),
    Dismiss(ConsentIdentity, Reply<()>),
    Cancel(RunKey, u64, Reply<CommitReceipt>),
}
impl ProtocolMessage {
    pub(super) fn reject(self, error: WorkerError) {
        match self {
            Self::Preview(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Approve(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Dismiss(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Cancel(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
        }
    }
}

impl NativeRuntimeHandle {
    pub fn preview_protocol_consent(
        &self,
        request: ProtocolConsentRequest,
    ) -> Result<NativeProtocolConsentPrompt, WorkerError> {
        self.call(|reply| Message::Protocol(ProtocolMessage::Preview(request, reply)))
    }
    pub fn dismiss_protocol_consent(
        &self,
        prompt: NativeProtocolConsentPrompt,
    ) -> Result<(), WorkerError> {
        self.call(|reply| Message::Protocol(ProtocolMessage::Dismiss(prompt.identity, reply)))
    }
    /// Trusted native host only AFTER an actual affirmative OS decision.
    pub fn approve_protocol_consent_by_host(
        &self,
        prompt: NativeProtocolConsentPrompt,
    ) -> Result<ProtocolRunTicket, WorkerError> {
        self.call(|reply| Message::Protocol(ProtocolMessage::Approve(prompt.identity, reply)))?
            .acknowledge()
    }
    pub fn cancel_protocol_model(
        &self,
        key: RunKey,
        expected_revision: u64,
    ) -> Result<CommitReceipt, WorkerError> {
        self.call(|reply| Message::Protocol(ProtocolMessage::Cancel(key, expected_revision, reply)))
    }
}

// Only the actual worker owner retains this move-only custody until join.
pub(super) struct WorkerClaimGuard {
    actor: Arc<CatalogActor>,
    claim: ProtocolWorkerClaim,
}
impl WorkerClaimGuard {
    pub(super) fn release_after_join(self) -> Result<(), WorkerError> {
        self.actor
            .release_protocol_worker_after_join(self.claim)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
}

struct Owner {
    authorization: Option<ProtocolWorkerAuthorization>,
    provider: AnthropicBoundOwner,
    generation: ProviderVersion,
    catalog_revision: u64,
    version: WireVersion,
    destination: String,
    model: ModelId,
}
impl Owner {
    fn current(&self) -> CurrentRoute<'_> {
        CurrentRoute {
            scope: self.version,
            protocol: ProviderProtocol::AnthropicMessages,
            credential_policy: ProviderCredentialPolicy::FreshAnthropicApiKey,
            destination: &self.destination,
            model: &self.model,
        }
    }
    fn verify(&self, actor: &CatalogActor, revision: u64) -> Result<(), WorkerError> {
        let metadata = actor
            .current_protocol_activation(revision, self.catalog_revision, self.generation)
            .map_err(WorkerError::Store)?;
        if metadata.destination() != self.destination
            || metadata.summary().model != self.model.as_str()
            || metadata.summary().protocol != ProviderProtocol::AnthropicMessages
            || metadata.summary().credential_policy
                != ProviderCredentialPolicy::FreshAnthropicApiKey
            || self.provider.credential_status() != CredentialStatus::Ready
        {
            return Err(binding());
        }
        Ok(())
    }
    fn prepare(
        &self,
        actor: &CatalogActor,
        request: ProtocolConsentRequest,
    ) -> Result<Preparation, WorkerError> {
        if request.provider != self.generation
            || request.provider_catalog_revision != self.catalog_revision
        {
            return Err(binding());
        }
        self.verify(actor, request.expected_revision)?;
        let preview = actor
            .preview_protocol_model_admission_for_worker(
                self.authorization
                    .as_ref()
                    .ok_or(WorkerError::RuntimeDisabled)?,
                ProtocolModelAdmissionRequest {
                    scope: request.scope,
                    user_message: request.user_message,
                    expected_revision: request.expected_revision,
                    provider_catalog_revision: request.provider_catalog_revision,
                    provider: request.provider,
                    max_tokens: request.max_tokens,
                },
            )
            .map_err(WorkerError::Store)?;
        // Reuse existing exact paged transcript bounds and identity checks.
        // Governance is explicitly refused for this first protocol owner.
        let values = crate::durable_model_messages(
            actor,
            None,
            request.scope,
            request.user_message,
            request.expected_revision,
        )
        .map_err(WorkerError::Runtime)?;
        let turns = values
            .iter()
            .map(|value| {
                let role = match value.get("role").and_then(serde_json::Value::as_str) {
                    Some("user") => Role::User,
                    Some("assistant") => Role::Assistant,
                    _ => return Err(binding()),
                };
                let text = value
                    .get("content")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(binding)?;
                Ok(Turn { role, text })
            })
            .collect::<Result<Vec<_>, WorkerError>>()?;
        let context = preview.context().sha256;
        let mut challenge = self
            .provider
            .dispatch_challenge(
                &self.current(),
                context,
                &self.model,
                &turns,
                request.max_tokens,
            )
            .map_err(|_| binding())?;
        let review = self
            .provider
            .dispatch_review(&challenge, &self.current(), context)
            .map_err(|_| binding())?;
        if review.message_count() != preview.message_count()
            || review.content_bytes() != preview.content_bytes()
            || review.max_tokens() != preview.protocol().max_tokens
        {
            return Err(binding());
        }
        let witness = self
            .provider
            .take_completion_expectation(&mut challenge, &self.current(), context)
            .map_err(|_| binding())?;
        if !preview.matches_expectation(&witness) {
            return Err(binding());
        }
        Ok(Preparation {
            preview,
            challenge,
            witness,
            request,
        })
    }
}
fn binding() -> WorkerError {
    WorkerError::Runtime(RuntimeError::BindingMismatch)
}
fn governance_disabled(settings: &RwLock<PurgeSettings>) -> Result<(), WorkerError> {
    let current = settings.read().map_err(|_| WorkerError::RuntimeDisabled)?;
    if current.enabled {
        Err(WorkerError::RuntimeDisabled)
    } else {
        Ok(())
    }
}

fn activate_owner(
    actor: &CatalogActor,
    expected_revision: u64,
    provider_catalog_revision: u64,
    generation: ProviderVersion,
    credential: FreshAnthropicCredential,
) -> Result<Owner, WorkerError> {
    let metadata = actor
        .current_protocol_activation(expected_revision, provider_catalog_revision, generation)
        .map_err(WorkerError::Store)?;
    let destination = metadata.destination().to_owned();
    let model = ModelId::new(&metadata.summary().model).map_err(|_| binding())?;
    let version = WireVersion::new(
        ProfileId::from_raw(generation.id).map_err(|_| binding())?,
        generation.revision,
    )
    .map_err(|_| binding())?;
    let current = CurrentRoute {
        scope: version,
        protocol: ProviderProtocol::AnthropicMessages,
        credential_policy: ProviderCredentialPolicy::FreshAnthropicApiKey,
        destination: &destination,
        model: &model,
    };
    let profile = ProfileDraft::https(
        current.protocol,
        current.destination,
        model.as_str(),
        current.credential_policy,
    )
    .map_err(|_| binding())?
    .bind_after_native_approval(version)
    .map_err(|_| binding())?;
    let provider =
        AnthropicBoundOwner::activate_https_after_native_approval(profile, &current, credential)
            .map_err(|_| WorkerError::Runtime(RuntimeError::CredentialMissing))?;
    let owner = Owner {
        authorization: None,
        provider,
        generation,
        catalog_revision: provider_catalog_revision,
        version,
        destination,
        model,
    };
    owner.verify(actor, expected_revision)?;
    Ok(owner)
}

impl NativeRuntimeWorker {
    /// Trusted actual setup already approved and committed on this exact
    /// actor. Caller MUST stop/join any previous native worker before
    /// replacement. Uses the same NativeRuntimeWorker spawn path, not an
    /// additional registry or thread alongside an OpenAI owner.
    pub fn start_protocol_after_host_approval(
        actor: Arc<CatalogActor>,
        expected_revision: u64,
        provider_catalog_revision: u64,
        generation: ProviderVersion,
        credential: FreshAnthropicCredential,
        timeouts: Timeouts,
        purge: Arc<RwLock<PurgeSettings>>,
    ) -> Result<Self, WorkerError> {
        validate_worker_timeouts(timeouts)?;
        governance_disabled(&purge)?;
        let owner = activate_owner(
            &actor,
            expected_revision,
            provider_catalog_revision,
            generation,
            credential,
        )?;
        Self::spawn_claimed_protocol_owner(actor, owner, expected_revision, purge, move || {
            Transport::new(timeouts)
        })
    }

    /// Explicit owned synthetic TLS acceptance only. No arbitrary key,
    /// endpoint or transport input: the move-only provider factory admits
    /// only its own fixed test listener/question/model and one request.
    #[cfg(feature = "native-protocol-worker-tls-fixture")]
    pub fn start_protocol_tls_fixture(
        actor: Arc<CatalogActor>,
        expected_revision: u64,
        provider_catalog_revision: u64,
        generation: ProviderVersion,
        factory: pixh_provider::transport::OwnedAnthropicTlsTransport,
        timeouts: Timeouts,
        purge: Arc<RwLock<PurgeSettings>>,
    ) -> Result<Self, WorkerError> {
        validate_worker_timeouts(timeouts)?;
        governance_disabled(&purge)?;
        let owner = activate_owner(
            &actor,
            expected_revision,
            provider_catalog_revision,
            generation,
            factory.synthetic_credential(),
        )?;
        if owner.destination != factory.destination() || owner.model.as_str() != factory.model() {
            return Err(binding());
        }
        Self::spawn_claimed_protocol_owner(actor, owner, expected_revision, purge, move || {
            factory.build(timeouts)
        })
    }

    fn spawn_claimed_protocol_owner<B>(
        actor: Arc<CatalogActor>,
        mut owner: Owner,
        expected_revision: u64,
        purge: Arc<RwLock<PurgeSettings>>,
        build: B,
    ) -> Result<Self, WorkerError>
    where
        B: FnOnce() -> Result<Transport, pixh_provider::transport::Failure> + Send + 'static,
    {
        let claim = actor
            .claim_protocol_worker(expected_revision, owner.catalog_revision, owner.generation)
            .map_err(|error| match error {
                StoreError::OutcomeUnknown => WorkerError::OutcomeUnknown,
                other => WorkerError::Store(other),
            })?;
        owner.authorization = Some(claim.authorization());
        let guard = WorkerClaimGuard {
            actor: actor.clone(),
            claim,
        };
        match Self::spawn_owned_with_transport(build, move |transport, identity, receiver, stop| {
            run_protocol_worker(actor, owner, transport, identity, receiver, stop, purge)
        }) {
            Ok(mut worker) => {
                worker.protocol_claim = Some(guard);
                Ok(worker)
            }
            // Abnormal join is uncertain; never unlock this actor by dropping a token.
            Err(WorkerError::Join) => Err(WorkerError::Join),
            Err(error) => {
                // Startup failure either never spawned or has actually joined.
                guard.release_after_join()?;
                Err(error)
            }
        }
    }
}

struct Preparation {
    preview: ProtocolModelAdmissionPreview,
    challenge: DispatchChallenge,
    witness: AnthropicCompletionExpectation,
    request: ProtocolConsentRequest,
}
impl Preparation {
    fn display(&self) -> ProtocolConsentDisplay {
        ProtocolConsentDisplay {
            request: self.request,
            destination: self.preview.destination().to_owned(),
            model: self.preview.selection().model.clone(),
            protocol: self.preview.protocol().protocol(),
            credential_policy: self.preview.protocol().credential_policy(),
            context_sha256: self.preview.context().sha256,
            request_sha256: self.preview.protocol().request_sha256,
            consent_sha256: self.preview.protocol().consent_sha256,
            message_count: self.preview.message_count(),
            content_bytes: self.preview.content_bytes(),
        }
    }
}
struct Pending {
    slot: Arc<()>,
    deadline: tokio::time::Instant,
    preparation: Preparation,
}
fn take_pending(
    pending: &mut Option<Pending>,
    owner: &Arc<()>,
    identity: ConsentIdentity,
) -> Result<Pending, WorkerError> {
    if !Arc::ptr_eq(owner, &identity.worker) {
        return Err(WorkerError::WrongWorker);
    }
    if pending
        .as_ref()
        .is_none_or(|p| !Arc::ptr_eq(&p.slot, &identity.slot))
    {
        return Err(WorkerError::ConsentInactive);
    }
    let value = pending.take().ok_or(WorkerError::ConsentInactive)?;
    if tokio::time::Instant::now() >= value.deadline {
        return Err(WorkerError::ConsentInactive);
    }
    Ok(value)
}

struct Admitted {
    key: RunKey,
    fence: DispatchFence,
    request: ProtocolConsentRequest,
    revision: u64,
    context_sha256: [u8; 32],
    challenge: DispatchChallenge,
    deadline: tokio::time::Instant,
}
fn admit(
    actor: &CatalogActor,
    owner: &Owner,
    purge: &RwLock<PurgeSettings>,
    pending: Pending,
) -> Result<Admitted, WorkerError> {
    governance_disabled(purge)?;
    let Preparation {
        preview,
        challenge,
        witness,
        request,
    } = pending.preparation;
    owner.verify(actor, request.expected_revision)?;
    if tokio::time::Instant::now() >= pending.deadline {
        return Err(WorkerError::ConsentInactive);
    }
    let context_sha256 = preview.context().sha256;
    let protocol = preview.protocol().clone();
    let selection = preview.selection().clone();
    let receipt = actor
        .admit_protocol_model_after_host_approval(preview, witness)
        .map_err(|error| {
            if matches!(
                error,
                StoreError::OutcomeUnknown
                    | StoreError::Unavailable
                    | StoreError::CorruptState
                    | StoreError::Io(_)
                    | StoreError::Sql(_)
            ) {
                WorkerError::OutcomeUnknown
            } else {
                WorkerError::Store(error)
            }
        })?;
    let Some(Intent::Launch { key, fence }) = receipt.intent else {
        return Err(WorkerError::OutcomeUnknown);
    };
    if receipt.disposition != Disposition::Committed {
        return Err(WorkerError::OutcomeUnknown);
    }
    let verified = actor
        .read_protocol_model(key, receipt.revision)
        .is_ok_and(|read| {
            read.model.binding.user_message == request.user_message
                && read.model.binding.key == key
                && key.workspace == request.scope.workspace
                && key.epoch == request.scope.epoch
                && read.model.binding.authorized_revision == request.expected_revision
                && read.model.binding.selection == selection
                && read.protocol == protocol
                && read.model.run.phase == RunPhase::DispatchUncertain
                && read.model.run.fence == Some(fence)
                && !read.model.run.cancel_requested
                && read.model.run.result_id.is_none()
        });
    if !verified {
        // Positive launch receipt exists, but readback was not confirmed.
        // Consume this exact unpolled preparation; the actor's retained
        // witness independently refuses a wrong key/fence.
        if let Ok(evidence) = owner.provider.cancel_unpolled_preparation(challenge) {
            let _ = actor.terminate_protocol_model(key, fence, evidence);
        }
        return Err(WorkerError::OutcomeUnknown);
    }
    Ok(Admitted {
        key,
        fence,
        request,
        revision: receipt.revision,
        context_sha256,
        challenge,
        deadline: pending.deadline,
    })
}

struct Context<'a> {
    actor: &'a CatalogActor,
    owner: &'a Owner,
    transport: &'a Transport,
    purge: &'a RwLock<PurgeSettings>,
    receiver: &'a mut mpsc::Receiver<Message>,
    stop: &'a mut watch::Receiver<bool>,
}
impl Context<'_> {
    fn cancel(
        &self,
        key: RunKey,
        fence: DispatchFence,
        expected: u64,
    ) -> Result<CommitReceipt, WorkerError> {
        self.actor
            .cancel_protocol_model(expected, key, fence)
            .map_err(|error| {
                if matches!(error, StoreError::OutcomeUnknown) {
                    WorkerError::OutcomeUnknown
                } else {
                    WorkerError::Store(error)
                }
            })
    }
    fn shutdown_latch(&self, key: RunKey, fence: DispatchFence) {
        if let Ok(snapshot) = self.actor.snapshot() {
            let _ = self.cancel(key, fence, snapshot.revision);
        }
    }
    fn read_terminal(
        &self,
        key: RunKey,
        receipt: CommitReceipt,
    ) -> Result<ProtocolModelReadback, WorkerError> {
        if receipt.disposition != Disposition::Committed || receipt.intent.is_some() {
            return Err(WorkerError::OutcomeUnknown);
        }
        let state = self
            .actor
            .read_protocol_model(key, receipt.revision)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        if state.model.run.phase != RunPhase::Closed
            || (state.model.termination.is_none()
                && state.model.run.result_id.map(|id| id.get()) != Some(receipt.request_id.get()))
            || (state.model.termination.is_some() && state.model.run.result_id.is_some())
        {
            return Err(WorkerError::OutcomeUnknown);
        }
        Ok(state)
    }
    fn unpolled(
        &self,
        key: RunKey,
        fence: DispatchFence,
        challenge: DispatchChallenge,
    ) -> Result<ProtocolModelReadback, WorkerError> {
        let terminal = self
            .owner
            .provider
            .cancel_unpolled_preparation(challenge)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        let receipt = self
            .actor
            .terminate_protocol_model(key, fence, terminal)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.read_terminal(key, receipt)
    }
    async fn wait_ack(
        &mut self,
        key: RunKey,
        fence: DispatchFence,
        mut ack: oneshot::Receiver<()>,
        deadline: tokio::time::Instant,
    ) -> (bool, bool) {
        let end = deadline.min(tokio::time::Instant::now() + ACK_WAIT);
        loop {
            if *self.stop.borrow() {
                self.shutdown_latch(key, fence);
                return (false, true);
            }
            tokio::select! {
                biased;
                _ = self.stop.changed() => { self.shutdown_latch(key, fence); return (false, true); }
                _ = tokio::time::sleep_until(end) => return (false, false),
                message = self.receiver.recv() => match message {
                    Some(Message::Protocol(ProtocolMessage::Cancel(target, rev, reply))) => {
                        let result = if target == key { self.cancel(key, fence, rev) } else { Err(WorkerError::Inactive) };
                        let no_poll = result.is_ok() || matches!(&result, Err(WorkerError::OutcomeUnknown));
                        let _ = reply.send(result);
                        if no_poll { return (false, false); }
                    }
                    Some(message) => message.reject(WorkerError::Busy),
                    None => { self.shutdown_latch(key, fence); return (false, true); }
                },
                result = &mut ack => return (result.is_ok(), false),
            }
        }
    }
    fn ready_to_poll(
        &self,
        key: RunKey,
        fence: DispatchFence,
        deadline: tokio::time::Instant,
    ) -> bool {
        if *self.stop.borrow()
            || tokio::time::Instant::now() >= deadline
            || governance_disabled(self.purge).is_err()
        {
            return false;
        }
        let Ok(snapshot) = self.actor.snapshot() else {
            return false;
        };
        if self.owner.verify(self.actor, snapshot.revision).is_err() {
            return false;
        }
        self.actor
            .read_protocol_model(key, snapshot.revision)
            .is_ok_and(|read| {
                read.model.run.phase == RunPhase::DispatchUncertain
                    && read.model.run.fence == Some(fence)
                    && !read.model.run.cancel_requested
                    && read.model.run.result_id.is_none()
            })
    }
    async fn execute(&mut self, admitted: Admitted, reply: Reply<ProtocolRunTicket>) -> bool {
        let Admitted {
            key,
            fence,
            request,
            revision,
            context_sha256,
            challenge,
            deadline,
        } = admitted;
        let (completion_tx, completion) = sync::sync_channel(1);
        let (acknowledgement, ack) = oneshot::channel();
        let ticket = ProtocolRunTicket {
            admission: AdmissionReceipt {
                key,
                user_message: request.user_message,
                revision,
            },
            completion,
            acknowledgement: Some(acknowledgement),
        };
        if reply.send(Ok(ticket)).is_err() {
            return self.unpolled(key, fence, challenge).is_err();
        }
        let (acknowledged, closing) = self.wait_ack(key, fence, ack, deadline).await;
        if !acknowledged || !self.ready_to_poll(key, fence, deadline) {
            let result = self.unpolled(key, fence, challenge);
            let failed = result.is_err();
            let _ = completion_tx.send(result);
            return closing || failed || *self.stop.borrow();
        }
        let cancellation = Cancellation::new();
        let current = self.owner.current();
        let execution = self.owner.provider.execute_bound_after_native_approval(
            challenge,
            &current,
            context_sha256,
            self.transport,
            &cancellation,
        );
        tokio::pin!(execution);
        let mut closing = false;
        let outcome = loop {
            tokio::select! {
                biased;
                _ = self.stop.changed(), if !closing => {
                    closing = true;
                    close_queue(self.receiver);
                    self.shutdown_latch(key, fence);
                    cancellation.cancel();
                },
                message = self.receiver.recv(), if !closing => match message {
                    Some(Message::Protocol(ProtocolMessage::Cancel(target, rev, reply))) => {
                        let result = if target == key { self.cancel(key, fence, rev) } else { Err(WorkerError::Inactive) };
                        if result.is_ok() || matches!(&result, Err(WorkerError::OutcomeUnknown)) {
                            cancellation.cancel();
                        }
                        let _ = reply.send(result);
                    }
                    Some(message) => message.reject(WorkerError::Busy),
                    None => { closing = true; self.shutdown_latch(key, fence); cancellation.cancel(); }
                },
                result = &mut execution => break result,
            }
        };
        let result = match outcome {
            AnthropicExecutionOutcome::Completed(evidence) => {
                self.actor.complete_protocol_model(key, fence, evidence)
            }
            AnthropicExecutionOutcome::Ended(evidence) => {
                self.actor.terminate_protocol_model(key, fence, evidence)
            }
            // No matching opaque evidence means no valid terminal fact.
            AnthropicExecutionOutcome::Refused(_) => {
                let _ = completion_tx.send(Err(WorkerError::OutcomeUnknown));
                return true;
            }
        }
        .map_err(|_| WorkerError::OutcomeUnknown)
        .and_then(|receipt| self.read_terminal(key, receipt));
        let failed = result.is_err();
        let _ = completion_tx.send(result);
        closing || failed
    }
}

async fn run_protocol_worker(
    actor: Arc<CatalogActor>,
    owner: Owner,
    transport: Transport,
    identity: Arc<()>,
    mut receiver: mpsc::Receiver<Message>,
    mut stop: watch::Receiver<bool>,
    purge: Arc<RwLock<PurgeSettings>>,
) {
    let mut pending: Option<Pending> = None;
    loop {
        if *stop.borrow() {
            break;
        }
        let expiry = pending.as_ref().map(|p| p.deadline);
        let message = tokio::select! {
            biased;
            _ = stop.changed() => break,
            _ = async { if let Some(expiry) = expiry { tokio::time::sleep_until(expiry).await; } }, if expiry.is_some() => { pending = None; continue; },
            message = receiver.recv() => match message { Some(message) => message, None => break },
        };
        let Message::Protocol(message) = message else {
            message.reject(WorkerError::RuntimeDisabled);
            continue;
        };
        match message {
            ProtocolMessage::Preview(request, reply) => {
                if pending.is_some() {
                    let _ = reply.send(Err(WorkerError::Busy));
                    continue;
                }
                let result =
                    governance_disabled(&purge).and_then(|()| owner.prepare(&actor, request));
                match result {
                    Ok(preparation) => {
                        let slot = Arc::new(());
                        let prompt = NativeProtocolConsentPrompt {
                            identity: ConsentIdentity {
                                worker: identity.clone(),
                                slot: slot.clone(),
                            },
                            display: preparation.display(),
                        };
                        if reply.send(Ok(prompt)).is_ok() {
                            pending = Some(Pending {
                                slot,
                                deadline: tokio::time::Instant::now() + CONSENT_TTL,
                                preparation,
                            });
                        }
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
            }
            ProtocolMessage::Dismiss(decision, reply) => {
                let _ = reply.send(take_pending(&mut pending, &identity, decision).map(|_| ()));
            }
            ProtocolMessage::Cancel(_, _, reply) => {
                let _ = reply.send(Err(WorkerError::Inactive));
            }
            ProtocolMessage::Approve(decision, reply) => {
                if *stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    break;
                }
                let value = take_pending(&mut pending, &identity, decision)
                    .and_then(|p| admit(&actor, &owner, &purge, p));
                match value {
                    Ok(admitted) => {
                        let mut context = Context {
                            actor: &actor,
                            owner: &owner,
                            transport: &transport,
                            purge: &purge,
                            receiver: &mut receiver,
                            stop: &mut stop,
                        };
                        if context.execute(admitted, reply).await {
                            break;
                        }
                    }
                    Err(error) => {
                        let unknown = matches!(&error, WorkerError::OutcomeUnknown);
                        let _ = reply.send(Err(error));
                        if unknown {
                            break;
                        }
                    }
                }
            }
        }
    }
    close_queue(&mut receiver);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{WorkspaceEpoch, WorkspaceId};
    use pixh_host::HostProfile;
    use pixh_store::{ApprovedAnthropicMetadata, ProfileState, ProtocolActorOperation};
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    const URL: &str = "https://example.invalid/v1/messages";
    const MODEL: &str = "fixture-anthropic";
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            loop {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir()
                    .canonicalize()
                    .unwrap()
                    .join(format!("pixh-protocol-worker-{}-{n}", std::process::id()));
                let builder = fs::DirBuilder::new();
                #[cfg(unix)]
                let builder = {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut builder = builder;
                    builder.mode(0o700);
                    builder
                };
                match builder.create(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("fixture unavailable: {e}"),
                }
            }
        }
        fn profile(&self) -> HostProfile {
            HostProfile::open(&self.0.join("app")).unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn setup_for(
        s: &Scratch,
        destination: &str,
        model: &str,
        question: &str,
        max_tokens: u32,
    ) -> (Arc<CatalogActor>, ProtocolConsentRequest) {
        let actor = CatalogActor::open(
            s.profile(),
            pixh_store::HostCapabilities {
                runtime: false,
                teams: true,
            },
        )
        .unwrap();
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(
                0,
                scope.workspace,
                scope.epoch,
                "Protocol worker fixture",
                1,
            )
            .unwrap();
        actor.select_workspace(1, Some(scope.workspace)).unwrap();
        actor.enable_model_runtime(2).unwrap();
        let migration = actor.preview_protocol_model_migration(2).unwrap();
        actor
            .migrate_protocol_model_after_host_approval(migration)
            .unwrap();
        actor.protocol_provider_snapshot(2).unwrap();
        let migration = actor.preview_protocol_provider_migration(2).unwrap();
        let migrated = actor
            .commit_protocol_provider_migration_after_host_approval(migration)
            .unwrap();
        let created = actor
            .create_anthropic_provider_metadata(
                2,
                migrated.revision,
                ApprovedAnthropicMetadata::confirmed_by_host(destination, model).unwrap(),
            )
            .unwrap();
        let plan = actor
            .preview_anthropic_provider_change(
                2,
                created.catalog_revision,
                created.version,
                ProtocolActorOperation::ChangeState(ProfileState::Enabled),
            )
            .unwrap();
        let enabled = actor
            .commit_anthropic_provider_change_after_host_approval(plan)
            .unwrap()
            .commit();
        let plan = actor
            .preview_anthropic_provider_change(
                2,
                enabled.catalog_revision,
                enabled.version,
                ProtocolActorOperation::ActivateGeneration,
            )
            .unwrap();
        let active = actor
            .commit_anthropic_provider_change_after_host_approval(plan)
            .unwrap()
            .commit();
        let user = actor
            .append_user_message_body_local(2, scope, question)
            .unwrap();
        (
            Arc::new(actor),
            ProtocolConsentRequest {
                scope,
                user_message: user.request_id,
                expected_revision: user.revision,
                provider_catalog_revision: active.catalog_revision,
                provider: active.version,
                max_tokens,
            },
        )
    }
    fn setup(s: &Scratch) -> (Arc<CatalogActor>, ProtocolConsentRequest) {
        setup_for(s, URL, MODEL, "fixture question", 128)
    }
    fn timeouts() -> Timeouts {
        Timeouts {
            connect: Duration::from_secs(1),
            idle: Duration::from_secs(2),
            overall: Duration::from_secs(3),
        }
    }
    fn worker(
        actor: Arc<CatalogActor>,
        request: ProtocolConsentRequest,
        purge: Arc<RwLock<PurgeSettings>>,
    ) -> Result<NativeRuntimeWorker, WorkerError> {
        NativeRuntimeWorker::start_protocol_after_host_approval(
            actor,
            request.expected_revision,
            request.provider_catalog_revision,
            request.provider,
            FreshAnthropicCredential::from_native_input("synthetic-fixture-key".into()),
            timeouts(),
            purge,
        )
    }

    #[cfg(feature = "native-protocol-worker-tls-fixture")]
    #[test]
    fn real_owned_tls_worker_approved_admission_one_post_durable_reply_and_reopen() {
        verify_owned_tls_worker_after_denial(false);
    }

    #[cfg(feature = "native-protocol-worker-tls-fixture")]
    #[test]
    fn real_owned_tls_worker_new_user_after_denial_sends_both_original_rows_once() {
        verify_owned_tls_worker_after_denial(true);
    }

    #[cfg(feature = "native-protocol-worker-tls-fixture")]
    #[test]
    fn real_owned_tls_worker_split_credential_echo_never_persists_or_retries() {
        use pixh_provider::transport::OwnedAnthropicTlsFixture;
        use pixh_store::{ModelEndReason, TranscriptRead};
        let scratch = Scratch::new();
        let mut fixture = OwnedAnthropicTlsFixture::start_credential_echo().unwrap();
        let (actor, request) = setup_for(
            &scratch,
            fixture.destination(),
            fixture.model(),
            fixture.question(),
            fixture.max_tokens(),
        );
        let worker = NativeRuntimeWorker::start_protocol_tls_fixture(
            actor.clone(),
            request.expected_revision,
            request.provider_catalog_revision,
            request.provider,
            fixture.take_transport().unwrap(),
            timeouts(),
            Arc::new(RwLock::new(PurgeSettings::default())),
        )
        .unwrap();
        let handle = worker.handle();
        let prompt = handle.preview_protocol_consent(request).unwrap();
        let body_hash = prompt.display().request_sha256;
        // Explicit fixture-only consent, exact admitted real POST, not a
        // claimed OS dialog or live provider call.
        let ticket = handle.approve_protocol_consent_by_host(prompt).unwrap();
        let key = ticket.admission.key;
        let result = ticket.wait(Duration::from_secs(8)).unwrap();
        assert_eq!(result.model.binding.key, key);
        assert_eq!(result.model.run.phase, RunPhase::Closed);
        assert_eq!(
            result.model.termination,
            Some(ModelEndReason::RemoteOutcomeUnknown)
        );
        assert!(result.model.run.result_id.is_none());
        assert_eq!(result.protocol.request_sha256, body_hash);
        let read = TranscriptRead {
            scope: request.scope,
            expected_revision: result.model.revision,
            after_revision: 0,
            limit: 10,
        };
        let page = actor.read_transcript(read).unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].text, fixture.question());
        assert!(
            handle
                .preview_protocol_consent(ProtocolConsentRequest {
                    expected_revision: result.model.revision,
                    ..request
                })
                .is_err()
        );
        let proof = fixture.finish().unwrap();
        assert_eq!(proof.actual_posts, 1);
        assert_eq!(proof.request_sha256, body_hash);
        assert!(proof.tls_request_verified && proof.no_second_connection);
        worker.shutdown().unwrap();
        Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
        // The literal is the fixed PUBLIC synthetic test key. Inspect only
        // the test's exact disposable databases; report no bytes on failure.
        let root = scratch.0.join("app").join("profile-v1");
        let synthetic = b"pixh-anthropic-fixture-only";
        for name in ["catalog-v2.sqlite3", "provider-profiles-v1.sqlite3"] {
            let bytes = fs::read(root.join(name)).unwrap();
            assert!(
                !bytes
                    .windows(synthetic.len())
                    .any(|w| w == synthetic.as_slice())
            );
        }
        let actor = CatalogActor::open_protocol_model_journal(scratch.profile()).unwrap();
        assert_eq!(
            actor
                .read_protocol_model(key, result.model.revision)
                .unwrap(),
            result
        );
        assert_eq!(actor.read_transcript(read).unwrap(), page);
        actor.shutdown().unwrap();
    }

    #[cfg(feature = "native-protocol-worker-tls-fixture")]
    fn verify_owned_tls_worker_after_denial(followup: bool) {
        use pixh_provider::transport::OwnedAnthropicTlsFixture;
        use pixh_store::TranscriptRead;
        // Existing ordinary HTTPS metadata and v8 actor/worker. The only
        // substituted link is the explicit owned synthetic TLS transport.
        // It cannot send arbitrary text, route or real credentials.
        let scratch = Scratch::new();
        let mut fixture = if followup {
            OwnedAnthropicTlsFixture::start_after_denial().unwrap()
        } else {
            OwnedAnthropicTlsFixture::start().unwrap()
        };
        let (actor, request) = setup_for(
            &scratch,
            fixture.destination(),
            fixture.model(),
            fixture.question(),
            fixture.max_tokens(),
        );
        let factory = fixture.take_transport().unwrap();
        let worker = NativeRuntimeWorker::start_protocol_tls_fixture(
            actor.clone(),
            request.expected_revision,
            request.provider_catalog_revision,
            request.provider,
            factory,
            timeouts(),
            Arc::new(RwLock::new(PurgeSettings::default())),
        )
        .unwrap();
        let handle = worker.handle();

        // Explicit denial leaves the exact user message unadmitted. No
        // request can happen without a separate affirmative reviewed prompt.
        let prompt = handle.preview_protocol_consent(request).unwrap();
        assert_eq!(prompt.display().destination, fixture.destination());
        handle.dismiss_protocol_consent(prompt).unwrap();
        assert!(
            actor
                .read_protocol_model_for_user(
                    request.scope,
                    request.user_message,
                    request.expected_revision
                )
                .unwrap()
                .is_none()
        );

        let denied_request = request;
        let request = if let Some(next) = fixture.followup_question() {
            // A new durable user row after the denied prompt, not a replay
            // and not a fabricated assistant reply. The actual listener
            // accepts only the exact two-row synthetic conversation.
            let user = actor
                .append_user_message_body_local(request.expected_revision, request.scope, next)
                .unwrap();
            assert_ne!(user.request_id, request.user_message);
            assert!(
                actor
                    .read_protocol_model_for_user(
                        request.scope,
                        request.user_message,
                        user.revision
                    )
                    .unwrap()
                    .is_none()
            );
            ProtocolConsentRequest {
                user_message: user.request_id,
                expected_revision: user.revision,
                ..request
            }
        } else {
            request
        };
        // Fixture test attestation only (not a claimed actual OS dialog).
        // Normal public native approval path acknowledges real ticket.
        let prompt = handle.preview_protocol_consent(request).unwrap();
        let expected_request_sha = prompt.display().request_sha256;
        let expected_consent_sha = prompt.display().consent_sha256;
        let expected_messages = if followup { 2 } else { 1 };
        assert_eq!(prompt.display().message_count, expected_messages);
        assert_eq!(
            prompt.display().content_bytes,
            fixture.question().len() + fixture.followup_question().map_or(0, str::len)
        );
        let ticket = handle.approve_protocol_consent_by_host(prompt).unwrap();
        let key = ticket.admission.key;
        let result = ticket.wait(Duration::from_secs(8)).unwrap();
        assert_eq!(result.model.binding.key, key);
        assert_eq!(result.model.run.phase, RunPhase::Closed);
        assert!(result.model.termination.is_none() && result.model.run.result_id.is_some());
        assert_eq!(result.protocol.request_sha256, expected_request_sha);
        assert_eq!(result.protocol.consent_sha256, expected_consent_sha);
        let page = actor
            .read_transcript(TranscriptRead {
                scope: request.scope,
                expected_revision: result.model.revision,
                after_revision: 0,
                limit: 10,
            })
            .unwrap();
        assert_eq!(page.entries.len(), expected_messages + 1);
        assert_eq!(page.entries[0].text, fixture.question());
        if let Some(next) = fixture.followup_question() {
            assert_eq!(page.entries[1].role, "user");
            assert_eq!(page.entries[1].text, next);
            assert!(
                actor
                    .read_protocol_model_for_user(
                        request.scope,
                        denied_request.user_message,
                        result.model.revision
                    )
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(page.entries[expected_messages].role, "assistant");
        assert_eq!(page.entries[expected_messages].text, fixture.reply_text());
        assert_eq!(
            page.entries[expected_messages].reply_to.as_deref(),
            Some(request.user_message.get().to_string().as_str())
        );
        let replay = ProtocolConsentRequest {
            expected_revision: result.model.revision,
            ..request
        };
        assert!(handle.preview_protocol_consent(replay).is_err());

        let proof = fixture.finish().unwrap();
        assert_eq!(proof.actual_posts, 1);
        assert_eq!(proof.request_sha256, expected_request_sha);
        assert!(proof.tls_request_verified && proof.no_second_connection);
        worker.shutdown().unwrap();
        Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
        let actor = CatalogActor::open_protocol_model_journal(scratch.profile()).unwrap();
        assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
        assert_eq!(
            actor
                .read_protocol_model(key, result.model.revision)
                .unwrap(),
            result
        );
        assert_eq!(
            actor
                .read_transcript(TranscriptRead {
                    scope: request.scope,
                    expected_revision: result.model.revision,
                    after_revision: 0,
                    limit: 10,
                })
                .unwrap(),
            page
        );
        actor.shutdown().unwrap();
    }

    #[test]
    fn real_worker_denial_and_cancel_before_admission_ack_never_poll_provider() {
        // Actual native worker/SQLite/opaque provider preparation. Fixture
        // uses HTTPS example.invalid and synthetic memory key ONLY; private
        // unacknowledged ticket deliberately prevents first provider poll.
        let scratch = Scratch::new();
        let (actor, request) = setup(&scratch);
        let purge = Arc::new(RwLock::new(PurgeSettings {
            enabled: true,
            ..PurgeSettings::default()
        }));
        assert!(matches!(
            worker(actor.clone(), request, purge.clone()),
            Err(WorkerError::RuntimeDisabled)
        ));
        purge.write().unwrap().enabled = false;
        let worker = worker(actor.clone(), request, purge.clone()).unwrap();
        assert!(matches!(
            NativeRuntimeWorker::start_protocol_after_host_approval(
                actor.clone(),
                request.expected_revision,
                request.provider_catalog_revision,
                request.provider,
                FreshAnthropicCredential::from_native_input("second-synthetic-fixture-key".into()),
                timeouts(),
                purge.clone(),
            ),
            Err(WorkerError::Store(
                pixh_store::StoreError::CapabilitiesDisabled
            ))
        ));
        assert!(matches!(
            actor.preview_protocol_model_admission(ProtocolModelAdmissionRequest {
                scope: request.scope,
                user_message: request.user_message,
                expected_revision: request.expected_revision,
                provider_catalog_revision: request.provider_catalog_revision,
                provider: request.provider,
                max_tokens: request.max_tokens,
            }),
            Err(StoreError::Unauthorized)
        ));
        let handle = worker.handle();
        let prompt = handle.preview_protocol_consent(request).unwrap();
        assert_eq!(prompt.display().destination, URL);
        assert_eq!(
            prompt.display().protocol,
            ProviderProtocol::AnthropicMessages
        );
        assert_eq!(prompt.display().message_count, 1);
        handle.dismiss_protocol_consent(prompt).unwrap();
        assert!(
            actor
                .read_protocol_model_for_user(
                    request.scope,
                    request.user_message,
                    request.expected_revision
                )
                .unwrap()
                .is_none()
        );

        let prompt = handle.preview_protocol_consent(request).unwrap();
        // Access the same private mailbox as normal approve, intentionally
        // withhold the actual receiver acknowledgment. No provider poll.
        let ticket = handle
            .call(|reply| Message::Protocol(ProtocolMessage::Approve(prompt.identity, reply)))
            .unwrap();
        let key = ticket.admission.key;
        let admitted = actor
            .read_protocol_model(key, ticket.admission.revision)
            .unwrap();
        assert_eq!(admitted.model.run.phase, RunPhase::DispatchUncertain);
        assert!(matches!(
            handle.preview_protocol_consent(request),
            Err(WorkerError::Busy)
        ));
        let cancelled = handle
            .cancel_protocol_model(key, ticket.admission.revision)
            .unwrap();
        assert!(cancelled.revision > ticket.admission.revision);
        let terminal = ticket.wait(Duration::from_secs(5)).unwrap();
        assert_eq!(
            terminal.model.termination,
            Some(pixh_store::ModelEndReason::NotAttempted)
        );
        assert_eq!(terminal.model.run.phase, RunPhase::Closed);
        assert!(terminal.model.run.cancel_requested && terminal.model.run.result_id.is_none());
        worker.shutdown().unwrap();
        let replacement = NativeRuntimeWorker::start_protocol_after_host_approval(
            actor.clone(),
            terminal.model.revision,
            request.provider_catalog_revision,
            request.provider,
            FreshAnthropicCredential::from_native_input("replacement-synthetic-fixture-key".into()),
            timeouts(),
            purge,
        )
        .unwrap();
        replacement.shutdown().unwrap();
        Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    }
}
