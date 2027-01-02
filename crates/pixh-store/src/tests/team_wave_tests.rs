use super::*;
use pixh_provider::{
    profile::AuthenticationMode,
    registry::{
        ActivationCredential, ApprovedProfile, ModelId, ProfileId, ProfileVersion, ProviderRegistry,
    },
    transport::Endpoint,
};
use pixh_team::{Command as T, MemberKind, Scope, TaskKind};

fn fixture(scratch: &Scratch, count: usize) -> (CatalogActor, Scope, u64, Vec<TeamWaveEntry>) {
    let scope = Scope {
        workspace: wid(1),
        epoch: epoch(1),
    };
    let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
    actor
        .create_workspace(0, scope.workspace, scope.epoch, "Wave", 6)
        .unwrap();
    actor.select_workspace(1, Some(scope.workspace)).unwrap();
    actor.enable_team_catalog(2).unwrap();
    let member = actor
        .mutate_team(
            scope,
            2,
            TeamAction::CreateMember {
                kind: MemberKind::AgentSeat,
                name: "Fixture seat".into(),
                role_label: "Reviewer".into(),
            },
        )
        .unwrap()
        .snapshot
        .members[0]
        .clone();
    let mut revision = 3;
    let mut ids = Vec::new();
    for i in 0..count {
        let title = format!("Fixture task {i}");
        let create = actor
            .mutate_team(
                scope,
                revision,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: title.clone(),
                    description: "No provider poll".into(),
                    dependencies: vec![],
                },
            )
            .unwrap();
        revision = create.receipt.revision;
        let task = &create
            .snapshot
            .tasks
            .iter()
            .find(|row| row.task.title == title)
            .unwrap()
            .task;
        let assigned = actor
            .mutate_team(
                scope,
                revision,
                TeamAction::Change(T::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member.id),
                }),
            )
            .unwrap();
        revision = assigned.receipt.revision;
        ids.push(task.id);
    }
    actor.enable_team_execution(revision).unwrap();
    actor.enable_model_runtime(revision).unwrap();
    let endpoint = "https://example.org/v1/chat/completions";
    let created = actor
        .create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_by_host(
                endpoint,
                "fixture-model",
                ProfileMode::Anonymous,
            )
            .unwrap(),
        )
        .unwrap();
    let enabled = actor
        .set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )
        .unwrap();
    let profile = ProfileVersion::new(
        ProfileId::from_raw(enabled.version.id).unwrap(),
        enabled.version.revision,
    )
    .unwrap();
    // Actual registry-approved immutable synthetic preparations; no network.
    let registry = ProviderRegistry::from_persisted_activation(
        profile,
        ApprovedProfile::confirmed_by_host(
            Endpoint::https(endpoint).unwrap(),
            ModelId::new("fixture-model").unwrap(),
            AuthenticationMode::Anonymous,
        ),
        ActivationCredential::from_native_input(None),
    )
    .unwrap();
    let preview = actor
        .preview_team_member_profile(TeamMemberProfileRequest {
            scope,
            expected_revision: revision,
            member: member.id,
            member_revision: member.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: enabled.catalog_revision,
            profile: enabled.version,
        })
        .unwrap();
    let (receipt, configured) = actor.bind_team_member_profile(preview).unwrap();
    revision = receipt.revision;
    let snapshot = actor.read_team(scope, revision).unwrap();
    let entries = ids.into_iter().map(|task| {
        let context = team_dispatch::team_request_context(&snapshot,scope,task,revision,
            |id|actor.read_team_execution(scope,revision,id)).unwrap();
        let json = serde_json::json!({"model":"fixture-model","stream":true,"n":1,"messages":[{"role":"user","content":context.text}]});
        let challenge = registry.dispatch_consent_challenge(profile,context.digest,ModelId::new("fixture-model").unwrap(),json).unwrap();
        let prepared = registry.confirm_dispatch_by_host(challenge).unwrap();
        TeamWaveEntry {task,configured:configured.clone(),prepared}
    }).collect();
    (actor, scope, revision, entries)
}

#[test]
fn same_actor_six_fresh_arms_exact_fences_and_independent_cancel_close() {
    let scratch = Scratch::new();
    let (actor, scope, revision, entries) = fixture(&scratch, 6);
    let admitted = actor.admit_team_wave(scope, revision, entries).unwrap();
    let mut rev = admitted.revision();
    assert_eq!(rev, revision + 12);
    let mut arms = admitted.into_arms();
    assert_eq!(arms.len(), 6);
    let mut keys = std::collections::BTreeSet::new();
    for (i, arm) in arms.iter().enumerate() {
        assert_eq!(arm.revision(), revision + 2 * (i as u64 + 1));
        assert!(keys.insert(arm.target().key));
        let read = actor
            .read_team_execution(scope, rev, arm.target().task)
            .unwrap()
            .unwrap();
        assert_eq!(read.run.phase, RunPhase::DispatchUncertain);
        assert_eq!(read.run.fence, Some(arm.target().fence));
        assert!(read.result.is_none());
    }
    assert!(actor.cancel_team_wave_arm(rev - 1, &arms[0]).is_err());
    // Ordinary single-run settlement cannot operate on a wave-owned fence.
    assert!(
        actor
            .settle_team_execution(
                rev,
                TeamSettlement::End {
                    target: arms[0].target(),
                    reason: ModelEndReason::RemoteOutcomeUnknown
                }
            )
            .is_err()
    );
    let cancel = actor.cancel_team_wave_arm(rev, &arms[0]).unwrap();
    rev = cancel.revision;
    let canceled = actor
        .read_team_execution(scope, rev, arms[0].target().task)
        .unwrap()
        .unwrap();
    assert!(canceled.run.cancel_requested);
    let neighbor = actor
        .read_team_execution(scope, rev, arms[1].target().task)
        .unwrap()
        .unwrap();
    assert!(!neighbor.run.cancel_requested);
    let target = arms[0].target();
    rev = actor
        .close_team_wave_arm_unknown(rev, arms.remove(0))
        .unwrap()
        .revision;
    let closed = actor
        .read_team_execution(scope, rev, target.task)
        .unwrap()
        .unwrap();
    assert_eq!(
        closed.termination,
        Some(ModelEndReason::RemoteOutcomeUnknown)
    );
    assert!(closed.result.is_none());
    for arm in arms {
        rev = actor
            .close_team_wave_arm_unknown(rev, arm)
            .unwrap()
            .revision;
    }
    actor.shutdown().unwrap();
    let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
    assert_eq!(actor.snapshot().unwrap().revision, rev);
    assert!(actor.prior_team_candidates(scope, rev).unwrap().is_empty());
    actor.shutdown().unwrap();
}

#[test]
fn batch_preflight_rejects_duplicate_and_partial_failure_cold_recovery() {
    let scratch = Scratch::new();
    let (actor, scope, revision, mut entries) = fixture(&scratch, 2);
    entries[1].task = entries[0].task;
    assert!(actor.admit_team_wave(scope, revision, entries).is_err());
    assert!(actor.snapshot().unwrap().runs.is_empty());
    assert_eq!(actor.snapshot().unwrap().revision, revision);
    actor.shutdown().unwrap();

    let scratch = Scratch::new();
    let (actor, scope, revision, entries) = fixture(&scratch, 2);
    assert!(matches!(
        actor.admit_team_wave_partial_fixture(scope, revision, entries),
        Err(StoreError::OutcomeUnknown)
    ));
    actor.shutdown().unwrap();
    let reopened = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
    let mut rev = reopened.snapshot().unwrap().revision;
    assert_eq!(rev, revision + 2);
    let candidates = reopened.prior_team_candidates(scope, rev).unwrap();
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert_eq!(candidate.run.phase, RunPhase::DispatchUncertain);
    assert!(candidate.result.is_none());
    rev = reopened
        .reconcile_prior_team(
            scope,
            rev,
            candidate.binding.task.task,
            candidate.binding.key,
        )
        .unwrap()
        .revision;
    let done = reopened
        .read_team_execution(scope, rev, candidate.binding.task.task)
        .unwrap()
        .unwrap();
    assert_eq!(done.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
    assert!(done.result.is_none());
    assert!(
        reopened
            .prior_team_candidates(scope, rev)
            .unwrap()
            .is_empty()
    );
    reopened.shutdown().unwrap();
}
