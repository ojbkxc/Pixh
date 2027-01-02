//! Actual single actor fresh queue/arm issuance and initial terminal proof.
//! Private unit tests or explicitly owned Linux fixture only. No production
//! entry, local grant, IO, public provider POST or recovered admission.
use super::*;
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
use pixh_provider::registry::project_evidence::{
    InitialPreparationWitness, VerifiedInitialToolRequest,
    owned_loopback_fixture::InitialFixtureStopEvidence,
};
use pixh_provider::{
    profile::AuthenticationMode,
    project_tool::InitialProjectRequest,
    registry::{
        ModelId, ProfileId, ProfileSetupTransport, ProfileVersion,
        project_evidence::{ProjectProviderRequirement, VerifiedInitialPreparation},
    },
};
use pixh_team::{Scope, TaskId};
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
#[path = "project_initial_product_arm.rs"]
mod product_arm;
use pixh_tool_broker::{durable::ProjectFact, project_protocol::Stage};
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use product_arm::{
    ActualProjectLocalReadResult, ConsumedProjectDisclosureProductArm,
    ConsumedProjectInitialProductArm, FreshProjectDisclosureProductArm,
    FreshProjectInitialProductArm, FreshProjectLocalReadArm, ProjectContinuationTerminalReceipt,
    ProjectContinuationTerminalStatus, ProjectDisclosureDenied, ProjectDisclosurePreparationTicket,
    ProjectDisclosureProductDecision, ProjectDisclosureProductReview, ProjectDisclosureProductStep,
    ProjectDisclosureProductTicket, ProjectDisclosureReviewView, ProjectInitialProductTicket,
    ProjectLocalProductChallenge, ProjectLocalProductDecision, ProjectLocalProductDecisionOutcome,
    ProjectLocalResultReady,
};
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub(super) use product_arm::{LiveProductInitial, ProductInitialMessage};
#[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
#[path = "project_local_fixture.rs"]
mod project_local_fixture;
#[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
pub(super) use project_local_fixture::LiveProjectLocalFixture;
#[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
pub use project_local_fixture::{
    ConsumedProjectDisclosureFixture, FreshProjectDisclosureArm, ProjectContinuationFixtureOutcome,
    ProjectContinuationLocalStep, ProjectContinuationTerminal, ProjectDisclosureFixtureChallenge,
    ProjectDisclosureFixtureDecision, ProjectDisclosureFixtureStep, ProjectDisclosureFixtureTicket,
};
#[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
pub(in crate::service) use project_local_fixture::{
    ContinuationFixtureMessage, LiveProjectDisclosureFixture,
};
#[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
pub use project_local_fixture::{
    ProjectLocalFixtureChallenge, ProjectLocalFixtureDecision, ProjectLocalReadOutcome,
};

/// Move-only actor-issued proof. Neither a CommitReceipt constructed by a
/// caller nor re-reading a historical armed run can create this object.
pub struct FreshProjectInitialArm {
    identity: Arc<()>,
    queued: CommitReceipt,
    armed: CommitReceipt,
    binding: TeamExecutionBinding,
    mode: project_queue::HistoricalProjectMode,
    fence: pixh_core::DispatchFence,
    preparation: VerifiedInitialPreparation,
}

/// Exact consumed receipt handed back to the future sole runtime owner.
/// This fixture does not expose a provider transport method or live grant.
#[cfg(any(
    all(test, feature = "project-initial-arm-rehearsal"),
    all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
))]
pub struct ConsumedProjectInitialArm {
    binding: TeamExecutionBinding,
    fence: pixh_core::DispatchFence,
    revision: u64,
    preparation: VerifiedInitialPreparation,
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    ticket: ProjectInitialFixtureTicket,
}
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
impl ConsumedProjectInitialArm {
    pub fn key(&self) -> RunKey {
        self.binding.key
    }
    pub fn fence(&self) -> pixh_core::DispatchFence {
        self.fence
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn into_dispatch(self) -> (ProjectInitialFixtureTicket, VerifiedInitialPreparation) {
        (self.ticket, self.preparation)
    }
}

/// A live consumed actor slot. Non-clone, no arbitrary construction, no
/// effect or recovered authority. Actor checks exact identity before writes.
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
pub struct ProjectInitialFixtureTicket {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
}
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
pub(super) struct LiveProjectInitialFixture {
    slot: Arc<()>,
    binding: TeamExecutionBinding,
    mode: project_queue::HistoricalProjectMode,
    fence: pixh_core::DispatchFence,
    revision: u64,
    witness: InitialPreparationWitness,
}

/// Actual committed requested and closed revisions, never a model result
/// or an assertion that the initial remote request had no effect.
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectInitialFixtureOutcome {
    pub key: RunKey,
    pub fence: pixh_core::DispatchFence,
    pub requested_revision: Option<u64>,
    pub closed_revision: u64,
    pub call_sha256: Option<[u8; 32]>,
    pub termination: ModelEndReason,
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    pub local: Option<ProjectLocalReadOutcome>,
}

fn fresh_receipt(receipt: CommitReceipt, expected: u64) -> bool {
    receipt.disposition == Disposition::Committed
        && receipt.intent.is_none()
        && expected.checked_add(1) == Some(receipt.revision)
}

impl HostService {
    fn checked_preparation(
        &self,
        auth: &HostAuthority,
        scope: Scope,
        task: TaskId,
        expected: u64,
        preparation: &VerifiedInitialPreparation,
        product: bool,
    ) -> Result<
        (
            TeamTaskExpectation,
            TeamMemberProfileBinding,
            ModelSelection,
        ),
        StoreError,
    > {
        self.team_authority(auth)?;
        self.model_runtime_authority(auth)?;
        self.store.available()?;
        if product {
            #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
            if !self.store.compatible_v7_project_initial() {
                return Err(StoreError::CapabilitiesDisabled);
            }
            #[cfg(not(all(target_os = "linux", feature = "project-storage-project-initial")))]
            return Err(StoreError::CapabilitiesDisabled);
        } else {
            #[cfg(any(
                all(test, feature = "project-initial-arm-rehearsal"),
                all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
            ))]
            if (!cfg!(test) && !self.store.write_mode()?.initial_fixture())
                || !self.ordinary_v7_fixture
            {
                return Err(StoreError::CapabilitiesDisabled);
            }
            #[cfg(not(any(
                all(test, feature = "project-initial-arm-rehearsal"),
                all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
            )))]
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !self.team_execution_enabled
            || self.live_team_target.is_some()
            || schema_version(&self.store.conn)? != PRODUCT_TOOL_VERSION
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let snapshot = self.team_read(auth, scope, expected)?;
        let context =
            team_dispatch::team_request_context(&snapshot, scope, task, expected, |id| {
                if product {
                    let desk = self
                        .store
                        .state
                        .desks
                        .get(&scope.workspace)
                        .ok_or(StoreError::WorkspaceNotFound)?;
                    let readback = desk
                        .team_runs
                        .read_execution(&desk.workspace, expected, id)?;
                    if readback
                        .as_ref()
                        .is_some_and(|row| desk.project_runs.contains_key(&row.binding.key.run))
                    {
                        return Err(StoreError::CapabilitiesDisabled);
                    }
                    Ok(readback)
                } else {
                    self.team_execution_read_owned(auth, scope, expected, id)
                }
            })?;
        let configured = (if product {
            team_member_profile::read(&self.store.state, scope, expected)?
        } else {
            self.team_member_profiles(auth, scope, expected)?
        })
        .into_iter()
        .find(|row| row.member == context.task.member)
        .ok_or(StoreError::InvalidInput)?;
        if configured.scope != scope || configured.member_revision != context.task.member_revision {
            return Err(StoreError::RequestConflict);
        }
        let metadata = self.actor_enabled_provider_metadata(
            auth,
            configured.provider_catalog_revision,
            configured.profile,
        )?;
        if metadata.model() != configured.model {
            return Err(StoreError::RequestConflict);
        }
        let (authentication, transport) = match (metadata.mode(), metadata.transport_eligibility())
        {
            (ProfileMode::Anonymous, ProviderTransport::LocalLoopbackAnonymous) => (
                AuthenticationMode::Anonymous,
                ProfileSetupTransport::LocalLoopbackAnonymous,
            ),
            (ProfileMode::Anonymous, ProviderTransport::PublicHttps) if product => (
                AuthenticationMode::Anonymous,
                ProfileSetupTransport::PublicHttps,
            ),
            (ProfileMode::BearerRequired, ProviderTransport::PublicHttps) if product => (
                AuthenticationMode::BearerRequired,
                ProfileSetupTransport::PublicHttps,
            ),
            _ => return Err(StoreError::CapabilitiesDisabled),
        };
        if !product {
            // Existing private fixture stays literal IPv4 and this exact path.
            let destination =
                url::Url::parse(metadata.destination()).map_err(|_| StoreError::InvalidInput)?;
            if destination.host_str() != Some("127.0.0.1")
                || destination.port().is_none()
                || destination.path() != "/v1/chat/completions"
            {
                return Err(StoreError::InvalidInput);
            }
        }
        let model = ModelId::new(metadata.model()).map_err(|_| StoreError::InvalidInput)?;
        let profile = ProfileVersion::new(
            ProfileId::from_raw(configured.profile.id).map_err(|_| StoreError::InvalidInput)?,
            configured.profile.revision,
        )
        .map_err(|_| StoreError::InvalidInput)?;
        let required = ProjectProviderRequirement {
            profile,
            model: &model,
            protocol: metadata.protocol(),
            authentication,
            transport,
            canonical_destination: metadata.destination(),
        };
        let initial = InitialProjectRequest::prepare(
            serde_json::json!({"model":configured.model,"stream":true,"n":1,
            "messages":[{"role":"user","content":context.text}]}),
            context.digest,
        )
        .map_err(|_| StoreError::InvalidInput)?;
        preparation
            .verify_actor_requirement(&required, &initial)
            .map_err(|_| StoreError::RequestConflict)?;
        let selection = ModelSelection {
            profile_id: configured.profile.id,
            profile_revision: configured.profile.revision,
            model: configured.model.clone(),
            context_sha256: context.digest,
        };
        Ok((context.task, configured, selection))
    }

    fn exact_initial_arm(
        &self,
        auth: &HostAuthority,
        arm: &FreshProjectInitialArm,
        product: bool,
    ) -> Result<(), StoreError> {
        if !Arc::ptr_eq(&self.identity, &arm.identity) {
            return Err(StoreError::Unauthorized);
        }
        let expected = arm.armed.revision;
        let scope = arm.binding.task.scope;
        let task = arm.binding.task.task;
        let (current, configured, selection) =
            self.checked_preparation(auth, scope, task, expected, &arm.preparation, product)?;
        if current != arm.binding.task
            || selection != arm.binding.selection
            || configured.binding_revision != arm.mode.member_binding_revision
            || !fresh_receipt(arm.queued, arm.binding.authorized_revision)
            || !fresh_receipt(arm.armed, arm.queued.revision)
            || arm.queued.request_id == arm.armed.request_id
            || arm.preparation.binding().request_sha256 != arm.binding.request_sha256
        {
            return Err(StoreError::RequestConflict);
        }
        let state = &self.store.state;
        if state.selected != Some(scope.workspace)
            || state.revision != expected
            || self.store.head.revision != expected
        {
            return Err(StoreError::RevisionConflict);
        }
        let desk = state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        let retained = desk
            .project_runs
            .get(&arm.binding.key.run)
            .ok_or(StoreError::InvalidInput)?;
        let readback = desk
            .team_runs
            .read_execution(&desk.workspace, expected, task)?
            .ok_or(StoreError::InvalidInput)?;
        if readback.binding != arm.binding
            || readback.run.key != arm.binding.key
            || readback.run.phase != RunPhase::DispatchUncertain
            || readback.run.fence != Some(arm.fence)
            || readback.run.cancel_requested
            || readback.run.result_id.is_some()
            || readback.result.is_some()
            || readback.termination.is_some()
            || retained.mode != arm.mode
            || retained.armed_revision != Some(expected)
            || retained.ledger.stage() != Stage::Empty
            || retained.local_result_request.is_some()
            || retained.cancel_revision.is_some()
            || retained.revocation_revision.is_some()
        {
            return Err(StoreError::RequestConflict);
        }
        // Exact current database reconstruction is part of issuance and
        // consumption, not just a cached successful receipt.
        let (durable, head) = reconstruct(&self.store.conn)?;
        if durable != *state || head != self.store.head {
            return Err(StoreError::CorruptState);
        }
        Ok(())
    }

    #[cfg(any(
        all(test, feature = "project-initial-arm-rehearsal"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    pub(super) fn admit_project_initial_fixture(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        task: TaskId,
        expected: u64,
        preparation: VerifiedInitialPreparation,
    ) -> Result<FreshProjectInitialArm, StoreError> {
        let (task, configured, selection) =
            self.checked_preparation(auth, scope, task, expected, &preparation, false)?;
        #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
        if self.live_project_initial_fixture.is_some() {
            return Err(StoreError::Unavailable);
        }
        if self.store.state.desks.values().any(|desk| {
            desk.workspace
                .list()
                .any(|run| run.phase != RunPhase::Closed)
        }) {
            return Err(StoreError::Unavailable);
        }
        // Fixed internal synthetic historical fact, NOT actual project
        // grant evidence or a caller-controlled ID/hash. No IO uses it.
        let mut h = Sha256::new();
        h.update(b"PIXH-private-initial-fixture-no-live-grant-v1\0");
        for n in [
            scope.workspace.get(),
            scope.epoch.get(),
            task.task.get(),
            expected,
        ] {
            h.update(n.to_le_bytes());
        }
        let grant = ProjectFact {
            grant_id: 1,
            revision: expected,
            scope_sha256: h.finalize().into(),
        };
        #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
        let grant = if self.store.write_mode()?.local_read_fixture() {
            self.acquire_local_fixture_grant(scope, expected)?
        } else {
            grant
        };
        let mode = project_queue::HistoricalProjectMode {
            member_binding_revision: configured.binding_revision,
            grant,
        };
        self.commit_initial_arm(
            auth,
            scope,
            expected,
            task,
            selection,
            preparation,
            mode,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_initial_arm(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        expected: u64,
        task: TeamTaskExpectation,
        selection: ModelSelection,
        preparation: VerifiedInitialPreparation,
        mode: project_queue::HistoricalProjectMode,
        product: bool,
    ) -> Result<FreshProjectInitialArm, StoreError> {
        let Record::TeamQueue(queue) = self.store.state.team_queue_record(
            expected,
            task,
            selection,
            preparation.binding().request_sha256,
        )?
        else {
            return Err(StoreError::CorruptState);
        };
        let binding = queue.binding.clone();
        let queued = self.store.execute(
            None,
            expected,
            |_| {
                Ok(Record::ProjectTeamQueue(project_queue::QueueRecord {
                    queue,
                    mode,
                }))
            },
            true,
        )?;
        let finish = (|| {
            if !fresh_receipt(queued, expected) {
                return Err(StoreError::OutcomeUnknown);
            }
            let desk = &self.store.state.desks[&scope.workspace];
            let readback = desk
                .team_runs
                .read_execution(&desk.workspace, queued.revision, binding.task.task)?
                .ok_or(StoreError::OutcomeUnknown)?;
            let retained = desk
                .project_runs
                .get(&binding.key.run)
                .ok_or(StoreError::OutcomeUnknown)?;
            if readback.binding != binding
                || readback.run.phase != RunPhase::Queued
                || readback.run.fence.is_some()
                || retained.mode != mode
            {
                return Err(StoreError::OutcomeUnknown);
            }
            let arm = project_steps::ArmRecord {
                arm: TeamArmRecord {
                    key: binding.key,
                    task: binding.task.task,
                    approval_revision: queued.revision,
                    workspace_revision: readback.workspace_revision,
                    selection_sha256: binding.selection_sha256(),
                    request_sha256: binding.request_sha256,
                },
                mode,
            };
            let armed = self.store.execute(
                None,
                queued.revision,
                |_| Ok(Record::ProjectStep(project_steps::Write::Arm(arm))),
                true,
            )?;
            if !fresh_receipt(armed, queued.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            let fence = self.store.state.desks[&scope.workspace]
                .workspace
                .get(binding.key)?
                .fence
                .ok_or(StoreError::OutcomeUnknown)?;
            let proof = FreshProjectInitialArm {
                identity: self.identity.clone(),
                queued,
                armed,
                binding,
                mode,
                fence,
                preparation,
            };
            self.exact_initial_arm(auth, &proof, product)?;
            Ok(proof)
        })();
        // A failed result after the queue commit is conservatively uncertain;
        // never reconstruct or reissue an arm receipt from persisted history.
        match finish {
            Ok(proof) => Ok(proof),
            Err(_) => {
                self.store.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }

    #[cfg(any(
        all(test, feature = "project-initial-arm-rehearsal"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    pub(super) fn consume_project_initial_arm_fixture(
        &mut self,
        auth: &HostAuthority,
        arm: FreshProjectInitialArm,
    ) -> Result<ConsumedProjectInitialArm, StoreError> {
        self.exact_initial_arm(auth, &arm, false)?;
        #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
        let ticket = {
            if self.live_project_initial_fixture.is_some() {
                return Err(StoreError::Unavailable);
            }
            let slot = Arc::new(());
            let ticket = ProjectInitialFixtureTicket {
                actor: self.identity.clone(),
                slot: slot.clone(),
                key: arm.binding.key,
                fence: arm.fence,
                revision: arm.armed.revision,
            };
            self.live_project_initial_fixture = Some(LiveProjectInitialFixture {
                slot,
                binding: arm.binding.clone(),
                mode: arm.mode,
                fence: arm.fence,
                revision: arm.armed.revision,
                witness: arm.preparation.witness(),
            });
            ticket
        };
        Ok(ConsumedProjectInitialArm {
            binding: arm.binding,
            fence: arm.fence,
            revision: arm.armed.revision,
            preparation: arm.preparation,
            #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
            ticket,
        })
    }

    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    fn take_live_initial_fixture(
        &mut self,
        auth: &HostAuthority,
        ticket: ProjectInitialFixtureTicket,
    ) -> Result<LiveProjectInitialFixture, StoreError> {
        self.verify_authority(auth)?;
        // Only the real owned fixture may record a transport outcome, even
        // in tests. Unit-test historical ordinary actor proof is not enough.
        if !self.store.write_mode()?.initial_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !Arc::ptr_eq(&ticket.actor, &self.identity) {
            return Err(StoreError::Unauthorized);
        }
        let live = self
            .live_project_initial_fixture
            .as_ref()
            .ok_or(StoreError::InvalidInput)?;
        if !Arc::ptr_eq(&live.slot, &ticket.slot)
            || live.binding.key != ticket.key
            || live.fence != ticket.fence
            || live.revision != ticket.revision
        {
            return Err(StoreError::RequestConflict);
        }
        let live = self
            .live_project_initial_fixture
            .take()
            .ok_or(StoreError::CorruptState)?;
        let scope = live.binding.task.scope;
        let validation = (|| {
            self.store.available()?;
            if self.store.state.revision != live.revision
                || self.store.state.selected != Some(scope.workspace)
            {
                return Err(StoreError::RevisionConflict);
            }
            let desk = self
                .store
                .state
                .desks
                .get(&scope.workspace)
                .ok_or(StoreError::CorruptState)?;
            let retained = desk
                .project_runs
                .get(&live.binding.key.run)
                .ok_or(StoreError::CorruptState)?;
            let read = desk
                .team_runs
                .read_execution(&desk.workspace, live.revision, live.binding.task.task)?
                .ok_or(StoreError::CorruptState)?;
            if read.binding != live.binding
                || read.run.phase != RunPhase::DispatchUncertain
                || read.run.fence != Some(live.fence)
                || read.run.cancel_requested
                || read.run.result_id.is_some()
                || read.result.is_some()
                || read.termination.is_some()
                || retained.mode != live.mode
                || retained.armed_revision != Some(live.revision)
                || retained.ledger.stage() != Stage::Empty
                || retained.local_result_request.is_some()
                || retained.cancel_revision.is_some()
                || retained.revocation_revision.is_some()
            {
                return Err(StoreError::RequestConflict);
            }
            let configured = desk
                .member_profiles
                .get(&live.binding.task.member)
                .ok_or(StoreError::CorruptState)?;
            let metadata = self.actor_enabled_provider_metadata(
                auth,
                configured.provider_catalog_revision,
                configured.profile,
            )?;
            if configured.binding_revision != live.mode.member_binding_revision
                || configured.profile.id != live.binding.selection.profile_id
                || configured.profile.revision != live.binding.selection.profile_revision
                || metadata.model() != live.binding.selection.model
                || metadata.mode() != ProfileMode::Anonymous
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
        })();
        if validation.is_err() {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(live)
    }

    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    fn fixture_closed_readback(
        &self,
        live: &LiveProjectInitialFixture,
        revision: u64,
        reason: pixh_tool_broker::project_protocol::CloseReason,
    ) -> Result<(), StoreError> {
        use pixh_tool_broker::project_protocol::Terminal;
        let desk = self
            .store
            .state
            .desks
            .get(&live.binding.key.workspace)
            .ok_or(StoreError::CorruptState)?;
        let read = desk
            .team_runs
            .read_execution(&desk.workspace, revision, live.binding.task.task)?
            .ok_or(StoreError::CorruptState)?;
        let project = desk
            .project_runs
            .get(&live.binding.key.run)
            .ok_or(StoreError::CorruptState)?;
        if self.store.state.revision != revision
            || read.binding != live.binding
            || read.run.phase != RunPhase::Closed
            || read.run.fence != Some(live.fence)
            || read.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
            || read.run.result_id.is_some()
            || read.result.is_some()
            || read.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
            || read.run.cancel_requested
                != (reason == pixh_tool_broker::project_protocol::CloseReason::ObservedStopUnknown)
            || project.mode != live.mode
            || project.armed_revision != Some(live.revision)
            || project.ledger.terminal() != Some(Terminal::Closed(reason))
            || project.local_result_request.is_some()
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let (durable, head) = reconstruct(&self.store.conn)?;
        if durable != self.store.state || head != self.store.head {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(())
    }

    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    pub(super) fn finish_project_initial_fixture(
        &mut self,
        auth: &HostAuthority,
        ticket: ProjectInitialFixtureTicket,
        evidence: VerifiedInitialToolRequest,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        use pixh_tool_broker::project_protocol::{Close, CloseReason, Header};
        #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
        if self.store.write_mode()?.local_read_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let live = self.take_live_initial_fixture(auth, ticket)?;
        let result = (|| {
            if !evidence.matches_preparation_witness(&live.witness) {
                return Err(StoreError::RequestConflict);
            }
            let turn = project_steps::historical_turn(&live.binding, live.fence, live.mode);
            let call_sha256 = evidence.call().request_sha256();
            let write = project_steps::RequestRecord::from_call(
                Header {
                    expected_revision: live.revision,
                    turn,
                },
                evidence.call(),
            )?;
            let requested = self.store.execute(
                None,
                live.revision,
                |_| Ok(Record::ProjectStep(project_steps::Write::Requested(write))),
                true,
            )?;
            if !fresh_receipt(requested, live.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            let project = &self.store.state.desks[&live.binding.key.workspace].project_runs
                [&live.binding.key.run];
            if project.ledger.stage() != Stage::Requested
                || project
                    .ledger
                    .call()
                    .is_none_or(|call| call.wire_sha256 != call_sha256)
                || project.ledger.admission().is_some()
                || project.ledger.output().is_some()
            {
                return Err(StoreError::OutcomeUnknown);
            }
            let (durable, head) = reconstruct(&self.store.conn)?;
            if durable != self.store.state || head != self.store.head {
                return Err(StoreError::OutcomeUnknown);
            }
            // This fixture has no grant or local IO authority, by design.
            // Record explicit refusal before local admission, not success or
            // a remote no-effect result; the initial POST was real.
            let reason = CloseReason::DeniedBeforeAdmission;
            let closed = self.store.execute(
                None,
                requested.revision,
                |_| {
                    Ok(Record::ProjectStep(project_steps::Write::Close(Close {
                        header: Header {
                            expected_revision: requested.revision,
                            turn,
                        },
                        reason,
                    })))
                },
                true,
            )?;
            if !fresh_receipt(closed, requested.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            self.fixture_closed_readback(&live, closed.revision, reason)?;
            Ok(ProjectInitialFixtureOutcome {
                key: live.binding.key,
                fence: live.fence,
                requested_revision: Some(requested.revision),
                closed_revision: closed.revision,
                call_sha256: Some(call_sha256),
                termination: ModelEndReason::RemoteOutcomeUnknown,
                #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
                local: None,
            })
        })();
        match result {
            Ok(result) => Ok(result),
            Err(_) => {
                self.store.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }

    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    pub(super) fn verify_project_initial_fixture_outcome(
        &self,
        auth: &HostAuthority,
        outcome: ProjectInitialFixtureOutcome,
    ) -> Result<(), StoreError> {
        use pixh_tool_broker::project_protocol::{CloseReason, Terminal};
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.write_mode()?.initial_fixture()
            || self.live_project_initial_fixture.is_some()
            || self.store.state.revision != outcome.closed_revision
            || self.store.state.selected != Some(outcome.key.workspace)
            || outcome.termination != ModelEndReason::RemoteOutcomeUnknown
        {
            return Err(StoreError::RequestConflict);
        }
        #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
        if outcome.local.is_some() {
            return self.verify_project_local_outcome(outcome);
        }
        let desk = self
            .store
            .state
            .desks
            .get(&outcome.key.workspace)
            .ok_or(StoreError::CorruptState)?;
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
        let requested = outcome.requested_revision.is_some();
        let reason = if requested {
            CloseReason::DeniedBeforeAdmission
        } else {
            CloseReason::ObservedStopUnknown
        };
        if read.binding != *binding
            || read.run.phase != RunPhase::Closed
            || read.run.fence != Some(outcome.fence)
            || read.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
            || read.run.cancel_requested == requested
            || read.run.result_id.is_some()
            || read.result.is_some()
            || read.termination != Some(outcome.termination)
            || project.ledger.terminal() != Some(Terminal::Closed(reason))
            || project.ledger.call().map(|c| c.wire_sha256) != outcome.call_sha256
            || project.ledger.admission().is_some()
            || project.ledger.output().is_some()
            || project.ledger.disclosure().is_some()
            || project.local_result_request.is_some()
            || (requested
                && (armed.checked_add(1) != outcome.requested_revision
                    || outcome.call_sha256.is_none()))
            || (!requested && outcome.call_sha256.is_some())
            || armed.checked_add(2) != Some(outcome.closed_revision)
        {
            return Err(StoreError::RequestConflict);
        }
        let (durable, head) = reconstruct(&self.store.conn)?;
        if durable != self.store.state || head != self.store.head {
            return Err(StoreError::CorruptState);
        }
        Ok(())
    }

    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    pub(super) fn read_project_initial_fixture_outcome(
        &self,
        auth: &HostAuthority,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        use pixh_tool_broker::project_protocol::{CloseReason, Terminal};
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.write_mode()?.initial_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let state = &self.store.state;
        let selected = state.selected.ok_or(StoreError::InvalidInput)?;
        let desk = state.desks.get(&selected).ok_or(StoreError::CorruptState)?;
        if desk.project_runs.len() != 1 {
            return Err(StoreError::InvalidInput);
        }
        let (run, project) = desk
            .project_runs
            .iter()
            .next()
            .ok_or(StoreError::InvalidInput)?;
        let key = desk.workspace.key(*run);
        let fence = desk
            .workspace
            .get(key)?
            .fence
            .ok_or(StoreError::InvalidInput)?;
        let armed = project.armed_revision.ok_or(StoreError::InvalidInput)?;
        let requested = match project.ledger.terminal() {
            Some(Terminal::Closed(CloseReason::DeniedBeforeAdmission)) => {
                Some(armed.checked_add(1).ok_or(StoreError::Bound)?)
            }
            Some(Terminal::Closed(CloseReason::ObservedStopUnknown)) => None,
            #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
            Some(Terminal::Closed(
                CloseReason::LocalNotAttempted
                | CloseReason::LocalOutcomeUnknown
                | CloseReason::DisclosureDenied,
            )) => {
                return self.read_project_local_outcome(auth, key);
            }
            _ => return Err(StoreError::InvalidInput),
        };
        let outcome = ProjectInitialFixtureOutcome {
            key,
            fence,
            requested_revision: requested,
            closed_revision: state.revision,
            call_sha256: project.ledger.call().map(|call| call.wire_sha256),
            termination: ModelEndReason::RemoteOutcomeUnknown,
            #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
            local: None,
        };
        self.verify_project_initial_fixture_outcome(auth, outcome)?;
        Ok(outcome)
    }

    // Called only by the private fixture worker after its local dispatch
    // future has returned or was never polled. Do not infer remote no-effect.
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    pub(super) fn abort_project_initial_fixture(
        &mut self,
        auth: &HostAuthority,
        ticket: ProjectInitialFixtureTicket,
        stop: InitialFixtureStopEvidence,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        use pixh_tool_broker::project_protocol::CloseReason;
        let live = self.take_live_initial_fixture(auth, ticket)?;
        if !stop.matches_preparation(&live.witness) {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        let result = (|| {
            let prior = project_prior::capture_current(&self.store.state, live.binding.key)?
                .ok_or(StoreError::CorruptState)?;
            let cancel =
                prior.observation_record(&self.store.state, project_prior::Observation::Cancel)?;
            let latched = self.store.execute(
                None,
                live.revision,
                |_| Ok(Record::ProjectPrior(cancel)),
                true,
            )?;
            if !fresh_receipt(latched, live.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            let current = project_prior::capture_current(&self.store.state, live.binding.key)?
                .ok_or(StoreError::CorruptState)?;
            let end = current.observed_stop_record(&self.store.state)?;
            let closed = self.store.execute(
                None,
                latched.revision,
                |_| Ok(Record::ProjectPrior(end)),
                true,
            )?;
            if !fresh_receipt(closed, latched.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
            if self.store.write_mode()?.local_read_fixture() {
                self.finish_local_fixture_root()?;
            }
            self.fixture_closed_readback(&live, closed.revision, CloseReason::ObservedStopUnknown)?;
            Ok(ProjectInitialFixtureOutcome {
                key: live.binding.key,
                fence: live.fence,
                requested_revision: None,
                closed_revision: closed.revision,
                call_sha256: None,
                termination: ModelEndReason::RemoteOutcomeUnknown,
                #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
                local: None,
            })
        })();
        match result {
            Ok(result) => Ok(result),
            Err(_) => {
                self.store.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }
}

impl CatalogActor {
    #[cfg(any(
        all(test, feature = "project-initial-arm-rehearsal"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    pub fn admit_project_initial_fixture(
        &self,
        scope: Scope,
        task: TaskId,
        expected: u64,
        preparation: VerifiedInitialPreparation,
    ) -> Result<FreshProjectInitialArm, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::AdmitProjectInitialFixture(
            scope,
            task,
            expected,
            Box::new(preparation),
            tx,
        ))?;
        receive(rx)
    }
    #[cfg(any(
        all(test, feature = "project-initial-arm-rehearsal"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    pub fn consume_project_initial_arm_fixture(
        &self,
        arm: FreshProjectInitialArm,
    ) -> Result<ConsumedProjectInitialArm, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ConsumeProjectInitialFixture(Box::new(arm), tx))?;
        receive(rx)
    }
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    pub fn finish_project_initial_fixture(
        &self,
        ticket: ProjectInitialFixtureTicket,
        evidence: VerifiedInitialToolRequest,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::FinishProjectInitialFixture(
            Box::new(ticket),
            Box::new(evidence),
            tx,
        ))?;
        receive(rx)
    }
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    pub(super) fn read_project_initial_fixture_outcome(
        &self,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ReadProjectInitialFixtureOutcome(tx))?;
        receive(rx)
    }
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    pub(super) fn verify_project_initial_fixture_outcome(
        &self,
        outcome: ProjectInitialFixtureOutcome,
    ) -> Result<(), StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::VerifyProjectInitialFixtureOutcome(outcome, tx))?;
        receive(rx)
    }
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    pub fn abort_project_initial_fixture(
        &self,
        ticket: ProjectInitialFixtureTicket,
        stop: InitialFixtureStopEvidence,
    ) -> Result<ProjectInitialFixtureOutcome, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::AbortProjectInitialFixture(
            Box::new(ticket),
            Box::new(stop),
            tx,
        ))?;
        receive(rx)
    }
}

#[cfg(all(test, feature = "project-initial-arm-rehearsal"))]
mod tests {
    use super::*;
    use crate::service::project_migration::tests::{Scratch, initialize};
    use pixh_provider::{
        registry::{
            ActivationCredential, ApprovedProfile, ProviderRegistry,
            project_evidence::NativeProjectAuthority,
        },
        transport::Endpoint,
    };
    use pixh_team::{Command as T, MemberKind, TaskKind};
    use std::net::TcpListener;

    struct Setup {
        actor: CatalogActor,
        scope: Scope,
        task: TaskId,
        revision: u64,
        configured: TeamMemberProfileBinding,
    }
    fn setup(scratch: &Scratch, destination: String) -> Setup {
        let (actor, scope, rev) = initialize(scratch, TEAM_QUEUE_VERSION);
        actor.shutdown().unwrap();
        let actor = scratch.actor();
        actor.enable_project_storage_fixture(scope, rev).unwrap();
        actor.admit_ordinary_v7_fixture(scope, rev).unwrap();
        actor.enable_team_catalog(rev).unwrap();
        let member = actor
            .mutate_team(
                scope,
                rev,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Fixture seat".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap()
            .snapshot
            .members[0]
            .clone();
        let task = actor
            .mutate_team(
                scope,
                rev + 1,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: "Exact fixture task".into(),
                    description: "No real project access".into(),
                    dependencies: vec![],
                },
            )
            .unwrap()
            .snapshot
            .tasks[0]
            .task
            .clone();
        actor
            .mutate_team(
                scope,
                rev + 2,
                TeamAction::Change(T::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member.id),
                }),
            )
            .unwrap();
        let rev = rev + 3;
        actor.enable_team_execution(rev).unwrap();
        actor.enable_model_runtime(rev).unwrap();
        let created = actor
            .create_provider_profile(
                0,
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                    &destination,
                    "fixture",
                )
                .unwrap(),
            )
            .unwrap();
        let enabled = actor
            .set_provider_profile_state(
                created.catalog_revision,
                created.version,
                ProfileState::Enabled,
            )
            .unwrap();
        let activated = actor
            .activate_provider_profile(enabled.catalog_revision, enabled.version)
            .unwrap();
        let preview = actor
            .preview_team_member_profile(TeamMemberProfileRequest {
                scope,
                expected_revision: rev,
                member: member.id,
                member_revision: member.config_revision,
                expected_binding_revision: None,
                provider_catalog_revision: activated.catalog_revision,
                profile: activated.version,
            })
            .unwrap();
        let (_, configured) = actor.bind_team_member_profile(preview).unwrap();
        Setup {
            actor,
            scope,
            task: task.id,
            revision: rev + 1,
            configured,
        }
    }
    fn prepared(
        s: &Setup,
        destination: &str,
        forged_context: bool,
    ) -> (
        ProviderRegistry,
        NativeProjectAuthority,
        VerifiedInitialPreparation,
    ) {
        let model = ModelId::new("fixture").unwrap();
        let profile = ProfileVersion::new(
            ProfileId::from_raw(s.configured.profile.id).unwrap(),
            s.configured.profile.revision,
        )
        .unwrap();
        let registry = ProviderRegistry::from_persisted_activation(
            profile,
            ApprovedProfile::confirmed_by_host(
                Endpoint::local_model_http(destination).unwrap(),
                model.clone(),
                AuthenticationMode::Anonymous,
            ),
            ActivationCredential::from_native_input(None),
        )
        .unwrap();
        let required = ProjectProviderRequirement {
            profile,
            model: &model,
            protocol: pixh_provider::registry::protocol::Protocol::OpenAiChatCompletions,
            authentication: AuthenticationMode::Anonymous,
            transport: ProfileSetupTransport::LocalLoopbackAnonymous,
            canonical_destination: destination,
        };
        let authority = registry.bind_native_project_authority(&required).unwrap();
        let snapshot = s.actor.read_team(s.scope, s.revision).unwrap();
        let context =
            team_dispatch::team_request_context(&snapshot, s.scope, s.task, s.revision, |id| {
                s.actor.read_team_execution(s.scope, s.revision, id)
            })
            .unwrap();
        let digest = if forged_context {
            [7; 32]
        } else {
            context.digest
        };
        let text = serde_json::json!({"model":"fixture","stream":true,"n":1,"messages":[{"role":"user","content":context.text}]});
        let initial = || InitialProjectRequest::prepare(text.clone(), digest).unwrap();
        // Fixture host confirmation is explicit and local; no actual OS
        // dialog or transport. Actor compares immutable preparation itself.
        let challenge = registry
            .initial_project_tool_challenge(profile, model.clone(), initial())
            .unwrap();
        let prepared = registry
            .confirm_initial_project_tool_by_host(challenge)
            .unwrap();
        let expected = prepared.binding();
        let verified = registry
            .verify_native_project_initial_preparation(
                &authority,
                &required,
                prepared,
                initial(),
                expected,
            )
            .unwrap();
        (registry, authority, verified)
    }

    #[test]
    fn actual_actor_issues_and_consumes_exact_fresh_project_arm_without_effect_or_replay() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let destination = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let scratch = Scratch::new();
        let s = setup(&scratch, destination.clone());
        assert!(
            s.actor
                .admit_project_initial_fixture(
                    s.scope,
                    s.task,
                    s.revision - 1,
                    prepared(&s, &destination, false).2
                )
                .is_err()
        );
        assert!(matches!(
            s.actor.admit_project_initial_fixture(
                s.scope,
                s.task,
                s.revision,
                prepared(&s, &destination, true).2
            ),
            Err(StoreError::RequestConflict)
        ));
        let other_destination = "http://127.0.0.1:1/v1/chat/completions";
        assert!(matches!(
            s.actor.admit_project_initial_fixture(
                s.scope,
                s.task,
                s.revision,
                prepared(&s, other_destination, false).2
            ),
            Err(StoreError::RequestConflict)
        ));
        let snapshot = s.actor.snapshot().unwrap();
        assert_eq!(snapshot.revision, s.revision);
        assert!(snapshot.runs.is_empty());
        let (registry, authority, pre) = prepared(&s, &destination, false);
        let expected = pre.binding().clone();
        let arm = s
            .actor
            .admit_project_initial_fixture(s.scope, s.task, s.revision, pre)
            .unwrap();
        assert!(fresh_receipt(arm.queued, s.revision));
        assert!(fresh_receipt(arm.armed, s.revision + 1));
        assert_eq!(
            arm.binding.selection.context_sha256,
            expected.context_sha256
        );
        assert_eq!(arm.binding.request_sha256, expected.request_sha256);
        let key = arm.binding.key;
        let fence = arm.fence;
        let revision = arm.armed.revision;
        let consumed = s.actor.consume_project_initial_arm_fixture(arm).unwrap();
        assert_eq!(consumed.binding.key, key);
        assert_eq!(consumed.fence, fence);
        assert_eq!(consumed.revision, revision);
        assert!(consumed.preparation.binding() == &expected);
        let required = ProjectProviderRequirement {
            profile: expected.profile,
            model: &expected.model,
            protocol: pixh_provider::registry::protocol::Protocol::OpenAiChatCompletions,
            authentication: AuthenticationMode::Anonymous,
            transport: ProfileSetupTransport::LocalLoopbackAnonymous,
            canonical_destination: &destination,
        };
        registry
            .verify_native_project_initial_comparison(&authority, &required, &consumed.preparation)
            .unwrap();
        // No generic text-only read/arm or second slot can reissue it.
        assert!(
            s.actor
                .read_team_execution(s.scope, revision, s.task)
                .is_err()
        );
        let actor = s.actor;
        drop(consumed); // deliberately no transport or later effect
        actor.shutdown().unwrap();
        let cold = scratch.actor();
        let prior = cold
            .prior_project_candidates_fixture(s.scope, revision)
            .unwrap();
        assert_eq!(prior.len(), 1);
        assert_eq!(prior[0].key, key);
        assert!(matches!(
            cold.admit_ordinary_v7_fixture(s.scope, revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let closed = cold
            .reconcile_prior_project_fixture(s.scope, revision, s.task, key)
            .unwrap();
        assert!(closed.intent.is_none());
        assert!(
            cold.prior_project_candidates_fixture(s.scope, closed.revision)
                .unwrap()
                .is_empty()
        );
        cold.shutdown().unwrap();
        assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    }
    #[test]
    fn fresh_project_arm_refuses_foreign_actor_and_stale_readback_without_reissuing() {
        for foreign in [true, false] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let dest = format!(
                "http://{}/v1/chat/completions",
                listener.local_addr().unwrap()
            );
            let scratch = Scratch::new();
            let s = setup(&scratch, dest.clone());
            let arm = s
                .actor
                .admit_project_initial_fixture(
                    s.scope,
                    s.task,
                    s.revision,
                    prepared(&s, &dest, false).2,
                )
                .unwrap();
            let key = arm.binding.key;
            let rev = arm.armed.revision;
            let current = if foreign {
                let other_scratch = Scratch::new();
                let other = other_scratch.actor();
                assert!(matches!(
                    other.consume_project_initial_arm_fixture(arm),
                    Err(StoreError::Unauthorized)
                ));
                other.shutdown().unwrap();
                rev
            } else {
                let changed = s
                    .actor
                    .create_workspace(
                        rev,
                        WorkspaceId::new(99).unwrap(),
                        WorkspaceEpoch::new(2).unwrap(),
                        "Unrelated",
                        2,
                    )
                    .unwrap();
                assert!(s.actor.consume_project_initial_arm_fixture(arm).is_err());
                changed
            };
            s.actor.shutdown().unwrap();
            let cold = scratch.actor();
            let candidates = cold
                .prior_project_candidates_fixture(s.scope, current)
                .unwrap();
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].key, key);
            let closed = cold
                .reconcile_prior_project_fixture(s.scope, current, s.task, key)
                .unwrap();
            assert!(closed.intent.is_none());
            cold.shutdown().unwrap();
            assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
        }
    }
}
