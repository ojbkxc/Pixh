//! Fixed synthetic sequence for the private team WebView proof. The renderer
//! cannot admit arbitrary content, profile paths, execution, or review.
use crate::team_catalog::{Error, TeamCatalogAdapter};
use crate::team_catalog_rehearsal::TeamCatalogRehearsal;
use pixh_host::HostProfile;
use pixh_store::{CatalogActor, HostCapabilities};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) const FINAL_REVISION: u64 = 9;
pub(crate) fn scope(rev: u64) -> Value {
    json!({"workspaceId":"1","workspaceEpoch":"1","expectedRevision":rev})
}
fn expected_edit(rev: u64) -> Option<Value> {
    Some(match rev {
        2 => {
            json!({"type":"create-member","kind":"agent-seat","name":"Fixture dev","roleLabel":"Planned"})
        }
        3 => {
            json!({"type":"edit-member","memberId":"3","expectedConfigRevision":3,"name":"Fixture dev","roleLabel":"Plan revised"})
        }
        4 => {
            json!({"type":"create-task","kind":"planned-execution","title":"Fixture build","description":"Fixed catalog task","dependencies":[]})
        }
        5 => json!({"type":"assign","taskId":"5","expectedAssignmentRevision":5,"memberId":"3"}),
        6 => {
            json!({"type":"create-task","kind":"human-manual","title":"Fixture review","description":"","dependencies":["5"]})
        }
        7 => {
            json!({"type":"set-dependencies","taskId":"7","expectedDependencyRevision":7,"dependencies":[]})
        }
        8 => {
            json!({"type":"edit-task","taskId":"7","expectedTaskRevision":8,"title":"Fixture final","description":""})
        }
        _ => return None,
    })
}
fn final_catalog() -> Value {
    json!({
        "workspaceId":"1","workspaceEpoch":"1","revision":9,
        "members":[{"id":"3","kind":"agent-seat","name":"Fixture dev","roleLabel":"Plan revised","configRevision":4}],
        "tasks":[
            {"id":"5","kind":"planned-execution","title":"Fixture build","description":"Fixed catalog task","assignee":"3","assignmentRevision":6,"dependencies":[],"dependencyRevision":5,"modifiedRevision":6,"manualCompletedRevision":null,"status":"execution-prerequisites-met","blockedBy":[]},
            {"id":"7","kind":"human-manual","title":"Fixture final","description":"","assignee":null,"assignmentRevision":7,"dependencies":[],"dependencyRevision":8,"modifiedRevision":9,"manualCompletedRevision":null,"status":"unassigned","blockedBy":[]}
        ]
    })
}
pub(crate) struct Fixture {
    host: TeamCatalogRehearsal,
    next_revision: u64,
    // Confirm each mutation through the same read command consumed by UI.
    last_read: u64,
    writes: u64,
}
impl Fixture {
    pub(crate) fn open(app: &Path) -> Result<Self, Error> {
        let profile = HostProfile::open(app).map_err(|_| Error::Unavailable)?;
        Ok(Self {
            host: TeamCatalogRehearsal::open_fresh(profile)?,
            next_revision: 2,
            last_read: 0,
            writes: 0,
        })
    }
    pub(crate) fn snapshot(&self) -> Result<Value, Error> {
        self.host.snapshot_wire()
    }
    pub(crate) fn invoke(&mut self, command: &str, payload: Value) -> Result<Value, Error> {
        match command {
            "get_team_catalog_capabilities" => self.host.invoke(command, payload),
            "read_team_catalog" => {
                if payload != scope(self.next_revision) {
                    return Err(Error::Refused);
                }
                let view = self.host.invoke(command, payload)?;
                if view["revision"].as_u64() != Some(self.next_revision) {
                    return Err(Error::Refused);
                }
                self.last_read = self.next_revision;
                Ok(view)
            }
            "edit_team_catalog" => {
                let expected = expected_edit(self.next_revision).ok_or(Error::Refused)?;
                if self.last_read != self.next_revision
                    || payload != json!({"scope":scope(self.next_revision),"edit":expected})
                {
                    return Err(Error::Refused);
                }
                let receipt = self.host.invoke(command, payload)?;
                let rev = self.next_revision + 1;
                if receipt["disposition"] != "committed"
                    || receipt["snapshot"]["revision"].as_u64() != Some(rev)
                {
                    return Err(Error::OutcomeUnknown);
                }
                self.next_revision = rev;
                self.writes += 1;
                Ok(receipt)
            }
            _ => Err(Error::Refused),
        }
    }
    pub(crate) fn verify(&self) -> Result<(), Error> {
        let wire = self.snapshot()?;
        if self.next_revision != FINAL_REVISION
            || self.last_read != FINAL_REVISION
            || self.writes != 7
            || wire["revision"] != FINAL_REVISION
            || wire["selectedWorkspaceId"] != "1"
            || wire["capabilities"] != json!({"runtime":false,"teams":false,"teamCatalog":true})
            || wire["runs"] != json!([])
            || wire["workspaces"]
                != json!([{"id":"1","workspaceEpoch":"1","title":"Team rehearsal"}])
            || self
                .host
                .invoke("read_team_catalog", scope(FINAL_REVISION))?
                != final_catalog()
        {
            return Err(Error::Refused);
        }
        Ok(())
    }
    pub(crate) fn shutdown(self) -> Result<(), Error> {
        self.host.shutdown()
    }
}
pub(crate) fn verify_reopen(app: &Path) -> Result<(), Error> {
    let actor = CatalogActor::open_with_team_catalog(
        HostProfile::open(app).map_err(|_| Error::Unavailable)?,
        HostCapabilities::default(),
    )
    .map_err(|_| Error::Unavailable)?;
    let actual = actor.snapshot().map_err(|_| Error::Unavailable)?;
    let view = TeamCatalogAdapter::new(&actor)
        .read(serde_json::from_value(scope(FINAL_REVISION)).map_err(|_| Error::Refused)?)?;
    let exact = actual.revision == FINAL_REVISION
        && actual.selected_workspace_id.as_deref() == Some("1")
        && actual.runs.is_empty()
        && !actual.capabilities.runtime
        && view == final_catalog();
    actor.shutdown().map_err(|_| Error::OutcomeUnknown)?;
    if !exact {
        return Err(Error::Refused);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::rehearsal_custody::Scratch;
    #[test]
    fn exact_fixed_command_sequence_real_actor_and_reopen() {
        let scratch = Scratch::new().unwrap();
        let app = scratch.root().join("application");
        let mut fixture = Fixture::open(&app).unwrap();
        assert_eq!(
            fixture.snapshot().unwrap()["capabilities"],
            json!({"runtime":false,"teams":false,"teamCatalog":true})
        );
        assert_eq!(
            fixture.invoke(
                "edit_team_catalog",
                json!({"scope":scope(2),"edit":expected_edit(2).unwrap()})
            ),
            Err(Error::Refused)
        );
        for rev in 2..FINAL_REVISION {
            fixture
                .invoke("get_team_catalog_capabilities", json!({}))
                .unwrap();
            fixture.invoke("read_team_catalog", scope(rev)).unwrap();
            assert_eq!(fixture.invoke("edit_team_catalog",json!({"scope":scope(rev),"edit":{"type":"create-member","kind":"human","name":"Unexpected","roleLabel":"Input"}})),Err(Error::Refused));
            let payload = json!({"scope":scope(rev),"edit":expected_edit(rev).unwrap()});
            let receipt = fixture
                .invoke("edit_team_catalog", payload.clone())
                .unwrap();
            assert_eq!(receipt["snapshot"]["revision"], rev + 1);
            assert_eq!(
                fixture.invoke("edit_team_catalog", payload),
                Err(Error::Refused)
            );
        }
        assert!(fixture.verify().is_err());
        fixture
            .invoke("read_team_catalog", scope(FINAL_REVISION))
            .unwrap();
        fixture.verify().unwrap();
        fixture.shutdown().unwrap();
        verify_reopen(&app).unwrap();
        scratch.finish(|_| {}, |_| {}).unwrap()
    }
}
