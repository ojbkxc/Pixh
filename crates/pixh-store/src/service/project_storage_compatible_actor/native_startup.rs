//! Native bootstrap preview owns the exact existing lease before any actor
//! is opened. Header is only a routing hint; positive v7 requires the full
//! independently verified read-only predecessor/custody and selected scope.
use super::*;

pub enum NativeV7Startup {
    Ordinary(HostProfile),
    Compatible(Box<NativeV7StartupPreview>),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeV7StartupView {
    pub scope: Scope,
    pub revision: u64,
    pub schema_version: i64,
    pub team_available: bool,
    pub project_initial_available: bool,
}
pub struct NativeV7StartupPreview {
    storage: VerifiedReadOnlyProjectStorage,
    view: NativeV7StartupView,
}
fn available(
    storage: &VerifiedReadOnlyProjectStorage,
    kind: CompatibleV7OpenKind,
) -> Result<bool, StoreError> {
    match storage.verify_compatible(kind) {
        Ok(()) => Ok(true),
        Err(StoreError::CapabilitiesDisabled) => Ok(false),
        Err(error) => Err(error),
    }
}
impl NativeV7StartupPreview {
    pub fn view(&self) -> NativeV7StartupView {
        self.view
    }
    pub fn deny(self) -> NativeV7StartupView {
        self.view
    }
    /// Trusted actual native affirmative selection of this exact Team mode.
    pub fn approve_team_by_host(self) -> Result<CompatibleV7OpenApproval, StoreError> {
        if !self.view.team_available {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.approve(CompatibleV7OpenKind::Team)
    }
    /// Trusted actual native affirmative selection of distinct C5 mode.
    #[cfg(feature = "project-storage-project-initial")]
    pub fn approve_project_initial_by_host(self) -> Result<CompatibleV7OpenApproval, StoreError> {
        if !self.view.project_initial_available {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.approve(CompatibleV7OpenKind::ProjectInitial)
    }
    fn approve(self, kind: CompatibleV7OpenKind) -> Result<CompatibleV7OpenApproval, StoreError> {
        self.storage.verify_compatible(kind)?;
        // The existing approved-open consumes this very same verified
        // read-only connection and profile lease, not an arbitrary new path.
        Ok(CompatibleV7OpenPreview {
            storage: self.storage,
            view: CompatibleV7OpenView {
                scope: self.view.scope,
                revision: self.view.revision,
                schema_version: self.view.schema_version,
                kind,
            },
        }
        .approve_by_host())
    }
}
impl CatalogActor {
    /// Non-default startup routing. No renderer parameters, migration, writer,
    /// provider access, runtime or team admission. Ordinary files retain the
    /// exact same already held profile for the unchanged ordinary open path.
    pub fn prepare_native_v7_startup(profile: HostProfile) -> Result<NativeV7Startup, StoreError> {
        if !project_storage_readonly::native_startup_v7_header(&profile)? {
            return Ok(NativeV7Startup::Ordinary(profile));
        }
        let storage = VerifiedReadOnlyProjectStorage::open(profile)?;
        let selected = storage.state.selected.ok_or(StoreError::InvalidInput)?;
        let desk = storage
            .state
            .desks
            .get(&selected)
            .ok_or(StoreError::CorruptState)?;
        let scope = Scope {
            workspace: selected,
            epoch: desk.workspace.epoch(),
        };
        let team_available = available(&storage, CompatibleV7OpenKind::Team)?;
        #[cfg(feature = "project-storage-project-initial")]
        let project_initial_available = available(&storage, CompatibleV7OpenKind::ProjectInitial)?;
        #[cfg(not(feature = "project-storage-project-initial"))]
        let project_initial_available = false;
        if !team_available && !project_initial_available {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let view = NativeV7StartupView {
            scope,
            revision: storage.head.revision,
            schema_version: PRODUCT_TOOL_VERSION,
            team_available,
            project_initial_available,
        };
        Ok(NativeV7Startup::Compatible(Box::new(
            NativeV7StartupPreview { storage, view },
        )))
    }
}

impl HostService {
    pub(in crate::service) fn native_v7_startup_mode(
        &self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<Option<CompatibleV7OpenKind>, StoreError> {
        self.verify_authority(auth)?;
        if self.store.state.revision != expected
            || self.store.head.revision != expected
            || metadata(&self.store.conn)? != self.store.head
        {
            return Err(StoreError::RevisionConflict);
        }
        if schema_version(&self.store.conn)? != PRODUCT_TOOL_VERSION {
            return Ok(None);
        }
        if self.store.compatible_v7_team() {
            return Ok(Some(CompatibleV7OpenKind::Team));
        }
        #[cfg(feature = "project-storage-project-initial")]
        if self.store.compatible_v7_project_initial() {
            return Ok(Some(CompatibleV7OpenKind::ProjectInitial));
        }
        Ok(None)
    }
}
impl CatalogActor {
    /// Read-only current lease custody, not persisted schema or approval by
    /// itself, and never a runtime/project grant.
    pub fn native_v7_startup_mode(
        &self,
        expected: u64,
    ) -> Result<Option<CompatibleV7OpenKind>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::NativeV7StartupMode(expected, tx))?;
        receive(rx)
    }
}
