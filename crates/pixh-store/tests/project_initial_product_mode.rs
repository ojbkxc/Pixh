//! Real same-lease C5 product-initial mode/open gate (no activation).
//! Uses a disposable profile and actual C2 storage migration, with explicit
//! synthetic native approval seam. Never a provider call or project file IO.
#![cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
use pixh_core::{WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_store::{
    CatalogActor, CompatibleV7OpenKind, HostCapabilities, StoreError, TranscriptScope,
};
use pixh_team::Scope;
use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const DB: &str = "catalog-v2.sqlite3";
const BACKUP: &str = "catalog-v5.pre-project-tool-product-backup.sqlite3";
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        loop {
            let p = parent.join(format!(
                "pixh-project-initial-mode-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::DirBuilder::new().mode(0o700).create(&p) {
                Ok(()) => return Self(p),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("fixture unavailable: {e}"),
            }
        }
    }
    fn profile(&self) -> HostProfile {
        HostProfile::open(&self.0).unwrap()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn build_project_storage(s: &Scratch) -> (Scope, u64, PathBuf) {
    let profile = s.profile();
    let root = profile.root().to_owned();
    let scope = Scope {
        workspace: WorkspaceId::new(1).unwrap(),
        epoch: WorkspaceEpoch::new(1).unwrap(),
    };
    let actor = CatalogActor::open(profile, HostCapabilities::default()).unwrap();
    actor
        .create_workspace(0, scope.workspace, scope.epoch, "Disposable fixture", 2)
        .unwrap();
    actor.select_workspace(1, Some(scope.workspace)).unwrap();
    actor.enable_team_catalog(2).unwrap();
    actor.enable_team_execution(2).unwrap();
    actor.shutdown().unwrap();
    let v5 = fs::read(root.join(DB)).unwrap();

    let actor = CatalogActor::open(s.profile(), HostCapabilities::default()).unwrap();
    let preview = actor.preview_project_storage_migration(scope, 2).unwrap();
    let receipt = actor
        .commit_project_storage_migration(preview.approve_by_host())
        .unwrap();
    assert!(receipt.predecessor_verified && receipt.reopen_required);
    assert_eq!(receipt.schema_version, 7);
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), v5);
    (scope, 2, root)
}

#[test]
fn project_initial_mode_is_separate_nondefault_and_dormant_until_setup() {
    let s = Scratch::new();
    let (scope, rev, root) = build_project_storage(&s);
    let current = fs::read(root.join(DB)).unwrap();
    let backup = fs::read(root.join(BACKUP)).unwrap();
    assert!(matches!(
        CatalogActor::open(s.profile(), HostCapabilities::default()),
        Err(StoreError::UnsupportedSchema)
    ));

    assert!(CatalogActor::preview_project_initial_v7_open(s.profile(), scope, rev - 1).is_err());
    let preview = CatalogActor::preview_project_initial_v7_open(s.profile(), scope, rev).unwrap();
    assert_eq!(preview.view().kind, CompatibleV7OpenKind::ProjectInitial);
    assert!(HostProfile::open(&s.0).is_err()); // preview owns sole lease
    assert_eq!(preview.deny().revision, rev);
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);

    let wrong = CatalogActor::preview_compatible_v7_model_open(s.profile(), scope, rev).unwrap();
    assert!(matches!(
        CatalogActor::open_project_initial_v7(wrong.approve_by_host()),
        Err(StoreError::CapabilitiesDisabled)
    ));
    let wrong = CatalogActor::preview_project_initial_v7_open(s.profile(), scope, rev).unwrap();
    assert!(matches!(
        CatalogActor::open_compatible_v7(wrong.approve_by_host()),
        Err(StoreError::CapabilitiesDisabled)
    ));

    let preview = CatalogActor::preview_project_initial_v7_open(s.profile(), scope, rev).unwrap();
    let actor = CatalogActor::open_project_initial_v7(preview.approve_by_host()).unwrap();
    let view = actor
        .project_initial_product_mode_readback(scope, rev)
        .unwrap();
    assert_eq!(view.scope, scope);
    assert_eq!(view.revision, rev);
    assert_eq!(view.schema_version, 7);
    assert!(view.predecessor_verified && view.initial_mode_open);
    assert!(
        !view.initial_arm_enabled
            && !view.local_admission_enabled
            && !view.runtime_enabled
            && !view.team_enabled
            && !view.execution_enabled
    );
    assert!(
        actor
            .project_initial_product_mode_readback(scope, rev + 1)
            .is_err()
    );
    assert!(
        actor
            .project_initial_product_mode_readback(
                Scope {
                    epoch: WorkspaceEpoch::new(2).unwrap(),
                    ..scope
                },
                rev
            )
            .is_err()
    );
    assert!(
        actor
            .queue_local(scope.workspace, scope.epoch, rev)
            .is_err()
    );
    assert!(
        actor
            .create_workspace(rev, WorkspaceId::new(2).unwrap(), scope.epoch, "no", 2)
            .is_err()
    );
    assert!(actor.select_workspace(rev, Some(scope.workspace)).is_err());
    assert!(
        actor
            .append_user_message_body_local(
                rev,
                TranscriptScope {
                    workspace: scope.workspace,
                    epoch: scope.epoch
                },
                "no"
            )
            .is_err()
    );
    assert!(actor.enable_team_catalog(rev - 1).is_err());
    assert!(actor.enable_team_execution(rev).is_err());
    assert!(actor.enable_model_runtime(rev).is_err());
    assert!(actor.provider_snapshot().is_err());
    assert_eq!(
        actor
            .project_initial_product_mode_readback(scope, rev)
            .unwrap(),
        view
    );
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), backup);
    assert!(!root.join("provider-profiles-v1.sqlite3").exists());

    let ordinary = CatalogActor::preview_compatible_v7_model_open(s.profile(), scope, rev).unwrap();
    let actor = CatalogActor::open_compatible_v7(ordinary.approve_by_host()).unwrap();
    assert!(matches!(
        actor.project_initial_product_mode_readback(scope, rev),
        Err(StoreError::CapabilitiesDisabled)
    ));
    actor.shutdown().unwrap();
}

#[test]
fn project_initial_mode_exact_scoped_setup_without_any_execution() {
    use pixh_store::{
        ApprovedProviderMetadata, ModelSelection, ProfileMode, ProfileState, TeamAction,
        TeamMemberProfileRequest,
    };
    use pixh_team::{Command as T, MemberKind, TaskKind};
    let s = Scratch::new();
    let (scope, rev, root) = build_project_storage(&s);
    let backup = fs::read(root.join(BACKUP)).unwrap();
    let actor = CatalogActor::open_project_initial_v7(
        CatalogActor::preview_project_initial_v7_open(s.profile(), scope, rev)
            .unwrap()
            .approve_by_host(),
    )
    .unwrap();
    assert!(actor.enable_model_runtime(rev).is_err());
    assert!(actor.enable_team_execution(rev).is_err());
    assert!(actor.provider_snapshot().is_err());
    assert!(
        actor
            .mutate_team(
                scope,
                rev,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "No consent".into(),
                    role_label: "Review".into()
                }
            )
            .is_err()
    );
    actor.enable_team_catalog(rev).unwrap();
    assert!(actor.enable_model_runtime(rev).is_err());
    let member = actor
        .mutate_team(
            scope,
            rev,
            TeamAction::CreateMember {
                kind: MemberKind::AgentSeat,
                name: "Synthetic seat".into(),
                role_label: "Review".into(),
            },
        )
        .unwrap();
    let row = &member.snapshot.members[0];
    let task = actor
        .mutate_team(
            scope,
            member.receipt.revision,
            TeamAction::CreateTask {
                kind: TaskKind::PlannedExecution,
                title: "Synthetic project task".into(),
                description: "No provider request".into(),
                dependencies: vec![],
            },
        )
        .unwrap();
    let task_row = &task.snapshot.tasks[0].task;
    let assigned = actor
        .mutate_team(
            scope,
            task.receipt.revision,
            TeamAction::Change(T::Assign {
                task: task_row.id,
                expected_assignment_revision: task_row.assignment_revision,
                member: Some(row.id),
            }),
        )
        .unwrap();
    let rev = assigned.receipt.revision;
    actor.enable_team_execution(rev).unwrap();
    assert!(actor.provider_snapshot().is_err());
    actor.enable_model_runtime(rev).unwrap();
    let created = actor
        .create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_by_host(
                "http://127.0.0.1:32177/v1/chat/completions",
                "fixture-model",
                ProfileMode::Anonymous,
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
            member: row.id,
            member_revision: row.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: activated.catalog_revision,
            profile: activated.version,
        })
        .unwrap();
    let (bound, binding) = actor.bind_team_member_profile(preview).unwrap();
    let rev = bound.revision;
    let actual = actor
        .project_initial_product_mode_readback(scope, rev)
        .unwrap();
    assert!(
        actual.initial_mode_open
            && actual.predecessor_verified
            && actual.team_enabled
            && actual.execution_enabled
            && actual.runtime_enabled
    );
    assert!(!actual.initial_arm_enabled && !actual.local_admission_enabled);
    assert_eq!(
        actor.team_member_profiles(scope, rev).unwrap(),
        vec![binding.clone()]
    );
    let context = pixh_store::team_request_context(
        &actor.read_team(scope, rev).unwrap(),
        scope,
        task_row.id,
        rev,
        |id| actor.read_team_execution(scope, rev, id),
    )
    .unwrap();
    let selection = ModelSelection {
        profile_id: activated.version.id,
        profile_revision: activated.version.revision,
        model: "fixture-model".into(),
        context_sha256: context.digest,
    };
    assert!(matches!(
        actor.admit_team_execution(rev, context.task, binding, selection, [1; 32]),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert!(
        actor
            .queue_local(scope.workspace, scope.epoch, rev)
            .is_err()
    );
    assert!(actor.select_workspace(rev, Some(scope.workspace)).is_err());
    assert!(
        actor
            .append_user_message_body_local(
                rev,
                TranscriptScope {
                    workspace: scope.workspace,
                    epoch: scope.epoch
                },
                "not setup"
            )
            .is_err()
    );
    assert!(actor.snapshot().unwrap().runs.is_empty());
    assert_eq!(
        actor
            .project_initial_product_mode_readback(scope, rev)
            .unwrap(),
        actual
    );
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), backup);
    actor.shutdown().unwrap();
    let actor = CatalogActor::open_project_initial_v7(
        CatalogActor::preview_project_initial_v7_open(s.profile(), scope, rev)
            .unwrap()
            .approve_by_host(),
    )
    .unwrap();
    let reopened = actor
        .project_initial_product_mode_readback(scope, rev)
        .unwrap();
    assert!(
        !reopened.team_enabled
            && !reopened.execution_enabled
            && !reopened.runtime_enabled
            && !reopened.initial_arm_enabled
    );
    assert!(actor.provider_snapshot().is_err());
    assert!(actor.snapshot().unwrap().runs.is_empty());
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), backup);
}
