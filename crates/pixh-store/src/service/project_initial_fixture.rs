//! Explicit Linux-only disposable initial project fixture. No caller path,
//! external provider configuration, ordinary v7 open or native IPC. The
//! actual CatalogActor retains the sole SQLite/profile writer throughout.
use super::*;
use pixh_provider::registry::project_evidence::owned_loopback_fixture::{
    FIXTURE_MEMBER_ROLE, FIXTURE_MODEL, FIXTURE_TASK_DESCRIPTION, FIXTURE_TASK_TITLE,
    OwnedInitialLoopbackFixture,
};
use pixh_team::{Command as T, MemberId, MemberKind, Scope, TaskId, TaskKind};
use project_fixture_custody::FixtureCustody;

/// Read-only native fixture setup facts; no HostProfile, provider key, actor
/// constructor, renderer state, grant, or permission to dispatch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrivateProjectFixtureSetup {
    pub scope: Scope,
    pub task: TaskId,
    pub member: MemberId,
    pub member_revision: u64,
    pub revision: u64,
    pub profile: ProviderVersion,
    pub provider_catalog_revision: u64,
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    pub local_read_rehearsal: bool,
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub continuation_rehearsal: bool,
}

pub struct PrivateProjectInitialFixture {
    actor: Option<Arc<CatalogActor>>,
    custody: Arc<FixtureCustody>,
    setup: Option<PrivateProjectFixtureSetup>,
    cleanup_attempted: bool,
    lease_issued: bool,
}

/// One-time explicitly fixture-only transfer into the trusted native
/// runtime worker. This actor can only write to the owned synthetic scratch
/// and its exact fixture journal/provider routes; no user profile escape.
pub struct PrivateProjectFixtureRuntimeLease {
    actor: Arc<CatalogActor>,
    setup: PrivateProjectFixtureSetup,
}
impl PrivateProjectFixtureRuntimeLease {
    pub fn into_restricted_actor(self) -> (Arc<CatalogActor>, PrivateProjectFixtureSetup) {
        (self.actor, self.setup)
    }
}

fn scope() -> Scope {
    Scope {
        workspace: WorkspaceId::new(1).expect("fixed fixture workspace"),
        epoch: WorkspaceEpoch::new(1).expect("fixed fixture epoch"),
    }
}

fn bootstrap(
    service: &mut HostService,
    auth: &HostAuthority,
    custody: Arc<FixtureCustody>,
) -> Result<(), StoreError> {
    service.verify_authority(auth)?;
    custody.check(service.store.profile.root())?;
    if service.store.state != Catalog::default()
        || service.store.head.revision != 0
        || service.store.head.entries != 0
        || schema_version(&service.store.conn)? != VERSION
        || service.store.initial_fixture.is_some()
        || service.capabilities.runtime
        || service.team_enabled
        || service.team_execution_enabled
        || service.ordinary_v7_fixture
    {
        return Err(StoreError::CapabilitiesDisabled);
    }
    service.store.initial_fixture = Some(custody);
    let scope = scope();
    let created = service.store.execute(
        None,
        0,
        |_| {
            Ok(Record::Create {
                workspace: scope.workspace,
                epoch: scope.epoch,
                capacity: 2,
                title: "Fixture desk".into(),
            })
        },
        true,
    )?;
    if created.disposition != Disposition::Committed
        || created.revision != 1
        || created.intent.is_some()
    {
        return Err(StoreError::OutcomeUnknown);
    }
    let selected =
        service
            .store
            .execute(None, 1, |_| Ok(Record::Select(Some(scope.workspace))), true)?;
    if selected.disposition != Disposition::Committed
        || selected.revision != 2
        || selected.intent.is_some()
    {
        return Err(StoreError::OutcomeUnknown);
    }
    // Same actor, same leased profile and existing verified backup/migration
    // machinery. No v7 ordinary open or caller-supplied existing database.
    for (mode, version) in [
        (OpenMode::Team, TEAM_VERSION),
        (OpenMode::TeamQueue, TEAM_QUEUE_VERSION),
        (OpenMode::ProjectToolProduct, PRODUCT_TOOL_VERSION),
    ] {
        service.store.enable_catalog_schema(2, mode)?;
        if schema_version(&service.store.conn)? != version {
            return Err(StoreError::OutcomeUnknown);
        }
    }
    let (durable, head) = reconstruct(&service.store.conn)?;
    if durable != service.store.state
        || head != service.store.head
        || durable.revision != 2
        || durable.selected != Some(scope.workspace)
    {
        return Err(StoreError::OutcomeUnknown);
    }
    // Only this private fixture actor can set this non-test compatibility
    // flag. Journal admission remains independently restricted by mode.
    service.ordinary_v7_fixture = true;
    Ok(())
}

impl PrivateProjectInitialFixture {
    /// Create exactly one synthetic workspace/seat/task and enabled local
    /// metadata for the provider-owned listener. No user input or dispatch.
    pub fn new(endpoint: &OwnedInitialLoopbackFixture) -> Result<Self, StoreError> {
        let (custody, profile) = FixtureCustody::create(endpoint.destination())?;
        Self::with_custody(custody, profile)
    }
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    pub fn new_local_read(endpoint: &OwnedInitialLoopbackFixture) -> Result<Self, StoreError> {
        let (custody, profile) = FixtureCustody::create_local_read(endpoint.destination())?;
        Self::with_custody(custody, profile)
    }
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub fn new_continuation(
        endpoint: &pixh_provider::registry::project_evidence::owned_continuation_fixture::OwnedContinuationLoopbackFixture,
    ) -> Result<Self, StoreError> {
        let (custody, profile) = FixtureCustody::create_continuation(endpoint.destination())?;
        Self::with_custody(custody, profile)
    }
    fn with_custody(
        custody: Arc<FixtureCustody>,
        profile: HostProfile,
    ) -> Result<Self, StoreError> {
        let actor_custody = Arc::clone(&custody);
        let actor = match CatalogActor::open_mode_with_bootstrap(
            profile,
            HostCapabilities::default(),
            OpenMode::Ordinary,
            true,
            move |service, auth| bootstrap(service, auth, actor_custody),
        ) {
            Ok(actor) => actor,
            Err(error) => {
                // Private startup failure already dropped sender and joined.
                // Only remove known owned files; a mismatch leaves scratch.
                let _ = custody.cleanup(false);
                return Err(error);
            }
        };
        let mut owner = Self {
            actor: Some(Arc::new(actor)),
            custody,
            setup: None,
            cleanup_attempted: false,
            lease_issued: false,
        };
        let result = owner.initialize();
        match result {
            Ok(setup) => {
                owner.setup = Some(setup);
                Ok(owner)
            }
            Err(error) => {
                // Drop/close joins before cleanup, including this early error.
                owner.close(false)?;
                Err(error)
            }
        }
    }
    fn actor(&self) -> Result<&CatalogActor, StoreError> {
        self.actor.as_deref().ok_or(StoreError::Unavailable)
    }
    fn initialize(&self) -> Result<PrivateProjectFixtureSetup, StoreError> {
        let actor = self.actor()?;
        let scope = scope();
        actor.enable_team_catalog(2)?;
        let member = actor
            .mutate_team(
                scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Fixture seat".into(),
                    role_label: FIXTURE_MEMBER_ROLE.into(),
                },
            )?
            .snapshot
            .members
            .into_iter()
            .next()
            .ok_or(StoreError::OutcomeUnknown)?;
        let task = actor
            .mutate_team(
                scope,
                3,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: FIXTURE_TASK_TITLE.into(),
                    description: FIXTURE_TASK_DESCRIPTION.into(),
                    dependencies: vec![],
                },
            )?
            .snapshot
            .tasks
            .into_iter()
            .next()
            .ok_or(StoreError::OutcomeUnknown)?
            .task;
        actor.mutate_team(
            scope,
            4,
            TeamAction::Change(T::Assign {
                task: task.id,
                expected_assignment_revision: task.assignment_revision,
                member: Some(member.id),
            }),
        )?;
        let execution = actor.enable_team_execution(5)?;
        if execution.revision != 5
            || !execution.execution_enabled
            || !execution.execution_storage
            || execution.runtime_enabled
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let runtime = actor.enable_model_runtime(5)?;
        if runtime.revision != 5 || !runtime.runtime_enabled {
            return Err(StoreError::OutcomeUnknown);
        }
        let created = actor.create_provider_profile(
            0,
            ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                self.custody.destination(),
                FIXTURE_MODEL,
            )?,
        )?;
        if created.catalog_revision != 1
            || created.version != (ProviderVersion { id: 1, revision: 1 })
            || created.state != ProfileState::Disabled
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let enabled = actor.set_provider_profile_state(
            created.catalog_revision,
            created.version,
            ProfileState::Enabled,
        )?;
        if enabled.catalog_revision != 2
            || enabled.version != (ProviderVersion { id: 1, revision: 2 })
            || enabled.state != ProfileState::Enabled
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let metadata =
            actor.enabled_provider_metadata(enabled.catalog_revision, enabled.version)?;
        if metadata.destination() != self.custody.destination()
            || metadata.model() != FIXTURE_MODEL
            || metadata.mode() != ProfileMode::Anonymous
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let snapshot = actor.snapshot()?;
        if snapshot.revision != 5 || !snapshot.runs.is_empty() || !snapshot.capabilities.runtime {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(PrivateProjectFixtureSetup {
            scope,
            task: task.id,
            member: member.id,
            member_revision: member.config_revision,
            revision: 5,
            profile: enabled.version,
            provider_catalog_revision: enabled.catalog_revision,
            #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
            local_read_rehearsal: self.custody.local_read(),
            #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
            continuation_rehearsal: self.custody.continuation(),
        })
    }
    pub fn setup(&self) -> Result<PrivateProjectFixtureSetup, StoreError> {
        self.setup.ok_or(StoreError::Unavailable)
    }
    /// Read the one actual terminal fixture run, including a lost admission
    /// acknowledgement. No recovered dispatch token or replay.
    pub fn current_revision(&self) -> Result<u64, StoreError> {
        Ok(self.actor()?.snapshot()?.revision)
    }
    pub fn read_closed(
        &self,
    ) -> Result<super::project_initial_actor::ProjectInitialFixtureOutcome, StoreError> {
        self.actor()?.read_project_initial_fixture_outcome()
    }
    /// Read-only exact terminal verification through the same actor and database.
    pub fn verify_closed(
        &self,
        outcome: super::project_initial_actor::ProjectInitialFixtureOutcome,
    ) -> Result<(), StoreError> {
        self.actor()?
            .verify_project_initial_fixture_outcome(outcome)
    }
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub fn read_continuation_closed(
        &self,
    ) -> Result<super::ProjectContinuationFixtureOutcome, StoreError> {
        self.actor()?.read_continuation_fixture_outcome()
    }
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub fn verify_continuation_closed(
        &self,
        outcome: super::ProjectContinuationFixtureOutcome,
    ) -> Result<(), StoreError> {
        self.actor()?.verify_continuation_fixture_outcome(outcome)
    }
    /// Final private Stage B acceptance: actual independent read-only
    /// reopen of the exact same SQLite file after the writer joins.
    /// An unresolved or nonterminal fixture never produces this proof.
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub fn finish_continuation_verified(
        &mut self,
        expected: super::ProjectContinuationFixtureOutcome,
    ) -> Result<(), StoreError> {
        use super::ProjectContinuationFixtureOutcome;
        if self.cleanup_attempted
            || !self.custody.continuation()
            || self
                .actor
                .as_ref()
                .is_none_or(|actor| Arc::strong_count(actor) != 1)
        {
            return Err(StoreError::Unavailable);
        }
        // Verify exact result/terminal body/revision/fence against the
        // current sole writer before independently retaining its chain.
        self.verify_continuation_closed(expected)?;
        let (revision, tag) = match expected {
            ProjectContinuationFixtureOutcome::BeforeDisclosure(outcome) => {
                (outcome.closed_revision, 29)
            }
            ProjectContinuationFixtureOutcome::AfterDisclosure(outcome) => (
                outcome.closed_revision,
                if outcome.final_body.is_some() { 28 } else { 29 },
            ),
        };
        let proof = self.custody.capture_terminal_reopen(revision, tag)?;
        let actor = self.actor.take().ok_or(StoreError::Unavailable)?;
        let actor = match Arc::try_unwrap(actor) {
            Ok(actor) => actor,
            Err(actor) => {
                self.actor = Some(actor);
                return Err(StoreError::Unavailable);
            }
        };
        // No later cleanup attempt after any join/reopen uncertainty.
        self.cleanup_attempted = true;
        actor.shutdown()?;
        self.custody.verify_terminal_reopen(proof)?;
        self.custody.cleanup(true)
    }

    /// Issued once before provider activation. No ordinary actor getter or
    /// caller-selected storage; wrapper retains its join/cleanup reference.
    pub fn take_runtime_lease(&mut self) -> Result<PrivateProjectFixtureRuntimeLease, StoreError> {
        if self.lease_issued {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let setup = self.setup()?;
        let actor = self.actor.as_ref().ok_or(StoreError::Unavailable)?;
        self.custody.check(self.custody.path_for_owner())?;
        let snapshot = actor.snapshot()?;
        let metadata =
            actor.enabled_provider_metadata(setup.provider_catalog_revision, setup.profile)?;
        if snapshot.revision != setup.revision
            || !snapshot.runs.is_empty()
            || !snapshot.capabilities.runtime
            || metadata.destination() != self.custody.destination()
            || metadata.model() != FIXTURE_MODEL
            || metadata.mode() != ProfileMode::Anonymous
        {
            return Err(StoreError::OutcomeUnknown);
        }
        self.lease_issued = true;
        Ok(PrivateProjectFixtureRuntimeLease {
            actor: Arc::clone(actor),
            setup,
        })
    }
    fn close(&mut self, complete: bool) -> Result<(), StoreError> {
        if self.cleanup_attempted {
            return Err(StoreError::Unavailable);
        }
        let actor = self.actor.take().ok_or(StoreError::Unavailable)?;
        let actor = match Arc::try_unwrap(actor) {
            Ok(actor) => actor,
            Err(actor) => {
                self.actor = Some(actor);
                return Err(StoreError::Unavailable);
            }
        };
        self.cleanup_attempted = true;
        actor.shutdown()?;
        self.custody.cleanup(complete)
    }
    /// Success only after actual actor join and exact known-file removal.
    pub fn finish(&mut self) -> Result<(), StoreError> {
        self.close(true)
    }
}
impl Drop for PrivateProjectInitialFixture {
    fn drop(&mut self) {
        // Never recursively remove or delete after an unproved join.
        if !self.cleanup_attempted && self.actor.is_some() {
            let _ = self.close(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_provider::registry::{
        ActivationCredential, ApprovedProfile, ModelId, ProfileId, ProfileSetupTransport,
        ProfileVersion, ProviderRegistry, project_evidence::ProjectProviderRequirement,
    };
    use pixh_provider::{
        profile::AuthenticationMode, project_tool::InitialProjectRequest, transport::Endpoint,
    };

    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    #[test]
    fn continuation_reopen_refuses_nonterminal_and_wrong_tag_without_writing() {
        let listener = pixh_provider::registry::project_evidence::owned_continuation_fixture::OwnedContinuationLoopbackFixture::bind().unwrap();
        let mut fixture = PrivateProjectInitialFixture::new_continuation(&listener).unwrap();
        let revision = fixture.current_revision().unwrap();
        for tag in [28, 29, 27] {
            assert!(
                fixture
                    .custody
                    .capture_terminal_reopen(revision, tag)
                    .is_err()
            );
            assert_eq!(fixture.current_revision().unwrap(), revision);
        }
        listener.untouched().unwrap();
        fixture.finish().unwrap();
    }

    #[test]
    fn owned_scratch_restricts_every_bootstrap_and_provider_write() {
        let socket = OwnedInitialLoopbackFixture::bind().unwrap();
        let mut fixture = PrivateProjectInitialFixture::new(&socket).unwrap();
        let setup = fixture.setup().unwrap();
        let path = fixture.custody.path().to_owned();
        let actor = fixture.actor().unwrap();
        assert_eq!(setup.revision, 5);
        assert!(
            actor
                .queue_local(setup.scope.workspace, setup.scope.epoch, 5)
                .is_err()
        );
        assert!(
            actor
                .create_workspace(
                    5,
                    WorkspaceId::new(9).unwrap(),
                    WorkspaceEpoch::new(2).unwrap(),
                    "Foreign",
                    2
                )
                .is_err()
        );
        assert!(actor.select_workspace(5, None).is_err());
        assert!(
            actor
                .create_provider_profile(
                    2,
                    ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                        "http://127.0.0.1:1/v1/chat/completions",
                        "foreign"
                    )
                    .unwrap()
                )
                .is_err()
        );
        assert!(
            actor
                .set_provider_profile_state(2, setup.profile, ProfileState::Disabled)
                .is_err()
        );
        let activated = actor
            .activate_provider_profile(setup.provider_catalog_revision, setup.profile)
            .unwrap();
        assert_eq!(activated.catalog_revision, 3);
        assert!(
            actor
                .activate_provider_profile(activated.catalog_revision, activated.version)
                .is_err()
        );
        let preview = actor
            .preview_team_member_profile(TeamMemberProfileRequest {
                scope: setup.scope,
                expected_revision: 5,
                member: setup.member,
                member_revision: setup.member_revision,
                expected_binding_revision: None,
                provider_catalog_revision: activated.catalog_revision,
                profile: activated.version,
            })
            .unwrap();
        let (receipt, configured) = actor.bind_team_member_profile(preview).unwrap();
        assert_eq!(receipt.revision, 6);
        let metadata = actor
            .enabled_provider_metadata(activated.catalog_revision, activated.version)
            .unwrap();
        let model = ModelId::new(FIXTURE_MODEL).unwrap();
        let profile = ProfileVersion::new(
            ProfileId::from_raw(activated.version.id).unwrap(),
            activated.version.revision,
        )
        .unwrap();
        let registry = ProviderRegistry::from_persisted_activation(
            profile,
            ApprovedProfile::confirmed_by_host(
                Endpoint::local_model_http(metadata.destination()).unwrap(),
                model.clone(),
                AuthenticationMode::Anonymous,
            ),
            ActivationCredential::from_native_input(None),
        )
        .unwrap();
        let required = ProjectProviderRequirement {
            profile,
            model: &model,
            protocol: metadata.protocol(),
            authentication: AuthenticationMode::Anonymous,
            transport: ProfileSetupTransport::LocalLoopbackAnonymous,
            canonical_destination: metadata.destination(),
        };
        let authority = registry.bind_native_project_authority(&required).unwrap();
        let snapshot = actor.read_team(setup.scope, 6).unwrap();
        let context =
            team_dispatch::team_request_context(&snapshot, setup.scope, setup.task, 6, |id| {
                actor.read_team_execution(setup.scope, 6, id)
            })
            .unwrap();
        assert_eq!(configured.member, context.task.member);
        let request = serde_json::json!({"model":FIXTURE_MODEL,"stream":true,"n":1,"messages":[{"role":"user","content":context.text}]});
        let initial = || InitialProjectRequest::prepare(request.clone(), context.digest).unwrap();
        let challenge = registry
            .initial_project_tool_challenge(profile, model.clone(), initial())
            .unwrap();
        let prepared = registry
            .confirm_initial_project_tool_by_host(challenge)
            .unwrap();
        let binding = prepared.binding();
        let verified = registry
            .verify_native_project_initial_preparation(
                &authority,
                &required,
                prepared,
                initial(),
                binding,
            )
            .unwrap();
        // Actual per-store fixture mode admits precisely the dedicated queue
        // and arm. Fixture-only receipt issuer still has no transport path.
        let arm = actor
            .admit_project_initial_fixture(setup.scope, setup.task, 6, verified)
            .unwrap();
        let _consumed = actor.consume_project_initial_arm_fixture(arm).unwrap();
        let snapshot = actor.snapshot().unwrap();
        assert_eq!(snapshot.revision, 8);
        assert_eq!(snapshot.runs.len(), 1);
        assert_eq!(snapshot.runs[0].phase, "dispatch-uncertain");
        // Explicit scratch-only teardown (not a settlement/effect claim).
        fixture.finish().unwrap();
        assert!(!path.exists());
        socket.untouched().unwrap();
    }

    #[test]
    fn owned_fixture_cleanup_refuses_foreign_entry_and_active_actor_clone() {
        let socket = OwnedInitialLoopbackFixture::bind().unwrap();
        let mut fixture = PrivateProjectInitialFixture::new(&socket).unwrap();
        let path = fixture.custody.path().to_owned();
        let clone = Arc::clone(fixture.actor.as_ref().unwrap());
        assert!(fixture.finish().is_err());
        assert!(path.exists());
        drop(clone);
        // Actual complete inventory is validated before touching even known
        // files. A temporary unknown fixture-only file must block cleanup.
        let foreign = path.join("unexpected");
        fs::write(&foreign, b"fixed synthetic unrelated file").unwrap();
        assert!(fixture.finish().is_err());
        assert!(path.join(DB).exists() && foreign.exists());
        // The test owns this exact extra file; remove it explicitly, then
        // retry direct custody cleanup only after prior finish joined actor.
        fs::remove_file(foreign).unwrap();
        fixture.custody.cleanup(true).unwrap();
        assert!(!path.exists());
        socket.untouched().unwrap();
    }
}
