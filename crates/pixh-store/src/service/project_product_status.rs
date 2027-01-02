//! Read-only current C5 actor projection. Historical stages are not live
//! permits, pending dialogs, filesystem success or transport observations.
use super::*;
use pixh_tool_broker::project_protocol::{Stage, Terminal};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectProductStage {
    QueuedRecorded,
    InitialArmedUnsettled,
    ToolRequestRecorded,
    LocalReadAdmitted,
    LocalResultRecorded,
    DisclosureArmed,
    Completed,
    ClosedUnknown,
    ClosedBeforeDispatch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectProductStatus {
    pub key: RunKey,
    pub revision: u64,
    pub fence: Option<pixh_core::DispatchFence>,
    pub stage: ProjectProductStage,
    pub cancel_observed: bool,
    pub revocation_observed: bool,
    pub result_id: Option<pixh_core::ResultId>,
    pub review: pixh_core::Review,
}

/// Current actual project-mode policy flags, no execution authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectProductPolicyView {
    pub revision: u64,
    pub setup_allowed: bool,
    pub run_idle: bool,
}

/// Actual final provider text of one terminal product run. No arbitrary
/// local result body, historical grant, tool arguments or raw request.
pub struct ProjectProductFinalText {
    pub key: RunKey,
    pub revision: u64,
    pub result_id: pixh_core::ResultId,
    pub text: String,
}

fn stage(
    run: &pixh_core::RunView,
    armed: bool,
    durable: Stage,
    terminal: Option<Terminal>,
) -> Result<ProjectProductStage, StoreError> {
    use ProjectProductStage::*;
    if durable == Stage::Terminal {
        if !armed
            || run.fence.is_none()
            || run.phase != RunPhase::Closed
            || run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
        {
            return Err(StoreError::CorruptState);
        }
        return match terminal {
            Some(Terminal::Completed(_)) if run.result_id.is_some() => Ok(Completed),
            Some(Terminal::Closed(_)) if run.result_id.is_none() => Ok(ClosedUnknown),
            _ => Err(StoreError::CorruptState),
        };
    }
    if terminal.is_some() || run.result_id.is_some() || run.closed_by.is_some() {
        return Err(StoreError::CorruptState);
    }
    if !armed {
        return if run.phase == RunPhase::Queued && run.fence.is_none() && durable == Stage::Empty {
            Ok(QueuedRecorded)
        } else {
            Err(StoreError::CorruptState)
        };
    }
    // Tag31 is DispatchUncertain, not ConfirmStarted. A durable stop may
    // retain Stopping; neither observation proves remote quiescence.
    if run.fence.is_none() || !matches!(run.phase, RunPhase::DispatchUncertain | RunPhase::Stopping)
    {
        return Err(StoreError::CorruptState);
    }
    match durable {
        Stage::Empty => Ok(InitialArmedUnsettled),
        Stage::Requested => Ok(ToolRequestRecorded),
        Stage::Admitted => Ok(LocalReadAdmitted),
        Stage::LocalReady => Ok(LocalResultRecorded),
        Stage::DisclosureArmed => Ok(DisclosureArmed),
        Stage::Terminal => Err(StoreError::CorruptState),
    }
}

impl HostService {
    pub(super) fn read_project_product_policy(
        &self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<ProjectProductPolicyView, StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.compatible_v7_project_initial() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.store.state.revision != expected || self.store.head.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        let run_idle = self.live_project_initial_product.is_none()
            && self.store.state.project_initial_run_idle();
        Ok(ProjectProductPolicyView {
            revision: expected,
            setup_allowed: run_idle && self.store.state.project_initial_setup_idle(),
            run_idle,
        })
    }

    pub(super) fn read_project_product_status(
        &self,
        auth: &HostAuthority,
        key: RunKey,
        expected: u64,
    ) -> Result<ProjectProductStatus, StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.compatible_v7_project_initial() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let state = &self.store.state;
        if expected != state.revision
            || expected != self.store.head.revision
            || state.selected != Some(key.workspace)
        {
            return Err(StoreError::RevisionConflict);
        }
        let desk = state
            .desks
            .get(&key.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.epoch() != key.epoch {
            return Err(StoreError::RevisionConflict);
        }
        let retained = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::InvalidInput)?;
        let run = desk.workspace.get(key)?;
        #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
        let recovered_queued = project_recovery::closed_before_dispatch(run, retained);
        #[cfg(not(all(target_os = "linux", feature = "project-storage-project-recovery")))]
        let recovered_queued = false;
        let stage = if recovered_queued {
            ProjectProductStage::ClosedBeforeDispatch
        } else {
            stage(
                run,
                retained.armed_revision.is_some(),
                retained.ledger.stage(),
                retained.ledger.terminal(),
            )?
        };
        Ok(ProjectProductStatus {
            key,
            revision: expected,
            fence: run.fence,
            stage,
            cancel_observed: retained.cancel_revision.is_some(),
            revocation_observed: retained.revocation_revision.is_some(),
            result_id: run.result_id,
            review: run.review,
        })
    }
}
impl HostService {
    /// Resolve only an actual retained task binding in the selected scope.
    /// None means no current project binding, not a proof of remote no-effect
    /// or authority to replay a lost acknowledgement.
    pub(super) fn read_project_product_task_status(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        task: pixh_team::TaskId,
        expected: u64,
    ) -> Result<Option<ProjectProductStatus>, StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.compatible_v7_project_initial() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let state = &self.store.state;
        if state.revision != expected
            || self.store.head.revision != expected
            || state.selected != Some(scope.workspace)
        {
            return Err(StoreError::RevisionConflict);
        }
        let desk = state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.epoch() != scope.epoch {
            return Err(StoreError::RevisionConflict);
        }
        let team = desk
            .team
            .read(scope, expected, expected)
            .map_err(team::domain_error)?;
        if !team.tasks.iter().any(|row| row.task.id == task) {
            return Err(StoreError::InvalidInput);
        }
        let Some(binding) = desk.team_runs.get(task) else {
            return Ok(None);
        };
        if binding.task.scope != scope || !desk.project_runs.contains_key(&binding.key.run) {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.read_project_product_status(auth, binding.key, expected)
            .map(Some)
    }

    pub(super) fn read_project_product_final_text(
        &self,
        auth: &HostAuthority,
        key: RunKey,
        expected: u64,
    ) -> Result<ProjectProductFinalText, StoreError> {
        let status = self.read_project_product_status(auth, key, expected)?;
        if status.stage != ProjectProductStage::Completed {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let result_id = status.result_id.ok_or(StoreError::CorruptState)?;
        let retained = self
            .store
            .state
            .desks
            .get(&key.workspace)
            .ok_or(StoreError::CorruptState)?
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::CorruptState)?;
        let Some(Terminal::Completed(body)) = retained.ledger.terminal() else {
            return Err(StoreError::CorruptState);
        };
        let request = RequestId::new(result_id.get()).ok_or(StoreError::CorruptState)?;
        let bytes = transcript::read_body(&self.store.conn, request, u64::from(body.bytes))?;
        if pixh_tool_broker::project_protocol::BodyRef::from_bytes(&bytes)
            .map_err(|_| StoreError::CorruptState)?
            != body
        {
            return Err(StoreError::CorruptState);
        }
        let text = String::from_utf8(bytes).map_err(|_| StoreError::CorruptState)?;
        Ok(ProjectProductFinalText {
            key,
            revision: expected,
            result_id,
            text,
        })
    }
}

impl CatalogActor {
    /// Exact selected scope and current global revision. Returns only a
    /// verified terminal provider result, never the raw local-result row.
    pub fn project_product_policy(
        &self,
        expected: u64,
    ) -> Result<ProjectProductPolicyView, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectProductPolicy(expected, reply))?;
        receive(rx)
    }

    pub fn project_product_task_status(
        &self,
        scope: pixh_team::Scope,
        task: pixh_team::TaskId,
        expected: u64,
    ) -> Result<Option<ProjectProductStatus>, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectProductTaskStatus(
            scope, task, expected, reply,
        ))?;
        receive(rx)
    }

    pub fn project_product_final_text(
        &self,
        key: RunKey,
        expected: u64,
    ) -> Result<ProjectProductFinalText, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectProductFinalText(key, expected, reply))?;
        receive(rx)
    }

    /// Atomic scope/CAS read of the current exclusively leased actor's
    /// verified journal projection. Not a fresh disk audit or a permit.
    pub fn project_product_status(
        &self,
        key: RunKey,
        expected: u64,
    ) -> Result<ProjectProductStatus, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectProductStatus(key, expected, reply))?;
        receive(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{ClosedBy, DispatchFence, ResultId, Review, RunView};
    use pixh_tool_broker::project_protocol::{BodyRef, CloseReason};

    #[test]
    fn durable_stages_never_infer_effects_and_require_exact_terminal_core_state() {
        let mut run = RunView {
            key: RunKey {
                workspace: WorkspaceId::new(1).unwrap(),
                epoch: WorkspaceEpoch::new(2).unwrap(),
                run: RunId::new(3).unwrap(),
            },
            phase: RunPhase::Queued,
            fence: None,
            cancel_requested: false,
            closed_by: None,
            result_id: None,
            review: Review::Unreviewed,
        };
        assert_eq!(
            stage(&run, false, Stage::Empty, None).unwrap(),
            ProjectProductStage::QueuedRecorded
        );
        assert!(stage(&run, false, Stage::Admitted, None).is_err());
        run.phase = RunPhase::DispatchUncertain;
        run.fence = Some(DispatchFence::from_persisted(1).unwrap());
        for (durable, expected) in [
            (Stage::Empty, ProjectProductStage::InitialArmedUnsettled),
            (Stage::Requested, ProjectProductStage::ToolRequestRecorded),
            (Stage::Admitted, ProjectProductStage::LocalReadAdmitted),
            (Stage::LocalReady, ProjectProductStage::LocalResultRecorded),
            (Stage::DisclosureArmed, ProjectProductStage::DisclosureArmed),
        ] {
            assert_eq!(stage(&run, true, durable, None).unwrap(), expected);
        }
        let unknown = Some(Terminal::Closed(CloseReason::ContinuationOutcomeUnknown));
        assert!(stage(&run, true, Stage::Terminal, unknown).is_err());
        run.phase = RunPhase::Closed;
        run.closed_by = Some(ClosedBy::ConfirmedExit);
        assert_eq!(
            stage(&run, true, Stage::Terminal, unknown).unwrap(),
            ProjectProductStage::ClosedUnknown
        );
        let result = Some(Terminal::Completed(
            BodyRef::from_bytes(b"synthetic").unwrap(),
        ));
        assert!(stage(&run, true, Stage::Terminal, result).is_err());
        run.result_id = Some(ResultId::new(4).unwrap());
        assert!(stage(&run, true, Stage::Terminal, unknown).is_err());
        assert_eq!(
            stage(&run, true, Stage::Terminal, result).unwrap(),
            ProjectProductStage::Completed
        );
    }
}
