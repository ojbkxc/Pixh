//! Original pure team-catalog projection. Stage A records membership,
//! assignments, dependency intent and explicit human work tracking only.
//! It grants no worker, transport, process, dispatch or review authority.
//! The owning catalog actor supplies the authoritative global revision and
//! atomically persists a proposed change before exposing its projection.
use pixh_core::{WorkspaceEpoch, WorkspaceId};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;

pub const MAX_MEMBERS: usize = 128;
pub const MAX_TASKS: usize = 1024;
pub const MAX_DEPENDENCIES: usize = 64;
pub const MAX_MEMBER_NAME_UTF16: usize = 80;
pub const MAX_ROLE_UTF16: usize = 80;
pub const MAX_TASK_TITLE_UTF16: usize = 160;
// Keep one complete CreateTask inside the existing 2048-byte journal limit.
// UTF-16 title bound implies at most 3 UTF-8 bytes per code unit.
pub const MAX_DESCRIPTION_BYTES: usize = 1000;
pub const MAX_INLINE_CREATE_TASK_BYTES: usize = 1
    + 16
    + 1
    + 8
    + 1
    + 2
    + 2
    + 2
    + MAX_DEPENDENCIES * 8
    + MAX_TASK_TITLE_UTF16 * 3
    + MAX_DESCRIPTION_BYTES;
const _: () = assert!(MAX_INLINE_CREATE_TASK_BYTES <= 2048);
pub const MAX_GLOBAL_REVISION: u64 = 9_007_199_254_740_991;
pub const DEFAULT_TEAM_CONCURRENCY: usize = 6;
pub const MAX_TEAM_CONCURRENCY: usize = 6;
pub const MAX_MEMBER_INSTRUCTIONS_BYTES: usize = 4096;

macro_rules! id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
        pub struct $name(NonZeroU64);
        impl $name {
            pub fn new(value: u64) -> Option<Self> {
                NonZeroU64::new(value).map(Self)
            }
            pub fn get(self) -> u64 {
                self.0.get()
            }
        }
    };
}
id!(MemberId);
id!(TaskId);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope {
    pub workspace: WorkspaceId,
    pub epoch: WorkspaceEpoch,
}

/// AgentSeat is a planned team role, NOT a configured agent or an available
/// worker. The future executor must independently admit actual configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemberKind {
    Human,
    AgentSeat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskKind {
    HumanManual,
    PlannedExecution,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Member {
    pub id: MemberId,
    pub kind: MemberKind,
    pub name: String,
    pub role_label: String,
    pub config_revision: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Task {
    pub id: TaskId,
    pub kind: TaskKind,
    pub title: String,
    pub description: String,
    pub assignee: Option<MemberId>,
    pub assignment_revision: u64,
    pub dependencies: Vec<TaskId>,
    pub dependency_revision: u64,
    pub modified_revision: u64,
    pub manual_completed_revision: Option<u64>,
    /// Explicit local human status; not an agent process or remote execution.
    pub manual_started_revision: Option<u64>,
    pub manual_canceled_revision: Option<u64>,
}

/// Local manual tracking and planned execution intent. ExecutionPrerequisitesMet does not promise
/// scheduler capacity, configured runtime, admission, or any external effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Unassigned,
    DependencyBlocked,
    ReadyManual,
    ExecutionPrerequisitesMet,
    ManualCompleted,
    ManualInProgress,
    ManualCanceled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaskView {
    pub task: Task,
    pub status: Status,
    pub blocked_by: Vec<TaskId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub scope: Scope,
    pub revision: u64,
    pub members: Vec<Member>,
    pub tasks: Vec<TaskView>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    CreateMember {
        id: MemberId,
        kind: MemberKind,
        name: String,
        role_label: String,
    },
    EditMember {
        id: MemberId,
        expected_config_revision: u64,
        name: String,
        role_label: String,
    },
    CreateTask {
        id: TaskId,
        kind: TaskKind,
        title: String,
        description: String,
        dependencies: Vec<TaskId>,
    },
    EditTask {
        task: TaskId,
        expected_task_revision: u64,
        title: String,
        description: String,
    },
    Assign {
        task: TaskId,
        expected_assignment_revision: u64,
        member: Option<MemberId>,
    },
    SetDependencies {
        task: TaskId,
        expected_dependency_revision: u64,
        dependencies: Vec<TaskId>,
    },
    /// Explicitly begin local human work; nothing is dispatched.
    StartHumanTask {
        task: TaskId,
        expected_task_revision: u64,
    },
    /// Terminal local cancellation is not completion and cannot unblock dependents.
    CancelHumanTask {
        task: TaskId,
        expected_task_revision: u64,
    },
    /// The trusted host authenticates explicit human completion. No renderer
    /// or command may mark an execution-kind task completed in this phase.
    CompleteHumanTask {
        task: TaskId,
        expected_task_revision: u64,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    ScopeMismatch,
    RevisionConflict,
    RevisionExhausted,
    ResourceRevisionConflict,
    DuplicateMember,
    DuplicateTask,
    MemberMissing,
    TaskMissing,
    Capacity,
    InvalidText,
    AssignmentKindMismatch,
    DependencyMissing,
    DuplicateDependency,
    DependencyCycle,
    CompletedTask,
    ManualTaskInProgress,
    ManualTaskCanceled,
    ManualLifecycleUnavailable,
    DependencyBlocked,
    AssignmentRequired,
    ExecutionCompletionUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TeamCatalog {
    scope: Scope,
    members: BTreeMap<MemberId, Member>,
    tasks: BTreeMap<TaskId, Task>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposedTransition {
    next: TeamCatalog,
    revision: u64,
    changed: bool,
}
impl ProposedTransition {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn changed(&self) -> bool {
        self.changed
    }
    pub fn projection(&self) -> &TeamCatalog {
        &self.next
    }
    pub fn into_projection(self) -> TeamCatalog {
        self.next
    }
}

fn label(value: String, max_utf16: usize) -> Result<String, Error> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > max_utf16
        || trimmed.chars().any(char::is_control)
    {
        return Err(Error::InvalidText);
    }
    Ok(trimmed.to_owned())
}

fn description(value: String) -> Result<String, Error> {
    if value.len() > MAX_DESCRIPTION_BYTES || value.contains('\0') {
        return Err(Error::InvalidText);
    }
    Ok(value)
}

fn canonical_dependencies(mut ids: Vec<TaskId>) -> Result<Vec<TaskId>, Error> {
    if ids.len() > MAX_DEPENDENCIES {
        return Err(Error::Capacity);
    }
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(Error::DuplicateDependency);
    }
    Ok(ids)
}

impl Command {
    /// Canonical command bytes for the owning journal encoder. Decoders
    /// must compare their exact re-encoding against the original payload.
    /// Scope, current resource versions, graph and actual completion are
    /// checked by TeamCatalog::propose, independent of serialization.
    pub fn canonicalized(self) -> Result<Self, Error> {
        Ok(match self {
            Self::CreateMember {
                id,
                kind,
                name,
                role_label,
            } => Self::CreateMember {
                id,
                kind,
                name: label(name, MAX_MEMBER_NAME_UTF16)?,
                role_label: label(role_label, MAX_ROLE_UTF16)?,
            },
            Self::EditMember {
                id,
                expected_config_revision,
                name,
                role_label,
            } => Self::EditMember {
                id,
                expected_config_revision,
                name: label(name, MAX_MEMBER_NAME_UTF16)?,
                role_label: label(role_label, MAX_ROLE_UTF16)?,
            },
            Self::CreateTask {
                id,
                kind,
                title,
                description: details,
                dependencies,
            } => Self::CreateTask {
                id,
                kind,
                title: label(title, MAX_TASK_TITLE_UTF16)?,
                description: description(details)?,
                dependencies: canonical_dependencies(dependencies)?,
            },
            Self::EditTask {
                task,
                expected_task_revision,
                title,
                description: details,
            } => Self::EditTask {
                task,
                expected_task_revision,
                title: label(title, MAX_TASK_TITLE_UTF16)?,
                description: description(details)?,
            },
            Self::SetDependencies {
                task,
                expected_dependency_revision,
                dependencies,
            } => Self::SetDependencies {
                task,
                expected_dependency_revision,
                dependencies: canonical_dependencies(dependencies)?,
            },
            other => other,
        })
    }
}

impl TeamCatalog {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            members: BTreeMap::new(),
            tasks: BTreeMap::new(),
        }
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// Both revision arguments refer to the sole owning actor's global
    /// revision, not a second team revision or a browser-generated clock.
    fn check(&self, scope: Scope, current: u64, expected: u64) -> Result<(), Error> {
        if self.scope != scope {
            return Err(Error::ScopeMismatch);
        }
        if current != expected {
            return Err(Error::RevisionConflict);
        }
        if current > MAX_GLOBAL_REVISION {
            return Err(Error::RevisionExhausted);
        }
        // Prevent use of a stale/forged actor current against this projection.
        if self.members.values().any(|m| m.config_revision > current)
            || self.tasks.values().any(|t| t.modified_revision > current)
        {
            return Err(Error::RevisionConflict);
        }
        Ok(())
    }

    pub fn read(&self, scope: Scope, current: u64, expected: u64) -> Result<Snapshot, Error> {
        self.check(scope, current, expected)?;
        Ok(Snapshot {
            scope,
            revision: current,
            members: self.members.values().cloned().collect(),
            tasks: self.tasks.values().map(|t| self.view(t)).collect(),
        })
    }

    fn view(&self, task: &Task) -> TaskView {
        let blocked_by = task
            .dependencies
            .iter()
            .copied()
            .filter(|id| {
                self.tasks
                    .get(id)
                    .is_none_or(|prerequisite| prerequisite.manual_completed_revision.is_none())
            })
            .collect::<Vec<_>>();
        let status = if task.manual_completed_revision.is_some() {
            Status::ManualCompleted
        } else if task.manual_canceled_revision.is_some() {
            Status::ManualCanceled
        } else if task.manual_started_revision.is_some() {
            Status::ManualInProgress
        } else if !blocked_by.is_empty() {
            Status::DependencyBlocked
        } else if task.assignee.is_none() {
            Status::Unassigned
        } else {
            match task.kind {
                TaskKind::HumanManual => Status::ReadyManual,
                TaskKind::PlannedExecution => Status::ExecutionPrerequisitesMet,
            }
        };
        TaskView {
            task: task.clone(),
            status,
            blocked_by,
        }
    }

    fn task(&self, id: TaskId) -> Result<&Task, Error> {
        self.tasks.get(&id).ok_or(Error::TaskMissing)
    }

    fn task_mut(&mut self, id: TaskId) -> Result<&mut Task, Error> {
        self.tasks.get_mut(&id).ok_or(Error::TaskMissing)
    }

    fn require_mutable(task: &Task) -> Result<(), Error> {
        if task.manual_completed_revision.is_some() {
            Err(Error::CompletedTask)
        } else if task.manual_canceled_revision.is_some() {
            Err(Error::ManualTaskCanceled)
        } else if task.manual_started_revision.is_some() {
            Err(Error::ManualTaskInProgress)
        } else {
            Ok(())
        }
    }

    /// All existing edges are acyclic. A newly replaced outgoing edge set can
    /// introduce a cycle only if a proposed prerequisite reaches the target.
    /// Iterative traversal stays bounded by retained tasks and edges.
    fn dependencies(&self, target: TaskId, proposed: Vec<TaskId>) -> Result<Vec<TaskId>, Error> {
        for dep in &proposed {
            if *dep == target {
                return Err(Error::DependencyCycle);
            }
            if !self.tasks.contains_key(dep) {
                return Err(Error::DependencyMissing);
            }
        }
        let mut pending = proposed.clone();
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if id == target {
                return Err(Error::DependencyCycle);
            }
            if seen.insert(id) {
                pending.extend(self.task(id)?.dependencies.iter().copied());
            }
        }
        Ok(proposed)
    }

    /// No IO, no mutation of the admitted projection, no execution intent.
    /// Persist the corresponding record + revision only if changed=true.
    pub fn propose(
        &self,
        scope: Scope,
        current: u64,
        expected: u64,
        command: Command,
    ) -> Result<ProposedTransition, Error> {
        self.check(scope, current, expected)?;
        let revision = current.checked_add(1).ok_or(Error::RevisionExhausted)?;
        let mut next = self.clone();
        let changed = next.apply(command.canonicalized()?, revision)?;
        if !changed {
            return Ok(ProposedTransition {
                next,
                revision: current,
                changed: false,
            });
        }
        if revision > MAX_GLOBAL_REVISION {
            return Err(Error::RevisionExhausted);
        }
        Ok(ProposedTransition {
            next,
            revision,
            changed: true,
        })
    }

    fn apply(&mut self, command: Command, revision: u64) -> Result<bool, Error> {
        match command {
            Command::CreateMember {
                id,
                kind,
                name,
                role_label,
            } => {
                if self.members.contains_key(&id) {
                    return Err(Error::DuplicateMember);
                }
                if self.members.len() >= MAX_MEMBERS {
                    return Err(Error::Capacity);
                }
                let member = Member {
                    id,
                    kind,
                    name,
                    role_label,
                    config_revision: revision,
                };
                self.members.insert(id, member);
            }
            Command::EditMember {
                id,
                expected_config_revision,
                name,
                role_label,
            } => {
                let member = self.members.get_mut(&id).ok_or(Error::MemberMissing)?;
                if member.config_revision != expected_config_revision {
                    return Err(Error::ResourceRevisionConflict);
                }
                if member.name == name && member.role_label == role_label {
                    return Ok(false);
                }
                member.name = name;
                member.role_label = role_label;
                member.config_revision = revision;
            }
            Command::CreateTask {
                id,
                kind,
                title,
                description: details,
                dependencies,
            } => {
                if self.tasks.contains_key(&id) {
                    return Err(Error::DuplicateTask);
                }
                if self.tasks.len() >= MAX_TASKS {
                    return Err(Error::Capacity);
                }
                let task = Task {
                    id,
                    kind,
                    title: label(title, MAX_TASK_TITLE_UTF16)?,
                    description: description(details)?,
                    assignee: None,
                    assignment_revision: revision,
                    dependencies: self.dependencies(id, dependencies)?,
                    dependency_revision: revision,
                    modified_revision: revision,
                    manual_completed_revision: None,
                    manual_started_revision: None,
                    manual_canceled_revision: None,
                };
                self.tasks.insert(id, task);
            }
            Command::EditTask {
                task,
                expected_task_revision,
                title,
                description: details,
            } => {
                let row = self.task_mut(task)?;
                if row.modified_revision != expected_task_revision {
                    return Err(Error::ResourceRevisionConflict);
                }
                Self::require_mutable(row)?;
                if row.title == title && row.description == details {
                    return Ok(false);
                }
                row.title = title;
                row.description = details;
                row.modified_revision = revision;
            }
            Command::Assign {
                task,
                expected_assignment_revision,
                member,
            } => {
                let row = self.task(task)?;
                if row.assignment_revision != expected_assignment_revision {
                    return Err(Error::ResourceRevisionConflict);
                }
                Self::require_mutable(row)?;
                if let Some(id) = member {
                    let assigned = self.members.get(&id).ok_or(Error::MemberMissing)?;
                    if !matches!(
                        (row.kind, assigned.kind),
                        (TaskKind::HumanManual, MemberKind::Human)
                            | (TaskKind::PlannedExecution, MemberKind::AgentSeat)
                    ) {
                        return Err(Error::AssignmentKindMismatch);
                    }
                }
                if row.assignee == member {
                    return Ok(false);
                }
                let row = self.task_mut(task)?;
                row.assignee = member;
                row.assignment_revision = revision;
                row.modified_revision = revision;
            }
            Command::SetDependencies {
                task,
                expected_dependency_revision,
                dependencies,
            } => {
                let row = self.task(task)?;
                if row.dependency_revision != expected_dependency_revision {
                    return Err(Error::ResourceRevisionConflict);
                }
                Self::require_mutable(row)?;
                let dependencies = self.dependencies(task, dependencies)?;
                if row.dependencies == dependencies {
                    return Ok(false);
                }
                let row = self.task_mut(task)?;
                row.dependencies = dependencies;
                row.dependency_revision = revision;
                row.modified_revision = revision;
            }
            Command::StartHumanTask {
                task,
                expected_task_revision,
            } => {
                let row = self.task(task)?;
                if row.modified_revision != expected_task_revision {
                    return Err(Error::ResourceRevisionConflict);
                }
                if row.kind != TaskKind::HumanManual {
                    return Err(Error::ManualLifecycleUnavailable);
                }
                if row.manual_completed_revision.is_some() {
                    return Err(Error::CompletedTask);
                }
                if row.manual_canceled_revision.is_some() {
                    return Err(Error::ManualTaskCanceled);
                }
                if row.manual_started_revision.is_some() {
                    return Ok(false);
                }
                if row.assignee.is_none() {
                    return Err(Error::AssignmentRequired);
                }
                if self.view(row).status != Status::ReadyManual {
                    return Err(Error::DependencyBlocked);
                }
                let row = self.task_mut(task)?;
                row.manual_started_revision = Some(revision);
                row.modified_revision = revision;
            }
            Command::CancelHumanTask {
                task,
                expected_task_revision,
            } => {
                let row = self.task(task)?;
                if row.modified_revision != expected_task_revision {
                    return Err(Error::ResourceRevisionConflict);
                }
                if row.kind != TaskKind::HumanManual {
                    return Err(Error::ManualLifecycleUnavailable);
                }
                if row.manual_completed_revision.is_some() {
                    return Err(Error::CompletedTask);
                }
                if row.manual_canceled_revision.is_some() {
                    return Ok(false);
                }
                let row = self.task_mut(task)?;
                row.manual_canceled_revision = Some(revision);
                row.modified_revision = revision;
            }
            Command::CompleteHumanTask {
                task,
                expected_task_revision,
            } => {
                let row = self.task(task)?;
                if row.modified_revision != expected_task_revision {
                    return Err(Error::ResourceRevisionConflict);
                }
                if row.kind != TaskKind::HumanManual {
                    return Err(Error::ExecutionCompletionUnavailable);
                }
                if row.manual_completed_revision.is_some() {
                    return Ok(false);
                }
                if row.manual_canceled_revision.is_some() {
                    return Err(Error::ManualTaskCanceled);
                }
                if row.assignee.is_none() {
                    return Err(Error::AssignmentRequired);
                }
                let view = self.view(row);
                // Direct trusted completion remains valid for prior journal
                // history. Explicitly started work uses the same exact proof.
                if !matches!(view.status, Status::ReadyManual | Status::ManualInProgress)
                    || !view.blocked_by.is_empty()
                {
                    return Err(Error::DependencyBlocked);
                }
                let row = self.task_mut(task)?;
                row.manual_completed_revision = Some(revision);
                row.modified_revision = revision;
            }
        }
        Ok(true)
    }
    /// Returns deterministic ascending `PlannedExecution` task IDs whose
    /// assignee is an active `AgentSeat`, all dependencies are in
    /// `accepted_tasks` (and not manually canceled), neither already accepted
    /// nor in flight, and not manually canceled or completed, bounded by
    /// `max_slots`.
    pub fn ready_execution_wave(
        &self,
        accepted_tasks: &BTreeSet<TaskId>,
        in_flight: &BTreeSet<TaskId>,
        max_slots: usize,
    ) -> Vec<TaskId> {
        if max_slots == 0 {
            return Vec::new();
        }
        self.tasks
            .values()
            .filter(|task| task.kind == TaskKind::PlannedExecution)
            .filter(|task| !accepted_tasks.contains(&task.id) && !in_flight.contains(&task.id))
            .filter(|task| {
                task.manual_canceled_revision.is_none() && task.manual_completed_revision.is_none()
            })
            .filter(|task| {
                task.assignee
                    .and_then(|member_id| self.members.get(&member_id))
                    .is_some_and(|member| member.kind == MemberKind::AgentSeat)
            })
            .filter(|task| {
                task.dependencies.iter().all(|dep| {
                    accepted_tasks.contains(dep)
                        && self
                            .tasks
                            .get(dep)
                            .is_some_and(|row| row.manual_canceled_revision.is_none())
                })
            })
            .map(|task| task.id)
            .take(max_slots)
            .collect()
    }
}

/// Validates bounded non-control UTF-8 member instructions (up to 4096 bytes).
/// Permits horizontal tabs and newlines (`\t`, `\r`, `\n`) for multi-line
/// instructions while rejecting all other control characters and empty input.
pub fn validate_member_instructions(text: &str) -> Result<String, Error> {
    if text.len() > MAX_MEMBER_INSTRUCTIONS_BYTES {
        return Err(Error::InvalidText);
    }
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(Error::InvalidText);
    }
    Ok(trimmed.to_owned())
}

/// Builds deterministic handoff context containing strictly the target task,
/// its assigned member, optional trimmed instructions, and ONLY accepted
/// upstream dependency outputs whose `TaskId` appears in `task.dependencies`.
/// Any unreferenced or cross-project entries in `accepted_upstream` are dropped.
pub fn build_verified_handoff_context(
    task: &Task,
    member: &Member,
    instructions: Option<&str>,
    accepted_upstream: &[(TaskId, &str, &str)],
) -> String {
    use std::fmt::Write as _;

    let mut upstream_by_id: BTreeMap<TaskId, (&str, &str)> = BTreeMap::new();
    for &(id, title, output) in accepted_upstream {
        if task.dependencies.contains(&id) {
            upstream_by_id.entry(id).or_insert((title, output));
        }
    }

    let mut out = String::new();
    let _ = writeln!(out, "Task {}: {}", task.id.get(), task.title);
    let _ = writeln!(
        out,
        "Assigned Member {}: {} ({})",
        member.id.get(),
        member.name,
        member.role_label
    );
    if let Some(text) = instructions.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "Member Instructions:\n{text}");
    }
    if !task.description.trim().is_empty() {
        let _ = writeln!(out, "Task Description:\n{}", task.description.trim());
    }
    let mut emitted_header = false;
    for dep_id in &task.dependencies {
        if let Some((dep_title, dep_output)) = upstream_by_id.get(dep_id) {
            if !emitted_header {
                let _ = writeln!(out, "Verified Upstream Results:");
                emitted_header = true;
            }
            let _ = writeln!(out, "- Task {} ({dep_title}):\n{dep_output}", dep_id.get());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope(w: u64, epoch: u64) -> Scope {
        Scope {
            workspace: WorkspaceId::new(w).unwrap(),
            epoch: WorkspaceEpoch::new(epoch).unwrap(),
        }
    }
    fn mid(n: u64) -> MemberId {
        MemberId::new(n).unwrap()
    }
    fn tid(n: u64) -> TaskId {
        TaskId::new(n).unwrap()
    }
    fn member(n: u64, kind: MemberKind) -> Command {
        Command::CreateMember {
            id: mid(n),
            kind,
            name: "Member".into(),
            role_label: "Reviewer".into(),
        }
    }
    fn task(n: u64, kind: TaskKind, dependencies: Vec<TaskId>) -> Command {
        Command::CreateTask {
            id: tid(n),
            kind,
            title: format!("Task {n}"),
            description: "  actual instruction  ".into(),
            dependencies,
        }
    }
    struct Fixture {
        team: TeamCatalog,
        rev: u64,
    }
    impl Fixture {
        fn new() -> Self {
            Self {
                team: TeamCatalog::new(scope(1, 2)),
                rev: 10,
            }
        }
        fn commit(&mut self, command: Command) {
            let staged = self
                .team
                .propose(self.team.scope(), self.rev, self.rev, command)
                .unwrap();
            self.rev = staged.revision();
            self.team = staged.into_projection();
        }
        fn denied(&self, command: Command, error: Error) {
            let before = self.team.clone();
            assert_eq!(
                self.team
                    .propose(self.team.scope(), self.rev, self.rev, command),
                Err(error)
            );
            assert_eq!(self.team, before);
        }
        fn read(&self) -> Snapshot {
            self.team
                .read(self.team.scope(), self.rev, self.rev)
                .unwrap()
        }
        fn assign(&mut self, t: u64, m: u64) {
            let row = self
                .read()
                .tasks
                .iter()
                .find(|x| x.task.id == tid(t))
                .unwrap()
                .task
                .clone();
            self.commit(Command::Assign {
                task: tid(t),
                expected_assignment_revision: row.assignment_revision,
                member: Some(mid(m)),
            });
        }
    }
    #[test]
    fn empty_no_default_member_or_task_and_exact_scope_revision() {
        let f = Fixture::new();
        assert!(f.read().members.is_empty() && f.read().tasks.is_empty());
        assert_eq!(MemberId::new(0), None);
        assert_eq!(TaskId::new(0), None);
        for bad in [scope(2, 2), scope(1, 3)] {
            assert_eq!(f.team.read(bad, 10, 10), Err(Error::ScopeMismatch));
            assert_eq!(
                f.team.propose(bad, 10, 10, member(1, MemberKind::Human)),
                Err(Error::ScopeMismatch)
            );
        }
        assert_eq!(
            f.team
                .propose(f.team.scope(), 10, 9, member(1, MemberKind::Human)),
            Err(Error::RevisionConflict)
        );
    }
    #[test]
    fn proposal_immutable_until_owner_accepts_and_unrelated_global_revisions_allowed() {
        let mut f = Fixture::new();
        let before = f.team.clone();
        let proposed = f
            .team
            .propose(f.team.scope(), 10, 10, member(1, MemberKind::Human))
            .unwrap();
        assert!(proposed.changed());
        assert_eq!(proposed.revision(), 11);
        assert_eq!(f.team, before);
        f.team = proposed.into_projection();
        f.rev = 19; // other catalog operations advanced global rev
        f.commit(task(1, TaskKind::HumanManual, vec![]));
        assert_eq!(f.rev, 20);
        assert_eq!(f.read().members[0].config_revision, 11);
        assert_eq!(
            f.team.read(f.team.scope(), 18, 18),
            Err(Error::RevisionConflict)
        );
    }
    #[test]
    fn real_assignment_kind_resource_cas_and_completed_immutability() {
        let mut f = Fixture::new();
        f.commit(member(1, MemberKind::Human));
        f.commit(member(2, MemberKind::AgentSeat));
        f.denied(member(1, MemberKind::AgentSeat), Error::DuplicateMember);
        f.commit(task(1, TaskKind::HumanManual, vec![]));
        f.commit(task(2, TaskKind::PlannedExecution, vec![]));
        f.denied(
            task(1, TaskKind::PlannedExecution, vec![]),
            Error::DuplicateTask,
        );
        let a = f.read().tasks[0].task.assignment_revision;
        f.denied(
            Command::Assign {
                task: tid(1),
                expected_assignment_revision: a,
                member: Some(mid(2)),
            },
            Error::AssignmentKindMismatch,
        );
        f.denied(
            Command::Assign {
                task: tid(1),
                expected_assignment_revision: a,
                member: Some(mid(3)),
            },
            Error::MemberMissing,
        );
        f.denied(
            Command::Assign {
                task: tid(1),
                expected_assignment_revision: a - 1,
                member: Some(mid(1)),
            },
            Error::ResourceRevisionConflict,
        );
        f.assign(1, 1);
        f.assign(2, 2);
        assert_eq!(
            f.read().tasks.iter().map(|x| x.status).collect::<Vec<_>>(),
            vec![Status::ReadyManual, Status::ExecutionPrerequisitesMet]
        );
        let e = f.read().tasks[1].task.modified_revision;
        f.denied(
            Command::CompleteHumanTask {
                task: tid(2),
                expected_task_revision: e,
            },
            Error::ExecutionCompletionUnavailable,
        );
        let a = f.read().tasks[0].task.clone();
        f.commit(Command::CompleteHumanTask {
            task: tid(1),
            expected_task_revision: a.modified_revision,
        });
        let done = f.read().tasks[0].task.clone();
        assert_eq!(done.manual_completed_revision, Some(f.rev));
        f.denied(
            Command::Assign {
                task: tid(1),
                expected_assignment_revision: done.assignment_revision,
                member: None,
            },
            Error::CompletedTask,
        );
        f.denied(
            Command::EditTask {
                task: tid(1),
                expected_task_revision: done.modified_revision,
                title: "new".into(),
                description: "".into(),
            },
            Error::CompletedTask,
        );
        f.denied(
            Command::SetDependencies {
                task: tid(1),
                expected_dependency_revision: done.dependency_revision,
                dependencies: vec![],
            },
            Error::CompletedTask,
        );
        let old = f.rev;
        f.commit(Command::CompleteHumanTask {
            task: tid(1),
            expected_task_revision: done.modified_revision,
        });
        assert_eq!(f.rev, old);
    }
    #[test]
    fn dependencies_reject_missing_self_duplicate_and_indirect_cycle() {
        let mut f = Fixture::new();
        f.denied(
            task(1, TaskKind::HumanManual, vec![tid(1)]),
            Error::DependencyCycle,
        );
        f.denied(
            task(1, TaskKind::HumanManual, vec![tid(2)]),
            Error::DependencyMissing,
        );
        f.commit(task(1, TaskKind::HumanManual, vec![]));
        f.denied(
            task(2, TaskKind::HumanManual, vec![tid(1), tid(1)]),
            Error::DuplicateDependency,
        );
        f.commit(task(2, TaskKind::HumanManual, vec![tid(1)]));
        f.commit(task(3, TaskKind::HumanManual, vec![tid(2)]));
        let r = f.read().tasks[0].task.dependency_revision;
        f.denied(
            Command::SetDependencies {
                task: tid(1),
                expected_dependency_revision: r,
                dependencies: vec![tid(3)],
            },
            Error::DependencyCycle,
        );
        f.denied(
            Command::SetDependencies {
                task: tid(1),
                expected_dependency_revision: r - 1,
                dependencies: vec![tid(2)],
            },
            Error::ResourceRevisionConflict,
        );
    }
    #[test]
    fn manual_completion_unblocks_dependents_but_no_execution_completion_claim() {
        let mut f = Fixture::new();
        f.commit(member(1, MemberKind::Human));
        f.commit(member(2, MemberKind::AgentSeat));
        f.commit(task(1, TaskKind::HumanManual, vec![]));
        f.commit(task(2, TaskKind::HumanManual, vec![tid(1)]));
        f.commit(task(3, TaskKind::PlannedExecution, vec![tid(1), tid(2)]));
        f.commit(task(4, TaskKind::HumanManual, vec![tid(3)]));
        let r = f.read().tasks[0].task.modified_revision;
        f.denied(
            Command::CompleteHumanTask {
                task: tid(1),
                expected_task_revision: r,
            },
            Error::AssignmentRequired,
        );
        f.assign(1, 1);
        f.assign(2, 1);
        f.assign(3, 2);
        f.assign(4, 1);
        assert_eq!(f.read().tasks[2].blocked_by, vec![tid(1), tid(2)]);
        let r = f.read().tasks[1].task.modified_revision;
        f.denied(
            Command::CompleteHumanTask {
                task: tid(2),
                expected_task_revision: r,
            },
            Error::DependencyBlocked,
        );
        for i in 0..2 {
            let row = f.read().tasks[i].task.clone();
            f.commit(Command::CompleteHumanTask {
                task: row.id,
                expected_task_revision: row.modified_revision,
            });
        }
        assert_eq!(f.read().tasks[2].status, Status::ExecutionPrerequisitesMet);
        assert_eq!(f.read().tasks[3].blocked_by, vec![tid(3)]);
        assert_eq!(f.read().tasks[2].task.manual_completed_revision, None);
    }
    #[test]
    fn manual_start_and_cancel_are_durable_state_not_execution() {
        let mut f = Fixture::new();
        f.commit(member(1, MemberKind::Human));
        f.commit(member(2, MemberKind::AgentSeat));
        f.commit(task(1, TaskKind::HumanManual, vec![]));
        f.commit(task(2, TaskKind::HumanManual, vec![tid(1)]));
        f.commit(task(3, TaskKind::PlannedExecution, vec![]));
        f.denied(
            Command::StartHumanTask {
                task: tid(1),
                expected_task_revision: f.read().tasks[0].task.modified_revision,
            },
            Error::AssignmentRequired,
        );
        f.assign(1, 1);
        f.assign(2, 1);
        f.assign(3, 2);
        let rows = f.read().tasks;
        f.denied(
            Command::StartHumanTask {
                task: tid(2),
                expected_task_revision: rows[1].task.modified_revision,
            },
            Error::DependencyBlocked,
        );
        f.denied(
            Command::StartHumanTask {
                task: tid(3),
                expected_task_revision: rows[2].task.modified_revision,
            },
            Error::ManualLifecycleUnavailable,
        );
        f.denied(
            Command::CancelHumanTask {
                task: tid(3),
                expected_task_revision: rows[2].task.modified_revision,
            },
            Error::ManualLifecycleUnavailable,
        );
        let previous = rows[0].task.modified_revision;
        f.commit(Command::StartHumanTask {
            task: tid(1),
            expected_task_revision: previous,
        });
        let started = f.read().tasks[0].task.clone();
        assert_eq!(started.manual_started_revision, Some(f.rev));
        assert_eq!(started.manual_completed_revision, None);
        assert_eq!(f.read().tasks[0].status, Status::ManualInProgress);
        assert_eq!(f.read().tasks[1].blocked_by, vec![tid(1)]);
        f.denied(
            Command::CancelHumanTask {
                task: tid(1),
                expected_task_revision: previous,
            },
            Error::ResourceRevisionConflict,
        );
        f.denied(
            Command::Assign {
                task: tid(1),
                expected_assignment_revision: started.assignment_revision,
                member: None,
            },
            Error::ManualTaskInProgress,
        );
        f.denied(
            Command::SetDependencies {
                task: tid(1),
                expected_dependency_revision: started.dependency_revision,
                dependencies: vec![],
            },
            Error::ManualTaskInProgress,
        );
        let same_rev = f.rev;
        f.commit(Command::StartHumanTask {
            task: tid(1),
            expected_task_revision: started.modified_revision,
        });
        assert_eq!(f.rev, same_rev);
        f.commit(Command::CancelHumanTask {
            task: tid(1),
            expected_task_revision: started.modified_revision,
        });
        let canceled = f.read().tasks[0].task.clone();
        assert_eq!(canceled.manual_canceled_revision, Some(f.rev));
        assert_eq!(
            canceled.manual_started_revision,
            started.manual_started_revision
        );
        assert_eq!(canceled.manual_completed_revision, None);
        assert_eq!(f.read().tasks[0].status, Status::ManualCanceled);
        assert_eq!(f.read().tasks[1].status, Status::DependencyBlocked);
        f.denied(
            Command::CompleteHumanTask {
                task: tid(1),
                expected_task_revision: canceled.modified_revision,
            },
            Error::ManualTaskCanceled,
        );
        f.denied(
            Command::StartHumanTask {
                task: tid(1),
                expected_task_revision: canceled.modified_revision,
            },
            Error::ManualTaskCanceled,
        );
        let rev = f.rev;
        f.commit(Command::CancelHumanTask {
            task: tid(1),
            expected_task_revision: canceled.modified_revision,
        });
        assert_eq!(f.rev, rev);
    }

    #[test]
    fn started_human_completion_and_cancel_before_start_remain_distinct() {
        let mut f = Fixture::new();
        f.commit(member(1, MemberKind::Human));
        f.commit(task(1, TaskKind::HumanManual, vec![]));
        f.commit(task(2, TaskKind::HumanManual, vec![tid(1)]));
        f.commit(task(3, TaskKind::HumanManual, vec![]));
        f.assign(1, 1);
        f.assign(2, 1);
        let rev = f.read().tasks[0].task.modified_revision;
        f.commit(Command::StartHumanTask {
            task: tid(1),
            expected_task_revision: rev,
        });
        let rev = f.read().tasks[0].task.modified_revision;
        f.commit(Command::CompleteHumanTask {
            task: tid(1),
            expected_task_revision: rev,
        });
        let tasks = f.read().tasks;
        assert_eq!(tasks[0].status, Status::ManualCompleted);
        assert_eq!(tasks[0].task.manual_started_revision, Some(rev));
        assert_eq!(tasks[0].task.manual_completed_revision, Some(f.rev));
        assert_eq!(tasks[1].status, Status::ReadyManual);
        f.commit(Command::CancelHumanTask {
            task: tid(3),
            expected_task_revision: tasks[2].task.modified_revision,
        });
        let tasks = f.read().tasks;
        assert_eq!(tasks[2].status, Status::ManualCanceled);
        assert_eq!(tasks[2].task.manual_started_revision, None);
        assert_eq!(tasks[2].task.manual_canceled_revision, Some(f.rev));
    }

    #[test]
    fn bounded_text_and_canonical_dependency_noop() {
        let mut f = Fixture::new();
        f.denied(
            Command::CreateMember {
                id: mid(1),
                kind: MemberKind::Human,
                name: "\n".into(),
                role_label: "Lead".into(),
            },
            Error::InvalidText,
        );
        f.denied(
            Command::CreateMember {
                id: mid(1),
                kind: MemberKind::Human,
                name: "😀".repeat(41),
                role_label: "Lead".into(),
            },
            Error::InvalidText,
        );
        f.commit(member(1, MemberKind::Human));
        let m = f.read().members[0].clone();
        let rev = f.rev;
        f.commit(Command::EditMember {
            id: m.id,
            expected_config_revision: m.config_revision,
            name: m.name,
            role_label: m.role_label,
        });
        assert_eq!(f.rev, rev);
        f.denied(
            Command::CreateTask {
                id: tid(1),
                kind: TaskKind::HumanManual,
                title: "t".into(),
                description: "😀".repeat(251),
                dependencies: vec![],
            },
            Error::InvalidText,
        );
        f.denied(
            Command::CreateTask {
                id: tid(1),
                kind: TaskKind::HumanManual,
                title: "t".into(),
                description: "x\0y".into(),
                dependencies: vec![],
            },
            Error::InvalidText,
        );
        f.commit(task(1, TaskKind::HumanManual, vec![]));
        f.commit(task(2, TaskKind::HumanManual, vec![]));
        f.commit(task(3, TaskKind::HumanManual, vec![tid(2), tid(1)]));
        let row = f.read().tasks[2].task.clone();
        assert_eq!(row.dependencies, vec![tid(1), tid(2)]);
        let rev = f.rev;
        f.commit(Command::SetDependencies {
            task: tid(3),
            expected_dependency_revision: row.dependency_revision,
            dependencies: vec![tid(1), tid(2)],
        });
        assert_eq!(f.rev, rev);
        assert_eq!(f.read().tasks[0].task.description, "  actual instruction  ");
    }
    #[test]
    fn exhaustion_fails_changed_but_noop_remains_admitted() {
        let mut f = Fixture::new();
        f.commit(member(1, MemberKind::Human));
        f.rev = MAX_GLOBAL_REVISION;
        f.denied(member(2, MemberKind::Human), Error::RevisionExhausted);
        let m = f.read().members[0].clone();
        f.commit(Command::EditMember {
            id: m.id,
            expected_config_revision: m.config_revision,
            name: m.name,
            role_label: m.role_label,
        });
        assert_eq!(f.rev, MAX_GLOBAL_REVISION);
    }
    #[test]
    fn bounded_member_count_and_dependency_fanout() {
        let mut f = Fixture::new();
        for n in 1..=MAX_MEMBERS {
            f.commit(member(n as u64, MemberKind::Human))
        }
        f.denied(
            member((MAX_MEMBERS + 1) as u64, MemberKind::Human),
            Error::Capacity,
        );
        for n in 1..=MAX_DEPENDENCIES + 1 {
            f.commit(task(n as u64, TaskKind::HumanManual, vec![]))
        }
        f.denied(
            task(
                (MAX_DEPENDENCIES + 2) as u64,
                TaskKind::HumanManual,
                (1..=MAX_DEPENDENCIES + 1).map(|n| tid(n as u64)).collect(),
            ),
            Error::Capacity,
        );
    }
    #[test]
    fn canonical_record_bounds_and_retained_task_limit() {
        let mut f = Fixture::new();
        let original = Command::CreateTask {
            id: tid(1),
            kind: TaskKind::HumanManual,
            title: "  t  ".into(),
            description: "😀".repeat(250),
            dependencies: vec![],
        };
        let canonical = original.clone().canonicalized().unwrap();
        assert_eq!(canonical.clone().canonicalized().unwrap(), canonical);
        if let Command::CreateTask {
            title, description, ..
        } = &canonical
        {
            assert_eq!(title, "t");
            assert_eq!(description.len(), MAX_DESCRIPTION_BYTES);
        } else {
            panic!("wrong canonical command")
        }
        f.commit(original);
        for n in 2..=MAX_TASKS {
            f.commit(task(n as u64, TaskKind::HumanManual, vec![]))
        }
        f.denied(
            task((MAX_TASKS + 1) as u64, TaskKind::HumanManual, vec![]),
            Error::Capacity,
        );
    }

    #[test]
    fn ready_execution_wave_filters_deterministically_and_bounds_slots() {
        assert_eq!(DEFAULT_TEAM_CONCURRENCY, 6);
        assert_eq!(MAX_TEAM_CONCURRENCY, 6);
        let mut f = Fixture::new();
        f.commit(member(1, MemberKind::Human));
        f.commit(member(2, MemberKind::AgentSeat));
        f.commit(member(3, MemberKind::AgentSeat));

        f.commit(task(1, TaskKind::PlannedExecution, vec![]));
        f.commit(task(2, TaskKind::PlannedExecution, vec![]));
        f.commit(task(3, TaskKind::PlannedExecution, vec![tid(1)]));
        f.commit(task(4, TaskKind::HumanManual, vec![]));
        f.commit(task(5, TaskKind::PlannedExecution, vec![])); // unassigned
        f.commit(task(6, TaskKind::PlannedExecution, vec![]));
        f.commit(task(7, TaskKind::PlannedExecution, vec![]));
        f.commit(task(8, TaskKind::HumanManual, vec![]));
        f.commit(task(9, TaskKind::PlannedExecution, vec![tid(8)]));

        f.assign(1, 2);
        f.assign(2, 3);
        f.assign(3, 2);
        f.assign(4, 1);
        f.assign(6, 2);
        f.assign(7, 3);
        f.assign(8, 1);
        f.assign(9, 2);

        // Cancel human task 8; dependent task 9 must stay blocked even if id passed in accepted set.
        let rev8 = f.read().tasks[7].task.modified_revision;
        f.commit(Command::CancelHumanTask {
            task: tid(8),
            expected_task_revision: rev8,
        });

        let mut accepted = BTreeSet::new();
        let mut in_flight = BTreeSet::new();

        assert_eq!(
            f.team.ready_execution_wave(&accepted, &in_flight, 0),
            vec![]
        );
        assert_eq!(
            f.team
                .ready_execution_wave(&accepted, &in_flight, DEFAULT_TEAM_CONCURRENCY),
            vec![tid(1), tid(2), tid(6), tid(7)]
        );
        assert_eq!(
            f.team.ready_execution_wave(&accepted, &in_flight, 2),
            vec![tid(1), tid(2)]
        );

        in_flight.insert(tid(2));
        assert_eq!(
            f.team.ready_execution_wave(&accepted, &in_flight, 6),
            vec![tid(1), tid(6), tid(7)]
        );

        in_flight.remove(&tid(2));
        accepted.insert(tid(1));
        accepted.insert(tid(8)); // manually canceled task must not unlock task 9
        assert_eq!(
            f.team.ready_execution_wave(&accepted, &in_flight, 6),
            vec![tid(2), tid(3), tid(6), tid(7)]
        );
    }

    #[test]
    fn member_instructions_and_verified_handoff_context_enforce_bounds_and_isolation() {
        assert_eq!(
            validate_member_instructions("  Focus on correctness.\nCite lines.\tBe brief.  "),
            Ok("Focus on correctness.\nCite lines.\tBe brief.".to_owned())
        );
        assert_eq!(validate_member_instructions("   "), Err(Error::InvalidText));
        assert_eq!(
            validate_member_instructions("bad\0null"),
            Err(Error::InvalidText)
        );
        assert_eq!(
            validate_member_instructions("bad\x1besc"),
            Err(Error::InvalidText)
        );
        assert_eq!(
            validate_member_instructions(&"a".repeat(MAX_MEMBER_INSTRUCTIONS_BYTES)),
            Ok("a".repeat(MAX_MEMBER_INSTRUCTIONS_BYTES))
        );
        assert_eq!(
            validate_member_instructions(&"a".repeat(MAX_MEMBER_INSTRUCTIONS_BYTES + 1)),
            Err(Error::InvalidText)
        );

        let mut f = Fixture::new();
        f.commit(member(2, MemberKind::AgentSeat));
        f.commit(task(1, TaskKind::PlannedExecution, vec![]));
        f.commit(task(2, TaskKind::PlannedExecution, vec![]));
        f.commit(task(3, TaskKind::PlannedExecution, vec![tid(2), tid(1)]));
        f.commit(task(99, TaskKind::PlannedExecution, vec![]));
        f.assign(3, 2);

        let snap = f.read();
        let target = &snap.tasks[2].task;
        let seat = &snap.members[0];
        let context = build_verified_handoff_context(
            target,
            seat,
            Some("  Verify outputs carefully  "),
            &[
                (tid(99), "Other Project", "SECRET_LEAK"),
                (tid(2), "Second Dep", "output-two"),
                (tid(1), "First Dep", "output-one"),
                (tid(1), "Duplicate Dep", "IGNORED_DUPLICATE"),
            ],
        );

        assert!(context.contains("Task 3: Task 3"));
        assert!(context.contains("Verify outputs carefully"));
        assert!(context.contains("output-one"));
        assert!(context.contains("output-two"));
        assert!(!context.contains("SECRET_LEAK"));
        assert!(!context.contains("Other Project"));
        assert!(!context.contains("IGNORED_DUPLICATE"));
        // Canonical sorted dependency order: Task 1 before Task 2
        let pos1 = context.find("output-one").unwrap();
        let pos2 = context.find("output-two").unwrap();
        assert!(pos1 < pos2);
    }
}
