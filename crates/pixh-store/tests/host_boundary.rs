use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use pixh_core::{Command, Intent, ResultId, ReviewId, RunId, RunKey, WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_store::{HostCapabilities, HostError, HostService};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pixh-boundary-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let builder = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut b = fs::DirBuilder::new();
                b.mode(0o700);
                b
            }
            #[cfg(not(unix))]
            {
                fs::DirBuilder::new()
            }
        };
        builder.create(&path).unwrap();
        Self(path)
    }

    fn app_root(&self) -> PathBuf {
        self.0.join("app")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn key(ws: u64, epoch: u64, run: u64) -> RunKey {
    RunKey {
        workspace: WorkspaceId::new(ws).unwrap(),
        epoch: WorkspaceEpoch::new(epoch).unwrap(),
        run: RunId::new(run).unwrap(),
    }
}

#[test]
fn durable_roundtrip_replays_exact_snapshot_without_reemitting_intents() {
    let s = Scratch::new();
    let root = s.app_root();
    let profile = HostProfile::open(&root).unwrap();
    let (mut svc, auth) = HostService::open(profile, HostCapabilities::default()).unwrap();

    let ws_id = WorkspaceId::new(1).unwrap();
    let epoch = WorkspaceEpoch::new(7).unwrap();
    let r1 = svc
        .create_workspace(&auth, 0, ws_id, epoch, "Research \"A\" \\ line\n1", 2)
        .unwrap();
    assert_eq!(r1, 1);

    let r2 = svc.select_workspace(&auth, r1, Some(ws_id)).unwrap();
    assert_eq!(r2, 2);

    let k1 = key(1, 7, 10);
    let t = svc.apply_command(&auth, r2, Command::Queue(k1)).unwrap();
    assert!(t.changed);
    assert_eq!(t.intent, None);

    let t = svc
        .apply_command(&auth, t.revision, Command::ArmDispatch(k1))
        .unwrap();
    let Some(Intent::Launch { fence, .. }) = t.intent else {
        panic!("expected launch intent");
    };

    // Idempotent no-op retry does not advance journal revision.
    let retry = svc
        .apply_command(&auth, t.revision, Command::ArmDispatch(k1))
        .unwrap();
    assert!(!retry.changed);
    assert_eq!(retry.revision, t.revision);
    assert_eq!(retry.intent, None);

    let t = svc
        .apply_command(
            &auth,
            t.revision,
            Command::ConfirmStarted { key: k1, fence },
        )
        .unwrap();
    let t = svc
        .request_cancel(&auth, ws_id, epoch, k1.run, t.revision)
        .unwrap();
    assert_eq!(t.intent, Some(Intent::Stop { key: k1, fence }));

    let t = svc
        .apply_command(&auth, t.revision, Command::ConfirmExit { key: k1, fence })
        .unwrap();
    let result_id = ResultId::new(55).unwrap();
    let t = svc
        .apply_command(
            &auth,
            t.revision,
            Command::RecordResult {
                key: k1,
                fence,
                result: result_id,
            },
        )
        .unwrap();
    let t = svc
        .apply_command(
            &auth,
            t.revision,
            Command::ReviewResult {
                key: k1,
                result: result_id,
                reviewer: ReviewId::new(9).unwrap(),
                accept: true,
            },
        )
        .unwrap();

    // Add a second run left in dispatch-uncertain for phase projection coverage.
    let k2 = key(1, 7, 11);
    let t = svc
        .apply_command(&auth, t.revision, Command::Queue(k2))
        .unwrap();
    let t = svc
        .apply_command(&auth, t.revision, Command::ArmDispatch(k2))
        .unwrap();
    assert!(matches!(t.intent, Some(Intent::Launch { .. })));

    let before = svc.snapshot(&auth).unwrap();
    let before_json = before.to_json();
    let profile = svc.into_profile();
    drop(profile);

    // Reopen in a fresh HostService and confirm exact byte-for-byte snapshot parity.
    let reopened_profile = HostProfile::open(&root).unwrap();
    let (reopened_svc, reopened_auth) =
        HostService::open(reopened_profile, HostCapabilities::default()).unwrap();
    let after = reopened_svc.snapshot(&reopened_auth).unwrap();
    assert_eq!(after, before);
    assert_eq!(after.to_json(), before_json);
    assert_eq!(after.revision, t.revision);
    assert_eq!(after.runs.len(), 2);
    assert_eq!(after.runs[0].phase, "closed");
    assert_eq!(after.runs[0].result_state, "accepted");
    assert_eq!(after.runs[1].phase, "dispatch-uncertain");
    assert_eq!(after.runs[1].result_state, "none");
}

#[test]
fn rejects_revoked_and_foreign_authority_without_mutating_state() {
    let s1 = Scratch::new();
    let s2 = Scratch::new();
    let (mut svc1, mut auth1) = HostService::open(
        HostProfile::open(&s1.app_root()).unwrap(),
        HostCapabilities::default(),
    )
    .unwrap();
    let (_svc2, auth2) = HostService::open(
        HostProfile::open(&s2.app_root()).unwrap(),
        HostCapabilities::default(),
    )
    .unwrap();

    // Foreign authority rejected.
    assert!(matches!(
        svc1.snapshot(&auth2),
        Err(HostError::Unauthorized)
    ));
    assert!(matches!(
        svc1.create_workspace(
            &auth2,
            0,
            WorkspaceId::new(1).unwrap(),
            WorkspaceEpoch::new(1).unwrap(),
            "Foreign",
            1
        ),
        Err(HostError::Unauthorized)
    ));
    assert_eq!(svc1.snapshot(&auth1).unwrap().revision, 0);

    // Revoked authority rejected.
    auth1.revoke();
    assert!(auth1.is_revoked());
    assert!(matches!(
        svc1.snapshot(&auth1),
        Err(HostError::Unauthorized)
    ));
    assert!(matches!(
        svc1.create_workspace(
            &auth1,
            0,
            WorkspaceId::new(1).unwrap(),
            WorkspaceEpoch::new(1).unwrap(),
            "Revoked",
            1
        ),
        Err(HostError::Unauthorized)
    ));
}

#[test]
fn rejects_stale_revision_and_disabled_teams_capability() {
    let s = Scratch::new();
    let (mut svc, auth) = HostService::open(
        HostProfile::open(&s.app_root()).unwrap(),
        HostCapabilities {
            runtime: false,
            teams: false,
        },
    )
    .unwrap();
    let ws = WorkspaceId::new(1).unwrap();
    let epoch = WorkspaceEpoch::new(1).unwrap();
    let r1 = svc
        .create_workspace(&auth, 0, ws, epoch, "Desk", 1)
        .unwrap();

    assert!(matches!(
        svc.select_workspace(&auth, 0, Some(ws)),
        Err(HostError::RevisionConflict)
    ));
    let k1 = key(1, 1, 1);
    let t = svc.apply_command(&auth, r1, Command::Queue(k1)).unwrap();
    assert!(matches!(
        svc.request_cancel(&auth, ws, epoch, k1.run, t.revision),
        Err(HostError::CapabilitiesDisabled)
    ));
    assert_eq!(svc.snapshot(&auth).unwrap().revision, t.revision);
}

#[test]
fn refuses_legacy_journal_without_reading_replacing_or_discarding_it() {
    let s = Scratch::new();
    let root = s.app_root();
    let profile = HostProfile::open(&root).unwrap();
    let legacy = profile.root().join("journal-v1.log");
    let pending = profile.root().join("journal-v1.log.next");
    let newdb = profile.root().join("catalog-v2.sqlite3");
    fs::write(&legacy, b"legacy fixture").unwrap();
    fs::write(&pending, b"uncommitted fixture").unwrap();
    assert!(matches!(
        HostService::open(profile, HostCapabilities::default()),
        Err(HostError::MigrationRequired)
    ));
    assert_eq!(fs::read(&legacy).unwrap(), b"legacy fixture");
    assert_eq!(fs::read(&pending).unwrap(), b"uncommitted fixture");
    assert!(!newdb.exists());
}

#[test]
fn json_projection_escapes_special_characters_and_formats_all_states() {
    let s = Scratch::new();
    let (mut svc, auth) = HostService::open(
        HostProfile::open(&s.app_root()).unwrap(),
        HostCapabilities::default(),
    )
    .unwrap();
    let ws = WorkspaceId::new(2).unwrap();
    let epoch = WorkspaceEpoch::new(3).unwrap();
    let r = svc
        .create_workspace(&auth, 0, ws, epoch, "A \"B\" \\ C\nD\tE", 4)
        .unwrap();
    let k_q = key(2, 3, 1);
    let r = svc
        .apply_command(&auth, r, Command::Queue(k_q))
        .unwrap()
        .revision;
    let k_r = key(2, 3, 2);
    let t = svc.apply_command(&auth, r, Command::Queue(k_r)).unwrap();
    let t = svc
        .apply_command(&auth, t.revision, Command::ArmDispatch(k_r))
        .unwrap();
    let Some(Intent::Launch { fence, .. }) = t.intent else {
        panic!("missing fence");
    };
    let t = svc
        .apply_command(
            &auth,
            t.revision,
            Command::ConfirmStarted { key: k_r, fence },
        )
        .unwrap();
    let t = svc
        .apply_command(
            &auth,
            t.revision,
            Command::RecordResult {
                key: k_r,
                fence,
                result: ResultId::new(7).unwrap(),
            },
        )
        .unwrap();
    let k_s = key(2, 3, 3);
    let t = svc
        .apply_command(&auth, t.revision, Command::Queue(k_s))
        .unwrap();
    let t = svc
        .apply_command(&auth, t.revision, Command::ArmDispatch(k_s))
        .unwrap();
    let Some(Intent::Launch { fence: f2, .. }) = t.intent else {
        panic!("missing fence");
    };
    let t = svc
        .apply_command(
            &auth,
            t.revision,
            Command::ConfirmStarted {
                key: k_s,
                fence: f2,
            },
        )
        .unwrap();
    let _t = svc
        .request_cancel(&auth, ws, epoch, k_s.run, t.revision)
        .unwrap();

    let json = svc.snapshot(&auth).unwrap().to_json();
    assert!(json.contains("\"schema\":1"));
    assert!(json.contains("\"title\":\"A \\\"B\\\" \\\\ C\\nD\\tE\""));
    assert!(
        json.contains("\"phase\":\"queued\",\"cancelRequested\":false,\"resultState\":\"none\"")
    );
    assert!(json.contains(
        "\"phase\":\"running\",\"cancelRequested\":false,\"resultState\":\"unreviewed\""
    ));
    assert!(
        json.contains("\"phase\":\"stopping\",\"cancelRequested\":true,\"resultState\":\"none\"")
    );
    assert!(json.contains("\"selectedWorkspaceId\":null"));
    assert!(json.contains("\"capabilities\":{\"runtime\":false,\"teams\":true}"));
}

#[cfg(feature = "project-tool-product")]
#[test]
fn inactive_project_schema_is_refused_by_ordinary_non_test_library() {
    use pixh_store::CatalogActor;
    let scratch = Scratch::new();
    let root = scratch.app_root();
    let profile = HostProfile::open(&root).unwrap();
    let db = profile.root().join("catalog-v2.sqlite3");
    let actor = CatalogActor::open_with_body_storage(profile, HostCapabilities::default()).unwrap();
    actor.shutdown().unwrap();
    // v3 and the proposed v7 have identical SQL tables. Alter only a
    // disposable fixture's codec marker; ordinary feature-on opening must
    // still refuse, before mutating any profile bytes or creating a backup.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.pragma_update(None, "user_version", 7).unwrap();
    drop(conn);
    let bytes = fs::read(&db).unwrap();
    assert!(matches!(
        CatalogActor::open(
            HostProfile::open(&root).unwrap(),
            HostCapabilities::default()
        ),
        Err(HostError::UnsupportedSchema)
    ));
    assert_eq!(fs::read(&db).unwrap(), bytes);
}
