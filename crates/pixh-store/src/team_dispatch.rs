//! Staged team-to-core queue binding. No renderer entrypoint, provider call,
//! schema migration, or dispatch authority. The sole catalog actor must
//! commit this binding and the core Queue transition in ONE journal record.
//! A separate fresh, authorized arm operation is required to produce Launch.
use super::{ModelSelection, StoreError};
use pixh_core::{Command, RunKey, RunPhase, Workspace};
use pixh_team::{MemberId, MemberKind, Scope, Status, TaskId, TaskKind, TeamCatalog};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct TaskExpectation {
    pub(super) scope: Scope,
    pub(super) task: TaskId,
    pub(super) task_revision: u64,
    pub(super) assignment_revision: u64,
    pub(super) dependency_revision: u64,
    pub(super) member: MemberId,
    pub(super) member_revision: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Binding {
    pub(super) task: TaskExpectation,
    pub(super) key: RunKey,
    pub(super) authorized_revision: u64,
    // The existing validated model selection includes the transcript/context
    // digest. Neither this field nor request_sha256 proves host consent.
    pub(super) selection: ModelSelection,
    pub(super) request_sha256: [u8; 32],
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct TeamRunBindings(BTreeMap<TaskId, Binding>);

fn exact_task(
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
        || row.status != Status::ExecutionPrerequisitesMet
        || !row.blocked_by.is_empty()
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
        exact_task(team, current_revision, expected_revision, expected)?;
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
        exact_task(team, current_revision, expected_revision, &binding.task)?;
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
}
