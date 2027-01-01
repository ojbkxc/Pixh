//! Team catalog record encoding and authenticated actor-owned ID admission.
//! No second writer, table, runtime, result, dispatch or external effect.
use super::*;
use pixh_team::{
    Command as TeamCommand, MemberId, MemberKind, Scope, TaskId, TaskKind, TeamCatalog,
};
const TAG: u8 = 9;
const _: () = assert!(pixh_team::MAX_INLINE_CREATE_TASK_BYTES <= MAX_RECORD);

#[derive(Clone, PartialEq, Eq)]
pub(super) struct TeamWrite {
    scope: Scope,
    command: TeamCommand,
}
impl fmt::Debug for TeamWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TeamWrite")
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}
pub(super) fn domain_error(error: pixh_team::Error) -> StoreError {
    use pixh_team::Error::*;
    match error {
        ScopeMismatch => StoreError::Core(CoreError::ScopeMismatch),
        RevisionConflict | ResourceRevisionConflict => StoreError::RevisionConflict,
        Capacity | RevisionExhausted => StoreError::Bound,
        DuplicateMember | DuplicateTask => StoreError::RequestConflict,
        _ => StoreError::InvalidInput,
    }
}
impl TeamWrite {
    pub(super) fn new(scope: Scope, command: TeamCommand) -> Result<Self, StoreError> {
        Ok(Self {
            scope,
            command: command.canonicalized().map_err(domain_error)?,
        })
    }
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        fn n(out: &mut Vec<u8>, value: u64) {
            out.extend_from_slice(&value.to_le_bytes());
        }
        fn len(out: &mut Vec<u8>, value: usize) {
            out.extend_from_slice(
                &u16::try_from(value)
                    .expect("canonical team field bounded")
                    .to_le_bytes(),
            );
        }
        fn labels(out: &mut Vec<u8>, a: &str, b: &str) {
            len(out, a.len());
            len(out, b.len());
            out.extend_from_slice(a.as_bytes());
            out.extend_from_slice(b.as_bytes());
        }
        fn deps(out: &mut Vec<u8>, ids: &[TaskId]) {
            len(out, ids.len());
            for id in ids {
                n(out, id.get());
            }
        }
        out.push(TAG);
        n(out, self.scope.workspace.get());
        n(out, self.scope.epoch.get());
        match &self.command {
            TeamCommand::CreateMember {
                id,
                kind,
                name,
                role_label,
            } => {
                out.push(1);
                n(out, id.get());
                out.push(match kind {
                    MemberKind::Human => 1,
                    MemberKind::AgentSeat => 2,
                });
                labels(out, name, role_label);
            }
            TeamCommand::EditMember {
                id,
                expected_config_revision,
                name,
                role_label,
            } => {
                out.push(2);
                n(out, id.get());
                n(out, *expected_config_revision);
                labels(out, name, role_label);
            }
            TeamCommand::CreateTask {
                id,
                kind,
                title,
                description,
                dependencies,
            } => {
                out.push(3);
                n(out, id.get());
                out.push(match kind {
                    TaskKind::HumanManual => 1,
                    TaskKind::PlannedExecution => 2,
                });
                len(out, title.len());
                len(out, description.len());
                len(out, dependencies.len());
                out.extend_from_slice(title.as_bytes());
                out.extend_from_slice(description.as_bytes());
                for id in dependencies {
                    n(out, id.get());
                }
            }
            TeamCommand::EditTask {
                task,
                expected_task_revision,
                title,
                description,
            } => {
                out.push(4);
                n(out, task.get());
                n(out, *expected_task_revision);
                labels(out, title, description);
            }
            TeamCommand::Assign {
                task,
                expected_assignment_revision,
                member,
            } => {
                out.push(5);
                n(out, task.get());
                n(out, *expected_assignment_revision);
                n(out, member.map_or(0, MemberId::get));
            }
            TeamCommand::SetDependencies {
                task,
                expected_dependency_revision,
                dependencies,
            } => {
                out.push(6);
                n(out, task.get());
                n(out, *expected_dependency_revision);
                deps(out, dependencies);
            }
            TeamCommand::CompleteHumanTask {
                task,
                expected_task_revision,
            } => {
                out.push(7);
                n(out, task.get());
                n(out, *expected_task_revision);
            }
            TeamCommand::StartHumanTask {
                task,
                expected_task_revision,
            } => {
                out.push(8);
                n(out, task.get());
                n(out, *expected_task_revision);
            }
            TeamCommand::CancelHumanTask {
                task,
                expected_task_revision,
            } => {
                out.push(9);
                n(out, task.get());
                n(out, *expected_task_revision);
            }
        }
    }
    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        let mut r = Reader { raw, at: 0 };
        if r.byte()? != TAG {
            return Err(StoreError::CorruptState);
        }
        let scope = Scope {
            workspace: WorkspaceId::new(r.n()?).ok_or(StoreError::CorruptState)?,
            epoch: WorkspaceEpoch::new(r.n()?).ok_or(StoreError::CorruptState)?,
        };
        let command = match r.byte()? {
            1 => {
                let id = r.member()?;
                let kind = match r.byte()? {
                    1 => MemberKind::Human,
                    2 => MemberKind::AgentSeat,
                    _ => return Err(StoreError::CorruptState),
                };
                let (name, role_label) = r.labels()?;
                TeamCommand::CreateMember {
                    id,
                    kind,
                    name,
                    role_label,
                }
            }
            2 => {
                let id = r.member()?;
                let expected_config_revision = r.n()?;
                let (name, role_label) = r.labels()?;
                TeamCommand::EditMember {
                    id,
                    expected_config_revision,
                    name,
                    role_label,
                }
            }
            3 => {
                let id = r.task()?;
                let kind = match r.byte()? {
                    1 => TaskKind::HumanManual,
                    2 => TaskKind::PlannedExecution,
                    _ => return Err(StoreError::CorruptState),
                };
                let t = r.len()?;
                let d = r.len()?;
                let count = r.len()?;
                let title = r.text(t)?;
                let description = r.text(d)?;
                let dependencies = r.deps(count)?;
                TeamCommand::CreateTask {
                    id,
                    kind,
                    title,
                    description,
                    dependencies,
                }
            }
            4 => {
                let task = r.task()?;
                let expected_task_revision = r.n()?;
                let (title, description) = r.labels()?;
                TeamCommand::EditTask {
                    task,
                    expected_task_revision,
                    title,
                    description,
                }
            }
            5 => TeamCommand::Assign {
                task: r.task()?,
                expected_assignment_revision: r.n()?,
                member: MemberId::new(r.n()?),
            },
            6 => {
                let task = r.task()?;
                let expected_dependency_revision = r.n()?;
                let count = r.len()?;
                TeamCommand::SetDependencies {
                    task,
                    expected_dependency_revision,
                    dependencies: r.deps(count)?,
                }
            }
            7 => TeamCommand::CompleteHumanTask {
                task: r.task()?,
                expected_task_revision: r.n()?,
            },
            8 => TeamCommand::StartHumanTask {
                task: r.task()?,
                expected_task_revision: r.n()?,
            },
            9 => TeamCommand::CancelHumanTask {
                task: r.task()?,
                expected_task_revision: r.n()?,
            },
            _ => return Err(StoreError::CorruptState),
        };
        if r.at != raw.len() {
            return Err(StoreError::CorruptState);
        }
        let write = Self::new(scope, command).map_err(|_| StoreError::CorruptState)?;
        let mut checked = Vec::new();
        write.encode(&mut checked);
        if checked != raw {
            return Err(StoreError::CorruptState);
        }
        Ok(write)
    }
}
struct Reader<'a> {
    raw: &'a [u8],
    at: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], StoreError> {
        let end = self.at.checked_add(n).ok_or(StoreError::CorruptState)?;
        let bytes = self.raw.get(self.at..end).ok_or(StoreError::CorruptState)?;
        self.at = end;
        Ok(bytes)
    }
    fn byte(&mut self) -> Result<u8, StoreError> {
        Ok(self.take(1)?[0])
    }
    fn n(&mut self) -> Result<u64, StoreError> {
        Ok(u64::from_le_bytes(
            self.take(8)?
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
        ))
    }
    fn len(&mut self) -> Result<usize, StoreError> {
        Ok(u16::from_le_bytes(
            self.take(2)?
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
        ) as usize)
    }
    fn member(&mut self) -> Result<MemberId, StoreError> {
        MemberId::new(self.n()?).ok_or(StoreError::CorruptState)
    }
    fn task(&mut self) -> Result<TaskId, StoreError> {
        TaskId::new(self.n()?).ok_or(StoreError::CorruptState)
    }
    fn text(&mut self, n: usize) -> Result<String, StoreError> {
        std::str::from_utf8(self.take(n)?)
            .map(str::to_owned)
            .map_err(|_| StoreError::CorruptState)
    }
    fn labels(&mut self) -> Result<(String, String), StoreError> {
        let a = self.len()?;
        let b = self.len()?;
        Ok((self.text(a)?, self.text(b)?))
    }
    fn deps(&mut self, n: usize) -> Result<Vec<TaskId>, StoreError> {
        if n > pixh_team::MAX_DEPENDENCIES {
            return Err(StoreError::CorruptState);
        }
        (0..n).map(|_| self.task()).collect()
    }
}

/// Native-only local request: actor allocates identity. Generic Change never
/// admits CreateMember/CreateTask supplied by a caller (including renderer).
#[derive(Clone)]
pub enum TeamAction {
    CreateMember {
        kind: MemberKind,
        name: String,
        role_label: String,
    },
    CreateTask {
        kind: TaskKind,
        title: String,
        description: String,
        dependencies: Vec<TaskId>,
    },
    Change(TeamCommand),
}
impl TeamAction {
    pub(super) fn canonicalized(self) -> Result<Self, StoreError> {
        // Use a temporary typed ID only to validate labels/bounds before
        // mailbox admission; never encode or expose it as a real identity.
        Ok(match self {
            Self::CreateMember {
                kind,
                name,
                role_label,
            } => {
                match (TeamCommand::CreateMember {
                    id: MemberId::new(1).unwrap(),
                    kind,
                    name,
                    role_label,
                })
                .canonicalized()
                .map_err(domain_error)?
                {
                    TeamCommand::CreateMember {
                        kind,
                        name,
                        role_label,
                        ..
                    } => Self::CreateMember {
                        kind,
                        name,
                        role_label,
                    },
                    _ => unreachable!("same command shape"),
                }
            }
            Self::CreateTask {
                kind,
                title,
                description,
                dependencies,
            } => {
                match (TeamCommand::CreateTask {
                    id: TaskId::new(1).unwrap(),
                    kind,
                    title,
                    description,
                    dependencies,
                })
                .canonicalized()
                .map_err(domain_error)?
                {
                    TeamCommand::CreateTask {
                        kind,
                        title,
                        description,
                        dependencies,
                        ..
                    } => Self::CreateTask {
                        kind,
                        title,
                        description,
                        dependencies,
                    },
                    _ => unreachable!("same command shape"),
                }
            }
            Self::Change(command) => {
                if matches!(
                    command,
                    TeamCommand::CreateMember { .. } | TeamCommand::CreateTask { .. }
                ) {
                    return Err(StoreError::InvalidInput);
                }
                Self::Change(command.canonicalized().map_err(domain_error)?)
            }
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamCommit {
    pub receipt: CommitReceipt,
    pub snapshot: pixh_team::Snapshot,
}
fn selected(catalog: &Catalog, scope: Scope) -> Result<&TeamCatalog, StoreError> {
    if catalog.selected != Some(scope.workspace) {
        return Err(StoreError::InvalidInput);
    }
    let desk = catalog
        .desks
        .get(&scope.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    if desk.workspace.epoch() != scope.epoch {
        return Err(StoreError::Core(CoreError::ScopeMismatch));
    }
    Ok(&desk.team)
}
pub(super) fn read(
    catalog: &Catalog,
    scope: Scope,
    expected: u64,
) -> Result<pixh_team::Snapshot, StoreError> {
    selected(catalog, scope)?
        .read(scope, catalog.revision, expected)
        .map_err(domain_error)
}
/// Global revision increments exactly once per create, so the next revision
/// is a unique non-reused identity across scopes, without another allocator.
fn create_id(catalog: &Catalog) -> Result<u64, StoreError> {
    catalog
        .revision
        .checked_add(1)
        .filter(|n| *n <= MAX_REV)
        .ok_or(StoreError::Bound)
}
pub(super) fn local_record(
    catalog: &Catalog,
    scope: Scope,
    action: TeamAction,
) -> Result<Record, StoreError> {
    selected(catalog, scope)?;
    let command = match action {
        TeamAction::CreateMember {
            kind,
            name,
            role_label,
        } => TeamCommand::CreateMember {
            id: MemberId::new(create_id(catalog)?).ok_or(StoreError::Bound)?,
            kind,
            name,
            role_label,
        },
        TeamAction::CreateTask {
            kind,
            title,
            description,
            dependencies,
        } => TeamCommand::CreateTask {
            id: TaskId::new(create_id(catalog)?).ok_or(StoreError::Bound)?,
            kind,
            title,
            description,
            dependencies,
        },
        TeamAction::Change(command) => {
            if matches!(
                command,
                TeamCommand::CreateMember { .. } | TeamCommand::CreateTask { .. }
            ) {
                return Err(StoreError::InvalidInput);
            }
            command
        }
    };
    Ok(Record::Team(TeamWrite::new(scope, command)?))
}
/// Retained agent runs pin their original task graph. No edits race any
/// nonclosed team run; after closure independent work remains editable.
/// This is the same replay rule as live admission, not a UI-only check.
#[cfg(any(test, feature = "team-execution-rehearsal"))]
pub(super) fn verify_retained_team_edit(
    catalog: &Catalog,
    write: &TeamWrite,
) -> Result<(), StoreError> {
    use std::collections::{BTreeSet, VecDeque};
    for desk in catalog.desks.values() {
        for binding in desk.team_runs.bindings() {
            if desk.workspace.get(binding.key)?.phase != RunPhase::Closed {
                return Err(StoreError::Core(CoreError::InvalidPhase));
            }
        }
    }
    let desk = catalog
        .desks
        .get(&write.scope.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    if desk.team_runs.is_empty() {
        return Ok(());
    }
    let snapshot = desk
        .team
        .read(write.scope, catalog.revision, catalog.revision)
        .map_err(domain_error)?;
    let tasks: BTreeMap<_, _> = snapshot
        .tasks
        .iter()
        .map(|row| (row.task.id, &row.task))
        .collect();
    let mut protected_tasks = BTreeSet::new();
    let mut protected_members = BTreeSet::new();
    let mut queue = VecDeque::new();
    for binding in desk.team_runs.bindings() {
        queue.push_back(binding.task.task);
        protected_members.insert(binding.task.member);
    }
    while let Some(id) = queue.pop_front() {
        if !protected_tasks.insert(id) {
            continue;
        }
        let task = tasks.get(&id).ok_or(StoreError::CorruptState)?;
        if let Some(member) = task.assignee {
            protected_members.insert(member);
        }
        queue.extend(task.dependencies.iter().copied());
    }
    let refused = match &write.command {
        TeamCommand::CreateMember { .. } | TeamCommand::CreateTask { .. } => false,
        TeamCommand::EditMember { id, .. } => protected_members.contains(id),
        TeamCommand::EditTask { task, .. }
        | TeamCommand::Assign { task, .. }
        | TeamCommand::SetDependencies { task, .. }
        | TeamCommand::CompleteHumanTask { task, .. }
        | TeamCommand::StartHumanTask { task, .. }
        | TeamCommand::CancelHumanTask { task, .. } => protected_tasks.contains(task),
    };
    if refused {
        return Err(StoreError::Core(CoreError::InvalidPhase));
    }
    Ok(())
}

pub(super) fn apply(catalog: &mut Catalog, write: &TeamWrite) -> Result<bool, StoreError> {
    let scope = write.scope;
    let projection = selected(catalog, scope)?;
    match &write.command {
        TeamCommand::CreateMember { id, .. } if id.get() != create_id(catalog)? => {
            return Err(StoreError::RequestConflict);
        }
        TeamCommand::CreateTask { id, .. } if id.get() != create_id(catalog)? => {
            return Err(StoreError::RequestConflict);
        }
        _ => {}
    }
    let p = projection
        .propose(
            scope,
            catalog.revision,
            catalog.revision,
            write.command.clone(),
        )
        .map_err(domain_error)?;
    let changed = p.changed();
    let expected = catalog
        .revision
        .checked_add(u64::from(changed))
        .ok_or(StoreError::Bound)?;
    if p.revision() != expected {
        return Err(StoreError::CorruptState);
    }
    catalog
        .desks
        .get_mut(&scope.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?
        .team = p.into_projection();
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> Scope {
        Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(2).unwrap(),
        }
    }
    fn member(id: u64) -> MemberId {
        MemberId::new(id).unwrap()
    }
    fn task(id: u64) -> TaskId {
        TaskId::new(id).unwrap()
    }
    #[test]
    fn team_record_all_operations_roundtrip_strict_bytes() {
        let records = [
            TeamCommand::CreateMember {
                id: member(1),
                kind: MemberKind::Human,
                name: " Human ".into(),
                role_label: " Lead ".into(),
            },
            TeamCommand::EditMember {
                id: member(1),
                expected_config_revision: 7,
                name: "Changed".into(),
                role_label: "Reviewer".into(),
            },
            TeamCommand::CreateTask {
                id: task(2),
                kind: TaskKind::PlannedExecution,
                title: "设计".into(),
                description: "  preserve\n ".into(),
                dependencies: vec![task(4), task(3)],
            },
            TeamCommand::EditTask {
                task: task(2),
                expected_task_revision: 9,
                title: "Task".into(),
                description: "".into(),
            },
            TeamCommand::Assign {
                task: task(2),
                expected_assignment_revision: 9,
                member: None,
            },
            TeamCommand::SetDependencies {
                task: task(2),
                expected_dependency_revision: 9,
                dependencies: vec![task(3)],
            },
            TeamCommand::CompleteHumanTask {
                task: task(2),
                expected_task_revision: 12,
            },
            TeamCommand::StartHumanTask {
                task: task(2),
                expected_task_revision: 11,
            },
            TeamCommand::CancelHumanTask {
                task: task(2),
                expected_task_revision: 12,
            },
        ];
        for (index, command) in records.into_iter().enumerate() {
            let record = TeamWrite::new(scope(), command).unwrap();
            let mut bytes = vec![];
            record.encode(&mut bytes);
            // The existing record tag and operation numbers 1..7 are stable;
            // the new manual lifecycle uses only appended numbers 8 and 9.
            assert_eq!(bytes[0], TAG);
            assert_eq!(bytes[17], u8::try_from(index + 1).unwrap());
            assert_eq!(TeamWrite::decode(&bytes).unwrap(), record);
            assert!(TeamWrite::decode(&bytes[..bytes.len() - 1]).is_err());
            let mut trailing = bytes.clone();
            trailing.push(0);
            assert!(TeamWrite::decode(&trailing).is_err());
            let mut wrong = bytes.clone();
            wrong[17] = 99;
            assert!(TeamWrite::decode(&wrong).is_err());
            let mut zero = bytes.clone();
            zero[1..9].fill(0);
            assert!(TeamWrite::decode(&zero).is_err());
        }
        let max = TeamWrite::new(
            scope(),
            TeamCommand::CreateTask {
                id: task(100),
                kind: TaskKind::PlannedExecution,
                title: "界".repeat(pixh_team::MAX_TASK_TITLE_UTF16),
                description: "x".repeat(pixh_team::MAX_DESCRIPTION_BYTES),
                dependencies: (1..=pixh_team::MAX_DEPENDENCIES)
                    .map(|n| task(n as u64))
                    .collect(),
            },
        )
        .unwrap();
        let mut raw = vec![];
        max.encode(&mut raw);
        assert_eq!(raw.len(), pixh_team::MAX_INLINE_CREATE_TASK_BYTES);
        assert!(raw.len() <= MAX_RECORD);
        assert_eq!(TeamWrite::decode(&raw).unwrap(), max);
        let n = raw.len();
        let last = raw[n - 8..].to_vec();
        let prev = raw[n - 16..n - 8].to_vec();
        raw[n - 16..n - 8].copy_from_slice(&last);
        raw[n - 8..].copy_from_slice(&prev);
        assert!(TeamWrite::decode(&raw).is_err());
    }
}
