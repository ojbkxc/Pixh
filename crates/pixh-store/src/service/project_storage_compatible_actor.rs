//! Explicit non-default local-compatible v7 startup. The approval owns the
//! same verified exclusively leased profile; no existing actor is upgraded.
//! This trusted native seam does not assert actual OS dialog acceptance.
use super::*;
use pixh_team::Scope;
use project_storage_readonly::{CompatibleV7OpenKind, VerifiedReadOnlyProjectStorage};
#[cfg(feature = "project-storage-ordinary-team")]
mod native_startup;
#[cfg(feature = "project-storage-ordinary-team")]
pub use native_startup::{NativeV7Startup, NativeV7StartupPreview, NativeV7StartupView};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompatibleV7OpenView {
    pub scope: Scope,
    pub revision: u64,
    pub schema_version: i64,
    pub kind: CompatibleV7OpenKind,
}
pub struct CompatibleV7OpenPreview {
    storage: VerifiedReadOnlyProjectStorage,
    view: CompatibleV7OpenView,
}
pub struct CompatibleV7OpenApproval(CompatibleV7OpenPreview);
impl CompatibleV7OpenPreview {
    pub fn view(&self) -> CompatibleV7OpenView {
        self.view
    }
    /// Only after the trusted native owner's independent affirmative decision.
    pub fn approve_by_host(self) -> CompatibleV7OpenApproval {
        CompatibleV7OpenApproval(self)
    }
    /// Consumes the profile lease and read-only connection; no writer.
    pub fn deny(self) -> CompatibleV7OpenView {
        self.view
    }
}
impl CatalogActor {
    pub fn preview_compatible_v7_open(
        profile: HostProfile,
        scope: Scope,
        expected: u64,
    ) -> Result<CompatibleV7OpenPreview, StoreError> {
        Self::preview_compatible_v7_policy(profile, scope, expected, CompatibleV7OpenKind::Local)
    }
    #[cfg(feature = "project-storage-ordinary-model")]
    pub fn preview_compatible_v7_model_open(
        profile: HostProfile,
        scope: Scope,
        expected: u64,
    ) -> Result<CompatibleV7OpenPreview, StoreError> {
        Self::preview_compatible_v7_policy(profile, scope, expected, CompatibleV7OpenKind::Model)
    }
    #[cfg(feature = "project-storage-ordinary-team")]
    pub fn preview_compatible_v7_team_open(
        profile: HostProfile,
        scope: Scope,
        expected: u64,
    ) -> Result<CompatibleV7OpenPreview, StoreError> {
        Self::preview_compatible_v7_policy(profile, scope, expected, CompatibleV7OpenKind::Team)
    }
    /// Separate C5 storage owner preview. No ordinary/model writer,
    /// project grant, runtime, initial arm or tool authority.
    #[cfg(feature = "project-storage-project-initial")]
    pub fn preview_project_initial_v7_open(
        profile: HostProfile,
        scope: Scope,
        expected: u64,
    ) -> Result<CompatibleV7OpenPreview, StoreError> {
        Self::preview_compatible_v7_policy(
            profile,
            scope,
            expected,
            CompatibleV7OpenKind::ProjectInitial,
        )
    }
    fn preview_compatible_v7_policy(
        profile: HostProfile,
        scope: Scope,
        expected: u64,
        kind: CompatibleV7OpenKind,
    ) -> Result<CompatibleV7OpenPreview, StoreError> {
        let storage = VerifiedReadOnlyProjectStorage::open(profile)?;
        storage.verify_compatible(kind)?;
        if storage.head.revision != expected || storage.state.selected != Some(scope.workspace) {
            return Err(StoreError::RevisionConflict);
        }
        let desk = storage
            .state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.epoch() != scope.epoch {
            return Err(StoreError::InvalidInput);
        }
        Ok(CompatibleV7OpenPreview {
            storage,
            view: CompatibleV7OpenView {
                scope,
                revision: expected,
                schema_version: PRODUCT_TOOL_VERSION,
                kind,
            },
        })
    }
    /// Consumes the same lease and approval; no external profile parameter,
    /// no explicit request ID, no new actor until custody revalidation.
    /// Local or separately approved ordinary model/team compatibility only.
    /// Every mode begins runtime, team and execution disabled. The existing
    /// independent native consents are still required; no project permission.
    pub fn open_compatible_v7(approval: CompatibleV7OpenApproval) -> Result<Self, StoreError> {
        #[cfg(feature = "project-storage-project-recovery")]
        if approval.0.view.kind.is_project_recovery() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(feature = "project-storage-project-initial")]
        if approval.0.view.kind.is_project_initial() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Self::open_compatible_v7_typed(approval)
    }
    /// Consumes only the specifically approved C5 preview and same lease.
    /// The initial owner is intentionally effect-disabled pending a complete
    /// independent project provider/arm authority handoff.
    #[cfg(feature = "project-storage-project-initial")]
    pub fn open_project_initial_v7(approval: CompatibleV7OpenApproval) -> Result<Self, StoreError> {
        if !approval.0.view.kind.is_project_initial() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Self::open_compatible_v7_typed(approval)
    }
    fn open_compatible_v7_typed(approval: CompatibleV7OpenApproval) -> Result<Self, StoreError> {
        let preview = approval.0;
        Self::open_with_opener(
            true,
            move || {
                let store = preview.storage.into_compatible(preview.view.kind)?;
                HostService::from_opened_store(
                    store,
                    HostCapabilities {
                        runtime: false,
                        teams: true,
                    },
                    OpenMode::Ordinary,
                )
            },
            |_, _| Ok(()),
        )
    }
}
