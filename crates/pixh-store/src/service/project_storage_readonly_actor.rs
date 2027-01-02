//! Explicit read-only ordinary storage support, not native migration or
//! project execution. No renderer command, no capability regrant.
use super::*;
use pixh_team::Scope;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectStorageReadback {
    pub scope: Scope,
    pub revision: u64,
    pub schema_version: i64,
    pub project_storage: bool,
    pub predecessor_verified: bool,
    pub runtime_enabled: bool,
    pub team_enabled: bool,
    pub execution_enabled: bool,
    pub project_execution_enabled: bool,
    pub migration_enabled: bool,
    pub unresolved_runs: u64,
}

impl HostService {
    pub(super) fn project_storage_readback(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectStorageReadback, StoreError> {
        self.verify_authority(auth)?;
        let custody = self
            .store
            .project_storage_readonly
            .as_ref()
            .ok_or(StoreError::CapabilitiesDisabled)?;
        if self.capabilities.runtime
            || self.team_enabled
            || self.team_execution_enabled
            || self.live_team_target.is_some()
        {
            return Err(StoreError::CorruptState);
        }
        if self.store.state.revision != expected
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
        if let Err(error) = custody.verify(
            &self.store.profile,
            &self.store.conn,
            &self.store.state,
            self.store.head,
        ) {
            self.store.poisoned = true;
            return Err(error);
        }
        let schema_version = custody.version();
        let project_storage = schema_version == PRODUCT_TOOL_VERSION;
        if custody.predecessor_verified() != project_storage {
            return Err(StoreError::CorruptState);
        }
        let unresolved_runs = u64::try_from(
            self.store
                .state
                .desks
                .values()
                .flat_map(|desk| desk.workspace.list())
                .filter(|run| run.phase != RunPhase::Closed)
                .count(),
        )
        .map_err(|_| StoreError::Bound)?;
        Ok(ProjectStorageReadback {
            scope,
            revision: expected,
            schema_version,
            project_storage,
            predecessor_verified: custody.predecessor_verified(),
            runtime_enabled: false,
            team_enabled: false,
            execution_enabled: false,
            project_execution_enabled: false,
            migration_enabled: false,
            unresolved_runs,
        })
    }
}

impl CatalogActor {
    /// Trusted native owner-only storage inspection of an existing v5/v7
    /// profile. The same exclusive HostProfile is consumed and retained by
    /// this one actor. This mode is READ_ONLY for every catalog write and
    /// never enables a model, team, provider or project grant.
    pub fn open_project_storage_supported(profile: HostProfile) -> Result<Self, StoreError> {
        Self::open_mode_with_bootstrap(
            profile,
            HostCapabilities {
                runtime: false,
                teams: true,
            },
            OpenMode::ProjectStorageReadonly,
            true,
            |_, _| Ok(()),
        )
    }
    pub fn project_storage_readback(
        &self,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectStorageReadback, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectStorageReadback(scope, expected, tx))?;
        receive(rx)
    }
}
