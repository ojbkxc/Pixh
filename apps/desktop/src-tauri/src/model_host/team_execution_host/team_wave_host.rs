//! Explicit native wave: one exact OS batch consent, same ModelHost session
//! and worker, independently checked durable arm readback before ACK.
use super::*;
use std::collections::BTreeSet;

const MAX_WAVE: usize = 6;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WaveTask {
    task_id: String,
    binding_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendWave {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    tasks: Vec<WaveTask>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadWave {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    task_ids: Vec<String>,
}

fn wave_requests(payload: SendWave) -> Result<(Scope, u64, Vec<TeamConsentRequest>), &'static str> {
    let (workspace, epoch) = scope(
        &payload.workspace_id,
        &payload.workspace_epoch,
        payload.expected_revision,
    )?;
    if !(1..=MAX_WAVE).contains(&payload.tasks.len()) {
        return Err(REFUSED);
    }
    let scope = Scope { workspace, epoch };
    let mut ids = BTreeSet::new();
    let mut requests = Vec::with_capacity(payload.tasks.len());
    for item in payload.tasks {
        let task = id(&item.task_id).and_then(TaskId::new).ok_or(REFUSED)?;
        safe_revision(item.binding_revision)?;
        if item.binding_revision == 0 || !ids.insert(task) {
            return Err(REFUSED);
        }
        requests.push(TeamConsentRequest {
            scope,
            task,
            expected_revision: payload.expected_revision,
            binding_revision: item.binding_revision,
        });
    }
    Ok((scope, payload.expected_revision, requests))
}
fn read_tasks(payload: ReadWave) -> Result<(Scope, u64, Vec<TaskId>), &'static str> {
    let (workspace, epoch) = scope(
        &payload.workspace_id,
        &payload.workspace_epoch,
        payload.expected_revision,
    )?;
    if !(1..=MAX_WAVE).contains(&payload.task_ids.len()) {
        return Err(REFUSED);
    }
    let mut seen = BTreeSet::new();
    let mut ids = Vec::with_capacity(payload.task_ids.len());
    for raw in payload.task_ids {
        let task = id(&raw).and_then(TaskId::new).ok_or(REFUSED)?;
        if !seen.insert(task) {
            return Err(REFUSED);
        }
        ids.push(task);
    }
    Ok((Scope { workspace, epoch }, payload.expected_revision, ids))
}
fn exact_arm_receipts(
    scope: Scope,
    expected: u64,
    requests: &[TeamConsentRequest],
    revision: u64,
    runs: &[pixh_runtime::worker::TeamWaveRunView],
) -> bool {
    if requests.len() != runs.len()
        || !(1..=MAX_WAVE).contains(&runs.len())
        || expected.checked_add((runs.len() as u64) * 2) != Some(revision)
        || safe_revision(revision).is_err()
    {
        return false;
    }
    let mut keys = BTreeSet::new();
    runs.iter()
        .zip(requests)
        .enumerate()
        .all(|(index, (run, request))| {
            run.key.workspace == scope.workspace
                && run.key.epoch == scope.epoch
                && run.task == request.task
                && expected.checked_add(2 * (index as u64 + 1)) == Some(run.arm_revision)
                && safe_revision(run.arm_revision).is_ok()
                && keys.insert(run.key)
        })
}
impl ModelHost {
    pub(crate) fn wave_mutation_blocked_at(&self, expected: u64) -> Result<bool, &'static str> {
        self.with_catalog(|actor| {
            actor
                .team_wave_mutation_blocked(expected)
                .map_err(|_| UNAVAILABLE)
        })
    }
    pub(crate) fn wave_supported_at(&self, expected: u64) -> Result<bool, &'static str> {
        self.with_catalog(|actor| actor.team_wave_supported(expected).map_err(|_| UNAVAILABLE))
    }
    fn send_wave(&self, window: &WebviewWindow, payload: SendWave) -> Result<Value, &'static str> {
        let (scope, expected, requests) = wave_requests(payload)?;
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let before = setup(actor)?;
        if before.revision != expected
            || !before.runtime_enabled
            || !before.execution_enabled
            || !actor.team_wave_supported(expected).map_err(|_| REFUSED)?
        {
            return Err(REFUSED);
        }
        let worker = session.worker.as_ref().ok_or(REFUSED)?;
        let policy = super::super::worker_destination_policy(worker)?;
        let handle = worker.handle();
        let prompt = handle
            .preview_team_wave(requests.clone())
            .map_err(|_| REFUSED)?;
        let text = ConsentText::team_wave_send(prompt.displays(), policy).ok_or(REFUSED);
        let decision =
            self.affirmative_while_open(text.and_then(|text| self.decision(window, text)));
        if !matches!(decision, Ok(true)) {
            handle.dismiss_team_wave(prompt).map_err(|_| UNKNOWN)?;
            return decision.map(|_| json!({"status":"denied","revision":expected}));
        }
        let pending = match handle.approve_team_wave_by_host(prompt) {
            Ok(value) => value,
            Err(_) => {
                session.uncertain = true;
                return Err(UNKNOWN);
            }
        };
        let verified = (|| {
            if !exact_arm_receipts(
                scope,
                expected,
                &requests,
                pending.revision(),
                pending.runs(),
            ) {
                return Err(UNKNOWN);
            }
            let revision = pending.revision();
            for run in pending.runs() {
                let row = actor
                    .read_team_execution(scope, revision, run.task)
                    .map_err(|_| UNKNOWN)?
                    .ok_or(UNKNOWN)?;
                if row.revision != revision
                    || row.run.key != run.key
                    || row.binding.task.task != run.task
                    || row.binding.task.scope != scope
                    || row.run.phase != RunPhase::DispatchUncertain
                    || row.run.fence != Some(run.fence)
                    || row.binding.selection_sha256() != run.selection_sha256
                    || row.binding.request_sha256 != run.request_sha256
                    || row.run.cancel_requested
                    || row.result.is_some()
                    || row.run.result_id.is_some()
                    || row.termination.is_some()
                {
                    return Err(UNKNOWN);
                }
            }
            if actor.snapshot().map_err(|_| UNKNOWN)?.revision != revision {
                return Err(UNKNOWN);
            }
            if !self.affirmative_while_open(Ok(true))? {
                return Err(UNKNOWN);
            }
            let runs = pending.runs().to_vec();
            let ticket = pending.acknowledge().map_err(|_| UNKNOWN)?;
            if ticket.revision != revision || ticket.runs != runs {
                return Err(UNKNOWN);
            }
            // Worker owns actual terminal settlement. Dropping this observer
            // is not cancellation and never schedules a retry.
            Ok(
                json!({"status":"admitted","workspaceId":scope.workspace.get().to_string(),
                "workspaceEpoch":scope.epoch.get().to_string(),"revision":revision,
                "runs":runs.iter().map(|run|json!({"taskId":run.task.get().to_string(),"runId":run.key.run.get().to_string(),"armRevision":run.arm_revision})).collect::<Vec<_>>()}),
            )
        })();
        if verified.is_err() {
            session.uncertain = true;
        }
        verified
    }
    fn read_wave(&self, payload: ReadWave) -> Result<Value, &'static str> {
        let (scope, revision, ids) = read_tasks(payload)?;
        self.with_catalog(|actor|{
            if !actor.team_wave_supported(revision).map_err(|_|UNAVAILABLE)?{return Err(REFUSED);}
            let mut rows=Vec::with_capacity(ids.len());
            for task in ids{
                let execution=match actor.read_team_execution(scope,revision,task).map_err(|_|UNAVAILABLE)?{
                    Some(row)=>execution_wire(&row)?,None=>Value::Null,
                };
                rows.push(json!({"taskId":task.get().to_string(),"execution":execution}));
            }
            if actor.snapshot().map_err(|_|UNAVAILABLE)?.revision!=revision{return Err(UNAVAILABLE);}
            Ok(json!({"workspaceId":scope.workspace.get().to_string(),"workspaceEpoch":scope.epoch.get().to_string(),"revision":revision,"rows":rows}))
        })
    }
}
#[tauri::command]
pub(crate) async fn send_team_wave(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: SendWave = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "expectedRevision", "tasks"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.send_wave(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn read_team_wave(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ReadWave = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "taskIds",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.read_wave(payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[cfg(test)]
mod tests {
    use super::*;
    fn scope_fixture() -> Scope {
        Scope {
            workspace: pixh_core::WorkspaceId::new(1).unwrap(),
            epoch: pixh_core::WorkspaceEpoch::new(2).unwrap(),
        }
    }
    #[test]
    fn exact_wave_receipts_and_payloads_reject_forged_identity() {
        let parsed:SendWave=serde_json::from_value(json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":9,"tasks":[{"taskId":"3","bindingRevision":5},{"taskId":"4","bindingRevision":6}]})).unwrap();
        let (scope, expected, requests) = wave_requests(parsed).unwrap();
        assert_eq!(scope, scope_fixture());
        let runs = vec![
            pixh_runtime::worker::TeamWaveRunView {
                key: run_key(scope, "7").unwrap(),
                task: requests[0].task,
                arm_revision: 11,
                fence: pixh_core::DispatchFence::from_persisted(1).unwrap(),
                selection_sha256: [1; 32],
                request_sha256: [3; 32],
            },
            pixh_runtime::worker::TeamWaveRunView {
                key: run_key(scope, "8").unwrap(),
                task: requests[1].task,
                arm_revision: 13,
                fence: pixh_core::DispatchFence::from_persisted(2).unwrap(),
                selection_sha256: [2; 32],
                request_sha256: [4; 32],
            },
        ];
        assert!(exact_arm_receipts(scope, expected, &requests, 13, &runs));
        let mut forged = runs.clone();
        forged[1].key = forged[0].key;
        assert!(!exact_arm_receipts(scope, expected, &requests, 13, &forged));
        let mut forged = runs.clone();
        forged[1].arm_revision = 12;
        assert!(!exact_arm_receipts(scope, expected, &requests, 13, &forged));
        let duplicate:ReadWave=serde_json::from_value(json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":9,"taskIds":["3","3"]})).unwrap();
        assert!(read_tasks(duplicate).is_err());
        assert!(serde_json::from_value::<SendWave>(json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":9,"tasks":[{"taskId":"3","bindingRevision":5,"approved":true}]})).is_err());
    }
}
