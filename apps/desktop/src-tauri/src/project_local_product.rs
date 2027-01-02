//! Native-only C5 local tool owner. The same app's sole CatalogActor and
//! ProjectHost are supplied by the native runtime owner, not the renderer.
//! This module has no IPC registration, capability publication or defaults.
use super::{HostError, ProjectHost, ScopeKey, VerifiedLiveProjectGrant};
use crate::{
    native_consent::{self, NativeDecision, project_tool_presentation},
    native_origin::allowed_main,
    native_project::NativeProject,
};
use pixh_core::RunKey;
use pixh_project::{AccessRequest, CurrentWorkspace, ProjectGrant};
use pixh_provider::registry::project_evidence::{
    VerifiedInitialToolRequest, product_wire::ProductContinuationCandidate,
};
use pixh_provider::transport::Cancellation;
use pixh_store::{
    ActualProjectLocalReadResult, CatalogActor, ProjectDisclosurePreparationTicket,
    ProjectDisclosureProductReview, ProjectDisclosureProductStep, ProjectInitialProductTicket,
    ProjectLocalProductChallenge, ProjectLocalProductDecisionOutcome, ProjectLocalResultReady,
};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};

fn require_running(cancel: &Cancellation) -> Result<(), HostError> {
    if cancel.is_cancelled() {
        Err(HostError::Unavailable)
    } else {
        Ok(())
    }
}
fn current(key: RunKey, revision: u64) -> CurrentWorkspace {
    CurrentWorkspace {
        workspace_id: key.workspace.get(),
        workspace_epoch: key.epoch.get(),
        revision,
    }
}
fn actual_access<'g>(
    verified: &'g VerifiedLiveProjectGrant<'_>,
    actor: &CatalogActor,
) -> Result<(&'g ProjectGrant, AccessRequest), HostError> {
    let current = verified.current_scope();
    let key = ScopeKey {
        workspace_id: current.workspace_id,
        workspace_epoch: current.workspace_epoch,
        expected_revision: current.revision,
    };
    let mut snapshot = || actor.snapshot().map_err(|_| HostError::Unavailable);
    let selected = verified.host.current_scope(key, &mut snapshot)?;
    let active = ProjectHost::active(&verified.session, verified.grant_id(), selected)?;
    let access = active.access(selected);
    let observed = active
        .handle
        .observe_live_protected_scope(selected, access)?;
    if active.acquired_revision != Some(verified.acquired_revision())
        || observed.grant_id() != verified.grant_id()
        || observed.acquired_revision() != verified.acquired_revision()
        || observed.scope_sha256() != verified.scope_sha256()
        || observed.current_scope() != current
    {
        return Err(HostError::ScopeChanged);
    }
    active.handle.revalidate_native_candidate()?;
    verified.host.current_scope(key, &mut snapshot)?;
    verified.host.ensure_open()?;
    Ok((&active.handle, access))
}
fn guard<'g>(
    project: &'g ProjectHost,
    actor: &CatalogActor,
    expected: CurrentWorkspace,
) -> Result<VerifiedLiveProjectGrant<'g>, HostError> {
    project.verify_current_live_grant(expected, || {
        actor.snapshot().map_err(|_| HostError::Unavailable)
    })
}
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
fn review_exact(
    project: &ProjectHost,
    actor: &CatalogActor,
    challenge: &ProjectLocalProductChallenge,
) -> Result<native_consent::ConsentText, HostError> {
    let selected = current(challenge.key(), challenge.revision());
    let held = guard(project, actor, selected)?;
    let (grant, access) = actual_access(&held, actor)?;
    let observed = grant.observe_live_protected_scope(selected, access)?;
    actor
        .check_project_local_product_review(&observed, challenge)
        .map_err(|_| HostError::ScopeChanged)?;
    // No project content in this prompt, only the exact bounded relative
    // path and operation from the actor-issued provider evidence.
    project_tool_presentation::local(selected, challenge.admission(), challenge.call())
        .ok_or(HostError::Refused)
}

fn native_decision(
    project: &ProjectHost,
    window: &WebviewWindow,
    text: native_consent::ConsentText,
    cancel: &Cancellation,
) -> Result<NativeDecision, HostError> {
    let (tx, rx) = mpsc::sync_channel(1);
    require_running(cancel)?;
    native_consent::request_dialog(
        window,
        text,
        allowed_main,
        Box::new(move |decision| {
            let _ = tx.send(decision);
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(80);
    let decision = loop {
        window_ok(project, window)?;
        require_running(cancel)?;
        if Instant::now() >= deadline {
            return Err(HostError::Unavailable);
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(NativeDecision::Approved) => break NativeDecision::Approved,
            Ok(NativeDecision::Denied) => break NativeDecision::Denied,
            Ok(NativeDecision::Unavailable) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(HostError::Unavailable);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    };
    if Instant::now() >= deadline {
        return Err(HostError::Unavailable);
    }
    window_ok(project, window)?;
    require_running(cancel)?;
    Ok(decision)
}

/// Called only on the native runtime owner after its actual provider tool
/// response has been verified; never from a renderer or model text alone.
pub(crate) fn request_local_review(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    ticket: ProjectInitialProductTicket,
    evidence: VerifiedInitialToolRequest,
    cancel: &Cancellation,
) -> Result<ProjectLocalProductChallenge, HostError> {
    require_running(cancel)?;
    window_ok(project, window)?;
    let selected = current(ticket.key(), ticket.revision());
    let challenge = {
        let held = guard(project, actor, selected)?;
        let (grant, access) = actual_access(&held, actor)?;
        let observed = grant.observe_live_protected_scope(selected, access)?;
        require_running(cancel)?;
        actor
            .request_project_local_product(&observed, ticket, evidence)
            .map_err(|_| HostError::Unavailable)?
    };
    // The exact new Requested revision now owns a new challenge. If the
    // grant or current window disappeared, drop the only challenge. Do
    // not retry tag24 or synthesize a local approval.
    window_ok(project, window)?;
    review_exact(project, actor, &challenge)?;
    require_running(cancel)?;
    Ok(challenge)
}

/// Blocking native owner task only (same spawn_blocking pattern as model
/// consent); never the UI thread. No caller-provided approval boolean.
/// No grant mutex held while the OS dialog is displayed: reacquire the
/// SAME acquisition/descriptor and exact actor challenge after the reply.
/// Closing, changed scope, timeout or lost dialog reply admits nothing.
pub(crate) fn review_local_operation(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    challenge: ProjectLocalProductChallenge,
    cancel: &Cancellation,
) -> Result<ProjectLocalProductDecisionOutcome, HostError> {
    require_running(cancel)?;
    window_ok(project, window)?;
    let text = review_exact(project, actor, &challenge)?;
    let decision = native_decision(project, window, text, cancel)?;
    require_running(cancel)?;
    window_ok(project, window)?;
    let selected = current(challenge.key(), challenge.revision());
    let held = guard(project, actor, selected)?;
    let (grant, access) = actual_access(&held, actor)?;
    let observed = grant.observe_live_protected_scope(selected, access)?;
    // After an affirmative OS result the exact same retained challenge must
    // still be current and unexpired. Denial is allowed to close only the
    // same exact live Requested state; no local access is authorized.
    let decision = match decision {
        NativeDecision::Approved => {
            actor
                .check_project_local_product_review(&observed, &challenge)
                .map_err(|_| HostError::ScopeChanged)?;
            window_ok(project, window)?;
            require_running(cancel)?;
            challenge.approve_by_native()
        }
        NativeDecision::Denied => challenge.deny_by_native(),
        NativeDecision::Unavailable => return Err(HostError::Unavailable),
    };
    require_running(cancel)?;
    actor
        .decide_project_local_product(&observed, decision)
        .map_err(|_| HostError::Unavailable)
}

/// Native owner consumes exactly the fresh tag25 arm after actual native
/// approval, under the held same active project grant. Only the trusted
/// store kernel can mint the opaque result for future tag26. No other
/// project read path or caller text can substitute; unknown never retries.
pub(crate) fn execute_local_operation_once(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    outcome: ProjectLocalProductDecisionOutcome,
    cancel: &Cancellation,
) -> Result<ActualProjectLocalReadResult, HostError> {
    require_running(cancel)?;
    window_ok(project, window)?;
    let ProjectLocalProductDecisionOutcome::Admitted(arm) = outcome else {
        return Err(HostError::Refused);
    };
    let selected = current(arm.key(), arm.revision());
    let held = guard(project, actor, selected)?;
    let (grant, access) = actual_access(&held, actor)?;
    let result = actor
        .execute_project_local_product_once(grant, selected, access, *arm, cancel)
        .map_err(|_| HostError::Unavailable)?;
    // This read does not append a result yet. Revalidate current selected
    // actor, same native owner and actual grant one more time; discard on
    // failure. Separate tag26 and disclosure consent remain required.
    actual_access(&held, actor)?;
    window_ok(project, window)?;
    require_running(cancel)?;
    Ok(result)
}

/// Store the actual one-shot protected result. No raw body ingress.
pub(crate) fn record_local_result(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    result: ActualProjectLocalReadResult,
    cancel: &Cancellation,
) -> Result<ProjectLocalResultReady, HostError> {
    require_running(cancel)?;
    window_ok(project, window)?;
    let selected = current(result.key(), result.revision());
    let held = guard(project, actor, selected)?;
    let (grant, access) = actual_access(&held, actor)?;
    require_running(cancel)?;
    let ready = actor
        .record_project_local_result_product(grant, selected, access, result)
        .map_err(|_| HostError::Unavailable)?;
    require_running(cancel)?;
    window_ok(project, window)?;
    Ok(ready)
}

/// The actual existing worker prepared the exact continuation but has not
/// sent it. Only the same actor and active project grant may issue review.
pub(crate) fn preview_disclosure(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    ticket: ProjectDisclosurePreparationTicket,
    candidate: ProductContinuationCandidate,
    cancel: &Cancellation,
) -> Result<ProjectDisclosureProductReview, HostError> {
    require_running(cancel)?;
    window_ok(project, window)?;
    let selected = current(ticket.key(), ticket.revision());
    let held = guard(project, actor, selected)?;
    let (grant, access) = actual_access(&held, actor)?;
    let review = actor
        .preview_project_disclosure_product(grant, selected, access, ticket, candidate)
        .map_err(|_| HostError::Unavailable)?;
    require_running(cancel)?;
    window_ok(project, window)?;
    Ok(review)
}

fn review_disclosure_grant(
    held: &VerifiedLiveProjectGrant<'_>,
    review: &ProjectDisclosureProductReview,
) -> Result<(), HostError> {
    let (admission, _, _) = review.native_records();
    if admission.grant.grant_id != held.grant_id()
        || admission.grant.revision != held.acquired_revision()
        || admission.grant.scope_sha256 != held.scope_sha256()
    {
        return Err(HostError::ScopeChanged);
    }
    Ok(())
}

/// A second independent owned OS dialog shows the entire exact canonical
/// result and destination. No truncation, renderer-supplied body or approve
/// boolean. This owner must be invoked on the native blocking task, never
/// on the UI event loop. Grant mutex released during dialog, revalidated
/// before the sole positive tag27 or exact denial; no continuation sent here.
pub(crate) fn review_disclosure_operation(
    project: &ProjectHost,
    actor: &CatalogActor,
    window: &WebviewWindow,
    review: ProjectDisclosureProductReview,
    cancel: &Cancellation,
) -> Result<ProjectDisclosureProductStep, HostError> {
    require_running(cancel)?;
    window_ok(project, window)?;
    let selected = current(review.view().key, review.view().revision);
    let text = {
        let held = guard(project, actor, selected)?;
        actual_access(&held, actor)?;
        review_disclosure_grant(&held, &review)?;
        project_tool_presentation::disclose_product(selected, &review).ok_or(HostError::Refused)?
    };
    let decision = native_decision(project, window, text, cancel)?;
    require_running(cancel)?;
    window_ok(project, window)?;
    let held = guard(project, actor, selected)?;
    let (grant, access) = actual_access(&held, actor)?;
    review_disclosure_grant(&held, &review)?;
    let decision = match decision {
        NativeDecision::Approved => review.approve_by_host(),
        NativeDecision::Denied => review.deny_by_host(),
        NativeDecision::Unavailable => return Err(HostError::Unavailable),
    };
    require_running(cancel)?;
    // Actor repeats exact durable candidate/slot, live grant, deadline and
    // cancellation comparison; only a fresh receipt returns an arm.
    actor
        .decide_project_disclosure_product(grant, selected, access, decision)
        .map_err(|_| HostError::Unavailable)
}
