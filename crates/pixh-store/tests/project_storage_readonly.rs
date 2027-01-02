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
