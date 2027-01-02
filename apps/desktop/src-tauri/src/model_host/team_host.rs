//! Optional ordinary-product team commands. Reuse the single ModelHost
//! session lock and leased CatalogActor; no independent writer or worker.
use super::{ModelHost, model_host, parse, safe_revision};
use crate::{
    host::NativeHost,
    native_consent::ConsentText,
    team_catalog::{Error as TeamError, TeamCatalogAdapter, TeamEditRequest, TeamScopeRequest},
};
use pixh_store::{CatalogActor, StoreError, TeamCatalogSetupState};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{State, WebviewWindow, ipc::Request};

const REFUSED: &str = "native team request refused";
const UNAVAILABLE: &str = "native team catalog unavailable";
const UNKNOWN: &str = "native team outcome unknown; refresh or reopen";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EnableTeam {
    expected_revision: u64,
}

fn team_error(error: TeamError) -> &'static str {
    match error {
        TeamError::Refused => REFUSED,
        TeamError::Unavailable => UNAVAILABLE,
        TeamError::OutcomeUnknown => UNKNOWN,
    }
}

fn setup_wire(state: TeamCatalogSetupState, runtime: bool) -> Value {
    json!({
        "revision":state.revision,
        "bodyStorage":state.body_storage,
        "teamStorage":state.team_storage,
        "teamEnabled":state.team_enabled,
        "runtimeEnabled":runtime,
    })
}

fn setup(actor: &CatalogActor) -> Result<(TeamCatalogSetupState, bool), &'static str> {
    let team = actor.team_catalog_setup_state().map_err(|_| UNAVAILABLE)?;
    let runtime = actor.model_runtime_setup_state().map_err(|_| UNAVAILABLE)?;
    // Both views are only facts from the same actor. A concurrent catalog
    // change must not be represented as a coherent snapshot.
    if team.revision != runtime.revision || team.body_storage != runtime.body_storage {
        return Err(UNAVAILABLE);
    }
    safe_revision(team.revision)?;
    Ok((team, runtime.runtime_enabled))
}

impl ModelHost {
    /// Used by the existing ordinary snapshot adapter to advertise actual
    /// local team authority. A schema version alone grants nothing.
    pub(crate) fn team_capability_at(&self, expected: u64) -> Result<bool, &'static str> {
        self.with_catalog(|actor| {
            let state = actor.team_catalog_setup_state().map_err(|_| UNAVAILABLE)?;
            if state.revision != expected {
                return Err(UNAVAILABLE);
            }
            Ok(state.team_enabled && state.team_storage)
        })
    }

    pub(super) fn team_setup(&self) -> Result<Value, &'static str> {
        self.with_catalog(|actor| {
            let (state, runtime) = setup(actor)?;
            Ok(setup_wire(state, runtime))
        })
    }

    pub(super) fn enable_team_with_decision(
        &self,
        expected: u64,
        decide: impl FnOnce(ConsentText) -> Result<bool, &'static str>,
    ) -> Result<Value, &'static str> {
        safe_revision(expected)?;
        // The model and team setup modal share this exact session lock.
        // No simultaneous provider configuration, dispatch or recovery prompt.
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() || session.worker.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let (before, runtime) = setup(actor)?;
        let snapshot = actor.snapshot().map_err(|_| UNAVAILABLE)?;
        if before.revision != expected
            || snapshot.revision != expected
            || before.team_enabled
            || runtime
            || snapshot.capabilities.runtime
            || snapshot.runs.iter().any(|run| run.phase != "closed")
        {
            return Err(REFUSED);
        }
        if !decide(ConsentText::enable_team(
            before.body_storage,
            before.team_storage,
            expected,
        ))? {
            if setup(actor)? != (before, false) {
                return Err(REFUSED);
            }
            return Ok(json!({
                "status":"denied",
                "revision":before.revision,
                "bodyStorage":before.body_storage,
                "teamStorage":before.team_storage,
                "teamEnabled":false,
            }));
        }
        // Recheck actual actor facts after the OS decision. An unrelated
        // queue/workspace mutation may have changed the global CAS meanwhile.
        let (current, runtime) = setup(actor)?;
        let snapshot = actor.snapshot().map_err(|_| UNAVAILABLE)?;
        if current != before
            || runtime
            || snapshot.revision != expected
            || snapshot.capabilities.runtime
            || snapshot.runs.iter().any(|run| run.phase != "closed")
        {
            return Err(REFUSED);
        }
        self.require_open()?;
        let after = match actor.enable_team_catalog(expected) {
            Ok(state) => state,
            Err(
                StoreError::RevisionConflict
                | StoreError::CapabilitiesDisabled
                | StoreError::InvalidInput
                | StoreError::Core(_),
            ) => return Err(REFUSED),
            Err(_) => {
                // A failed acknowledgement or poisoned migration owner may
                // require a fresh lease. Never automatically replay a grant.
                session.uncertain = true;
                return Err(UNKNOWN);
            }
        };
        let verified = setup(actor);
        if after.revision != expected
            || !after.body_storage
            || !after.team_storage
            || !after.team_enabled
            || verified != Ok((after, false))
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(json!({
            "status":"enabled",
            "revision":after.revision,
            "bodyStorage":after.body_storage,
            "teamStorage":after.team_storage,
            "teamEnabled":true,
        }))
    }

    pub(super) fn team_capabilities(&self) -> Result<Value, &'static str> {
        self.with_catalog(|actor| {
            let state = actor.team_catalog_setup_state().map_err(|_| UNAVAILABLE)?;
            let snapshot = actor.snapshot().map_err(|_| UNAVAILABLE)?;
            if !state.team_enabled || !state.team_storage || snapshot.revision != state.revision {
                return Err(REFUSED);
            }
            safe_revision(snapshot.revision)?;
            let selected = snapshot.selected_workspace_id.as_deref().ok_or(REFUSED)?;
            let workspace = snapshot
                .workspaces
                .iter()
                .find(|row| row.id == selected)
                .ok_or(REFUSED)?;
            Ok(json!({
                "schema":1,
                "workspaceId":workspace.id,
                "workspaceEpoch":workspace.workspace_epoch,
                "revision":snapshot.revision,
                "capabilities":{
                    "teamCatalog":true,
                    "teamManualLifecycle":true,
                    "teamExecution":false,
                    "teamReview":false,
                }
            }))
        })
    }

    pub(super) fn read_team_catalog(
        &self,
        request: TeamScopeRequest,
    ) -> Result<Value, &'static str> {
        self.with_catalog(|actor| {
            TeamCatalogAdapter::with_manual_lifecycle(actor)
                .map_err(team_error)?
                .read(request)
                .map_err(team_error)
        })
    }

    pub(super) fn edit_team_catalog(
        &self,
        request: TeamEditRequest,
    ) -> Result<Value, &'static str> {
        // Store independently rejects writes while any runtime run is
        // nonclosed. The shared native session lock also fences provider
        // consent/activation and unknown model outcomes.
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() {
            return Err(REFUSED);
        }
        let result = self.with_catalog(|actor| {
            TeamCatalogAdapter::with_manual_lifecycle(actor)
                .map_err(team_error)?
                .edit(request)
                .map_err(team_error)
        });
        if result.as_ref().err() == Some(&UNKNOWN) {
            session.uncertain = true;
        }
        result
    }
}

#[tauri::command]
pub(crate) async fn get_team_catalog_setup(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let _: Empty = parse(&request, &[])?;
    tauri::async_runtime::spawn_blocking(move || owner.team_setup())
        .await
        .map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) async fn enable_team_catalog(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: EnableTeam = parse(&request, &["expectedRevision"])?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.enable_team_with_decision(payload.expected_revision, |text| {
            owner.decision(&window, text)
        })
    })
    .await
    .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn get_team_catalog_capabilities(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let _: Empty = parse(&request, &[])?;
    tauri::async_runtime::spawn_blocking(move || owner.team_capabilities())
        .await
        .map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) async fn read_team_catalog(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: TeamScopeRequest = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "expectedRevision"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.read_team_catalog(payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) async fn edit_team_catalog(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: TeamEditRequest = parse(&request, &["scope", "edit"])?;
    tauri::async_runtime::spawn_blocking(move || owner.edit_team_catalog(payload))
        .await
        .map_err(|_| UNKNOWN)?
}
