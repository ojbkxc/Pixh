//! Explicit, native-only v8 journal rehearsal. Same actor, one leased store,
//! no network or renderer commands. The v3-only transition deliberately
//! refuses team/C5 schemas; ordinary opens refuse v8 until reviewed.
use super::*;
use pixh_provider::{
    anthropic::{Message as Turn, Role},
    registry::{
        ModelId, ProfileId, ProfileVersion as WireVersion,
        protocol::{
            AnthropicCompletionEvidence, AnthropicCompletionExpectation, AnthropicTerminalEvidence,
            CurrentRoute, ProfileDraft,
        },
    },
    transport::Delivery,
};
use std::time::Instant;

const APPROVAL_AGE: Duration = Duration::from_secs(90);

/// Routing under the same exclusive profile lease. No provider or runtime
/// authority is granted by selecting the existing protocol journal.
pub enum NativeProtocolStartup {
    Ordinary(HostProfile),
    Protocol(Box<CatalogActor>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtocolModelStorage {
    BodyV3,
    ProtocolV8,
    Unsupported,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtocolModelSetupState {
    pub revision: u64,
    pub storage: ProtocolModelStorage,
    pub runtime_enabled: bool,
    pub unresolved_runs: u64,
}

pub struct ProtocolModelMigrationPreview {
    authority: Arc<()>,
    head: Head,
}
impl ProtocolModelMigrationPreview {
    pub fn revision(&self) -> u64 {
        self.head.revision
    }
    pub fn journal_sha256(&self) -> [u8; 32] {
        self.head.digest
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtocolModelAdmissionRequest {
    pub scope: TranscriptScope,
    pub user_message: RequestId,
    pub expected_revision: u64,
    pub provider_catalog_revision: u64,
    pub provider: ProviderVersion,
    pub max_tokens: u32,
}

// Native process-local authority, never serialized, persisted or cloned
// across the host's exclusive CatalogActor lease.
#[derive(Clone)]
pub(super) struct WorkerClaimIdentity {
    actor: Arc<()>,
    marker: Arc<()>,
}
pub struct ProtocolWorkerClaim(WorkerClaimIdentity);
pub struct ProtocolWorkerAuthorization(WorkerClaimIdentity);
impl ProtocolWorkerClaim {
    /// A read/admission view held by the exact worker thread. It cannot
    /// release its owner claim; only the move-only join guard can do so.
    pub fn authorization(&self) -> ProtocolWorkerAuthorization {
        ProtocolWorkerAuthorization(self.0.clone())
    }
}

pub struct ProtocolModelAdmissionPreview {
    authority: Arc<()>,
    worker: Option<WorkerClaimIdentity>,
    created: Instant,
    context: ModelContext,
    provider: ProviderVersion,
    selection: ModelSelection,
    protocol: ProtocolModelBinding,
    destination: String,
    message_count: usize,
    content_bytes: usize,
}
impl ProtocolModelAdmissionPreview {
    pub fn context(&self) -> ModelContext {
        self.context
    }
    pub fn provider(&self) -> ProviderVersion {
        self.provider
    }
    pub fn selection(&self) -> &ModelSelection {
        &self.selection
    }
    pub fn protocol(&self) -> &ProtocolModelBinding {
        &self.protocol
    }
    pub fn destination(&self) -> &str {
        &self.destination
    }
    pub fn message_count(&self) -> usize {
        self.message_count
    }
    pub fn content_bytes(&self) -> usize {
        self.content_bytes
    }
    /// Native owner compares the actual private provider preparation against
    /// the independently reconstructed durable preview before user consent.
    pub fn matches_expectation(&self, expectation: &AnthropicCompletionExpectation) -> bool {
        expectation.profile_version().id().get() == self.selection.profile_id
            && expectation.profile_version().revision() == self.selection.profile_revision
            && expectation.protocol() == self.protocol.protocol()
            && expectation.credential_policy() == self.protocol.credential_policy()
            && expectation.model().as_str() == self.selection.model
            && expectation.route_sha256() == self.protocol.route_sha256
            && expectation.context_sha256() == self.selection.context_sha256
            && expectation.request_sha256() == self.protocol.request_sha256
            && expectation.consent_sha256() == self.protocol.consent_sha256
    }
}

// Process-local only; reconstructed journal data can never recreate this
// preparation witness or new worker ownership after restart.
pub(super) struct LiveProtocolRun {
    binding: ModelBinding,
    protocol: ProtocolModelBinding,
    fence: pixh_core::DispatchFence,
    expectation: AnthropicCompletionExpectation,
}

pub struct ProtocolModelRecoveryPreview {
    authority: Arc<()>,
    captured: ProtocolModelReadback,
}
impl ProtocolModelRecoveryPreview {
    pub fn readback(&self) -> &ProtocolModelReadback {
        &self.captured
    }
}

pub(super) fn capture_prior_protocol_runs(
    state: &Catalog,
) -> Result<BTreeMap<RunKey, ProtocolModelReadback>, StoreError> {
    let mut captured = BTreeMap::new();
    for desk in state.desks.values() {
        for id in desk.protocol_models.keys() {
            let model = desk.models.get(id).ok_or(StoreError::CorruptState)?;
            let readback = protocol_model::readback(state, model.key, state.revision)?;
            if readback.model.run.phase == RunPhase::DispatchUncertain {
                if readback.model.run.fence.is_none()
                    || readback.model.run.result_id.is_some()
                    || readback.model.termination.is_some()
                    || captured.insert(model.key, readback).is_some()
                {
                    return Err(StoreError::CorruptState);
                }
            } else if readback.model.run.phase != RunPhase::Closed {
                return Err(StoreError::CorruptState);
            }
        }
    }
    Ok(captured)
}

impl HostService {
    fn journal_scope(
        &self,
        auth: &HostAuthority,
        expected: u64,
        version: i64,
    ) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        if self.store.state.revision != expected || self.store.head.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        if schema_version(&self.store.conn)? != version
            || !matches!(self.store.write_mode()?, CatalogWriteMode::Ordinary)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }
    fn journal_native_setup_state(
        &self,
        auth: &HostAuthority,
    ) -> Result<ProtocolModelSetupState, StoreError> {
        self.verify_authority(auth)?;
        let version = schema_version(&self.store.conn)?;
        verify_schema(&self.store.conn, version)?;
        if metadata(&self.store.conn)? != self.store.head
            || self.store.state.revision != self.store.head.revision
        {
            return Err(StoreError::CorruptState);
        }
        let unresolved_runs = u64::try_from(
            self.store
                .state
                .desks
                .values()
                .flat_map(|desk| desk.workspace.list())
                .filter(|run| run.phase != RunPhase::Closed)
                .count(),
        )
        .map_err(|_| StoreError::Bound)?;
        Ok(ProtocolModelSetupState {
            revision: self.store.state.revision,
            storage: match version {
                BODY_VERSION => ProtocolModelStorage::BodyV3,
                PROTOCOL_MODEL_VERSION => ProtocolModelStorage::ProtocolV8,
                _ => ProtocolModelStorage::Unsupported,
            },
            runtime_enabled: self.capabilities.runtime,
            unresolved_runs,
        })
    }
    fn journal_native_migrate(
        &mut self,
        auth: &HostAuthority,
        preview: ProtocolModelMigrationPreview,
    ) -> Result<ProtocolModelSetupState, StoreError> {
        if self.store.protocol_worker_claim.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.journal_migrate(auth, preview)?;
        // The old ordinary session grant is not a protocol model grant.
        // Only this native product transition resets it; legacy rehearsal
        // API remains available for existing private tests.
        self.capabilities.runtime = false;
        self.live_protocol_activation = None;
        self.journal_native_setup_state(auth)
    }
    fn journal_native_enable(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<ProtocolModelSetupState, StoreError> {
        let before = self.journal_native_setup_state(auth)?;
        if before.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        if before.storage != ProtocolModelStorage::ProtocolV8
            || before.runtime_enabled
            || before.unresolved_runs != 0
            || self.store.protocol_worker_claim.is_some()
            || !self.prior_protocol_recovery.is_empty()
            || self.live_protocol_activation.is_some()
            || !self.live_protocol_runs.is_empty()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.enable_model_runtime(auth, expected)?;
        self.journal_native_setup_state(auth)
    }
    fn journal_migration_preview(
        &self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<ProtocolModelMigrationPreview, StoreError> {
        self.journal_scope(auth, expected, BODY_VERSION)?;
        if self.store.state.desks.values().any(|desk| {
            desk.workspace
                .list()
                .any(|run| run.phase != RunPhase::Closed)
        }) {
            return Err(StoreError::Unavailable);
        }
        if metadata(&self.store.conn)? != self.store.head {
            return Err(StoreError::CorruptState);
        }
        Ok(ProtocolModelMigrationPreview {
            authority: Arc::clone(&auth.identity),
            head: self.store.head,
        })
    }
    fn journal_migrate(
        &mut self,
        auth: &HostAuthority,
        preview: ProtocolModelMigrationPreview,
    ) -> Result<(), StoreError> {
        if !Arc::ptr_eq(&auth.identity, &preview.authority) {
            return Err(StoreError::Unauthorized);
        }
        let fresh = self.journal_migration_preview(auth, preview.head.revision)?;
        if fresh.head != preview.head {
            return Err(StoreError::RevisionConflict);
        }
        self.store
            .enable_catalog_schema(preview.head.revision, OpenMode::ProtocolModel)
    }
    fn journal_active_generation(
        &self,
        auth: &HostAuthority,
        expected: u64,
        catalog_revision: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolProviderMetadata, StoreError> {
        self.journal_scope(auth, expected, PROTOCOL_MODEL_VERSION)?;
        self.model_runtime_authority(auth)?;
        if self.live_protocol_activation != Some((catalog_revision, version)) {
            return Err(StoreError::Unauthorized);
        }
        ProviderCatalog::read_existing_enabled_anthropic(&self.store, catalog_revision, version)
    }
    fn journal_worker_matches(
        &self,
        auth: &HostAuthority,
        worker: Option<&WorkerClaimIdentity>,
    ) -> bool {
        match (&self.store.protocol_worker_claim, worker) {
            // Existing private journal rehearsal seam, only without any
            // claimed native worker. Claimed generations require the view.
            (None, None) => true,
            (Some(marker), Some(worker)) => {
                Arc::ptr_eq(&auth.identity, &worker.actor) && Arc::ptr_eq(marker, &worker.marker)
            }
            _ => false,
        }
    }
    fn journal_claim_worker(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        provider_revision: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolWorkerClaim, StoreError> {
        self.journal_active_generation(auth, expected, provider_revision, version)?;
        if self.store.protocol_worker_claim.is_some()
            || !self.live_protocol_runs.is_empty()
            || !self.prior_protocol_recovery.is_empty()
            || self.store.state.desks.values().any(|desk| {
                desk.workspace
                    .list()
                    .any(|run| run.phase != RunPhase::Closed)
            })
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let marker = Arc::new(());
        self.store.protocol_worker_claim = Some(Arc::clone(&marker));
        Ok(ProtocolWorkerClaim(WorkerClaimIdentity {
            actor: Arc::clone(&auth.identity),
            marker,
        }))
    }
    fn journal_release_worker(
        &mut self,
        auth: &HostAuthority,
        claim: ProtocolWorkerClaim,
    ) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        if !self.journal_worker_matches(auth, Some(&claim.0)) {
            return Err(StoreError::Unauthorized);
        }
        // Real worker stop/join is asserted by trusted native guard. Never
        // release an unresolved durable protocol execution or poisoned lease.
        if !self.live_protocol_runs.is_empty()
            || self.store.state.desks.values().any(|desk| {
                desk.protocol_models.keys().any(|id| {
                    desk.models.get(id).is_none_or(|binding| {
                        !desk
                            .workspace
                            .get(binding.key)
                            .is_ok_and(|run| run.phase == RunPhase::Closed)
                    })
                })
            })
        {
            return Err(StoreError::Unavailable);
        }
        self.store.protocol_worker_claim = None;
        Ok(())
    }
    fn journal_admission_preview(
        &self,
        auth: &HostAuthority,
        request: ProtocolModelAdmissionRequest,
        worker: Option<&WorkerClaimIdentity>,
    ) -> Result<ProtocolModelAdmissionPreview, StoreError> {
        let ProtocolModelAdmissionRequest {
            scope,
            user_message: user,
            expected_revision: expected,
            provider_catalog_revision,
            provider,
            max_tokens,
        } = request;
        self.journal_scope(auth, expected, PROTOCOL_MODEL_VERSION)?;
        self.model_runtime_authority(auth)?;
        if !self.journal_worker_matches(auth, worker) {
            return Err(StoreError::Unauthorized);
        }
        if self.store.state.selected != Some(scope.workspace)
            || self.live_protocol_activation != Some((provider_catalog_revision, provider))
            || !self.live_protocol_runs.is_empty()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        // No arbitrary endpoint, protocol, request text or digest from a caller.
        let metadata = ProviderCatalog::read_existing_enabled_anthropic(
            &self.store,
            provider_catalog_revision,
            provider,
        )?;
        let context = model::context(&self.store.state, scope, user, expected)?;
        let desk = self
            .store
            .state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        let turns = desk
            .transcript
            .iter()
            .map(|entry| {
                let role = match entry.role {
                    "user" => Role::User,
                    "assistant" => Role::Assistant,
                    _ => return Err(StoreError::CorruptState),
                };
                Ok(Turn {
                    role,
                    text: entry.text.as_str(),
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        let wire_version = WireVersion::new(
            ProfileId::from_raw(provider.id).map_err(|_| StoreError::InvalidInput)?,
            provider.revision,
        )
        .map_err(|_| StoreError::InvalidInput)?;
        let wire_model =
            ModelId::new(&metadata.summary().model).map_err(|_| StoreError::InvalidInput)?;
        let route = ProfileDraft::https(
            ProviderProtocol::AnthropicMessages,
            metadata.destination(),
            &metadata.summary().model,
            ProviderCredentialPolicy::FreshAnthropicApiKey,
        )
        .map_err(|_| StoreError::InvalidInput)?
        .bind_after_native_approval(wire_version)
        .map_err(|_| StoreError::InvalidInput)?;
        let current = CurrentRoute {
            scope: wire_version,
            protocol: ProviderProtocol::AnthropicMessages,
            credential_policy: ProviderCredentialPolicy::FreshAnthropicApiKey,
            destination: metadata.destination(),
            model: &wire_model,
        };
        let challenge = route
            .dispatch_challenge(
                &current,
                context.sha256,
                ProviderProtocol::AnthropicMessages,
                &wire_model,
                &turns,
                max_tokens,
            )
            .map_err(|_| StoreError::InvalidInput)?;
        let review = route
            .dispatch_review(&challenge, &current, context.sha256)
            .map_err(|_| StoreError::InvalidInput)?;
        let selection = ModelSelection {
            profile_id: provider.id,
            profile_revision: provider.revision,
            model: metadata.summary().model.clone(),
            context_sha256: context.sha256,
        };
        let protocol = ProtocolModelBinding {
            provider_catalog_revision,
            max_tokens,
            route_sha256: route.binding_sha256(),
            request_sha256: review.request_sha256(),
            consent_sha256: review.consent_sha256(),
        };
        // Preflight the same pure core admission before a native modal. No
        // journal write or live intent leaves here, or on any replay.
        let record = protocol_model::admission(
            &self.store.state,
            scope,
            user,
            selection.clone(),
            protocol.clone(),
        )?;
        let _ = self
            .store
            .state
            .propose(RequestId::new(1).expect("positive preflight ID"), &record)?;
        Ok(ProtocolModelAdmissionPreview {
            authority: Arc::clone(&auth.identity),
            worker: worker.cloned(),
            created: Instant::now(),
            context,
            provider,
            selection,
            protocol,
            destination: metadata.destination().to_owned(),
            message_count: review.message_count(),
            content_bytes: review.content_bytes(),
        })
    }
    fn journal_admit(
        &mut self,
        auth: &HostAuthority,
        preview: ProtocolModelAdmissionPreview,
        expectation: AnthropicCompletionExpectation,
    ) -> Result<CommitReceipt, StoreError> {
        if !Arc::ptr_eq(&auth.identity, &preview.authority) {
            return Err(StoreError::Unauthorized);
        }
        if preview.created.elapsed() >= APPROVAL_AGE {
            return Err(StoreError::Unavailable);
        }
        let fresh = self.journal_admission_preview(
            auth,
            ProtocolModelAdmissionRequest {
                scope: preview.context.scope,
                user_message: preview.context.user_message,
                expected_revision: preview.context.revision,
                provider_catalog_revision: preview.protocol.provider_catalog_revision,
                provider: preview.provider,
                max_tokens: preview.protocol.max_tokens,
            },
            preview.worker.as_ref(),
        )?;
        if fresh.context != preview.context
            || fresh.selection != preview.selection
            || fresh.protocol != preview.protocol
            || fresh.destination != preview.destination
            || fresh.message_count != preview.message_count
            || fresh.content_bytes != preview.content_bytes
            || preview.created.elapsed() >= APPROVAL_AGE
        {
            return Err(StoreError::RequestConflict);
        }
        if !preview.matches_expectation(&expectation) {
            return Err(StoreError::RequestConflict);
        }
        let selection = preview.selection.clone();
        let protocol = preview.protocol.clone();
        let context = preview.context;
        let receipt = self.store.execute(
            None,
            preview.context.revision,
            |state| {
                protocol_model::admission(
                    state,
                    preview.context.scope,
                    preview.context.user_message,
                    preview.selection,
                    preview.protocol,
                )
            },
            false,
        )?;
        // Acknowledged durable intent plus exact fresh readback; no worker
        // may poll merely because a request was planned or a write attempted.
        let verified = (|| {
            if receipt.disposition != Disposition::Committed {
                return Err(StoreError::CorruptState);
            }
            let Some(Intent::Launch { key, fence }) = receipt.intent else {
                return Err(StoreError::CorruptState);
            };
            let read = protocol_model::readback(&self.store.state, key, receipt.revision)?;
            if key.workspace != context.scope.workspace
                || key.epoch != context.scope.epoch
                || read.model.binding.user_message != context.user_message
                || read.model.binding.authorized_revision != context.revision
                || read.model.binding.selection != selection
                || read.protocol != protocol
                || read.model.run.phase != RunPhase::DispatchUncertain
                || read.model.run.fence != Some(fence)
                || read.model.run.cancel_requested
                || read.model.run.result_id.is_some()
            {
                return Err(StoreError::CorruptState);
            }
            if self
                .live_protocol_runs
                .insert(
                    key,
                    LiveProtocolRun {
                        binding: read.model.binding,
                        protocol: read.protocol,
                        fence,
                        expectation,
                    },
                )
                .is_some()
            {
                return Err(StoreError::CorruptState);
            }
            Ok(())
        })();
        if verified.is_err() {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }
    fn journal_readback(
        &self,
        auth: &HostAuthority,
        key: RunKey,
        expected: u64,
    ) -> Result<ProtocolModelReadback, StoreError> {
        self.journal_scope(auth, expected, PROTOCOL_MODEL_VERSION)?;
        protocol_model::readback(&self.store.state, key, expected)
    }
    fn journal_readback_for_user(
        &self,
        auth: &HostAuthority,
        scope: TranscriptScope,
        user: RequestId,
        expected: u64,
    ) -> Result<Option<ProtocolModelReadback>, StoreError> {
        self.journal_scope(auth, expected, PROTOCOL_MODEL_VERSION)?;
        protocol_model::readback_for_user(&self.store.state, scope, user, expected)
    }
    fn journal_live(
        &self,
        auth: &HostAuthority,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        expected: u64,
    ) -> Result<ProtocolModelReadback, StoreError> {
        self.journal_scope(auth, expected, PROTOCOL_MODEL_VERSION)?;
        self.model_runtime_authority(auth)?;
        let live = self
            .live_protocol_runs
            .get(&key)
            .ok_or(StoreError::Unauthorized)?;
        let read = protocol_model::readback(&self.store.state, key, expected)?;
        if read.model.binding != live.binding || read.protocol != live.protocol {
            return Err(StoreError::RequestConflict);
        }
        if live.fence != fence || read.model.run.fence != Some(fence) {
            return Err(StoreError::Core(CoreError::WrongFence));
        }
        if read.model.run.phase != RunPhase::DispatchUncertain
            || read.model.run.result_id.is_some()
            || read.model.termination.is_some()
        {
            return Err(StoreError::Core(CoreError::InvalidPhase));
        }
        Ok(read)
    }

    fn journal_cancel(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        key: RunKey,
        fence: pixh_core::DispatchFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.journal_live(auth, key, fence, expected)?;
        let receipt = self.store.execute(
            None,
            expected,
            |state| protocol_model::cancel(state, key, fence),
            true,
        )?;
        let verified = receipt.disposition == Disposition::Committed
            && receipt.intent.is_none()
            && self
                .journal_live(auth, key, fence, receipt.revision)
                .is_ok_and(|read| read.model.run.cancel_requested);
        if !verified {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }

    fn journal_finish_receipt(
        &mut self,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        receipt: CommitReceipt,
        termination: Option<ModelEndReason>,
    ) -> Result<CommitReceipt, StoreError> {
        let verified = receipt.disposition == Disposition::Committed
            && receipt.intent.is_none()
            && protocol_model::readback(&self.store.state, key, receipt.revision).is_ok_and(
                |read| {
                    read.model.run.phase == RunPhase::Closed
                        && read.model.run.fence == Some(fence)
                        && read.model.termination == termination
                        && if termination.is_none() {
                            read.model.run.result_id.map(|id| id.get())
                                == Some(receipt.request_id.get())
                        } else {
                            read.model.run.result_id.is_none()
                        }
                },
            );
        if !verified || self.live_protocol_runs.remove(&key).is_none() {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }

    fn journal_complete(
        &mut self,
        auth: &HostAuthority,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        evidence: AnthropicCompletionEvidence,
    ) -> Result<CommitReceipt, StoreError> {
        // Trusted live terminal messages carry exact immutable owner/fence;
        // the sole actor chooses its current CAS revision atomically. No
        // renderer revision can discard a legitimate provider receipt.
        let expected = self.store.state.revision;
        let read = self.journal_live(auth, key, fence, expected)?;
        let live = self
            .live_protocol_runs
            .get(&key)
            .ok_or(StoreError::Unauthorized)?;
        if !live.expectation.matches_completion(&evidence) {
            return Err(StoreError::Unauthorized);
        }
        if read.model.run.cancel_requested {
            // Durable cancellation won even though the provider completed.
            // Do not persist its text as success or claim no remote effect.
            return self.journal_terminal(auth, key, fence, evidence.discard_as_remote_unknown());
        }
        let receipt = self.store.execute(
            None,
            expected,
            |state| protocol_model::completion(state, key, fence, evidence),
            true,
        )?;
        self.journal_finish_receipt(key, fence, receipt, None)
    }

    fn journal_terminal(
        &mut self,
        auth: &HostAuthority,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        evidence: AnthropicTerminalEvidence,
    ) -> Result<CommitReceipt, StoreError> {
        let expected = self.store.state.revision;
        self.journal_live(auth, key, fence, expected)?;
        let live = self
            .live_protocol_runs
            .get(&key)
            .ok_or(StoreError::Unauthorized)?;
        if !live.expectation.matches_terminal(&evidence) {
            return Err(StoreError::Unauthorized);
        }
        let reason = match evidence.delivery() {
            Delivery::NotAttempted => ModelEndReason::NotAttempted,
            Delivery::MayHaveReachedProvider => ModelEndReason::RemoteOutcomeUnknown,
        };
        let receipt = self.store.execute(
            None,
            expected,
            |state| protocol_model::terminal(state, key, fence, reason),
            true,
        )?;
        self.journal_finish_receipt(key, fence, receipt, Some(reason))
    }
    fn journal_recovery_preview(
        &self,
        auth: &HostAuthority,
        key: RunKey,
        expected: u64,
    ) -> Result<ProtocolModelRecoveryPreview, StoreError> {
        self.journal_scope(auth, expected, PROTOCOL_MODEL_VERSION)?;
        if self.capabilities.runtime || self.store.state.selected != Some(key.workspace) {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let captured = self
            .prior_protocol_recovery
            .get(&key)
            .ok_or(StoreError::Unauthorized)?;
        let read = protocol_model::readback(&self.store.state, key, expected)?;
        if read.model.binding != captured.model.binding
            || read.protocol != captured.protocol
            || read.model.run.fence != captured.model.run.fence
            || read.model.run.phase != RunPhase::DispatchUncertain
            || read.model.run.result_id.is_some()
            || read.model.termination.is_some()
        {
            return Err(StoreError::RequestConflict);
        }
        Ok(ProtocolModelRecoveryPreview {
            authority: Arc::clone(&auth.identity),
            captured: read,
        })
    }
    fn journal_recover(
        &mut self,
        auth: &HostAuthority,
        preview: ProtocolModelRecoveryPreview,
    ) -> Result<CommitReceipt, StoreError> {
        if !Arc::ptr_eq(&preview.authority, &auth.identity) {
            return Err(StoreError::Unauthorized);
        }
        let key = preview.captured.model.binding.key;
        let expected = preview.captured.model.revision;
        let fresh = self.journal_recovery_preview(auth, key, expected)?;
        if fresh.captured != preview.captured {
            return Err(StoreError::RequestConflict);
        }
        let fence = fresh
            .captured
            .model
            .run
            .fence
            .ok_or(StoreError::CorruptState)?;
        // User already approved the native warning: remote may have
        // executed/charged. Only the existing local core is closed.
        let receipt = self.store.execute(
            None,
            expected,
            |state| protocol_model::unknown(state, key, fence),
            true,
        )?;
        self.prior_protocol_recovery.remove(&key);
        Ok(receipt)
    }
}

pub(super) enum JournalCommand {
    NativeSetupState(SyncSender<Result<ProtocolModelSetupState, StoreError>>),
    NativeMigrate(
        ProtocolModelMigrationPreview,
        SyncSender<Result<ProtocolModelSetupState, StoreError>>,
    ),
    NativeEnable(u64, SyncSender<Result<ProtocolModelSetupState, StoreError>>),
    PreviewMigration(
        u64,
        SyncSender<Result<ProtocolModelMigrationPreview, StoreError>>,
    ),
    Migrate(
        ProtocolModelMigrationPreview,
        SyncSender<Result<(), StoreError>>,
    ),
    ActiveGeneration(
        u64,
        u64,
        ProviderVersion,
        SyncSender<Result<ProtocolProviderMetadata, StoreError>>,
    ),
    ClaimWorker(
        u64,
        u64,
        ProviderVersion,
        SyncSender<Result<ProtocolWorkerClaim, StoreError>>,
    ),
    ReleaseWorker(ProtocolWorkerClaim, SyncSender<Result<(), StoreError>>),
    PreviewAdmission(
        ProtocolModelAdmissionRequest,
        Option<WorkerClaimIdentity>,
        SyncSender<Result<ProtocolModelAdmissionPreview, StoreError>>,
    ),
    Admit(
        Box<ProtocolModelAdmissionPreview>,
        AnthropicCompletionExpectation,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    Readback(
        RunKey,
        u64,
        SyncSender<Result<ProtocolModelReadback, StoreError>>,
    ),
    ReadbackForUser(
        TranscriptScope,
        RequestId,
        u64,
        SyncSender<Result<Option<ProtocolModelReadback>, StoreError>>,
    ),
    Cancel(
        u64,
        RunKey,
        pixh_core::DispatchFence,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    Complete(
        RunKey,
        pixh_core::DispatchFence,
        AnthropicCompletionEvidence,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    Terminal(
        RunKey,
        pixh_core::DispatchFence,
        AnthropicTerminalEvidence,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    PreviewRecovery(
        RunKey,
        u64,
        SyncSender<Result<ProtocolModelRecoveryPreview, StoreError>>,
    ),
    Recover(
        ProtocolModelRecoveryPreview,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
}
impl JournalCommand {
    pub(super) fn handle(self, service: &mut HostService, auth: &HostAuthority) {
        match self {
            Self::NativeSetupState(reply) => {
                let _ = reply.send(service.journal_native_setup_state(auth));
            }
            Self::NativeMigrate(preview, reply) => {
                let _ = reply.send(service.journal_native_migrate(auth, preview));
            }
            Self::NativeEnable(rev, reply) => {
                let _ = reply.send(service.journal_native_enable(auth, rev));
            }
            Self::PreviewMigration(rev, reply) => {
                let _ = reply.send(service.journal_migration_preview(auth, rev));
            }
            Self::Migrate(preview, reply) => {
                let _ = reply.send(service.journal_migrate(auth, preview));
            }
            Self::ActiveGeneration(expected, catalog_revision, version, reply) => {
                let _ = reply.send(service.journal_active_generation(
                    auth,
                    expected,
                    catalog_revision,
                    version,
                ));
            }
            Self::ClaimWorker(expected, provider_revision, version, reply) => {
                let _ = reply.send(service.journal_claim_worker(
                    auth,
                    expected,
                    provider_revision,
                    version,
                ));
            }
            Self::ReleaseWorker(claim, reply) => {
                let _ = reply.send(service.journal_release_worker(auth, claim));
            }
            Self::PreviewAdmission(request, worker, reply) => {
                let _ =
                    reply.send(service.journal_admission_preview(auth, request, worker.as_ref()));
            }
            Self::Admit(preview, witness, reply) => {
                let _ = reply.send(service.journal_admit(auth, *preview, witness));
            }
            Self::Readback(key, rev, reply) => {
                let _ = reply.send(service.journal_readback(auth, key, rev));
            }
            Self::ReadbackForUser(scope, user, rev, reply) => {
                let _ = reply.send(service.journal_readback_for_user(auth, scope, user, rev));
            }
            Self::Cancel(rev, key, fence, reply) => {
                let _ = reply.send(service.journal_cancel(auth, rev, key, fence));
            }
            Self::Complete(key, fence, evidence, reply) => {
                let _ = reply.send(service.journal_complete(auth, key, fence, evidence));
            }
            Self::Terminal(key, fence, evidence, reply) => {
                let _ = reply.send(service.journal_terminal(auth, key, fence, evidence));
            }
            Self::PreviewRecovery(key, rev, reply) => {
                let _ = reply.send(service.journal_recovery_preview(auth, key, rev));
            }
            Self::Recover(preview, reply) => {
                let _ = reply.send(service.journal_recover(auth, preview));
            }
        }
    }
}
impl CatalogActor {
    /// Called only by the explicitly selected non-default native protocol
    /// build. Existing ordinary profiles keep their exact owned lease for
    /// the original startup path; no fallback on unknown/corrupt metadata.
    /// A positively verified v8 schema is reconstructed by the actual
    /// protocol actor open. Runtime remains off and no provider DB is opened.
    pub fn prepare_native_protocol_startup(
        profile: HostProfile,
    ) -> Result<NativeProtocolStartup, StoreError> {
        let root = profile.root();
        reject_legacy(root)?;
        check_sidecars(root)?;
        let db = root.join(DB);
        if !check_file(&db, true)? {
            return Ok(NativeProtocolStartup::Ordinary(profile));
        }
        // Read-only classification under the exclusive HostProfile lease.
        // A hot rollback journal may make this classification fail; never
        // infer a different mode from failure or mutate a foreign database.
        let conn = Connection::open_with_flags(
            &db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(500))?;
        let app: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version = schema_version(&conn)?;
        if app != APP_ID {
            return Err(StoreError::UnsupportedSchema);
        }
        verify_schema(&conn, version)?;
        if version == PROTOCOL_MODEL_VERSION {
            check_health(&conn)?;
            reconstruct(&conn)?;
        }
        drop(conn);
        check_file(&db, false)?;
        check_sidecars(root)?;
        if version == PROTOCOL_MODEL_VERSION {
            return Ok(NativeProtocolStartup::Protocol(Box::new(
                Self::open_protocol_model_journal(profile)?,
            )));
        }
        Ok(NativeProtocolStartup::Ordinary(profile))
    }

    /// Existing v8 only, explicit native review context; no initialization,
    /// implicit migration, runtime grant or ordinary app startup.
    pub fn open_protocol_model_journal(profile: HostProfile) -> Result<Self, StoreError> {
        Self::open_mode(
            profile,
            HostCapabilities {
                runtime: false,
                teams: true,
            },
            OpenMode::ProtocolModel,
        )
    }
    fn protocol_journal_send<T>(
        &self,
        f: impl FnOnce(SyncSender<Result<T, StoreError>>) -> JournalCommand,
    ) -> Result<T, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProtocolJournal(Box::new(f(tx))))?;
        receive(rx)
    }
    /// Native readback only; does not inspect provider metadata.
    pub fn protocol_model_setup_state(&self) -> Result<ProtocolModelSetupState, StoreError> {
        self.protocol_journal_send(JournalCommand::NativeSetupState)
    }
    /// Product native affirmative decision for the exact v3 preview. Leaves
    /// runtime off even when the previous ordinary session was enabled.
    pub fn migrate_protocol_model_for_native_setup(
        &self,
        preview: ProtocolModelMigrationPreview,
    ) -> Result<ProtocolModelSetupState, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::NativeMigrate(preview, reply))
    }
    /// Separate native affirmative session grant over exact verified v8,
    /// never migrates or touches provider metadata and refuses unresolved.
    pub fn enable_protocol_model_session_after_host_approval(
        &self,
        expected: u64,
    ) -> Result<ProtocolModelSetupState, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::NativeEnable(expected, reply))
    }
    pub fn preview_protocol_model_migration(
        &self,
        expected: u64,
    ) -> Result<ProtocolModelMigrationPreview, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::PreviewMigration(expected, reply))
    }
    pub fn migrate_protocol_model_after_host_approval(
        &self,
        preview: ProtocolModelMigrationPreview,
    ) -> Result<(), StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::Migrate(preview, reply))
    }
    /// Exact process-local durable activation generation, not merely an
    /// Enabled metadata row. No credential, worker, dispatch or network.
    pub fn current_protocol_activation(
        &self,
        expected: u64,
        catalog_revision: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolProviderMetadata, StoreError> {
        self.protocol_journal_send(|reply| {
            JournalCommand::ActiveGeneration(expected, catalog_revision, version, reply)
        })
    }
    /// Claim the one native protocol worker for an actually activated,
    /// idle exact generation. Never auto-released by token Drop.
    pub fn claim_protocol_worker(
        &self,
        expected: u64,
        provider_revision: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolWorkerClaim, StoreError> {
        self.protocol_journal_send(|reply| {
            JournalCommand::ClaimWorker(expected, provider_revision, version, reply)
        })
    }
    /// Trusted native guard invokes only AFTER real worker stop/join. An
    /// ambiguous or unresolved lease cannot be force-unlocked.
    pub fn release_protocol_worker_after_join(
        &self,
        claim: ProtocolWorkerClaim,
    ) -> Result<(), StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::ReleaseWorker(claim, reply))
    }
    pub fn preview_protocol_model_admission_for_worker(
        &self,
        authorization: &ProtocolWorkerAuthorization,
        request: ProtocolModelAdmissionRequest,
    ) -> Result<ProtocolModelAdmissionPreview, StoreError> {
        self.protocol_journal_send(|reply| {
            JournalCommand::PreviewAdmission(request, Some(authorization.0.clone()), reply)
        })
    }
    /// Standalone private journal rehearsal only when no native protocol
    /// owner is claimed. Never bypasses a real worker claim.
    pub fn preview_protocol_model_admission(
        &self,
        request: ProtocolModelAdmissionRequest,
    ) -> Result<ProtocolModelAdmissionPreview, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::PreviewAdmission(request, None, reply))
    }
    /// Trusted native approval only. Journal receipt is not permission to
    /// retransmit on loss, a transport, or a renderer-controlled operation.
    pub fn admit_protocol_model_after_host_approval(
        &self,
        preview: ProtocolModelAdmissionPreview,
        expectation: AnthropicCompletionExpectation,
    ) -> Result<CommitReceipt, StoreError> {
        self.protocol_journal_send(|reply| {
            JournalCommand::Admit(Box::new(preview), expectation, reply)
        })
    }
    pub fn read_protocol_model(
        &self,
        key: RunKey,
        expected: u64,
    ) -> Result<ProtocolModelReadback, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::Readback(key, expected, reply))
    }
    /// Trusted read-only reconciliation when the typed admission receipt is
    /// unknown. Never guess a RunKey or use None as automatic retry authority.
    pub fn read_protocol_model_for_user(
        &self,
        scope: TranscriptScope,
        user: RequestId,
        expected: u64,
    ) -> Result<Option<ProtocolModelReadback>, StoreError> {
        self.protocol_journal_send(|reply| {
            JournalCommand::ReadbackForUser(scope, user, expected, reply)
        })
    }
    /// Exact live durable cancellation latch, no remote stop/final result claim.
    pub fn cancel_protocol_model(
        &self,
        expected: u64,
        key: RunKey,
        fence: pixh_core::DispatchFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::Cancel(expected, key, fence, reply))
    }
    /// Actual opaque provider terminal result only. The actor independently
    /// checks its retained one-preparation witness and chooses current CAS.
    pub fn complete_protocol_model(
        &self,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        evidence: AnthropicCompletionEvidence,
    ) -> Result<CommitReceipt, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::Complete(key, fence, evidence, reply))
    }
    /// Actual matching preparation evidence, no renderer-supplied reason.
    pub fn terminate_protocol_model(
        &self,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        evidence: AnthropicTerminalEvidence,
    ) -> Result<CommitReceipt, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::Terminal(key, fence, evidence, reply))
    }
    pub fn preview_prior_protocol_model_unknown(
        &self,
        key: RunKey,
        expected: u64,
    ) -> Result<ProtocolModelRecoveryPreview, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::PreviewRecovery(key, expected, reply))
    }
    /// Trusted native affirmative warning only, prior session, local closure.
    pub fn close_prior_protocol_model_unknown_after_host_approval(
        &self,
        preview: ProtocolModelRecoveryPreview,
    ) -> Result<CommitReceipt, StoreError> {
        self.protocol_journal_send(|reply| JournalCommand::Recover(preview, reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                    .join(format!("pixh-protocol-journal-{}-{n}", std::process::id()));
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
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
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
    fn ordinary(s: &Scratch) -> CatalogActor {
        CatalogActor::open(
            s.profile(),
            HostCapabilities {
                runtime: false,
                teams: true,
            },
        )
        .unwrap()
    }
    fn setup(s: &Scratch) -> (CatalogActor, TranscriptScope) {
        let actor = ordinary(s);
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 2)
            .unwrap();
        assert_eq!(actor.select_workspace(1, Some(scope.workspace)).unwrap(), 2);
        actor.enable_model_runtime(2).unwrap();
        (actor, scope)
    }

    #[test]
    fn explicit_native_startup_retains_ordinary_lease_and_reopens_verified_v8_inert() {
        let scratch = Scratch::new();
        let profile =
            match CatalogActor::prepare_native_protocol_startup(scratch.profile()).unwrap() {
                NativeProtocolStartup::Ordinary(profile) => profile,
                NativeProtocolStartup::Protocol(_) => panic!("fresh profile must remain ordinary"),
            };
        assert!(!profile.root().join(DB).exists());
        let actor = CatalogActor::open(profile, HostCapabilities::default()).unwrap();
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 2)
            .unwrap();
        actor.select_workspace(1, Some(scope.workspace)).unwrap();
        actor.enable_model_runtime(2).unwrap();
        let user = actor
            .append_user_message_body_local(2, scope, "original fixture message")
            .unwrap();
        actor.shutdown().unwrap();

        let profile =
            match CatalogActor::prepare_native_protocol_startup(scratch.profile()).unwrap() {
                NativeProtocolStartup::Ordinary(profile) => profile,
                NativeProtocolStartup::Protocol(_) => panic!("v3 must never migrate at startup"),
            };
        assert!(HostProfile::open(&scratch.0.join("app")).is_err());
        let actor = CatalogActor::open(profile, HostCapabilities::default()).unwrap();
        assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
        actor.enable_model_runtime(user.revision).unwrap();
        let migration = actor
            .preview_protocol_model_migration(user.revision)
            .unwrap();
        actor
            .migrate_protocol_model_after_host_approval(migration)
            .unwrap();
        actor.shutdown().unwrap();

        let actor = match CatalogActor::prepare_native_protocol_startup(scratch.profile()).unwrap()
        {
            NativeProtocolStartup::Protocol(actor) => *actor,
            NativeProtocolStartup::Ordinary(_) => {
                panic!("verified v8 must select explicit protocol actor")
            }
        };
        let state = actor.model_runtime_setup_state().unwrap();
        assert_eq!(state.revision, user.revision);
        assert!(state.body_storage && !state.runtime_enabled);
        assert_eq!(actor.snapshot().unwrap().revision, user.revision);
        assert!(HostProfile::open(&scratch.0.join("app")).is_err());
        let page = actor
            .read_transcript(TranscriptRead {
                scope,
                expected_revision: user.revision,
                after_revision: 0,
                limit: 10,
            })
            .unwrap();
        assert_eq!(page.entries[0].text, "original fixture message");
        actor.shutdown().unwrap();
        assert!(
            !scratch
                .0
                .join("app")
                .join("profile-v1")
                .join("provider-profiles-v1.sqlite3")
                .exists()
        );
    }

    #[test]
    fn native_protocol_migration_revokes_old_session_and_new_enable_is_separate() {
        let scratch = Scratch::new();
        let (actor, scope) = setup(&scratch);
        let user = actor
            .append_user_message_body_local(2, scope, "saved fixture")
            .unwrap();
        let before = actor.protocol_model_setup_state().unwrap();
        assert_eq!(before.storage, ProtocolModelStorage::BodyV3);
        assert!(before.runtime_enabled);
        // Denial consumes/drops preview without a write.
        drop(
            actor
                .preview_protocol_model_migration(user.revision)
                .unwrap(),
        );
        assert_eq!(actor.protocol_model_setup_state().unwrap(), before);
        let preview = actor
            .preview_protocol_model_migration(user.revision)
            .unwrap();
        let after = actor
            .migrate_protocol_model_for_native_setup(preview)
            .unwrap();
        assert_eq!(after.storage, ProtocolModelStorage::ProtocolV8);
        assert_eq!(after.revision, user.revision);
        assert!(!after.runtime_enabled);
        assert!(matches!(
            actor.protocol_provider_snapshot(user.revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            actor.enable_protocol_model_session_after_host_approval(user.revision + 1),
            Err(StoreError::RevisionConflict)
        ));
        let enabled = actor
            .enable_protocol_model_session_after_host_approval(user.revision)
            .unwrap();
        assert!(enabled.runtime_enabled);
        assert_eq!(enabled.revision, after.revision);
        assert!(matches!(
            actor.enable_protocol_model_session_after_host_approval(user.revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        actor.shutdown().unwrap();
        assert!(
            !scratch
                .0
                .join("app")
                .join("profile-v1")
                .join("provider-profiles-v1.sqlite3")
                .exists()
        );
    }

    #[test]
    fn explicit_native_startup_refuses_foreign_schema_without_fallback_or_rewrite() {
        let scratch = Scratch::new();
        let actor = ordinary(&scratch);
        actor.shutdown().unwrap();
        let profile = scratch.profile();
        let path = profile.root().join(DB);
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "application_id", 123_i64).unwrap();
        drop(conn);
        let bytes = fs::read(&path).unwrap();
        assert!(matches!(
            CatalogActor::prepare_native_protocol_startup(profile),
            Err(StoreError::UnsupportedSchema)
        ));
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    // Actual provider owner with a disposable fixture key held in memory.
    // HTTPS example.invalid is NEVER contacted by these actor tests.
    fn fixture_owner(
        preview: &ProtocolModelAdmissionPreview,
    ) -> pixh_provider::registry::protocol::AnthropicBoundOwner {
        use pixh_provider::registry::protocol::{AnthropicBoundOwner, FreshAnthropicCredential};
        let version = preview.provider();
        let version =
            WireVersion::new(ProfileId::from_raw(version.id).unwrap(), version.revision).unwrap();
        let model = ModelId::new(&preview.selection().model).unwrap();
        let binding = ProfileDraft::https(
            preview.protocol().protocol(),
            preview.destination(),
            model.as_str(),
            preview.protocol().credential_policy(),
        )
        .unwrap()
        .bind_after_native_approval(version)
        .unwrap();
        let current = CurrentRoute {
            scope: version,
            protocol: preview.protocol().protocol(),
            credential_policy: preview.protocol().credential_policy(),
            destination: preview.destination(),
            model: &model,
        };
        AnthropicBoundOwner::activate_https_after_native_approval(
            binding,
            &current,
            FreshAnthropicCredential::from_native_input("synthetic-fixture-key".into()),
        )
        .unwrap()
    }
    fn fixture_preparation(
        owner: &pixh_provider::registry::protocol::AnthropicBoundOwner,
        preview: &ProtocolModelAdmissionPreview,
        turns: &[Turn<'_>],
    ) -> (
        pixh_provider::registry::protocol::DispatchChallenge,
        AnthropicCompletionExpectation,
    ) {
        let version = preview.provider();
        let version =
            WireVersion::new(ProfileId::from_raw(version.id).unwrap(), version.revision).unwrap();
        let model = ModelId::new(&preview.selection().model).unwrap();
        let current = CurrentRoute {
            scope: version,
            protocol: preview.protocol().protocol(),
            credential_policy: preview.protocol().credential_policy(),
            destination: preview.destination(),
            model: &model,
        };
        let mut challenge = owner
            .dispatch_challenge(
                &current,
                preview.context().sha256,
                &model,
                turns,
                preview.protocol().max_tokens,
            )
            .unwrap();
        let witness = owner
            .take_completion_expectation(&mut challenge, &current, preview.context().sha256)
            .unwrap();
        assert!(preview.matches_expectation(&witness));
        (challenge, witness)
    }

    #[test]
    fn typed_completion_codec_requires_exact_binding_and_replays_body_without_intent() {
        // Synthetic private codec fixture ONLY. No provider evidence is
        // fabricated, no public completion API or transport is invoked.
        let scratch = Scratch::new();
        let mut store = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        store
            .execute(
                None,
                0,
                |_| {
                    Ok(Record::Create {
                        workspace: scope.workspace,
                        epoch: scope.epoch,
                        capacity: 1,
                        title: "Codec fixture".into(),
                    })
                },
                true,
            )
            .unwrap();
        let user = store
            .execute(
                None,
                1,
                |_| {
                    Ok(Record::Transcript(transcript::TranscriptWrite::new_body(
                        scope,
                        None,
                        "codec question",
                    )?))
                },
                true,
            )
            .unwrap();
        store
            .enable_catalog_schema(user.revision, OpenMode::ProtocolModel)
            .unwrap();
        let selection = ModelSelection {
            profile_id: 1,
            profile_revision: 3,
            model: MODEL.into(),
            context_sha256: model::context(&store.state, scope, user.request_id, user.revision)
                .unwrap()
                .sha256,
        };
        let protocol = ProtocolModelBinding {
            provider_catalog_revision: 3,
            max_tokens: 128,
            route_sha256: [1; 32],
            request_sha256: [2; 32],
            consent_sha256: [3; 32],
        };
        let admitted = store
            .execute(
                None,
                user.revision,
                |state| {
                    protocol_model::admission(
                        state,
                        scope,
                        user.request_id,
                        selection.clone(),
                        protocol.clone(),
                    )
                },
                false,
            )
            .unwrap();
        let Some(Intent::Launch { key, fence }) = admitted.intent else {
            panic!("no codec launch");
        };
        let read = protocol_model::readback(&store.state, key, admitted.revision).unwrap();
        let completion = model::Completion {
            key,
            fence,
            selection_sha256: selection.digest(),
            write: transcript::TranscriptWrite::new_body(
                scope,
                Some(user.request_id),
                "synthetic codec body",
            )
            .unwrap(),
        };
        assert!(matches!(
            store.execute(
                None,
                admitted.revision,
                |_| Ok(Record::ModelComplete(completion.clone())),
                true
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let exact = protocol.digest(&read.model.binding);
        let mut wrong = exact;
        wrong[0] ^= 1;
        assert!(matches!(
            store.execute(
                None,
                admitted.revision,
                |_| Ok(Record::ProtocolModel(protocol_model::Write::Complete {
                    target_sha256: wrong,
                    completion: completion.clone(),
                })),
                true
            ),
            Err(StoreError::RequestConflict)
        ));
        let record = Record::ProtocolModel(protocol_model::Write::Complete {
            target_sha256: exact,
            completion,
        });
        let payload = encode_record(&record);
        assert_eq!(payload[0], 38);
        assert!(matches!(
            decode_record(
                &payload,
                &store.state,
                &store.conn,
                RequestId::new(4).unwrap(),
                BODY_VERSION
            ),
            Err(StoreError::CorruptState)
        ));
        let result = store
            .execute(None, admitted.revision, |_| Ok(record), true)
            .unwrap();
        assert_eq!(result.intent, None);
        let read = protocol_model::readback(&store.state, key, result.revision).unwrap();
        assert_eq!(read.model.run.phase, RunPhase::Closed);
        assert_eq!(
            read.model.run.result_id.unwrap().get(),
            result.request_id.get()
        );
        assert_eq!(
            store.state.desks[&scope.workspace]
                .transcript
                .last()
                .unwrap()
                .text,
            "synthetic codec body"
        );
        drop(store);
        let store = CatalogStore::open_version(scratch.profile(), OpenMode::ProtocolModel).unwrap();
        assert_eq!(
            protocol_model::readback(&store.state, key, result.revision).unwrap(),
            read
        );
        assert_eq!(
            store.state.desks[&scope.workspace]
                .transcript
                .last()
                .unwrap()
                .text,
            "synthetic codec body"
        );
        #[cfg(all(feature = "project-tool-product", feature = "team-execution-product"))]
        {
            drop(store);
            crate::unified_read_candidate::assert_fixture(
                scratch.profile(),
                PROTOCOL_MODEL_VERSION,
                &[1, 5, 37, 38],
            );
        }
    }

    #[test]
    fn live_unpolled_exact_witness_settles_not_attempted_after_durable_cancel() {
        let scratch = Scratch::new();
        let (actor, scope) = setup(&scratch);
        let user = actor
            .append_user_message_body_local(2, scope, "fixture question")
            .unwrap();
        let migration = actor
            .preview_protocol_model_migration(user.revision)
            .unwrap();
        actor
            .migrate_protocol_model_after_host_approval(migration)
            .unwrap();
        actor.protocol_provider_snapshot(user.revision).unwrap();
        let migration = actor
            .preview_protocol_provider_migration(user.revision)
            .unwrap();
        let migrated = actor
            .commit_protocol_provider_migration_after_host_approval(migration)
            .unwrap();
        let created = actor
            .create_anthropic_provider_metadata(
                user.revision,
                migrated.revision,
                ApprovedAnthropicMetadata::confirmed_by_host(URL, MODEL).unwrap(),
            )
            .unwrap();
        let plan = actor
            .preview_anthropic_provider_change(
                user.revision,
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
                user.revision,
                enabled.catalog_revision,
                enabled.version,
                ProtocolActorOperation::ActivateGeneration,
            )
            .unwrap();
        let active = actor
            .commit_anthropic_provider_change_after_host_approval(plan)
            .unwrap()
            .commit();
        let claim = actor
            .claim_protocol_worker(user.revision, active.catalog_revision, active.version)
            .unwrap();
        assert!(matches!(
            actor.claim_protocol_worker(user.revision, active.catalog_revision, active.version),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let authorization = claim.authorization();
        let request = ProtocolModelAdmissionRequest {
            scope,
            user_message: user.request_id,
            expected_revision: user.revision,
            provider_catalog_revision: active.catalog_revision,
            provider: active.version,
            max_tokens: 128,
        };
        assert!(matches!(
            actor.preview_protocol_model_admission(request),
            Err(StoreError::Unauthorized)
        ));
        let mutation = actor
            .preview_anthropic_provider_change(
                user.revision,
                active.catalog_revision,
                active.version,
                ProtocolActorOperation::ChangeState(ProfileState::Disabled),
            )
            .unwrap();
        assert!(matches!(
            actor.commit_anthropic_provider_change_after_host_approval(mutation),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let preview = actor
            .preview_protocol_model_admission_for_worker(&authorization, request)
            .unwrap();
        let owner = fixture_owner(&preview);
        let (challenge, witness) = fixture_preparation(
            &owner,
            &preview,
            &[Turn {
                role: Role::User,
                text: "fixture question",
            }],
        );
        let admitted = actor
            .admit_protocol_model_after_host_approval(preview, witness)
            .unwrap();
        let Some(Intent::Launch { key, fence }) = admitted.intent else {
            panic!("missing typed admission")
        };
        let cancelled = actor
            .cancel_protocol_model(admitted.revision, key, fence)
            .unwrap();
        assert!(
            actor
                .read_protocol_model(key, cancelled.revision)
                .unwrap()
                .model
                .run
                .cancel_requested
        );
        let terminal = owner.cancel_unpolled_preparation(challenge).unwrap();
        let closed = actor
            .terminate_protocol_model(key, fence, terminal)
            .unwrap();
        assert_eq!(closed.intent, None);
        let read = actor.read_protocol_model(key, closed.revision).unwrap();
        assert_eq!(read.model.termination, Some(ModelEndReason::NotAttempted));
        assert_eq!(read.model.run.phase, RunPhase::Closed);
        assert!(read.model.run.result_id.is_none());
        // This test has no spawned worker: its exact local preparation is
        // already consumed. Native runtime separately proves actual join.
        actor.release_protocol_worker_after_join(claim).unwrap();
        let next = actor
            .claim_protocol_worker(closed.revision, active.catalog_revision, active.version)
            .unwrap();
        actor.release_protocol_worker_after_join(next).unwrap();
        actor.shutdown().unwrap();
        let actor = CatalogActor::open_protocol_model_journal(scratch.profile()).unwrap();
        assert_eq!(
            actor.read_protocol_model(key, closed.revision).unwrap(),
            read
        );
        actor.shutdown().unwrap();
    }

    #[test]
    fn v3_migration_preserves_legacy_records_and_typed_admission_becomes_prior_unknown() {
        let scratch = Scratch::new();
        let (actor, scope) = setup(&scratch);
        let old_user = actor
            .append_user_message_body_local(2, scope, "legacy fixture question")
            .unwrap();
        // Pure store fixture, not evidence of provider execution: old tag6/7
        // are written via the pre-existing trusted test APIs.
        let legacy = ModelSelection {
            profile_id: 99,
            profile_revision: 1,
            model: "legacy-fixture".into(),
            context_sha256: actor
                .read_model_context(scope, old_user.request_id, old_user.revision)
                .unwrap()
                .sha256,
        };
        let old = actor
            .admit_model_run(
                old_user.revision,
                scope,
                old_user.request_id,
                legacy.clone(),
            )
            .unwrap();
        assert!(matches!(
            actor.preview_protocol_model_migration(old.revision),
            Err(StoreError::Unavailable)
        ));
        let Some(Intent::Launch {
            key: old_key,
            fence: old_fence,
        }) = old.intent
        else {
            panic!("missing exact old admission");
        };
        let reply = actor
            .record_confirmed_model_reply(
                old.revision,
                old_key,
                old_fence,
                old_user.request_id,
                &legacy,
                "fixture legacy body",
            )
            .unwrap();
        let old_read = actor
            .read_model_for_user(scope, old_user.request_id, reply.revision)
            .unwrap()
            .unwrap();

        // Preserve tag8 as well in a second workspace to test isolation of
        // legacy closed history from the selected Anthropic conversation.
        let second_scope = TranscriptScope {
            workspace: WorkspaceId::new(2).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        let rev = actor
            .create_workspace(
                reply.revision,
                second_scope.workspace,
                second_scope.epoch,
                "Closed history",
                1,
            )
            .unwrap();
        let failed_user = actor
            .append_user_message_body_local(rev, second_scope, "legacy unknown fixture")
            .unwrap();
        let failed_selection = ModelSelection {
            profile_id: 99,
            profile_revision: 1,
            model: "legacy-fixture".into(),
            context_sha256: actor
                .read_model_context(second_scope, failed_user.request_id, failed_user.revision)
                .unwrap()
                .sha256,
        };
        let failed = actor
            .admit_model_run(
                failed_user.revision,
                second_scope,
                failed_user.request_id,
                failed_selection.clone(),
            )
            .unwrap();
        let Some(Intent::Launch {
            key: failed_key,
            fence: failed_fence,
        }) = failed.intent
        else {
            panic!("missing legacy fixture admission")
        };
        let failed = actor
            .record_model_end(
                failed.revision,
                failed_key,
                failed_fence,
                failed_user.request_id,
                &failed_selection,
                ModelEndReason::RemoteOutcomeUnknown,
            )
            .unwrap();

        // Native host's fixture approval, no network or actual OS dialog.
        let stale_migration = actor
            .preview_protocol_model_migration(failed.revision)
            .unwrap();
        let user = actor
            .append_user_message_body_local(failed.revision, scope, "new question")
            .unwrap();
        assert!(matches!(
            actor.migrate_protocol_model_after_host_approval(stale_migration),
            Err(StoreError::RevisionConflict)
        ));
        let migration = actor
            .preview_protocol_model_migration(user.revision)
            .unwrap();
        actor
            .migrate_protocol_model_after_host_approval(migration)
            .unwrap();
        assert_eq!(
            actor
                .read_model_for_user(scope, old_user.request_id, user.revision)
                .unwrap()
                .unwrap()
                .binding,
            old_read.binding
        );
        assert_eq!(
            actor
                .read_model_for_user(second_scope, failed_user.request_id, user.revision)
                .unwrap()
                .unwrap()
                .termination,
            Some(ModelEndReason::RemoteOutcomeUnknown)
        );

        actor.protocol_provider_snapshot(user.revision).unwrap();
        let migration = actor
            .preview_protocol_provider_migration(user.revision)
            .unwrap();
        let migrated_provider = actor
            .commit_protocol_provider_migration_after_host_approval(migration)
            .unwrap();
        let created = actor
            .create_anthropic_provider_metadata(
                user.revision,
                migrated_provider.revision,
                ApprovedAnthropicMetadata::confirmed_by_host(URL, MODEL).unwrap(),
            )
            .unwrap();
        let enabled_plan = actor
            .preview_anthropic_provider_change(
                user.revision,
                created.catalog_revision,
                created.version,
                ProtocolActorOperation::ChangeState(ProfileState::Enabled),
            )
            .unwrap();
        let enabled = actor
            .commit_anthropic_provider_change_after_host_approval(enabled_plan)
            .unwrap()
            .commit();
        let request = ProtocolModelAdmissionRequest {
            scope,
            user_message: user.request_id,
            expected_revision: user.revision,
            provider_catalog_revision: enabled.catalog_revision,
            provider: enabled.version,
            max_tokens: 128,
        };
        assert!(matches!(
            actor.preview_protocol_model_admission(request),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            actor.current_protocol_activation(
                user.revision,
                enabled.catalog_revision,
                enabled.version
            ),
            Err(StoreError::Unauthorized)
        ));
        let activation = actor
            .preview_anthropic_provider_change(
                user.revision,
                enabled.catalog_revision,
                enabled.version,
                ProtocolActorOperation::ActivateGeneration,
            )
            .unwrap();
        let active = actor
            .commit_anthropic_provider_change_after_host_approval(activation)
            .unwrap()
            .commit();
        let request = ProtocolModelAdmissionRequest {
            provider_catalog_revision: active.catalog_revision,
            provider: active.version,
            ..request
        };
        let metadata = actor
            .current_protocol_activation(user.revision, active.catalog_revision, active.version)
            .unwrap();
        assert_eq!(metadata.destination(), URL);
        assert_eq!(metadata.summary().version, active.version);

        assert!(
            actor
                .read_protocol_model_for_user(scope, user.request_id, user.revision)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            actor.read_protocol_model_for_user(scope, old_user.request_id, user.revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let claim = actor
            .claim_protocol_worker(user.revision, active.catalog_revision, active.version)
            .unwrap();
        let authorization = claim.authorization();
        let reviewed = actor
            .preview_protocol_model_admission_for_worker(&authorization, request)
            .unwrap();
        assert_eq!(reviewed.destination(), URL);
        assert_eq!(reviewed.selection().model, MODEL);
        assert_eq!(reviewed.message_count(), 3);
        assert_eq!(
            reviewed.protocol().protocol(),
            ProviderProtocol::AnthropicMessages
        );
        let selection = reviewed.selection().clone();
        let protocol = reviewed.protocol().clone();
        let second_preview = actor
            .preview_protocol_model_admission_for_worker(&authorization, request)
            .unwrap();
        assert_eq!(second_preview.protocol(), &protocol);
        let turns = [
            Turn {
                role: Role::User,
                text: "legacy fixture question",
            },
            Turn {
                role: Role::Assistant,
                text: "fixture legacy body",
            },
            Turn {
                role: Role::User,
                text: "new question",
            },
        ];
        let owner = fixture_owner(&reviewed);
        let (challenge, witness) = fixture_preparation(&owner, &reviewed, &turns);
        let (other_challenge, other_witness) = fixture_preparation(&owner, &second_preview, &turns);
        let admitted = actor
            .admit_protocol_model_after_host_approval(reviewed, witness)
            .unwrap();
        assert_eq!(admitted.revision, user.revision + 1);
        assert!(matches!(
            actor.admit_protocol_model_after_host_approval(second_preview, other_witness),
            Err(StoreError::RevisionConflict)
        ));
        let Some(Intent::Launch { key, fence }) = admitted.intent else {
            panic!("missing typed admission");
        };
        let readback = actor.read_protocol_model(key, admitted.revision).unwrap();
        assert_eq!(
            actor
                .read_protocol_model_for_user(scope, user.request_id, admitted.revision)
                .unwrap(),
            Some(readback.clone())
        );
        assert!(matches!(
            actor.read_protocol_model_for_user(scope, user.request_id, user.revision),
            Err(StoreError::RevisionConflict)
        ));
        assert_eq!(readback.model.binding.selection, selection);
        assert_eq!(readback.protocol, protocol);
        assert_eq!(readback.model.run.phase, RunPhase::DispatchUncertain);
        assert!(matches!(
            actor.read_model_for_user(scope, user.request_id, admitted.revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            actor.record_confirmed_model_reply(
                admitted.revision,
                key,
                fence,
                user.request_id,
                &selection,
                "not real evidence"
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            actor.record_model_end(
                admitted.revision,
                key,
                fence,
                user.request_id,
                &selection,
                ModelEndReason::NotAttempted
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            actor.cancel_model_admission(admitted.revision, key),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            actor.preview_prior_protocol_model_unknown(key, admitted.revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        // Same owner, identical bytes, DIFFERENT preparation. It may not
        // falsely close this admitted run as NotAttempted.
        let foreign = owner.cancel_unpolled_preparation(other_challenge).unwrap();
        assert!(matches!(
            actor.terminate_protocol_model(key, fence, foreign),
            Err(StoreError::Unauthorized)
        ));
        let wrong_fence = pixh_core::DispatchFence::from_persisted(fence.get() + 1).unwrap();
        assert!(matches!(
            actor.cancel_protocol_model(admitted.revision, key, wrong_fence),
            Err(StoreError::Core(CoreError::WrongFence))
        ));
        let admitted = actor
            .cancel_protocol_model(admitted.revision, key, fence)
            .unwrap();
        let readback = actor.read_protocol_model(key, admitted.revision).unwrap();
        assert!(readback.model.run.cancel_requested);
        assert!(matches!(
            actor.cancel_protocol_model(admitted.revision, key, fence),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
        // Drop without dispatch or terminal acknowledgement, simulating
        // custody loss. Restart must conservatively recover Unknown.
        drop(challenge);
        drop(owner);
        // No terminal evidence reached the actor: a dropped or joined
        // process must not unlock this unresolved claim.
        assert!(matches!(
            actor.release_protocol_worker_after_join(claim),
            Err(StoreError::Unavailable)
        ));
        assert!(matches!(
            actor.claim_protocol_worker(admitted.revision, active.catalog_revision, active.version),
            Err(StoreError::CapabilitiesDisabled)
        ));
        actor.shutdown().unwrap();

        let root = scratch.0.join("app").join("profile-v1");
        let backup = Connection::open_with_flags(
            root.join(PRE_PROTOCOL_MODEL_BACKUP),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert_eq!(schema_version(&backup).unwrap(), BODY_VERSION);
        assert_eq!(reconstruct(&backup).unwrap().1.revision, user.revision);
        drop(backup);
        let profile = scratch.profile();
        assert!(matches!(
            CatalogActor::open(
                profile,
                HostCapabilities {
                    runtime: false,
                    teams: true
                }
            ),
            Err(StoreError::UnsupportedSchema)
        ));
        let actor = CatalogActor::open_protocol_model_journal(scratch.profile()).unwrap();
        assert_eq!(
            actor.read_protocol_model(key, admitted.revision).unwrap(),
            readback
        );
        assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
        assert!(matches!(
            actor.enable_model_runtime(admitted.revision),
            Err(StoreError::Unavailable)
        ));
        let prior = actor
            .preview_prior_protocol_model_unknown(key, admitted.revision)
            .unwrap();
        let closed = actor
            .close_prior_protocol_model_unknown_after_host_approval(prior)
            .unwrap();
        assert_eq!(closed.intent, None);
        let read = actor.read_protocol_model(key, closed.revision).unwrap();
        assert_eq!(
            read.model.termination,
            Some(ModelEndReason::RemoteOutcomeUnknown)
        );
        assert_eq!(read.model.run.phase, RunPhase::Closed);
        assert!(read.model.run.result_id.is_none());
        actor.shutdown().unwrap();
        let actor = CatalogActor::open_protocol_model_journal(scratch.profile()).unwrap();
        assert_eq!(
            actor.read_protocol_model(key, closed.revision).unwrap(),
            read
        );
        actor.enable_model_runtime(closed.revision).unwrap();
        let snapshot = actor.protocol_provider_snapshot(closed.revision).unwrap();
        assert_eq!(snapshot.profiles[0].version, active.version);
        actor.shutdown().unwrap();
        #[cfg(all(feature = "project-tool-product", feature = "team-execution-product"))]
        crate::unified_read_candidate::assert_fixture(
            scratch.profile(),
            PROTOCOL_MODEL_VERSION,
            &[1, 2, 5, 6, 7, 8, 37, 39, 40],
        );
    }
}
