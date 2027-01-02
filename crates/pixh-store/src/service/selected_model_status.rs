//! Atomic selected-workspace model status for ordinary native streaming
//! polls. The existing nonselected reconciliation API remains available to
//! trusted native runtime owners. No mutation, approval or dispatch.
use super::*;

impl HostService {
    pub(super) fn selected_model_readback(
        &self,
        auth: &HostAuthority,
        scope: TranscriptScope,
        user: RequestId,
        expected: u64,
    ) -> Result<Option<ModelReadback>, StoreError> {
        self.verify_authority(auth)?;
        let state = &self.store.state;
        if state.revision != expected
            || state.selected != Some(scope.workspace)
            || state
                .desks
                .get(&scope.workspace)
                .is_none_or(|desk| desk.workspace.epoch() != scope.epoch)
        {
            // The old renderer-facing scope guard refused all three
            // mismatches. The native adapter maps this to the same refusal.
            return Err(StoreError::RevisionConflict);
        }
        // Same immutable actor state as the selected-scope validation.
        // No full HostSnapshot allocation, and no second mailbox request.
        model::readback_for_user(state, scope, user, expected)
    }
}

impl CatalogActor {
    /// Selected native UI status only. Atomically verifies the exact current
    /// revision, selected workspace and epoch with the original user lookup.
    /// Never substitutes for broader nonselected recovery reads.
    pub fn read_selected_model_for_user(
        &self,
        scope: TranscriptScope,
        user_message: RequestId,
        expected_revision: u64,
    ) -> Result<Option<ModelReadback>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::SelectedModelReadback(
            scope,
            user_message,
            expected_revision,
            tx,
        ))?;
        receive(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "pixh-selected-model-status-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn selected_status_matches_exact_readback_without_full_projection_and_refuses_stale_scope() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open_with_body_storage(
            HostProfile::open(&scratch.0.join("app")).unwrap(),
            HostCapabilities {
                runtime: true,
                teams: true,
            },
        )
        .unwrap();
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(7).unwrap(),
        };
        let mut rev = 0;
        const WORKSPACES: u64 = 24;
        for n in 1..=WORKSPACES {
            rev = actor
                .create_workspace(
                    rev,
                    WorkspaceId::new(n).unwrap(),
                    WorkspaceEpoch::new(n + 6).unwrap(),
                    "synthetic fixture",
                    4,
                )
                .unwrap();
        }
        rev = actor.select_workspace(rev, Some(scope.workspace)).unwrap();
        let mut first = None;
        let mut last = None;
        for n in 0..2 {
            let user = actor
                .append_user_message_body_local(rev, scope, "synthetic user")
                .unwrap();
            assert_eq!(
                actor
                    .read_selected_model_for_user(scope, user.request_id, user.revision)
                    .unwrap(),
                None
            );
            let context = actor
                .read_model_context(scope, user.request_id, user.revision)
                .unwrap();
            let selection = ModelSelection {
                profile_id: 17,
                profile_revision: 3,
                model: "fixture-model".into(),
                context_sha256: context.sha256,
            };
            let admitted = actor
                .admit_model_run(user.revision, scope, user.request_id, selection.clone())
                .unwrap();
            let Some(Intent::Launch { key, fence }) = admitted.intent else {
                panic!("missing synthetic durable admission")
            };
            let active = actor
                .read_selected_model_for_user(scope, user.request_id, admitted.revision)
                .unwrap()
                .unwrap();
            assert_eq!(
                active,
                actor
                    .read_model_for_user(scope, user.request_id, admitted.revision)
                    .unwrap()
                    .unwrap()
            );
            assert_eq!(active.run.key, key);
            assert_eq!(active.run.fence, Some(fence));
            assert_eq!(active.run.phase, RunPhase::DispatchUncertain);
            // The old status path constructed all these unrelated projection
            // rows on EVERY poll, then issued the very same model read.
            // Concrete retained state, not a wall-clock timing assertion.
            let old_projection = actor.snapshot().unwrap();
            assert_eq!(old_projection.workspaces.len(), WORKSPACES as usize);
            assert_eq!(old_projection.runs.len(), n + 1);
            let completed = actor
                .record_confirmed_model_reply(
                    admitted.revision,
                    key,
                    fence,
                    user.request_id,
                    &selection,
                    "synthetic answer",
                )
                .unwrap();
            rev = completed.revision;
            let terminal = actor
                .read_selected_model_for_user(scope, user.request_id, rev)
                .unwrap()
                .unwrap();
            assert_eq!(
                terminal,
                actor
                    .read_model_for_user(scope, user.request_id, rev)
                    .unwrap()
                    .unwrap()
            );
            assert_eq!(terminal.run.phase, RunPhase::Closed);
            if first.is_none() {
                first = Some((user.request_id, terminal.clone()));
            }
            last = Some((user.request_id, terminal));
        }
        let (user, terminal) = last.unwrap();
        let (older_user, older_terminal) = first.unwrap();
        let older_current = actor
            .read_selected_model_for_user(scope, older_user, rev)
            .unwrap()
            .unwrap();
        assert_eq!(older_current.run, older_terminal.run);
        assert_eq!(older_current.binding, older_terminal.binding);
        assert!(matches!(
            actor.read_selected_model_for_user(scope, user, rev - 1),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.read_selected_model_for_user(
                TranscriptScope {
                    epoch: WorkspaceEpoch::new(8).unwrap(),
                    ..scope
                },
                user,
                rev,
            ),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.read_selected_model_for_user(scope, RequestId::new(999_999).unwrap(), rev),
            Err(StoreError::InvalidInput)
        ));
        let before = actor.snapshot().unwrap();
        rev = actor
            .select_workspace(rev, Some(WorkspaceId::new(2).unwrap()))
            .unwrap();
        assert!(matches!(
            actor.read_selected_model_for_user(scope, user, rev),
            Err(StoreError::RevisionConflict)
        ));
        let recovered = actor
            .read_model_for_user(scope, user, rev)
            .unwrap()
            .unwrap();
        assert_eq!(recovered.run, terminal.run);
        assert_eq!(recovered.binding, terminal.binding);
        assert_eq!(actor.snapshot().unwrap().runs, before.runs);
        actor.shutdown().unwrap();
    }
}
