//! Explicit non-default local-compatible v7 startup. The approval owns the
//! same verified exclusively leased profile; no existing actor is upgraded.
//! This trusted native seam does not assert actual OS dialog acceptance.
use super::*;
use pixh_team::Scope;
use project_storage_readonly::VerifiedReadOnlyProjectStorage;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompatibleV7OpenView {
    pub scope: Scope,
    pub revision: u64,
    pub schema_version: i64,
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
        let storage = VerifiedReadOnlyProjectStorage::open(profile)?;
        storage.verify_local_compatible()?;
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
            },
        })
    }
    /// Consumes the same lease and approval; no external profile parameter,
    /// no explicit request ID, no new actor until custody revalidation.
    /// Ordinary local catalog and user transcripts only. Team catalog still
    /// requires its own existing explicit consent; provider/runtime/team
    /// execution remain unavailable in this first compatibility slice.
    pub fn open_compatible_v7(approval: CompatibleV7OpenApproval) -> Result<Self, StoreError> {
        let preview = approval.0;
        Self::open_with_opener(
            true,
            move || {
                let store = preview.storage.into_local_compatible()?;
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
