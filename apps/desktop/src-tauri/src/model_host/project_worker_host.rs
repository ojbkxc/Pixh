//! Explicit native C5 selected task IPC. No renderer approval, credential,
//! root path, grant identity, raw tool result, arbitrary provider request,
//! or replay. The original ModelHost/worker/actor own every real phase.
use super::{ModelHost, id, model_host, parse, safe_revision, scope};
use crate::{host::NativeHost, native_origin::allowed_main, native_project::NativeProject};
use pixh_core::{RunId, RunKey};
use pixh_runtime::project_evidence::{NativeProjectCancellation, NativeProjectOutcome};
use pixh_store::{
    CatalogActor, ProjectContinuationTerminalStatus, ProjectProductStage, ProjectProductStatus,
    StoreError,
    team_domain::{Scope, TaskId},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::{Manager, State, WebviewWindow, ipc::Request};

const REFUSED: &str = "native project task refused";
const UNKNOWN: &str = "native project task outcome unknown; refresh";
const UNAVAILABLE: &str = "native project task unavailable";

pub(super) struct ActiveProjectTask {
    identity: Arc<()>,
    scope: Scope,
    task: TaskId,
    cancel: NativeProjectCancellation,
}
impl ActiveProjectTask {
    pub(super) fn cancel(&self) {
        self.cancel.cancel();
    }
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
struct TaskPayload {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    task_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunPayload {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    run_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ReviewIntent {
    Accept,
    Reject,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReviewPayload {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    task_id: String,
    run_id: String,
    result_id: String,
    decision: ReviewIntent,
}

fn selected(workspace: &str, epoch: &str, revision: u64) -> Result<Scope, &'static str> {
    safe_revision(revision)?;
    let (workspace, epoch) = scope(workspace, epoch, revision)?;
    Ok(Scope { workspace, epoch })
}
impl ScopePayload {
    fn scope(&self) -> Result<Scope, &'static str> {
        selected(
            &self.workspace_id,
            &self.workspace_epoch,
            self.expected_revision,
        )
    }
}
impl TaskPayload {
    fn scope(&self) -> Result<Scope, &'static str> {
        selected(
            &self.workspace_id,
            &self.workspace_epoch,
            self.expected_revision,
        )
    }
    fn task(&self) -> Result<TaskId, &'static str> {
        id(&self.task_id).and_then(TaskId::new).ok_or(REFUSED)
    }
}
impl RunPayload {
    fn key(&self) -> Result<RunKey, &'static str> {
        let scope = selected(
            &self.workspace_id,
            &self.workspace_epoch,
            self.expected_revision,
        )?;
        let run = id(&self.run_id).and_then(RunId::new).ok_or(REFUSED)?;
        Ok(RunKey {
            workspace: scope.workspace,
            epoch: scope.epoch,
            run,
        })
    }
}
fn actual_selected_revision(actor: &CatalogActor, scope: Scope) -> Result<u64, &'static str> {
    let snapshot = actor.snapshot().map_err(|_| UNAVAILABLE)?;
    let workspace = scope.workspace.get().to_string();
    if snapshot.selected_workspace_id.as_deref() != Some(workspace.as_str())
        || !snapshot
            .workspaces
            .iter()
            .any(|row| row.id == workspace && row.workspace_epoch == scope.epoch.get().to_string())
    {
        return Err(REFUSED);
    }
    safe_revision(snapshot.revision)?;
    Ok(snapshot.revision)
}
fn exact_selected(actor: &CatalogActor, scope: Scope, revision: u64) -> Result<(), &'static str> {
    if actual_selected_revision(actor, scope)? != revision {
        return Err(REFUSED);
    }
    Ok(())
}
fn actual_project(window: &WebviewWindow) -> Result<NativeProject, &'static str> {
    if !allowed_main(window) {
        return Err(REFUSED);
    }
    window
        .try_state::<NativeProject>()
        .map(|state| state.inner().clone())
        .ok_or(UNAVAILABLE)
}

/// Called only after the real active native owner, selected scope and
/// current exact epoch are verified under the session guard.
fn request_cancellation(
    scope: Scope,
    task: TaskId,
    expected: u64,
    current: u64,
    request: impl FnOnce(),
) -> Result<Value, &'static str> {
    if current > expected {
        // The exact active native scope/task still exists; only the
        // supplied global revision is stale. No latch was invoked.
        return Ok(
            json!({"status":"stale-no-request","workspaceId":scope.workspace.get().to_string(),"workspaceEpoch":scope.epoch.get().to_string(),"taskId":task.get().to_string(),"expectedRevision":expected,"revision":current}),
        );
    }
    if current != expected {
        return Err(REFUSED);
    }
    request();
    Ok(
        json!({"status":"local-cancellation-requested","workspaceId":scope.workspace.get().to_string(),"workspaceEpoch":scope.epoch.get().to_string(),"taskId":task.get().to_string(),"revision":expected}),
    )
}

fn wire(outcome: NativeProjectOutcome, scope: Scope, task: TaskId, expected: u64) -> Value {
    let workspace = scope.workspace.get().to_string();
    let epoch = scope.epoch.get().to_string();
    let task = task.get().to_string();
    match outcome {
        NativeProjectOutcome::DeniedBeforeAdmission => {
            json!({"status":"denied-before-admission","workspaceId":workspace,"workspaceEpoch":epoch,"taskId":task,"revision":expected})
        }
        NativeProjectOutcome::CancelledBeforeAdmission => {
            json!({"status":"cancelled-before-admission","workspaceId":workspace,"workspaceEpoch":epoch,"taskId":task,"revision":expected})
        }
        NativeProjectOutcome::ClosedUnknown { key, revision } => {
            json!({"status":"closed-unknown","workspaceId":workspace,"workspaceEpoch":epoch,"taskId":task,"runId":key.run.get().to_string(),"revision":revision})
        }
        NativeProjectOutcome::Terminal(receipt) => match receipt.status {
            ProjectContinuationTerminalStatus::Completed { result_id, .. } => {
                json!({"status":"completed","workspaceId":workspace,"workspaceEpoch":epoch,"taskId":task,"runId":receipt.key.run.get().to_string(),"revision":receipt.revision,"resultId":result_id.get().to_string()})
            }
            ProjectContinuationTerminalStatus::ClosedUnknown { .. } => {
                json!({"status":"closed-unknown","workspaceId":workspace,"workspaceEpoch":epoch,"taskId":task,"runId":receipt.key.run.get().to_string(),"revision":receipt.revision})
            }
        },
    }
}

fn review_wire(review: pixh_core::Review) -> (&'static str, Option<String>) {
    match review {
        pixh_core::Review::Unreviewed => ("unreviewed", None),
        pixh_core::Review::Accepted(id) => ("accepted", Some(id.get().to_string())),
        pixh_core::Review::Rejected(id) => ("rejected", Some(id.get().to_string())),
    }
}
fn status_wire(status: ProjectProductStatus) -> Value {
    let key = status.key;
    let stage = match status.stage {
        ProjectProductStage::QueuedRecorded => "queued-recorded",
        ProjectProductStage::InitialArmedUnsettled => "initial-armed-unsettled",
        ProjectProductStage::ToolRequestRecorded => "tool-request-recorded",
        ProjectProductStage::LocalReadAdmitted => "local-read-admitted",
        ProjectProductStage::LocalResultRecorded => "local-result-recorded",
        ProjectProductStage::DisclosureArmed => "disclosure-armed",
        ProjectProductStage::Completed => "completed",
        ProjectProductStage::ClosedUnknown => "closed-unknown",
        ProjectProductStage::ClosedBeforeDispatch => "closed-before-dispatch",
    };
    let (review, review_id) = review_wire(status.review);
    json!({"workspaceId":key.workspace.get().to_string(),"workspaceEpoch":key.epoch.get().to_string(),
        "runId":key.run.get().to_string(),"revision":status.revision,"stage":stage,
        "cancelObserved":status.cancel_observed,"revocationObserved":status.revocation_observed,
        "resultId":status.result_id.map(|id|id.get().to_string()),"review":review,"reviewId":review_id})
}

impl ModelHost {
    /// Actual session/policy for snapshot. No renderer state or schema-only
    /// capability. Contended session lock always publishes blocked.
    #[cfg(feature = "native-compatible-v7-project-startup")]
    pub(crate) fn project_task_policy_at(
        &self,
        expected: u64,
    ) -> Result<(bool, bool, bool), &'static str> {
        let policy = self.with_catalog(|actor| {
            actor
                .project_product_policy(expected)
                .map_err(|_| UNAVAILABLE)
        })?;
        if policy.revision != expected {
            return Err(UNAVAILABLE);
        }
        let blocked = !policy.run_idle
            || self.session.try_lock().map_or(true, |session| {
                session.project_active.is_some()
                    || session.active_ticket.is_some()
                    || session.uncertain
                    || session.recovery_unknown.is_some()
                    || session.profile_change_unknown.is_some()
            });
        Ok((
            policy.setup_allowed && !blocked,
            policy.run_idle && !blocked,
            blocked,
        ))
    }

    fn project_setup(
        &self,
        window: &WebviewWindow,
        payload: ScopePayload,
    ) -> Result<Value, &'static str> {
        let scope = payload.scope()?;
        let expected = payload.expected_revision;
        let project = actual_project(window)?;
        let session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_deref().ok_or(UNAVAILABLE)?;
        exact_selected(actor, scope, expected)?;
        let mode = match actor.project_initial_product_mode_readback(scope, expected) {
            Ok(mode) => Some(mode),
            Err(StoreError::CapabilitiesDisabled) => None,
            Err(_) => return Err(REFUSED),
        };
        let enabled = mode.is_some_and(|mode| {
            mode.initial_mode_open
                && mode.predecessor_verified
                && mode.runtime_enabled
                && mode.team_enabled
                && mode.execution_enabled
        }) && session
            .worker
            .as_ref()
            .is_some_and(|worker| worker.setup_transport().is_some())
            && session.active_ticket.is_none()
            && !session.uncertain
            && session.recovery_unknown.is_none()
            && session.profile_change_unknown.is_none()
            && project.ready();
        let grant_ready = enabled && project.has_product_grant(actor, window, scope, expected);
        Ok(json!({"revision":expected,"projectExecution":enabled,"grantReady":grant_ready}))
    }

    fn send_project_owned(
        &self,
        window: &WebviewWindow,
        payload: TaskPayload,
    ) -> Result<Value, &'static str> {
        let scope = payload.scope()?;
        let task = payload.task()?;
        let expected = payload.expected_revision;
        let project = actual_project(window)?;
        let mut session = self.lock()?;
        if session.uncertain
            || session.recovery_unknown.is_some()
            || session.profile_change_unknown.is_some()
            || session.active_ticket.is_some()
        {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_deref().ok_or(UNAVAILABLE)?;
        exact_selected(actor, scope, expected)?;
        actor
            .project_product_context(scope, task, expected)
            .map_err(|_| REFUSED)?;
        let worker = session.worker.as_ref().ok_or(REFUSED)?.handle();
        let operation =
            project.start_product_operation(actor, window, &worker, scope, task, expected)?;
        let identity = Arc::new(());
        session.project_active = Some(ActiveProjectTask {
            identity: identity.clone(),
            scope,
            task,
            cancel: operation.cancellation_handle(),
        });
        drop(session);
        // No session mutex, project grant guard or UI event-loop lock held
        // across native modal responses or network. Retain the actor read
        // custody until the actual worker has responded.
        let driven =
            project.drive_product_operation(actor, window, scope, task, expected, operation);
        // Shutdown joins worker then takes actor write lock; never reacquire
        // session while retaining the read guard (would deadlock).
        drop(owned);
        let mut session = self.session.lock().map_err(|_| UNKNOWN)?;
        if !session
            .project_active
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(&active.identity, &identity))
        {
            return Err(UNKNOWN);
        }
        let driven = match driven {
            Ok(value) => value,
            Err(_) => {
                session.uncertain = true;
                return Err(UNKNOWN); // no actual quiescence receipt
            }
        };
        if !driven.drained {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        session.project_active = None;
        match driven.outcome {
            Ok(outcome) => {
                self.require_open()?;
                Ok(wire(outcome, scope, task, expected))
            }
            Err(_) => {
                session.uncertain = true;
                Err(UNKNOWN)
            }
        }
    }

    fn cancel_project_owned(
        &self,
        window: &WebviewWindow,
        payload: TaskPayload,
    ) -> Result<Value, &'static str> {
        let scope = payload.scope()?;
        let task = payload.task()?;
        let expected = payload.expected_revision;
        actual_project(window)?;
        self.require_open()?;
        // Explicit cancellation-only path bypasses the normal mutation gate,
        // not the current selected scope, exact task or native owner.
        let session = self.session.try_lock().map_err(|_| UNAVAILABLE)?;
        self.require_open()?;
        let active = session
            .project_active
            .as_ref()
            .filter(|active| active.scope == scope && active.task == task)
            .ok_or(REFUSED)?;
        let owned = self.actor()?;
        let current = actual_selected_revision(owned.as_deref().ok_or(UNAVAILABLE)?, scope)?;
        self.require_open()?;
        request_cancellation(scope, task, expected, current, || {
            active.cancel.request_by_native()
        })
    }

    fn project_status_owned(
        &self,
        window: &WebviewWindow,
        payload: RunPayload,
    ) -> Result<Value, &'static str> {
        actual_project(window)?;
        let key = payload.key()?;
        let owned = self.actor()?;
        let actor = owned.as_deref().ok_or(UNAVAILABLE)?;
        let status = actor
            .project_product_status(key, payload.expected_revision)
            .map_err(|_| REFUSED)?;
        self.require_open()?;
        Ok(status_wire(status))
    }

    fn project_link_owned(
        &self,
        window: &WebviewWindow,
        payload: TaskPayload,
    ) -> Result<Value, &'static str> {
        actual_project(window)?;
        let scope = payload.scope()?;
        let task = payload.task()?;
        let expected = payload.expected_revision;
        let owned = self.actor()?;
        let status = owned
            .as_deref()
            .ok_or(UNAVAILABLE)?
            .project_product_task_status(scope, task, expected)
            .map_err(|_| REFUSED)?;
        self.require_open()?;
        Ok(
            json!({"workspaceId":scope.workspace.get().to_string(),"workspaceEpoch":scope.epoch.get().to_string(),
            "taskId":task.get().to_string(),"revision":expected,"run":status.map(status_wire)}),
        )
    }

    fn review_project_owned(
        &self,
        window: &WebviewWindow,
        payload: ReviewPayload,
    ) -> Result<Value, &'static str> {
        actual_project(window)?;
        let scope = selected(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
        )?;
        let task = id(&payload.task_id).and_then(TaskId::new).ok_or(REFUSED)?;
        let run = id(&payload.run_id).and_then(RunId::new).ok_or(REFUSED)?;
        let result = id(&payload.result_id)
            .and_then(pixh_core::ResultId::new)
            .ok_or(REFUSED)?;
        let key = RunKey {
            workspace: scope.workspace,
            epoch: scope.epoch,
            run,
        };
        let expected = payload.expected_revision;
        let desired = matches!(payload.decision, ReviewIntent::Accept);
        let mut session = self.lock()?;
        if session.uncertain
            || session.recovery_unknown.is_some()
            || session.profile_change_unknown.is_some()
            || session.active_ticket.is_some()
        {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_deref().ok_or(UNAVAILABLE)?;
        let preview = actor
            .preview_project_result_review(scope, task, key, result, expected)
            .map_err(|_| REFUSED)?;
        let text =
            crate::native_consent::ConsentText::project_result_review(preview.view(), desired)
                .ok_or(REFUSED)?;
        let answer = self.affirmative_while_open(self.decision(window, text))?;
        actual_project(window)?;
        self.require_open()?;
        if !answer {
            let current = actor
                .preview_project_result_review(scope, task, key, result, expected)
                .map_err(|_| REFUSED)?;
            if current.view().body != preview.view().body
                || current.view().text != preview.view().text
            {
                return Err(REFUSED);
            }
            return Ok(
                json!({"status":"denied","workspaceId":scope.workspace.get().to_string(),
                "workspaceEpoch":scope.epoch.get().to_string(),"taskId":task.get().to_string(),
                "runId":key.run.get().to_string(),"resultId":result.get().to_string(),"revision":expected,
                "review":"unreviewed","reviewId":null}),
            );
        }
        let decision = if desired {
            preview.accept_by_native()
        } else {
            preview.reject_by_native()
        };
        let receipt = match actor.commit_project_result_review(decision) {
            Ok(receipt) => receipt,
            Err(StoreError::OutcomeUnknown) => {
                session.uncertain = true;
                return Err(UNKNOWN);
            }
            Err(_) => return Err(REFUSED),
        };
        let status = match actor.project_product_status(key, receipt.revision) {
            Ok(status) => status,
            Err(_) => {
                session.uncertain = true;
                return Err(UNKNOWN);
            }
        };
        let decision_matches = matches!(
            (desired, receipt.review),
            (true, pixh_core::Review::Accepted(_)) | (false, pixh_core::Review::Rejected(_))
        );
        if !decision_matches
            || receipt.key != key
            || receipt.result_id != result
            || status.review != receipt.review
            || status.result_id != Some(result)
            || expected.checked_add(1) != Some(receipt.revision)
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        let (review, review_id) = review_wire(receipt.review);
        Ok(
            json!({"status":"reviewed","workspaceId":scope.workspace.get().to_string(),
            "workspaceEpoch":scope.epoch.get().to_string(),"taskId":task.get().to_string(),
            "runId":key.run.get().to_string(),"resultId":result.get().to_string(),"revision":receipt.revision,
            "review":review,"reviewId":review_id}),
        )
    }

    fn project_result_owned(
        &self,
        window: &WebviewWindow,
        payload: RunPayload,
    ) -> Result<Value, &'static str> {
        actual_project(window)?;
        let key = payload.key()?;
        let owned = self.actor()?;
        let result = owned
            .as_deref()
            .ok_or(UNAVAILABLE)?
            .project_product_final_text(key, payload.expected_revision)
            .map_err(|_| REFUSED)?;
        self.require_open()?;
        Ok(
            json!({"workspaceId":key.workspace.get().to_string(),"workspaceEpoch":key.epoch.get().to_string(),
            "runId":key.run.get().to_string(),"revision":result.revision,"resultId":result.result_id.get().to_string(),
            "text":result.text}),
        )
    }
}

#[tauri::command]
pub(crate) async fn get_project_task_setup(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ScopePayload = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "expectedRevision"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.project_setup(&window, payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn send_project_task(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: TaskPayload = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.send_project_owned(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn cancel_project_task(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: TaskPayload = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.cancel_project_owned(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn read_project_task_status(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: RunPayload = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "expectedRevision", "runId"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.project_status_owned(&window, payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn read_project_task_result(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: RunPayload = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "expectedRevision", "runId"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.project_result_owned(&window, payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) async fn read_project_task_link(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: TaskPayload = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.project_link_owned(&window, payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn review_project_task_result(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ReviewPayload = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
            "runId",
            "resultId",
            "decision",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.review_project_owned(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_cancel_receipt_never_calls_native_latch() {
        use std::cell::Cell;
        let scope = Scope {
            workspace: pixh_core::WorkspaceId::new(1).unwrap(),
            epoch: pixh_core::WorkspaceEpoch::new(2).unwrap(),
        };
        let task = TaskId::new(4).unwrap();
        let calls = Cell::new(0);
        let request = || calls.set(calls.get() + 1);
        assert_eq!(
            request_cancellation(scope, task, 3, 5, request).unwrap(),
            json!({"status":"stale-no-request","workspaceId":"1","workspaceEpoch":"2","taskId":"4","expectedRevision":3,"revision":5})
        );
        assert_eq!(calls.get(), 0);
        assert!(request_cancellation(scope, task, 5, 3, request).is_err());
        assert_eq!(calls.get(), 0);
        assert_eq!(
            request_cancellation(scope, task, 5, 5, request).unwrap()["status"],
            "local-cancellation-requested"
        );
        assert_eq!(calls.get(), 1);
        assert_eq!(
            wire(
                NativeProjectOutcome::CancelledBeforeAdmission,
                scope,
                task,
                3
            ),
            json!({"status":"cancelled-before-admission","workspaceId":"1","workspaceEpoch":"2","taskId":"4","revision":3})
        );
    }
    #[test]
    fn project_ipc_requires_exact_scope_and_never_decodes_approval_or_grant_authority() {
        let keys = [
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
        ];
        let good =
            json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":3,"taskId":"4"});
        let task: TaskPayload = super::super::parse_value(&good, &keys).unwrap();
        assert_eq!(task.task().unwrap().get(), 4);
        assert_eq!(task.scope().unwrap().epoch.get(), 2);
        for key in [
            "approved",
            "grantId",
            "rootPath",
            "credential",
            "toolArguments",
        ] {
            let mut extra = good.clone();
            extra
                .as_object_mut()
                .unwrap()
                .insert(key.into(), json!(true));
            assert!(super::super::parse_value::<TaskPayload>(&extra, &keys).is_err());
        }
        let mut malformed = good;
        malformed["taskId"] = json!("04");
        let parsed: TaskPayload = super::super::parse_value(&malformed, &keys).unwrap();
        assert!(parsed.task().is_err());
        let keys = [
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskId",
            "runId",
            "resultId",
            "decision",
        ];
        let mut review = json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":3,"taskId":"4","runId":"5","resultId":"6","decision":"accept"});
        assert!(super::super::parse_value::<ReviewPayload>(&review, &keys).is_ok());
        review["decision"] = json!(true);
        assert!(super::super::parse_value::<ReviewPayload>(&review, &keys).is_err());
        review["decision"] = json!("reject");
        review["approved"] = json!(true);
        assert!(super::super::parse_value::<ReviewPayload>(&review, &keys).is_err());
    }
}
