//! Explicit ordinary Team-only heterogeneous profile activation custody.
//! This sole actor owns the metadata transaction; no worker, renderer IPC,
//! transport or permission to start a task is added by this feature.
use super::*;
use crate::provider_profiles::team_activation::{ActivatedSetCustody, MAX_TEAM_ACTIVATION_SET};
use pixh_provider::registry::{ConfirmedProfileSetup, ProfileSetupTransport, ProfileSummary};
pub(super) mod worker_claim;
pub use worker_claim::{
    ClaimedTeamProfileSet, TeamProfileSetReadWitness, TeamProfileSetReadback,
    TeamProfileSetWorkerClaim,
};

/// Move-only native receipt. Keys and the newly composed registry remain
/// private; dropping the receipt (including a lost actor reply) drops all
/// volatile credentials. The later worker claim must consume the exact
/// owner-bound receipt, not reconstruct it from public summaries.
pub struct TeamProfileSetActivation {
    actor: Arc<()>,
    slot: Arc<()>,
    scope: pixh_team::Scope,
    global_revision: u64,
    custody: ActivatedSetCustody,
}
impl TeamProfileSetActivation {
    pub fn scope(&self) -> pixh_team::Scope {
        self.scope
    }
    pub fn global_revision(&self) -> u64 {
        self.global_revision
    }
    pub fn catalog_revision(&self) -> u64 {
        self.custody.revision
    }
    pub fn profiles(&self) -> Vec<ProfileSummary> {
        self.custody.registry.list()
    }
    pub fn transport(&self, version: ProviderVersion) -> Option<ProfileSetupTransport> {
        self.custody
            .rows
            .iter()
            .find(|row| row.version == version)
            .map(|row| row.transport)
    }
}

pub(super) enum TeamProfileSetMessage {
    Worker(Box<worker_claim::WorkerMessage>),
    Activate {
        scope: pixh_team::Scope,
        global_revision: u64,
        catalog_revision: u64,
        entries: Vec<(ProviderVersion, ConfirmedProfileSetup)>,
        #[cfg(test)]
        fail_after_profile_id: Option<u64>,
        reply: SyncSender<Result<TeamProfileSetActivation, StoreError>>,
    },
    Verify(
        TeamProfileSetActivation,
        SyncSender<Result<TeamProfileSetActivation, StoreError>>,
    ),
}
impl HostService {
    fn team_profile_set_guard(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<(), StoreError> {
        self.team_authority(auth)?;
        self.model_runtime_authority(auth)?;
        let schema = schema_version(&self.store.conn)?;
        let write_mode = self.store.write_mode()?;
        let ordinary =
            schema == TEAM_QUEUE_VERSION && matches!(write_mode, CatalogWriteMode::Ordinary);
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
        let ordinary = ordinary
            || (schema == PRODUCT_TOOL_VERSION
                && matches!(write_mode, CatalogWriteMode::CompatibleV7Team));
        #[cfg(feature = "provider-protocol-journal")]
        if self.store.protocol_worker_claim.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !ordinary
            || !self.team_execution_enabled
            || self.live_team_target.is_some()
            || self.store.state.desks.values().any(|desk| {
                desk.workspace
                    .list()
                    .any(|run| run.phase != RunPhase::Closed)
            })
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.store.state.revision != expected
            || self.store.head.revision != expected
            || metadata(&self.store.conn)? != self.store.head
            || self.store.state.selected != Some(scope.workspace)
        {
            return Err(StoreError::RevisionConflict);
        }
        let desk = self
            .store
            .state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.epoch() != scope.epoch {
            return Err(StoreError::InvalidInput);
        }
        Ok(())
    }
    fn activate_team_profile_set(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        global_revision: u64,
        catalog_revision: u64,
        entries: Vec<(ProviderVersion, ConfirmedProfileSetup)>,
        fail_after_profile_id: Option<u64>,
    ) -> Result<TeamProfileSetActivation, StoreError> {
        self.team_profile_set_guard(auth, scope, global_revision)?;
        if self.pending_team_profile_set.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !(2..=MAX_TEAM_ACTIVATION_SET).contains(&entries.len()) {
            return Err(StoreError::Bound);
        }
        // No missing provider namespace creation. All requested rows must
        // already be exact enabled OpenAI generations at this shared rev.
        for (old, _) in &entries {
            self.actor_enabled_provider_metadata(auth, catalog_revision, *old)?;
        }
        let custody = ProviderCatalog::open_existing_team_activation(&mut self.store)?
            .record_team_profile_activation_set(catalog_revision, entries, fail_after_profile_id)?;
        let slot = Arc::new(());
        self.pending_team_profile_set = Some(slot.clone());
        self.store.team_profile_set_lock = true;
        let receipt = TeamProfileSetActivation {
            actor: self.identity.clone(),
            slot,
            scope,
            global_revision,
            custody,
        };
        // Durable activation already changed metadata; postcommit mismatch
        // is uncertain, never a known refusal or a reason to resubmit.
        match self.verify_team_profile_set(auth, receipt) {
            Ok(receipt) => Ok(receipt),
            Err(_) => {
                self.store.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }
    fn verify_team_profile_set(
        &self,
        auth: &HostAuthority,
        receipt: TeamProfileSetActivation,
    ) -> Result<TeamProfileSetActivation, StoreError> {
        self.verify_authority(auth)?;
        if !self.store.team_profile_set_lock
            || self.active_team_profile_set.is_some()
            || !Arc::ptr_eq(&self.identity, &receipt.actor)
            || !self
                .pending_team_profile_set
                .as_ref()
                .is_some_and(|slot| Arc::ptr_eq(slot, &receipt.slot))
        {
            return Err(StoreError::Unauthorized);
        }
        self.team_profile_set_guard(auth, receipt.scope, receipt.global_revision)?;
        let summaries = receipt.profiles();
        if !(2..=MAX_TEAM_ACTIVATION_SET).contains(&summaries.len())
            || summaries.len() != receipt.custody.rows.len()
        {
            return Err(StoreError::CorruptState);
        }
        for row in &receipt.custody.rows {
            let actual = self.actor_enabled_provider_metadata(
                auth,
                receipt.catalog_revision(),
                row.version,
            )?;
            if !row.matches_metadata(&actual)
                || !summaries.iter().any(|summary| row.matches_summary(summary))
            {
                return Err(StoreError::RequestConflict);
            }
        }
        Ok(receipt)
    }

    pub(super) fn handle_team_profile_set_message(
        &mut self,
        auth: &HostAuthority,
        message: TeamProfileSetMessage,
    ) {
        match message {
            TeamProfileSetMessage::Activate {
                scope,
                global_revision,
                catalog_revision,
                entries,
                reply,
                #[cfg(test)]
                fail_after_profile_id,
            } => {
                #[cfg(not(test))]
                let fail_after_profile_id = None;
                let result = self.activate_team_profile_set(
                    auth,
                    scope,
                    global_revision,
                    catalog_revision,
                    entries,
                    fail_after_profile_id,
                );
                let committed = result.is_ok();
                if reply.send(result).is_err() && committed {
                    self.store.poisoned = true;
                }
            }
            TeamProfileSetMessage::Worker(message) => {
                self.handle_team_profile_set_worker_message(auth, *message)
            }
            TeamProfileSetMessage::Verify(receipt, reply) => {
                let _ = reply.send(self.verify_team_profile_set(auth, receipt));
            }
        }
    }
}

impl CatalogActor {
    /// Trusted native-only, after all exact setup decisions. No worker claim
    /// or arbitrary renderer payload. Never retry lost acknowledgement.
    pub fn activate_team_profile_set(
        &self,
        scope: pixh_team::Scope,
        global_revision: u64,
        catalog_revision: u64,
        entries: Vec<(ProviderVersion, ConfirmedProfileSetup)>,
    ) -> Result<TeamProfileSetActivation, StoreError> {
        self.activate_team_profile_set_inner(
            scope,
            global_revision,
            catalog_revision,
            entries,
            None,
        )
    }
    fn activate_team_profile_set_inner(
        &self,
        scope: pixh_team::Scope,
        global_revision: u64,
        catalog_revision: u64,
        entries: Vec<(ProviderVersion, ConfirmedProfileSetup)>,
        #[cfg(test)] fail_after_profile_id: Option<u64>,
        #[cfg(not(test))] _fail_after_profile_id: Option<u64>,
    ) -> Result<TeamProfileSetActivation, StoreError> {
        if !(2..=MAX_TEAM_ACTIVATION_SET).contains(&entries.len()) {
            return Err(StoreError::Bound);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamProfileSet(Box::new(
            TeamProfileSetMessage::Activate {
                scope,
                global_revision,
                catalog_revision,
                entries,
                #[cfg(test)]
                fail_after_profile_id,
                reply: tx,
            },
        )))?;
        receive(rx)
    }
    /// Read-only exact same actor receipt check before a future worker claim.
    /// A mismatched owner/stale revision consumes and drops all held keys.
    pub fn verify_team_profile_set_activation(
        &self,
        receipt: TeamProfileSetActivation,
    ) -> Result<TeamProfileSetActivation, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamProfileSet(Box::new(
            TeamProfileSetMessage::Verify(receipt, tx),
        )))?;
        receive(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_provider::{
        profile::AuthenticationMode,
        registry::{ActivationCredential, ProfileSetupDraft},
    };
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "pixh-team-profile-set-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            builder.create(&path).unwrap();
            Self(path)
        }
        fn open(&self) -> CatalogActor {
            CatalogActor::open(
                HostProfile::open(&self.0.join("app")).unwrap(),
                HostCapabilities::default(),
            )
            .unwrap()
        }
        fn db(&self) -> PathBuf {
            self.0.join("app/profile-v1/provider-profiles-v1.sqlite3")
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn scope() -> pixh_team::Scope {
        pixh_team::Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(2).unwrap(),
        }
    }
    fn enabled(scratch: &Scratch, count: usize) -> (CatalogActor, Vec<ProviderVersion>, u64) {
        let actor = scratch.open();
        let scope = scope();
        actor
            .create_workspace(
                0,
                scope.workspace,
                scope.epoch,
                "Team activation fixture",
                6,
            )
            .unwrap();
        actor.select_workspace(1, Some(scope.workspace)).unwrap();
        enable(&actor);
        let mut versions = Vec::new();
        let mut rev = 0;
        for index in 0..count {
            let (destination, model, mode) = metadata(index);
            let created = actor
                .create_provider_profile(
                    rev,
                    ApprovedProviderMetadata::confirmed_by_host(&destination, &model, mode)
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
            rev = enabled.catalog_revision;
            versions.push(enabled.version);
        }
        (actor, versions, rev)
    }
    fn enable(actor: &CatalogActor) {
        actor.enable_team_catalog(2).unwrap();
        actor.enable_team_execution(2).unwrap();
        actor.enable_model_runtime(2).unwrap();
    }
    fn metadata(index: usize) -> (String, String, ProfileMode) {
        let model = format!("fixture-model-{index}");
        if index.is_multiple_of(2) {
            (
                format!("https://fixture-{index}.invalid/v1/chat/completions"),
                model,
                ProfileMode::BearerRequired,
            )
        } else {
            (
                format!("http://127.0.0.1:{}/v1/chat/completions", 12345 + index),
                model,
                ProfileMode::Anonymous,
            )
        }
    }
    fn draft(index: usize) -> ProfileSetupDraft {
        let (destination, model, mode) = metadata(index);
        match mode {
            ProfileMode::BearerRequired => ProfileSetupDraft::https(
                &destination,
                &model,
                AuthenticationMode::BearerRequired,
                Some("synthetic-private-team-key".into()),
            )
            .unwrap(),
            ProfileMode::Anonymous => ProfileSetupDraft::local_anonymous_with_credential(
                &destination,
                &model,
                ActivationCredential::from_native_input(None),
            )
            .unwrap(),
        }
    }
    fn entries(versions: &[ProviderVersion]) -> Vec<(ProviderVersion, ConfirmedProfileSetup)> {
        versions
            .iter()
            .copied()
            .enumerate()
            .map(|(index, version)| (version, draft(index).into_parts_after_native_approval()))
            .collect()
    }
    #[test]
    fn actual_team_set_activation_atomic_rows_unchanged_other_metadata_and_exact_owner() {
        // Both endpoints of the allowed set size, plus one untouched row.
        for count in [2usize, 6] {
            let scratch = Scratch::new();
            let (actor, versions, rev) = enabled(&scratch, count + 1);
            let before = actor.provider_snapshot().unwrap();
            let catalog = actor.snapshot().unwrap();
            let receipt = actor
                .activate_team_profile_set(scope(), 2, rev, entries(&versions[..count]))
                .unwrap();
            assert_eq!(receipt.scope(), scope());
            assert_eq!(receipt.global_revision(), 2);
            assert_eq!(receipt.catalog_revision(), rev + count as u64);
            let after = actor.provider_snapshot().unwrap();
            let mut expected = before.clone();
            expected.revision += count as u64;
            for row in &mut expected.profiles[..count] {
                row.version.revision += 1;
            }
            assert_eq!(after, expected);
            assert_eq!(actor.snapshot().unwrap(), catalog);
            assert_eq!(receipt.profiles().len(), count);
            for (index, summary) in receipt.profiles().iter().enumerate() {
                assert_eq!(summary.version.id().get(), versions[index].id);
                assert_eq!(summary.version.revision(), versions[index].revision + 1);
                let expected_transport = if index.is_multiple_of(2) {
                    ProfileSetupTransport::PublicHttps
                } else {
                    ProfileSetupTransport::LocalLoopbackAnonymous
                };
                assert_eq!(
                    receipt.transport(expected.profiles[index].version),
                    Some(expected_transport)
                );
            }
            let receipt = actor.verify_team_profile_set_activation(receipt).unwrap();
            // No duplicate activation in this same lease until the future
            // worker claim/release API exists, even after dropping receipt.
            assert!(matches!(
                actor.activate_team_profile_set(
                    scope(),
                    2,
                    after.revision,
                    entries(&versions[..count])
                ),
                Err(StoreError::CapabilitiesDisabled)
            ));
            let foreign_scratch = Scratch::new();
            let foreign = foreign_scratch.open();
            assert!(matches!(
                foreign.verify_team_profile_set_activation(receipt),
                Err(StoreError::Unauthorized)
            ));
            foreign.shutdown().unwrap();
            assert_eq!(actor.provider_snapshot().unwrap(), after);
            assert!(
                !fs::read(scratch.db())
                    .unwrap()
                    .windows(b"synthetic-private-team-key".len())
                    .any(|window| window == b"synthetic-private-team-key")
            );
            actor.shutdown().unwrap();
            let reopened = scratch.open();
            assert!(!reopened.snapshot().unwrap().capabilities.runtime);
            enable(&reopened);
            assert_eq!(reopened.provider_snapshot().unwrap(), after);
            reopened.shutdown().unwrap();
        }
    }
    #[test]
    fn actual_team_set_denial_conflict_duplicate_and_midtransaction_rollback_are_no_write() {
        let scratch = Scratch::new();
        let (actor, versions, rev) = enabled(&scratch, 2);
        let before = actor.provider_snapshot().unwrap();
        let bytes = fs::read(scratch.db()).unwrap();
        // A denied setup never produces the move-only confirmed input.
        drop(draft(0));
        drop(draft(1));
        assert_eq!(actor.provider_snapshot().unwrap(), before);
        assert!(matches!(
            actor.activate_team_profile_set(scope(), 1, rev, entries(&versions)),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.activate_team_profile_set(scope(), 2, rev - 1, entries(&versions)),
            Err(StoreError::RevisionConflict)
        ));
        let mut wrong_scope = scope();
        wrong_scope.epoch = WorkspaceEpoch::new(9).unwrap();
        assert!(matches!(
            actor.activate_team_profile_set(wrong_scope, 2, rev, entries(&versions)),
            Err(StoreError::InvalidInput)
        ));
        let duplicate = vec![
            (versions[0], draft(0).into_parts_after_native_approval()),
            (versions[0], draft(0).into_parts_after_native_approval()),
        ];
        assert!(matches!(
            actor.activate_team_profile_set(scope(), 2, rev, duplicate),
            Err(StoreError::InvalidInput)
        ));
        let wrong = vec![
            (versions[0], draft(1).into_parts_after_native_approval()),
            (versions[1], draft(1).into_parts_after_native_approval()),
        ];
        assert!(matches!(
            actor.activate_team_profile_set(scope(), 2, rev, wrong),
            Err(StoreError::RequestConflict)
        ));
        assert!(matches!(
            actor.activate_team_profile_set_inner(
                scope(),
                2,
                rev,
                entries(&versions),
                Some(versions[0].id)
            ),
            Err(StoreError::Unavailable)
        ));
        assert_eq!(actor.provider_snapshot().unwrap(), before);
        assert_eq!(fs::read(scratch.db()).unwrap(), bytes);
        actor.shutdown().unwrap();
        let reopened = scratch.open();
        enable(&reopened);
        assert_eq!(reopened.provider_snapshot().unwrap(), before);
        reopened.shutdown().unwrap();
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
    #[test]
    fn actual_v7_team_profile_set_activation_preserves_catalog_and_excludes_project_mode() {
        let scratch = Scratch::new();
        let (v5, versions, revision) = enabled(&scratch, 2);
        let old_profiles = v5.provider_snapshot().unwrap();
        v5.shutdown().unwrap();
        let root = scratch.0.join("app/profile-v1");
        let database = root.join("catalog-v2.sqlite3");
        let backup = root.join("catalog-v5.pre-project-tool-product-backup.sqlite3");
        let predecessor = fs::read(&database).unwrap();
        let old_provider_bytes = fs::read(scratch.db()).unwrap();
        let actor = scratch.open();
        let migration = actor.preview_project_storage_migration(scope(), 2).unwrap();
        assert_eq!(
            actor
                .commit_project_storage_migration(migration.approve_by_host())
                .unwrap()
                .schema_version,
            7
        );
        actor.shutdown().unwrap();
        assert_eq!(fs::read(&backup).unwrap(), predecessor);
        assert_eq!(fs::read(scratch.db()).unwrap(), old_provider_bytes);
        let v7_bytes = fs::read(&database).unwrap();
        let preview = CatalogActor::preview_compatible_v7_team_open(
            HostProfile::open(&scratch.0.join("app")).unwrap(),
            scope(),
            2,
        )
        .unwrap();
        assert!(HostProfile::open(&scratch.0.join("app")).is_err());
        let actor = CatalogActor::open_compatible_v7(preview.approve_by_host()).unwrap();
        assert!(!actor.snapshot().unwrap().capabilities.runtime);
        assert!(
            actor
                .activate_team_profile_set(scope(), 2, revision, entries(&versions))
                .is_err()
        );
        enable(&actor);
        let receipt = actor
            .activate_team_profile_set(scope(), 2, revision, entries(&versions))
            .unwrap();
        let receipt = actor.verify_team_profile_set_activation(receipt).unwrap();
        assert_eq!(receipt.catalog_revision(), revision + 2);
        assert_eq!(receipt.profiles().len(), 2);
        let mut expected = old_profiles;
        expected.revision += 2;
        for row in &mut expected.profiles {
            row.version.revision += 1;
        }
        assert_eq!(actor.provider_snapshot().unwrap(), expected);
        drop(receipt);
        actor.shutdown().unwrap();
        assert_eq!(fs::read(&database).unwrap(), v7_bytes);
        assert_eq!(fs::read(&backup).unwrap(), predecessor);

        #[cfg(feature = "project-storage-project-initial")]
        {
            let preview = CatalogActor::preview_project_initial_v7_open(
                HostProfile::open(&scratch.0.join("app")).unwrap(),
                scope(),
                2,
            )
            .unwrap();
            let actor = CatalogActor::open_project_initial_v7(preview.approve_by_host()).unwrap();
            enable(&actor);
            let current = actor.provider_snapshot().unwrap();
            let versions = current
                .profiles
                .iter()
                .map(|row| row.version)
                .collect::<Vec<_>>();
            let provider_before = fs::read(scratch.db()).unwrap();
            assert!(matches!(
                actor.activate_team_profile_set(scope(), 2, current.revision, entries(&versions)),
                Err(StoreError::CapabilitiesDisabled)
            ));
            assert_eq!(actor.provider_snapshot().unwrap(), current);
            assert_eq!(fs::read(scratch.db()).unwrap(), provider_before);
            actor.shutdown().unwrap();
            assert_eq!(fs::read(&database).unwrap(), v7_bytes);
            assert_eq!(fs::read(&backup).unwrap(), predecessor);
        }
    }

    #[cfg(feature = "team-profile-set-mixed-wave")]
    fn mixed_task_and_member(
        actor: &CatalogActor,
        expected: u64,
        index: usize,
        profile: ProviderVersion,
        catalog_revision: u64,
    ) -> (u64, pixh_team::TaskId, TeamMemberProfileBinding) {
        use pixh_team::{Command as T, MemberKind, TaskKind};
        let created = actor
            .mutate_team(
                scope(),
                expected,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: format!("Fixture member {index}"),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap();
        let member = created
            .snapshot
            .members
            .iter()
            .find(|member| member.name == format!("Fixture member {index}"))
            .unwrap();
        let task = actor
            .mutate_team(
                scope(),
                created.receipt.revision,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: format!("Fixture task {index}"),
                    description: "Synthetic no provider poll".into(),
                    dependencies: vec![],
                },
            )
            .unwrap();
        let row = task
            .snapshot
            .tasks
            .iter()
            .find(|row| row.task.title == format!("Fixture task {index}"))
            .unwrap();
        let assigned = actor
            .mutate_team(
                scope(),
                task.receipt.revision,
                TeamAction::Change(T::Assign {
                    task: row.task.id,
                    expected_assignment_revision: row.task.assignment_revision,
                    member: Some(member.id),
                }),
            )
            .unwrap();
        let binding = actor
            .preview_team_member_profile(TeamMemberProfileRequest {
                scope: scope(),
                expected_revision: assigned.receipt.revision,
                member: member.id,
                member_revision: member.config_revision,
                expected_binding_revision: None,
                provider_catalog_revision: catalog_revision,
                profile,
            })
            .unwrap();
        let (receipt, binding) = actor.bind_team_member_profile(binding).unwrap();
        (receipt.revision, row.task.id, binding)
    }

    #[cfg(feature = "team-profile-set-mixed-wave")]
    fn mixed_prepared(
        actor: &CatalogActor,
        registry: &pixh_provider::registry::ProviderRegistry,
        revision: u64,
        task: pixh_team::TaskId,
        configured: &TeamMemberProfileBinding,
    ) -> TeamWaveEntry {
        use pixh_provider::registry::{ModelId, ProfileId, ProfileVersion};
        let snapshot = actor.read_team(scope(), revision).unwrap();
        let context = crate::team_request_context(&snapshot, scope(), task, revision, |id| {
            actor.read_team_execution(scope(), revision, id)
        })
        .unwrap();
        let wire = serde_json::json!({"model":configured.model,"stream":true,"n":1,"messages":[{"role":"user","content":context.text}]});
        let version = ProfileVersion::new(
            ProfileId::from_raw(configured.profile.id).unwrap(),
            configured.profile.revision,
        )
        .unwrap();
        let prepared = registry
            .confirm_dispatch_by_host(
                registry
                    .dispatch_consent_challenge(
                        version,
                        context.digest,
                        ModelId::new(&configured.model).unwrap(),
                        wire,
                    )
                    .unwrap(),
            )
            .unwrap();
        TeamWaveEntry {
            task,
            configured: configured.clone(),
            prepared,
        }
    }

    #[cfg(feature = "team-profile-set-mixed-wave")]
    fn foreign_equal_registry(
        versions: &[ProviderVersion],
    ) -> pixh_provider::registry::ProviderRegistry {
        use pixh_provider::registry::{ProfileId, ProfileVersion, ProviderRegistry};
        let entries = versions
            .iter()
            .copied()
            .enumerate()
            .map(|(index, version)| {
                let (approved, credential) = draft(index)
                    .into_parts_after_native_approval()
                    .into_activation_parts();
                let version =
                    ProfileVersion::new(ProfileId::from_raw(version.id).unwrap(), version.revision)
                        .unwrap();
                ProviderRegistry::from_persisted_activation(version, approved, credential).unwrap()
            })
            .collect();
        ProviderRegistry::compose_persisted_team_profiles(entries).unwrap()
    }

    #[cfg(feature = "team-profile-set-mixed-wave")]
    #[test]
    fn actual_mixed_wave_fences_distinct_profiles_and_rejects_foreign_preparations() {
        let scratch = Scratch::new();
        let (actor, versions, revision) = enabled(&scratch, 2);
        let receipt = actor
            .activate_team_profile_set(scope(), 2, revision, entries(&versions))
            .unwrap();
        let catalog = receipt.catalog_revision();
        let versions = receipt
            .profiles()
            .iter()
            .map(|summary| ProviderVersion {
                id: summary.version.id().get(),
                revision: summary.version.revision(),
            })
            .collect::<Vec<_>>();
        let (claim, registry) = actor
            .claim_team_profile_set_worker(receipt)
            .unwrap()
            .into_worker_parts();
        let witness = claim.witness();
        let (r1, task1, b1) = mixed_task_and_member(&actor, 2, 1, versions[0], catalog);
        let (r2, task2, b2) = mixed_task_and_member(&actor, r1, 2, versions[1], catalog);
        let make = |registry: &pixh_provider::registry::ProviderRegistry| {
            vec![
                mixed_prepared(&actor, registry, r2, task1, &b1),
                mixed_prepared(&actor, registry, r2, task2, &b2),
            ]
        };
        let before = actor.snapshot().unwrap();
        // Ordinary single route is refused without poisoning this live set.
        assert!(matches!(
            actor.admit_team_wave(scope(), r2, make(&registry)),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let foreign = foreign_equal_registry(&versions);
        assert_eq!(foreign.list(), registry.list());
        assert!(matches!(
            actor.admit_mixed_team_wave(&witness, scope(), r2, make(&foreign)),
            Err(StoreError::Unauthorized)
        ));
        let duplicate = vec![
            mixed_prepared(&actor, &registry, r2, task1, &b1),
            mixed_prepared(&actor, &registry, r2, task1, &b1),
        ];
        assert!(matches!(
            actor.admit_mixed_team_wave(&witness, scope(), r2, duplicate),
            Err(StoreError::RequestConflict)
        ));
        assert!(
            actor
                .admit_mixed_team_wave(&witness, scope(), r2 - 1, make(&registry))
                .is_err()
        );
        assert_eq!(actor.snapshot().unwrap(), before);
        let admitted = actor
            .admit_mixed_team_wave(&witness, scope(), r2, make(&registry))
            .unwrap();
        assert_eq!(admitted.revision(), r2 + 4);
        assert_eq!(admitted.catalog_revision(), catalog);
        assert_eq!(admitted.profiles(), versions.as_slice());
        let mut current = admitted.revision();
        let arms = admitted.into_arms();
        assert_eq!(arms.len(), 2);
        let mut targets = Vec::new();
        for (index, arm) in arms.into_iter().enumerate() {
            let task = [task1, task2][index];
            let target = arm.target();
            let row = actor
                .read_team_execution(scope(), current, task)
                .unwrap()
                .unwrap();
            assert_eq!(row.binding.key, target.key);
            assert_eq!(row.binding.selection.profile_id, versions[index].id);
            assert_eq!(
                row.binding.selection.profile_revision,
                versions[index].revision
            );
            assert_eq!(row.run.fence, Some(target.fence));
            assert_eq!(row.run.phase, RunPhase::DispatchUncertain);
            if index == 0 {
                current = actor.cancel_team_wave_arm(current, &arm).unwrap().revision;
            }
            let closed = actor.close_team_wave_arm_unknown(current, arm).unwrap();
            assert!(closed.intent.is_none());
            current = closed.revision;
            let row = actor
                .read_team_execution(scope(), current, task)
                .unwrap()
                .unwrap();
            assert_eq!(row.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
            assert_eq!(row.run.phase, RunPhase::Closed);
            assert_eq!(row.run.cancel_requested, index == 0);
            assert!(row.result.is_none());
            targets.push(target);
        }
        assert_ne!(targets[0].key, targets[1].key);
        assert_eq!(current, r2 + 7);
        // No actual provider poll in this actor-only test. Abandoning the
        // synthetic claim is not a worker join or a new dispatch permit.
        drop(claim);
        drop(registry);
        drop(foreign);
        actor.shutdown().unwrap();
        let reopened = scratch.open();
        let rows = [task1, task2].map(|task| {
            reopened
                .read_team_execution(scope(), current, task)
                .unwrap()
                .unwrap()
        });
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(row.binding.key, targets[index].key);
            assert_eq!(row.run.fence, Some(targets[index].fence));
            assert_eq!(row.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
            assert!(row.result.is_none());
        }
        reopened.shutdown().unwrap();
    }

    #[test]
    fn actual_set_claim_drop_and_missing_release_ack_retain_lock() {
        for drop_claim in [true, false] {
            let scratch = Scratch::new();
            let (actor, versions, rev) = enabled(&scratch, 2);
            let receipt = actor
                .activate_team_profile_set(scope(), 2, rev, entries(&versions))
                .unwrap();
            let catalog = receipt.catalog_revision();
            let current = receipt
                .profiles()
                .iter()
                .map(|summary| ProviderVersion {
                    id: summary.version.id().get(),
                    revision: summary.version.revision(),
                })
                .collect::<Vec<_>>();
            let (claim, registry) = actor
                .claim_team_profile_set_worker(receipt)
                .unwrap()
                .into_worker_parts();
            let witness = claim.witness();
            assert_eq!(
                actor
                    .read_claimed_team_profile_set(&witness, scope(), 2)
                    .unwrap()
                    .profiles,
                registry.list()
            );
            // No actual provider worker was started. Dropping local custody
            // does NOT stand in for joining any worker.
            drop(registry);
            if drop_claim {
                drop(claim);
            } else {
                // Simulate a lost release acknowledgement. The actor can
                // prove the exact release target but must never unlock
                // without the positive, bounded acknowledgement.
                let (preview, preview_rx) = mpsc::sync_channel(1);
                let (ack, ack_rx) = mpsc::sync_channel(1);
                let (finished, finished_rx) = mpsc::sync_channel(1);
                drop(ack);
                actor
                    .send(Message::TeamProfileSet(Box::new(
                        TeamProfileSetMessage::Worker(Box::new(
                            worker_claim::WorkerMessage::Release {
                                claim,
                                preview,
                                ack: ack_rx,
                                finished,
                            },
                        )),
                    )))
                    .unwrap();
                receive(preview_rx).unwrap();
                assert!(receive(finished_rx).is_err());
            }
            assert_eq!(
                actor
                    .read_claimed_team_profile_set(&witness, scope(), 2)
                    .unwrap()
                    .catalog_revision,
                catalog
            );
            assert!(matches!(
                actor.activate_provider_profile(catalog, current[0]),
                Err(StoreError::CapabilitiesDisabled)
            ));
            assert_eq!(actor.provider_snapshot().unwrap().revision, catalog);
            actor.shutdown().unwrap();
            let reopened = scratch.open();
            enable(&reopened);
            assert_eq!(reopened.provider_snapshot().unwrap().revision, catalog);
            assert!(
                reopened
                    .read_claimed_team_profile_set(&witness, scope(), 2)
                    .is_err()
            );
            reopened.shutdown().unwrap();
        }
    }

    #[test]
    fn actual_team_set_lost_receiver_drops_keys_and_refuses_same_lease() {
        let scratch = Scratch::new();
        let (actor, versions, rev) = enabled(&scratch, 2);
        let before = actor.provider_snapshot().unwrap();
        let (reply, receiver) = mpsc::sync_channel(1);
        drop(receiver);
        actor
            .send(Message::TeamProfileSet(Box::new(
                TeamProfileSetMessage::Activate {
                    scope: scope(),
                    global_revision: 2,
                    catalog_revision: rev,
                    entries: entries(&versions),
                    fail_after_profile_id: None,
                    reply,
                },
            )))
            .unwrap();
        // FIFO: this can only return after the lost successful reply was
        // observed and the original actor poisoned. Never repeat activation.
        assert!(matches!(actor.snapshot(), Err(StoreError::Unavailable)));
        assert!(
            actor
                .activate_team_profile_set(scope(), 2, rev, entries(&versions))
                .is_err()
        );
        actor.shutdown().unwrap();
        let reopened = scratch.open();
        enable(&reopened);
        let after = reopened.provider_snapshot().unwrap();
        let mut expected = before;
        expected.revision += 2;
        for row in &mut expected.profiles {
            row.version.revision += 1;
        }
        assert_eq!(after, expected);
        assert!(
            !fs::read(scratch.db())
                .unwrap()
                .windows(b"synthetic-private-team-key".len())
                .any(|window| window == b"synthetic-private-team-key")
        );
        reopened.shutdown().unwrap();
    }
}
