//! Private, feature-only native team catalog rehearsal boundary. No WebView,
//! ordinary product profile, provider, runtime worker or review authority.
//! The eventual private native window can route the same narrow commands after
//! local-origin/ACL verification; no ordinary desktop command is added here.
use crate::team_catalog::{Error, TeamCatalogAdapter};
use pixh_core::{WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_store::{CatalogActor, HostCapabilities};
use serde_json::{Value, json};
use std::{ffi::OsStr, fs};

pub struct TeamCatalogRehearsal(CatalogActor);
impl TeamCatalogRehearsal {
    /// Requires trusted custody of a *new* isolated profile. Existing v2/v3/v4
    /// catalog files are refused; this constructor cannot migrate user data.
    /// The trusted caller owns the scratch identity and cleanup.
    pub fn open_fresh(profile: HostProfile) -> Result<Self, Error> {
        let mut entries = fs::read_dir(profile.root()).map_err(|_| Error::Unavailable)?;
        let entry = entries
            .next()
            .ok_or(Error::Refused)?
            .map_err(|_| Error::Unavailable)?;
        if entry.file_name() != OsStr::new("host.lock") || entries.next().is_some() {
            return Err(Error::Refused);
        }
        let actor = CatalogActor::open_with_team_catalog(
            profile,
            HostCapabilities {
                runtime: false,
                teams: true,
            },
        )
        .map_err(|_| Error::Unavailable)?;
        let initial = actor.snapshot().map_err(|_| Error::Unavailable)?;
        if initial.revision != 0
            || !initial.workspaces.is_empty()
            || initial.selected_workspace_id.is_some()
            || !initial.runs.is_empty()
        {
            return Err(Error::Refused);
        }
        let id = WorkspaceId::new(1).expect("fixed private rehearsal scope");
        let epoch = WorkspaceEpoch::new(1).expect("fixed private rehearsal epoch");
        let r = actor
            .create_workspace(0, id, epoch, "Team rehearsal", 6)
            .map_err(|_| Error::OutcomeUnknown)?;
        if r != 1 {
            return Err(Error::OutcomeUnknown);
        }
        let r = actor
            .select_workspace(r, Some(id))
            .map_err(|_| Error::OutcomeUnknown)?;
        if r != 2 {
            return Err(Error::OutcomeUnknown);
        }
        Ok(Self(actor))
    }

    /// Only this private native boundary, not the ordinary workbench snapshot,
    /// exposes the exact three commands. Caller must enforce its local origin
    /// and ACL before invocation. No command accepts paths or a trust flag.
    pub fn invoke(&self, command: &str, payload: Value) -> Result<Value, Error> {
        let adapter = TeamCatalogAdapter::new(&self.0);
        match command {
            "get_team_catalog_capabilities"
                if payload.as_object().is_some_and(|o| o.is_empty()) =>
            {
                let snapshot = self.0.snapshot().map_err(|_| Error::Unavailable)?;
                let selected = snapshot
                    .selected_workspace_id
                    .as_deref()
                    .ok_or(Error::Refused)?;
                let workspace = snapshot
                    .workspaces
                    .iter()
                    .find(|w| w.id == selected)
                    .ok_or(Error::Refused)?;
                // Validate the actual selected scope's team read; capability is
                // never inferred from the bare queue capability.
                let scoped = json!({"workspaceId":selected,"workspaceEpoch":workspace.workspace_epoch,"expectedRevision":snapshot.revision});
                adapter.read(serde_json::from_value(scoped).map_err(|_| Error::Refused)?)?;
                Ok(
                    json!({"schema":1,"workspaceId":selected,"workspaceEpoch":workspace.workspace_epoch,
                    "revision":snapshot.revision,"capabilities":{"teamCatalog":true,"teamExecution":false,"teamReview":false}}),
                )
            }
            "read_team_catalog" => {
                adapter.read(serde_json::from_value(payload).map_err(|_| Error::Refused)?)
            }
            "edit_team_catalog" => {
                adapter.edit(serde_json::from_value(payload).map_err(|_| Error::Refused)?)
            }
            _ => Err(Error::Refused),
        }
    }
    /// Private WebView projection; only exposed commands become capabilities.
    /// Internal actor teams authority is required for catalog edits, but this
    /// binary does NOT admit the ordinary bare queue commands.
    #[cfg(feature = "native-team-webview-smoke")]
    pub(crate) fn snapshot_wire(&self) -> Result<Value, Error> {
        let actual = self.0.snapshot().map_err(|_| Error::Unavailable)?;
        let caps = self.invoke("get_team_catalog_capabilities", json!({}))?;
        if actual.revision != caps["revision"].as_u64().ok_or(Error::Refused)?
            || actual.selected_workspace_id.as_deref() != caps["workspaceId"].as_str()
            || actual.capabilities.runtime
            || !actual.runs.is_empty()
        {
            return Err(Error::Refused);
        }
        let mut wire = serde_json::to_value(actual).map_err(|_| Error::Unavailable)?;
        let capabilities = wire
            .get_mut("capabilities")
            .and_then(Value::as_object_mut)
            .ok_or(Error::Refused)?;
        capabilities.insert("teams".into(), Value::Bool(false));
        if capabilities
            .insert("teamCatalog".into(), Value::Bool(true))
            .is_some()
        {
            return Err(Error::Refused);
        }
        Ok(wire)
    }
    /// Consumes custody before the trusted caller reopens the persisted actor;
    /// no retained clone of this private boundary can use the old actor.
    pub fn shutdown(self) -> Result<(), Error> {
        self.0.shutdown().map_err(|_| Error::OutcomeUnknown)
    }
}
