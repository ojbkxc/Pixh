//! Private literal-loopback team execution rehearsal. No Tauri IPC, default
//! product activation, arbitrary provider destination, tool access or replay.
//! The trusted fixture explicitly consumes its actual provider challenge.
//! This is not an OS consent adapter or production agent authority.
use crate::{RuntimeError, execution_binding};
use pixh_core::{Intent, RunPhase};
use pixh_provider::{
    profile::CredentialStatus,
    registry::{ProfileVersion, ProviderRegistry, execution::DispatchConsentChallenge},
    transport::{Cancellation, Delivery, Transport},
};
use pixh_store::{
    CatalogActor, Disposition, ModelEndReason, ModelSelection, TeamArmRecord, TeamExecutionBinding,
    TeamExecutionReadback, TeamFencedTarget, TeamSettlement,
    team_domain::{Scope, TaskId},
};
use serde_json::json;

pub(crate) use pixh_store::TeamRequestContext as Context;

pub(crate) fn context(
    actor: &CatalogActor,
    scope: Scope,
    task_id: TaskId,
    revision: u64,
) -> Result<Context, RuntimeError> {
    context_with_lookup(actor, scope, task_id, revision, |id| {
        actor.team_execution_read_fixture(scope, revision, id)
    })
}
pub(crate) fn context_with_lookup(
    actor: &CatalogActor,
    scope: Scope,
    task_id: TaskId,
    revision: u64,
    lookup: impl FnMut(TaskId) -> Result<Option<TeamExecutionReadback>, pixh_store::StoreError>,
) -> Result<Context, RuntimeError> {
    let snapshot = actor.read_team(scope, revision)?;
    pixh_store::team_request_context(&snapshot, scope, task_id, revision, lookup).map_err(|error| {
        match error {
            pixh_store::StoreError::InvalidInput => RuntimeError::BindingMismatch,
            pixh_store::StoreError::Bound => RuntimeError::ContextBound,
            other => other.into(),
        }
    })
}

/// Move-only request from this registry and exact committed queue binding.
/// No constructor other than the bounded actual fixture preparation.
pub struct TeamRehearsalDraft<'a> {
    actor: &'a CatalogActor,
    registry: &'a ProviderRegistry,
    challenge: DispatchConsentChallenge,
    binding: TeamExecutionBinding,
    queued_revision: u64,
}

impl TeamRehearsalDraft<'_> {
    pub fn binding(&self) -> &TeamExecutionBinding {
        &self.binding
    }
    pub fn queued_revision(&self) -> u64 {
        self.queued_revision
    }
}

fn exact_fixture_destination(
    registry: &ProviderRegistry,
    challenge: &DispatchConsentChallenge,
) -> Result<(), RuntimeError> {
    let view = registry.dispatch_consent_view(challenge)?;
    if view.scheme() != "http"
        || view.host() != "127.0.0.1"
        || view.port() == 0
        || view.path() != "/v1/chat/completions"
        || view.credential_status() != CredentialStatus::Anonymous
    {
        return Err(RuntimeError::BindingMismatch);
    }
    Ok(())
}

/// Actual provider prepares exact text but cannot transmit it. Only the
/// private synthetic caller may approve this draft via the next function.
pub fn prepare_fixture<'a>(
    actor: &'a CatalogActor,
    registry: &'a ProviderRegistry,
    scope: Scope,
    task: TaskId,
    expected: u64,
    profile: ProfileVersion,
) -> Result<TeamRehearsalDraft<'a>, RuntimeError> {
    let context = context(actor, scope, task, expected)?;
    let summary = registry.summary(profile.id())?;
    if summary.version != profile || summary.credential_status != CredentialStatus::Anonymous {
        return Err(RuntimeError::BindingMismatch);
    }
    let request = json!({"model":summary.model.as_str(),"stream":true,"n":1,
        "messages":[{"role":"user","content":context.text}]});
    let challenge =
        registry.dispatch_consent_challenge(profile, context.digest, summary.model, request)?;
    exact_fixture_destination(registry, &challenge)?;
    let (selection, request_sha256) = {
        let view = registry.dispatch_consent_view(&challenge)?;
        (
            ModelSelection {
                profile_id: view.profile_version().id().get(),
                profile_revision: view.profile_version().revision(),
                model: view.model().as_str().to_owned(),
                context_sha256: view.context_sha256(),
            },
            view.request_sha256(),
        )
    };
    let (receipt, binding) =
        actor.team_queue_fixture(expected, context.task, selection, request_sha256)?;
    if receipt.disposition != Disposition::Committed
        || receipt.intent.is_some()
        || expected.checked_add(1) != Some(receipt.revision)
    {
        return Err(RuntimeError::BindingMismatch);
    }
    Ok(TeamRehearsalDraft {
        actor,
        registry,
        challenge,
        binding,
        queued_revision: receipt.revision,
    })
}

/// Explicit synthetic approval seam. No OS authorization claim. The exact
/// challenge is consumed once; no request is made unless the sole actor
/// durably arms this specific binding and readback confirms its fence.
/// Any error before fresh arm acknowledgement drops the preparation.
pub async fn execute_confirmed_fixture(
    transport: &Transport,
    cancellation: &Cancellation,
    draft: TeamRehearsalDraft<'_>,
) -> Result<TeamExecutionReadback, RuntimeError> {
    let TeamRehearsalDraft {
        actor,
        registry,
        challenge,
        binding,
        queued_revision,
    } = draft;
    let scope = binding.task.scope;
    let task = binding.task.task;
    let current = context(actor, scope, task, queued_revision)?;
    if current.task != binding.task || current.digest != binding.selection.context_sha256 {
        return Err(RuntimeError::BindingMismatch);
    }
    exact_fixture_destination(registry, &challenge)?;
    let prepared = registry.confirm_dispatch_by_host(challenge)?;
    if !execution_binding::matches_prepared(&binding.selection, binding.request_sha256, &prepared) {
        return Err(RuntimeError::BindingMismatch);
    }
    let queued = actor
        .team_execution_read_fixture(scope, queued_revision, task)?
        .ok_or(RuntimeError::BindingMismatch)?;
    if queued.binding != binding
        || queued.run.phase != RunPhase::Queued
        || queued.run.fence.is_some()
        || queued.run.cancel_requested
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let receipt = actor.team_arm_fixture(
        queued_revision,
        TeamArmRecord {
            key: binding.key,
            task,
            approval_revision: queued_revision,
            workspace_revision: queued.workspace_revision,
            selection_sha256: binding.selection_sha256(),
            request_sha256: binding.request_sha256,
        },
    )?;
    let Some(Intent::Launch { key, fence }) = receipt.intent else {
        return Err(RuntimeError::BindingMismatch);
    };
    if receipt.disposition != Disposition::Committed
        || key != binding.key
        || queued_revision.checked_add(1) != Some(receipt.revision)
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let armed = actor
        .team_execution_read_fixture(scope, receipt.revision, task)?
        .ok_or(RuntimeError::BindingMismatch)?;
    if armed.binding != binding
        || armed.run.phase != RunPhase::DispatchUncertain
        || armed.run.fence != Some(fence)
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let target = TeamFencedTarget::from_binding(&binding, fence);
    let settlement = if armed.run.cancel_requested || cancellation.is_cancelled() {
        TeamSettlement::End {
            target,
            reason: ModelEndReason::NotAttempted,
        }
    } else {
        match registry.execute(prepared, transport, cancellation).await {
            Ok(evidence)
                if execution_binding::matches_completion(
                    registry,
                    &binding.selection,
                    binding.request_sha256,
                    &evidence,
                ) =>
            {
                TeamSettlement::Complete {
                    target,
                    body: evidence.into_body(),
                }
            }
            Ok(_) => TeamSettlement::End {
                target,
                reason: ModelEndReason::RemoteOutcomeUnknown,
            },
            Err(error) => TeamSettlement::End {
                target,
                reason: match error.delivery {
                    Delivery::NotAttempted => ModelEndReason::NotAttempted,
                    Delivery::MayHaveReachedProvider => ModelEndReason::RemoteOutcomeUnknown,
                },
            },
        }
    };
    // Only a fresh exact actor readback may decide local settlement. A
    // changed/cancelled run cannot turn confirmed bytes into accepted work.
    let revision = actor.snapshot()?.revision;
    let latest = actor
        .team_execution_read_fixture(scope, revision, task)?
        .ok_or(RuntimeError::BindingMismatch)?;
    if latest.binding != binding
        || latest.run.fence != Some(fence)
        || latest.run.phase != RunPhase::DispatchUncertain
    {
        return Err(RuntimeError::UnconfirmedCompletion);
    }
    let settlement =
        if latest.run.cancel_requested && matches!(&settlement, TeamSettlement::Complete { .. }) {
            TeamSettlement::End {
                target,
                reason: ModelEndReason::RemoteOutcomeUnknown,
            }
        } else {
            settlement
        };
    let committed = actor.team_settle_fixture(revision, settlement)?;
    if committed.intent.is_some() || revision.checked_add(1) != Some(committed.revision) {
        return Err(RuntimeError::UnconfirmedCompletion);
    }
    let result = actor
        .team_execution_read_fixture(scope, committed.revision, task)?
        .ok_or(RuntimeError::UnconfirmedCompletion)?;
    if result.binding != binding
        || result.run.phase != RunPhase::Closed
        || result.run.fence != Some(fence)
        || (result.result.is_some() == result.termination.is_some())
        || result.run.result_id != result.result.as_ref().map(|r| r.id)
    {
        return Err(RuntimeError::UnconfirmedCompletion);
    }
    Ok(result)
}
