//! Private Stage A only: the sole fresh actor owns the synthetic project
//! grant, exact requested call and local admission. Never a renderer API,
//! ordinary profile, live production consent, disclosure arm or second POST.
use super::*;
use pixh_project::{CurrentWorkspace, FIXTURE_PROJECT_TEXT, OwnedProjectReadFixture};
use pixh_provider::{project_tool::Tool, transport::Cancellation};
use pixh_tool_broker::project_protocol::{
    Admission, BodyRef, Close, CloseReason, Header, OutputBody, Terminal,
};

#[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
#[path = "project_continuation_fixture.rs"]
mod project_continuation_fixture;
#[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
pub use project_continuation_fixture::{
    ConsumedProjectDisclosureFixture, FreshProjectDisclosureArm, ProjectContinuationFixtureOutcome,
    ProjectContinuationLocalStep, ProjectContinuationTerminal, ProjectDisclosureFixtureChallenge,
    ProjectDisclosureFixtureDecision, ProjectDisclosureFixtureStep, ProjectDisclosureFixtureTicket,
};
#[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
pub(in crate::service) use project_continuation_fixture::{
    ContinuationFixtureMessage, LiveProjectDisclosureFixture,
};

pub(in crate::service) struct LiveProjectLocalFixture {
    initial: LiveProjectInitialFixture,
    slot: Arc<()>,
    requested_revision: u64,
    call_sha256: [u8; 32],
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    continuation_initial: Option<VerifiedInitialToolRequest>,
}
struct PreparedLocalFixture {
    live: LiveProjectLocalFixture,
    revision: u64,
    local: Option<ProjectLocalReadOutcome>,
    reason: CloseReason,
}

/// Actual same-actor Requested readback. Move-only and fixture-only.
pub struct ProjectLocalFixtureChallenge {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    revision: u64,
    call_sha256: [u8; 32],
}

pub struct ProjectLocalFixtureDecision {
    challenge: ProjectLocalFixtureChallenge,
    allow: bool,
}
impl ProjectLocalFixtureChallenge {
    pub fn key(&self) -> RunKey {
        self.key
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn call_sha256(&self) -> [u8; 32] {
        self.call_sha256
    }
    /// Synthetic fixed-fixture native seam, not production OS consent.
    pub fn approve_fixture_read(self) -> ProjectLocalFixtureDecision {
        ProjectLocalFixtureDecision {
            challenge: self,
            allow: true,
        }
    }
    pub fn deny_fixture_read(self) -> ProjectLocalFixtureDecision {
        ProjectLocalFixtureDecision {
            challenge: self,
            allow: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectLocalReadOutcome {
    pub admission_revision: u64,
    pub result_revision: Option<u64>,
    pub result_request: Option<RequestId>,
    pub output: Option<BodyRef>,
    pub reason: CloseReason,
}

fn current(scope: Scope, revision: u64) -> CurrentWorkspace {
    CurrentWorkspace {
        workspace_id: scope.workspace.get(),
        workspace_epoch: scope.epoch.get(),
        revision,
    }
}
fn grant(
    root: &OwnedProjectReadFixture,
    scope: Scope,
    revision: u64,
) -> Result<ProjectFact, StoreError> {
    let observed = root
        .observe(current(scope, revision))
        .map_err(|_| StoreError::UnsafeStore)?;
    if observed.current_scope() != current(scope, revision) {
        return Err(StoreError::RequestConflict);
    }
    Ok(ProjectFact {
        grant_id: observed.grant_id(),
        revision: observed.acquired_revision(),
        scope_sha256: observed.scope_sha256(),
    })
}
fn fixed_output() -> OutputBody {
    OutputBody::Text {
        bytes: FIXTURE_PROJECT_TEXT.len() as u32,
        text: FIXTURE_PROJECT_TEXT.into(),
    }
}
impl HostService {
    pub(super) fn acquire_local_fixture_grant(
        &mut self,
        scope: Scope,
        revision: u64,
    ) -> Result<ProjectFact, StoreError> {
        if !self.store.write_mode()?.local_read_fixture()
            || self.local_fixture_root.is_some()
            || self.live_project_local_fixture.is_some()
            || self.store.state.revision != revision
            || self.store.state.selected != Some(scope.workspace)
            || revision != 6
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let root = OwnedProjectReadFixture::new(current(scope, revision))
            .map_err(|_| StoreError::UnsafeStore)?;
        let observed = grant(&root, scope, revision)?;
        if observed.revision != revision
            || observed.grant_id == 0
            || observed.scope_sha256 == [0; 32]
        {
            return Err(StoreError::RequestConflict);
        }
        self.local_fixture_root = Some(root);
        Ok(observed)
    }

    pub(super) fn finish_local_fixture_root(&mut self) -> Result<(), StoreError> {
        self.local_fixture_root
            .take()
            .ok_or(StoreError::CorruptState)?
            .finish()
            .map_err(|_| StoreError::UnsafeStore)
    }

    fn exact_local_stage(
        &self,
        live: &LiveProjectLocalFixture,
        revision: u64,
        stage: Stage,
    ) -> Result<(), StoreError> {
        self.store.available()?;
        if !self.store.write_mode()?.local_read_fixture()
            || self.store.state.revision != revision
            || self.store.head.revision != revision
            || self.store.state.selected != Some(live.initial.binding.key.workspace)
        {
            return Err(StoreError::RevisionConflict);
        }
        let key = live.initial.binding.key;
        let desk = &self.store.state.desks[&key.workspace];
        let retained = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::CorruptState)?;
        let read = desk
            .team_runs
            .read_execution(&desk.workspace, revision, live.initial.binding.task.task)?
            .ok_or(StoreError::CorruptState)?;
        if retained.mode != live.initial.mode
            || retained.armed_revision != Some(live.initial.revision)
            || retained.ledger.stage() != stage
            || retained
                .ledger
                .call()
                .is_none_or(|c| c.wire_sha256 != live.call_sha256)
            || retained.cancel_revision.is_some()
            || retained.revocation_revision.is_some()
            || read.binding != live.initial.binding
            || read.run.key != key
            || read.run.fence != Some(live.initial.fence)
            || read.run.phase != RunPhase::DispatchUncertain
            || read.run.cancel_requested
            || read.result.is_some()
            || read.termination.is_some()
        {
            return Err(StoreError::RequestConflict);
        }
        let (durable, head) = reconstruct(&self.store.conn)?;
        if durable != self.store.state || head != self.store.head {
            return Err(StoreError::CorruptState);
        }
        Ok(())
    }

    pub(in crate::service) fn request_project_local_fixture(
        &mut self,
        auth: &HostAuthority,
        ticket: ProjectInitialFixtureTicket,
        evidence: VerifiedInitialToolRequest,
    ) -> Result<ProjectLocalFixtureChallenge, StoreError> {
        if !self.store.write_mode()?.local_read_fixture()
            || self.live_project_local_fixture.is_some()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let live = self.take_live_initial_fixture(auth, ticket)?;
        let result = (|| {
            let call = evidence.call();
            if !evidence.matches_preparation_witness(&live.witness)
                || call.tool() != Tool::ReadText
                || call.components() != ["docs", "fixture.txt"]
                || call.id() != "fixture-call"
            {
                return Err(StoreError::RequestConflict);
            }
            let turn = project_steps::historical_turn(&live.binding, live.fence, live.mode);
            let call_sha256 = call.request_sha256();
            let write = project_steps::RequestRecord::from_call(
                Header {
                    expected_revision: live.revision,
                    turn,
                },
                call,
            )?;
            let receipt = self.store.execute(
                None,
                live.revision,
                |_| Ok(Record::ProjectStep(project_steps::Write::Requested(write))),
                true,
            )?;
            if !fresh_receipt(receipt, live.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            let slot = Arc::new(());
            let challenge = ProjectLocalFixtureChallenge {
                actor: self.identity.clone(),
                slot: slot.clone(),
                key: live.binding.key,
                revision: receipt.revision,
                call_sha256,
            };
            let live = LiveProjectLocalFixture {
                initial: live,
                slot,
                requested_revision: receipt.revision,
                call_sha256,
                #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
                continuation_initial: if self.store.write_mode()?.continuation_fixture() {
                    Some(evidence)
                } else {
                    None
                },
            };
            self.exact_local_stage(&live, receipt.revision, Stage::Requested)?;
            // Same protected live root, not authority from the recorded grant.
            let scope = live.initial.binding.task.scope;
            if grant(
                self.local_fixture_root
                    .as_ref()
                    .ok_or(StoreError::CorruptState)?,
                scope,
                receipt.revision,
            )? != live.initial.mode.grant
            {
                return Err(StoreError::RequestConflict);
            }
            self.live_project_local_fixture = Some(live);
            Ok(challenge)
        })();
        result.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })
    }

    pub(in crate::service) fn decide_project_local_fixture(
        &mut self,
        auth: &HostAuthority,
        decision: ProjectLocalFixtureDecision,
        cancellation: Cancellation,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
        if self.store.write_mode()?.continuation_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let (live, allow) = self.take_local_fixture_decision(auth, decision)?;
        let result = self
            .perform_local_fixture(live, allow, &cancellation)
            .and_then(|prepared| self.close_local_fixture(prepared));
        result.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })
    }
    fn take_local_fixture_decision(
        &mut self,
        auth: &HostAuthority,
        decision: ProjectLocalFixtureDecision,
    ) -> Result<(LiveProjectLocalFixture, bool), StoreError> {
        self.verify_authority(auth)?;
        if !self.store.write_mode()?.local_read_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let challenge = decision.challenge;
        let live = self
            .live_project_local_fixture
            .as_ref()
            .ok_or(StoreError::InvalidInput)?;
        if !Arc::ptr_eq(&challenge.actor, &self.identity)
            || !Arc::ptr_eq(&challenge.slot, &live.slot)
            || challenge.key != live.initial.binding.key
            || challenge.revision != live.requested_revision
            || challenge.call_sha256 != live.call_sha256
        {
            return Err(StoreError::Unauthorized);
        }
        let live = self
            .live_project_local_fixture
            .take()
            .ok_or(StoreError::CorruptState)?;
        Ok((live, decision.allow))
    }

    fn perform_local_fixture(
        &mut self,
        live: LiveProjectLocalFixture,
        allowed: bool,
        cancellation: &Cancellation,
    ) -> Result<PreparedLocalFixture, StoreError> {
        let mut revision = live.requested_revision;
        self.exact_local_stage(&live, revision, Stage::Requested)?;
        let turn = project_steps::historical_turn(
            &live.initial.binding,
            live.initial.fence,
            live.initial.mode,
        );
        let scope = live.initial.binding.task.scope;
        let expected_grant = live.initial.mode.grant;
        // A denied/missing decision never consumes a read permit.
        let mut local = None;
        let reason = if !allowed || cancellation.is_cancelled() {
            CloseReason::DeniedBeforeAdmission
        } else {
            let root = self
                .local_fixture_root
                .as_ref()
                .ok_or(StoreError::CorruptState)?;
            if grant(root, scope, revision)? != expected_grant {
                return Err(StoreError::RequestConflict);
            }
            let mut admission = Admission {
                header: Header {
                    expected_revision: revision,
                    turn,
                },
                call_sha256: live.call_sha256,
                grant: expected_grant,
                review_sha256: [0; 32],
            };
            admission.review_sha256 = admission.expected_review_sha256();
            let receipt = self.store.execute(
                None,
                revision,
                |_| Ok(Record::ProjectStep(project_steps::Write::Admit(admission))),
                true,
            )?;
            if !fresh_receipt(receipt, revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            revision = receipt.revision;
            self.exact_local_stage(&live, revision, Stage::Admitted)?;
            let mut result = ProjectLocalReadOutcome {
                admission_revision: revision,
                result_revision: None,
                result_request: None,
                output: None,
                reason: CloseReason::LocalOutcomeUnknown,
            };
            // The fresh committed admission is the sole private read permit.
            // It cannot escape the actor or survive this single use.
            if cancellation.is_cancelled() {
                result.reason = CloseReason::LocalNotAttempted;
            } else {
                let root = self
                    .local_fixture_root
                    .as_mut()
                    .ok_or(StoreError::CorruptState)?;
                let read = root.read_once(
                    current(scope, revision),
                    expected_grant.grant_id,
                    expected_grant.revision,
                    expected_grant.scope_sha256,
                );
                if let Ok(text) = read
                    && text.bytes == FIXTURE_PROJECT_TEXT.len()
                    && text.text == FIXTURE_PROJECT_TEXT
                    && grant(root, scope, revision)? == expected_grant
                {
                    // Only actual returned kernel bytes form the canonical body.
                    let output = OutputBody::Text {
                        bytes: text.bytes.try_into().map_err(|_| StoreError::Bound)?,
                        text: text.text,
                    };
                    let (_, body) = output
                        .encode(Tool::ReadText)
                        .map_err(|_| StoreError::InvalidInput)?;
                    let record = project_steps::ResultRecord::from_output(
                        Header {
                            expected_revision: revision,
                            turn,
                        },
                        admission.admission_sha256(),
                        Tool::ReadText,
                        &output,
                    )?;
                    let receipt = self.store.execute(
                        None,
                        revision,
                        |_| {
                            Ok(Record::ProjectStep(project_steps::Write::LocalResult(
                                record,
                            )))
                        },
                        true,
                    )?;
                    if !fresh_receipt(receipt, revision) {
                        return Err(StoreError::OutcomeUnknown);
                    }
                    revision = receipt.revision;
                    self.exact_local_stage(&live, revision, Stage::LocalReady)?;
                    result.result_revision = Some(revision);
                    result.result_request = Some(receipt.request_id);
                    result.output = Some(body);
                    // Default to denial. Only the separate Stage B challenge
                    // can retain this real local result for later disclosure.
                    result.reason = CloseReason::DisclosureDenied;
                }
            }
            let reason = result.reason;
            local = Some(result);
            reason
        };
        Ok(PreparedLocalFixture {
            live,
            revision,
            local,
            reason,
        })
    }
    fn close_local_fixture(
        &mut self,
        prepared: PreparedLocalFixture,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        let PreparedLocalFixture {
            live,
            revision,
            local,
            reason,
        } = prepared;
        let turn = project_steps::historical_turn(
            &live.initial.binding,
            live.initial.fence,
            live.initial.mode,
        );
        self.finish_local_fixture_root()?;
        let receipt = self.store.execute(
            None,
            revision,
            |_| {
                Ok(Record::ProjectStep(project_steps::Write::Close(Close {
                    header: Header {
                        expected_revision: revision,
                        turn,
                    },
                    reason,
                })))
            },
            true,
        )?;
        if !fresh_receipt(receipt, revision) {
            return Err(StoreError::OutcomeUnknown);
        }
        let outcome = ProjectInitialFixtureOutcome {
            key: live.initial.binding.key,
            fence: live.initial.fence,
            requested_revision: Some(live.requested_revision),
            closed_revision: receipt.revision,
            call_sha256: Some(live.call_sha256),
            termination: ModelEndReason::RemoteOutcomeUnknown,
            local,
        };
        // Both denial-before-local and actual-read paths use exact terminal
        // reconstruction; no result is a success of the parent task.
        if local.is_some() {
            self.verify_project_local_outcome(outcome)?;
        } else {
            self.fixture_closed_readback(&live.initial, receipt.revision, reason)?;
        }
        Ok(outcome)
    }

    pub(super) fn read_project_local_outcome(
        &self,
        auth: &HostAuthority,
        key: RunKey,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        self.verify_authority(auth)?;
        let revision = self.store.state.revision;
        let desk = &self.store.state.desks[&key.workspace];
        let project = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::InvalidInput)?;
        let armed = project.armed_revision.ok_or(StoreError::CorruptState)?;
        let reason = match project.ledger.terminal() {
            Some(Terminal::Closed(
                reason @ (CloseReason::LocalNotAttempted
                | CloseReason::LocalOutcomeUnknown
                | CloseReason::DisclosureDenied),
            )) => reason,
            _ => return Err(StoreError::InvalidInput),
        };
        let output = project.ledger.output();
        let outcome = ProjectInitialFixtureOutcome {
            key,
            fence: desk
                .workspace
                .get(key)?
                .fence
                .ok_or(StoreError::CorruptState)?,
            requested_revision: armed.checked_add(1),
            closed_revision: revision,
            call_sha256: project.ledger.call().map(|c| c.wire_sha256),
            termination: ModelEndReason::RemoteOutcomeUnknown,
            local: Some(ProjectLocalReadOutcome {
                admission_revision: armed.checked_add(2).ok_or(StoreError::Bound)?,
                result_revision: if output.is_some() {
                    armed.checked_add(3)
                } else {
                    None
                },
                result_request: project.local_result_request,
                output,
                reason,
            }),
        };
        self.verify_project_local_outcome(outcome)?;
        Ok(outcome)
    }

    pub(super) fn verify_project_local_outcome(
        &self,
        outcome: ProjectInitialFixtureOutcome,
    ) -> Result<(), StoreError> {
        self.store.available()?;
        if !self.store.write_mode()?.local_read_fixture()
            || self.live_project_initial_fixture.is_some()
            || self.live_project_local_fixture.is_some()
            || self.local_fixture_root.is_some()
            || self.store.state.revision != outcome.closed_revision
            || self.store.state.selected != Some(outcome.key.workspace)
            || outcome.termination != ModelEndReason::RemoteOutcomeUnknown
        {
            return Err(StoreError::RequestConflict);
        }
        let local = outcome.local.ok_or(StoreError::InvalidInput)?;
        let desk = &self.store.state.desks[&outcome.key.workspace];
        let project = desk
            .project_runs
            .get(&outcome.key.run)
            .ok_or(StoreError::CorruptState)?;
        let binding = desk
            .team_runs
            .bindings()
            .find(|b| b.key == outcome.key)
            .ok_or(StoreError::CorruptState)?;
        let read = desk
            .team_runs
            .read_execution(&desk.workspace, outcome.closed_revision, binding.task.task)?
            .ok_or(StoreError::CorruptState)?;
        let armed = project.armed_revision.ok_or(StoreError::CorruptState)?;
        let admission = project.ledger.admission().ok_or(StoreError::CorruptState)?;
        if read.binding != *binding
            || read.run.phase != RunPhase::Closed
            || read.run.fence != Some(outcome.fence)
            || read.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
            || read.run.cancel_requested
            || read.result.is_some()
            || read.run.result_id.is_some()
            || read.termination != Some(outcome.termination)
            || armed.checked_add(1) != outcome.requested_revision
            || armed.checked_add(2) != Some(local.admission_revision)
            || project.ledger.call().map(|c| c.wire_sha256) != outcome.call_sha256
            || admission.call_sha256 != outcome.call_sha256.ok_or(StoreError::CorruptState)?
            || admission.grant != project.mode.grant
            || project.ledger.disclosure().is_some()
            || project.ledger.terminal() != Some(Terminal::Closed(local.reason))
            || project.ledger.output() != local.output
            || project.local_result_request != local.result_request
        {
            return Err(StoreError::RequestConflict);
        }
        match (local.reason, local.output, local.result_request) {
            (CloseReason::DisclosureDenied, Some(body), Some(request)) => {
                let (expected, reference) = fixed_output()
                    .encode(Tool::ReadText)
                    .map_err(|_| StoreError::CorruptState)?;
                if body != reference
                    || local.result_revision != armed.checked_add(3)
                    || armed.checked_add(4) != Some(outcome.closed_revision)
                    || transcript::read_body(&self.store.conn, request, u64::from(body.bytes))?
                        != expected
                {
                    return Err(StoreError::CorruptState);
                }
            }
            (CloseReason::LocalNotAttempted | CloseReason::LocalOutcomeUnknown, None, None) => {
                if local.result_revision.is_some()
                    || armed.checked_add(3) != Some(outcome.closed_revision)
                {
                    return Err(StoreError::CorruptState);
                }
            }
            _ => return Err(StoreError::RequestConflict),
        }
        let (durable, head) = reconstruct(&self.store.conn)?;
        if durable != self.store.state || head != self.store.head {
            return Err(StoreError::CorruptState);
        }
        Ok(())
    }
}

impl CatalogActor {
    pub fn request_project_local_fixture(
        &self,
        ticket: ProjectInitialFixtureTicket,
        evidence: VerifiedInitialToolRequest,
    ) -> Result<ProjectLocalFixtureChallenge, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::RequestProjectLocalFixture(
            Box::new(ticket),
            Box::new(evidence),
            tx,
        ))?;
        receive(rx)
    }
    pub fn decide_project_local_fixture(
        &self,
        decision: ProjectLocalFixtureDecision,
        cancellation: Cancellation,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::DecideProjectLocalFixture(
            Box::new(decision),
            cancellation,
            tx,
        ))?;
        receive(rx)
    }
}
