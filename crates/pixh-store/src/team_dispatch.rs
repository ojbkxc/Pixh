//! Staged team-to-core queue binding. No renderer entrypoint, provider call,
//! schema migration, or dispatch authority. The sole catalog actor must
//! commit this binding and the core Queue transition in ONE journal record.
//! A separate fresh, authorized arm operation is required to produce Launch.
use super::{ModelSelection, StoreError};
use pixh_core::{Command, RunKey, RunPhase, Workspace};
use pixh_team::{MemberId, MemberKind, Scope, Status, TaskId, TaskKind, TeamCatalog};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaskExpectation {
    pub scope: Scope,
    pub task: TaskId,
    pub task_revision: u64,
    pub assignment_revision: u64,
    pub dependency_revision: u64,
    pub member: MemberId,
    pub member_revision: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Binding {
    pub task: TaskExpectation,
    pub key: RunKey,
    pub authorized_revision: u64,
    // The existing validated model selection includes the transcript/context
    // digest. Neither this field nor request_sha256 proves host consent.
    pub selection: ModelSelection,
    pub request_sha256: [u8; 32],
}

impl Binding {
    pub fn selection_sha256(&self) -> [u8; 32] {
        self.selection.digest()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct TeamRunBindings(
    BTreeMap<TaskId, Binding>,
    BTreeMap<TaskId, TeamResult>,
    BTreeMap<TaskId, super::ModelEndReason>,
);

use super::{Connection, Digest, MAX_REPLY_BODY_BYTES, ModelEndReason, RequestId, Sha256};
use pixh_core::{DispatchFence, ResultId, Review, ReviewId, RunView};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FencedTarget {
    pub key: RunKey,
    pub task: TaskId,
    pub fence: DispatchFence,
    pub selection_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
}
impl FencedTarget {
    pub fn from_binding(binding: &Binding, fence: DispatchFence) -> Self {
        Self {
            key: binding.key,
            task: binding.task.task,
            fence,
            selection_sha256: binding.selection.digest(),
            request_sha256: binding.request_sha256,
        }
    }
    fn encode(self, out: &mut Vec<u8>) {
        for n in [
            self.key.workspace.get(),
            self.key.epoch.get(),
            self.key.run.get(),
            self.task.get(),
            self.fence.get(),
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&self.selection_sha256);
        out.extend_from_slice(&self.request_sha256);
    }
    fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        if raw.len() < 105 {
            return Err(StoreError::CorruptState);
        }
        let n = |i: usize| super::u64_at(raw, 1 + i * 8);
        Ok(Self {
            key: RunKey {
                workspace: pixh_core::WorkspaceId::new(n(0)?).ok_or(StoreError::CorruptState)?,
                epoch: pixh_core::WorkspaceEpoch::new(n(1)?).ok_or(StoreError::CorruptState)?,
                run: pixh_core::RunId::new(n(2)?).ok_or(StoreError::CorruptState)?,
            },
            task: TaskId::new(n(3)?).ok_or(StoreError::CorruptState)?,
            fence: DispatchFence::from_persisted(n(4)?).ok_or(StoreError::CorruptState)?,
            selection_sha256: raw[41..73]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
            request_sha256: raw[73..105]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Settlement {
    Complete {
        target: FencedTarget,
        body: String,
    },
    End {
        target: FencedTarget,
        reason: ModelEndReason,
    },
    Review {
        target: FencedTarget,
        result: ResultId,
        accept: bool,
    },
    Cancel {
        target: FencedTarget,
    },
}
impl std::fmt::Debug for Settlement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TeamSettlement")
            .field("target", &self.target())
            .finish_non_exhaustive()
    }
}
fn valid_body(body: &str) -> Result<(), StoreError> {
    if body.len() > MAX_REPLY_BODY_BYTES {
        return Err(StoreError::Bound);
    }
    if body.trim().is_empty() || body.contains('\0') {
        return Err(StoreError::InvalidInput);
    }
    Ok(())
}
impl Settlement {
    pub(super) fn target(&self) -> FencedTarget {
        match self {
            Self::Complete { target, .. }
            | Self::End { target, .. }
            | Self::Review { target, .. }
            | Self::Cancel { target } => *target,
        }
    }
    pub(super) fn body_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Complete { body, .. } => Some(body.as_bytes()),
            _ => None,
        }
    }
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            Self::Complete { .. } => 13,
            Self::End { .. } => 14,
            Self::Review { .. } => 15,
            Self::Cancel { .. } => 16,
        });
        self.target().encode(out);
        match self {
            Self::Complete { body, .. } => {
                out.extend_from_slice(&(body.len() as u64).to_le_bytes());
                out.extend_from_slice(&Sha256::digest(body.as_bytes()));
            }
            Self::End { reason, .. } => out.push(match reason {
                ModelEndReason::NotAttempted => 1,
                ModelEndReason::RemoteOutcomeUnknown => 2,
            }),
            Self::Review { result, accept, .. } => {
                out.extend_from_slice(&result.get().to_le_bytes());
                out.push(u8::from(*accept));
            }
            Self::Cancel { .. } => {}
        }
    }
    pub(super) fn decode(
        raw: &[u8],
        conn: &Connection,
        request: RequestId,
    ) -> Result<Self, StoreError> {
        let target = FencedTarget::decode(raw)?;
        match raw[0] {
            13 if raw.len() == 145 => {
                let n = super::u64_at(raw, 105)?;
                if n == 0 || n > MAX_REPLY_BODY_BYTES as u64 {
                    return Err(StoreError::CorruptState);
                }
                let bytes = super::transcript::read_body(conn, request, n)?;
                if Sha256::digest(&bytes)[..] != raw[113..145] {
                    return Err(StoreError::CorruptState);
                }
                let body = String::from_utf8(bytes).map_err(|_| StoreError::CorruptState)?;
                valid_body(&body).map_err(|_| StoreError::CorruptState)?;
                Ok(Self::Complete { target, body })
            }
            14 if raw.len() == 106 => Ok(Self::End {
                target,
                reason: match raw[105] {
                    1 => ModelEndReason::NotAttempted,
                    2 => ModelEndReason::RemoteOutcomeUnknown,
                    _ => return Err(StoreError::CorruptState),
                },
            }),
            15 if raw.len() == 114 => Ok(Self::Review {
                target,
                result: ResultId::new(super::u64_at(raw, 105)?).ok_or(StoreError::CorruptState)?,
                accept: match raw[113] {
                    0 => false,
                    1 => true,
                    _ => return Err(StoreError::CorruptState),
                },
            }),
            16 if raw.len() == 105 => Ok(Self::Cancel { target }),
            _ => Err(StoreError::CorruptState),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TeamResult {
    pub id: ResultId,
    pub body: String,
}
impl std::fmt::Debug for TeamResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TeamResult")
            .field("id", &self.id)
            .field("bytes", &self.body.len())
            .finish()
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutionReadback {
    pub revision: u64,
    pub workspace_revision: u64,
    pub binding: Binding,
    pub run: RunView,
    pub result: Option<TeamResult>,
    pub termination: Option<ModelEndReason>,
}
impl TeamRunBindings {
    pub(super) fn read_execution(
        &self,
        workspace: &Workspace,
        revision: u64,
        task: TaskId,
    ) -> Result<Option<ExecutionReadback>, StoreError> {
        let Some(binding) = self.get(task) else {
            return Ok(None);
        };
        Ok(Some(ExecutionReadback {
            revision,
            workspace_revision: workspace.revision(),
            binding: binding.clone(),
            run: *workspace.get(binding.key)?,
            result: self.1.get(&task).cloned(),
            termination: self.2.get(&task).copied(),
        }))
    }

    fn accepted(&self, workspace: &Workspace, task: TaskId) -> bool {
        self.get(task)
            .zip(self.1.get(&task))
            .is_some_and(|(binding, result)| {
                workspace.get(binding.key).is_ok_and(|run| {
                    run.phase == RunPhase::Closed
                        && run.result_id == Some(result.id)
                        && matches!(run.review, Review::Accepted(_))
                        && !run.cancel_requested
                })
            })
    }

    pub(super) fn settle(
        &mut self,
        workspace: &mut Workspace,
        request: RequestId,
        settlement: &Settlement,
    ) -> Result<(), StoreError> {
        let target = settlement.target();
        let binding = self.get(target.task).ok_or(StoreError::InvalidInput)?;
        if binding.key != target.key
            || binding.selection.digest() != target.selection_sha256
            || binding.request_sha256 != target.request_sha256
        {
            return Err(StoreError::RequestConflict);
        }
        let run = *workspace.get(target.key)?;
        if run.fence != Some(target.fence) {
            return Err(StoreError::Core(pixh_core::Error::WrongFence));
        }
        let step = |workspace: &mut Workspace, command: Command| -> Result<(), StoreError> {
            let p = workspace.propose(workspace.revision(), command)?;
            if !p.changed() || p.intent().is_some() {
                return Err(StoreError::Core(pixh_core::Error::InvalidPhase));
            }
            *workspace = p.into_next();
            Ok(())
        };
        match settlement {
            Settlement::Complete { body, .. } => {
                valid_body(body)?;
                if run.phase != RunPhase::DispatchUncertain
                    || run.cancel_requested
                    || self.1.contains_key(&target.task)
                    || self.2.contains_key(&target.task)
                {
                    return Err(StoreError::Core(pixh_core::Error::InvalidPhase));
                }
                let id = ResultId::new(request.get()).ok_or(StoreError::CorruptState)?;
                step(
                    workspace,
                    Command::ConfirmExit {
                        key: target.key,
                        fence: target.fence,
                    },
                )?;
                step(
                    workspace,
                    Command::RecordResult {
                        key: target.key,
                        fence: target.fence,
                        result: id,
                    },
                )?;
                self.1.insert(
                    target.task,
                    TeamResult {
                        id,
                        body: body.clone(),
                    },
                );
            }
            Settlement::End { reason, .. } => {
                if run.phase != RunPhase::DispatchUncertain
                    || self.1.contains_key(&target.task)
                    || self.2.contains_key(&target.task)
                {
                    return Err(StoreError::Core(pixh_core::Error::InvalidPhase));
                }
                let command = match reason {
                    ModelEndReason::NotAttempted => Command::ConfirmNoEffect {
                        key: target.key,
                        fence: target.fence,
                    },
                    ModelEndReason::RemoteOutcomeUnknown => Command::ConfirmExit {
                        key: target.key,
                        fence: target.fence,
                    },
                };
                step(workspace, command)?;
                self.2.insert(target.task, *reason);
            }
            Settlement::Review { result, accept, .. } => {
                if self.1.get(&target.task).map(|r| r.id) != Some(*result)
                    || run.cancel_requested
                    || run.review != Review::Unreviewed
                {
                    return Err(StoreError::Core(pixh_core::Error::InvalidPhase));
                }
                let reviewer = ReviewId::new(request.get()).ok_or(StoreError::CorruptState)?;
                step(
                    workspace,
                    Command::ReviewResult {
                        key: target.key,
                        result: *result,
                        reviewer,
                        accept: *accept,
                    },
                )?;
            }
            Settlement::Cancel { .. } => {
                if run.phase != RunPhase::DispatchUncertain || run.cancel_requested {
                    return Err(StoreError::Core(pixh_core::Error::InvalidPhase));
                }
                step(workspace, Command::RequestCancel(target.key))?;
            }
        }
        Ok(())
    }
}

fn exact_task(
    bindings: &TeamRunBindings,
    workspace: &Workspace,
    team: &TeamCatalog,
    current_revision: u64,
    expected_revision: u64,
    expected: &TaskExpectation,
) -> Result<(), StoreError> {
    if current_revision != expected_revision {
        return Err(StoreError::RevisionConflict);
    }
    let snapshot = team
        .read(expected.scope, current_revision, expected_revision)
        .map_err(|_| StoreError::InvalidInput)?;
    let row = snapshot
        .tasks
        .iter()
        .find(|row| row.task.id == expected.task)
        .ok_or(StoreError::InvalidInput)?;
    let task = &row.task;
    if task.kind != TaskKind::PlannedExecution
        || !(row.status == Status::ExecutionPrerequisitesMet
            || (row.status == Status::DependencyBlocked
                && !row.blocked_by.is_empty()
                && row
                    .blocked_by
                    .iter()
                    .all(|id| bindings.accepted(workspace, *id))))
        || task.assignee != Some(expected.member)
        || task.modified_revision != expected.task_revision
        || task.assignment_revision != expected.assignment_revision
        || task.dependency_revision != expected.dependency_revision
    {
        return Err(StoreError::InvalidInput);
    }
    let member = snapshot
        .members
        .iter()
        .find(|member| member.id == expected.member)
        .ok_or(StoreError::InvalidInput)?;
    if member.kind != MemberKind::AgentSeat || member.config_revision != expected.member_revision {
        return Err(StoreError::InvalidInput);
    }
    Ok(())
}

impl TeamRunBindings {
    pub(super) fn bindings(&self) -> impl Iterator<Item = &Binding> {
        self.0.values()
    }
    pub(super) fn get(&self, task: TaskId) -> Option<&Binding> {
        self.0.get(&task)
    }

    /// Build both next states from the exact current actor-owned projections.
    /// This returns no Intent and mutates neither source. A caller must use
    /// Catalog's global run-ID allocator and enforce selected scope; this
    /// per-workspace primitive additionally verifies epoch and core revision.
    /// Retry/reassignment of any bound task is deliberately not supported.
    pub(super) fn propose_queue(
        &self,
        team: &TeamCatalog,
        workspace: &Workspace,
        current_revision: u64,
        expected_revision: u64,
        expected_workspace_revision: u64,
        binding: Binding,
    ) -> Result<(Self, Workspace), StoreError> {
        let expected = &binding.task;
        if binding.authorized_revision != expected_revision
            || binding.key.workspace != expected.scope.workspace
            || binding.key.epoch != expected.scope.epoch
            || workspace.id() != expected.scope.workspace
            || workspace.epoch() != expected.scope.epoch
            || self.0.contains_key(&expected.task)
            || self.0.values().any(|row| row.key == binding.key)
        {
            return Err(StoreError::InvalidInput);
        }
        binding.selection.validate()?;
        exact_task(
            self,
            workspace,
            team,
            current_revision,
            expected_revision,
            expected,
        )?;
        // Reuse the actual core capacity, scope, run-ID and revision guards.
        let proposal =
            workspace.propose(expected_workspace_revision, Command::Queue(binding.key))?;
        if !proposal.changed() || proposal.intent().is_some() {
            return Err(StoreError::CorruptState);
        }
        let next_workspace = proposal.into_next();
        let run = next_workspace.get(binding.key)?;
        if run.phase != RunPhase::Queued || run.fence.is_some() || run.cancel_requested {
            return Err(StoreError::CorruptState);
        }
        let mut next = self.clone();
        if next.0.insert(expected.task, binding).is_some() {
            return Err(StoreError::CorruptState);
        }
        Ok((next, next_workspace))
    }

    /// Pre-arm check only. Neither a queued row nor this successful check is
    /// an authorization to send. The future actor must verify actual member
    /// configuration, approved prepared request, current provider incarnation,
    /// selected scope, and atomically commit a fresh fenced arm before any
    /// effect. No arm is implemented here.
    pub(super) fn verify_queued(
        &self,
        team: &TeamCatalog,
        workspace: &Workspace,
        current_revision: u64,
        expected_revision: u64,
        binding: &Binding,
    ) -> Result<(), StoreError> {
        if current_revision <= binding.authorized_revision
            || self.get(binding.task.task) != Some(binding)
        {
            return Err(StoreError::InvalidInput);
        }
        exact_task(
            self,
            workspace,
            team,
            current_revision,
            expected_revision,
            &binding.task,
        )?;
        let run = workspace.get(binding.key)?;
        if run.phase != RunPhase::Queued || run.fence.is_some() || run.cancel_requested {
            return Err(StoreError::InvalidInput);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct QueueRecord {
    pub(super) binding: Binding,
    pub(super) workspace_revision: u64,
}

impl QueueRecord {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        let b = &self.binding;
        out.push(10);
        for n in [
            b.key.workspace.get(),
            b.key.epoch.get(),
            b.key.run.get(),
            b.authorized_revision,
            self.workspace_revision,
            b.task.task.get(),
            b.task.task_revision,
            b.task.assignment_revision,
            b.task.dependency_revision,
            b.task.member.get(),
            b.task.member_revision,
            b.selection.profile_id,
            b.selection.profile_revision,
            b.selection.model.len() as u64,
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&b.selection.context_sha256);
        out.extend_from_slice(&b.request_sha256);
        out.extend_from_slice(b.selection.model.as_bytes());
    }

    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        const FIXED: usize = 1 + 14 * 8 + 64;
        if raw.first() != Some(&10) || raw.len() < FIXED || raw.len() > FIXED + 256 {
            return Err(StoreError::CorruptState);
        }
        let n = |i: usize| super::u64_at(raw, 1 + i * 8);
        let key = RunKey {
            workspace: pixh_core::WorkspaceId::new(n(0)?).ok_or(StoreError::CorruptState)?,
            epoch: pixh_core::WorkspaceEpoch::new(n(1)?).ok_or(StoreError::CorruptState)?,
            run: pixh_core::RunId::new(n(2)?).ok_or(StoreError::CorruptState)?,
        };
        let len = usize::try_from(n(13)?).map_err(|_| StoreError::CorruptState)?;
        if len == 0 || len != raw.len() - FIXED {
            return Err(StoreError::CorruptState);
        }
        let selection = ModelSelection {
            profile_id: n(11)?,
            profile_revision: n(12)?,
            model: std::str::from_utf8(&raw[FIXED..])
                .map_err(|_| StoreError::CorruptState)?
                .to_owned(),
            context_sha256: raw[FIXED - 64..FIXED - 32]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
        };
        selection.validate().map_err(|_| StoreError::CorruptState)?;
        Ok(Self {
            binding: Binding {
                task: TaskExpectation {
                    scope: Scope {
                        workspace: key.workspace,
                        epoch: key.epoch,
                    },
                    task: TaskId::new(n(5)?).ok_or(StoreError::CorruptState)?,
                    task_revision: n(6)?,
                    assignment_revision: n(7)?,
                    dependency_revision: n(8)?,
                    member: MemberId::new(n(9)?).ok_or(StoreError::CorruptState)?,
                    member_revision: n(10)?,
                },
                key,
                authorized_revision: n(3)?,
                selection,
                request_sha256: raw[FIXED - 32..FIXED]
                    .try_into()
                    .map_err(|_| StoreError::CorruptState)?,
            },
            workspace_revision: n(4)?,
        })
    }
}

impl TeamRunBindings {
    pub(super) fn contains_run(&self, key: RunKey) -> bool {
        self.0.values().any(|row| row.key == key)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Candidate durable arm record. It identifies the *already committed* queue
/// binding and the exact prepared request approved by the native owner.
/// These hashes are not consent tokens. No caller may construct a production
/// record from renderer data, a recovered queue, or an unapproved request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArmRecord {
    pub key: RunKey,
    pub task: TaskId,
    pub approval_revision: u64,
    pub workspace_revision: u64,
    pub selection_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
}

impl ArmRecord {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.push(12);
        for n in [
            self.key.workspace.get(),
            self.key.epoch.get(),
            self.key.run.get(),
            self.task.get(),
            self.approval_revision,
            self.workspace_revision,
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&self.selection_sha256);
        out.extend_from_slice(&self.request_sha256);
    }

    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        if raw.first() != Some(&12) || raw.len() != 113 {
            return Err(StoreError::CorruptState);
        }
        let n = |i: usize| super::u64_at(raw, 1 + i * 8);
        Ok(Self {
            key: RunKey {
                workspace: pixh_core::WorkspaceId::new(n(0)?).ok_or(StoreError::CorruptState)?,
                epoch: pixh_core::WorkspaceEpoch::new(n(1)?).ok_or(StoreError::CorruptState)?,
                run: pixh_core::RunId::new(n(2)?).ok_or(StoreError::CorruptState)?,
            },
            task: TaskId::new(n(3)?).ok_or(StoreError::CorruptState)?,
            approval_revision: n(4)?,
            workspace_revision: n(5)?,
            selection_sha256: raw[49..81]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
            request_sha256: raw[81..113]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
        })
    }
}

impl TeamRunBindings {
    /// Proposed transition only, never effect execution. The future sole
    /// actor must commit it before returning this exact Launch intent. The
    /// live native owner must consume its original process-local prepared
    /// request after a real affirmative OS decision; this method cannot
    /// authenticate that decision. Replay must discard the intent.
    pub(super) fn propose_arm(
        &self,
        team: &TeamCatalog,
        workspace: &Workspace,
        current_revision: u64,
        record: &ArmRecord,
    ) -> Result<(Workspace, pixh_core::Intent), StoreError> {
        let binding = self.get(record.task).ok_or(StoreError::InvalidInput)?;
        if binding.key != record.key
            || binding.selection.digest() != record.selection_sha256
            || binding.request_sha256 != record.request_sha256
        {
            return Err(StoreError::InvalidInput);
        }
        self.verify_queued(
            team,
            workspace,
            current_revision,
            record.approval_revision,
            binding,
        )?;
        let proposed =
            workspace.propose(record.workspace_revision, Command::ArmDispatch(record.key))?;
        let Some(intent @ pixh_core::Intent::Launch { key, fence }) = proposed.intent() else {
            return Err(StoreError::CorruptState);
        };
        if !proposed.changed() || key != record.key {
            return Err(StoreError::CorruptState);
        }
        let next = proposed.into_next();
        let run = next.get(key)?;
        if run.phase != RunPhase::DispatchUncertain
            || run.fence != Some(fence)
            || run.cancel_requested
            || run.result_id.is_some()
        {
            return Err(StoreError::CorruptState);
        }
        Ok((next, intent))
    }

    /// Journal reconstruction cannot grant any execution authority. The
    /// deterministic next workspace is the only returned state.
    #[cfg(test)]
    pub(super) fn replay_arm(
        &self,
        team: &TeamCatalog,
        workspace: &Workspace,
        current_revision: u64,
        record: &ArmRecord,
    ) -> Result<Workspace, StoreError> {
        self.propose_arm(team, workspace, current_revision, record)
            .map(|(workspace, _)| workspace)
    }
}

/// Pure canonical context construction shared by the native runtime and
/// actor. The precise snapshot/lookup must be obtained from the same actor
/// at the pinned global revision. No dispatch, consent, or provider effect.
pub struct TeamRequestContext {
    pub task: TaskExpectation,
    pub text: String,
    pub digest: [u8; 32],
}

pub fn team_request_context(
    snapshot: &pixh_team::Snapshot,
    scope: Scope,
    task_id: TaskId,
    revision: u64,
    mut lookup: impl FnMut(TaskId) -> Result<Option<ExecutionReadback>, StoreError>,
) -> Result<TeamRequestContext, StoreError> {
    use serde_json::json;
    if snapshot.scope != scope || snapshot.revision != revision {
        return Err(StoreError::InvalidInput);
    }
    let task = &snapshot
        .tasks
        .iter()
        .find(|row| row.task.id == task_id)
        .ok_or(StoreError::InvalidInput)?
        .task;
    if task.kind != TaskKind::PlannedExecution {
        return Err(StoreError::InvalidInput);
    }
    let member = snapshot
        .members
        .iter()
        .find(|m| Some(m.id) == task.assignee && m.kind == MemberKind::AgentSeat)
        .ok_or(StoreError::InvalidInput)?;
    let expectation = TaskExpectation {
        scope,
        task: task.id,
        task_revision: task.modified_revision,
        assignment_revision: task.assignment_revision,
        dependency_revision: task.dependency_revision,
        member: member.id,
        member_revision: member.config_revision,
    };
    let mut dependencies = Vec::new();
    for id in &task.dependencies {
        let dependency = snapshot
            .tasks
            .iter()
            .find(|r| r.task.id == *id)
            .ok_or(StoreError::InvalidInput)?;
        if dependency.status == Status::ManualCompleted {
            dependencies.push(json!({"taskId":id.get().to_string(),"manualCompleted":true}));
            continue;
        }
        let result = lookup(*id)?.ok_or(StoreError::InvalidInput)?;
        let body = result.result.ok_or(StoreError::InvalidInput)?;
        if result.revision != revision
            || result.binding.task.scope != scope
            || result.binding.task.task != *id
            || result.run.key != result.binding.key
            || result.run.phase != RunPhase::Closed
            || result.run.result_id != Some(body.id)
            || result.run.cancel_requested
            || !matches!(result.run.review, Review::Accepted(_))
            || result.termination.is_some()
        {
            return Err(StoreError::InvalidInput);
        }
        dependencies.push(json!({"taskId":id.get().to_string(),"resultId":body.id.get().to_string(),"acceptedResult":body.body}));
    }
    let text=serde_json::to_string(&json!({"taskTitle":task.title,"taskDescription":task.description,"memberRole":member.role_label,"dependencies":dependencies})).map_err(|_|StoreError::Bound)?;
    if text.len() > 1024 * 1024 {
        return Err(StoreError::Bound);
    }
    let digest = request_context_digest(&expectation, &text);
    Ok(TeamRequestContext {
        task: expectation,
        text,
        digest,
    })
}

/// Domain-separated digest of exact task routing facts and UTF-8 context.
/// Caller constructs context only from pinned actor readback in the private
/// native rehearsal; a digest is not authorization.
pub fn request_context_digest(task: &TaskExpectation, text: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"PIXH-team-request-context-v1\0");
    for n in [
        task.scope.workspace.get(),
        task.scope.epoch.get(),
        task.task.get(),
        task.task_revision,
        task.assignment_revision,
        task.dependency_revision,
        task.member.get(),
        task.member_revision,
        text.len() as u64,
    ] {
        h.update(n.to_le_bytes());
    }
    h.update(text.as_bytes());
    h.finalize().into()
}
#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{RunId, WorkspaceEpoch, WorkspaceId};
    use pixh_team::Command as TeamCommand;

    struct Fixture {
        team: TeamCatalog,
        workspace: Workspace,
        revision: u64,
        binding: Binding,
    }

    fn fixture(blocked: bool) -> Fixture {
        let scope = Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(2).unwrap(),
        };
        let member = MemberId::new(1).unwrap();
        let task = TaskId::new(2).unwrap();
        let dependency = TaskId::new(1).unwrap();
        let mut team = TeamCatalog::new(scope);
        let mut revision = 0;
        let commands = [
            TeamCommand::CreateMember {
                id: member,
                kind: MemberKind::AgentSeat,
                name: "Fixture agent seat".into(),
                role_label: "Reviewer".into(),
            },
            TeamCommand::CreateTask {
                id: dependency,
                kind: TaskKind::HumanManual,
                title: "Prerequisite".into(),
                description: "".into(),
                dependencies: Vec::new(),
            },
            TeamCommand::CreateTask {
                id: task,
                kind: TaskKind::PlannedExecution,
                title: "Synthetic task".into(),
                description: "Local fixture only".into(),
                dependencies: if blocked {
                    vec![dependency]
                } else {
                    Vec::new()
                },
            },
        ];
        for command in commands {
            let next = team.propose(scope, revision, revision, command).unwrap();
            revision = next.revision();
            team = next.into_projection();
        }
        let snapshot = team.read(scope, revision, revision).unwrap();
        let row = snapshot
            .tasks
            .iter()
            .find(|row| row.task.id == task)
            .unwrap();
        let next = team
            .propose(
                scope,
                revision,
                revision,
                TeamCommand::Assign {
                    task,
                    expected_assignment_revision: row.task.assignment_revision,
                    member: Some(member),
                },
            )
            .unwrap();
        revision = next.revision();
        team = next.into_projection();
        let snapshot = team.read(scope, revision, revision).unwrap();
        let row = snapshot
            .tasks
            .iter()
            .find(|row| row.task.id == task)
            .unwrap();
        let expected = TaskExpectation {
            scope,
            task,
            task_revision: row.task.modified_revision,
            assignment_revision: row.task.assignment_revision,
            dependency_revision: row.task.dependency_revision,
            member,
            member_revision: snapshot.members[0].config_revision,
        };
        let workspace = Workspace::new(scope.workspace, scope.epoch, 1).unwrap();
        let binding = Binding {
            task: expected,
            key: workspace.key(RunId::new(1).unwrap()),
            authorized_revision: revision,
            selection: ModelSelection {
                profile_id: 1,
                profile_revision: 3,
                model: "fixture-model".into(),
                context_sha256: [4; 32],
            },
            request_sha256: [5; 32],
        };
        Fixture {
            team,
            workspace,
            revision,
            binding,
        }
    }

    #[test]
    fn exact_task_maps_to_real_core_queue_without_effect() {
        let f = fixture(false);
        let ledger = TeamRunBindings::default();
        let (next, workspace) = ledger
            .propose_queue(
                &f.team,
                &f.workspace,
                f.revision,
                f.revision,
                f.workspace.revision(),
                f.binding.clone(),
            )
            .unwrap();
        assert_eq!(ledger.get(f.binding.task.task), None);
        assert_eq!(f.workspace.list().count(), 0);
        assert_eq!(next.get(f.binding.task.task), Some(&f.binding));
        let run = workspace.get(f.binding.key).unwrap();
        assert_eq!(run.phase, RunPhase::Queued);
        assert_eq!(run.fence, None);
        assert_eq!(run.result_id, None);
        next.verify_queued(
            &f.team,
            &workspace,
            f.revision + 1,
            f.revision + 1,
            &f.binding,
        )
        .unwrap();
        // Same deterministic projection is the replay primitive; no launch.
        assert_eq!(
            ledger
                .propose_queue(
                    &f.team,
                    &f.workspace,
                    f.revision,
                    f.revision,
                    f.workspace.revision(),
                    f.binding.clone()
                )
                .unwrap(),
            (next.clone(), workspace.clone())
        );
        assert!(
            next.propose_queue(
                &f.team,
                &workspace,
                f.revision,
                f.revision,
                workspace.revision(),
                f.binding.clone()
            )
            .is_err()
        );
        let canceled = workspace
            .propose(workspace.revision(), Command::RequestCancel(f.binding.key))
            .unwrap();
        assert_eq!(canceled.intent(), None);
        assert!(
            next.verify_queued(
                &f.team,
                &canceled.into_next(),
                f.revision + 1,
                f.revision + 1,
                &f.binding
            )
            .is_err()
        );
    }

    #[test]
    fn refuses_scope_dependency_stale_revision_and_mutated_binding() {
        let f = fixture(false);
        let ledger = TeamRunBindings::default();
        let mutators: [fn(&mut Binding); 7] = [
            |x: &mut Binding| x.task.task_revision += 1,
            |x: &mut Binding| x.task.assignment_revision += 1,
            |x: &mut Binding| x.task.dependency_revision += 1,
            |x: &mut Binding| x.task.member_revision += 1,
            |x: &mut Binding| x.authorized_revision += 1,
            |x: &mut Binding| x.selection.profile_id = 0,
            |x: &mut Binding| x.key.epoch = WorkspaceEpoch::new(3).unwrap(),
        ];
        for mutator in mutators {
            let mut invalid = f.binding.clone();
            mutator(&mut invalid);
            assert!(
                ledger
                    .propose_queue(
                        &f.team,
                        &f.workspace,
                        f.revision,
                        f.revision,
                        f.workspace.revision(),
                        invalid
                    )
                    .is_err()
            );
        }
        assert!(
            ledger
                .propose_queue(
                    &f.team,
                    &f.workspace,
                    f.revision,
                    f.revision - 1,
                    f.workspace.revision(),
                    f.binding.clone()
                )
                .is_err()
        );
        assert!(
            ledger
                .propose_queue(
                    &f.team,
                    &f.workspace,
                    f.revision,
                    f.revision,
                    f.workspace.revision() + 1,
                    f.binding.clone()
                )
                .is_err()
        );
        let blocked = fixture(true);
        assert!(
            ledger
                .propose_queue(
                    &blocked.team,
                    &blocked.workspace,
                    blocked.revision,
                    blocked.revision,
                    blocked.workspace.revision(),
                    blocked.binding
                )
                .is_err()
        );
        let (next, workspace) = ledger
            .propose_queue(
                &f.team,
                &f.workspace,
                f.revision,
                f.revision,
                f.workspace.revision(),
                f.binding.clone(),
            )
            .unwrap();
        let mut spoof = f.binding.clone();
        spoof.request_sha256[0] ^= 1;
        assert!(
            next.verify_queued(&f.team, &workspace, f.revision + 1, f.revision + 1, &spoof)
                .is_err()
        );
        assert!(ledger.get(f.binding.task.task).is_none());
        assert_eq!(f.workspace.list().count(), 0);
    }

    #[test]
    fn actual_core_capacity_and_changed_member_prevent_admission() {
        let f = fixture(false);
        let ledger = TeamRunBindings::default();
        let occupied_key = f.workspace.key(RunId::new(99).unwrap());
        let occupied = f
            .workspace
            .propose(f.workspace.revision(), Command::Queue(occupied_key))
            .unwrap()
            .into_next();
        assert!(
            ledger
                .propose_queue(
                    &f.team,
                    &occupied,
                    f.revision,
                    f.revision,
                    occupied.revision(),
                    f.binding.clone()
                )
                .is_err()
        );
        let (next, workspace) = ledger
            .propose_queue(
                &f.team,
                &f.workspace,
                f.revision,
                f.revision,
                f.workspace.revision(),
                f.binding.clone(),
            )
            .unwrap();
        let committed_revision = f.revision + 1;
        let changed = f
            .team
            .propose(
                f.binding.task.scope,
                committed_revision,
                committed_revision,
                TeamCommand::EditMember {
                    id: f.binding.task.member,
                    expected_config_revision: f.binding.task.member_revision,
                    name: "Changed seat".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap();
        let current_revision = changed.revision();
        assert!(
            next.verify_queued(
                &changed.into_projection(),
                &workspace,
                current_revision,
                current_revision,
                &f.binding
            )
            .is_err()
        );
    }
    #[test]
    fn staged_arm_reuses_actual_core_fence_but_replay_has_no_effect_authority() {
        let f = fixture(false);
        let (ledger, workspace) = TeamRunBindings::default()
            .propose_queue(
                &f.team,
                &f.workspace,
                f.revision,
                f.revision,
                f.workspace.revision(),
                f.binding.clone(),
            )
            .unwrap();
        let current = f.revision + 1;
        let record = ArmRecord {
            key: f.binding.key,
            task: f.binding.task.task,
            approval_revision: current,
            workspace_revision: workspace.revision(),
            selection_sha256: f.binding.selection.digest(),
            request_sha256: f.binding.request_sha256,
        };
        // Proposal only. No actor journal, native dialog, provider or process
        // exists in this fixture; the synthetic hashes authenticate nothing.
        let (next, intent) = ledger
            .propose_arm(&f.team, &workspace, current, &record)
            .unwrap();
        let pixh_core::Intent::Launch { key, fence } = intent else {
            panic!("wrong core intent")
        };
        assert_eq!(key, f.binding.key);
        let run = next.get(key).unwrap();
        assert_eq!(run.phase, RunPhase::DispatchUncertain);
        assert_eq!(run.fence, Some(fence));
        assert_eq!(workspace.get(key).unwrap().phase, RunPhase::Queued);
        assert_eq!(
            ledger
                .replay_arm(&f.team, &workspace, current, &record)
                .unwrap(),
            next
        );
        // Already armed does not re-issue a new intent.
        assert!(
            ledger
                .propose_arm(&f.team, &next, current + 1, &record)
                .is_err()
        );
        let mut changed = record;
        changed.approval_revision = current + 1;
        changed.workspace_revision = next.revision();
        assert!(
            ledger
                .propose_arm(&f.team, &next, current + 1, &changed)
                .is_err()
        );
        for mutate in [
            (|r: &mut ArmRecord| r.approval_revision += 1) as fn(&mut ArmRecord),
            |r: &mut ArmRecord| r.workspace_revision += 1,
            |r: &mut ArmRecord| r.selection_sha256[0] ^= 1,
            |r: &mut ArmRecord| r.request_sha256[0] ^= 1,
            |r: &mut ArmRecord| r.key.epoch = WorkspaceEpoch::new(8).unwrap(),
            |r: &mut ArmRecord| r.task = TaskId::new(88).unwrap(),
        ] {
            let mut invalid = record;
            mutate(&mut invalid);
            assert!(
                ledger
                    .propose_arm(&f.team, &workspace, current, &invalid)
                    .is_err()
            );
        }
        let canceled = workspace
            .propose(workspace.revision(), Command::RequestCancel(key))
            .unwrap()
            .into_next();
        let canceled_record = ArmRecord {
            approval_revision: current + 1,
            workspace_revision: canceled.revision(),
            ..record
        };
        assert!(
            ledger
                .propose_arm(&f.team, &canceled, current + 1, &canceled_record)
                .is_err()
        );
        assert!(next.get(key).unwrap().result_id.is_none());
    }
}
