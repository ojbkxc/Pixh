//! Native worker-owned prepared team task. The shared team context builder
//! uses exact durable task, member and accepted dependency results. No direct
//! renderer authority, separate registry, fake transcript or automatic retry.
use crate::{
    RuntimeError, execution_binding,
    team_rehearsal::{Context, context_with_lookup},
};
use pixh_core::{Intent, RunPhase};
use pixh_provider::{
    profile::CredentialStatus,
    registry::{
        ProfileVersion, ProviderRegistry,
        execution::{DispatchConsentChallenge, PreparedExecution},
    },
    transport::{Cancellation, Delivery, Transport},
};
use pixh_store::{
    CatalogActor, CommitReceipt, Disposition, ModelEndReason, ModelSelection,
    TeamExecutionReadback, TeamFencedTarget, TeamMemberProfileBinding, TeamSettlement,
    TeamTaskExpectation,
    team_domain::{Scope, TaskId},
};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeamConsentRequest {
    pub scope: Scope,
    pub task: TaskId,
    pub expected_revision: u64,
    pub binding_revision: u64,
}

/// Native-only display; contains no credential or arbitrary renderer payload.
pub struct TeamConsentDisplay {
    pub request: TeamConsentRequest,
    pub member_id: pixh_store::team_domain::MemberId,
    pub task_title: String,
    pub member_name: String,
    pub dependency_count: usize,
    pub profile: ProfileVersion,
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub model: String,
    pub context_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
    pub content_bytes: usize,
}

pub(crate) struct TeamPreparation {
    request: TeamConsentRequest,
    task: TeamTaskExpectation,
    configured: TeamMemberProfileBinding,
    selection: ModelSelection,
    request_sha256: [u8; 32],
    challenge: DispatchConsentChallenge,
}

fn context(
    actor: &CatalogActor,
    scope: Scope,
    task: TaskId,
    revision: u64,
) -> Result<Context, RuntimeError> {
    // Product dependency readback never goes through the v5-only rehearsal
    // actor gate. The same exact pure context builder remains authoritative.
    context_with_lookup(actor, scope, task, revision, |id| {
        actor.read_team_execution(scope, revision, id)
    })
}

pub(crate) fn prepare(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    request: TeamConsentRequest,
    catalog_revision: u64,
    profile: pixh_store::ProviderVersion,
) -> Result<(TeamPreparation, TeamConsentDisplay), RuntimeError> {
    let setup = actor.team_execution_setup_state()?;
    if setup.revision != request.expected_revision
        || !setup.team_enabled
        || !setup.execution_storage
        || !setup.execution_enabled
        || !setup.runtime_enabled
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let snapshot = actor.snapshot()?;
    if snapshot.revision != request.expected_revision
        || snapshot.runs.iter().any(|run| run.phase != "closed")
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let context = context(
        actor,
        request.scope,
        request.task,
        request.expected_revision,
    )?;
    if actor
        .read_team_execution(request.scope, request.expected_revision, request.task)?
        .is_some()
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let configured = actor
        .team_member_profiles(request.scope, request.expected_revision)?
        .into_iter()
        .find(|b| b.member == context.task.member && b.binding_revision == request.binding_revision)
        .ok_or(RuntimeError::BindingMismatch)?;
    if configured.member_revision != context.task.member_revision
        || configured.provider_catalog_revision != catalog_revision
        || configured.profile != profile
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let metadata = actor.enabled_provider_metadata(catalog_revision, profile)?;
    let summary = registry
        .list()
        .into_iter()
        .find(|s| s.version.id().get() == profile.id && s.version.revision() == profile.revision)
        .ok_or(RuntimeError::BindingMismatch)?;
    if summary.model.as_str() != configured.model
        || metadata.model() != configured.model
        || !matches!(
            summary.credential_status,
            CredentialStatus::Anonymous | CredentialStatus::Ready
        )
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let request_json = json!({"model":summary.model.as_str(),"stream":true,"n":1,
        "messages":[{"role":"user","content":context.text}]});
    let challenge = registry.dispatch_consent_challenge(
        summary.version,
        context.digest,
        summary.model,
        request_json,
    )?;
    let view = registry.dispatch_consent_view(&challenge)?;
    let selection = ModelSelection {
        profile_id: profile.id,
        profile_revision: profile.revision,
        model: view.model().as_str().to_owned(),
        context_sha256: view.context_sha256(),
    };
    let request_sha256 = view.request_sha256();
    let team = actor.read_team(request.scope, request.expected_revision)?;
    let task_row = team
        .tasks
        .iter()
        .find(|row| row.task.id == request.task)
        .ok_or(RuntimeError::BindingMismatch)?;
    let member = team
        .members
        .iter()
        .find(|row| row.id == context.task.member)
        .ok_or(RuntimeError::BindingMismatch)?;
    let display = TeamConsentDisplay {
        request,
        member_id: member.id,
        task_title: task_row.task.title.clone(),
        member_name: member.name.clone(),
        dependency_count: task_row.task.dependencies.len(),
        profile: view.profile_version(),
        scheme: view.scheme().to_owned(),
        host: view.host().to_owned(),
        port: view.port(),
        path: view.path().to_owned(),
        model: selection.model.clone(),
        context_sha256: selection.context_sha256,
        request_sha256,
        content_bytes: view.content_bytes(),
    };
    Ok((
        TeamPreparation {
            request,
            task: context.task,
            configured,
            selection,
            request_sha256,
            challenge,
        },
        display,
    ))
}

#[cfg(feature = "native-team-wave-rehearsal")]
pub(crate) fn confirm_wave_entry(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    draft: TeamPreparation,
) -> Result<pixh_store::TeamWaveEntry, RuntimeError> {
    let current = context(
        actor,
        draft.request.scope,
        draft.request.task,
        draft.request.expected_revision,
    )?;
    if current.task != draft.task || current.digest != draft.selection.context_sha256 {
        return Err(RuntimeError::BindingMismatch);
    }
    let prepared = registry.confirm_dispatch_by_host(draft.challenge)?;
    if !prepared.belongs_to(registry)
        || !execution_binding::matches_prepared(&draft.selection, draft.request_sha256, &prepared)
    {
        return Err(RuntimeError::BindingMismatch);
    }
    Ok(pixh_store::TeamWaveEntry {
        task: draft.request.task,
        configured: draft.configured,
        prepared,
    })
}

pub(crate) struct ActiveTeam<'a> {
    actor: &'a CatalogActor,
    registry: &'a ProviderRegistry,
    transport: &'a Transport,
    prepared: PreparedExecution,
    pub(crate) admission: CommitReceipt,
    pub(crate) armed: TeamExecutionReadback,
    pub(crate) target: TeamFencedTarget,
}

pub(crate) fn admit<'a>(
    actor: &'a CatalogActor,
    registry: &'a ProviderRegistry,
    transport: &'a Transport,
    draft: TeamPreparation,
) -> Result<ActiveTeam<'a>, RuntimeError> {
    let current = context(
        actor,
        draft.request.scope,
        draft.request.task,
        draft.request.expected_revision,
    )?;
    if current.task != draft.task || current.digest != draft.selection.context_sha256 {
        return Err(RuntimeError::BindingMismatch);
    }
    let prepared = registry.confirm_dispatch_by_host(draft.challenge)?;
    if !execution_binding::matches_prepared(&draft.selection, draft.request_sha256, &prepared) {
        return Err(RuntimeError::BindingMismatch);
    }
    let (admission, armed) = actor.admit_team_execution(
        draft.request.expected_revision,
        draft.task,
        draft.configured,
        draft.selection,
        draft.request_sha256,
    )?;
    let Some(Intent::Launch { key, fence }) = admission.intent else {
        return Err(RuntimeError::BindingMismatch);
    };
    if admission.disposition != Disposition::Committed
        || key != armed.binding.key
        || draft.request.expected_revision.checked_add(2) != Some(admission.revision)
        || armed.revision != admission.revision
        || armed.run.fence != Some(fence)
        || armed.run.phase != RunPhase::DispatchUncertain
        || armed.run.cancel_requested
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let target = TeamFencedTarget::from_binding(&armed.binding, fence);
    Ok(ActiveTeam {
        actor,
        registry,
        transport,
        prepared,
        admission,
        armed,
        target,
    })
}

pub(crate) fn settle(
    actor: &CatalogActor,
    armed: &TeamExecutionReadback,
    target: TeamFencedTarget,
    settlement: TeamSettlement,
) -> Result<TeamExecutionReadback, RuntimeError> {
    let revision = actor.snapshot()?.revision;
    let current = actor
        .read_team_execution(armed.binding.task.scope, revision, target.task)?
        .ok_or(RuntimeError::UnconfirmedCompletion)?;
    if current.binding != armed.binding
        || current.run.fence != Some(target.fence)
        || current.run.phase != RunPhase::DispatchUncertain
    {
        return Err(RuntimeError::UnconfirmedCompletion);
    }
    let settlement =
        if current.run.cancel_requested && matches!(&settlement, TeamSettlement::Complete { .. }) {
            TeamSettlement::End {
                target,
                reason: ModelEndReason::RemoteOutcomeUnknown,
            }
        } else {
            settlement
        };
    let receipt = actor.settle_team_execution(revision, settlement)?;
    if receipt.intent.is_some()
        || receipt.disposition != Disposition::Committed
        || revision.checked_add(1) != Some(receipt.revision)
    {
        return Err(RuntimeError::UnconfirmedCompletion);
    }
    let result = actor
        .read_team_execution(armed.binding.task.scope, receipt.revision, target.task)?
        .ok_or(RuntimeError::UnconfirmedCompletion)?;
    if result.binding != armed.binding
        || result.run.phase != RunPhase::Closed
        || result.run.fence != Some(target.fence)
        || (result.result.is_some() == result.termination.is_some())
        || result.run.result_id != result.result.as_ref().map(|r| r.id)
    {
        return Err(RuntimeError::UnconfirmedCompletion);
    }
    Ok(result)
}

impl ActiveTeam<'_> {
    pub(crate) fn abandon(self) -> Result<TeamExecutionReadback, RuntimeError> {
        settle(
            self.actor,
            &self.armed,
            self.target,
            TeamSettlement::End {
                target: self.target,
                reason: ModelEndReason::NotAttempted,
            },
        )
    }
    pub(crate) async fn execute(
        self,
        cancellation: &Cancellation,
    ) -> Result<TeamExecutionReadback, RuntimeError> {
        let revision = self.actor.snapshot()?.revision;
        let current = self
            .actor
            .read_team_execution(self.armed.binding.task.scope, revision, self.target.task)?
            .ok_or(RuntimeError::UnconfirmedCompletion)?;
        if current.binding != self.armed.binding
            || current.run.fence != Some(self.target.fence)
            || current.run.phase != RunPhase::DispatchUncertain
        {
            return Err(RuntimeError::UnconfirmedCompletion);
        }
        let target = self.target;
        let settlement = if cancellation.is_cancelled() || current.run.cancel_requested {
            TeamSettlement::End {
                target,
                reason: ModelEndReason::NotAttempted,
            }
        } else {
            match self
                .registry
                .execute(self.prepared, self.transport, cancellation)
                .await
            {
                Ok(evidence)
                    if execution_binding::matches_completion(
                        self.registry,
                        &self.armed.binding.selection,
                        self.armed.binding.request_sha256,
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
        settle(self.actor, &self.armed, target, settlement)
    }
}
