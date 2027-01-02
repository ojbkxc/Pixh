//! Real native OS phase driver for the explicit C5 worker candidate.
//! Never exposes prompts/decisions to renderer; one already owned actor
//! and ProjectHost, actual window, original worker grant/cancellation.
use super::{HostError, ProjectHost};
use crate::{
    native_consent::{self, NativeDecision, project_tool_presentation},
    native_origin::allowed_main,
    native_project::NativeProject,
};
use pixh_project::CurrentWorkspace;
use pixh_runtime::{
    project_evidence::{NativeProjectOperation, NativeProjectOutcome, NativeProjectPhase},
    worker::NativeRuntimeHandle,
};
use pixh_store::{
    CatalogActor, ProjectProductStage,
    team_domain::{Scope, TaskId},
};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};

fn window_ok(project: &ProjectHost, window: &WebviewWindow) -> Result<(), HostError> {
    project.ensure_open()?;
    if !allowed_main(window)
        || !window.is_visible().unwrap_or(false)
        || !window
            .try_state::<NativeProject>()
            .is_some_and(|owner| owner.owns_project(project))
    {
        return Err(HostError::Refused);
    }
    Ok(())
}

fn current(scope: Scope, revision: u64) -> CurrentWorkspace {
    CurrentWorkspace {
        workspace_id: scope.workspace.get(),
        workspace_epoch: scope.epoch.get(),
        revision,
    }
}
fn run_scope(key: pixh_core::RunKey, revision: u64) -> CurrentWorkspace {
    CurrentWorkspace {
        workspace_id: key.workspace.get(),
        workspace_epoch: key.epoch.get(),
        revision,
    }
}

pub(crate) fn has_grant(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    scope: Scope,
    expected: u64,
) -> bool {
    window_ok(project, window).is_ok()
        && project
            .begin_product_operation(current(scope, expected), || {
                actor.snapshot().map_err(|_| HostError::Unavailable)
            })
            .is_ok()
}

pub(crate) fn start(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    worker: &NativeRuntimeHandle,
    scope: Scope,
    task: TaskId,
    expected: u64,
) -> Result<NativeProjectOperation, HostError> {
    window_ok(project, window)?;
    let lease = project.begin_product_operation(current(scope, expected), || {
        actor.snapshot().map_err(|_| HostError::Unavailable)
    })?;
    window_ok(project, window)?;
    worker
        .start_project_product(scope, task, expected, lease)
        .map_err(|_| HostError::Unavailable)
}

fn ask(
    project: &ProjectHost,
    window: &WebviewWindow,
    text: native_consent::ConsentText,
    operation: &NativeProjectOperation,
    modal_pending: &mut bool,
) -> Result<NativeDecision, HostError> {
    window_ok(project, window)?;
    if operation.is_cancelled() {
        return Err(HostError::Unavailable);
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let deadline = Instant::now() + Duration::from_secs(75);
    *modal_pending = true;
    native_consent::request_dialog(
        window,
        text,
        allowed_main,
        Box::new(move |decision| {
            let _ = tx.send(decision);
        }),
    );
    loop {
        window_ok(project, window)?;
        if Instant::now() >= deadline {
            return Err(HostError::Unavailable);
        }
        // An explicit cancel cannot approve a dialog. If one was already
        // scheduled, however, only its actual callback proves modal drain.
        // Keep the original bounded wait, never open another dialog.
        match rx.recv_timeout(Duration::from_millis(100)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(HostError::Unavailable);
            }
            Ok(decision) => {
                *modal_pending = false;
                window_ok(project, window)?;
                if operation.is_cancelled()
                    || Instant::now() >= deadline
                    || decision == NativeDecision::Unavailable
                {
                    return Err(HostError::Unavailable);
                }
                return Ok(decision);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

fn check_status(
    actor: &CatalogActor,
    key: pixh_core::RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
    expected: ProjectProductStage,
) -> Result<(), HostError> {
    let status = actor
        .project_product_status(key, revision)
        .map_err(|_| HostError::ScopeChanged)?;
    if status.key != key
        || status.revision != revision
        || status.fence != Some(fence)
        || status.stage != expected
        || status.cancel_observed
        || status.revocation_observed
        || status.result_id.is_some()
    {
        return Err(HostError::ScopeChanged);
    }
    Ok(())
}

fn initial_text(
    actor: &CatalogActor,
    scope: Scope,
    task: TaskId,
    expected: u64,
    display: &pixh_runtime::project_evidence::NativeProjectInitialDisplay,
) -> Result<native_consent::ConsentText, HostError> {
    if display.scope != scope || display.task != task || display.revision != expected {
        return Err(HostError::ScopeChanged);
    }
    let context = actor
        .project_product_context(scope, task, expected)
        .map_err(|_| HostError::ScopeChanged)?;
    if context.digest != display.context_sha256
        || context.text.len() != display.content_bytes
        || display.message_count != 1
    {
        return Err(HostError::ScopeChanged);
    }
    let team = actor
        .read_team(scope, expected)
        .map_err(|_| HostError::ScopeChanged)?;
    let task = team
        .tasks
        .iter()
        .find(|row| row.task.id == task)
        .ok_or(HostError::ScopeChanged)?;
    let member = team
        .members
        .iter()
        .find(|member| member.id == context.task.member)
        .ok_or(HostError::ScopeChanged)?;
    project_tool_presentation::initial_product(
        current(scope, expected),
        display,
        &task.task.title,
        &member.name,
        member.id.get(),
        task.task.dependencies.len(),
    )
    .ok_or(HostError::Refused)
}

/// Blocking native task only, never the event-loop thread. Every affirmative
/// response is actual owned OS modal result; no hidden retry, no renderer
/// approval boolean. On any failed review/ownership/timeout this operation
/// drops and cancels its original worker. Only actual terminal evidence is
/// returned; pending actor history is not fabricated as success.
fn drive_phases(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    scope: Scope,
    task: TaskId,
    expected: u64,
    operation: &NativeProjectOperation,
    modal_pending: &mut bool,
) -> Result<(usize, Option<(pixh_core::RunKey, pixh_core::DispatchFence)>), HostError> {
    window_ok(project, window)?;
    // Initial + local + disclosure are independently verified; exact phase
    // order is enforced here as well as by the original worker.
    let mut phase_index = 0;
    let mut run = None;
    loop {
        window_ok(project, window)?;
        let phase = operation
            .next_phase(Duration::from_secs(40))
            .map_err(|_| HostError::Unavailable)?;
        let Some(phase) = phase else {
            break;
        };
        window_ok(project, window)?;
        match (phase_index, phase) {
            (0, NativeProjectPhase::InitialConsent(prompt)) => {
                let text = initial_text(actor, scope, task, expected, prompt.display())?;
                let result = ask(project, window, text, operation, modal_pending)?;
                // Re-read exact context after actual OS answer. Never ask
                // a stale or unrelated prompt to authorize another request.
                initial_text(actor, scope, task, expected, prompt.display())?;
                match result {
                    NativeDecision::Approved => prompt.approve_by_native(),
                    NativeDecision::Denied => prompt.deny_by_native(),
                    NativeDecision::Unavailable => return Err(HostError::Unavailable),
                }
                .map_err(|_| HostError::Unavailable)?;
            }
            (1, NativeProjectPhase::InitialAdmission(ack)) => {
                let key = ack.key();
                if key.workspace != scope.workspace || key.epoch != scope.epoch {
                    return Err(HostError::ScopeChanged);
                }
                check_status(
                    actor,
                    key,
                    ack.fence(),
                    ack.revision(),
                    ProjectProductStage::InitialArmedUnsettled,
                )?;
                run = Some((key, ack.fence()));
                ack.acknowledge_by_native()
                    .map_err(|_| HostError::Unavailable)?;
            }
            (2, NativeProjectPhase::LocalConsent(prompt)) => {
                let challenge = prompt.challenge();
                if run != Some((challenge.key(), challenge.fence())) {
                    return Err(HostError::ScopeChanged);
                }
                check_status(
                    actor,
                    challenge.key(),
                    challenge.fence(),
                    challenge.revision(),
                    ProjectProductStage::ToolRequestRecorded,
                )?;
                let text = project_tool_presentation::local(
                    run_scope(challenge.key(), challenge.revision()),
                    challenge.admission(),
                    challenge.call(),
                )
                .ok_or(HostError::Refused)?;
                let decision = ask(project, window, text, operation, modal_pending)?;
                check_status(
                    actor,
                    challenge.key(),
                    challenge.fence(),
                    challenge.revision(),
                    ProjectProductStage::ToolRequestRecorded,
                )?;
                match decision {
                    NativeDecision::Approved => prompt.approve_by_native(),
                    NativeDecision::Denied => prompt.deny_by_native(),
                    NativeDecision::Unavailable => return Err(HostError::Unavailable),
                }
                .map_err(|_| HostError::Unavailable)?;
            }
            (3, NativeProjectPhase::DisclosureConsent(prompt)) => {
                let view = prompt.review().view();
                if run != Some((view.key, view.fence)) {
                    return Err(HostError::ScopeChanged);
                }
                check_status(
                    actor,
                    view.key,
                    view.fence,
                    view.revision,
                    ProjectProductStage::LocalResultRecorded,
                )?;
                let text = project_tool_presentation::disclose_product(
                    run_scope(view.key, view.revision),
                    prompt.review(),
                )
                .ok_or(HostError::Refused)?;
                let decision = ask(project, window, text, operation, modal_pending)?;
                check_status(
                    actor,
                    view.key,
                    view.fence,
                    view.revision,
                    ProjectProductStage::LocalResultRecorded,
                )?;
                match decision {
                    NativeDecision::Approved => prompt.approve_by_native(),
                    NativeDecision::Denied => prompt.deny_by_native(),
                    NativeDecision::Unavailable => return Err(HostError::Unavailable),
                }
                .map_err(|_| HostError::Unavailable)?;
            }
            (4, NativeProjectPhase::ContinuationAdmission(ack)) => {
                if run != Some((ack.key(), ack.fence())) {
                    return Err(HostError::ScopeChanged);
                }
                check_status(
                    actor,
                    ack.key(),
                    ack.fence(),
                    ack.revision(),
                    ProjectProductStage::DisclosureArmed,
                )?;
                ack.acknowledge_by_native()
                    .map_err(|_| HostError::Unavailable)?;
            }
            _ => return Err(HostError::Refused),
        }
        phase_index += 1;
    }
    Ok((phase_index, run))
}

pub(crate) struct DriveResult {
    pub(crate) drained: bool,
    pub(crate) outcome: Result<NativeProjectOutcome, HostError>,
}

/// Always drain the exact operation on a failed native phase. Only an
/// actual delivered completion proves the worker released its grant lease.
/// Timeout/loss is distinct and the native session must retain its gate.
pub(crate) fn drive(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    scope: Scope,
    task: TaskId,
    expected: u64,
    operation: NativeProjectOperation,
) -> DriveResult {
    let mut modal_pending = false;
    let phases = drive_phases(
        project,
        actor,
        window,
        scope,
        task,
        expected,
        &operation,
        &mut modal_pending,
    );
    if phases.is_err() {
        operation.cancel();
    }
    let completion = operation.wait_completion(Duration::from_secs(35));
    let drained = completion.is_ok();
    let outcome = match (phases, completion) {
        (_, Ok(Ok(NativeProjectOutcome::CancelledBeforeAdmission)))
            if operation.explicit_cancel_requested()
                && !modal_pending
                && window_ok(project, window).is_ok()
                && matches!(
                    actor.project_product_task_status(scope, task, expected),
                    Ok(None)
                ) =>
        {
            Ok(NativeProjectOutcome::CancelledBeforeAdmission)
        }
        (Ok((phase_index, run)), Ok(Ok(outcome))) => {
            validate_outcome(project, actor, window, phase_index, run, outcome)
        }
        (Err(error), _) => Err(error),
        _ => Err(HostError::Unavailable),
    };
    DriveResult { drained, outcome }
}

fn validate_outcome(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    phase_index: usize,
    run: Option<(pixh_core::RunKey, pixh_core::DispatchFence)>,
    outcome: NativeProjectOutcome,
) -> Result<NativeProjectOutcome, HostError> {
    window_ok(project, window)?;
    match &outcome {
        NativeProjectOutcome::DeniedBeforeAdmission if phase_index == 1 && run.is_none() => (),
        NativeProjectOutcome::ClosedUnknown { key, revision }
            if matches!(phase_index, 3 | 4)
                && run.is_some_and(|(owned, fence)| {
                    owned == *key
                        && actor
                            .project_product_status(*key, *revision)
                            .is_ok_and(|status| {
                                status.fence == Some(fence)
                                    && status.stage == ProjectProductStage::ClosedUnknown
                                    && status.result_id.is_none()
                            })
                }) => {}
        NativeProjectOutcome::Terminal(receipt)
            if phase_index == 5 && run == Some((receipt.key, receipt.fence)) =>
        {
            let status = actor
                .project_product_status(receipt.key, receipt.revision)
                .map_err(|_| HostError::Unavailable)?;
            let terminal_matches = match receipt.status {
                pixh_store::ProjectContinuationTerminalStatus::Completed { result_id, .. } => {
                    status.stage == ProjectProductStage::Completed
                        && status.result_id == Some(result_id)
                }
                pixh_store::ProjectContinuationTerminalStatus::ClosedUnknown { .. } => {
                    status.stage == ProjectProductStage::ClosedUnknown && status.result_id.is_none()
                }
            };
            if status.fence != Some(receipt.fence) || !terminal_matches {
                return Err(HostError::Unavailable);
            }
        }
        _ => return Err(HostError::Unavailable),
    }
    Ok(outcome)
}
