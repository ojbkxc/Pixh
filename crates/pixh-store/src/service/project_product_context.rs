//! Exact selected current initial preparation context. This is not a
//! provider authorization, grant, arm or renderer DTO.
use super::*;
impl HostService {
    pub(super) fn read_project_product_context(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        task: pixh_team::TaskId,
        expected: u64,
    ) -> Result<TeamRequestContext, StoreError> {
        self.team_authority(auth)?;
        self.model_runtime_authority(auth)?;
        self.store.available()?;
        if !self.store.compatible_v7_project_initial()
            || !self.team_execution_enabled
            || self.live_team_target.is_some()
            || self.live_project_initial_product.is_some()
            || !self.store.state.project_initial_run_idle()
            || schema_version(&self.store.conn)? != PRODUCT_TOOL_VERSION
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let desk = self
            .store
            .state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.team_runs.get(task).is_some() {
            // Fresh task identity only; post-arm readback still rederives
            // the exact original request from the already retained binding.
            return Err(StoreError::RequestConflict);
        }
        self.project_product_context_for_preparation(auth, scope, task, expected)
    }

    pub(in crate::service) fn project_product_context_for_preparation(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        task: pixh_team::TaskId,
        expected: u64,
    ) -> Result<TeamRequestContext, StoreError> {
        let snapshot = self.team_read(auth, scope, expected)?;
        team_dispatch::team_request_context(&snapshot, scope, task, expected, |id| {
            let desk = self
                .store
                .state
                .desks
                .get(&scope.workspace)
                .ok_or(StoreError::WorkspaceNotFound)?;
            let readback = desk
                .team_runs
                .read_execution(&desk.workspace, expected, id)?;
            if let Some(row) = &readback
                && let Some(project) = desk.project_runs.get(&row.binding.key.run)
            {
                // An earlier project result can become dependency context
                // only after independent durable accepted review and exact
                // completed terminal bytes. No local result/body ingress.
                use pixh_tool_broker::project_protocol::{BodyRef, Terminal};
                let Some(Terminal::Completed(body)) = project.ledger.terminal() else {
                    return Err(StoreError::CapabilitiesDisabled);
                };
                let actual = row.result.as_ref().ok_or(StoreError::CorruptState)?;
                if !matches!(row.run.review, pixh_core::Review::Accepted(_))
                    || BodyRef::from_bytes(actual.body.as_bytes())
                        .map_err(|_| StoreError::CorruptState)?
                        != body
                {
                    return Err(StoreError::CapabilitiesDisabled);
                }
            }
            Ok(readback)
        })
    }
}
impl CatalogActor {
    /// Exact actual task/member/dependency context from this actor only.
    /// Trusted native worker reads before first consent. Arm independently
    /// reconstructs this same context at its exact current CAS revision.
    pub fn project_product_context(
        &self,
        scope: pixh_team::Scope,
        task: pixh_team::TaskId,
        expected: u64,
    ) -> Result<TeamRequestContext, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectProductContext(scope, task, expected, reply))?;
        receive(rx)
    }
}
