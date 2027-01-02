//! Inactive native-only v5→v7 bridge. No IPC or capability, no automatic
//! migration, no execution/profile/grant authority. A caller must use the
//! exact existing native owner on spawn_blocking. A positive or unknown
//! commit seals the session and requires shutdown plus explicit read-only
//! reopen; this module never reopens or runs a migrated writable catalog.
use super::{ModelHost, REFUSED, Session, UNAVAILABLE, safe_revision};
use crate::{host::NativeHost, native_consent::ConsentText, native_origin::allowed_main};
use pixh_store::{
    CatalogActor, HostSnapshot, ProjectStorageMigrationReceipt, ProjectStorageMigrationView,
};
use pixh_team::Scope;
use tauri::{Manager, WebviewWindow};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MigrationOutcome {
    Denied(ProjectStorageMigrationView),
    RestartReadOnly(ProjectStorageMigrationReceipt),
    UnknownRestartReadOnly,
}

fn idle_session(session: &Session) -> bool {
    session.worker.is_none()
        && session.active_ticket.is_none()
        && !session.uncertain
        && session.profile_change_unknown.is_none()
        && session.recovery_unknown.is_none()
}

fn scope_ready(snapshot: &HostSnapshot, scope: Scope, expected: u64) -> bool {
    let workspace = scope.workspace.get().to_string();
    let epoch = scope.epoch.get().to_string();
    snapshot.schema == 1
        && expected > 0
        && safe_revision(expected).is_ok()
        && snapshot.revision == expected
        && snapshot.capabilities.teams
        && !snapshot.capabilities.runtime
        && snapshot.selected_workspace_id.as_deref() == Some(workspace.as_str())
        && snapshot
            .workspaces
            .iter()
            .filter(|row| row.id == workspace)
            .count()
            == 1
        && snapshot
            .workspaces
            .iter()
            .any(|row| row.id == workspace && row.workspace_epoch == epoch)
        && snapshot.runs.iter().all(|row| row.phase == "closed")
}

fn same_view(view: ProjectStorageMigrationView, scope: Scope, expected: u64) -> bool {
    view.scope == scope && view.revision == expected && view.from_schema == 5 && view.to_schema == 7
}

fn exact_receipt(
    view: ProjectStorageMigrationView,
    receipt: ProjectStorageMigrationReceipt,
) -> bool {
    same_view(view, receipt.scope, receipt.revision)
        && receipt.schema_version == view.to_schema
        && receipt.project_storage
        && receipt.predecessor_verified
        && receipt.reopen_required
        && !receipt.runtime_enabled
        && !receipt.team_enabled
        && !receipt.execution_enabled
        && !receipt.project_execution_enabled
}

fn actor_idle(actor: &CatalogActor, scope: Scope, expected: u64) -> Result<(), &'static str> {
    let snapshot = actor.snapshot().map_err(|_| UNAVAILABLE)?;
    let model = actor.model_runtime_setup_state().map_err(|_| UNAVAILABLE)?;
    let team = actor.team_catalog_setup_state().map_err(|_| UNAVAILABLE)?;
    let execution = actor
        .team_execution_setup_state()
        .map_err(|_| UNAVAILABLE)?;
    if !scope_ready(&snapshot, scope, expected)
        || model.revision != expected
        || team.revision != expected
        || execution.revision != expected
        || !model.body_storage
        || !team.body_storage
        || !team.team_storage
        || !execution.execution_storage
        || model.runtime_enabled
        || team.team_enabled
        || execution.team_enabled
        || execution.runtime_enabled
        || execution.execution_enabled
    {
        return Err(REFUSED);
    }
    Ok(())
}

impl ModelHost {
    fn migration_window(&self, window: &WebviewWindow) -> bool {
        // This is migration-only, not a combined grant-bearing product
        // feature. Refuse coexistence until the actual volatile project
        // owner has a reviewed exact revoke/quiescence handoff.
        !cfg!(feature = "native-project-product")
            && allowed_main(window)
            && window
                .try_state::<NativeHost>()
                .is_some_and(|host| std::ptr::eq(host.model.as_ref(), self))
    }

    /// Native caller only; no renderer payload, boolean, injectable approval,
    /// or returned permit. The retained preview is move-only. After a real
    /// affirmative decision the existing actor alone may commit it.
    pub(crate) fn confirm_project_storage_migration(
        &self,
        window: &WebviewWindow,
        scope: Scope,
        expected: u64,
    ) -> Result<MigrationOutcome, &'static str> {
        safe_revision(expected)?;
        if !self.migration_window(window) {
            return Err(REFUSED);
        }
        let mut session = self.lock()?;
        if !idle_session(&session) {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_deref().ok_or(UNAVAILABLE)?;
        actor_idle(actor, scope, expected)?;
        let preview = actor
            .preview_project_storage_migration(scope, expected)
            .map_err(|_| UNAVAILABLE)?;
        let view = preview.view();
        if !same_view(view, scope, expected) {
            return Err(REFUSED);
        }
        let text = ConsentText::project_storage_migration_preview(&preview, scope, expected)
            .ok_or(REFUSED)?;
        if !self.migration_window(window) {
            return Err(REFUSED);
        }
        let approved = self.decision(window, text)?;
        if !approved {
            let denied = preview.deny();
            if denied != view || !self.migration_window(window) {
                return Err(REFUSED);
            }
            self.require_open()?;
            actor_idle(actor, scope, expected)?;
            return Ok(MigrationOutcome::Denied(denied));
        }
        self.require_open()?;
        actor_idle(actor, scope, expected)?;
        if !idle_session(&session) || !self.migration_window(window) {
            return Err(REFUSED);
        }
        // Seal new native work BEFORE sending the one positive commit;
        // shutdown waits this same session/actor guard to be released.
        // If a concurrent close already won, there is no commit. Otherwise
        // no further action/read/retry is accepted, even with a lost receipt.
        if !self.begin_shutdown() {
            return Err(REFUSED);
        }
        session.uncertain = true;
        let result = actor.commit_project_storage_migration(preview.approve_by_host());
        match result {
            Ok(receipt) if exact_receipt(view, receipt) => {
                Ok(MigrationOutcome::RestartReadOnly(receipt))
            }
            _ => Ok(MigrationOutcome::UnknownRestartReadOnly),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{WorkspaceEpoch, WorkspaceId};
    use pixh_store::{HostCapabilities, SnapshotRun, SnapshotWorkspace};

    fn scope() -> Scope {
        Scope {
            workspace: WorkspaceId::new(4).unwrap(),
            epoch: WorkspaceEpoch::new(7).unwrap(),
        }
    }

    fn snapshot() -> HostSnapshot {
        HostSnapshot {
            schema: 1,
            revision: 13,
            workspaces: vec![SnapshotWorkspace {
                id: "4".into(),
                workspace_epoch: "7".into(),
                title: "fixture".into(),
            }],
            selected_workspace_id: Some("4".into()),
            runs: vec![],
            capabilities: HostCapabilities {
                teams: true,
                runtime: false,
            },
        }
    }

    fn view() -> ProjectStorageMigrationView {
        ProjectStorageMigrationView {
            scope: scope(),
            revision: 13,
            from_schema: 5,
            to_schema: 7,
        }
    }

    #[test]
    fn migration_requires_exact_selected_inactive_scope_and_closed_runs() {
        let mut state = snapshot();
        assert!(scope_ready(&state, scope(), 13));
        assert!(!scope_ready(&state, scope(), 12));
        assert!(!scope_ready(&state, scope(), 0));
        assert!(!scope_ready(
            &state,
            Scope {
                epoch: WorkspaceEpoch::new(8).unwrap(),
                ..scope()
            },
            13
        ));
        state.capabilities.runtime = true;
        assert!(!scope_ready(&state, scope(), 13));
        state.capabilities.runtime = false;
        state.selected_workspace_id = None;
        assert!(!scope_ready(&state, scope(), 13));
        state.selected_workspace_id = Some("4".into());
        state.runs.push(SnapshotRun {
            id: "1".into(),
            workspace_id: "4".into(),
            workspace_epoch: "7".into(),
            phase: "queued",
            cancel_requested: false,
            result_state: "none",
        });
        assert!(!scope_ready(&state, scope(), 13));
        state.runs[0].phase = "closed";
        assert!(scope_ready(&state, scope(), 13));
        state.workspaces.push(state.workspaces[0].clone());
        assert!(!scope_ready(&state, scope(), 13));
        let mut session = Session::default();
        assert!(idle_session(&session));
        session.uncertain = true;
        assert!(!idle_session(&session));
    }

    #[test]
    fn only_exact_sealed_storage_receipt_signals_verified_restart() {
        let v = view();
        assert!(same_view(v, scope(), 13));
        assert!(!same_view(v, scope(), 14));
        let receipt = ProjectStorageMigrationReceipt {
            scope: scope(),
            revision: 13,
            schema_version: 7,
            project_storage: true,
            predecessor_verified: true,
            reopen_required: true,
            runtime_enabled: false,
            team_enabled: false,
            execution_enabled: false,
            project_execution_enabled: false,
        };
        assert!(exact_receipt(v, receipt));
        for changed in [
            ProjectStorageMigrationReceipt {
                schema_version: 5,
                ..receipt
            },
            ProjectStorageMigrationReceipt {
                revision: 14,
                ..receipt
            },
            ProjectStorageMigrationReceipt {
                project_storage: false,
                ..receipt
            },
            ProjectStorageMigrationReceipt {
                predecessor_verified: false,
                ..receipt
            },
            ProjectStorageMigrationReceipt {
                reopen_required: false,
                ..receipt
            },
            ProjectStorageMigrationReceipt {
                runtime_enabled: true,
                ..receipt
            },
            ProjectStorageMigrationReceipt {
                team_enabled: true,
                ..receipt
            },
            ProjectStorageMigrationReceipt {
                execution_enabled: true,
                ..receipt
            },
            ProjectStorageMigrationReceipt {
                project_execution_enabled: true,
                ..receipt
            },
        ] {
            assert!(!exact_receipt(v, changed));
        }
    }
}
