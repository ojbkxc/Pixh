//! Disposable actor migration fixture. This entire module is cfg(test).
//! No public IPC, native consent token or project/runtime authority.
use super::*;
use pixh_team::Scope;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ProjectStorageSetupState {
    revision: u64,
    project_storage: bool,
    runtime_enabled: bool,
    team_enabled: bool,
    execution_enabled: bool,
}

impl HostService {
    pub(super) fn project_storage_setup_fixture(
        &self,
        auth: &HostAuthority,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectStorageSetupState, StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        let version = schema_version(&self.store.conn)?;
        if !matches!(version, TEAM_QUEUE_VERSION | PRODUCT_TOOL_VERSION) {
            return Err(StoreError::UnsupportedSchema);
        }
        verify_schema(&self.store.conn, version)?;
        if metadata(&self.store.conn)? != self.store.head
            || self.store.state.revision != self.store.head.revision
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
        Ok(ProjectStorageSetupState {
            revision: expected,
            project_storage: version == PRODUCT_TOOL_VERSION,
            runtime_enabled: self.capabilities.runtime,
            team_enabled: self.team_enabled,
            execution_enabled: self.team_execution_enabled,
        })
    }

    pub(super) fn enable_project_storage_fixture(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectStorageSetupState, StoreError> {
        let before = self.project_storage_setup_fixture(auth, scope, expected)?;
        // No idempotent retry/regrant and no active session authority. An
        // ordinary inactive lease is evidenced by the existing startup-cohort
        // fields, not inferred from a renderer flag. Requiring empty maps
        // also rejects unresolved prior work from any workspace.
        if before.project_storage {
            return Err(StoreError::UnsupportedSchema);
        }
        if !self.capabilities.teams
            || before.runtime_enabled
            || before.team_enabled
            || before.execution_enabled
            || self.live_team_target.is_some()
            || self.prior_project_recovery.is_some()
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
        #[cfg(feature = "tool-execution-rehearsal")]
        if !self.prior_tool_fixtures.is_empty() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let historical = self.store.state.clone();
        let head = self.store.head;
        // Existing migration owner checks every nonclosed run across desks,
        // exact backup, transactional schema change and full reconstruction.
        self.store
            .enable_catalog_schema(expected, OpenMode::ProjectToolProduct)?;
        let desired = ProjectStorageSetupState {
            project_storage: true,
            ..before
        };
        let actual = self.project_storage_setup_fixture(auth, scope, expected);
        if actual.as_ref().ok() != Some(&desired)
            || self.store.state != historical
            || self.store.head != head
            || self.prior_project_recovery.is_some()
        {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        // No capability or startup cohort is granted by storage migration.
        Ok(desired)
    }
}

impl CatalogActor {
    fn project_storage_setup_fixture(
        &self,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectStorageSetupState, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectStorageSetupFixture(scope, expected, tx))?;
        receive(rx)
    }
    pub(super) fn enable_project_storage_fixture(
        &self,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectStorageSetupState, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::EnableProjectStorageFixture(scope, expected, tx))?;
        receive(rx)
    }
}

pub(super) mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);
    pub(in crate::service) struct Scratch(PathBuf);
    impl Scratch {
        pub(in crate::service) fn new() -> Self {
            let temp = std::env::temp_dir().canonicalize().unwrap();
            loop {
                let path = temp.join(format!(
                    "pixh-project-migration-fixture-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                let mut builder = fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                // Common mutable reference keeps non-Unix builds warning-clean.
                match builder.recursive(false).create(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("fixture unavailable: {e}"),
                }
            }
        }
        pub(in crate::service) fn profile(&self) -> HostProfile {
            HostProfile::open(&self.0).unwrap()
        }
        pub(in crate::service) fn actor(&self) -> CatalogActor {
            CatalogActor::open(self.profile(), HostCapabilities::default()).unwrap()
        }
        fn root(&self) -> PathBuf {
            self.profile().root().to_owned()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn scope(n: u64, epoch: u64) -> Scope {
        Scope {
            workspace: WorkspaceId::new(n).unwrap(),
            epoch: WorkspaceEpoch::new(epoch).unwrap(),
        }
    }
    pub(in crate::service) fn initialize(s: &Scratch, version: i64) -> (CatalogActor, Scope, u64) {
        let a = s.actor();
        let selected = scope(1, 1);
        a.create_workspace(0, selected.workspace, selected.epoch, "Fixture desk", 2)
            .unwrap();
        a.select_workspace(1, Some(selected.workspace)).unwrap();
        match version {
            VERSION => {}
            BODY_VERSION => {
                a.enable_model_runtime(2).unwrap();
            }
            TEAM_VERSION => {
                a.enable_team_catalog(2).unwrap();
            }
            TEAM_QUEUE_VERSION => {
                a.enable_team_catalog(2).unwrap();
                a.enable_team_execution(2).unwrap();
            }
            _ => panic!("fixture version"),
        }
        (a, selected, 2)
    }
    #[test]
    fn actor_migration_preserves_schema5_history_and_backup_without_authority() {
        let s = Scratch::new();
        let root = s.root();
        let (a, selected, rev) = initialize(&s, TEAM_QUEUE_VERSION);
        let text = "retained private fixture ".repeat(80);
        a.append_user_message_body_local(
            rev,
            TranscriptScope {
                workspace: selected.workspace,
                epoch: selected.epoch,
            },
            &text,
        )
        .unwrap();
        let rev = rev + 1;
        // An active same-session team/execution setup may not migrate.
        assert!(matches!(
            a.enable_project_storage_fixture(selected, rev),
            Err(StoreError::CapabilitiesDisabled)
        ));
        a.shutdown().unwrap();
        let (historical, head) = {
            let store = CatalogStore::open(s.profile()).unwrap();
            assert_eq!(schema_version(&store.conn).unwrap(), TEAM_QUEUE_VERSION);
            (store.state.clone(), store.head)
        };
        let a = s.actor();
        let initial = a.project_storage_setup_fixture(selected, rev).unwrap();
        assert!(
            !initial.project_storage
                && !initial.runtime_enabled
                && !initial.team_enabled
                && !initial.execution_enabled
        );
        assert!(matches!(
            a.enable_project_storage_fixture(selected, rev - 1),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            a.enable_project_storage_fixture(scope(2, 1), rev),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            a.enable_project_storage_fixture(scope(1, 2), rev),
            Err(StoreError::InvalidInput)
        ));
        assert!(!root.join(PRE_PROJECT_TOOL_V5_BACKUP).exists());
        let migrated = a.enable_project_storage_fixture(selected, rev).unwrap();
        assert_eq!(
            migrated,
            ProjectStorageSetupState {
                project_storage: true,
                ..initial
            }
        );
        assert_eq!(
            a.project_storage_setup_fixture(selected, rev).unwrap(),
            migrated
        );
        assert!(matches!(
            a.enable_project_storage_fixture(selected, rev),
            Err(StoreError::UnsupportedSchema)
        ));
        assert!(matches!(
            a.enable_model_runtime(rev),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            a.enable_team_catalog(rev),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            a.prior_project_candidates_fixture(selected, rev),
            Err(StoreError::CapabilitiesDisabled)
        ));
        a.shutdown().unwrap();
        let backup = Connection::open_with_flags(
            root.join(PRE_PROJECT_TOOL_V5_BACKUP),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert_eq!(schema_version(&backup).unwrap(), TEAM_QUEUE_VERSION);
        assert_eq!(reconstruct(&backup).unwrap(), (historical.clone(), head));
        drop(backup);
        let store = CatalogStore::open(s.profile()).unwrap();
        assert_eq!(schema_version(&store.conn).unwrap(), PRODUCT_TOOL_VERSION);
        assert_eq!((store.state.clone(), store.head), (historical, head));
        drop(store);
        let a = s.actor();
        assert_eq!(
            a.project_storage_setup_fixture(selected, rev).unwrap(),
            migrated
        );
        assert!(
            a.prior_project_candidates_fixture(selected, rev)
                .unwrap()
                .is_empty()
        );
        a.shutdown().unwrap();
    }
    #[test]
    fn actor_migration_refuses_foreign_backup_and_runtime_enabled() {
        let s = Scratch::new();
        let root = s.root();
        let (a, selected, rev) = initialize(&s, TEAM_QUEUE_VERSION);
        a.shutdown().unwrap();
        let a = CatalogActor::open(
            s.profile(),
            HostCapabilities {
                runtime: true,
                teams: true,
            },
        )
        .unwrap();
        assert!(matches!(
            a.enable_project_storage_fixture(selected, rev),
            Err(StoreError::CapabilitiesDisabled)
        ));
        a.shutdown().unwrap();
        let backup = root.join(PRE_PROJECT_TOOL_V5_BACKUP);
        let foreign = b"foreign fixture backup";
        fs::write(&backup, foreign).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let a = s.actor();
        assert!(a.enable_project_storage_fixture(selected, rev).is_err());
        a.shutdown().unwrap();
        assert_eq!(fs::read(&backup).unwrap(), foreign);
        let store = CatalogStore::open(s.profile()).unwrap();
        assert_eq!(schema_version(&store.conn).unwrap(), TEAM_QUEUE_VERSION);
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    #[test]
    fn actor_migration_refuses_v6_fixture_schema() {
        let s = Scratch::new();
        let root = s.root();
        let (a, selected, rev) = initialize(&s, TEAM_QUEUE_VERSION);
        a.shutdown().unwrap();
        let mut store = CatalogStore::open(s.profile()).unwrap();
        store
            .enable_catalog_schema(rev, OpenMode::ToolFixture)
            .unwrap();
        drop(store);
        let a = s.actor();
        assert!(matches!(
            a.enable_project_storage_fixture(selected, rev),
            Err(StoreError::UnsupportedSchema)
        ));
        assert!(!root.join(PRE_PROJECT_TOOL_V5_BACKUP).exists());
        a.shutdown().unwrap();
        let store = CatalogStore::open(s.profile()).unwrap();
        assert_eq!(schema_version(&store.conn).unwrap(), TOOL_FIXTURE_VERSION);
    }
    #[test]
    fn actor_migration_refuses_older_schemas_and_nonclosed_other_workspace() {
        for version in [VERSION, BODY_VERSION, TEAM_VERSION] {
            let s = Scratch::new();
            let root = s.root();
            let (a, selected, rev) = initialize(&s, version);
            a.shutdown().unwrap();
            let a = s.actor();
            assert!(matches!(
                a.enable_project_storage_fixture(selected, rev),
                Err(StoreError::UnsupportedSchema)
            ));
            assert!(!root.join(PRE_PROJECT_TOOL_V5_BACKUP).exists());
            a.shutdown().unwrap();
        }
        let s = Scratch::new();
        let root = s.root();
        let (a, selected, rev) = initialize(&s, TEAM_QUEUE_VERSION);
        let other = scope(2, 2);
        a.create_workspace(rev, other.workspace, other.epoch, "Other fixture", 2)
            .unwrap();
        a.select_workspace(rev + 1, Some(other.workspace)).unwrap();
        a.queue_local(other.workspace, other.epoch, rev + 2)
            .unwrap();
        a.select_workspace(rev + 3, Some(selected.workspace))
            .unwrap();
        a.shutdown().unwrap();
        let a = s.actor();
        assert!(matches!(
            a.enable_project_storage_fixture(selected, rev + 4),
            Err(StoreError::Unavailable)
        ));
        assert!(!root.join(PRE_PROJECT_TOOL_V5_BACKUP).exists());
        a.shutdown().unwrap();
        let store = CatalogStore::open(s.profile()).unwrap();
        assert_eq!(schema_version(&store.conn).unwrap(), TEAM_QUEUE_VERSION);
    }
}
