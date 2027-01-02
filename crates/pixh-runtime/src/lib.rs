//! Native model orchestration. No IPC, boot replay, provider registry mutation,
//! executable process, automatic retry or model invocation in default app.
//! Only a fresh durable admission can produce the single-use ActiveRun.
mod execution_binding;
#[cfg(feature = "native-profile-activation")]
pub mod profile_activation;
#[cfg(feature = "native-project-tool-evidence")]
pub mod project_evidence;
mod request_body;
#[cfg(feature = "native-worker")]
pub mod team_pool;
#[cfg(feature = "native-team-execution-product")]
pub mod team_product;
#[cfg(feature = "native-team-execution-rehearsal")]
pub mod team_rehearsal;
#[cfg(feature = "native-worker")]
pub mod worker;

use pixh_core::{DispatchFence, Intent, RunKey, RunPhase};
use pixh_provider::{
    profile::CredentialStatus,
    registry::{
        Approval, ProfileVersion, ProviderRegistry, RegistryError,
        execution::{ExecutionFailure, PreparedExecution},
    },
    transport::{Cancellation, Delivery, Transport},
};
use pixh_store::{
    CatalogActor, CommitReceipt, Disposition, MAX_TRANSCRIPT_PAGE, ModelBinding, ModelEndReason,
    ModelReadback, ModelSelection, RequestId, StoreError, TranscriptRead, TranscriptScope,
    purge::{self, PurgeSettings},
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

// Text budget before provider's existing bounded actual JSON serializer.
// Refuse rather than silently truncate history or an individual message.
const MAX_CONTEXT_TEXT_BYTES: usize = 1024 * 1024;
const MAX_CONTEXT_ENTRIES: usize = 1024;

#[derive(Debug)]
pub enum RuntimeError {
    Store(StoreError),
    Registry(RegistryError),
    Provider(ExecutionFailure),
    ContextBound,
    BindingMismatch,
    CredentialMissing,
    Inactive,
    GateUnavailable,
    CancellationUnknown,
    ResultNotDurable(StoreError),
    UnconfirmedCompletion,
    /// Actual local terminal outcome committed, never an assistant reply.
    Ended {
        reason: ModelEndReason,
        receipt: CommitReceipt,
        provider: Option<ExecutionFailure>,
    },
    /// Local terminal evidence exists, but durable end was not acknowledged.
    EndNotDurable {
        reason: ModelEndReason,
        error: StoreError,
    },
    /// Actual durable receipt exists; exact readback needs reconciliation.
    CommittedNeedsReadback(CommitReceipt),
}
impl From<StoreError> for RuntimeError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}
impl From<RegistryError> for RuntimeError {
    fn from(error: RegistryError) -> Self {
        Self::Registry(error)
    }
}
impl From<ExecutionFailure> for RuntimeError {
    fn from(error: ExecutionFailure) -> Self {
        Self::Provider(error)
    }
}
impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Store(_)=>"catalog operation refused or unavailable",
            Self::Registry(_)=>"provider identity or revision refused",
            Self::Provider(_)=>"provider execution did not supply confirmed evidence",
            Self::ContextBound=>"context exceeds the admitted bound",
            Self::BindingMismatch=>"exact model binding mismatch",
            Self::CredentialMissing=>"selected provider credential unavailable",
            Self::Inactive=>"model admission is not active",
            Self::GateUnavailable=>"private model admission gate unavailable",
            Self::CancellationUnknown=>"cancellation acknowledgement unknown; reconcile",
            Self::ResultNotDurable(_)=>"reply durability not confirmed; reconcile without resending",
            Self::UnconfirmedCompletion=>"provider completion not admitted to durable transcript; reconcile without resending",
            Self::Ended{..}=>"local model execution ended without a confirmed reply",
            Self::EndNotDurable{..}=>"local model end durability not confirmed; reconcile without resending",
            Self::CommittedNeedsReadback(_)=>"durable reply committed; readback requires reconciliation",
        })
    }
}
impl std::error::Error for RuntimeError {}

/// Native caller attests actual user authorization of exact durable input and
/// provider profile version. Not a credential, renderer token, or serde type.
pub struct ApprovedRun {
    scope: TranscriptScope,
    user_message: RequestId,
    expected_revision: u64,
    context_sha256: [u8; 32],
    profile: ProfileVersion,
    approval: Approval,
}
impl ApprovedRun {
    pub fn confirmed_by_host(
        scope: TranscriptScope,
        user_message: RequestId,
        expected_revision: u64,
        context_sha256: [u8; 32],
        profile: ProfileVersion,
        approval: Approval,
    ) -> Self {
        Self {
            scope,
            user_message,
            expected_revision,
            context_sha256,
            profile,
            approval,
        }
    }
}

#[cfg(feature = "native-worker")]
#[derive(Clone, Copy)]
struct ConsentDraft {
    scope: TranscriptScope,
    user_message: RequestId,
    revision: u64,
    profile: ProfileVersion,
}

/// Borrow the *same* immutable registry, actor and transport for preparation,
/// admission, execution and exact result commit. No cross-restart reconstruction.
pub struct RuntimeOwner<'a> {
    actor: &'a CatalogActor,
    registry: &'a ProviderRegistry,
    transport: &'a Transport,
    purge: Option<PurgeSettings>,
}
fn durable_model_messages(
    actor: &CatalogActor,
    governance: Option<&PurgeSettings>,
    scope: TranscriptScope,
    user_message: RequestId,
    expected_revision: u64,
) -> Result<Vec<Value>, RuntimeError> {
    let mut cursor = 0u64;
    let mut count = 0usize;
    let mut bytes = 0usize;
    let mut messages = Vec::new();
    let mut tail = None;
    loop {
        let page = actor.read_transcript(TranscriptRead {
            scope,
            expected_revision,
            after_revision: cursor,
            limit: MAX_TRANSCRIPT_PAGE,
        })?;
        if page.workspace_id != scope.workspace.get().to_string()
            || page.workspace_epoch != scope.epoch.get().to_string()
            || page.revision != expected_revision
        {
            return Err(RuntimeError::BindingMismatch);
        }
        let mut prior = cursor;
        for entry in page.entries {
            if entry.revision <= prior
                || entry.revision > page.revision
                || !matches!(entry.role, "user" | "assistant")
            {
                return Err(RuntimeError::BindingMismatch);
            }
            prior = entry.revision;
            count = count.checked_add(1).ok_or(RuntimeError::ContextBound)?;
            bytes = bytes
                .checked_add(entry.text.len())
                .ok_or(RuntimeError::ContextBound)?;
            if count > MAX_CONTEXT_ENTRIES || bytes > MAX_CONTEXT_TEXT_BYTES {
                return Err(RuntimeError::ContextBound);
            }
            tail = Some((entry.id, entry.role));
            messages.push(request_body::message(entry.role, entry.text));
        }
        match page.next_after_revision {
            Some(next) if next == prior && next > cursor => cursor = next,
            Some(_) => return Err(RuntimeError::BindingMismatch),
            None => break,
        }
    }
    if tail != Some((user_message.get().to_string(), "user")) {
        return Err(RuntimeError::BindingMismatch);
    }
    if let Some(settings) = governance {
        purge::govern_messages(&mut messages, settings).map_err(|_| RuntimeError::ContextBound)?;
    }
    Ok(messages)
}

impl<'a> RuntimeOwner<'a> {
    pub fn new(
        actor: &'a CatalogActor,
        registry: &'a ProviderRegistry,
        transport: &'a Transport,
    ) -> Self {
        Self {
            actor,
            registry,
            transport,
            purge: None,
        }
    }

    /// Apply the built-in request governance settings to the exact message
    /// list that will be shown to native consent and later dispatched. The
    /// transcript context hash still binds the durable, unmodified history.
    pub fn with_purge(mut self, purge: Option<PurgeSettings>) -> Self {
        self.purge = purge;
        self
    }

    fn messages(
        &self,
        scope: TranscriptScope,
        user_message: RequestId,
        expected_revision: u64,
    ) -> Result<Vec<Value>, RuntimeError> {
        durable_model_messages(
            self.actor,
            self.purge.as_ref(),
            scope,
            user_message,
            expected_revision,
        )
    }

    /// Synchronous native worker entry (never on UI thread). Preparation is
    /// read-only until actual durable admission; no transport before receipt.
    pub fn admit(&self, approved: ApprovedRun) -> Result<ActiveRun<'_>, RuntimeError> {
        let context = self.actor.read_model_context(
            approved.scope,
            approved.user_message,
            approved.expected_revision,
        )?;
        if context.scope != approved.scope
            || context.user_message != approved.user_message
            || context.revision != approved.expected_revision
            || context.sha256 != approved.context_sha256
        {
            return Err(RuntimeError::BindingMismatch);
        }
        let profile = self.registry.summary(approved.profile.id())?;
        if profile.version != approved.profile {
            return Err(RuntimeError::BindingMismatch);
        }
        if profile.credential_status == CredentialStatus::Missing {
            return Err(RuntimeError::CredentialMissing);
        }
        let messages = self.messages(
            approved.scope,
            approved.user_message,
            approved.expected_revision,
        )?;
        let request = request_body::chat(profile.model.as_str(), messages);
        let prepared = self.registry.prepare_execution(
            approved.approval,
            context.sha256,
            profile.model.clone(),
            request,
        )?;
        if prepared.profile_version() != profile.version
            || prepared.model() != &profile.model
            || prepared.context_sha256() != context.sha256
        {
            return Err(RuntimeError::BindingMismatch);
        }
        self.admit_prepared(
            approved.scope,
            approved.user_message,
            approved.expected_revision,
            context.sha256,
            profile.version,
            prepared,
        )
    }

    fn admit_prepared(
        &self,
        scope: TranscriptScope,
        user_message: RequestId,
        expected_revision: u64,
        context_sha256: [u8; 32],
        profile_version: ProfileVersion,
        prepared: PreparedExecution,
    ) -> Result<ActiveRun<'_>, RuntimeError> {
        if prepared.profile_version() != profile_version
            || prepared.context_sha256() != context_sha256
        {
            return Err(RuntimeError::BindingMismatch);
        }
        let selection = ModelSelection {
            profile_id: profile_version.id().get(),
            profile_revision: profile_version.revision(),
            model: prepared.model().as_str().to_owned(),
            context_sha256,
        };
        let receipt =
            self.actor
                .admit_model_run(expected_revision, scope, user_message, selection.clone());
        self.finish_admission(
            receipt,
            scope,
            user_message,
            expected_revision,
            selection,
            prepared,
        )
    }

    // Consumes the same unique, never-polled preparation used for this
    // fresh admission. A missing/unknown receipt is not local no-send
    // authority for any durable run; do not reconstruct it from readback.
    fn finish_admission(
        &self,
        receipt: Result<CommitReceipt, StoreError>,
        scope: TranscriptScope,
        user_message: RequestId,
        expected_revision: u64,
        selection: ModelSelection,
        prepared: PreparedExecution,
    ) -> Result<ActiveRun<'_>, RuntimeError> {
        let receipt = receipt?;
        let Some(Intent::Launch { key, fence }) = receipt.intent else {
            return Err(RuntimeError::BindingMismatch);
        };
        if receipt.disposition != Disposition::Committed
            || key.workspace != scope.workspace
            || key.epoch != scope.epoch
            || expected_revision.checked_add(1) != Some(receipt.revision)
        {
            return Err(RuntimeError::BindingMismatch);
        }
        let binding = ModelBinding {
            key,
            user_message,
            authorized_revision: expected_revision,
            selection,
        };
        if self
            .binding_at(&binding, receipt.revision)
            .and_then(|status| require_live(&status, fence))
            .is_err()
        {
            // Only this positively acknowledged fresh Launch receipt and
            // the original unpolled preparation prove local NotAttempted.
            // A concurrent global CAS (including a real cancel latch) may
            // invalidate the original read. end_once re-establishes the
            // exact binding/fence at the current revision or fails closed;
            // no provider poll, admission retry or reconstructible owner.
            return Err(self.end_once(&binding, fence, ModelEndReason::NotAttempted, None));
        }
        let request_sha256 = prepared.request_sha256();
        Ok(ActiveRun {
            owner: self,
            prepared,
            binding,
            fence,
            request_sha256,
            admission_revision: receipt.revision,
            gate: Arc::new(Mutex::new(Gate::Ready)),
            cancellation: Cancellation::new(),
        })
    }

    /// Only the worker calls this before showing an actual native consent
    /// prompt. The selected durable workspace and exact pinned revision are
    /// checked again on confirmation, independently of the renderer.
    #[cfg(feature = "native-worker")]
    fn selected_context(
        &self,
        scope: TranscriptScope,
        user_message: RequestId,
        revision: u64,
    ) -> Result<[u8; 32], RuntimeError> {
        let snapshot = self.actor.snapshot()?;
        let workspace = scope.workspace.get().to_string();
        let epoch = scope.epoch.get().to_string();
        if !snapshot.capabilities.runtime
            || snapshot.revision != revision
            || snapshot.selected_workspace_id.as_deref() != Some(&workspace)
            || !snapshot
                .workspaces
                .iter()
                .any(|row| row.id == workspace && row.workspace_epoch == epoch)
        {
            return Err(RuntimeError::BindingMismatch);
        }
        let context = self
            .actor
            .read_model_context(scope, user_message, revision)?;
        if context.scope != scope
            || context.user_message != user_message
            || context.revision != revision
        {
            return Err(RuntimeError::BindingMismatch);
        }
        Ok(context.sha256)
    }

    #[cfg(feature = "native-worker")]
    fn prepare_consent(
        &self,
        draft: ConsentDraft,
    ) -> Result<
        (
            [u8; 32],
            pixh_provider::registry::execution::DispatchConsentChallenge,
        ),
        RuntimeError,
    > {
        let ConsentDraft {
            scope,
            user_message,
            revision,
            profile: version,
        } = draft;
        let context_sha256 = self.selected_context(scope, user_message, revision)?;
        let profile = self.registry.summary(version.id())?;
        if profile.version != version {
            return Err(RuntimeError::BindingMismatch);
        }
        if profile.credential_status == CredentialStatus::Missing {
            return Err(RuntimeError::CredentialMissing);
        }
        let messages = self.messages(scope, user_message, revision)?;
        let request = request_body::chat(profile.model.as_str(), messages);
        let challenge = self.registry.dispatch_consent_challenge(
            version,
            context_sha256,
            profile.model,
            request,
        )?;
        Ok((context_sha256, challenge))
    }

    #[cfg(feature = "native-worker")]
    fn admit_consent(
        &self,
        draft: ConsentDraft,
        context_sha256: [u8; 32],
        request_sha256: [u8; 32],
        challenge: pixh_provider::registry::execution::DispatchConsentChallenge,
        deadline: tokio::time::Instant,
    ) -> Result<ActiveRun<'_>, RuntimeError> {
        let ConsentDraft {
            scope,
            user_message,
            revision,
            profile: version,
        } = draft;
        if self.selected_context(scope, user_message, revision)? != context_sha256 {
            return Err(RuntimeError::BindingMismatch);
        }
        // Same registry instance checks the exact challenge again. This
        // private path never accepts independently constructed PreparedExecution.
        let prepared = self.registry.confirm_dispatch_by_host(challenge)?;
        if prepared.request_sha256() != request_sha256 || tokio::time::Instant::now() >= deadline {
            return Err(RuntimeError::BindingMismatch);
        }
        self.admit_prepared(
            scope,
            user_message,
            revision,
            context_sha256,
            version,
            prepared,
        )
    }

    fn binding_at(
        &self,
        binding: &ModelBinding,
        revision: u64,
    ) -> Result<ModelReadback, RuntimeError> {
        let key = binding.key;
        let scope = TranscriptScope {
            workspace: key.workspace,
            epoch: key.epoch,
        };
        let status = self
            .actor
            .read_model_for_user(scope, binding.user_message, revision)?
            .ok_or(RuntimeError::BindingMismatch)?;
        if status.revision != revision || status.binding != *binding || status.run.key != key {
            return Err(RuntimeError::BindingMismatch);
        }
        Ok(status)
    }
    fn current(&self, binding: &ModelBinding) -> Result<ModelReadback, RuntimeError> {
        let snapshot = self.actor.snapshot()?;
        self.binding_at(binding, snapshot.revision)
    }

    /// Only called by the consumed local owner after real before-send
    /// refusal or returned provider future; never by restart/readback.
    fn end_once(
        &self,
        binding: &ModelBinding,
        fence: DispatchFence,
        reason: ModelEndReason,
        provider: Option<ExecutionFailure>,
    ) -> RuntimeError {
        let status = match self.current(binding) {
            Ok(status) => status,
            Err(RuntimeError::Store(error)) => {
                return RuntimeError::EndNotDurable { reason, error };
            }
            Err(_) => return RuntimeError::UnconfirmedCompletion,
        };
        if status.run.fence != Some(fence) || status.run.phase != RunPhase::DispatchUncertain {
            return RuntimeError::UnconfirmedCompletion;
        }
        let receipt = match self.actor.record_model_end(
            status.revision,
            binding.key,
            fence,
            binding.user_message,
            &binding.selection,
            reason,
        ) {
            Ok(receipt) => receipt,
            Err(error) => return RuntimeError::EndNotDurable { reason, error },
        };
        if receipt.disposition != Disposition::Committed || receipt.intent.is_some() {
            return RuntimeError::CommittedNeedsReadback(receipt);
        }
        match self.binding_at(binding, receipt.revision) {
            Ok(final_state)
                if final_state.run.phase == RunPhase::Closed
                    && final_state.run.fence == Some(fence)
                    && final_state.run.result_id.is_none()
                    && final_state.termination == Some(reason) =>
            {
                RuntimeError::Ended {
                    reason,
                    receipt,
                    provider,
                }
            }
            _ => RuntimeError::CommittedNeedsReadback(receipt),
        }
    }
}

fn require_live(status: &ModelReadback, fence: DispatchFence) -> Result<(), RuntimeError> {
    if status.run.fence != Some(fence) {
        return Err(RuntimeError::BindingMismatch);
    }
    if status.run.phase != RunPhase::DispatchUncertain || status.run.cancel_requested {
        return Err(RuntimeError::Inactive);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Ready,
    Started,
    Cancelled,
    Finished,
}

/// Owns the single-use provider preparation. No Clone/Serialize/constructor
/// from a durable readback. Dropping it cannot launch or fabricate outcome.
pub struct ActiveRun<'a> {
    owner: &'a RuntimeOwner<'a>,
    prepared: PreparedExecution,
    binding: ModelBinding,
    fence: DispatchFence,
    request_sha256: [u8; 32],
    admission_revision: u64,
    gate: Arc<Mutex<Gate>>,
    cancellation: Cancellation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunCompletion {
    pub key: RunKey,
    pub user_message: RequestId,
    pub receipt: CommitReceipt,
}
impl<'a> ActiveRun<'a> {
    pub fn key(&self) -> RunKey {
        self.binding.key
    }
    pub fn admission_revision(&self) -> u64 {
        self.admission_revision
    }
    pub fn cancel_handle(&self) -> CancelHandle<'a> {
        CancelHandle {
            actor: self.owner.actor,
            key: self.binding.key,
            gate: self.gate.clone(),
            cancellation: self.cancellation.clone(),
        }
    }

    // Only the native worker can use this consuming path if its actual
    // admission acknowledgement receiver disappeared before first poll.
    // No ActiveRun can be reconstructed from durable readback.
    #[cfg(feature = "native-worker")]
    fn abandon_before_dispatch(self) -> RuntimeError {
        let Self {
            owner,
            binding,
            fence,
            gate,
            ..
        } = self;
        let Ok(mut state) = gate.lock() else {
            return RuntimeError::GateUnavailable;
        };
        if !matches!(*state, Gate::Ready | Gate::Cancelled) {
            return RuntimeError::Inactive;
        }
        let ended = owner.end_once(&binding, fence, ModelEndReason::NotAttempted, None);
        if matches!(
            &ended,
            RuntimeError::Ended { .. } | RuntimeError::CommittedNeedsReadback(_)
        ) {
            *state = Gate::Finished;
        }
        ended
    }

    /// Consumes the admitted request exactly once. The runtime owner must
    /// run this on its own worker, not a UI thread. No implicit retry.
    pub async fn execute(self) -> Result<RunCompletion, RuntimeError> {
        self.execute_observed(|_| {}).await
    }
    async fn execute_observed(
        self,
        observe: impl FnMut(&str),
    ) -> Result<RunCompletion, RuntimeError> {
        let Self {
            owner,
            prepared,
            binding,
            fence,
            request_sha256,
            gate,
            cancellation,
            ..
        } = self;
        {
            // Start vs cancellation linearizes here; no lock across await.
            let mut state = gate.lock().map_err(|_| RuntimeError::GateUnavailable)?;
            if *state == Gate::Cancelled || cancellation.is_cancelled() {
                let ended = owner.end_once(&binding, fence, ModelEndReason::NotAttempted, None);
                if matches!(
                    &ended,
                    RuntimeError::Ended { .. } | RuntimeError::CommittedNeedsReadback(_)
                ) {
                    *state = Gate::Finished;
                }
                return Err(ended);
            }
            if *state != Gate::Ready {
                return Err(RuntimeError::Inactive);
            }
            let status = owner.current(&binding)?;
            // A different trusted actor may have durably latched cancel
            // without possessing this owner's local signal. Exact Ready
            // ownership proves no provider poll happened, so settle only
            // this positively known NotAttempted fact. No stale/foreign
            // read or unknown acknowledgement is treated as proof.
            if status.run.fence == Some(fence)
                && status.run.phase == RunPhase::DispatchUncertain
                && status.run.cancel_requested
            {
                let ended = owner.end_once(&binding, fence, ModelEndReason::NotAttempted, None);
                if matches!(
                    &ended,
                    RuntimeError::Ended { .. } | RuntimeError::CommittedNeedsReadback(_)
                ) {
                    *state = Gate::Finished;
                }
                return Err(ended);
            }
            require_live(&status, fence)?;
            *state = Gate::Started;
        }
        let evidence = match owner
            .registry
            .execute_observed(prepared, owner.transport, &cancellation, observe)
            .await
        {
            Ok(evidence) => evidence,
            Err(error) => {
                // The local provider future returned. Distinguish positive
                // NotAttempted from conservative remote-effect uncertainty.
                let reason = match error.delivery {
                    Delivery::NotAttempted => ModelEndReason::NotAttempted,
                    Delivery::MayHaveReachedProvider => ModelEndReason::RemoteOutcomeUnknown,
                };
                let mut state = gate.lock().map_err(|_| RuntimeError::GateUnavailable)?;
                let ended = owner.end_once(&binding, fence, reason, Some(error));
                if matches!(
                    &ended,
                    RuntimeError::Ended { .. } | RuntimeError::CommittedNeedsReadback(_)
                ) {
                    *state = Gate::Finished;
                }
                return Err(ended);
            }
        };
        if !execution_binding::matches_completion(
            owner.registry,
            &binding.selection,
            request_sha256,
            &evidence,
        ) {
            let mut state = gate.lock().map_err(|_| RuntimeError::GateUnavailable)?;
            let ended = owner.end_once(&binding, fence, ModelEndReason::RemoteOutcomeUnknown, None);
            if matches!(
                &ended,
                RuntimeError::Ended { .. } | RuntimeError::CommittedNeedsReadback(_)
            ) {
                *state = Gate::Finished;
            }
            return Err(ended);
        }
        // Completion vs cancellation linearizes at the actor's durable CAS.
        // Local gate serializes this owner's signal; store independently
        // checks cancellation and fence against any other trusted caller.
        let mut state = gate.lock().map_err(|_| RuntimeError::GateUnavailable)?;
        if *state != Gate::Started || cancellation.is_cancelled() {
            let ended = owner.end_once(&binding, fence, ModelEndReason::RemoteOutcomeUnknown, None);
            if matches!(
                &ended,
                RuntimeError::Ended { .. } | RuntimeError::CommittedNeedsReadback(_)
            ) {
                *state = Gate::Finished;
            }
            return Err(ended);
        }
        let status = owner.current(&binding).map_err(|error| match error {
            RuntimeError::Store(store) => RuntimeError::ResultNotDurable(store),
            _ => RuntimeError::UnconfirmedCompletion,
        })?;
        if require_live(&status, fence).is_err() {
            let ended = owner.end_once(&binding, fence, ModelEndReason::RemoteOutcomeUnknown, None);
            if matches!(
                &ended,
                RuntimeError::Ended { .. } | RuntimeError::CommittedNeedsReadback(_)
            ) {
                *state = Gate::Finished;
            }
            return Err(ended);
        }
        let body = evidence.into_body();
        let receipt = owner
            .actor
            .record_confirmed_model_reply(
                status.revision,
                binding.key,
                fence,
                binding.user_message,
                &binding.selection,
                &body,
            )
            .map_err(RuntimeError::ResultNotDurable)?;
        if receipt.disposition != Disposition::Committed || receipt.intent.is_some() {
            return Err(RuntimeError::CommittedNeedsReadback(receipt));
        }
        *state = Gate::Finished;
        let final_state = owner
            .binding_at(&binding, receipt.revision)
            .map_err(|_| RuntimeError::CommittedNeedsReadback(receipt))?;
        if final_state.run.phase != RunPhase::Closed
            || final_state.run.fence != Some(fence)
            || final_state.run.result_id.map(|id| id.get()) != Some(receipt.request_id.get())
        {
            return Err(RuntimeError::CommittedNeedsReadback(receipt));
        }
        Ok(RunCompletion {
            key: binding.key,
            user_message: binding.user_message,
            receipt,
        })
    }
}

/// A run-local cancellation handle. No public raw Cancellation signal. It
/// cannot create another launch or target another run.
pub struct CancelHandle<'a> {
    actor: &'a CatalogActor,
    key: RunKey,
    gate: Arc<Mutex<Gate>>,
    cancellation: Cancellation,
}
impl CancelHandle<'_> {
    /// Worker shutdown safety only, never the public cancel operation. Try
    /// durable latch first in native worker; if it is unavailable/refused
    /// we still stop local transport or prevent first poll. No cancellation
    /// receipt or remote no-effect claim is fabricated; actual terminal
    /// evidence may be recorded by the consumed owner if store is available.
    #[cfg(feature = "native-worker")]
    fn halt_local_for_shutdown(&self) {
        if let Ok(mut state) = self.gate.lock() {
            if *state != Gate::Finished {
                *state = Gate::Cancelled;
                self.cancellation.cancel();
            }
        } else {
            self.cancellation.cancel();
        }
    }

    pub fn cancel(&self, expected_revision: u64) -> Result<CommitReceipt, RuntimeError> {
        let mut state = self
            .gate
            .lock()
            .map_err(|_| RuntimeError::GateUnavailable)?;
        if matches!(*state, Gate::Finished | Gate::Cancelled) {
            return Err(RuntimeError::Inactive);
        }
        match self
            .actor
            .cancel_model_admission(expected_revision, self.key)
        {
            Ok(receipt) if receipt.intent.is_none() => {
                *state = Gate::Cancelled;
                self.cancellation.cancel();
                Ok(receipt)
            }
            Ok(_) => {
                // Unexpected acknowledgement: stop local transport, but do
                // not claim that the durable cancellation was verified.
                *state = Gate::Cancelled;
                self.cancellation.cancel();
                Err(RuntimeError::CancellationUnknown)
            }
            Err(StoreError::OutcomeUnknown) => {
                *state = Gate::Cancelled;
                self.cancellation.cancel();
                Err(RuntimeError::CancellationUnknown)
            }
            Err(error) => Err(RuntimeError::Store(error)),
        }
    }
}
