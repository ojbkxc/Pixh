//! Native-only team catalog adapter for an explicitly admitted CatalogActor.
//! No profile opener, storage, migration, runtime, review, or renderer registration.
//! A native host must own the same actor used by the rest of the workbench.
//! Keep this adapter unreachable from ordinary startup until opt-in is approved.
use pixh_core::{WorkspaceEpoch, WorkspaceId};
use pixh_store::{CatalogActor, Disposition, StoreError, TeamAction};
use pixh_team::{
    Command, MAX_DEPENDENCIES, MAX_GLOBAL_REVISION, MemberId, MemberKind, Scope, Snapshot, Status,
    TaskId, TaskKind,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Error {
    Refused,
    Unavailable,
    OutcomeUnknown,
}
fn read_error(e: StoreError) -> Error {
    match e {
        StoreError::RevisionConflict | StoreError::InvalidInput | StoreError::Core(_) => {
            Error::Refused
        }
        _ => Error::Unavailable,
    }
}
fn mutation_error(e: StoreError) -> Error {
    match e {
        StoreError::CapabilitiesDisabled
        | StoreError::InvalidInput
        | StoreError::Bound
        | StoreError::RevisionConflict
        | StoreError::Core(_) => Error::Refused,
        _ => Error::OutcomeUnknown,
    }
}
fn id(s: &str) -> Result<u64, Error> {
    if s.is_empty() || s.len() > 20 || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Error::Refused);
    }
    s.parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or(Error::Refused)
}
fn revision(r: u64) -> Result<u64, Error> {
    (r <= MAX_GLOBAL_REVISION)
        .then_some(r)
        .ok_or(Error::Refused)
}
fn member(s: &str) -> Result<MemberId, Error> {
    MemberId::new(id(s)?).ok_or(Error::Refused)
}
fn task(s: &str) -> Result<TaskId, Error> {
    TaskId::new(id(s)?).ok_or(Error::Refused)
}
fn tasks(ids: &[String]) -> Result<Vec<TaskId>, Error> {
    if ids.len() > MAX_DEPENDENCIES {
        return Err(Error::Refused);
    }
    ids.iter().map(|i| task(i)).collect()
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamScopeRequest {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
}
impl TeamScopeRequest {
    fn validated(&self) -> Result<(Scope, u64), Error> {
        Ok((
            Scope {
                workspace: WorkspaceId::new(id(&self.workspace_id)?).ok_or(Error::Refused)?,
                epoch: WorkspaceEpoch::new(id(&self.workspace_epoch)?).ok_or(Error::Refused)?,
            },
            revision(self.expected_revision)?,
        ))
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum MemberType {
    Human,
    AgentSeat,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum TaskType {
    HumanManual,
    PlannedExecution,
}
fn explicit_member<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(d)
}
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum CatalogEdit {
    CreateMember {
        kind: MemberType,
        name: String,
        role_label: String,
    },
    EditMember {
        member_id: String,
        expected_config_revision: u64,
        name: String,
        role_label: String,
    },
    CreateTask {
        kind: TaskType,
        title: String,
        description: String,
        dependencies: Vec<String>,
    },
    EditTask {
        task_id: String,
        expected_task_revision: u64,
        title: String,
        description: String,
    },
    Assign {
        task_id: String,
        expected_assignment_revision: u64,
        #[serde(deserialize_with = "explicit_member")]
        member_id: Option<String>,
    },
    SetDependencies {
        task_id: String,
        expected_dependency_revision: u64,
        dependencies: Vec<String>,
    },
    StartHumanTask {
        task_id: String,
        expected_task_revision: u64,
    },
    CancelHumanTask {
        task_id: String,
        expected_task_revision: u64,
    },
}
impl CatalogEdit {
    fn validated(self) -> Result<TeamAction, Error> {
        Ok(match self {
            Self::CreateMember {
                kind,
                name,
                role_label,
            } => TeamAction::CreateMember {
                kind: match kind {
                    MemberType::Human => MemberKind::Human,
                    MemberType::AgentSeat => MemberKind::AgentSeat,
                },
                name,
                role_label,
            },
            Self::EditMember {
                member_id,
                expected_config_revision,
                name,
                role_label,
            } => TeamAction::Change(Command::EditMember {
                id: member(&member_id)?,
                expected_config_revision: revision(expected_config_revision)?,
                name,
                role_label,
            }),
            Self::CreateTask {
                kind,
                title,
                description,
                dependencies,
            } => TeamAction::CreateTask {
                kind: match kind {
                    TaskType::HumanManual => TaskKind::HumanManual,
                    TaskType::PlannedExecution => TaskKind::PlannedExecution,
                },
                title,
                description,
                dependencies: tasks(&dependencies)?,
            },
            Self::EditTask {
                task_id,
                expected_task_revision,
                title,
                description,
            } => TeamAction::Change(Command::EditTask {
                task: task(&task_id)?,
                expected_task_revision: revision(expected_task_revision)?,
                title,
                description,
            }),
            Self::Assign {
                task_id,
                expected_assignment_revision,
                member_id,
            } => TeamAction::Change(Command::Assign {
                task: task(&task_id)?,
                expected_assignment_revision: revision(expected_assignment_revision)?,
                member: member_id.as_deref().map(member).transpose()?,
            }),
            Self::SetDependencies {
                task_id,
                expected_dependency_revision,
                dependencies,
            } => TeamAction::Change(Command::SetDependencies {
                task: task(&task_id)?,
                expected_dependency_revision: revision(expected_dependency_revision)?,
                dependencies: tasks(&dependencies)?,
            }),
            Self::StartHumanTask {
                task_id,
                expected_task_revision,
            } => TeamAction::Change(Command::StartHumanTask {
                task: task(&task_id)?,
                expected_task_revision: revision(expected_task_revision)?,
            }),
            Self::CancelHumanTask {
                task_id,
                expected_task_revision,
            } => TeamAction::Change(Command::CancelHumanTask {
                task: task(&task_id)?,
                expected_task_revision: revision(expected_task_revision)?,
            }),
        })
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamEditRequest {
    scope: TeamScopeRequest,
    edit: CatalogEdit,
}
fn project(s: Snapshot) -> Value {
    json!({
        "workspaceId":s.scope.workspace.get().to_string(),
        "workspaceEpoch":s.scope.epoch.get().to_string(),
        "revision":s.revision,
        "members":s.members.into_iter().map(|m|json!({
            "id":m.id.get().to_string(), "kind":match m.kind {MemberKind::Human=>"human",MemberKind::AgentSeat=>"agent-seat"}, "name":m.name,"roleLabel":m.role_label,"configRevision":m.config_revision
        })).collect::<Vec<_>>(),
        "tasks":s.tasks.into_iter().map(|v| {
            let t=v.task;
            let mut row = json!({
                "id":t.id.get().to_string(), "kind":match t.kind {TaskKind::HumanManual=>"human-manual",TaskKind::PlannedExecution=>"planned-execution"},
                "title":t.title,"description":t.description,"assignee":t.assignee.map(|m|m.get().to_string()),
                "assignmentRevision":t.assignment_revision,"dependencies":t.dependencies.into_iter().map(|i|i.get().to_string()).collect::<Vec<_>>(),
                "dependencyRevision":t.dependency_revision,"modifiedRevision":t.modified_revision,"manualCompletedRevision":t.manual_completed_revision,
                "status":match v.status {Status::Unassigned=>"unassigned",Status::DependencyBlocked=>"dependency-blocked",Status::ReadyManual=>"ready-manual",Status::ExecutionPrerequisitesMet=>"execution-prerequisites-met",Status::ManualCompleted=>"manual-completed",Status::ManualInProgress=>"manual-in-progress",Status::ManualCanceled=>"manual-canceled"},
                "blockedBy":v.blocked_by.into_iter().map(|i|i.get().to_string()).collect::<Vec<_>>()
            });
            // Preserve exact old wire shape for untouched/legacy tasks.
            if let Some(started) = t.manual_started_revision {
                row["manualStartedRevision"] = json!(started);
            }
            if let Some(canceled) = t.manual_canceled_revision {
                row["manualCanceledRevision"] = json!(canceled);
            }
            row
        }).collect::<Vec<_>>()
    })
}
/// No authority is added by constructing this borrow; explicit mode, exact
/// selected workspace/epoch and CAS are checked by the sole actor per call.
pub struct TeamCatalogAdapter<'a>(&'a CatalogActor, bool);
impl<'a> TeamCatalogAdapter<'a> {
    #[cfg(any(
        test,
        feature = "native-team-catalog-smoke",
        feature = "native-team-webview-smoke"
    ))]
    pub fn new(actor: &'a CatalogActor) -> Self {
        // Existing phase-A smoke never advertises lifecycle support.
        Self(actor, false)
    }
    /// Admitted product actor only; the caller is the native host compiled
    /// with the separate product feature, never a renderer-supplied flag.
    #[cfg(any(test, feature = "native-team-product"))]
    pub(crate) fn with_manual_lifecycle(actor: &'a CatalogActor) -> Result<Self, Error> {
        let state = actor.team_catalog_setup_state().map_err(read_error)?;
        if !state.team_enabled || !state.team_storage {
            return Err(Error::Refused);
        }
        Ok(Self(actor, true))
    }
    fn supports(&self, snapshot: &Snapshot) -> bool {
        self.1
            || snapshot.tasks.iter().all(|row| {
                row.task.manual_started_revision.is_none()
                    && row.task.manual_canceled_revision.is_none()
            })
    }
    pub fn read(&self, request: TeamScopeRequest) -> Result<Value, Error> {
        let (scope, expected) = request.validated()?;
        let actual = self.0.read_team(scope, expected).map_err(read_error)?;
        if !self.supports(&actual) {
            return Err(Error::Refused);
        }
        Ok(project(actual))
    }
    pub fn edit(&self, request: TeamEditRequest) -> Result<Value, Error> {
        let (scope, expected) = request.scope.validated()?;
        if !self.1
            && matches!(
                &request.edit,
                CatalogEdit::StartHumanTask { .. } | CatalogEdit::CancelHumanTask { .. }
            )
        {
            return Err(Error::Refused);
        }
        let action = request.edit.validated()?;
        if !self.1 {
            // Old-capability clients cannot mutate/read a lifecycle-bearing
            // snapshot they cannot faithfully interpret. Reuse exact CAS;
            // a subsequent concurrent change is rejected by mutate_team.
            let before = self.0.read_team(scope, expected).map_err(mutation_error)?;
            if !self.supports(&before) {
                return Err(Error::Refused);
            }
        }
        let commit = self
            .0
            .mutate_team(scope, expected, action)
            .map_err(mutation_error)?;
        let r = commit.receipt;
        let disposition = match r.disposition {
            Disposition::Committed if expected.checked_add(1) == Some(r.revision) => "committed",
            Disposition::NoChange if expected == r.revision => "no-change",
            _ => return Err(Error::OutcomeUnknown),
        };
        if r.intent.is_some()
            || commit.snapshot.scope != scope
            || commit.snapshot.revision != r.revision
            || !self.supports(&commit.snapshot)
            || revision(r.revision).is_err()
        {
            return Err(Error::OutcomeUnknown);
        }
        Ok(
            json!({"requestId":r.request_id.get().to_string(),"disposition":disposition,"snapshot":project(commit.snapshot)}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_host::HostProfile;
    use pixh_store::HostCapabilities;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "pixh-team-adapter-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
        fn profile(&self) -> HostProfile {
            HostProfile::open(&self.0.join("profile")).unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn scope_request(r: u64) -> Value {
        json!({"workspaceId":"1","workspaceEpoch":"1","expectedRevision":r})
    }
    fn read(a: &TeamCatalogAdapter<'_>, r: u64) -> Result<Value, Error> {
        a.read(serde_json::from_value(scope_request(r)).unwrap())
    }
    fn edit(a: &TeamCatalogAdapter<'_>, r: u64, e: Value) -> Result<Value, Error> {
        a.edit(serde_json::from_value(json!({"scope":scope_request(r),"edit":e})).unwrap())
    }
    fn initialize(actor: &CatalogActor) {
        let w = WorkspaceId::new(1).unwrap();
        actor
            .create_workspace(0, w, WorkspaceEpoch::new(1).unwrap(), "Desk", 6)
            .unwrap();
        actor.select_workspace(1, Some(w)).unwrap();
    }
    #[test]
    fn ordinary_disabled_and_explicit_reopen_preserves_state() {
        let s = Scratch::new();
        let caps = HostCapabilities::default();
        let actor = CatalogActor::open(s.profile(), caps).unwrap();
        initialize(&actor);
        assert!(matches!(
            TeamCatalogAdapter::with_manual_lifecycle(&actor),
            Err(Error::Refused)
        ));
        let a = TeamCatalogAdapter::new(&actor);
        assert_eq!(read(&a, 2), Err(Error::Unavailable));
        assert_eq!(
            edit(
                &a,
                2,
                json!({"type":"create-member","kind":"human","name":"A","roleLabel":"Reviewer"})
            ),
            Err(Error::Refused)
        );
        actor.shutdown().unwrap();
        assert!(matches!(
            CatalogActor::open_with_team_catalog(s.profile(), caps),
            Err(StoreError::MigrationRequired)
        ));
        CatalogActor::open_with_body_storage(s.profile(), caps)
            .unwrap()
            .shutdown()
            .unwrap();
        let actor = CatalogActor::open_with_team_catalog(s.profile(), caps).unwrap();
        let a = TeamCatalogAdapter::new(&actor);
        assert_eq!(read(&a, 2).unwrap()["members"], json!([]));
        let receipt=edit(&a,2,json!({"type":"create-member","kind":"human","name":" Alice ","roleLabel":" Reviewer "})).unwrap();
        assert_eq!(receipt["disposition"], "committed");
        assert_eq!(receipt["snapshot"]["members"][0]["id"], "3");
        assert_eq!(receipt["snapshot"]["members"][0]["name"], "Alice");
        assert_eq!(read(&a, 2), Err(Error::Refused));
        let expected = read(&a, 3).unwrap();
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(s.profile(), caps).unwrap();
        assert_eq!(
            read(&TeamCatalogAdapter::new(&actor), 3),
            Err(Error::Unavailable)
        );
        actor.shutdown().unwrap();
        let actor = CatalogActor::open_with_team_catalog(s.profile(), caps).unwrap();
        assert_eq!(read(&TeamCatalogAdapter::new(&actor), 3).unwrap(), expected);
        actor.shutdown().unwrap();
    }
    #[test]
    fn exact_scopes_dependencies_and_no_fake_worker() {
        let s = Scratch::new();
        let actor =
            CatalogActor::open_with_team_catalog(s.profile(), HostCapabilities::default()).unwrap();
        initialize(&actor);
        let a = TeamCatalogAdapter::new(&actor);
        let m = edit(
            &a,
            2,
            json!({"type":"create-member","kind":"agent-seat","name":"Dev","roleLabel":"Coder"}),
        )
        .unwrap();
        assert_eq!(m["snapshot"]["members"][0]["kind"], "agent-seat");
        let t=edit(&a,3,json!({"type":"create-task","kind":"planned-execution","title":"Implement","description":"test","dependencies":[]})).unwrap();
        assert_eq!(t["snapshot"]["tasks"][0]["status"], "unassigned");
        let assignment = edit(
            &a,
            4,
            json!({"type":"assign","taskId":"4","expectedAssignmentRevision":4,"memberId":"3"}),
        )
        .unwrap();
        assert_eq!(
            assignment["snapshot"]["tasks"][0]["status"],
            "execution-prerequisites-met"
        );
        assert_eq!(
            assignment["snapshot"]["tasks"][0]["manualCompletedRevision"],
            Value::Null
        );
        let no_change = edit(
            &a,
            5,
            json!({"type":"assign","taskId":"4","expectedAssignmentRevision":5,"memberId":"3"}),
        )
        .unwrap();
        assert_eq!(no_change["disposition"], "no-change");
        assert_eq!(no_change["snapshot"]["revision"], 5);
        assert_eq!(
            edit(
                &a,
                5,
                json!({"type":"set-dependencies","taskId":"4","expectedDependencyRevision":4,"dependencies":["4"]})
            ),
            Err(Error::Refused)
        );
        assert_eq!(
            edit(
                &a,
                5,
                json!({"type":"assign","taskId":"4","expectedAssignmentRevision":4,"memberId":null})
            ),
            Err(Error::Refused)
        );
        let wrong = serde_json::from_value(
            json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":5}),
        )
        .unwrap();
        assert_eq!(a.read(wrong), Err(Error::Refused));
        assert!(actor.snapshot().unwrap().runs.is_empty());
        actor.shutdown().unwrap();
    }
    #[test]
    fn wire_human_work_tracking_is_exact_and_never_launches_agent() {
        let s = Scratch::new();
        let actor =
            CatalogActor::open_with_team_catalog(s.profile(), HostCapabilities::default()).unwrap();
        initialize(&actor);
        let a = TeamCatalogAdapter::new(&actor);
        edit(
            &a,
            2,
            json!({"type":"create-member","kind":"human","name":"Review","roleLabel":"Reviewer"}),
        )
        .unwrap();
        let created = edit(
            &a,
            3,
            json!({"type":"create-task","kind":"human-manual","title":"Review","description":"fixed local task","dependencies":[]}),
        )
        .unwrap();
        assert!(
            created["snapshot"]["tasks"][0]
                .get("manualStartedRevision")
                .is_none()
        );
        assert!(
            created["snapshot"]["tasks"][0]
                .get("manualCanceledRevision")
                .is_none()
        );
        let ready = edit(
            &a,
            4,
            json!({"type":"assign","taskId":"4","expectedAssignmentRevision":4,"memberId":"3"}),
        )
        .unwrap();
        assert_eq!(ready["snapshot"]["tasks"][0]["status"], "ready-manual");
        assert_eq!(
            edit(
                &a,
                5,
                json!({"type":"start-human-task","taskId":"4","expectedTaskRevision":5}),
            ),
            Err(Error::Refused)
        );
        assert_eq!(
            edit(
                &a,
                5,
                json!({"type":"cancel-human-task","taskId":"4","expectedTaskRevision":5}),
            ),
            Err(Error::Refused)
        );
        assert_eq!(actor.snapshot().unwrap().revision, 5);
        let admitted = TeamCatalogAdapter::with_manual_lifecycle(&actor).unwrap();
        let started = edit(
            &admitted,
            5,
            json!({"type":"start-human-task","taskId":"4","expectedTaskRevision":5}),
        )
        .unwrap();
        assert_eq!(read(&a, 6), Err(Error::Refused));
        assert_eq!(
            edit(
                &a,
                6,
                json!({"type":"edit-task","taskId":"4","expectedTaskRevision":6,"title":"Do not change","description":""}),
            ),
            Err(Error::Refused)
        );
        assert_eq!(
            started["snapshot"]["tasks"][0]["status"],
            "manual-in-progress"
        );
        assert_eq!(started["snapshot"]["tasks"][0]["manualStartedRevision"], 6);
        assert_eq!(
            edit(
                &admitted,
                6,
                json!({"type":"cancel-human-task","taskId":"4","expectedTaskRevision":5}),
            ),
            Err(Error::Refused)
        );
        let canceled = edit(
            &admitted,
            6,
            json!({"type":"cancel-human-task","taskId":"4","expectedTaskRevision":6}),
        )
        .unwrap();
        assert_eq!(
            canceled["snapshot"]["tasks"][0]["status"],
            "manual-canceled"
        );
        assert_eq!(canceled["snapshot"]["tasks"][0]["manualStartedRevision"], 6);
        assert_eq!(
            canceled["snapshot"]["tasks"][0]["manualCanceledRevision"],
            7
        );
        assert_eq!(
            canceled["snapshot"]["tasks"][0]["manualCompletedRevision"],
            Value::Null
        );
        assert_eq!(read(&admitted, 7).unwrap(), canceled["snapshot"]);
        assert!(actor.snapshot().unwrap().runs.is_empty());
        actor.shutdown().unwrap();
    }

    #[test]
    fn wire_refuses_authority_fields_and_noncanonical_ids() {
        let s = Scratch::new();
        let actor =
            CatalogActor::open_with_team_catalog(s.profile(), HostCapabilities::default()).unwrap();
        initialize(&actor);
        let a = TeamCatalogAdapter::new(&actor);
        for invalid in [
            json!({"type":"create-member","kind":"human","name":"A","roleLabel":"Reviewer","id":"3"}),
            json!({"type":"complete-human-task","taskId":"4","expectedTaskRevision":4}),
            json!({"type":"start-human-task","taskId":"4","expectedTaskRevision":4,"fence":"forged"}),
            json!({"type":"cancel-human-task","taskId":"4","expectedTaskRevision":4,"remoteStopped":true}),
            json!({"type":"assign","taskId":"4","expectedAssignmentRevision":4}),
            json!({"type":"assign","taskId":"4","expectedAssignmentRevision":4,"memberId":null,"confirmed":true}),
        ] {
            assert!(
                serde_json::from_value::<TeamEditRequest>(
                    json!({"scope":scope_request(2),"edit":invalid})
                )
                .is_err()
            );
        }
        for bad in ["0", "01", "+1", "18446744073709551616", " 1"] {
            let req = serde_json::from_value(
                json!({"workspaceId":bad,"workspaceEpoch":"1","expectedRevision":2}),
            )
            .unwrap();
            assert_eq!(a.read(req), Err(Error::Refused));
        }
        assert_eq!(read(&a, MAX_GLOBAL_REVISION + 1), Err(Error::Refused));
        assert!(actor.snapshot().unwrap().runs.is_empty());
        actor.shutdown().unwrap();
    }
}
