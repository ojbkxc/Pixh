//! Stage B private same-actor continuation. No renderer, ordinary v7,
//! user paths, arbitrary body/endpoint, generic tool authority or replay.
use super::*;
use pixh_provider::registry::project_evidence::owned_continuation_fixture::{
    ConfirmedFixtureContinuation, ContinuationFixtureStopEvidence, FixtureContinuationBinding,
    FixtureContinuationCandidate, FixtureContinuationReceipt, FixtureContinuationWitness,
};
use pixh_tool_broker::project_protocol::{Disclosure, Terminal};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectContinuationFixtureOutcome {
    BeforeDisclosure(ProjectInitialFixtureOutcome),
    AfterDisclosure(ProjectContinuationTerminal),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectContinuationTerminal {
    pub key: RunKey,
    pub fence: pixh_core::DispatchFence,
    pub requested_revision: u64,
    pub local_admission_revision: u64,
    pub local_result_revision: u64,
    pub local_result_request: RequestId,
    pub local_body: BodyRef,
    pub disclosure_revision: u64,
    pub closed_revision: u64,
    pub result_request: Option<RequestId>,
    pub final_body: Option<BodyRef>,
    pub reason: Option<CloseReason>,
    pub termination: Option<ModelEndReason>,
}
pub enum ProjectContinuationLocalStep {
    Closed(ProjectInitialFixtureOutcome),
    Ready(Box<ProjectDisclosureFixtureChallenge>),
}
pub enum ProjectDisclosureFixtureStep {
    Closed(ProjectInitialFixtureOutcome),
    Armed(Box<FreshProjectDisclosureArm>),
}

/// Only actual local-result readback from the current owned actor can
/// produce this separate synthetic disclosure challenge.
pub struct ProjectDisclosureFixtureChallenge {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    revision: u64,
    candidate: FixtureContinuationCandidate,
    output: Vec<u8>,
}
impl ProjectDisclosureFixtureChallenge {
    pub fn key(&self) -> RunKey {
        self.key
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn candidate(&self) -> &FixtureContinuationCandidate {
        &self.candidate
    }
    pub fn canonical_output(&self) -> &[u8] {
        &self.output
    }
    pub fn approve_fixture_disclosure(self) -> ProjectDisclosureFixtureDecision {
        ProjectDisclosureFixtureDecision {
            challenge: self,
            allow: true,
        }
    }
    pub fn deny_fixture_disclosure(self) -> ProjectDisclosureFixtureDecision {
        ProjectDisclosureFixtureDecision {
            challenge: self,
            allow: false,
        }
    }
}
pub struct ProjectDisclosureFixtureDecision {
    challenge: ProjectDisclosureFixtureChallenge,
    allow: bool,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum DisclosureSlotStage {
    Ready,
    Armed,
    Consumed,
}
pub(in crate::service) struct LiveProjectDisclosureFixture {
    prepared: PreparedLocalFixture,
    slot: Arc<()>,
    witness: FixtureContinuationWitness,
    binding: FixtureContinuationBinding,
    state: DisclosureSlotStage,
    disclosure: Option<Disclosure>,
    armed_revision: Option<u64>,
}

pub struct FreshProjectDisclosureArm {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    revision: u64,
    preparation: ConfirmedFixtureContinuation,
}
pub struct ConsumedProjectDisclosureFixture {
    ticket: ProjectDisclosureFixtureTicket,
    preparation: ConfirmedFixtureContinuation,
}
impl ConsumedProjectDisclosureFixture {
    pub fn key(&self) -> RunKey {
        self.ticket.key
    }
    pub fn revision(&self) -> u64 {
        self.ticket.revision
    }
    pub fn into_dispatch(self) -> (ProjectDisclosureFixtureTicket, ConfirmedFixtureContinuation) {
        (self.ticket, self.preparation)
    }
}
pub struct ProjectDisclosureFixtureTicket {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
}
pub(in crate::service) struct DisclosureProbe {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
}
impl ProjectDisclosureFixtureTicket {
    fn probe(&self) -> DisclosureProbe {
        DisclosureProbe {
            actor: self.actor.clone(),
            slot: self.slot.clone(),
            key: self.key,
            fence: self.fence,
            revision: self.revision,
        }
    }
}

impl HostService {
    fn continuation_mode(&self, auth: &HostAuthority) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.write_mode()?.continuation_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }
    fn check_completed_root(
        &self,
        auth: &HostAuthority,
        live: &LiveProjectDisclosureFixture,
        revision: u64,
        stage: Stage,
    ) -> Result<(), StoreError> {
        self.continuation_mode(auth)?;
        self.exact_local_stage(&live.prepared.live, revision, stage)?;
        let initial = &live.prepared.live.initial;
        let key = initial.binding.key;
        let scope = initial.binding.task.scope;
        let grant = initial.mode.grant;
        self.local_fixture_root
            .as_ref()
            .ok_or(StoreError::CorruptState)?
            .verify_completed_read(
                current(scope, revision),
                grant.grant_id,
                grant.revision,
                grant.scope_sha256,
            )
            .map_err(|_| StoreError::UnsafeStore)?;
        let desk = &self.store.state.desks[&key.workspace];
        let project = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::CorruptState)?;
        let local = live.prepared.local.ok_or(StoreError::CorruptState)?;
        let admission = project.ledger.admission().ok_or(StoreError::CorruptState)?;
        let body = local.output.ok_or(StoreError::CorruptState)?;
        let request = local.result_request.ok_or(StoreError::CorruptState)?;
        if project.ledger.output() != Some(body)
            || project.local_result_request != Some(request)
            || admission.grant != grant
            || admission.call_sha256 != live.prepared.live.call_sha256
            || project.ledger.disclosure() != live.disclosure
            || local.result_revision != Some(live.prepared.revision)
            || live.binding.output_sha256 != body.sha256
            || live.binding.initial_request_sha256 != initial.binding.request_sha256
            || live.binding.call_sha256 != admission.call_sha256
        {
            return Err(StoreError::RequestConflict);
        }
        let (expected, reference) = fixed_output()
            .encode(Tool::ReadText)
            .map_err(|_| StoreError::CorruptState)?;
        if body != reference
            || transcript::read_body(&self.store.conn, request, u64::from(body.bytes))? != expected
        {
            return Err(StoreError::CorruptState);
        }
        let configured = desk
            .member_profiles
            .get(&initial.binding.task.member)
            .ok_or(StoreError::CorruptState)?;
        let metadata = self.actor_enabled_provider_metadata(
            auth,
            configured.provider_catalog_revision,
            configured.profile,
        )?;
        if configured.binding_revision != initial.mode.member_binding_revision
            || configured.profile.id != initial.binding.selection.profile_id
            || configured.profile.revision != initial.binding.selection.profile_revision
            || live.binding.profile.id().get() != configured.profile.id
            || live.binding.profile.revision() != configured.profile.revision
            || live.binding.model.as_str() != configured.model
            || metadata.model() != configured.model
            || metadata.mode() != ProfileMode::Anonymous
            || metadata.transport_eligibility() != ProviderTransport::LocalLoopbackAnonymous
            || metadata.protocol()
                != pixh_provider::registry::protocol::Protocol::OpenAiChatCompletions
            || metadata.destination()
                != self
                    .store
                    .initial_fixture
                    .as_ref()
                    .ok_or(StoreError::CorruptState)?
                    .destination()
        {
            return Err(StoreError::RequestConflict);
        }
        Ok(())
    }

    fn decide_continuation_local(
        &mut self,
        auth: &HostAuthority,
        decision: ProjectLocalFixtureDecision,
        cancellation: Cancellation,
    ) -> Result<ProjectContinuationLocalStep, StoreError> {
        self.continuation_mode(auth)?;
        if self.live_project_disclosure_fixture.is_some() {
            return Err(StoreError::Unavailable);
        }
        let (live, allow) = self.take_local_fixture_decision(auth, decision)?;
        let result: Result<ProjectContinuationLocalStep, StoreError> = (|| {
            let mut prepared = self.perform_local_fixture(live, allow, &cancellation)?;
            if prepared.reason != CloseReason::DisclosureDenied || cancellation.is_cancelled() {
                return Ok(ProjectContinuationLocalStep::Closed(
                    self.close_local_fixture(prepared)?,
                ));
            }
            let local = prepared.local.ok_or(StoreError::CorruptState)?;
            let body = local.output.ok_or(StoreError::CorruptState)?;
            let output = transcript::read_body(
                &self.store.conn,
                local.result_request.ok_or(StoreError::CorruptState)?,
                u64::from(body.bytes),
            )?;
            let verified = prepared
                .live
                .continuation_initial
                .take()
                .ok_or(StoreError::CorruptState)?;
            let candidate = FixtureContinuationCandidate::derive(verified, &output)
                .map_err(|_| StoreError::RequestConflict)?;
            let slot = Arc::new(());
            let challenge = ProjectDisclosureFixtureChallenge {
                actor: self.identity.clone(),
                slot: slot.clone(),
                key: prepared.live.initial.binding.key,
                revision: prepared.revision,
                candidate,
                output,
            };
            let live = LiveProjectDisclosureFixture {
                witness: challenge.candidate.witness(),
                binding: challenge.candidate.binding().clone(),
                prepared,
                slot,
                state: DisclosureSlotStage::Ready,
                disclosure: None,
                armed_revision: None,
            };
            self.check_completed_root(auth, &live, challenge.revision, Stage::LocalReady)?;
            self.live_project_disclosure_fixture = Some(live);
            Ok(ProjectContinuationLocalStep::Ready(Box::new(challenge)))
        })();
        result.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })
    }

    fn decide_disclosure(
        &mut self,
        auth: &HostAuthority,
        decision: ProjectDisclosureFixtureDecision,
        cancellation: Cancellation,
    ) -> Result<ProjectDisclosureFixtureStep, StoreError> {
        self.continuation_mode(auth)?;
        let challenge = decision.challenge;
        let live = self
            .live_project_disclosure_fixture
            .as_ref()
            .ok_or(StoreError::InvalidInput)?;
        if live.state != DisclosureSlotStage::Ready
            || !Arc::ptr_eq(&challenge.actor, &self.identity)
            || !Arc::ptr_eq(&challenge.slot, &live.slot)
            || challenge.key != live.prepared.live.initial.binding.key
            || challenge.revision != live.prepared.revision
            || !challenge.candidate.matches_witness(&live.witness)
            || challenge.candidate.binding() != &live.binding
        {
            return Err(StoreError::Unauthorized);
        }
        let mut live = self
            .live_project_disclosure_fixture
            .take()
            .ok_or(StoreError::CorruptState)?;
        let result = (|| {
            self.check_completed_root(auth, &live, challenge.revision, Stage::LocalReady)?;
            let local = live.prepared.local.ok_or(StoreError::CorruptState)?;
            let output = local.output.ok_or(StoreError::CorruptState)?;
            if transcript::read_body(
                &self.store.conn,
                local.result_request.ok_or(StoreError::CorruptState)?,
                u64::from(output.bytes),
            )? != challenge.output
            {
                return Err(StoreError::CorruptState);
            }
            if !decision.allow || cancellation.is_cancelled() {
                return Ok(ProjectDisclosureFixtureStep::Closed(
                    self.close_local_fixture(live.prepared)?,
                ));
            }
            let initial = &live.prepared.live.initial;
            let turn =
                project_steps::historical_turn(&initial.binding, initial.fence, initial.mode);
            let desk = &self.store.state.desks[&initial.binding.key.workspace];
            let project = &desk.project_runs[&initial.binding.key.run];
            let admission = project.ledger.admission().ok_or(StoreError::CorruptState)?;
            let disclosure = Disclosure::for_prepared(
                Header {
                    expected_revision: challenge.revision,
                    turn,
                },
                admission,
                output,
                challenge.candidate.preparation(),
            )
            .map_err(|_| StoreError::RequestConflict)?;
            if disclosure.continuation_context_sha256 != live.binding.context_sha256
                || disclosure.continuation_request_sha256 != live.binding.request_sha256
            {
                return Err(StoreError::RequestConflict);
            }
            let receipt = self.store.execute(
                None,
                challenge.revision,
                |_| {
                    Ok(Record::ProjectStep(project_steps::Write::DisclosureArm(
                        disclosure,
                    )))
                },
                true,
            )?;
            if !fresh_receipt(receipt, challenge.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            live.disclosure = Some(disclosure);
            live.armed_revision = Some(receipt.revision);
            live.state = DisclosureSlotStage::Armed;
            self.check_completed_root(auth, &live, receipt.revision, Stage::DisclosureArmed)?;
            let preparation = challenge
                .candidate
                .confirm_fixture_disclosure_by_host(&live.witness)
                .map_err(|_| StoreError::RequestConflict)?;
            let arm = FreshProjectDisclosureArm {
                actor: self.identity.clone(),
                slot: live.slot.clone(),
                key: challenge.key,
                revision: receipt.revision,
                preparation,
            };
            self.live_project_disclosure_fixture = Some(live);
            Ok(ProjectDisclosureFixtureStep::Armed(Box::new(arm)))
        })();
        result.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })
    }

    fn consume_disclosure(
        &mut self,
        auth: &HostAuthority,
        arm: FreshProjectDisclosureArm,
    ) -> Result<ConsumedProjectDisclosureFixture, StoreError> {
        self.continuation_mode(auth)?;
        let live = self
            .live_project_disclosure_fixture
            .as_ref()
            .ok_or(StoreError::InvalidInput)?;
        if live.state != DisclosureSlotStage::Armed
            || !Arc::ptr_eq(&arm.actor, &self.identity)
            || !Arc::ptr_eq(&arm.slot, &live.slot)
            || arm.key != live.prepared.live.initial.binding.key
            || Some(arm.revision) != live.armed_revision
            || !arm.preparation.matches_witness(&live.witness)
            || arm.preparation.binding() != &live.binding
        {
            return Err(StoreError::Unauthorized);
        }
        self.check_completed_root(auth, live, arm.revision, Stage::DisclosureArmed)?;
        let ticket = ProjectDisclosureFixtureTicket {
            actor: self.identity.clone(),
            slot: live.slot.clone(),
            key: arm.key,
            fence: live.prepared.live.initial.fence,
            revision: arm.revision,
        };
        self.live_project_disclosure_fixture
            .as_mut()
            .ok_or(StoreError::CorruptState)?
            .state = DisclosureSlotStage::Consumed;
        Ok(ConsumedProjectDisclosureFixture {
            ticket,
            preparation: arm.preparation,
        })
    }

    fn probe_disclosure(
        &self,
        auth: &HostAuthority,
        probe: &DisclosureProbe,
    ) -> Result<(), StoreError> {
        self.continuation_mode(auth)?;
        let live = self
            .live_project_disclosure_fixture
            .as_ref()
            .ok_or(StoreError::InvalidInput)?;
        if live.state != DisclosureSlotStage::Consumed
            || !Arc::ptr_eq(&probe.actor, &self.identity)
            || !Arc::ptr_eq(&probe.slot, &live.slot)
            || probe.key != live.prepared.live.initial.binding.key
            || probe.fence != live.prepared.live.initial.fence
            || Some(probe.revision) != live.armed_revision
        {
            return Err(StoreError::Unauthorized);
        }
        self.check_completed_root(auth, live, probe.revision, Stage::DisclosureArmed)
    }

    fn settle_disclosure(
        &mut self,
        auth: &HostAuthority,
        ticket: ProjectDisclosureFixtureTicket,
        evidence: DisclosureEnd,
    ) -> Result<ProjectContinuationTerminal, StoreError> {
        self.probe_disclosure(auth, &ticket.probe())?;
        let live = self
            .live_project_disclosure_fixture
            .take()
            .ok_or(StoreError::CorruptState)?;
        let result = (|| {
            let disclosure = live.disclosure.ok_or(StoreError::CorruptState)?;
            let turn = disclosure.header.turn;
            let record = match evidence {
                DisclosureEnd::Complete(receipt) => {
                    if !receipt.matches_preparation(&live.witness)
                        || receipt.binding() != &live.binding
                        || receipt.post_count() != 2
                    {
                        return Err(StoreError::RequestConflict);
                    }
                    let text = receipt.into_body();
                    project_steps::Write::Finish(project_steps::FinishRecord::from_text(
                        Header {
                            expected_revision: ticket.revision,
                            turn,
                        },
                        disclosure.disclosure_sha256(),
                        &text,
                    )?)
                }
                DisclosureEnd::Stopped(stop) => {
                    if !stop.matches_preparation(&live.witness) {
                        return Err(StoreError::RequestConflict);
                    }
                    project_steps::Write::Close(Close {
                        header: Header {
                            expected_revision: ticket.revision,
                            turn,
                        },
                        reason: if stop.never_polled_verified() {
                            CloseReason::ContinuationNotAttempted
                        } else {
                            CloseReason::ContinuationOutcomeUnknown
                        },
                    })
                }
            };
            self.finish_local_fixture_root()?;
            let receipt = self.store.execute(
                None,
                ticket.revision,
                |_| Ok(Record::ProjectStep(record)),
                true,
            )?;
            if !fresh_receipt(receipt, ticket.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            let outcome = self.continuation_terminal(auth, ticket.key)?;
            if outcome.closed_revision != receipt.revision
                || outcome.disclosure_revision != ticket.revision
                || outcome.fence != ticket.fence
                || outcome
                    .result_request
                    .is_some_and(|id| id != receipt.request_id)
            {
                return Err(StoreError::CorruptState);
            }
            Ok(outcome)
        })();
        result.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })
    }

    fn continuation_terminal(
        &self,
        auth: &HostAuthority,
        key: RunKey,
    ) -> Result<ProjectContinuationTerminal, StoreError> {
        self.continuation_mode(auth)?;
        if self.local_fixture_root.is_some()
            || self.live_project_local_fixture.is_some()
            || self.live_project_disclosure_fixture.is_some()
            || self.live_project_initial_fixture.is_some()
            || self.store.state.selected != Some(key.workspace)
        {
            return Err(StoreError::RequestConflict);
        }
        let desk = self
            .store
            .state
            .desks
            .get(&key.workspace)
            .ok_or(StoreError::CorruptState)?;
        let project = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::CorruptState)?;
        let armed = project.armed_revision.ok_or(StoreError::CorruptState)?;
        let requested = armed.checked_add(1).ok_or(StoreError::Bound)?;
        let local_admission = armed.checked_add(2).ok_or(StoreError::Bound)?;
        let local_result = armed.checked_add(3).ok_or(StoreError::Bound)?;
        let disclosure_revision = armed.checked_add(4).ok_or(StoreError::Bound)?;
        let closed_revision = armed.checked_add(5).ok_or(StoreError::Bound)?;
        let local_body = project.ledger.output().ok_or(StoreError::CorruptState)?;
        let local_request = project
            .local_result_request
            .ok_or(StoreError::CorruptState)?;
        let disclosure = project
            .ledger
            .disclosure()
            .ok_or(StoreError::CorruptState)?;
        let admission = project.ledger.admission().ok_or(StoreError::CorruptState)?;
        let binding = desk
            .team_runs
            .bindings()
            .find(|b| b.key == key)
            .ok_or(StoreError::CorruptState)?;
        let read = desk
            .team_runs
            .read_execution(&desk.workspace, closed_revision, binding.task.task)?
            .ok_or(StoreError::CorruptState)?;
        let fence = read.run.fence.ok_or(StoreError::CorruptState)?;
        let (expected, reference) = fixed_output()
            .encode(Tool::ReadText)
            .map_err(|_| StoreError::CorruptState)?;
        if self.store.state.revision != closed_revision
            || self.store.head.revision != closed_revision
            || read.binding != *binding
            || read.run.key != key
            || read.run.phase != RunPhase::Closed
            || read.run.cancel_requested
            || read.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
            || read.run.review != pixh_core::Review::Unreviewed
            || disclosure.header.expected_revision != local_result
            || admission.header.expected_revision != requested
            || disclosure.output != local_body
            || disclosure.header.turn.key != key
            || disclosure.header.turn.fence != fence
            || admission.grant != project.mode.grant
            || local_body != reference
            || transcript::read_body(&self.store.conn, local_request, u64::from(local_body.bytes))?
                != expected
        {
            return Err(StoreError::CorruptState);
        }
        let (result_request, final_body, reason, termination) = match project.ledger.terminal() {
            Some(Terminal::Completed(body)) => {
                let r = read.result.as_ref().ok_or(StoreError::CorruptState)?;
                let request = RequestId::new(r.id.get()).ok_or(StoreError::CorruptState)?;
                if read.run.result_id != Some(r.id)
                    || read.termination.is_some()
                    || BodyRef::from_bytes(r.body.as_bytes())
                        .map_err(|_| StoreError::CorruptState)?
                        != body
                    || transcript::read_body(&self.store.conn, request, u64::from(body.bytes))?
                        != r.body.as_bytes()
                {
                    return Err(StoreError::CorruptState);
                }
                (Some(request), Some(body), None, None)
            }
            Some(Terminal::Closed(
                reason @ (CloseReason::ContinuationNotAttempted
                | CloseReason::ContinuationOutcomeUnknown),
            )) => {
                if read.result.is_some()
                    || read.run.result_id.is_some()
                    || read.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
                {
                    return Err(StoreError::CorruptState);
                }
                (None, None, Some(reason), read.termination)
            }
            _ => return Err(StoreError::InvalidInput),
        };
        let (durable, head) = reconstruct(&self.store.conn)?;
        if durable != self.store.state || head != self.store.head {
            return Err(StoreError::CorruptState);
        }
        Ok(ProjectContinuationTerminal {
            key,
            fence,
            requested_revision: requested,
            local_admission_revision: local_admission,
            local_result_revision: local_result,
            local_result_request: local_request,
            local_body,
            disclosure_revision,
            closed_revision,
            result_request,
            final_body,
            reason,
            termination,
        })
    }

    fn read_continuation_outcome(
        &self,
        auth: &HostAuthority,
    ) -> Result<ProjectContinuationFixtureOutcome, StoreError> {
        self.continuation_mode(auth)?;
        let workspace = self.store.state.selected.ok_or(StoreError::InvalidInput)?;
        let desk = self
            .store
            .state
            .desks
            .get(&workspace)
            .ok_or(StoreError::CorruptState)?;
        if desk.project_runs.len() != 1 {
            return Err(StoreError::InvalidInput);
        }
        let (run, project) = desk
            .project_runs
            .iter()
            .next()
            .ok_or(StoreError::InvalidInput)?;
        if project.ledger.disclosure().is_some() {
            Ok(ProjectContinuationFixtureOutcome::AfterDisclosure(
                self.continuation_terminal(auth, desk.workspace.key(*run))?,
            ))
        } else {
            Ok(ProjectContinuationFixtureOutcome::BeforeDisclosure(
                self.read_project_initial_fixture_outcome(auth)?,
            ))
        }
    }
}

enum DisclosureEnd {
    Complete(FixtureContinuationReceipt),
    Stopped(ContinuationFixtureStopEvidence),
}
pub(in crate::service) enum ContinuationFixtureMessage {
    Local(
        Box<ProjectLocalFixtureDecision>,
        Cancellation,
        SyncSender<Result<ProjectContinuationLocalStep, StoreError>>,
    ),
    Decide(
        Box<ProjectDisclosureFixtureDecision>,
        Cancellation,
        SyncSender<Result<ProjectDisclosureFixtureStep, StoreError>>,
    ),
    Consume(
        Box<FreshProjectDisclosureArm>,
        SyncSender<Result<ConsumedProjectDisclosureFixture, StoreError>>,
    ),
    Probe(Box<DisclosureProbe>, SyncSender<Result<(), StoreError>>),
    Finish(
        Box<ProjectDisclosureFixtureTicket>,
        Box<FixtureContinuationReceipt>,
        SyncSender<Result<ProjectContinuationTerminal, StoreError>>,
    ),
    Stop(
        Box<ProjectDisclosureFixtureTicket>,
        Box<ContinuationFixtureStopEvidence>,
        SyncSender<Result<ProjectContinuationTerminal, StoreError>>,
    ),
    Read(SyncSender<Result<ProjectContinuationFixtureOutcome, StoreError>>),
    Verify(
        ProjectContinuationFixtureOutcome,
        SyncSender<Result<(), StoreError>>,
    ),
}
impl ContinuationFixtureMessage {
    pub(in crate::service) fn handle(self, service: &mut HostService, auth: &HostAuthority) {
        match self {
            Self::Local(decision, cancel, reply) => {
                let _ = reply.send(service.decide_continuation_local(auth, *decision, cancel));
            }
            Self::Decide(decision, cancel, reply) => {
                let _ = reply.send(service.decide_disclosure(auth, *decision, cancel));
            }
            Self::Consume(arm, reply) => {
                let _ = reply.send(service.consume_disclosure(auth, *arm));
            }
            Self::Probe(probe, reply) => {
                let _ = reply.send(service.probe_disclosure(auth, &probe));
            }
            Self::Finish(ticket, evidence, reply) => {
                let _ = reply.send(service.settle_disclosure(
                    auth,
                    *ticket,
                    DisclosureEnd::Complete(*evidence),
                ));
            }
            Self::Stop(ticket, evidence, reply) => {
                let _ = reply.send(service.settle_disclosure(
                    auth,
                    *ticket,
                    DisclosureEnd::Stopped(*evidence),
                ));
            }
            Self::Read(reply) => {
                let _ = reply.send(service.read_continuation_outcome(auth));
            }
            Self::Verify(expected, reply) => {
                let _ = reply.send(
                    service
                        .read_continuation_outcome(auth)
                        .and_then(|observed| {
                            if observed == expected {
                                Ok(())
                            } else {
                                Err(StoreError::RequestConflict)
                            }
                        }),
                );
            }
        }
    }
}
impl CatalogActor {
    fn continuation_call<T>(
        &self,
        build: impl FnOnce(SyncSender<Result<T, StoreError>>) -> ContinuationFixtureMessage,
    ) -> Result<T, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ContinuationFixture(Box::new(build(tx))))?;
        receive(rx)
    }
    pub fn decide_project_continuation_local_fixture(
        &self,
        decision: ProjectLocalFixtureDecision,
        cancellation: Cancellation,
    ) -> Result<ProjectContinuationLocalStep, StoreError> {
        self.continuation_call(|tx| {
            ContinuationFixtureMessage::Local(Box::new(decision), cancellation, tx)
        })
    }
    pub fn decide_project_disclosure_fixture(
        &self,
        decision: ProjectDisclosureFixtureDecision,
        cancellation: Cancellation,
    ) -> Result<ProjectDisclosureFixtureStep, StoreError> {
        self.continuation_call(|tx| {
            ContinuationFixtureMessage::Decide(Box::new(decision), cancellation, tx)
        })
    }
    pub fn consume_project_disclosure_fixture(
        &self,
        arm: FreshProjectDisclosureArm,
    ) -> Result<ConsumedProjectDisclosureFixture, StoreError> {
        self.continuation_call(|tx| ContinuationFixtureMessage::Consume(Box::new(arm), tx))
    }
    pub fn verify_project_disclosure_dispatch(
        &self,
        ticket: &ProjectDisclosureFixtureTicket,
    ) -> Result<(), StoreError> {
        self.continuation_call(|tx| ContinuationFixtureMessage::Probe(Box::new(ticket.probe()), tx))
    }
    pub fn finish_project_disclosure_fixture(
        &self,
        ticket: ProjectDisclosureFixtureTicket,
        evidence: FixtureContinuationReceipt,
    ) -> Result<ProjectContinuationTerminal, StoreError> {
        self.continuation_call(|tx| {
            ContinuationFixtureMessage::Finish(Box::new(ticket), Box::new(evidence), tx)
        })
    }
    pub fn abort_project_disclosure_fixture(
        &self,
        ticket: ProjectDisclosureFixtureTicket,
        evidence: ContinuationFixtureStopEvidence,
    ) -> Result<ProjectContinuationTerminal, StoreError> {
        self.continuation_call(|tx| {
            ContinuationFixtureMessage::Stop(Box::new(ticket), Box::new(evidence), tx)
        })
    }
    pub(in crate::service) fn read_continuation_fixture_outcome(
        &self,
    ) -> Result<ProjectContinuationFixtureOutcome, StoreError> {
        self.continuation_call(ContinuationFixtureMessage::Read)
    }
    pub(in crate::service) fn verify_continuation_fixture_outcome(
        &self,
        outcome: ProjectContinuationFixtureOutcome,
    ) -> Result<(), StoreError> {
        self.continuation_call(|tx| ContinuationFixtureMessage::Verify(outcome, tx))
    }
}
