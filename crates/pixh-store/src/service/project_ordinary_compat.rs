//! Disposable ordinary-v7 compatibility proof. No production entry,
//! project execution permission, provider dispatch, or native dialog bypass.
use super::*;
use pixh_team::Scope;

impl HostService {
    pub(super) fn admit_ordinary_v7_fixture(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        expected: u64,
    ) -> Result<(), StoreError> {
        self.project_storage_setup_fixture(auth, scope, expected)?;
        if schema_version(&self.store.conn)? != PRODUCT_TOOL_VERSION
            || self.ordinary_v7_fixture
            || self.capabilities.runtime
            || !self.capabilities.teams
            || self.team_enabled
            || self.team_execution_enabled
            || self.live_team_target.is_some()
            || !self
                .prior_model_recovery
                .as_ref()
                .is_some_and(BTreeMap::is_empty)
            || !self
                .prior_team_recovery
                .as_ref()
                .is_some_and(BTreeMap::is_empty)
            || self
                .prior_project_recovery
                .as_ref()
                .is_some_and(|v| !v.is_empty())
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.store.state.desks.values().any(|desk| {
            desk.workspace
                .list()
                .any(|run| run.phase != RunPhase::Closed)
        }) {
            return Err(StoreError::Unavailable);
        }
        #[cfg(feature = "tool-execution-rehearsal")]
        if !self.prior_tool_fixtures.is_empty() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        // Only admits ordinary schema compatibility for this disposable
        // lease. Actual existing actor setup/activation methods are separate.
        self.ordinary_v7_fixture = true;
        Ok(())
    }
}
impl CatalogActor {
    pub(super) fn admit_ordinary_v7_fixture(
        &self,
        scope: Scope,
        expected: u64,
    ) -> Result<(), StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::AdmitOrdinaryV7Fixture(scope, expected, tx))?;
        receive(rx)
    }
}

mod tests {
    use super::*;
    use crate::service::project_migration::tests::{Scratch, initialize};
    use pixh_team::{Command as T, MemberKind, TaskKind};

    #[test]
    fn ordinary_actor_v5_and_v7_exercise_same_real_nonproject_records() {
        for v7 in [false, true] {
            let scratch = Scratch::new();
            let (actor, scope, rev) = initialize(&scratch, TEAM_QUEUE_VERSION);
            actor.shutdown().unwrap();
            let actor = scratch.actor();
            if v7 {
                actor.enable_project_storage_fixture(scope, rev).unwrap();
                assert!(matches!(
                    actor.enable_team_catalog(rev),
                    Err(StoreError::CapabilitiesDisabled)
                ));
                assert!(matches!(
                    actor.admit_ordinary_v7_fixture(scope, rev - 1),
                    Err(StoreError::RevisionConflict)
                ));
                actor.admit_ordinary_v7_fixture(scope, rev).unwrap();
                assert!(matches!(
                    actor.admit_ordinary_v7_fixture(scope, rev),
                    Err(StoreError::CapabilitiesDisabled)
                ));
                // Compatibility permission itself grants no team or runtime.
                assert!(!actor.team_catalog_setup_state().unwrap().team_enabled);
                assert!(
                    !actor
                        .team_execution_setup_state()
                        .unwrap()
                        .execution_enabled
                );
                assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
            } else {
                assert!(actor.admit_ordinary_v7_fixture(scope, rev).is_err());
            }
            actor.enable_team_catalog(rev).unwrap();
            let member = actor
                .mutate_team(
                    scope,
                    rev,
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
            let created = actor
                .mutate_team(
                    scope,
                    rev + 1,
                    TeamAction::CreateTask {
                        kind: TaskKind::PlannedExecution,
                        title: "Fixture task".into(),
                        description: "No network".into(),
                        dependencies: vec![],
                    },
                )
                .unwrap();
            let task = &created.snapshot.tasks[0].task;
            let assigned = actor
                .mutate_team(
                    scope,
                    rev + 2,
                    TeamAction::Change(T::Assign {
                        task: task.id,
                        expected_assignment_revision: task.assignment_revision,
                        member: Some(member.id),
                    }),
                )
                .unwrap();
            let task = &assigned.snapshot.tasks[0].task;
            let rev = rev + 3;
            let setup = actor.enable_team_execution(rev).unwrap();
            assert!(setup.execution_storage && setup.execution_enabled);
            assert!(!setup.runtime_enabled);
            actor.enable_model_runtime(rev).unwrap();
            let profile = actor
                .create_provider_profile(
                    0,
                    ApprovedProviderMetadata::confirmed_by_host(
                        "https://example.org/v1/chat/completions",
                        "fixture-model",
                        ProfileMode::Anonymous,
                    )
                    .unwrap(),
                )
                .unwrap();
            let profile = actor
                .set_provider_profile_state(
                    profile.catalog_revision,
                    profile.version,
                    ProfileState::Enabled,
                )
                .unwrap();
            let preview = actor
                .preview_team_member_profile(TeamMemberProfileRequest {
                    scope,
                    expected_revision: rev,
                    member: member.id,
                    member_revision: member.config_revision,
                    expected_binding_revision: None,
                    provider_catalog_revision: profile.catalog_revision,
                    profile: profile.version,
                })
                .unwrap();
            let (_, configured) = actor.bind_team_member_profile(preview).unwrap();
            let task = TeamTaskExpectation {
                scope,
                task: task.id,
                task_revision: task.modified_revision,
                assignment_revision: task.assignment_revision,
                dependency_revision: task.dependency_revision,
                member: member.id,
                member_revision: member.config_revision,
            };
            let selection = ModelSelection {
                profile_id: profile.version.id,
                profile_revision: profile.version.revision,
                model: "fixture-model".into(),
                context_sha256: Sha256::digest(b"synthetic ordinary task context").into(),
            };
            let wire: [u8; 32] =
                Sha256::digest(b"synthetic ordinary text request, no network").into();
            let rev = rev + 1;
            let mut stale = configured.clone();
            stale.binding_revision -= 1;
            assert!(
                actor
                    .admit_team_execution(rev, task.clone(), stale, selection.clone(), wire)
                    .is_err()
            );
            let (receipt, armed) = actor
                .admit_team_execution(rev, task, configured, selection, wire)
                .unwrap();
            let Some(Intent::Launch { key, fence }) = receipt.intent else {
                panic!("ordinary fresh admission")
            };
            assert_eq!(receipt.revision, rev + 2);
            assert_eq!(armed.binding.key, key);
            let target = TeamFencedTarget::from_binding(&armed.binding, fence);
            let mut foreign = target;
            foreign.request_sha256 = [9; 32];
            assert!(
                actor
                    .settle_team_execution(
                        receipt.revision,
                        TeamSettlement::End {
                            target: foreign,
                            reason: ModelEndReason::NotAttempted
                        }
                    )
                    .is_err()
            );
            // This synthetic actor fixture never invokes a model worker. Its
            // trusted test owner can confirm that no request was attempted.
            let ended = actor
                .settle_team_execution(
                    receipt.revision,
                    TeamSettlement::End {
                        target,
                        reason: ModelEndReason::NotAttempted,
                    },
                )
                .unwrap();
            assert!(ended.intent.is_none());
            let result = actor
                .read_team_execution(scope, ended.revision, armed.binding.task.task)
                .unwrap()
                .unwrap();
            assert_eq!(result.run.phase, RunPhase::Closed);
            assert_eq!(result.termination, Some(ModelEndReason::NotAttempted));
            assert!(result.result.is_none());
            // Same existing ordinary actor completion/review path, with a
            // synthetic result supplied ONLY by this disposable test owner.
            let created = actor
                .mutate_team(
                    scope,
                    ended.revision,
                    TeamAction::CreateTask {
                        kind: TaskKind::PlannedExecution,
                        title: "Review fixture".into(),
                        description: "Synthetic result; no provider".into(),
                        dependencies: vec![],
                    },
                )
                .unwrap();
            let row = created
                .snapshot
                .tasks
                .iter()
                .find(|r| r.task.title == "Review fixture")
                .unwrap();
            let assigned = actor
                .mutate_team(
                    scope,
                    ended.revision + 1,
                    TeamAction::Change(T::Assign {
                        task: row.task.id,
                        expected_assignment_revision: row.task.assignment_revision,
                        member: Some(member.id),
                    }),
                )
                .unwrap();
            let row = assigned
                .snapshot
                .tasks
                .iter()
                .find(|r| r.task.id == row.task.id)
                .unwrap();
            let task = TeamTaskExpectation {
                scope,
                task: row.task.id,
                task_revision: row.task.modified_revision,
                assignment_revision: row.task.assignment_revision,
                dependency_revision: row.task.dependency_revision,
                member: member.id,
                member_revision: member.config_revision,
            };
            let rev = ended.revision + 2;
            let configured = actor
                .team_member_profiles(scope, rev)
                .unwrap()
                .into_iter()
                .find(|r| r.member == member.id)
                .unwrap();
            let selection = ModelSelection {
                profile_id: configured.profile.id,
                profile_revision: configured.profile.revision,
                model: configured.model.clone(),
                context_sha256: Sha256::digest(b"synthetic ordinary review context").into(),
            };
            let (receipt, armed) = actor
                .admit_team_execution(
                    rev,
                    task,
                    configured,
                    selection,
                    Sha256::digest(b"synthetic ordinary review request").into(),
                )
                .unwrap();
            let Some(Intent::Launch { fence, .. }) = receipt.intent else {
                panic!("ordinary review admission")
            };
            let target = TeamFencedTarget::from_binding(&armed.binding, fence);
            let done = actor
                .settle_team_execution(
                    receipt.revision,
                    TeamSettlement::Complete {
                        target,
                        body: "synthetic ordinary result".into(),
                    },
                )
                .unwrap();
            assert!(done.intent.is_none());
            let actual = actor
                .read_team_execution(scope, done.revision, armed.binding.task.task)
                .unwrap()
                .unwrap();
            let result_id = actual.run.result_id.unwrap();
            assert_eq!(
                actual.result.as_ref().unwrap().body,
                "synthetic ordinary result"
            );
            let reviewed = actor
                .review_team_execution(
                    scope,
                    done.revision,
                    armed.binding.task.task,
                    result_id,
                    true,
                )
                .unwrap();
            assert!(reviewed.intent.is_none());
            let actual = actor
                .read_team_execution(scope, reviewed.revision, armed.binding.task.task)
                .unwrap()
                .unwrap();
            assert!(matches!(actual.run.review, Review::Accepted(_)));
            assert_eq!(actual.run.result_id, Some(result_id));
            actor.shutdown().unwrap();
            let store = CatalogStore::open(scratch.profile()).unwrap();
            assert_eq!(
                schema_version(&store.conn).unwrap(),
                if v7 {
                    PRODUCT_TOOL_VERSION
                } else {
                    TEAM_QUEUE_VERSION
                }
            );
            assert!(
                store
                    .state
                    .desks
                    .values()
                    .all(|d| d.project_runs.is_empty())
            );
            drop(store);
            let actor = scratch.actor();
            assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
            if v7 {
                assert!(matches!(
                    actor.enable_team_catalog(reviewed.revision),
                    Err(StoreError::CapabilitiesDisabled)
                ));
            }
            actor.shutdown().unwrap();
        }
    }
}
