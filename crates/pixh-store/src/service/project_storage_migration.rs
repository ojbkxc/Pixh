//! Explicit same-actor v5 -> v7 storage migration only. No ordinary v7
//! writer, native IPC registration, provider, runtime or project grant.
use super::*;
use pixh_team::Scope;
use project_storage_readonly::ProjectStorageMigrationCustody;

/// Scalar native dialog view. The actual preview below retains its private
/// actor identity, complete journal head and original on-disk custody.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectStorageMigrationView {
    pub scope: Scope,
    pub revision: u64,
    pub from_schema: i64,
    pub to_schema: i64,
}
pub struct ProjectStorageMigrationPreview {
    actor: Arc<()>,
    view: ProjectStorageMigrationView,
    head: Head,
    custody: ProjectStorageMigrationCustody,
}
pub struct ProjectStorageMigrationApproval(ProjectStorageMigrationPreview);
impl ProjectStorageMigrationPreview {
    pub fn view(&self) -> ProjectStorageMigrationView {
        self.view
    }
    /// Trusted native owner only, AFTER real affirmative native consent.
    /// No renderer boolean or serialization. The actor independently
    /// checks this exact lease, journal head, scope and held file preimage.
    pub fn approve_by_host(self) -> ProjectStorageMigrationApproval {
        ProjectStorageMigrationApproval(self)
    }
    /// No storage effect: consume the preview without creating an approval.
    pub fn deny(self) -> ProjectStorageMigrationView {
        self.view
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectStorageMigrationReceipt {
    pub scope: Scope,
    pub revision: u64,
    pub schema_version: i64,
    pub project_storage: bool,
    pub predecessor_verified: bool,
    pub reopen_required: bool,
    pub runtime_enabled: bool,
    pub team_enabled: bool,
    pub execution_enabled: bool,
    pub project_execution_enabled: bool,
}

impl HostService {
    fn migration_scope_ready(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        expected: u64,
    ) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        // This is the existing ordinary v5 actor, not a read-only or
        // synthetic fixture actor. Inactive startup cohorts must be empty.
        if !matches!(self.store.write_mode()?, CatalogWriteMode::Ordinary)
            || schema_version(&self.store.conn)? != TEAM_QUEUE_VERSION
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !self.capabilities.teams
            || self.capabilities.runtime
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
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(test, feature = "project-tool-product"))]
        if self.prior_project_recovery.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(feature = "tool-execution-rehearsal")]
        if !self.prior_tool_fixtures.is_empty() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.store.state.revision != expected
            || self.store.head.revision != expected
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
        if self.store.state.desks.values().any(|desk| {
            desk.workspace
                .list()
                .any(|run| run.phase != RunPhase::Closed)
        }) {
            return Err(StoreError::Unavailable);
        }
        let actual = (|| {
            verify_schema(&self.store.conn, TEAM_QUEUE_VERSION)?;
            check_health(&self.store.conn)?;
            let (state, head) = reconstruct(&self.store.conn)?;
            if state != self.store.state || head != self.store.head {
                return Err(StoreError::CorruptState);
            }
            Ok(())
        })();
        if actual.is_err() {
            self.store.poisoned = true;
        }
        actual
    }
    pub(super) fn preview_project_storage_migration(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectStorageMigrationPreview, StoreError> {
        self.migration_scope_ready(auth, scope, expected)?;
        let custody =
            ProjectStorageMigrationCustody::capture(&self.store.profile).inspect_err(|_| {
                self.store.poisoned = true;
            })?;
        Ok(ProjectStorageMigrationPreview {
            actor: Arc::clone(&self.identity),
            view: ProjectStorageMigrationView {
                scope,
                revision: expected,
                from_schema: TEAM_QUEUE_VERSION,
                to_schema: PRODUCT_TOOL_VERSION,
            },
            head: self.store.head,
            custody,
        })
    }
    pub(super) fn commit_project_storage_migration(
        &mut self,
        auth: &HostAuthority,
        approval: ProjectStorageMigrationApproval,
    ) -> Result<ProjectStorageMigrationReceipt, StoreError> {
        self.verify_authority(auth)?;
        let preview = approval.0;
        if !Arc::ptr_eq(&preview.actor, &self.identity)
            || preview.view.from_schema != TEAM_QUEUE_VERSION
            || preview.view.to_schema != PRODUCT_TOOL_VERSION
        {
            return Err(StoreError::Unauthorized);
        }
        // NoChange requests also append a journal entry. A matching global
        // revision alone is insufficient for exact pre-modal approval.
        if self.store.head != preview.head {
            return Err(StoreError::RevisionConflict);
        }
        self.migration_scope_ready(auth, preview.view.scope, preview.view.revision)?;
        if self.store.head != preview.head {
            return Err(StoreError::RevisionConflict);
        }
        self.store.migrate_project_storage_authorized(
            preview.view.revision,
            preview.head,
            &preview.custody,
        )?;
        // The store is sealed now. No further API may use the writable v7
        // connection; explicit actor shutdown plus read-only reopen is required.
        Ok(ProjectStorageMigrationReceipt {
            scope: preview.view.scope,
            revision: preview.view.revision,
            schema_version: PRODUCT_TOOL_VERSION,
            project_storage: true,
            predecessor_verified: true,
            reopen_required: true,
            runtime_enabled: false,
            team_enabled: false,
            execution_enabled: false,
            project_execution_enabled: false,
        })
    }
}
impl CatalogActor {
    /// Preview on the same ordinary v5 actor, only with the exact selected
    /// scope and idle inactive lease. No write, migration or new worker.
    pub fn preview_project_storage_migration(
        &self,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectStorageMigrationPreview, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::PreviewProjectStorageMigration(scope, expected, tx))?;
        receive(rx)
    }
    /// Native affirmative decision only. This consumes the exact preview.
    /// A confirmed success requires shutdown and explicit C1 read-only
    /// reopen; an ambiguous outcome must never be replayed or restored.
    pub fn commit_project_storage_migration(
        &self,
        approval: ProjectStorageMigrationApproval,
    ) -> Result<ProjectStorageMigrationReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::CommitProjectStorageMigration(
            Box::new(approval),
            tx,
        ))?;
        receive(rx)
    }
}
