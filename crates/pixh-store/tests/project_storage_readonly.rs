//! Actual non-test build of the explicitly enabled read-only support API.
//! Disposable v7 construction only: a synthetic header flip after actual v5
//! actor history and exact backup. This is not native migration acceptance.
#![cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
use pixh_core::{WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_store::{CatalogActor, HostCapabilities, StoreError, TranscriptRead, TranscriptScope};
use pixh_team::Scope;
use rusqlite::Connection;
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const DB: &str = "catalog-v2.sqlite3";
const BACKUP: &str = "catalog-v5.pre-project-tool-product-backup.sqlite3";
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        loop {
            let p = parent.join(format!(
                "pixh-project-ro-integration-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let mut b = fs::DirBuilder::new();
            b.mode(0o700);
            match b.create(&p) {
                Ok(()) => return Self(p),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("private fixture unavailable: {e}"),
            }
        }
    }
    fn profile(&self) -> HostProfile {
        HostProfile::open(&self.0).unwrap()
    }
    fn root(&self) -> PathBuf {
        let p = self.profile();
        p.root().to_owned()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn transcript(scope: Scope) -> TranscriptScope {
    TranscriptScope {
        workspace: scope.workspace,
        epoch: scope.epoch,
    }
}
fn build_v5(s: &Scratch, title: &str) -> (Scope, u64) {
    let actor = CatalogActor::open(s.profile(), HostCapabilities::default()).unwrap();
    let scope = Scope {
        workspace: WorkspaceId::new(1).unwrap(),
        epoch: WorkspaceEpoch::new(1).unwrap(),
    };
    actor
        .create_workspace(0, scope.workspace, scope.epoch, title, 2)
        .unwrap();
    actor.select_workspace(1, Some(scope.workspace)).unwrap();
    actor.enable_team_catalog(2).unwrap();
    actor.enable_team_execution(2).unwrap();
    actor
        .append_user_message_body_local(2, transcript(scope), &"synthetic predecessor ".repeat(140))
        .unwrap();
    actor.shutdown().unwrap();
    (scope, 3)
}
fn save_backup(root: &Path, bytes: &[u8]) {
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(BACKUP))
        .unwrap();
    out.write_all(bytes).unwrap();
    out.sync_all().unwrap();
}
/// No actual native migration authority is exercised by this test fixture.
fn synthetic_header(root: &Path, version: i64) {
    let conn = Connection::open(root.join(DB)).unwrap();
    conn.pragma_update(None, "user_version", version).unwrap();
}
fn confirm_readonly(
    actor: &CatalogActor,
    scope: Scope,
    revision: u64,
    expected_schema: i64,
    expected_entries: usize,
) {
    let state = actor.project_storage_readback(scope, revision).unwrap();
    assert_eq!(state.scope, scope);
    assert_eq!(state.revision, revision);
    assert_eq!(state.schema_version, expected_schema);
    assert_eq!(state.project_storage, expected_schema == 7);
    assert_eq!(state.predecessor_verified, expected_schema == 7);
    assert!(!state.runtime_enabled && !state.team_enabled && !state.execution_enabled);
    assert!(!state.project_execution_enabled && !state.migration_enabled);
    assert_eq!(state.unresolved_runs, 0);
    let page = actor
        .read_transcript(TranscriptRead {
            scope: transcript(scope),
            expected_revision: revision,
            after_revision: 0,
            limit: 8,
        })
        .unwrap();
    assert_eq!(page.entries.len(), expected_entries);
    assert_eq!(page.entries[0].text, "synthetic predecessor ".repeat(140));
    if expected_entries == 2 {
        assert_eq!(page.entries[1].text, "synthetic later body ".repeat(150));
    }
    assert!(actor.project_storage_readback(scope, revision - 1).is_err());
    assert!(
        actor
            .project_storage_readback(
                Scope {
                    workspace: scope.workspace,
                    epoch: WorkspaceEpoch::new(2).unwrap()
                },
                revision
            )
            .is_err()
    );
    assert!(matches!(
        actor.queue_local(scope.workspace, scope.epoch, revision),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert!(matches!(
        actor.select_workspace(revision, None),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert!(matches!(
        actor.append_user_message_body_local(revision, transcript(scope), "must not persist"),
        Err(StoreError::CapabilitiesDisabled)
    ));
    assert!(actor.enable_model_runtime(revision).is_err());
    assert!(actor.enable_team_catalog(revision).is_err());
    assert!(actor.enable_team_execution(revision).is_err());
    assert!(actor.provider_snapshot().is_err());
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    assert_eq!(
        actor.project_storage_readback(scope, revision).unwrap(),
        state
    );
}

#[test]
fn supported_open_reads_existing_v5_and_extended_v7_but_legacy_refuses_v7_byte_identically() {
    let s = Scratch::new();
    let (scope, rev) = build_v5(&s, "Fixture desk");
    let root = s.root();
    let preimage = fs::read(root.join(DB)).unwrap();
    let actor = CatalogActor::open_project_storage_supported(s.profile()).unwrap();
    confirm_readonly(&actor, scope, rev, 5, 1);
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), preimage);
    assert!(!root.join(BACKUP).exists());
    assert!(!root.join("provider-profiles-v1.sqlite3").exists());
    save_backup(&root, &preimage);
    // Existing v5 ordinary behavior remains unchanged under the feature.
    let actor = CatalogActor::open(s.profile(), HostCapabilities::default()).unwrap();
    assert!(actor.project_storage_readback(scope, rev).is_err());
    actor
        .append_user_message_body_local(
            rev,
            transcript(scope),
            &"synthetic later body ".repeat(150),
        )
        .unwrap();
    actor.shutdown().unwrap();
    synthetic_header(&root, 7);
    let current = fs::read(root.join(DB)).unwrap();
    let actor = CatalogActor::open_project_storage_supported(s.profile()).unwrap();
    confirm_readonly(&actor, scope, rev + 1, 7, 2);
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), preimage);
    assert!(!root.join("provider-profiles-v1.sqlite3").exists());
    // This integration test compiles pixh-store as a non-test crate, so
    // the legacy setup's actual v7 rejection is exercised.
    assert!(matches!(
        CatalogActor::open(s.profile(), HostCapabilities::default()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), preimage);
}

#[test]
fn supported_open_refuses_missing_foreign_hardlinked_backup_and_sidecars() {
    let s = Scratch::new();
    let (scope, rev) = build_v5(&s, "Fixture desk");
    let root = s.root();
    let preimage = fs::read(root.join(DB)).unwrap();
    synthetic_header(&root, 7);
    let current = fs::read(root.join(DB)).unwrap();
    assert!(CatalogActor::open_project_storage_supported(s.profile()).is_err());
    let foreign = Scratch::new();
    build_v5(&foreign, "Different desk");
    let wrong = fs::read(foreign.root().join(DB)).unwrap();
    save_backup(&root, &wrong);
    assert!(CatalogActor::open_project_storage_supported(s.profile()).is_err());
    let old = root.join(BACKUP);
    assert_eq!(fs::read(&old).unwrap(), wrong);
    fs::remove_file(&old).unwrap();
    save_backup(&root, &preimage);
    let alias = root.join("private-synthetic-hardlink");
    fs::hard_link(&old, &alias).unwrap();
    assert!(CatalogActor::open_project_storage_supported(s.profile()).is_err());
    fs::remove_file(alias).unwrap();
    let journal = root.join(format!("{DB}-journal"));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&journal)
        .unwrap();
    assert!(CatalogActor::open_project_storage_supported(s.profile()).is_err());
    assert!(journal.exists());
    fs::remove_file(journal).unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(&old).unwrap(), preimage);
    let actor = CatalogActor::open_project_storage_supported(s.profile()).unwrap();
    assert!(
        actor
            .project_storage_readback(scope, rev)
            .unwrap()
            .predecessor_verified
    );
    // Actual path replacement with even identical bytes invalidates the
    // live read-only actor's retained custody. No stale successful reads.
    fs::rename(&old, root.join("private-synthetic-moved")).unwrap();
    save_backup(&root, &preimage);
    assert!(actor.project_storage_readback(scope, rev).is_err());
    assert!(actor.snapshot().is_err());
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(&old).unwrap(), preimage);
}

#[test]
fn supported_open_never_adopts_nonidle_predecessor_or_v6_or_missing_catalog() {
    let missing = Scratch::new();
    let root = missing.root();
    assert!(CatalogActor::open_project_storage_supported(missing.profile()).is_err());
    assert!(!root.join(DB).exists());
    let s = Scratch::new();
    let (scope, rev) = build_v5(&s, "Fixture desk");
    let actor = CatalogActor::open(s.profile(), HostCapabilities::default()).unwrap();
    actor
        .queue_local(scope.workspace, scope.epoch, rev)
        .unwrap();
    actor.shutdown().unwrap();
    let root = s.root();
    let prior = fs::read(root.join(DB)).unwrap();
    save_backup(&root, &prior);
    synthetic_header(&root, 7);
    let current = fs::read(root.join(DB)).unwrap();
    assert!(CatalogActor::open_project_storage_supported(s.profile()).is_err());
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), prior);
    synthetic_header(&root, 6);
    let current = fs::read(root.join(DB)).unwrap();
    assert!(CatalogActor::open_project_storage_supported(s.profile()).is_err());
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
}

#[cfg(feature = "project-storage-migration")]
#[test]
fn explicit_same_actor_migration_checks_full_head_then_seals_and_reopens_readonly() {
    let s = Scratch::new();
    let (scope, rev) = build_v5(&s, "Actual migration desk");
    let root = s.root();
    let actor = CatalogActor::open(s.profile(), HostCapabilities::default()).unwrap();
    let initial = fs::read(root.join(DB)).unwrap();
    let preview = actor.preview_project_storage_migration(scope, rev).unwrap();
    assert_eq!(preview.view().scope, scope);
    assert_eq!(preview.view().revision, rev);
    assert_eq!(preview.view().from_schema, 5);
    assert_eq!(preview.view().to_schema, 7);
    assert_eq!(preview.deny().revision, rev);
    assert_eq!(fs::read(root.join(DB)).unwrap(), initial);
    assert!(!root.join(BACKUP).exists());

    // Actual NoChange still appends a journal request and changes its head,
    // without changing the user-visible global revision or selected scope.
    let stale = actor
        .preview_project_storage_migration(scope, rev)
        .unwrap()
        .approve_by_host();
    assert_eq!(
        actor.select_workspace(rev, Some(scope.workspace)).unwrap(),
        rev
    );
    let current = fs::read(root.join(DB)).unwrap();
    assert_ne!(current, initial);
    assert!(matches!(
        actor.commit_project_storage_migration(stale),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(actor.snapshot().unwrap().revision, rev);
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert!(!root.join(BACKUP).exists());

    let approval = actor
        .preview_project_storage_migration(scope, rev)
        .unwrap()
        .approve_by_host();
    let another = actor
        .preview_project_storage_migration(scope, rev)
        .unwrap()
        .approve_by_host();
    let receipt = actor.commit_project_storage_migration(approval).unwrap();
    assert_eq!(receipt.scope, scope);
    assert_eq!(receipt.revision, rev);
    assert_eq!(receipt.schema_version, 7);
    assert!(receipt.project_storage && receipt.predecessor_verified && receipt.reopen_required);
    assert!(
        !receipt.runtime_enabled
            && !receipt.team_enabled
            && !receipt.execution_enabled
            && !receipt.project_execution_enabled
    );
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), current);
    let migrated = fs::read(root.join(DB)).unwrap();

    // The original writable connection cannot perform even ordinary
    // readback or mutation in this transitioned lease. No second preview,
    // pending approval, provider/runtime/team operation or generic write.
    assert!(matches!(
        actor.snapshot(),
        Err(StoreError::MigrationRequired)
    ));
    assert!(matches!(
        actor.commit_project_storage_migration(another),
        Err(StoreError::MigrationRequired)
    ));
    assert!(actor.preview_project_storage_migration(scope, rev).is_err());
    assert!(
        actor
            .queue_local(scope.workspace, scope.epoch, rev)
            .is_err()
    );
    assert!(
        actor
            .append_user_message_body_local(rev, transcript(scope), "must not persist")
            .is_err()
    );
    assert!(actor.enable_team_catalog(rev).is_err());
    assert!(actor.enable_model_runtime(rev).is_err());
    assert!(actor.provider_snapshot().is_err());
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), migrated);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), current);

    // Actual sole read-only reopen of the migrated catalog, not the actor's
    // same-connection cached state or a synthetic PRAGMA test header.
    let reader = CatalogActor::open_project_storage_supported(s.profile()).unwrap();
    confirm_readonly(&reader, scope, rev, 7, 1);
    reader.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), migrated);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), current);
    assert!(matches!(
        CatalogActor::open(s.profile(), HostCapabilities::default()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert_eq!(fs::read(root.join(DB)).unwrap(), migrated);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), current);
}

#[cfg(feature = "project-storage-migration")]
#[test]
fn native_migration_refuses_foreign_lease_active_session_and_foreign_backup() {
    let a = Scratch::new();
    let b = Scratch::new();
    let (scope, rev) = build_v5(&a, "Same durable desk");
    build_v5(&b, "Same durable desk");
    let root_a = a.root();
    let root_b = b.root();
    let actor_a = CatalogActor::open(a.profile(), HostCapabilities::default()).unwrap();
    let actor_b = CatalogActor::open(b.profile(), HostCapabilities::default()).unwrap();
    let bytes_a = fs::read(root_a.join(DB)).unwrap();
    let bytes_b = fs::read(root_b.join(DB)).unwrap();
    let foreign = actor_a
        .preview_project_storage_migration(scope, rev)
        .unwrap()
        .approve_by_host();
    assert!(matches!(
        actor_b.commit_project_storage_migration(foreign),
        Err(StoreError::Unauthorized)
    ));
    assert!(
        actor_b
            .preview_project_storage_migration(scope, rev - 1)
            .is_err()
    );
    assert!(
        actor_b
            .preview_project_storage_migration(
                Scope {
                    workspace: scope.workspace,
                    epoch: WorkspaceEpoch::new(2).unwrap()
                },
                rev
            )
            .is_err()
    );
    assert_eq!(fs::read(root_a.join(DB)).unwrap(), bytes_a);
    assert_eq!(fs::read(root_b.join(DB)).unwrap(), bytes_b);
    assert!(!root_a.join(BACKUP).exists());
    assert!(!root_b.join(BACKUP).exists());
    actor_b.enable_team_catalog(rev).unwrap();
    assert!(
        actor_b
            .preview_project_storage_migration(scope, rev)
            .is_err()
    );
    assert!(!root_b.join(BACKUP).exists());
    actor_a.shutdown().unwrap();
    actor_b.shutdown().unwrap();

    // An existing foreign backup is not adopted, overwritten or removed.
    let foreign_bytes = b"foreign synthetic backup";
    save_backup(&root_b, foreign_bytes);
    let actor = CatalogActor::open(b.profile(), HostCapabilities::default()).unwrap();
    let before = fs::read(root_b.join(DB)).unwrap();
    let approval = actor
        .preview_project_storage_migration(scope, rev)
        .unwrap()
        .approve_by_host();
    assert!(actor.commit_project_storage_migration(approval).is_err());
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root_b.join(DB)).unwrap(), before);
    assert_eq!(fs::read(root_b.join(BACKUP)).unwrap(), foreign_bytes);
    // Actual old schema still opens through ordinary legacy after rollback.
    let actor = CatalogActor::open(b.profile(), HostCapabilities::default()).unwrap();
    assert_eq!(actor.snapshot().unwrap().revision, rev);
    actor.shutdown().unwrap();
}

#[cfg(feature = "project-storage-migration")]
#[test]
fn native_migration_refuses_nonclosed_run_in_another_workspace_and_readonly_owner() {
    let s = Scratch::new();
    let (scope, rev) = build_v5(&s, "Fixture desk");
    let root = s.root();
    let actor = CatalogActor::open(s.profile(), HostCapabilities::default()).unwrap();
    let other = WorkspaceId::new(2).unwrap();
    let epoch = WorkspaceEpoch::new(2).unwrap();
    actor
        .create_workspace(rev, other, epoch, "Other desk", 2)
        .unwrap();
    actor.select_workspace(rev + 1, Some(other)).unwrap();
    actor.queue_local(other, epoch, rev + 2).unwrap();
    actor
        .select_workspace(rev + 3, Some(scope.workspace))
        .unwrap();
    let current = fs::read(root.join(DB)).unwrap();
    assert!(matches!(
        actor.preview_project_storage_migration(scope, rev + 4),
        Err(StoreError::Unavailable)
    ));
    assert!(!root.join(BACKUP).exists());
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    actor.shutdown().unwrap();
    let reader = CatalogActor::open_project_storage_supported(s.profile()).unwrap();
    assert!(
        reader
            .preview_project_storage_migration(scope, rev + 4)
            .is_err()
    );
    assert!(
        !reader
            .project_storage_readback(scope, rev + 4)
            .unwrap()
            .migration_enabled
    );
    reader.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert!(!root.join(BACKUP).exists());
}

#[cfg(feature = "project-storage-ordinary-compat")]
fn actual_v7(s: &Scratch) -> (Scope, u64) {
    let (scope, rev) = build_v5(s, "Compatible desk");
    let actor = CatalogActor::open(s.profile(), HostCapabilities::default()).unwrap();
    let approval = actor
        .preview_project_storage_migration(scope, rev)
        .unwrap()
        .approve_by_host();
    assert_eq!(
        actor
            .commit_project_storage_migration(approval)
            .unwrap()
            .schema_version,
        7
    );
    actor.shutdown().unwrap();
    (scope, rev)
}
#[cfg(feature = "project-storage-ordinary-compat")]
fn compatible(s: &Scratch, scope: Scope, rev: u64) -> CatalogActor {
    let p = CatalogActor::preview_compatible_v7_open(s.profile(), scope, rev).unwrap();
    assert_eq!(p.view().scope, scope);
    assert_eq!(p.view().revision, rev);
    assert_eq!(p.view().schema_version, 7);
    assert!(HostProfile::open(&s.0).is_err());
    CatalogActor::open_compatible_v7(p.approve_by_host()).unwrap()
}

#[cfg(feature = "project-storage-ordinary-compat")]
#[test]
fn compatible_v7_local_writer_preserves_predecessor_and_reopens_real_history() {
    use pixh_core::{RunId, RunKey};
    use pixh_store::TeamAction;
    use pixh_team::MemberKind;
    let s = Scratch::new();
    let (scope, rev) = actual_v7(&s);
    let root = s.root();
    let old = fs::read(root.join(BACKUP)).unwrap();
    let migrated = fs::read(root.join(DB)).unwrap();
    let actor = compatible(&s, scope, rev);
    assert_eq!(fs::read(root.join(DB)).unwrap(), migrated);
    assert_eq!(actor.snapshot().unwrap().revision, rev);
    assert!(!actor.team_catalog_setup_state().unwrap().team_enabled);
    assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
    assert!(actor.enable_model_runtime(rev).is_err());
    assert!(actor.provider_snapshot().is_err());
    assert!(actor.enable_team_execution(rev).is_err());
    assert!(actor.select_workspace(rev, None).is_err());
    assert!(actor.preview_project_storage_migration(scope, rev).is_err());
    assert_eq!(fs::read(root.join(DB)).unwrap(), migrated);
    let team = actor.enable_team_catalog(rev).unwrap();
    assert!(team.team_enabled);
    assert_eq!(team.revision, rev);
    let created = actor
        .mutate_team(
            scope,
            rev,
            TeamAction::CreateMember {
                kind: MemberKind::Human,
                name: "Local reviewer".into(),
                role_label: "Review".into(),
            },
        )
        .unwrap();
    let rev = created.receipt.revision;
    assert_eq!(created.snapshot.members.len(), 1);
    let saved = actor
        .append_user_message_body_local(
            rev,
            transcript(scope),
            &"synthetic later body ".repeat(150),
        )
        .unwrap();
    let rev = saved.revision;
    assert!(
        actor
            .record_confirmed_reply_body_local(
                rev,
                transcript(scope),
                saved.request_id,
                "unconfirmed reply"
            )
            .is_err()
    );
    assert!(
        actor
            .append_user_message_body_local(rev - 1, transcript(scope), "stale")
            .is_err()
    );
    let queued = actor
        .queue_local(scope.workspace, scope.epoch, rev)
        .unwrap();
    let key = RunKey {
        workspace: scope.workspace,
        epoch: scope.epoch,
        run: RunId::new(queued.runs[0].id.parse().unwrap()).unwrap(),
    };
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
    let actor = compatible(&s, scope, queued.revision);
    assert!(!actor.team_catalog_setup_state().unwrap().team_enabled);
    assert!(actor.enable_team_catalog(queued.revision).is_err());
    let cancelled = actor.cancel_queued_local(key, queued.revision).unwrap();
    let done = cancelled.revision;
    assert!(actor.enable_team_catalog(done).unwrap().team_enabled);
    assert_eq!(actor.read_team(scope, done).unwrap().members.len(), 1);
    actor.shutdown().unwrap();
    let current = fs::read(root.join(DB)).unwrap();
    assert_ne!(current, migrated);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
    let reader = CatalogActor::open_project_storage_supported(s.profile()).unwrap();
    confirm_readonly(&reader, scope, done, 7, 2);
    reader.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert!(matches!(
        CatalogActor::open(s.profile(), HostCapabilities::default()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    let conn =
        Connection::open_with_flags(root.join(DB), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let forbidden:i64=conn.query_row("SELECT count(*) FROM request_journal WHERE hex(substr(payload,1,1)) IN ('12','13','14','15','16','17','18','19','1A','1B','1C','1D','1E','1F','20','21','22','23','24')",[],|r|r.get(0)).unwrap();
    assert_eq!(forbidden, 0);
}
#[cfg(feature = "project-storage-ordinary-compat")]
#[test]
fn compatible_v7_preview_denial_stale_and_replaced_backup_never_write() {
    let s = Scratch::new();
    let (scope, rev) = actual_v7(&s);
    let root = s.root();
    let current = fs::read(root.join(DB)).unwrap();
    let old = fs::read(root.join(BACKUP)).unwrap();
    assert!(CatalogActor::preview_compatible_v7_open(s.profile(), scope, rev - 1).is_err());
    let p = CatalogActor::preview_compatible_v7_open(s.profile(), scope, rev).unwrap();
    assert_eq!(p.deny().revision, rev);
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
    let stale = CatalogActor::preview_compatible_v7_open(s.profile(), scope, rev)
        .unwrap()
        .approve_by_host();
    fs::rename(root.join(BACKUP), root.join("owned-test-moved-backup")).unwrap();
    save_backup(&root, &old);
    assert!(CatalogActor::open_compatible_v7(stale).is_err());
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
    let journal = root.join(format!("{DB}-journal"));
    fs::write(&journal, b"synthetic retained hot journal").unwrap();
    assert!(CatalogActor::preview_compatible_v7_open(s.profile(), scope, rev).is_err());
    assert_eq!(
        fs::read(&journal).unwrap(),
        b"synthetic retained hot journal"
    );
    fs::remove_file(journal).unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    let actor = compatible(&s, scope, rev);
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
}

#[cfg(feature = "project-storage-ordinary-model")]
#[test]
fn compatible_v7_model_scope_stays_dormant_until_separate_enable_and_preserves_custody() {
    use pixh_store::{ApprovedProviderMetadata, CompatibleV7OpenKind, ProfileMode};
    let s = Scratch::new();
    let (scope, rev) = actual_v7(&s);
    let root = s.root();
    let current = fs::read(root.join(DB)).unwrap();
    let old = fs::read(root.join(BACKUP)).unwrap();
    let preview = CatalogActor::preview_compatible_v7_model_open(s.profile(), scope, rev).unwrap();
    assert_eq!(preview.view().kind, CompatibleV7OpenKind::Model);
    assert_eq!(preview.deny().revision, rev);
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
    let preview = CatalogActor::preview_compatible_v7_model_open(s.profile(), scope, rev).unwrap();
    assert!(HostProfile::open(&s.0).is_err());
    let actor = CatalogActor::open_compatible_v7(preview.approve_by_host()).unwrap();
    assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
    assert!(actor.provider_snapshot().is_err());
    assert!(actor.enable_model_runtime(rev - 1).is_err());
    assert!(actor.enable_team_execution(rev).is_err());
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert!(actor.enable_model_runtime(rev).unwrap().runtime_enabled);
    let provider = actor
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
    assert_eq!(
        actor.provider_snapshot().unwrap().revision,
        provider.catalog_revision
    );
    assert!(actor.enable_team_execution(rev).is_err());
    assert!(actor.preview_project_storage_migration(scope, rev).is_err());
    assert_eq!(actor.snapshot().unwrap().revision, rev);
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
    // Even in the model-compatible session, the exact predecessor remains
    // pinned. Replacing it with the same bytes cannot authorize more writes.
    fs::rename(root.join(BACKUP), root.join("owned-v7-model-moved-backup")).unwrap();
    save_backup(&root, &old);
    assert!(actor.snapshot().is_err());
    assert!(actor.provider_snapshot().is_err());
    assert!(
        actor
            .append_user_message_body_local(rev, transcript(scope), "not committed")
            .is_err()
    );
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), current);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
}

#[cfg(feature = "project-storage-ordinary-team")]
#[test]
fn compatible_v7_team_kind_is_separate_and_all_session_grants_remain_explicit() {
    use pixh_store::CompatibleV7OpenKind;
    let s = Scratch::new();
    let (scope, rev) = actual_v7(&s);
    let root = s.root();
    let preimage = fs::read(root.join(DB)).unwrap();
    let old = fs::read(root.join(BACKUP)).unwrap();
    let preview = CatalogActor::preview_compatible_v7_team_open(s.profile(), scope, rev).unwrap();
    assert_eq!(preview.view().kind, CompatibleV7OpenKind::Team);
    assert_eq!(preview.deny().revision, rev);
    assert_eq!(fs::read(root.join(DB)).unwrap(), preimage);
    let preview = CatalogActor::preview_compatible_v7_team_open(s.profile(), scope, rev).unwrap();
    let actor = CatalogActor::open_compatible_v7(preview.approve_by_host()).unwrap();
    let setup = actor.team_execution_setup_state().unwrap();
    assert!(
        setup.execution_storage
            && !setup.team_enabled
            && !setup.execution_enabled
            && !setup.runtime_enabled
    );
    assert!(actor.enable_team_execution(rev).is_err());
    assert!(actor.provider_snapshot().is_err());
    assert!(actor.prior_team_candidates(scope, rev).unwrap().is_empty());
    actor.enable_team_catalog(rev).unwrap();
    assert!(actor.enable_team_execution(rev - 1).is_err());
    let enabled = actor.enable_team_execution(rev).unwrap();
    assert!(enabled.execution_enabled && !enabled.runtime_enabled);
    assert!(actor.provider_snapshot().is_err());
    actor.enable_model_runtime(rev).unwrap();
    assert!(actor.team_execution_setup_state().unwrap().runtime_enabled);
    assert!(actor.preview_project_storage_migration(scope, rev).is_err());
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), preimage);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
    // The team capability is not persisted as a grant. A subsequent model
    // compatible lease cannot enable team execution even with the feature.
    let model = CatalogActor::preview_compatible_v7_model_open(s.profile(), scope, rev).unwrap();
    let actor = CatalogActor::open_compatible_v7(model.approve_by_host()).unwrap();
    actor.enable_team_catalog(rev).unwrap();
    assert!(actor.enable_team_execution(rev).is_err());
    assert!(
        !actor
            .team_execution_setup_state()
            .unwrap()
            .execution_enabled
    );
    actor.shutdown().unwrap();
    assert_eq!(fs::read(root.join(DB)).unwrap(), preimage);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), old);
}
