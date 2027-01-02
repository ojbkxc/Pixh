//! Optional ordinary native team execution on the existing model worker.
//! Explicit user-selected task and trusted native approval; no auto-dispatch,
//! second registry, tool execution, synthetic transcript or replay.
#[cfg(feature = "native-team-wave-product")]
#[path = "team_execution_host/team_wave_host.rs"]
pub(crate) mod team_wave_host;
use super::{ModelHost, id, model_host, parse, provider_version, safe_revision, scope};
use crate::{host::NativeHost, native_consent::ConsentText};
use pixh_core::{ClosedBy, Review, RunPhase};
use pixh_runtime::{team_product::TeamConsentRequest, worker::WorkerError};
use pixh_store::{
    CatalogActor, Disposition, StoreError, TeamExecutionSetupState, TeamMemberProfileBinding,
    TeamMemberProfileRequest, team_domain::MemberId,
};
use pixh_store::{
    ModelEndReason, TeamExecutionReadback,
    team_domain::{Scope, TaskId},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{State, WebviewWindow, ipc::Request};

const REFUSED: &str = "native team execution setup refused";
const UNKNOWN: &str = "native team execution setup outcome unknown; refresh or reopen";
const UNAVAILABLE: &str = "native team execution setup unavailable";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Enable {
    expected_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScopePayload {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BindPayload {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    member_id: String,
    member_revision: u64,
    expected_binding_revision: Option<u64>,
    expected_provider_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
}

fn setup(actor: &CatalogActor) -> Result<TeamExecutionSetupState, &'static str> {
    let value = actor
        .team_execution_setup_state()
        .map_err(|_| UNAVAILABLE)?;
    safe_revision(value.revision)?;
    Ok(value)
}
fn setup_wire(state: TeamExecutionSetupState) -> Value {
    json!({"revision":state.revision,"teamEnabled":state.team_enabled,"executionStorage":state.execution_storage,
        "executionSetupEnabled":state.execution_enabled,"runtimeEnabled":state.runtime_enabled,
        "teamExecution":false})
}
fn binding_wire(row: &TeamMemberProfileBinding) -> Value {
    json!({"workspaceId":row.scope.workspace.get().to_string(),"workspaceEpoch":row.scope.epoch.get().to_string(),
        "memberId":row.member.get().to_string(),"memberRevision":row.member_revision,"bindingRevision":row.binding_revision,
        "providerCatalogRevision":row.provider_catalog_revision,"profileId":row.profile.id.to_string(),
        "profileRevision":row.profile.revision,"model":row.model,"requiresRevalidation":true})
}
fn map_error(error: StoreError) -> &'static str {
    match error {
        StoreError::RevisionConflict
        | StoreError::CapabilitiesDisabled
        | StoreError::InvalidInput
        | StoreError::RequestConflict
        | StoreError::Core(_) => REFUSED,
        _ => UNKNOWN,
    }
}
// The worker emits Inactive only before invoking a matching cancellation.
// RevisionConflict is an exact actor pre-write CAS refusal; post-commit
// verification failures use OutcomeUnknown. Neither case proves the remote
// run stopped, but this specific cancellation request was not recorded.
fn cancel_refused_without_write(error: &WorkerError) -> bool {
    matches!(
        error,
        WorkerError::Inactive | WorkerError::Store(StoreError::RevisionConflict)
    )
}

fn cancel_stale(expected_revision: u64) -> Value {
    json!({"status":"stale","expectedRevision":expected_revision})
}

fn bind_request(payload: BindPayload) -> Result<TeamMemberProfileRequest, &'static str> {
    let (workspace, epoch) = scope(
        &payload.workspace_id,
        &payload.workspace_epoch,
        payload.expected_revision,
    )?;
    let member = id(&payload.member_id)
        .and_then(MemberId::new)
        .ok_or(REFUSED)?;
    safe_revision(payload.member_revision)?;
    if let Some(revision) = payload.expected_binding_revision {
        safe_revision(revision)?;
        if revision == 0 {
            return Err(REFUSED);
        }
    }
    safe_revision(payload.expected_provider_catalog_revision)?;
    let profile = provider_version(&payload.profile_id, payload.profile_revision)?;
    if payload.member_revision == 0 || payload.expected_provider_catalog_revision == 0 {
        return Err(REFUSED);
    }
    Ok(TeamMemberProfileRequest {
        expected_revision: payload.expected_revision,
        scope: pixh_store::team_domain::Scope { workspace, epoch },
        member,
        member_revision: payload.member_revision,
        expected_binding_revision: payload.expected_binding_revision,
        provider_catalog_revision: payload.expected_provider_catalog_revision,
        profile,
    })
}
impl ModelHost {
    fn execution_setup(&self) -> Result<Value, &'static str> {
        self.with_catalog(|actor| Ok(setup_wire(setup(actor)?)))
    }
    pub(super) fn enable_execution_with_decision(
        &self,
        expected: u64,
        decide: impl FnOnce(ConsentText) -> Result<bool, &'static str>,
    ) -> Result<Value, &'static str> {
        safe_revision(expected)?;
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() || session.worker.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let before = setup(actor)?;
        let snapshot = actor.snapshot().map_err(|_| UNAVAILABLE)?;
        if before.revision != expected
            || !before.team_enabled
            || before.execution_enabled
            || before.runtime_enabled
            || snapshot.revision != expected
            || snapshot.runs.iter().any(|run| run.phase != "closed")
        {
            return Err(REFUSED);
        }
        if !decide(ConsentText::enable_team_execution(
            before.execution_storage,
            expected,
        ))? {
            if setup(actor)? != before {
                return Err(REFUSED);
            }
            return Ok(
                json!({"status":"denied","revision":expected,"executionStorage":before.execution_storage}),
            );
        }
        if setup(actor)? != before {
            return Err(REFUSED);
        }
        self.require_open()?;
        let after = match actor.enable_team_execution(expected) {
            Ok(after) => after,
            Err(error) => {
                let message = map_error(error);
                if message == UNKNOWN {
                    session.uncertain = true;
                }
                return Err(message);
            }
        };
        if after.revision != expected
            || !after.team_enabled
            || !after.execution_storage
            || !after.execution_enabled
            || after.runtime_enabled
            || setup(actor) != Ok(after)
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"enabled","revision":expected,"executionStorage":true,"executionSetupEnabled":true,"teamExecution":false}),
        )
    }
    fn member_profiles(&self, payload: ScopePayload) -> Result<Value, &'static str> {
        let (workspace, epoch) = scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
        )?;
        self.with_catalog(|actor|{
            let rows=actor.team_member_profiles(pixh_store::team_domain::Scope{workspace,epoch},payload.expected_revision).map_err(|_|UNAVAILABLE)?;
            Ok(json!({"workspaceId":payload.workspace_id,"workspaceEpoch":payload.workspace_epoch,
                "revision":payload.expected_revision,"bindings":rows.iter().map(binding_wire).collect::<Vec<_>>(),
                "teamExecution":false}))
        })
    }
    pub(super) fn bind_member_with_decision(
        &self,
        request: TeamMemberProfileRequest,
        decide: impl FnOnce(ConsentText) -> Result<bool, &'static str>,
    ) -> Result<Value, &'static str> {
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let before = setup(actor)?;
        if before.revision != request.expected_revision
            || !before.execution_enabled
            || !before.runtime_enabled
        {
            return Err(REFUSED);
        }
        let preview = actor
            .preview_team_member_profile(request)
            .map_err(|_| REFUSED)?;
        let text = ConsentText::bind_team_member_profile(&preview).ok_or(REFUSED)?;
        if !decide(text)? {
            if actor
                .preview_team_member_profile(request)
                .map_err(|_| REFUSED)?
                != preview
            {
                return Err(REFUSED);
            }
            return Ok(json!({"status":"denied","revision":request.expected_revision}));
        }
        if actor
            .preview_team_member_profile(request)
            .map_err(|_| REFUSED)?
            != preview
        {
            return Err(REFUSED);
        }
        self.require_open()?;
        let (receipt, binding) = match actor.bind_team_member_profile(preview) {
            Ok(value) => value,
            Err(error) => {
                let message = map_error(error);
                if message == UNKNOWN {
                    session.uncertain = true;
                }
                return Err(message);
            }
        };
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || request.expected_revision.checked_add(1) != Some(receipt.revision)
            || binding.binding_revision != receipt.revision
            || binding.scope != request.scope
            || binding.member != request.member
            || binding.member_revision != request.member_revision
            || binding.profile != request.profile
            || binding.provider_catalog_revision != request.provider_catalog_revision
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"bound","revision":receipt.revision,"binding":binding_wire(&binding),"teamExecution":false}),
        )
    }
}
#[tauri::command]
pub(crate) async fn get_team_execution_setup(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let _: Empty = parse(&request, &[])?;
    tauri::async_runtime::spawn_blocking(move || owner.execution_setup())
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn enable_team_execution_setup(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: Enable = parse(&request, &["expectedRevision"])?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.enable_execution_with_decision(payload.expected_revision, |text| {
            owner.decision(&window, text)
        })
    })
    .await
    .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn read_team_member_profiles(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ScopePayload = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "expectedRevision"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.member_profiles(payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn bind_team_member_profile(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: BindPayload = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "memberId",
            "memberRevision",
            "expectedBindingRevision",
            "expectedProviderCatalogRevision",
            "profileId",
            "profileRevision",
        ],
    )?;
    let target = bind_request(payload)?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.bind_member_with_decision(target, |text| owner.decision(&window, text))
    })
    .await
    .map_err(|_| UNKNOWN)?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendTask {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    task_id: String,
    binding_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadTask {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    task_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunTask {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    task_id: String,
    run_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReviewTask {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    task_id: String,
    run_id: String,
    result_id: String,
    accept: bool,
}

fn task_scope(
    workspace: &str,
    epoch: &str,
    revision: u64,
    task: &str,
) -> Result<(Scope, TaskId), &'static str> {
    let (workspace, epoch) = scope(workspace, epoch, revision)?;
    Ok((
        Scope { workspace, epoch },
        id(task).and_then(TaskId::new).ok_or(REFUSED)?,
    ))
}
fn run_key(scope: Scope, run: &str) -> Result<pixh_core::RunKey, &'static str> {
    Ok(pixh_core::RunKey {
        workspace: scope.workspace,
        epoch: scope.epoch,
        run: id(run).and_then(pixh_core::RunId::new).ok_or(REFUSED)?,
    })
}
fn execution_wire(row: &TeamExecutionReadback) -> Result<Value, &'static str> {
    let scope = row.binding.task.scope;
    safe_revision(row.revision)?;
    safe_revision(row.binding.selection.profile_revision)?;
    let phase = match row.run.phase {
        RunPhase::Queued => "queued",
        RunPhase::DispatchUncertain => "dispatch-uncertain",
        RunPhase::Closed => "closed",
        _ => return Err(UNAVAILABLE),
    };
    let termination = match row.termination {
        Some(ModelEndReason::NotAttempted) => Some("not-attempted"),
        Some(ModelEndReason::RemoteOutcomeUnknown) => Some("remote-outcome-unknown"),
        None if row.run.closed_by == Some(ClosedBy::CancelledBeforeDispatch) => {
            Some("cancelled-before-dispatch")
        }
        None => None,
    };
    let result = match &row.result {
        Some(body) => {
            let review = match row.run.review {
                Review::Unreviewed => "unreviewed",
                Review::Accepted(_) => "accepted",
                Review::Rejected(_) => "rejected",
            };
            if row.run.phase != RunPhase::Closed
                || row.run.result_id != Some(body.id)
                || termination.is_some()
            {
                return Err(UNAVAILABLE);
            }
            Some(json!({"id":body.id.get().to_string(),"body":body.body,"review":review}))
        }
        None => {
            if row.run.result_id.is_some() || row.run.review != Review::Unreviewed {
                return Err(UNAVAILABLE);
            }
            if row.run.phase == RunPhase::Closed && termination.is_none() {
                return Err(UNAVAILABLE);
            }
            None
        }
    };
    Ok(
        json!({"workspaceId":scope.workspace.get().to_string(),"workspaceEpoch":scope.epoch.get().to_string(),
        "revision":row.revision,"taskId":row.binding.task.task.get().to_string(),"runId":row.run.key.run.get().to_string(),
        "phase":phase,"cancelRequested":row.run.cancel_requested,"profileId":row.binding.selection.profile_id.to_string(),
        "profileRevision":row.binding.selection.profile_revision,"model":row.binding.selection.model,"termination":termination,"result":result}),
    )
}

impl ModelHost {
    fn send_task(&self, window: &WebviewWindow, payload: SendTask) -> Result<Value, &'static str> {
        let (scope, task) = task_scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
            &payload.task_id,
        )?;
        safe_revision(payload.binding_revision)?;
        if payload.binding_revision == 0 {
            return Err(REFUSED);
        }
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let before = setup(actor)?;
        if before.revision != payload.expected_revision
            || !before.runtime_enabled
            || !before.execution_enabled
        {
            return Err(REFUSED);
        }
        let worker = session.worker.as_ref().ok_or(REFUSED)?;
        let policy = super::worker_destination_policy(worker)?;
        let handle = worker.handle();
        let request = TeamConsentRequest {
            scope,
            task,
            expected_revision: payload.expected_revision,
            binding_revision: payload.binding_revision,
        };
        let prompt = handle.preview_team_consent(request).map_err(|_| REFUSED)?;
        let text = ConsentText::team_task_send(prompt.display(), policy).ok_or(REFUSED);
        let decision =
            self.affirmative_while_open(text.and_then(|text| self.decision(window, text)));
        if !matches!(decision, Ok(true)) {
            handle.dismiss_team_consent(prompt).map_err(|_| UNKNOWN)?;
            return decision
                .map(|_| json!({"status":"denied","revision":payload.expected_revision}));
        }
        let ticket = match handle.approve_team_consent_by_host(prompt) {
            Ok(ticket) => ticket,
            Err(_) => {
                session.uncertain = true;
                return Err(UNKNOWN);
            }
        };
        if ticket.key.workspace != scope.workspace
            || ticket.key.epoch != scope.epoch
            || ticket.task != task
            || payload.expected_revision.checked_add(2) != Some(ticket.revision)
            || safe_revision(ticket.revision).is_err()
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"admitted","revision":ticket.revision,"taskId":task.get().to_string(),"runId":ticket.key.run.get().to_string()}),
        )
    }
    fn read_task_execution(&self, payload: ReadTask) -> Result<Value, &'static str> {
        let (scope, task) = task_scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
            &payload.task_id,
        )?;
        self.with_catalog(|actor| {
            match actor
                .read_team_execution(scope, payload.expected_revision, task)
                .map_err(|_| UNAVAILABLE)?
            {
                Some(row) => execution_wire(&row),
                None => Ok(Value::Null),
            }
        })
    }
    fn cancel_task(&self, payload: RunTask) -> Result<Value, &'static str> {
        let (scope, task) = task_scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
            &payload.task_id,
        )?;
        let key = run_key(scope, &payload.run_id)?;
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let current = match actor.read_team_execution(scope, payload.expected_revision, task) {
            Ok(Some(current)) => current,
            Err(StoreError::RevisionConflict) => {
                return Ok(cancel_stale(payload.expected_revision));
            }
            _ => return Err(REFUSED),
        };
        if current.binding.key != key
            || current.run.phase != RunPhase::DispatchUncertain
            || current.run.cancel_requested
        {
            return Err(REFUSED);
        }
        let handle = session.worker.as_ref().ok_or(REFUSED)?.handle();
        let receipt = match handle.cancel(key, payload.expected_revision) {
            Ok(receipt) => receipt,
            Err(error) if cancel_refused_without_write(&error) => {
                return Ok(cancel_stale(payload.expected_revision));
            }
            Err(_) => {
                session.uncertain = true;
                return Err(UNKNOWN);
            }
        };
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || payload.expected_revision.checked_add(1) != Some(receipt.revision)
            || safe_revision(receipt.revision).is_err()
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(json!({"status":"requested","revision":receipt.revision}))
    }
    fn review_task(
        &self,
        window: &WebviewWindow,
        payload: ReviewTask,
    ) -> Result<Value, &'static str> {
        let (scope, task) = task_scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
            &payload.task_id,
        )?;
        let key = run_key(scope, &payload.run_id)?;
        let result = id(&payload.result_id)
            .and_then(pixh_core::ResultId::new)
            .ok_or(REFUSED)?;
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let current = actor
            .read_team_execution(scope, payload.expected_revision, task)
            .map_err(|_| REFUSED)?
            .ok_or(REFUSED)?;
        let body = current.result.as_ref().ok_or(REFUSED)?;
        if current.binding.key != key
            || current.run.phase != RunPhase::Closed
            || current.run.cancel_requested
            || current.run.review != Review::Unreviewed
            || body.id != result
            || current.termination.is_some()
        {
            return Err(REFUSED);
        }
        let text = ConsentText::team_result_review(
            task.get(),
            key.run.get(),
            result.get(),
            body.body.len(),
            payload.accept,
        );
        if !self.decision(window, text)? {
            return Ok(json!({"status":"denied","revision":payload.expected_revision}));
        }
        self.require_open()?;
        let receipt = match actor.review_team_execution(
            scope,
            payload.expected_revision,
            task,
            result,
            payload.accept,
        ) {
            Ok(receipt) => receipt,
            Err(error) => {
                let text = map_error(error);
                if text == UNKNOWN {
                    session.uncertain = true;
                }
                return Err(text);
            }
        };
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || payload.expected_revision.checked_add(1) != Some(receipt.revision)
            || safe_revision(receipt.revision).is_err()
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"reviewed","revision":receipt.revision,"resultId":payload.result_id,"accepted":payload.accept}),
        )
    }
    fn prior_tasks(&self, payload: ScopePayload) -> Result<Value, &'static str> {
        let (workspace, epoch) = scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
        )?;
        self.with_catalog(|actor|{
            let candidates=actor.prior_team_candidates(Scope{workspace,epoch},payload.expected_revision).map_err(|_|UNAVAILABLE)?;
            let rows=candidates.iter().map(execution_wire).collect::<Result<Vec<_>,_>>()?;
            Ok(json!({"workspaceId":payload.workspace_id,"workspaceEpoch":payload.workspace_epoch,"revision":payload.expected_revision,"candidates":rows}))
        })
    }
    fn reconcile_task(
        &self,
        window: &WebviewWindow,
        payload: RunTask,
    ) -> Result<Value, &'static str> {
        let (scope, task) = task_scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
            &payload.task_id,
        )?;
        let key = run_key(scope, &payload.run_id)?;
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() || session.worker.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let candidate = actor
            .prior_team_candidates(scope, payload.expected_revision)
            .map_err(|_| REFUSED)?
            .into_iter()
            .find(|row| row.binding.key == key && row.binding.task.task == task)
            .ok_or(REFUSED)?;
        let armed = candidate.run.phase == RunPhase::DispatchUncertain;
        let text = ConsentText::team_prior_close(task.get(), key.run.get(), armed);
        if !self.decision(window, text)? {
            return Ok(json!({"status":"denied","revision":payload.expected_revision}));
        }
        self.require_open()?;
        let receipt = match actor.reconcile_prior_team(scope, payload.expected_revision, task, key)
        {
            Ok(receipt) => receipt,
            Err(error) => {
                let text = map_error(error);
                if text == UNKNOWN {
                    session.uncertain = true;
                }
                return Err(text);
            }
        };
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || payload.expected_revision.checked_add(1) != Some(receipt.revision)
            || safe_revision(receipt.revision).is_err()
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"closed","revision":receipt.revision,"taskId":payload.task_id,"runId":payload.run_id,
            "termination":if armed{"remote-outcome-unknown"}else{"cancelled-before-dispatch"}}),
        )
    }
}

#[tauri::command]
pub(crate) async fn send_team_task(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: SendTask = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
            "bindingRevision",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.send_task(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn read_team_execution(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ReadTask = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.read_task_execution(payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn cancel_team_task(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: RunTask = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
            "runId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.cancel_task(payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn review_team_result(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ReviewTask = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
            "runId",
            "resultId",
            "accept",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.review_task(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn prior_team_candidates(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ScopePayload = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "expectedRevision"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.prior_tasks(payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn reconcile_prior_team(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: RunTask = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
            "runId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.reconcile_task(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}

#[cfg(test)]
mod cancellation_policy_tests {
    use super::*;

    #[test]
    fn stale_cancellation_is_distinct_from_unknown_acknowledgement() {
        assert!(cancel_refused_without_write(&WorkerError::Inactive));
        assert!(cancel_refused_without_write(&WorkerError::Store(
            StoreError::RevisionConflict,
        )));
        for ambiguous in [
            WorkerError::Store(StoreError::OutcomeUnknown),
            WorkerError::OutcomeUnknown,
            WorkerError::Closed,
            WorkerError::QueueFull,
            WorkerError::Busy,
            WorkerError::Runtime(pixh_runtime::RuntimeError::CancellationUnknown),
        ] {
            assert!(!cancel_refused_without_write(&ambiguous));
        }
        assert_eq!(
            cancel_stale(9),
            json!({"status":"stale","expectedRevision":9})
        );
    }
}
