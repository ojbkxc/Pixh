//! This target is admitted only by native-team-catalog-smoke. It is a pure
//! native command + SQLite test, not a Tauri/WebView or installer proof.
#[path = "../src/team_catalog.rs"]
mod team_catalog;
#[path = "../src/team_catalog_rehearsal.rs"]
mod team_catalog_rehearsal;

use pixh_host::HostProfile;
use pixh_store::{CatalogActor, HostCapabilities};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use team_catalog::{Error, TeamCatalogAdapter};
use team_catalog_rehearsal::TeamCatalogRehearsal;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "pixh-team-native-test-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut b = builder;
            b.mode(0o700);
            b
        };
        builder.create(&dir).unwrap();
        Self(dir)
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
fn scope(r: u64) -> Value {
    json!({"workspaceId":"1","workspaceEpoch":"1","expectedRevision":r})
}
fn edit(r: u64, op: Value) -> Value {
    json!({"scope":scope(r),"edit":op})
}

#[test]
fn private_native_calls_persist_and_never_launch_or_review() {
    let scratch = Scratch::new();
    let host = TeamCatalogRehearsal::open_fresh(scratch.profile()).unwrap();
    assert!(HostProfile::open(&scratch.0.join("profile")).is_err());
    let caps = host
        .invoke("get_team_catalog_capabilities", json!({}))
        .unwrap();
    assert_eq!(
        caps,
        json!({"schema":1,"workspaceId":"1","workspaceEpoch":"1","revision":2,
        "capabilities":{"teamCatalog":true,"teamExecution":false,"teamReview":false}})
    );
    assert_eq!(
        host.invoke("read_team_catalog", scope(2)).unwrap()["members"],
        json!([])
    );
    let member=host.invoke("edit_team_catalog",edit(2,json!({"type":"create-member","kind":"agent-seat","name":"Builder","roleLabel":"Planned"}))).unwrap();
    assert_eq!(member["disposition"], "committed");
    assert_eq!(member["snapshot"]["members"][0]["id"], "3");
    let task=host.invoke("edit_team_catalog",edit(3,json!({"type":"create-task","kind":"planned-execution","title":"Prepare","description":"No execution","dependencies":[]}))).unwrap();
    assert_eq!(task["snapshot"]["tasks"][0]["id"], "4");
    let change = host
        .invoke(
            "edit_team_catalog",
            edit(
                4,
                json!({"type":"assign","taskId":"4","expectedAssignmentRevision":4,"memberId":"3"}),
            ),
        )
        .unwrap();
    assert_eq!(
        change["snapshot"]["tasks"][0]["status"],
        "execution-prerequisites-met"
    );
    let latest = host.invoke("read_team_catalog", scope(5)).unwrap();
    assert_eq!(latest, change["snapshot"]);
    assert_eq!(
        host.invoke(
            "edit_team_catalog",
            edit(
                4,
                json!({"type":"assign","taskId":"4","expectedAssignmentRevision":4,"memberId":null})
            )
        ),
        Err(Error::Refused)
    );
    for command in [
        "queue_run",
        "send_model_message",
        "request_cancel",
        "review_result",
        "get_snapshot",
        "open_profile",
    ] {
        assert_eq!(host.invoke(command, json!({})), Err(Error::Refused));
    }
    assert_eq!(
        host.invoke(
            "edit_team_catalog",
            edit(
                5,
                json!({"type":"complete-human-task","taskId":"4","expectedTaskRevision":5})
            )
        ),
        Err(Error::Refused)
    );
    host.shutdown().unwrap();
    // The rehearsal constructor cannot ever adopt or promote a preexisting profile.
    assert!(matches!(
        TeamCatalogRehearsal::open_fresh(scratch.profile()),
        Err(Error::Refused)
    ));
    let actor =
        CatalogActor::open_with_team_catalog(scratch.profile(), HostCapabilities::default())
            .unwrap();
    let adapter = TeamCatalogAdapter::new(&actor);
    assert_eq!(
        adapter
            .read(serde_json::from_value(scope(5)).unwrap())
            .unwrap(),
        latest
    );
    assert!(actor.snapshot().unwrap().runs.is_empty());
    actor.shutdown().unwrap();
}
#[test]
fn private_boundary_never_adopts_v2_or_v3_profiles() {
    for body in [false, true] {
        let scratch = Scratch::new();
        let profile = scratch.profile();
        let actor = if body {
            CatalogActor::open_with_body_storage(profile, HostCapabilities::default())
        } else {
            CatalogActor::open(profile, HostCapabilities::default())
        }
        .unwrap();
        actor.shutdown().unwrap();
        assert!(matches!(
            TeamCatalogRehearsal::open_fresh(scratch.profile()),
            Err(Error::Refused)
        ));
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(actor.snapshot().unwrap().revision, 0);
        assert!(matches!(
            TeamCatalogAdapter::new(&actor).read(serde_json::from_value(scope(0)).unwrap()),
            Err(Error::Unavailable)
        ));
        actor.shutdown().unwrap();
    }
}
