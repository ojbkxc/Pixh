//! Real non-default product-initial storage owner readback. This distinct
//! actor mode has explicit ordinary local team/provider setup only. It
//! never attests a project grant, arm, transport or local tool permission.
//! No production transport can use this view as a permit.
use super::*;
use pixh_team::Scope;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectInitialProductModeView {
    pub scope: Scope,
    pub revision: u64,
    pub schema_version: i64,
    pub predecessor_verified: bool,
    pub initial_mode_open: bool,
    pub setup_allowed: bool,
    pub initial_arm_enabled: bool,
    pub local_admission_enabled: bool,
    pub runtime_enabled: bool,
    pub team_enabled: bool,
    pub execution_enabled: bool,
}
impl HostService {
    pub(super) fn project_initial_product_mode_readback(
        &mut self,
        auth: &HostAuthority,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectInitialProductModeView, StoreError> {
        self.verify_authority(auth)?;
        if !matches!(
            self.store.write_mode()?,
            CatalogWriteMode::CompatibleV7ProjectInitial
        ) || !self.store.compatible_v7_project_initial()
            || self.live_team_target.is_some()
            || (self.team_execution_enabled && !self.team_enabled)
            || (self.capabilities.runtime && !self.team_execution_enabled)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.store.state.selected != Some(scope.workspace)
            || self.store.state.revision != expected
            || self.store.head.revision != expected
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
        if !self.store.state.project_initial_run_idle() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        // Same held predecessor and DB custody, exact current schema/head.
        // The dedicated setup mode cannot write execution or project records.
        let checked = (|| {
            self.store.available()?;
            if schema_version(&self.store.conn)? != PRODUCT_TOOL_VERSION {
                return Err(StoreError::CorruptState);
            }
            verify_schema(&self.store.conn, PRODUCT_TOOL_VERSION)?;
            check_health(&self.store.conn)?;
            let (state, head) = reconstruct(&self.store.conn)?;
            if state != self.store.state || head != self.store.head {
                return Err(StoreError::CorruptState);
            }
            Ok(())
        })();
        if checked.is_err() {
            self.store.poisoned = true;
        }
        checked?;
        Ok(ProjectInitialProductModeView {
            scope,
            revision: expected,
            schema_version: PRODUCT_TOOL_VERSION,
            predecessor_verified: true,
            initial_mode_open: true,
            setup_allowed: self.store.state.project_initial_setup_idle(),
            initial_arm_enabled: false,
            local_admission_enabled: false,
            runtime_enabled: self.capabilities.runtime,
            team_enabled: self.team_enabled,
            execution_enabled: self.team_execution_enabled,
        })
    }
}
impl CatalogActor {
    pub fn project_initial_product_mode_readback(
        &self,
        scope: Scope,
        expected: u64,
    ) -> Result<ProjectInitialProductModeView, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialModeReadback(scope, expected, tx))?;
        receive(rx)
    }
}
