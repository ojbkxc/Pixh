//! Trusted native owner phase bridge for the real, single C5 worker.
//! The registry, grant and actor remain owned for the entire operation.
//! The renderer never receives a challenge, decision responder or ACK.
use super::{product_continuation::*, *};
use crate::worker::WorkerError;
use pixh_project::{CurrentWorkspace, ProjectGrantUse};
use pixh_provider::{
    profile::CredentialStatus,
    registry::project_evidence::product_wire::ProductContinuationCandidate,
};
use pixh_store::{
    ProjectContinuationTerminalReceipt, ProjectDisclosureProductDecision,
    ProjectDisclosureProductReview, ProjectDisclosureProductStep, ProjectLocalProductChallenge,
    ProjectLocalProductDecision, ProjectLocalProductDecisionOutcome, ProjectProductStage,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc as sync,
};

const NATIVE_WAIT: Duration = Duration::from_secs(80);
const CANCEL_POLL: Duration = Duration::from_millis(25);

pub struct NativeProjectInitialDisplay {
    pub scope: Scope,
    pub task: TaskId,
    pub revision: u64,
    pub profile: ProfileVersion,
    pub model: String,
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub context_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
    pub message_count: usize,
    pub content_bytes: usize,
    pub credential_status: CredentialStatus,
    pub transport: ProfileSetupTransport,
}

enum InitialDecision {
    Approve,
    Deny,
}

pub struct NativeProjectInitialPrompt {
    display: NativeProjectInitialDisplay,
    response: oneshot::Sender<InitialDecision>,
}
impl NativeProjectInitialPrompt {
    pub fn display(&self) -> &NativeProjectInitialDisplay {
        &self.display
    }
    pub fn approve_by_native(self) -> Result<(), WorkerError> {
        self.response
            .send(InitialDecision::Approve)
            .map_err(|_| WorkerError::ConsentInactive)
    }
    pub fn deny_by_native(self) -> Result<(), WorkerError> {
        self.response
            .send(InitialDecision::Deny)
            .map_err(|_| WorkerError::ConsentInactive)
    }
}

pub struct NativeProjectLocalPrompt {
    challenge: ProjectLocalProductChallenge,
    response: oneshot::Sender<ProjectLocalProductDecision>,
}
impl NativeProjectLocalPrompt {
    pub fn challenge(&self) -> &ProjectLocalProductChallenge {
        &self.challenge
    }
    pub fn approve_by_native(self) -> Result<(), WorkerError> {
        self.response
            .send(self.challenge.approve_by_native())
            .map_err(|_| WorkerError::ConsentInactive)
    }
    pub fn deny_by_native(self) -> Result<(), WorkerError> {
        self.response
            .send(self.challenge.deny_by_native())
            .map_err(|_| WorkerError::ConsentInactive)
    }
}
pub struct NativeProjectDisclosurePrompt {
    review: ProjectDisclosureProductReview,
    response: oneshot::Sender<ProjectDisclosureProductDecision>,
}
impl NativeProjectDisclosurePrompt {
    pub fn review(&self) -> &ProjectDisclosureProductReview {
        &self.review
    }
    pub fn approve_by_native(self) -> Result<(), WorkerError> {
        self.response
            .send(self.review.approve_by_host())
            .map_err(|_| WorkerError::ConsentInactive)
    }
    pub fn deny_by_native(self) -> Result<(), WorkerError> {
        self.response
            .send(self.review.deny_by_host())
            .map_err(|_| WorkerError::ConsentInactive)
    }
}

pub struct NativeProjectDispatchReceipt(ProductDispatchAck);
impl NativeProjectDispatchReceipt {
    pub fn key(&self) -> RunKey {
        self.0.key()
    }
    pub fn fence(&self) -> DispatchFence {
        self.0.fence()
    }
    pub fn revision(&self) -> u64 {
        self.0.revision()
    }
    /// Acknowledge only after the actual trusted native owner has accepted
    /// this exact durable readback. This is NOT the native consent itself.
    pub fn acknowledge_by_native(self) -> Result<(), WorkerError> {
        self.0
            .acknowledge()
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
}
pub enum NativeProjectPhase {
    InitialConsent(Box<NativeProjectInitialPrompt>),
    InitialAdmission(NativeProjectDispatchReceipt),
    LocalConsent(Box<NativeProjectLocalPrompt>),
    DisclosureConsent(Box<NativeProjectDisclosurePrompt>),
    ContinuationAdmission(NativeProjectDispatchReceipt),
}
pub enum NativeProjectOutcome {
    DeniedBeforeAdmission,
    CancelledBeforeAdmission,
    ClosedUnknown { key: RunKey, revision: u64 },
    Terminal(ProjectContinuationTerminalReceipt),
}

/// Native-only operation control, no serialization or renderer approval.
/// Drop cancels the exact original request. Closing the receiver never
/// acknowledges a phase or automatically dispatches either POST.
pub struct NativeProjectOperation {
    phases: sync::Receiver<NativeProjectPhase>,
    completion: sync::Receiver<Result<NativeProjectOutcome, WorkerError>>,
    cancel: Cancellation,
    explicit_cancel: Arc<AtomicBool>,
}
impl NativeProjectOperation {
    pub fn next_phase(&self, timeout: Duration) -> Result<Option<NativeProjectPhase>, WorkerError> {
        match self.phases.recv_timeout(timeout) {
            Ok(phase) => Ok(Some(phase)),
            Err(sync::RecvTimeoutError::Disconnected) => Ok(None),
            Err(sync::RecvTimeoutError::Timeout) => Err(WorkerError::OutcomeUnknown),
        }
    }
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
    pub fn cancellation_handle(&self) -> NativeProjectCancellation {
        NativeProjectCancellation {
            cancel: self.cancel.clone(),
            explicit_cancel: self.explicit_cancel.clone(),
        }
    }
    pub fn explicit_cancel_requested(&self) -> bool {
        self.explicit_cancel.load(Ordering::Acquire)
    }
    pub fn wait(self, timeout: Duration) -> Result<NativeProjectOutcome, WorkerError> {
        self.wait_completion(timeout)?
    }
    /// Distinguish an actual delivered worker outcome (including failure)
    /// from loss/timeout of the completion channel. Only delivery proves
    /// this local operation released its lease and finished.
    pub fn wait_completion(
        &self,
        timeout: Duration,
    ) -> Result<Result<NativeProjectOutcome, WorkerError>, WorkerError> {
        self.completion
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
}
/// Native session can retain a cancellation-only handle during blocking
/// OS review. No grant, credential, approval or receipt; never claims undo.
#[derive(Clone)]
pub struct NativeProjectCancellation {
    cancel: Cancellation,
    explicit_cancel: Arc<AtomicBool>,
}
impl NativeProjectCancellation {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
    /// Only the exact authenticated, user-requested native cancellation
    /// IPC may set this distinct marker. Shutdown/revocation do not.
    pub fn request_by_native(&self) {
        self.explicit_cancel.store(true, Ordering::Release);
        self.cancel.cancel();
    }
}
impl Drop for NativeProjectOperation {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(crate) struct ProductOperationStart {
    scope: Scope,
    task: TaskId,
    expected: u64,
    grant: ProjectGrantUse,
    phases: sync::SyncSender<NativeProjectPhase>,
    completion: sync::SyncSender<Result<NativeProjectOutcome, WorkerError>>,
    cancel: Cancellation,
    explicit_cancel: Arc<AtomicBool>,
}
impl ProductOperationStart {
    pub(crate) fn new(
        scope: Scope,
        task: TaskId,
        expected: u64,
        grant: ProjectGrantUse,
    ) -> (Self, NativeProjectOperation) {
        let (phases, phase_rx) = sync::sync_channel(1);
        let (completion, completion_rx) = sync::sync_channel(1);
        let cancel = Cancellation::new();
        let explicit_cancel = Arc::new(AtomicBool::new(false));
        (
            Self {
                scope,
                task,
                expected,
                grant,
                phases,
                completion,
                cancel: cancel.clone(),
                explicit_cancel: explicit_cancel.clone(),
            },
            NativeProjectOperation {
                phases: phase_rx,
                completion: completion_rx,
                cancel,
                explicit_cancel,
            },
        )
    }

    pub(crate) fn cancellation(&self) -> Cancellation {
        self.cancel.clone()
    }

    pub(crate) async fn execute(
        self,
        actor: &CatalogActor,
        registry: &ProviderRegistry,
        authority: &ProjectProviderAuthority,
        transport: &Transport,
        stop: &mut watch::Receiver<bool>,
    ) {
        let mut admission_attempted = false;
        let mut outcome = self
            .run(
                actor,
                registry,
                authority,
                transport,
                stop,
                &mut admission_attempted,
            )
            .await;
        if admission_attempted && outcome.is_err() {
            outcome = Err(WorkerError::OutcomeUnknown);
        } else if !admission_attempted
            && outcome.is_err()
            && self.explicit_cancel.load(Ordering::Acquire)
            && self.cancel.is_cancelled()
            && matches!(
                actor.project_product_task_status(self.scope, self.task, self.expected),
                Ok(None)
            )
        {
            // No arm was even attempted, and the same actor's exact
            // current task link is absent. This is not inferred from
            // a missing receipt or treated as user denial.
            outcome = Ok(NativeProjectOutcome::CancelledBeforeAdmission);
        }
        // Release the actual unique grant and phase sender BEFORE emitting
        // completion. Receipt delivery therefore proves local quiescence,
        // including a failed or remote-unknown operation.
        let Self {
            grant,
            phases,
            completion,
            ..
        } = self;
        drop(grant);
        drop(phases);
        let _ = completion.try_send(outcome);
    }

    fn emit(&self, phase: NativeProjectPhase) -> Result<(), WorkerError> {
        self.phases
            .try_send(phase)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
    fn current(&self, revision: u64) -> CurrentWorkspace {
        CurrentWorkspace {
            workspace_id: self.scope.workspace.get(),
            workspace_epoch: self.scope.epoch.get(),
            revision,
        }
    }
    fn live(&self, stop: &watch::Receiver<bool>) -> Result<(), WorkerError> {
        if stopping(stop) || self.cancel.is_cancelled() || self.grant.require_live().is_err() {
            self.cancel.cancel();
            Err(WorkerError::OutcomeUnknown)
        } else {
            Ok(())
        }
    }
    async fn wait_cancel(&self) {
        loop {
            if self.cancel.is_cancelled() || self.grant.is_revoked() {
                self.cancel.cancel();
                return;
            }
            tokio::time::sleep(CANCEL_POLL).await;
        }
    }
    async fn review<T>(
        &self,
        mut response: oneshot::Receiver<T>,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<T, WorkerError> {
        self.live(stop)?;
        let deadline = Instant::now() + NATIVE_WAIT;
        let value = tokio::select! {
            biased;
            _=stop.changed()=> return Err(WorkerError::Closed),
            _=self.wait_cancel()=> return Err(WorkerError::OutcomeUnknown),
            _=tokio::time::sleep_until(deadline)=> return Err(WorkerError::ConsentInactive),
            value=&mut response=>value.map_err(|_| WorkerError::ConsentInactive)?,
        };
        self.live(stop)?;
        if Instant::now() >= deadline {
            return Err(WorkerError::ConsentInactive);
        }
        Ok(value)
    }

    fn closed_unknown(
        &self,
        actor: &CatalogActor,
        key: RunKey,
        revision: u64,
    ) -> Result<NativeProjectOutcome, WorkerError> {
        let status = actor
            .project_product_status(key, revision)
            .map_err(WorkerError::Store)?;
        if status.stage != ProjectProductStage::ClosedUnknown || status.result_id.is_some() {
            return Err(WorkerError::OutcomeUnknown);
        }
        Ok(NativeProjectOutcome::ClosedUnknown { key, revision })
    }

    async fn run(
        &self,
        actor: &CatalogActor,
        registry: &ProviderRegistry,
        authority: &ProjectProviderAuthority,
        transport: &Transport,
        stop: &mut watch::Receiver<bool>,
        admission_attempted: &mut bool,
    ) -> Result<NativeProjectOutcome, WorkerError> {
        let cancel = self.cancel.clone();
        self.grant
            .register_revocation_cancel(move || cancel.cancel())
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.live(stop)?;
        self.grant
            .observe(self.current(self.expected))
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        let context = actor
            .project_product_context(self.scope, self.task, self.expected)
            .map_err(WorkerError::Store)?;
        let (metadata, profile, model) =
            current_product_provider(actor, registry, authority).map_err(WorkerError::Runtime)?;
        let configured = actor
            .team_member_profiles(self.scope, self.expected)
            .map_err(WorkerError::Store)?
            .into_iter()
            .find(|row| row.member == context.task.member)
            .ok_or(WorkerError::RuntimeDisabled)?;
        if configured.member_revision != context.task.member_revision
            || configured.profile != authority.version
            || configured.provider_catalog_revision != authority.catalog_revision
            || configured.model != model.as_str()
        {
            return Err(WorkerError::RuntimeDisabled);
        }
        let initial = || {
            InitialProjectRequest::prepare(
                json!({"model":model.as_str(),"stream":true,"n":1,
            "messages":[{"role":"user","content":context.text}]}),
                context.digest,
            )
            .map_err(|_| WorkerError::OutcomeUnknown)
        };
        let challenge = registry
            .initial_project_tool_challenge(profile, model.clone(), initial()?)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        let view = registry
            .initial_project_tool_view(&challenge)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        let display = NativeProjectInitialDisplay {
            scope: self.scope,
            task: self.task,
            revision: self.expected,
            profile,
            model: view.model().as_str().to_owned(),
            scheme: view.scheme().to_owned(),
            host: view.host().to_owned(),
            port: view.port(),
            path: view.path().to_owned(),
            context_sha256: view.context_sha256(),
            request_sha256: view.request_sha256(),
            message_count: view.message_count(),
            content_bytes: view.content_bytes(),
            credential_status: view.credential_status(),
            transport: authority.transport,
        };
        let (response, decision) = oneshot::channel();
        self.emit(NativeProjectPhase::InitialConsent(Box::new(
            NativeProjectInitialPrompt { display, response },
        )))?;
        match self.review(decision, stop).await? {
            InitialDecision::Deny => return Ok(NativeProjectOutcome::DeniedBeforeAdmission),
            InitialDecision::Approve => {}
        }
        let latest = actor
            .project_product_context(self.scope, self.task, self.expected)
            .map_err(WorkerError::Store)?;
        if latest.task != context.task
            || latest.text != context.text
            || latest.digest != context.digest
        {
            return Err(WorkerError::ConsentInactive);
        }
        let prepared = registry
            .confirm_initial_project_tool_by_host(challenge)
            .map_err(|_| WorkerError::ConsentInactive)?;
        let required = provider_requirement(&metadata, profile, &model, authority.transport)
            .map_err(WorkerError::Runtime)?;
        let binding = prepared.binding();
        let verified = registry
            .verify_native_project_initial_preparation(
                &authority.provider,
                &required,
                prepared,
                initial()?,
                binding,
            )
            .map_err(|_| WorkerError::ConsentInactive)?;
        self.live(stop)?;
        let observed = self
            .grant
            .observe(self.current(self.expected))
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        *admission_attempted = true;
        let arm = actor
            .arm_project_initial_product(self.scope, self.task, self.expected, &observed, verified)
            .map_err(WorkerError::Store)?;
        let key = arm.key();
        let revision = arm.armed_revision();
        let observed = self
            .grant
            .observe(self.current(revision))
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.live(stop)?;
        let consumed = actor
            .consume_project_initial_product_arm(&observed, arm)
            .map_err(WorkerError::Store)?;
        let (awaiting, ack) = AwaitingProductInitial::new(consumed);
        let _ = self.emit(NativeProjectPhase::InitialAdmission(
            NativeProjectDispatchReceipt(ack),
        ));
        let acknowledged = awaiting
            .wait(stop)
            .await
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.live(stop)?;
        let ready = acknowledged
            .verify_current(actor, registry, authority, &observed, stop)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        let initial_result = {
            let execution = ready.execute(transport, &self.cancel, stop);
            tokio::pin!(execution);
            tokio::select! {
                biased;
                _=self.wait_cancel()=>execution.await,
                result=&mut execution=>result,
            }
            .map_err(|_| WorkerError::OutcomeUnknown)?
        };
        let evidence = initial_result
            .evidence
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.live(stop)?;
        let challenge = actor
            .request_project_local_product(&observed, initial_result.ticket, evidence)
            .map_err(WorkerError::Store)?;
        let local_revision = challenge.revision();
        let (response, decision) = oneshot::channel();
        self.emit(NativeProjectPhase::LocalConsent(Box::new(
            NativeProjectLocalPrompt {
                challenge,
                response,
            },
        )))?;
        let decision = self.review(decision, stop).await?;
        self.live(stop)?;
        let observed = self
            .grant
            .observe(self.current(local_revision))
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        let arm = match actor
            .decide_project_local_product(&observed, decision)
            .map_err(WorkerError::Store)?
        {
            ProjectLocalProductDecisionOutcome::Denied { key, revision } => {
                return self.closed_unknown(actor, key, revision);
            }
            ProjectLocalProductDecisionOutcome::Admitted(arm) => arm,
        };
        let selected = self.current(arm.revision());
        let (grant, access) = self
            .grant
            .grant_and_access(selected)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.live(stop)?;
        let result = actor
            .execute_project_local_product_once(grant, selected, access, *arm, &self.cancel)
            .map_err(WorkerError::Store)?;
        self.live(stop)?;
        let result = actor
            .record_project_local_result_product(grant, selected, access, result)
            .map_err(WorkerError::Store)?;
        let result_revision = result.revision();
        let (ticket, evidence, body, digests) = result.into_continuation_input();
        let (metadata, profile, model) =
            current_product_provider(actor, registry, authority).map_err(WorkerError::Runtime)?;
        let required = provider_requirement(&metadata, profile, &model, authority.transport)
            .map_err(WorkerError::Runtime)?;
        let candidate = ProductContinuationCandidate::derive(
            registry,
            &authority.provider,
            &required,
            evidence,
            &body,
            digests,
        )
        .map_err(|_| WorkerError::OutcomeUnknown)?;
        let selected = self.current(result_revision);
        let (grant, access) = self
            .grant
            .grant_and_access(selected)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.live(stop)?;
        let review = actor
            .preview_project_disclosure_product(grant, selected, access, ticket, candidate)
            .map_err(WorkerError::Store)?;
        let (response, decision) = oneshot::channel();
        self.emit(NativeProjectPhase::DisclosureConsent(Box::new(
            NativeProjectDisclosurePrompt { review, response },
        )))?;
        let decision = self.review(decision, stop).await?;
        let (grant, access) = self
            .grant
            .grant_and_access(selected)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.live(stop)?;
        let arm = match actor
            .decide_project_disclosure_product(grant, selected, access, decision)
            .map_err(WorkerError::Store)?
        {
            ProjectDisclosureProductStep::Denied(denied) => {
                return self.closed_unknown(actor, denied.key, denied.revision);
            }
            ProjectDisclosureProductStep::Armed(arm) => arm,
        };
        let selected = self.current(arm.revision());
        let (grant, access) = self
            .grant
            .grant_and_access(selected)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        self.live(stop)?;
        let consumed = actor
            .consume_project_disclosure_product(grant, selected, access, *arm)
            .map_err(WorkerError::Store)?;
        let (awaiting, ack) = AwaitingProductDisclosure::new(consumed);
        let _ = self.emit(NativeProjectPhase::ContinuationAdmission(
            NativeProjectDispatchReceipt(ack),
        ));
        let acknowledged = match awaiting.wait(stop).await {
            Ok(acknowledged) => acknowledged,
            Err((refused, _)) => {
                return refused
                    .settle_unpolled(actor)
                    .map(NativeProjectOutcome::Terminal)
                    .map_err(WorkerError::Runtime);
            }
        };
        // Cancel before first continuation poll; exact refused candidate
        // must settle through its existing one-shot unpolled path.
        if self.live(stop).is_err() {
            self.cancel.cancel();
        }
        let current = CurrentDisclosure {
            actor,
            registry,
            authority,
            grant,
            selected,
            access,
        };
        let ready = match acknowledged.verify_current(current, stop) {
            Ok(ready) => ready,
            Err((refused, _)) => {
                return refused
                    .settle_unpolled(actor)
                    .map(NativeProjectOutcome::Terminal)
                    .map_err(WorkerError::Runtime);
            }
        };
        let actual = {
            let execution = ready.execute(transport, &self.cancel, stop);
            tokio::pin!(execution);
            tokio::select! {
                biased;
                _=self.wait_cancel()=>execution.await,
                result=&mut execution=>result,
            }
        };
        let terminal = match actual {
            Ok(actual) => {
                let live = self.live(stop).is_ok().then_some((grant, selected, access));
                actual.settle(actor, live).map_err(WorkerError::Runtime)?
            }
            Err((refused, _)) => refused
                .settle_unpolled(actor)
                .map_err(WorkerError::Runtime)?,
        };
        if terminal.key != key {
            return Err(WorkerError::OutcomeUnknown);
        }
        Ok(NativeProjectOutcome::Terminal(terminal))
    }
}
