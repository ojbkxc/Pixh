//! Private native host contract fixture. Exercises real CatalogActor and
//! project filesystem on disposable owned fixtures only. Synthetic trusted
//! picker decisions are not real OS-dialog or ordinary product proof.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[path = "../src/project_host.rs"]
mod project_host;

use pixh_core::{WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_store::{CatalogActor, HostCapabilities, HostSnapshot};
use project_host::{GrantRequest, HostError, PathRequest, ProjectHost, ScopeRequest};
#[cfg(target_os = "linux")]
use project_host::{NativeApprovedSelection, NativePickerResult};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "pixh-project-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn actor(&self) -> CatalogActor {
        let profile = HostProfile::open(&self.0.join("app")).unwrap();
        let actor = CatalogActor::open(
            profile,
            HostCapabilities {
                runtime: false,
                teams: true,
            },
        )
        .unwrap();
        let one = WorkspaceId::new(1).unwrap();
        let two = WorkspaceId::new(2).unwrap();
        actor
            .create_workspace(0, one, WorkspaceEpoch::new(1).unwrap(), "one", 6)
            .unwrap();
        actor.select_workspace(1, Some(one)).unwrap();
        actor
            .create_workspace(2, two, WorkspaceEpoch::new(2).unwrap(), "two", 6)
            .unwrap();
        actor
    }

    #[cfg(target_os = "linux")]
    fn project(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("note.txt"), contents).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Only the unique disposable synthetic fixture created above.
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn read_snapshot(actor: &CatalogActor) -> Result<HostSnapshot, HostError> {
    actor.snapshot().map_err(|_| HostError::Unavailable)
}

fn scope_wire(workspace: &str, epoch: &str, revision: u64) -> Value {
    json!({"workspaceId":workspace,"workspaceEpoch":epoch,"expectedRevision":revision})
}

fn grant_wire(workspace: &str, epoch: &str, revision: u64, id: &str) -> Value {
    let mut value = scope_wire(workspace, epoch, revision);
    value["grantId"] = id.into();
    value
}

fn path_wire(workspace: &str, epoch: &str, revision: u64, id: &str, components: &[&str]) -> Value {
    let mut value = grant_wire(workspace, epoch, revision, id);
    value["components"] = json!(components);
    value
}

fn scope(workspace: &str, epoch: &str, revision: u64) -> ScopeRequest {
    ScopeRequest::decode(&scope_wire(workspace, epoch, revision)).unwrap()
}

#[cfg(target_os = "linux")]
fn path(workspace: &str, epoch: &str, revision: u64, id: &str, components: &[&str]) -> PathRequest {
    PathRequest::decode(&path_wire(workspace, epoch, revision, id, components)).unwrap()
}

#[test]
fn strict_wire_rejects_renderer_authority_raw_paths_and_unbounded_fields() {
    let good = scope_wire("1", "7", 2);
    assert!(ScopeRequest::decode(&good).is_ok());
    for (key, value) in [
        ("rootPath", json!("/not-authorized")),
        ("approved", json!(true)),
        ("directory", json!("C:\\private")),
    ] {
        let mut invalid = good.clone();
        invalid[key] = value;
        assert!(matches!(
            ScopeRequest::decode(&invalid),
            Err(HostError::Refused)
        ));
    }
    assert!(ScopeRequest::decode(&scope_wire("01", "7", 2)).is_err());
    assert!(ScopeRequest::decode(&scope_wire("1", "0", 2)).is_err());
    assert!(ScopeRequest::decode(&scope_wire("1", "7", 9_007_199_254_740_992)).is_err());
    assert!(GrantRequest::decode(&grant_wire("1", "7", 2, "18446744073709551616")).is_err());
    assert!(GrantRequest::decode(&grant_wire("1", "7", 2, "+1")).is_err());
    assert!(PathRequest::decode(&path_wire("1", "7", 2, "1", &["src", "a.txt"])).is_ok());
    let mut invalid = path_wire("1", "7", 2, "1", &[]);
    invalid["components"] = json!(vec!["x"; 17]);
    assert!(PathRequest::decode(&invalid).is_err());
    invalid["components"] = json!(["a".repeat(256)]);
    assert!(PathRequest::decode(&invalid).is_err());
    invalid["components"] = json!([false]);
    assert!(PathRequest::decode(&invalid).is_err());
    invalid["components"] = json!(["src"]);
    invalid["approved"] = json!(true);
    assert!(PathRequest::decode(&invalid).is_err());
    assert!(ProjectHost::new(0).is_err());
    assert!(ProjectHost::new(u64::MAX).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn actual_actor_grant_denial_read_list_revoke_and_reopen_no_durable_mutation() {
    let scratch = Scratch::new();
    let actor = scratch.actor();
    let before = actor.snapshot().unwrap();
    let host = ProjectHost::new(10).unwrap();
    let project = scratch.project("project", "local note");
    assert!(
        host.current(scope("1", "1", 3), || read_snapshot(&actor))
            .unwrap()
            .is_none()
    );
    let denied = host
        .choose(
            scope("1", "1", 3),
            || read_snapshot(&actor),
            |_| Ok(NativePickerResult::Denied),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(denied).unwrap(),
        json!({"status":"denied"})
    );
    assert!(
        host.current(scope("1", "1", 3), || read_snapshot(&actor))
            .unwrap()
            .is_none()
    );
    let chosen = host
        .choose(
            scope("1", "1", 3),
            || read_snapshot(&actor),
            |_| {
                Ok(NativePickerResult::Approved(
                    NativeApprovedSelection::from_confirmed_native_picker(project.clone()),
                ))
            },
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(chosen).unwrap(),
        json!({
            "status":"granted","grantId":"10","workspaceId":"1","workspaceEpoch":"1","revision":3,"displayName":"project"
        })
    );
    let listed = host
        .list(path("1", "1", 3, "10", &[]), || read_snapshot(&actor))
        .unwrap();
    assert_eq!(
        serde_json::to_value(listed).unwrap(),
        json!({
            "grantId":"10","workspaceId":"1","workspaceEpoch":"1","revision":3,
            "entries":[{"name":"note.txt","kind":"file","bytes":10}],"excluded":0
        })
    );
    let read = host
        .read(path("1", "1", 3, "10", &["note.txt"]), || {
            read_snapshot(&actor)
        })
        .unwrap();
    assert_eq!(
        serde_json::to_value(read).unwrap(),
        json!({
            "grantId":"10","workspaceId":"1","workspaceEpoch":"1","revision":3,"bytes":10,"text":"local note"
        })
    );
    let stale = host.revoke(
        GrantRequest::decode(&grant_wire("1", "1", 2, "10")).unwrap(),
        || read_snapshot(&actor),
    );
    assert!(matches!(stale, Err(HostError::ScopeChanged)));
    let revoked = host
        .revoke(
            GrantRequest::decode(&grant_wire("1", "1", 3, "10")).unwrap(),
            || read_snapshot(&actor),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(revoked).unwrap(),
        json!({
            "status":"revoked","grantId":"10","workspaceId":"1","workspaceEpoch":"1","revision":3
        })
    );
    assert!(
        host.current(scope("1", "1", 3), || read_snapshot(&actor))
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        host.read(path("1", "1", 3, "10", &["note.txt"]), || read_snapshot(
            &actor
        )),
        Err(HostError::Refused)
    ));
    let again = host
        .choose(
            scope("1", "1", 3),
            || read_snapshot(&actor),
            |_| {
                Ok(NativePickerResult::Approved(
                    NativeApprovedSelection::from_confirmed_native_picker(project),
                ))
            },
        )
        .unwrap();
    assert_eq!(serde_json::to_value(again).unwrap()["grantId"], "11");
    assert_eq!(actor.snapshot().unwrap(), before);
    host.shutdown().unwrap();
    assert!(matches!(
        host.current(scope("1", "1", 3), || panic!(
            "closed host must not read actor"
        )),
        Err(HostError::Unavailable)
    ));
    actor.shutdown().unwrap();
    let reopened_actor = CatalogActor::open(
        HostProfile::open(&scratch.0.join("app")).unwrap(),
        HostCapabilities {
            runtime: false,
            teams: true,
        },
    )
    .unwrap();
    let reopened_host = ProjectHost::new(50).unwrap();
    assert!(
        reopened_host
            .current(scope("1", "1", 3), || read_snapshot(&reopened_actor))
            .unwrap()
            .is_none()
    );
    assert_eq!(reopened_actor.snapshot().unwrap(), before);
    reopened_host.shutdown().unwrap();
    reopened_actor.shutdown().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn actual_actor_stale_picker_does_not_replace_previous_grant_and_scope_isolation() {
    let scratch = Scratch::new();
    let actor = scratch.actor();
    let host = ProjectHost::new(20).unwrap();
    let first = scratch.project("first", "first only");
    let second = scratch.project("second", "second only");
    host.choose(
        scope("1", "1", 3),
        || read_snapshot(&actor),
        |_| {
            Ok(NativePickerResult::Approved(
                NativeApprovedSelection::from_confirmed_native_picker(first),
            ))
        },
    )
    .unwrap();
    let stale = host.choose(
        scope("1", "1", 3),
        || read_snapshot(&actor),
        |_| {
            actor
                .select_workspace(3, Some(WorkspaceId::new(2).unwrap()))
                .unwrap();
            Ok(NativePickerResult::Approved(
                NativeApprovedSelection::from_confirmed_native_picker(second.clone()),
            ))
        },
    );
    assert!(matches!(stale, Err(HostError::ScopeChanged)));
    assert!(
        host.current(scope("2", "2", 4), || read_snapshot(&actor))
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        host.read(path("2", "2", 4, "20", &["note.txt"]), || read_snapshot(
            &actor
        )),
        Err(HostError::Refused)
    ));
    actor
        .select_workspace(4, Some(WorkspaceId::new(1).unwrap()))
        .unwrap();
    let read = host
        .read(path("1", "1", 5, "20", &["note.txt"]), || {
            read_snapshot(&actor)
        })
        .unwrap();
    assert_eq!(serde_json::to_value(read).unwrap()["text"], "first only");
    // Scope/revision changes after the picker and filesystem open, but before
    // committing the replacement ephemeral grant. No positive new grant.
    let mut calls = 0;
    let stale_after_open = host.choose(
        scope("1", "1", 5),
        || {
            calls += 1;
            if calls == 3 {
                actor
                    .select_workspace(5, Some(WorkspaceId::new(2).unwrap()))
                    .unwrap();
            }
            read_snapshot(&actor)
        },
        |_| {
            Ok(NativePickerResult::Approved(
                NativeApprovedSelection::from_confirmed_native_picker(second),
            ))
        },
    );
    assert!(matches!(stale_after_open, Err(HostError::ScopeChanged)));
    actor
        .select_workspace(6, Some(WorkspaceId::new(1).unwrap()))
        .unwrap();
    let still = host
        .current(scope("1", "1", 7), || read_snapshot(&actor))
        .unwrap()
        .unwrap();
    assert_eq!(serde_json::to_value(still).unwrap()["grantId"], "20");
    host.shutdown().unwrap();
    actor.shutdown().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn actual_actor_drift_after_read_discards_text_and_busy_picker_does_not_queue() {
    let scratch = Scratch::new();
    let actor = scratch.actor();
    let host = ProjectHost::new(30).unwrap();
    let selected = scratch.project("project", "private fixture text");
    host.choose(
        scope("1", "1", 3),
        || read_snapshot(&actor),
        |_| {
            assert!(matches!(
                host.current(scope("1", "1", 3), || panic!("busy did not read actor")),
                Err(HostError::Busy)
            ));
            Ok(NativePickerResult::Approved(
                NativeApprovedSelection::from_confirmed_native_picker(selected),
            ))
        },
    )
    .unwrap();
    let mut calls = 0;
    let stale = host.read(path("1", "1", 3, "30", &["note.txt"]), || {
        calls += 1;
        if calls == 2 {
            actor
                .create_workspace(
                    3,
                    WorkspaceId::new(3).unwrap(),
                    WorkspaceEpoch::new(3).unwrap(),
                    "three",
                    6,
                )
                .unwrap();
        }
        read_snapshot(&actor)
    });
    assert!(matches!(stale, Err(HostError::ScopeChanged)));
    assert_eq!(calls, 2);
    let fresh = host
        .read(path("1", "1", 4, "30", &["note.txt"]), || {
            read_snapshot(&actor)
        })
        .unwrap();
    assert_eq!(
        serde_json::to_value(fresh).unwrap()["text"],
        "private fixture text"
    );
    // A denied or missing exact revocation readback is never a fake receipt.
    let mut calls = 0;
    let unknown = host.revoke(
        GrantRequest::decode(&grant_wire("1", "1", 4, "30")).unwrap(),
        || {
            calls += 1;
            if calls == 3 {
                return Err(HostError::Unavailable);
            }
            read_snapshot(&actor)
        },
    );
    assert!(matches!(unknown, Err(HostError::Unavailable)));
    assert!(
        host.current(scope("1", "1", 4), || read_snapshot(&actor))
            .unwrap()
            .is_none()
    );
    host.shutdown().unwrap();
    actor.shutdown().unwrap();
}

#[cfg(not(target_os = "linux"))]
#[test]
fn unsupported_native_platform_never_asks_picker_or_grants() {
    let scratch = Scratch::new();
    let actor = scratch.actor();
    let host = ProjectHost::new(10).unwrap();
    let result = host.choose(
        scope("1", "1", 3),
        || read_snapshot(&actor),
        |_| panic!("unsupported backend must not show chooser"),
    );
    assert!(matches!(result, Err(HostError::UnsupportedPlatform)));
    host.shutdown().unwrap();
    actor.shutdown().unwrap();
}
