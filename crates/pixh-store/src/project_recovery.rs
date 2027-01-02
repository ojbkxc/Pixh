//! Explicit pre-WebView owner for reviewed prior project closure.
//! No CatalogActor, runtime, provider registry, grant, tool or external IO
//! operation is exposed. Same verified exclusive profile lease throughout.
//! Historical records are facts, never reconstructed execution authority.
use super::*;
use pixh_core::{ClosedBy, DispatchFence, Review};
use pixh_team::{Scope, TaskId};
use pixh_tool_broker::project_protocol::Stage;
use project_prior::{Captured, PriorStage};
use project_storage_readonly::{CompatibleV7OpenKind, VerifiedReadOnlyProjectStorage};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectRecoveryStage {
    Queued,
    InitialArmedUnsettled,
    ToolRequestRecorded,
    LocalReadAdmitted,
    LocalResultRecorded,
    DisclosureArmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectRecoveryCandidate {
    pub scope: Scope,
    pub task: TaskId,
    pub key: RunKey,
    pub fence: Option<DispatchFence>,
    pub revision: u64,
    pub stage: ProjectRecoveryStage,
    pub cancel_requested: bool,
    pub revocation_observed: bool,
}
impl ProjectRecoveryCandidate {
    pub fn remote_outcome_unknown(self) -> bool {
        self.stage != ProjectRecoveryStage::Queued
    }
}

fn candidate(prior: &Captured, revision: u64) -> ProjectRecoveryCandidate {
    let value = prior.candidate(revision);
    ProjectRecoveryCandidate {
        scope: value.scope,
        task: value.task,
        key: value.key,
        fence: value.fence,
        revision,
        stage: match value.stage {
            PriorStage::Queued => ProjectRecoveryStage::Queued,
            PriorStage::ArmedEmpty => ProjectRecoveryStage::InitialArmedUnsettled,
            PriorStage::Requested => ProjectRecoveryStage::ToolRequestRecorded,
            PriorStage::Admitted => ProjectRecoveryStage::LocalReadAdmitted,
            PriorStage::LocalReady => ProjectRecoveryStage::LocalResultRecorded,
            PriorStage::DisclosureArmed => ProjectRecoveryStage::DisclosureArmed,
        },
        cancel_requested: value.cancel_requested,
        revocation_observed: value.grant_revoked,
    }
}

/// Existing tag33 is a proven never-armed local queue closure, distinct
/// from tag30's armed remote-unknown outcome. No fake terminal ledger.
pub(super) fn closed_before_dispatch(
    run: &pixh_core::RunView,
    project: &project_queue::ProjectState,
) -> bool {
    run.phase == RunPhase::Closed
        && run.closed_by == Some(ClosedBy::CancelledBeforeDispatch)
        && run.cancel_requested
        && run.fence.is_none()
        && run.result_id.is_none()
        && run.review == Review::Unreviewed
        && project.armed_revision.is_none()
        && project.local_result_request.is_none()
        && project.cancel_revision.is_none()
        && project.revocation_revision.is_none()
        && project.ledger.stage() == Stage::Empty
        && project.ledger.turn().is_none()
        && project.ledger.last_revision().is_none()
        && project.ledger.terminal().is_none()
        && project.ledger.call().is_none()
        && project.ledger.admission().is_none()
        && project.ledger.output().is_none()
        && project.ledger.disclosure().is_none()
}

fn selected_scope(state: &Catalog) -> Result<Scope, StoreError> {
    let workspace = state.selected.ok_or(StoreError::InvalidInput)?;
    let desk = state
        .desks
        .get(&workspace)
        .ok_or(StoreError::CorruptState)?;
    Ok(Scope {
        workspace,
        epoch: desk.workspace.epoch(),
    })
}

fn capture_selected(state: &Catalog) -> Result<BTreeMap<RunKey, Captured>, StoreError> {
    let scope = selected_scope(state)?;
    let cohort = project_prior::capture_startup(state)?;
    if cohort
        .keys()
        .any(|key| key.workspace != scope.workspace || key.epoch != scope.epoch)
    {
        return Err(StoreError::CapabilitiesDisabled);
    }
    for desk in state.desks.values() {
        #[cfg(feature = "tool-execution-rehearsal")]
        if !desk.tool_fixtures.is_empty() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        for run in desk.workspace.list() {
            if run.phase != RunPhase::Closed && !cohort.contains_key(&run.key) {
                return Err(StoreError::CapabilitiesDisabled);
            }
        }
        for (id, retained) in &desk.project_runs {
            let key = desk.workspace.key(*id);
            if !cohort.contains_key(&key)
                && !Catalog::project_initial_closed_run(desk, *id, retained)
            {
                return Err(StoreError::CorruptState);
            }
        }
    }
    Ok(cohort)
}

pub(super) fn capture_recovery(state: &Catalog) -> Result<BTreeMap<RunKey, Captured>, StoreError> {
    let cohort = capture_selected(state)?;
    if cohort.is_empty() {
        return Err(StoreError::CapabilitiesDisabled);
    }
    Ok(cohort)
}

/// Pre-writer review owns the exact existing read-only connection and
/// exclusive lease. Opening this never writes or creates a provider DB.
pub struct ProjectRecoveryPreview {
    storage: VerifiedReadOnlyProjectStorage,
    cohort: BTreeMap<RunKey, Captured>,
    scope: Scope,
}
impl ProjectRecoveryPreview {
    pub fn open(profile: HostProfile) -> Result<Self, StoreError> {
        let storage = VerifiedReadOnlyProjectStorage::open(profile)?;
        storage.verify_compatible(CompatibleV7OpenKind::ProjectRecovery)?;
        let cohort = capture_recovery(&storage.state)?;
        let scope = selected_scope(&storage.state)?;
        Ok(Self {
            storage,
            cohort,
            scope,
        })
    }
    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn revision(&self) -> u64 {
        self.storage.head.revision
    }
    pub fn candidates(&self) -> Vec<ProjectRecoveryCandidate> {
        self.cohort
            .values()
            .map(|prior| candidate(prior, self.revision()))
            .collect()
    }
    /// Trusted native owner after affirmative review of the maintenance
    /// mode. This opens exactly one existing writable connection, but
    /// still cannot close any task without a separate exact native review.
    pub fn open_after_native_review(self) -> Result<ProjectRecoverySession, StoreError> {
        let Self {
            storage,
            cohort,
            scope,
        } = self;
        let store = storage.into_compatible(CompatibleV7OpenKind::ProjectRecovery)?;
        let session = ProjectRecoverySession {
            store,
            cohort,
            scope,
            identity: Arc::new(()),
        };
        session.verify_current()?;
        Ok(session)
    }
}

/// Sole maintenance writer. No ordinary actor or public catalog commands.
pub struct ProjectRecoverySession {
    store: CatalogStore,
    cohort: BTreeMap<RunKey, Captured>,
    scope: Scope,
    identity: Arc<()>,
}

pub struct ProjectRecoveryClosePreview {
    identity: Arc<()>,
    head: Head,
    prior: Captured,
    view: ProjectRecoveryCandidate,
}
pub struct ProjectRecoveryCloseApproval(ProjectRecoveryClosePreview);
impl ProjectRecoveryClosePreview {
    pub fn view(&self) -> ProjectRecoveryCandidate {
        self.view
    }
    /// Only the trusted native OS decision may consume this value.
    pub fn approve_by_native(self) -> ProjectRecoveryCloseApproval {
        ProjectRecoveryCloseApproval(self)
    }
    pub fn deny(self) -> ProjectRecoveryCandidate {
        self.view
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectRecoveryReceipt {
    pub scope: Scope,
    pub task: TaskId,
    pub key: RunKey,
    pub fence: Option<DispatchFence>,
    pub revision: u64,
    pub remote_outcome_unknown: bool,
}

impl ProjectRecoverySession {
    fn verify_current(&self) -> Result<(), StoreError> {
        self.store.available()?;
        if !matches!(
            self.store.write_mode()?,
            CatalogWriteMode::CompatibleV7ProjectRecovery
        ) || schema_version(&self.store.conn)? != PRODUCT_TOOL_VERSION
            || selected_scope(&self.store.state)? != self.scope
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let (state, head) = reconstruct(&self.store.conn)?;
        if state != self.store.state
            || head != self.store.head
            || capture_selected(&state)? != self.cohort
        {
            return Err(StoreError::CorruptState);
        }
        Ok(())
    }
    pub fn candidates(&self) -> Result<Vec<ProjectRecoveryCandidate>, StoreError> {
        self.verify_current()?;
        Ok(self
            .cohort
            .values()
            .map(|prior| candidate(prior, self.store.head.revision))
            .collect())
    }
    pub fn preview_close(
        &self,
        key: RunKey,
        task: TaskId,
        expected: u64,
    ) -> Result<ProjectRecoveryClosePreview, StoreError> {
        self.verify_current()?;
        if expected != self.store.head.revision {
            return Err(StoreError::RevisionConflict);
        }
        let prior = self.cohort.get(&key).ok_or(StoreError::InvalidInput)?;
        let view = candidate(prior, expected);
        if view.task != task || view.scope != self.scope {
            return Err(StoreError::InvalidInput);
        }
        Ok(ProjectRecoveryClosePreview {
            identity: self.identity.clone(),
            head: self.store.head,
            prior: prior.clone(),
            view,
        })
    }
    pub fn commit_close(
        &mut self,
        approval: ProjectRecoveryCloseApproval,
    ) -> Result<ProjectRecoveryReceipt, StoreError> {
        self.verify_current()?;
        let ProjectRecoveryClosePreview {
            identity,
            head,
            prior,
            view,
        } = approval.0;
        if !Arc::ptr_eq(&identity, &self.identity)
            || head != self.store.head
            || self.cohort.get(&view.key) != Some(&prior)
            || view != candidate(&prior, head.revision)
            || view.scope != self.scope
        {
            return Err(StoreError::RevisionConflict);
        }
        let record = prior.record(&self.store.state)?;
        if !matches!(
            record,
            project_prior::Write::Armed(_) | project_prior::Write::Queue(_)
        ) {
            return Err(StoreError::CorruptState);
        }
        let receipt = self.store.execute(
            None,
            head.revision,
            |_| Ok(Record::ProjectPrior(record)),
            true,
        )?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || head.revision.checked_add(1) != Some(receipt.revision)
            || prior
                .verify_closed(&self.store.state, head.revision)
                .is_err()
            || self.cohort.remove(&view.key).as_ref() != Some(&prior)
            || self.verify_current().is_err()
        {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(ProjectRecoveryReceipt {
            scope: view.scope,
            task: view.task,
            key: view.key,
            fence: view.fence,
            revision: receipt.revision,
            remote_outcome_unknown: view.remote_outcome_unknown(),
        })
    }
    /// Consumes the sole writer and lease even on failure. Caller must exit
    /// maintenance and perform a fresh separately approved normal startup.
    pub fn finish(self) -> Result<u64, StoreError> {
        self.verify_current()?;
        if !self.cohort.is_empty() || !self.store.state.project_initial_run_idle() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(self.store.head.revision)
    }
}
