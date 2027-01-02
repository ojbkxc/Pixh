//! Explicit product-initial actor kernel. No renderer command, file read,
//! provider transport or generic write authority. The native owner retains
//! the actual grant guard and confirmed preparation on each synchronous call.
use super::*;
use pixh_project::LiveGrantObservation;
use pixh_provider::registry::project_evidence::InitialPreparationWitness;
#[path = "project_initial_product_local.rs"]
mod local;
pub use local::{
    ActualProjectLocalReadResult, ConsumedProjectDisclosureProductArm,
    FreshProjectDisclosureProductArm, FreshProjectLocalReadArm, ProjectContinuationTerminalReceipt,
    ProjectContinuationTerminalStatus, ProjectDisclosureDenied, ProjectDisclosurePreparationTicket,
    ProjectDisclosureProductDecision, ProjectDisclosureProductReview, ProjectDisclosureProductStep,
    ProjectDisclosureProductTicket, ProjectDisclosureReviewView, ProjectLocalProductChallenge,
    ProjectLocalProductDecision, ProjectLocalProductDecisionOutcome, ProjectLocalResultReady,
};

#[derive(Clone, Copy)]
pub(in crate::service) struct ProductInitialGrant {
    fact: ProjectFact,
    scope: Scope,
    revision: u64,
}
impl ProductInitialGrant {
    fn capture(observed: &LiveGrantObservation<'_>) -> Result<Self, StoreError> {
        let current = observed.current_scope();
        let scope = Scope {
            workspace: WorkspaceId::new(current.workspace_id).ok_or(StoreError::InvalidInput)?,
            epoch: WorkspaceEpoch::new(current.workspace_epoch).ok_or(StoreError::InvalidInput)?,
        };
        let fact = ProjectFact {
            grant_id: observed.grant_id(),
            revision: observed.acquired_revision(),
            scope_sha256: observed.scope_sha256(),
        };
        if fact.grant_id == 0
            || fact.revision == 0
            || fact.revision > current.revision
            || fact.scope_sha256 == [0; 32]
        {
            return Err(StoreError::InvalidInput);
        }
        Ok(Self {
            fact,
            scope,
            revision: current.revision,
        })
    }
    fn matches(&self, scope: Scope, expected: u64, fact: ProjectFact) -> bool {
        self.scope == scope && self.revision == expected && self.fact == fact
    }
}

/// Fresh positive tag23/tag31 receipts, tied to one actor incarnation.
/// Not a historical readback, local admission or provider dispatch permit.
pub struct FreshProjectInitialProductArm(FreshProjectInitialArm);
impl FreshProjectInitialProductArm {
    pub fn key(&self) -> RunKey {
        self.0.binding.key
    }
    pub fn fence(&self) -> pixh_core::DispatchFence {
        self.0.fence
    }
    pub fn queued_revision(&self) -> u64 {
        self.0.queued.revision
    }
    pub fn armed_revision(&self) -> u64 {
        self.0.armed.revision
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.0.binding.request_sha256
    }
}

/// Move-only receipt consumed by the trusted future runtime owner. A second
/// receipt cannot be constructed from journal history or renderer data.
pub struct ConsumedProjectInitialProductArm {
    ticket: ProjectInitialProductTicket,
    preparation: VerifiedInitialPreparation,
}
impl ConsumedProjectInitialProductArm {
    pub fn into_dispatch(self) -> (ProjectInitialProductTicket, VerifiedInitialPreparation) {
        (self.ticket, self.preparation)
    }
}
pub struct ProjectInitialProductTicket {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
}
impl ProjectInitialProductTicket {
    pub fn key(&self) -> RunKey {
        self.key
    }
    pub fn fence(&self) -> pixh_core::DispatchFence {
        self.fence
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}
pub(in crate::service) struct LiveProductInitial {
    slot: Arc<()>,
    binding: TeamExecutionBinding,
    mode: project_queue::HistoricalProjectMode,
    fence: pixh_core::DispatchFence,
    revision: u64,
    witness: InitialPreparationWitness,
    local: Option<local::ProductLocalState>,
    disclosure: Option<local::result::LiveProductDisclosure>,
}

pub(in crate::service) enum ProductInitialMessage {
    Local(Box<local::ProductLocalMessage>),
    Arm {
        scope: Scope,
        task: TaskId,
        expected: u64,
        grant: ProductInitialGrant,
        preparation: Box<VerifiedInitialPreparation>,
        reply: SyncSender<Result<FreshProjectInitialProductArm, StoreError>>,
    },
    Consume {
        grant: ProductInitialGrant,
        arm: Box<FreshProjectInitialProductArm>,
        reply: SyncSender<Result<ConsumedProjectInitialProductArm, StoreError>>,
    },
    Check {
        grant: ProductInitialGrant,
        ticket: ProjectInitialProductCheck,
        reply: SyncSender<Result<(), StoreError>>,
    },
}
pub(in crate::service) struct ProjectInitialProductCheck {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
}
impl HostService {
    pub(in crate::service) fn product_initial_message(
        &mut self,
        auth: &HostAuthority,
        message: ProductInitialMessage,
    ) {
        match message {
            ProductInitialMessage::Local(message) => self.product_local_message(auth, *message),
            ProductInitialMessage::Arm {
                scope,
                task,
                expected,
                grant,
                preparation,
                reply,
            } => {
                let _ = reply.send(self.arm_product_initial(
                    auth,
                    scope,
                    task,
                    expected,
                    grant,
                    *preparation,
                ));
            }
            ProductInitialMessage::Consume { grant, arm, reply } => {
                let _ = reply.send(self.consume_product_initial(auth, grant, *arm));
            }
            ProductInitialMessage::Check {
                grant,
                ticket,
                reply,
            } => {
                let _ = reply.send(self.check_product_initial(auth, grant, &ticket));
            }
        }
    }
    fn arm_product_initial(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        task: TaskId,
        expected: u64,
        grant: ProductInitialGrant,
        preparation: VerifiedInitialPreparation,
    ) -> Result<FreshProjectInitialProductArm, StoreError> {
        self.verify_authority(auth)?;
        if !self.store.compatible_v7_project_initial()
            || self.live_project_initial_product.is_some()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !grant.matches(scope, expected, grant.fact) {
            return Err(StoreError::RevisionConflict);
        }
        if !self.store.state.project_initial_run_idle() {
            return Err(StoreError::Unavailable);
        }
        let desk = self
            .store
            .state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.team_runs.get(task).is_some() {
            return Err(StoreError::RequestConflict);
        }
        let (task, configured, selection) =
            self.checked_preparation(auth, scope, task, expected, &preparation, true)?;
        let mode = project_queue::HistoricalProjectMode {
            member_binding_revision: configured.binding_revision,
            grant: grant.fact,
        };
        self.commit_initial_arm(
            auth,
            scope,
            expected,
            task,
            selection,
            preparation,
            mode,
            true,
        )
        .map(FreshProjectInitialProductArm)
    }
    fn consume_product_initial(
        &mut self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        arm: FreshProjectInitialProductArm,
    ) -> Result<ConsumedProjectInitialProductArm, StoreError> {
        self.verify_authority(auth)?;
        if !self.store.compatible_v7_project_initial()
            || self.live_project_initial_product.is_some()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let arm = arm.0;
        if !grant.matches(arm.binding.task.scope, arm.armed.revision, arm.mode.grant) {
            return Err(StoreError::RequestConflict);
        }
        self.exact_initial_arm(auth, &arm, true)?;
        let slot = Arc::new(());
        let ticket = ProjectInitialProductTicket {
            actor: self.identity.clone(),
            slot: slot.clone(),
            key: arm.binding.key,
            fence: arm.fence,
            revision: arm.armed.revision,
        };
        self.live_project_initial_product = Some(LiveProductInitial {
            slot,
            binding: arm.binding,
            mode: arm.mode,
            fence: arm.fence,
            revision: arm.armed.revision,
            witness: arm.preparation.witness(),
            local: None,
            disclosure: None,
        });
        Ok(ConsumedProjectInitialProductArm {
            ticket,
            preparation: arm.preparation,
        })
    }
    fn check_product_initial(
        &self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        ticket: &ProjectInitialProductCheck,
    ) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.compatible_v7_project_initial()
            || !self.capabilities.runtime
            || !self.team_enabled
            || !self.team_execution_enabled
            || self.live_team_target.is_some()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let live = self
            .live_project_initial_product
            .as_ref()
            .ok_or(StoreError::Unauthorized)?;
        if !Arc::ptr_eq(&self.identity, &ticket.actor)
            || !Arc::ptr_eq(&live.slot, &ticket.slot)
            || live.binding.key != ticket.key
            || live.fence != ticket.fence
            || live.revision != ticket.revision
            || !grant.matches(live.binding.task.scope, live.revision, live.mode.grant)
        {
            return Err(StoreError::RequestConflict);
        }
        self.check_product_stage(auth, live, live.revision, Stage::Empty)
    }

    fn check_product_stage(
        &self,
        auth: &HostAuthority,
        live: &LiveProductInitial,
        revision: u64,
        stage: Stage,
    ) -> Result<(), StoreError> {
        self.check_product_stage_details(auth, live, revision, stage)
            .map(|_| ())
    }
    fn check_product_stage_details(
        &self,
        auth: &HostAuthority,
        live: &LiveProductInitial,
        revision: u64,
        stage: Stage,
    ) -> Result<ApprovedProviderMetadata, StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.compatible_v7_project_initial()
            || !self.capabilities.runtime
            || !self.team_enabled
            || !self.team_execution_enabled
            || self.live_team_target.is_some()
            || schema_version(&self.store.conn)? != PRODUCT_TOOL_VERSION
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let state = &self.store.state;
        if state.revision != revision
            || self.store.head.revision != revision
            || state.selected != Some(live.binding.task.scope.workspace)
        {
            return Err(StoreError::RevisionConflict);
        }
        let key = live.binding.key;
        let desk = state
            .desks
            .get(&key.workspace)
            .ok_or(StoreError::CorruptState)?;
        let retained = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::CorruptState)?;
        let readback = desk
            .team_runs
            .read_execution(&desk.workspace, revision, live.binding.task.task)?
            .ok_or(StoreError::CorruptState)?;
        if readback.binding != live.binding
            || readback.run.key != key
            || readback.run.phase != RunPhase::DispatchUncertain
            || readback.run.fence != Some(live.fence)
            || readback.run.cancel_requested
            || readback.run.result_id.is_some()
            || readback.result.is_some()
            || readback.termination.is_some()
            || retained.mode != live.mode
            || retained.armed_revision != Some(live.revision)
            || retained.ledger.stage() != stage
            || retained.local_result_request.is_some()
                != matches!(stage, Stage::LocalReady | Stage::DisclosureArmed)
            || retained.cancel_revision.is_some()
            || retained.revocation_revision.is_some()
        {
            return Err(StoreError::RequestConflict);
        }
        // Repeat persisted member/profile comparison after all local stage
        // changes. A valid old digest alone cannot authorize a read.
        let configured = team_member_profile::read(state, live.binding.task.scope, revision)?
            .into_iter()
            .find(|row| row.member == live.binding.task.member)
            .ok_or(StoreError::RequestConflict)?;
        if configured.binding_revision != live.mode.member_binding_revision
            || configured.member_revision != live.binding.task.member_revision
            || configured.profile.id != live.binding.selection.profile_id
            || configured.profile.revision != live.binding.selection.profile_revision
            || configured.model != live.binding.selection.model
        {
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
        let (durable, head) = reconstruct(&self.store.conn)?;
        if durable != *state || head != self.store.head {
            return Err(StoreError::CorruptState);
        }
        Ok(metadata)
    }
}
impl CatalogActor {
    /// Trusted native owner only, AFTER real affirmative native consent.
    /// Caller must retain the actual native grant guard through this call.
    /// The initial product mode still requires separate explicit team/model
    /// setup; this method never activates either or grants file authority.
    pub fn arm_project_initial_product(
        &self,
        scope: Scope,
        task: TaskId,
        expected: u64,
        grant: &LiveGrantObservation<'_>,
        preparation: VerifiedInitialPreparation,
    ) -> Result<FreshProjectInitialProductArm, StoreError> {
        let grant = ProductInitialGrant::capture(grant)?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Arm {
                scope,
                task,
                expected,
                grant,
                preparation: Box::new(preparation),
                reply,
            },
        )))?;
        receive(rx)
    }
    /// Requires a new actual observation at the committed BOTH-tag revision.
    /// This opaque receipt cannot be returned twice, even on the same actor.
    pub fn consume_project_initial_product_arm(
        &self,
        grant: &LiveGrantObservation<'_>,
        arm: FreshProjectInitialProductArm,
    ) -> Result<ConsumedProjectInitialProductArm, StoreError> {
        let grant = ProductInitialGrant::capture(grant)?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Consume {
                grant,
                arm: Box::new(arm),
                reply,
            },
        )))?;
        receive(rx)
    }
    /// Read-only current-slot comparison; NEVER a fresh admission or a
    /// transport authorization. Worker must recheck actual provider registry.
    pub fn check_project_initial_product_slot(
        &self,
        grant: &LiveGrantObservation<'_>,
        ticket: &ProjectInitialProductTicket,
    ) -> Result<(), StoreError> {
        let grant = ProductInitialGrant::capture(grant)?;
        let (reply, rx) = mpsc::sync_channel(1);
        let ticket = ProjectInitialProductCheck {
            actor: ticket.actor.clone(),
            slot: ticket.slot.clone(),
            key: ticket.key,
            fence: ticket.fence,
            revision: ticket.revision,
        };
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Check {
                grant,
                ticket,
                reply,
            },
        )))?;
        receive(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grant_fact_comparison_pins_scope_acquisition_and_current_revision() {
        let scope = Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(2).unwrap(),
        };
        let fact = ProjectFact {
            grant_id: 3,
            revision: 4,
            scope_sha256: [9; 32],
        };
        let observed = ProductInitialGrant {
            fact,
            scope,
            revision: 7,
        };
        assert!(observed.matches(scope, 7, fact));
        assert!(!observed.matches(scope, 6, fact));
        assert!(!observed.matches(
            Scope {
                epoch: WorkspaceEpoch::new(3).unwrap(),
                ..scope
            },
            7,
            fact
        ));
        assert!(!observed.matches(
            scope,
            7,
            ProjectFact {
                grant_id: 4,
                ..fact
            }
        ));
        assert!(!observed.matches(
            scope,
            7,
            ProjectFact {
                revision: 5,
                ..fact
            }
        ));
        assert!(!observed.matches(
            scope,
            7,
            ProjectFact {
                scope_sha256: [8; 32],
                ..fact
            }
        ));
    }
}
