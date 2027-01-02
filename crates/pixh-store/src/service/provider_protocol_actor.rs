//! Explicit metadata-only protocol activation through the sole CatalogActor.
//! No credential, provider worker, launch, transcript mutation, new journal
//! record, or renderer IPC. All previews carry process-local host authority
//! and exact catalog/provider revisions; actual native approval remains a
//! trusted owner responsibility. Existing v2 provider schema/lease reused.
use super::*;

pub struct ProtocolActorMigrationPreview {
    authority: Arc<()>,
    global_revision: u64,
    provider_revision: u64,
    profile_count: usize,
    before_sha256: [u8; 32],
}
impl ProtocolActorMigrationPreview {
    pub fn global_revision(&self) -> u64 {
        self.global_revision
    }
    pub fn provider_revision(&self) -> u64 {
        self.provider_revision
    }
    pub fn profile_count(&self) -> usize {
        self.profile_count
    }
    pub fn before_sha256(&self) -> [u8; 32] {
        self.before_sha256
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolActorOperation {
    ChangeState(ProfileState),
    ActivateGeneration,
}

/// Native-only private destination review, not a credential or worker permit.
pub struct ProtocolActorChangePreview {
    authority: Arc<()>,
    global_revision: u64,
    metadata: ProtocolProviderMetadata,
    operation: ProtocolActorOperation,
}
impl ProtocolActorChangePreview {
    pub fn global_revision(&self) -> u64 {
        self.global_revision
    }
    pub fn metadata(&self) -> &ProtocolProviderMetadata {
        &self.metadata
    }
    pub fn operation(&self) -> ProtocolActorOperation {
        self.operation
    }
}

/// Activation metadata is available only after a positively acknowledged
/// exact activation generation commit. It does not authorize sending: no
/// protocol-aware model journal/worker exists in this feature.
pub struct ProtocolActorChangeReceipt {
    commit: ProviderCommit,
    activation: Option<ProtocolProviderMetadata>,
}
impl ProtocolActorChangeReceipt {
    pub fn commit(&self) -> ProviderCommit {
        self.commit
    }
    pub fn activation_metadata(&self) -> Option<&ProtocolProviderMetadata> {
        self.activation.as_ref()
    }
}

impl HostService {
    fn protocol_global(&self, auth: &HostAuthority, expected: u64) -> Result<(), StoreError> {
        self.model_runtime_authority(auth)?;
        if self.store.state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        if self.store.write_mode()?.initial_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        // The C5/project v7 actor and its owned compatibility proof are
        // independently gated. Do not extend that authority here.
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        if self.store.project_storage_compatible.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
        if self.store.project_storage_readonly.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }

    fn protocol_snapshot(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<ProtocolProviderSnapshot, StoreError> {
        self.protocol_global(auth, expected)?;
        self.actor_provider_profiles(auth)?.protocol_snapshot()
    }
    fn preview_protocol_migration(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<ProtocolActorMigrationPreview, StoreError> {
        self.protocol_global(auth, expected)?;
        let plan = self
            .actor_provider_profiles(auth)?
            .protocol_migration_plan()?;
        Ok(ProtocolActorMigrationPreview {
            authority: Arc::clone(&auth.identity),
            global_revision: expected,
            provider_revision: plan.revision(),
            profile_count: plan.profile_count(),
            before_sha256: plan.before_sha256(),
        })
    }
    fn commit_protocol_migration(
        &mut self,
        auth: &HostAuthority,
        preview: ProtocolActorMigrationPreview,
    ) -> Result<ProtocolMigrationReceipt, StoreError> {
        self.protocol_global(auth, preview.global_revision)?;
        if !Arc::ptr_eq(&preview.authority, &auth.identity) {
            return Err(StoreError::Unauthorized);
        }
        let mut catalog = self.actor_provider_profiles(auth)?;
        // The original adapter borrow ended before the native modal. Mint
        // an exact fresh same-lease plan and compare EVERY reviewed field.
        let fresh = catalog.protocol_migration_plan()?;
        if fresh.revision() != preview.provider_revision
            || fresh.profile_count() != preview.profile_count
            || fresh.before_sha256() != preview.before_sha256
        {
            return Err(StoreError::RevisionConflict);
        }
        catalog.migrate_protocol_metadata_after_host_approval(fresh)
    }
    fn create_protocol_metadata(
        &mut self,
        auth: &HostAuthority,
        global: u64,
        expected: u64,
        metadata: ApprovedAnthropicMetadata,
    ) -> Result<ProviderCommit, StoreError> {
        self.protocol_global(auth, global)?;
        self.actor_provider_profiles(auth)?
            .create_anthropic_metadata(expected, metadata)
    }
    fn preview_protocol_change(
        &mut self,
        auth: &HostAuthority,
        global: u64,
        expected: u64,
        version: ProviderVersion,
        operation: ProtocolActorOperation,
    ) -> Result<ProtocolActorChangePreview, StoreError> {
        self.protocol_global(auth, global)?;
        let metadata = self
            .actor_provider_profiles(auth)?
            .protocol_metadata(expected, version)?;
        Self::protocol_operation_allowed(&metadata, operation)?;
        Ok(ProtocolActorChangePreview {
            authority: Arc::clone(&auth.identity),
            global_revision: global,
            metadata,
            operation,
        })
    }
    fn protocol_operation_allowed(
        metadata: &ProtocolProviderMetadata,
        operation: ProtocolActorOperation,
    ) -> Result<(), StoreError> {
        let row = metadata.summary();
        if row.protocol != ProviderProtocol::AnthropicMessages
            || row.credential_policy != ProviderCredentialPolicy::FreshAnthropicApiKey
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        match operation {
            ProtocolActorOperation::ChangeState(next)
                if row.state != ProfileState::Removed && row.state != next =>
            {
                Ok(())
            }
            ProtocolActorOperation::ActivateGeneration if row.state == ProfileState::Enabled => {
                Ok(())
            }
            _ => Err(StoreError::InvalidInput),
        }
    }
    fn commit_protocol_change(
        &mut self,
        auth: &HostAuthority,
        preview: ProtocolActorChangePreview,
    ) -> Result<ProtocolActorChangeReceipt, StoreError> {
        self.protocol_global(auth, preview.global_revision)?;
        if !Arc::ptr_eq(&preview.authority, &auth.identity) {
            return Err(StoreError::Unauthorized);
        }
        let expected = preview.metadata.catalog_revision();
        let version = preview.metadata.summary().version;
        let mut catalog = self.actor_provider_profiles(auth)?;
        let current = catalog.protocol_metadata(expected, version)?;
        if current.summary() != preview.metadata.summary()
            || current.destination() != preview.metadata.destination()
        {
            return Err(StoreError::RevisionConflict);
        }
        Self::protocol_operation_allowed(&current, preview.operation)?;
        let commit = match preview.operation {
            ProtocolActorOperation::ChangeState(next) => {
                catalog.set_anthropic_state(expected, version, next)?
            }
            ProtocolActorOperation::ActivateGeneration => {
                catalog.record_anthropic_activation(expected, version)?
            }
        };
        let activation = if preview.operation == ProtocolActorOperation::ActivateGeneration {
            // Positive exact durable readback after commit. An uncertain
            // read is never an activation receipt or a retry instruction.
            let metadata = catalog
                .protocol_metadata(commit.catalog_revision, commit.version)
                .map_err(|_| StoreError::OutcomeUnknown)?;
            if metadata.summary().state != ProfileState::Enabled
                || metadata.summary().protocol != ProviderProtocol::AnthropicMessages
                || metadata.summary().credential_policy
                    != ProviderCredentialPolicy::FreshAnthropicApiKey
                || metadata.summary().model != current.summary().model
                || metadata.destination() != current.destination()
            {
                return Err(StoreError::OutcomeUnknown);
            }
            Some(metadata)
        } else {
            None
        };
        #[cfg(feature = "provider-protocol-journal")]
        {
            self.live_protocol_activation = activation
                .as_ref()
                .map(|_| (commit.catalog_revision, commit.version));
        }
        Ok(ProtocolActorChangeReceipt { commit, activation })
    }
    fn enabled_anthropic_metadata(
        &self,
        auth: &HostAuthority,
        global: u64,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolProviderMetadata, StoreError> {
        self.protocol_global(auth, global)?;
        ProviderCatalog::read_existing_enabled_anthropic(&self.store, expected, version)
    }
}

pub(super) enum ProtocolActorCommand {
    Snapshot(
        u64,
        SyncSender<Result<ProtocolProviderSnapshot, StoreError>>,
    ),
    PreviewMigration(
        u64,
        SyncSender<Result<ProtocolActorMigrationPreview, StoreError>>,
    ),
    CommitMigration(
        ProtocolActorMigrationPreview,
        SyncSender<Result<ProtocolMigrationReceipt, StoreError>>,
    ),
    Create(
        u64,
        u64,
        ApprovedAnthropicMetadata,
        SyncSender<Result<ProviderCommit, StoreError>>,
    ),
    PreviewChange(
        u64,
        u64,
        ProviderVersion,
        ProtocolActorOperation,
        SyncSender<Result<ProtocolActorChangePreview, StoreError>>,
    ),
    CommitChange(
        ProtocolActorChangePreview,
        SyncSender<Result<ProtocolActorChangeReceipt, StoreError>>,
    ),
    EnabledMetadata(
        u64,
        u64,
        ProviderVersion,
        SyncSender<Result<ProtocolProviderMetadata, StoreError>>,
    ),
}

impl ProtocolActorCommand {
    pub(super) fn handle(self, service: &mut HostService, auth: &HostAuthority) {
        match self {
            Self::Snapshot(global, reply) => {
                let _ = reply.send(service.protocol_snapshot(auth, global));
            }
            Self::PreviewMigration(global, reply) => {
                let _ = reply.send(service.preview_protocol_migration(auth, global));
            }
            Self::CommitMigration(preview, reply) => {
                let _ = reply.send(service.commit_protocol_migration(auth, preview));
            }
            Self::Create(global, expected, metadata, reply) => {
                let _ =
                    reply.send(service.create_protocol_metadata(auth, global, expected, metadata));
            }
            Self::PreviewChange(global, expected, version, operation, reply) => {
                let _ = reply.send(
                    service.preview_protocol_change(auth, global, expected, version, operation),
                );
            }
            Self::CommitChange(preview, reply) => {
                let _ = reply.send(service.commit_protocol_change(auth, preview));
            }
            Self::EnabledMetadata(global, expected, version, reply) => {
                let _ =
                    reply.send(service.enabled_anthropic_metadata(auth, global, expected, version));
            }
        }
    }
}

impl CatalogActor {
    fn protocol_send<T>(
        &self,
        command: impl FnOnce(SyncSender<Result<T, StoreError>>) -> ProtocolActorCommand,
    ) -> Result<T, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProtocolProvider(Box::new(command(tx))))?;
        receive(rx)
    }

    /// Explicit native setup only after model runtime opt-in; never startup.
    pub fn protocol_provider_snapshot(
        &self,
        global: u64,
    ) -> Result<ProtocolProviderSnapshot, StoreError> {
        self.protocol_send(|reply| ProtocolActorCommand::Snapshot(global, reply))
    }
    pub fn preview_protocol_provider_migration(
        &self,
        global: u64,
    ) -> Result<ProtocolActorMigrationPreview, StoreError> {
        self.protocol_send(|reply| ProtocolActorCommand::PreviewMigration(global, reply))
    }
    /// Consume only after actual native migration approval (existing v1 DB
    /// backup and exact v2 schema); no renderer approval or implicit migration.
    pub fn commit_protocol_provider_migration_after_host_approval(
        &self,
        preview: ProtocolActorMigrationPreview,
    ) -> Result<ProtocolMigrationReceipt, StoreError> {
        self.protocol_send(|reply| ProtocolActorCommand::CommitMigration(preview, reply))
    }
    /// ApprovedAnthropicMetadata is only minted by trusted native host after
    /// explicit HTTPS Messages setup review; no credentials are persisted.
    pub fn create_anthropic_provider_metadata(
        &self,
        global: u64,
        expected: u64,
        metadata: ApprovedAnthropicMetadata,
    ) -> Result<ProviderCommit, StoreError> {
        self.protocol_send(|reply| ProtocolActorCommand::Create(global, expected, metadata, reply))
    }
    pub fn preview_anthropic_provider_change(
        &self,
        global: u64,
        expected: u64,
        version: ProviderVersion,
        operation: ProtocolActorOperation,
    ) -> Result<ProtocolActorChangePreview, StoreError> {
        self.protocol_send(|reply| {
            ProtocolActorCommand::PreviewChange(global, expected, version, operation, reply)
        })
    }
    /// Native typed affirmative decision for exact preview. Enabling a
    /// v2 Anthropic row makes old/nonfeature builds refuse that metadata;
    /// no actual protocol-aware model worker or dispatch is activated.
    pub fn commit_anthropic_provider_change_after_host_approval(
        &self,
        preview: ProtocolActorChangePreview,
    ) -> Result<ProtocolActorChangeReceipt, StoreError> {
        self.protocol_send(|reply| ProtocolActorCommand::CommitChange(preview, reply))
    }
    /// Native-only metadata readback; never a model admission token.
    pub fn enabled_anthropic_provider_metadata(
        &self,
        global: u64,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolProviderMetadata, StoreError> {
        self.protocol_send(|reply| {
            ProtocolActorCommand::EnabledMetadata(global, expected, version, reply)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    const URL: &str = "https://api.example.invalid/v1/messages";
    const MODEL: &str = "fixture-anthropic";
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let parent = std::env::temp_dir().canonicalize().unwrap();
            loop {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = parent.join(format!("pixh-protocol-actor-{}-{id}", std::process::id()));
                let builder = fs::DirBuilder::new();
                #[cfg(unix)]
                let builder = {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut builder = builder;
                    builder.mode(0o700);
                    builder
                };
                match builder.create(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("fixture unavailable: {e}"),
                }
            }
        }
        fn profile(&self) -> HostProfile {
            HostProfile::open(&self.0.join("app")).unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn actor(scratch: &Scratch) -> CatalogActor {
        CatalogActor::open(
            scratch.profile(),
            HostCapabilities {
                runtime: false,
                teams: true,
            },
        )
        .unwrap()
    }
    fn create_scope(actor: &CatalogActor) -> TranscriptScope {
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 2)
            .unwrap();
        assert_eq!(actor.select_workspace(1, Some(scope.workspace)).unwrap(), 2);
        scope
    }
    fn metadata() -> ApprovedAnthropicMetadata {
        ApprovedAnthropicMetadata::confirmed_by_host(URL, MODEL).unwrap()
    }

    #[test]
    fn exact_protocol_metadata_activation_never_creates_legacy_model_admission() {
        let scratch = Scratch::new();
        let holder = actor(&scratch);
        let scope = create_scope(&holder);
        assert!(matches!(
            holder.protocol_provider_snapshot(2),
            Err(StoreError::CapabilitiesDisabled)
        ));
        holder.enable_model_runtime(2).unwrap();
        assert_eq!(
            holder.protocol_provider_snapshot(2).unwrap().schema_version,
            1
        );
        let stale = holder.preview_protocol_provider_migration(2).unwrap();
        let old = holder
            .create_provider_profile(
                0,
                ApprovedProviderMetadata::confirmed_by_host(
                    "https://api.example.invalid/v1/chat/completions",
                    "legacy-fixture",
                    ProfileMode::Anonymous,
                )
                .unwrap(),
            )
            .unwrap();
        assert!(matches!(
            holder.commit_protocol_provider_migration_after_host_approval(stale),
            Err(StoreError::RevisionConflict)
        ));
        let plan = holder.preview_protocol_provider_migration(2).unwrap();
        let before = plan.before_sha256();
        let migration = holder
            .commit_protocol_provider_migration_after_host_approval(plan)
            .unwrap();
        assert_eq!(migration.revision, old.catalog_revision);
        assert_eq!(migration.before_sha256, before);
        assert_ne!(migration.before_sha256, migration.after_sha256);
        assert_eq!(
            holder.protocol_provider_snapshot(2).unwrap().schema_version,
            2
        );

        let created = holder
            .create_anthropic_provider_metadata(2, migration.revision, metadata())
            .unwrap();
        assert_eq!(created.state, ProfileState::Disabled);
        assert_eq!(holder.provider_snapshot().unwrap().profiles.len(), 1);
        assert!(matches!(
            holder.set_provider_profile_state(
                created.catalog_revision,
                created.version,
                ProfileState::Enabled
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            holder.activate_provider_profile(created.catalog_revision, created.version),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            holder.preview_anthropic_provider_change(
                2,
                created.catalog_revision,
                created.version,
                ProtocolActorOperation::ActivateGeneration
            ),
            Err(StoreError::InvalidInput)
        ));
        let approve = holder
            .preview_anthropic_provider_change(
                2,
                created.catalog_revision,
                created.version,
                ProtocolActorOperation::ChangeState(ProfileState::Enabled),
            )
            .unwrap();
        assert_eq!(approve.metadata().destination(), URL);
        assert_eq!(
            approve.metadata().summary().protocol,
            ProviderProtocol::AnthropicMessages
        );
        assert_eq!(
            approve.metadata().summary().credential_policy,
            ProviderCredentialPolicy::FreshAnthropicApiKey
        );
        let enabled = holder
            .commit_anthropic_provider_change_after_host_approval(approve)
            .unwrap();
        assert_eq!(enabled.commit().state, ProfileState::Enabled);
        assert!(enabled.activation_metadata().is_none());
        assert!(matches!(
            holder.enabled_provider_metadata(
                enabled.commit().catalog_revision,
                enabled.commit().version
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));

        let stale = holder
            .preview_anthropic_provider_change(
                2,
                enabled.commit().catalog_revision,
                enabled.commit().version,
                ProtocolActorOperation::ActivateGeneration,
            )
            .unwrap();
        let user = holder
            .append_user_message_body_local(2, scope, "fixture question")
            .unwrap();
        assert!(matches!(
            holder.commit_anthropic_provider_change_after_host_approval(stale),
            Err(StoreError::RevisionConflict)
        ));
        let plan = holder
            .preview_anthropic_provider_change(
                user.revision,
                enabled.commit().catalog_revision,
                enabled.commit().version,
                ProtocolActorOperation::ActivateGeneration,
            )
            .unwrap();
        let activated = holder
            .commit_anthropic_provider_change_after_host_approval(plan)
            .unwrap();
        let proof = activated.activation_metadata().unwrap();
        assert_eq!(proof.summary().version, activated.commit().version);
        assert_eq!(proof.summary().state, ProfileState::Enabled);
        assert_eq!(proof.destination(), URL);
        assert_eq!(proof.summary().model, MODEL);
        assert_eq!(
            activated.commit().catalog_revision,
            enabled.commit().catalog_revision + 1
        );
        assert_eq!(
            activated.commit().version.revision,
            enabled.commit().version.revision + 1
        );
        let selection = ModelSelection {
            profile_id: proof.summary().version.id,
            profile_revision: proof.summary().version.revision,
            model: MODEL.to_owned(),
            context_sha256: holder
                .read_model_context(scope, user.request_id, user.revision)
                .unwrap()
                .sha256,
        };
        assert!(matches!(
            holder.admit_model_run(user.revision, scope, user.request_id, selection),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert_eq!(holder.snapshot().unwrap().revision, user.revision);
        assert!(
            holder
                .read_model_for_user(scope, user.request_id, user.revision)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            holder.activate_provider_profile(
                activated.commit().catalog_revision,
                activated.commit().version
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));

        // Keep exact metadata, but no session grant, credential, worker or
        // protocol model admission is inherited on restart.
        let commit = activated.commit();
        holder.shutdown().unwrap();
        let reopened = actor(&scratch);
        assert!(
            !reopened
                .model_runtime_setup_state()
                .unwrap()
                .runtime_enabled
        );
        assert!(matches!(
            reopened.enabled_anthropic_provider_metadata(
                user.revision,
                commit.catalog_revision,
                commit.version
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));
        reopened.enable_model_runtime(user.revision).unwrap();
        let typed = reopened
            .enabled_anthropic_provider_metadata(
                user.revision,
                commit.catalog_revision,
                commit.version,
            )
            .unwrap();
        assert_eq!(typed.summary(), proof.summary());
        assert_eq!(typed.destination(), URL);
        assert_eq!(reopened.provider_snapshot().unwrap().profiles.len(), 1);
        assert_eq!(reopened.snapshot().unwrap().revision, user.revision);
        reopened.shutdown().unwrap();
    }

    #[test]
    fn protocol_previews_cannot_cross_host_lease_or_invent_approval() {
        let scratch = Scratch::new();
        let holder = actor(&scratch);
        create_scope(&holder);
        holder.enable_model_runtime(2).unwrap();
        let preview = holder.preview_protocol_provider_migration(2).unwrap();
        holder.shutdown().unwrap();
        let reopened = actor(&scratch);
        reopened.enable_model_runtime(2).unwrap();
        assert!(matches!(
            reopened.commit_protocol_provider_migration_after_host_approval(preview),
            Err(StoreError::Unauthorized)
        ));
        assert_eq!(
            reopened
                .protocol_provider_snapshot(2)
                .unwrap()
                .schema_version,
            1
        );
        reopened.shutdown().unwrap();
    }
}
