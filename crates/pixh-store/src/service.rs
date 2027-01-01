//! Native-only authenticated boundary. Renderer adapters must expose only
//! approved local methods, not arbitrary core facts or command construction.
use super::*;
use serde::Serialize;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct HostCapabilities {
    pub runtime: bool,
    pub teams: bool,
}
impl Default for HostCapabilities {
    fn default() -> Self {
        Self {
            runtime: false,
            teams: true,
        }
    }
}
/// Local team schema and session admission are separate. A reopened v4
/// catalog remains readable but team command authority is not automatic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeamCatalogSetupState {
    pub revision: u64,
    pub body_storage: bool,
    pub team_storage: bool,
    pub team_enabled: bool,
}
/// Native session state. Body storage is durable; runtime permission is not.
#[cfg(feature = "provider-profile-metadata")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelRuntimeSetupState {
    pub revision: u64,
    pub body_storage: bool,
    pub runtime_enabled: bool,
}
/// Native readback of a durable model admission left by a prior leased
/// session. No fence, destination, credentials, transcript text or authority.
#[cfg(feature = "provider-profile-metadata")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriorModelRecoveryCandidate {
    pub key: RunKey,
    pub user_message: RequestId,
    pub profile_id: u64,
    pub profile_revision: u64,
    pub cancel_requested: bool,
    pub revision: u64,
}

#[cfg(feature = "provider-profile-metadata")]
struct PriorModelBinding {
    binding: ModelBinding,
    fence: pixh_core::DispatchFence,
}

/// Non-cloneable, non-serializable process-local capability. No predictable
/// secret, raw token or custom cryptography in this trust boundary.
pub struct HostAuthority {
    identity: Arc<()>,
    revoked: bool,
}
impl fmt::Debug for HostAuthority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostAuthority")
            .field("revoked", &self.revoked)
            .finish_non_exhaustive()
    }
}
impl HostAuthority {
    pub fn revoke(&mut self) {
        self.revoked = true;
    }
    pub fn is_revoked(&self) -> bool {
        self.revoked
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotWorkspace {
    pub id: String,
    pub workspace_epoch: String,
    pub title: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotRun {
    pub id: String,
    pub workspace_id: String,
    pub workspace_epoch: String,
    pub phase: &'static str,
    pub cancel_requested: bool,
    pub result_state: &'static str,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSnapshot {
    pub schema: u32,
    pub revision: u64,
    pub workspaces: Vec<SnapshotWorkspace>,
    pub selected_workspace_id: Option<String>,
    pub runs: Vec<SnapshotRun>,
    pub capabilities: HostCapabilities,
}
impl HostSnapshot {
    /// Struct consists exclusively of bounded strings, integers and boolean
    /// fields; standard serializer handles escaping once for all consumers.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("primitive snapshot serializes")
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommittedTransition {
    pub revision: u64,
    pub changed: bool,
    pub intent: Option<Intent>,
}
impl From<CommitReceipt> for CommittedTransition {
    fn from(r: CommitReceipt) -> Self {
        Self {
            revision: r.revision,
            changed: r.disposition == Disposition::Committed,
            intent: r.intent,
        }
    }
}
fn phase_str(phase: RunPhase) -> &'static str {
    match phase {
        RunPhase::Queued => "queued",
        RunPhase::DispatchUncertain => "dispatch-uncertain",
        RunPhase::Running => "running",
        RunPhase::Stopping => "stopping",
        RunPhase::Closed => "closed",
    }
}
fn result_state_str(present: bool, review: pixh_core::Review) -> &'static str {
    if !present {
        return "none";
    }
    match review {
        pixh_core::Review::Unreviewed => "unreviewed",
        pixh_core::Review::Accepted(_) => "accepted",
        pixh_core::Review::Rejected(_) => "rejected",
    }
}
pub struct HostService {
    identity: Arc<()>,
    capabilities: HostCapabilities,
    store: CatalogStore,
    team_enabled: bool,
    /// Only admissions reconstructed at ordinary startup with runtime off.
    /// Never capture a run created by this session or repurpose a live worker.
    #[cfg(feature = "provider-profile-metadata")]
    prior_model_recovery: Option<BTreeMap<RunKey, PriorModelBinding>>,
}
impl fmt::Debug for HostService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostService")
            .field("capabilities", &self.capabilities)
            .finish_non_exhaustive()
    }
}
impl HostService {
    pub fn open(
        profile: HostProfile,
        capabilities: HostCapabilities,
    ) -> Result<(Self, HostAuthority), StoreError> {
        Self::open_mode(profile, capabilities, OpenMode::Ordinary)
    }
    fn open_mode(
        profile: HostProfile,
        capabilities: HostCapabilities,
        mode: OpenMode,
    ) -> Result<(Self, HostAuthority), StoreError> {
        let store = match mode {
            OpenMode::Ordinary => CatalogStore::open(profile)?,
            OpenMode::Body => CatalogStore::open_mode(profile, true)?,
            OpenMode::Team => CatalogStore::open_version(profile, OpenMode::Team)?,
            #[cfg(any(test, feature = "team-execution-rehearsal"))]
            OpenMode::TeamQueue => return Err(StoreError::InvalidInput),
        };
        #[cfg(feature = "provider-profile-metadata")]
        let prior_model_recovery = if mode == OpenMode::Ordinary && !capabilities.runtime {
            let mut captured = BTreeMap::new();
            for desk in store.state.desks.values() {
                for binding in desk.models.values() {
                    let run = desk.workspace.get(binding.key)?;
                    if run.phase == RunPhase::DispatchUncertain {
                        let fence = run.fence.ok_or(StoreError::CorruptState)?;
                        if run.result_id.is_some()
                            || desk.model_ends.contains_key(&binding.key.run)
                            || captured
                                .insert(
                                    binding.key,
                                    PriorModelBinding {
                                        binding: binding.clone(),
                                        fence,
                                    },
                                )
                                .is_some()
                        {
                            return Err(StoreError::CorruptState);
                        }
                    }
                }
            }
            Some(captured)
        } else {
            None
        };
        let identity = Arc::new(());
        let auth = HostAuthority {
            identity: identity.clone(),
            revoked: false,
        };
        Ok((
            Self {
                identity,
                capabilities,
                store,
                team_enabled: mode == OpenMode::Team && capabilities.teams,
                #[cfg(feature = "provider-profile-metadata")]
                prior_model_recovery,
            },
            auth,
        ))
    }
    fn verify_authority(&self, auth: &HostAuthority) -> Result<(), StoreError> {
        if auth.revoked || !Arc::ptr_eq(&self.identity, &auth.identity) {
            return Err(StoreError::Unauthorized);
        }
        self.store.available()
    }
    /// Trusted native caller only, after explicit opt-in. The returned
    /// adapter exclusively borrows this existing leased service. Ordinary
    /// startup and actor commands never open provider metadata.
    #[cfg(feature = "provider-profile-metadata")]
    pub fn open_provider_profiles(
        &mut self,
        auth: &HostAuthority,
    ) -> Result<crate::ProviderCatalog<'_>, StoreError> {
        self.verify_authority(auth)?;
        crate::provider_profiles::ProviderCatalog::open(&mut self.store)
    }
    #[cfg(feature = "provider-profile-metadata")]
    fn model_runtime_setup_state(
        &self,
        auth: &HostAuthority,
    ) -> Result<ModelRuntimeSetupState, StoreError> {
        self.verify_authority(auth)?;
        let version = schema_version(&self.store.conn)?;
        verify_schema(&self.store.conn, version)?;
        if metadata(&self.store.conn)? != self.store.head
            || self.store.state.revision != self.store.head.revision
        {
            return Err(StoreError::CorruptState);
        }
        Ok(ModelRuntimeSetupState {
            revision: self.store.state.revision,
            body_storage: has_body_schema(version),
            runtime_enabled: self.capabilities.runtime,
        })
    }
    #[cfg(feature = "provider-profile-metadata")]
    fn enable_model_runtime(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<ModelRuntimeSetupState, StoreError> {
        self.verify_authority(auth)?;
        self.store.enable_body_runtime(expected)?;
        // Never reopen the prior-session reconciliation door after a grant.
        self.prior_model_recovery = None;
        self.capabilities.runtime = true;
        Ok(ModelRuntimeSetupState {
            revision: self.store.state.revision,
            body_storage: true,
            runtime_enabled: true,
        })
    }
    /// Check only the ordinary startup capture under the original exclusive
    /// lease. A session that enabled runtime can never use this path.
    #[cfg(feature = "provider-profile-metadata")]
    fn recovery_scope(
        &self,
        auth: &HostAuthority,
        scope: TranscriptScope,
        expected: u64,
    ) -> Result<&BTreeMap<RunKey, PriorModelBinding>, StoreError> {
        self.verify_authority(auth)?;
        if self.capabilities.runtime {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let captured = self
            .prior_model_recovery
            .as_ref()
            .ok_or(StoreError::CapabilitiesDisabled)?;
        if self.store.state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        if self.store.state.selected != Some(scope.workspace) {
            return Err(StoreError::InvalidInput);
        }
        let desk = self
            .store
            .state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.epoch() != scope.epoch {
            return Err(StoreError::Core(CoreError::ScopeMismatch));
        }
        Ok(captured)
    }

    #[cfg(feature = "provider-profile-metadata")]
    fn exact_prior_readback(
        &self,
        prior: &PriorModelBinding,
        expected: u64,
    ) -> Result<ModelReadback, StoreError> {
        let read = model::readback(&self.store.state, prior.binding.key, expected)?;
        if read.binding != prior.binding || read.run.fence != Some(prior.fence) {
            return Err(StoreError::RequestConflict);
        }
        if read.run.phase != RunPhase::DispatchUncertain
            || read.termination.is_some()
            || read.run.result_id.is_some()
        {
            return Err(StoreError::Core(CoreError::InvalidPhase));
        }
        Ok(read)
    }

    #[cfg(feature = "provider-profile-metadata")]
    fn prior_model_recovery_candidates(
        &self,
        auth: &HostAuthority,
        scope: TranscriptScope,
        expected: u64,
    ) -> Result<Vec<PriorModelRecoveryCandidate>, StoreError> {
        let captured = self.recovery_scope(auth, scope, expected)?;
        let mut candidates = Vec::new();
        for (key, prior) in captured {
            if key.workspace != scope.workspace || key.epoch != scope.epoch {
                continue;
            }
            let read = self.exact_prior_readback(prior, expected)?;
            candidates.push(PriorModelRecoveryCandidate {
                key: *key,
                user_message: read.binding.user_message,
                profile_id: read.binding.selection.profile_id,
                profile_revision: read.binding.selection.profile_revision,
                cancel_requested: read.run.cancel_requested,
                revision: read.revision,
            });
        }
        Ok(candidates)
    }

    /// Trusted native consent only. Close the local slot of a prior session
    /// without claiming a remote result, no effect, or starting a request.
    #[cfg(feature = "provider-profile-metadata")]
    fn reconcile_prior_model(
        &mut self,
        auth: &HostAuthority,
        scope: TranscriptScope,
        expected: u64,
        run: RunId,
        user: RequestId,
    ) -> Result<CommitReceipt, StoreError> {
        let key = RunKey {
            workspace: scope.workspace,
            epoch: scope.epoch,
            run,
        };
        let captured = self.recovery_scope(auth, scope, expected)?;
        let prior = captured.get(&key).ok_or(StoreError::InvalidInput)?;
        let read = self.exact_prior_readback(prior, expected)?;
        if read.binding.user_message != user {
            return Err(StoreError::RequestConflict);
        }
        let original_binding = read.binding;
        let fence = prior.fence;
        let end = model::End {
            key,
            fence,
            user_message: user,
            selection_sha256: original_binding.selection.digest(),
            reason: ModelEndReason::RemoteOutcomeUnknown,
        };
        let receipt = self
            .store
            .execute(None, expected, |_| Ok(Record::ModelEnd(end)), true)?;
        let verified = receipt.disposition == Disposition::Committed
            && receipt.intent.is_none()
            && expected.checked_add(1) == Some(receipt.revision)
            && model::readback(&self.store.state, key, receipt.revision).is_ok_and(|closed| {
                closed.binding == original_binding
                    && closed.run.fence == Some(fence)
                    && closed.run.phase == RunPhase::Closed
                    && closed.run.closed_by == Some(pixh_core::ClosedBy::ConfirmedExit)
                    && closed.run.result_id.is_none()
                    && closed.termination == Some(ModelEndReason::RemoteOutcomeUnknown)
            });
        if !verified
            || self
                .prior_model_recovery
                .as_mut()
                .and_then(|captured| captured.remove(&key))
                .is_none()
        {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }

    #[cfg(feature = "provider-profile-metadata")]
    fn actor_provider_profiles(
        &mut self,
        auth: &HostAuthority,
    ) -> Result<ProviderCatalog<'_>, StoreError> {
        // The actor's ordinary startup never opens a provider metadata DB.
        self.model_runtime_authority(auth)?;
        self.open_provider_profiles(auth)
    }
    #[cfg(feature = "provider-profile-metadata")]
    fn actor_enabled_provider_metadata(
        &self,
        auth: &HostAuthority,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ApprovedProviderMetadata, StoreError> {
        self.model_runtime_authority(auth)?;
        ProviderCatalog::read_existing_enabled(&self.store, expected, version)
    }
    fn team_catalog_setup_state(
        &self,
        auth: &HostAuthority,
    ) -> Result<TeamCatalogSetupState, StoreError> {
        self.verify_authority(auth)?;
        let version = schema_version(&self.store.conn)?;
        verify_schema(&self.store.conn, version)?;
        if metadata(&self.store.conn)? != self.store.head
            || self.store.state.revision != self.store.head.revision
            || (self.team_enabled && !has_team_schema(version))
        {
            return Err(StoreError::CorruptState);
        }
        Ok(TeamCatalogSetupState {
            revision: self.store.state.revision,
            body_storage: has_body_schema(version),
            team_storage: has_team_schema(version),
            team_enabled: self.team_enabled,
        })
    }
    fn enable_team_catalog(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<TeamCatalogSetupState, StoreError> {
        self.verify_authority(auth)?;
        self.teams()?;
        // Admit/migrate team first in a session, then allow a separate
        // native runtime grant on the same v4 actor. Never begin a schema
        // migration while a runtime worker may already own a request.
        if self.capabilities.runtime {
            if !self.team_enabled {
                return Err(StoreError::CapabilitiesDisabled);
            }
            let actual = self.team_catalog_setup_state(auth)?;
            if actual.revision != expected {
                return Err(StoreError::RevisionConflict);
            }
            return Ok(actual);
        }
        self.store.enable_team_catalog_schema(expected)?;
        let actual = self.team_catalog_setup_state(auth)?;
        if !actual.team_storage || actual.revision != expected {
            return Err(StoreError::OutcomeUnknown);
        }
        self.team_enabled = true;
        Ok(TeamCatalogSetupState {
            team_enabled: true,
            ..actual
        })
    }
    fn teams(&self) -> Result<(), StoreError> {
        if !self.capabilities.teams {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }
    fn team_authority(&self, auth: &HostAuthority) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        if !self.team_enabled {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn enable_team_queue_fixture(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<(), StoreError> {
        self.team_authority(auth)?;
        if self.capabilities.runtime {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.store
            .enable_catalog_schema(expected, OpenMode::TeamQueue)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_queue_fixture(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        task: team_dispatch::TaskExpectation,
        selection: ModelSelection,
        request_sha256: [u8; 32],
    ) -> Result<(CommitReceipt, team_dispatch::Binding), StoreError> {
        self.team_authority(auth)?;
        if self.capabilities.runtime {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if schema_version(&self.store.conn)? != TEAM_QUEUE_VERSION {
            return Err(StoreError::MigrationRequired);
        }
        let scope = task.scope;
        let mut admitted = None;
        let receipt = self.store.execute(
            None,
            expected,
            |catalog| {
                let record =
                    catalog.team_queue_record(expected, task, selection, request_sha256)?;
                let Record::TeamQueue(write) = &record else {
                    return Err(StoreError::CorruptState);
                };
                admitted = Some(write.binding.clone());
                Ok(record)
            },
            true,
        )?;
        let binding = admitted.ok_or(StoreError::CorruptState)?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || self.team_queue_read_fixture(auth, scope, receipt.revision, binding.task.task)?
                != Some(binding.clone())
        {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok((receipt, binding))
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_arm_fixture(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        record: team_dispatch::ArmRecord,
    ) -> Result<CommitReceipt, StoreError> {
        // Fixed test-only actor ingress. The caller is a synthetic fixture,
        // not a native consent source or an actual prepared provider owner.
        // No execution is performed here or exposed to the product.
        self.team_authority(auth)?;
        if self.capabilities.runtime || schema_version(&self.store.conn)? != TEAM_QUEUE_VERSION {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if record.approval_revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        let receipt = self
            .store
            .execute(None, expected, |_| Ok(Record::TeamArm(record)), false)?;
        let Some(Intent::Launch { key, fence }) = receipt.intent else {
            return Err(StoreError::OutcomeUnknown);
        };
        if receipt.disposition != Disposition::Committed
            || key != record.key
            || expected.checked_add(1) != Some(receipt.revision)
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let verified = (|| -> Result<bool, StoreError> {
            let state = &self.store.state;
            if state.revision != receipt.revision || state.selected != Some(key.workspace) {
                return Ok(false);
            }
            let desk = state
                .desks
                .get(&key.workspace)
                .ok_or(StoreError::WorkspaceNotFound)?;
            let binding = desk
                .team_runs
                .get(record.task)
                .ok_or(StoreError::InvalidInput)?;
            let run = desk.workspace.get(key)?;
            Ok(binding.key == key
                && binding.request_sha256 == record.request_sha256
                && binding.selection.digest() == record.selection_sha256
                && run.phase == RunPhase::DispatchUncertain
                && run.fence == Some(fence)
                && !run.cancel_requested
                && run.result_id.is_none())
        })();
        if !matches!(verified, Ok(true)) {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_queue_read_fixture(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
    ) -> Result<Option<team_dispatch::Binding>, StoreError> {
        // Test-only prior queue read, deliberately available after a fresh
        // ordinary lease with no team/runtime reactivation. No remote effect.
        self.verify_authority(auth)?;
        self.teams()?;
        if schema_version(&self.store.conn)? != TEAM_QUEUE_VERSION {
            return Err(StoreError::MigrationRequired);
        }
        let state = &self.store.state;
        if state.revision != expected || state.selected != Some(scope.workspace) {
            return Err(StoreError::RevisionConflict);
        }
        let desk = state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.epoch() != scope.epoch {
            return Err(StoreError::InvalidInput);
        }
        Ok(desk.team_runs.get(task).cloned())
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_execution_read_fixture(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
    ) -> Result<Option<team_dispatch::ExecutionReadback>, StoreError> {
        let binding = self.team_queue_read_fixture(auth, scope, expected, task)?;
        let desk = self
            .store
            .state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        let readback = desk
            .team_runs
            .read_execution(&desk.workspace, expected, task)?;
        if readback.as_ref().map(|x| &x.binding) != binding.as_ref() {
            return Err(StoreError::CorruptState);
        }
        Ok(readback)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_settle_fixture(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        settlement: team_dispatch::Settlement,
    ) -> Result<CommitReceipt, StoreError> {
        self.verify_authority(auth)?;
        self.teams()?;
        if self.capabilities.runtime || schema_version(&self.store.conn)? != TEAM_QUEUE_VERSION {
            return Err(StoreError::CapabilitiesDisabled);
        }
        // A fresh ordinary lease may close an unresolved prior live run only
        // as RemoteOutcomeUnknown. It cannot assert NotAttempted or success.
        if !self.team_enabled
            && !matches!(
                &settlement,
                team_dispatch::Settlement::End {
                    reason: ModelEndReason::RemoteOutcomeUnknown,
                    ..
                }
            )
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let receipt = self.store.execute(
            None,
            expected,
            |_| Ok(Record::TeamSettlement(settlement)),
            true,
        )?;
        if receipt.disposition != Disposition::Committed || receipt.intent.is_some() {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_queue_cancel_fixture(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        // Explicit test-only local cancellation, including a reopened queued
        // binding. There is no armed worker, so core can close locally.
        self.verify_authority(auth)?;
        self.teams()?;
        if self.capabilities.runtime || schema_version(&self.store.conn)? != TEAM_QUEUE_VERSION {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.store.execute(
            None,
            expected,
            |catalog| {
                let desk = catalog
                    .desks
                    .get(&key.workspace)
                    .ok_or(StoreError::WorkspaceNotFound)?;
                Ok(Record::TeamQueueCancel {
                    workspace_revision: desk.workspace.revision(),
                    key,
                })
            },
            true,
        )
    }
    fn team_read(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<pixh_team::Snapshot, StoreError> {
        self.team_authority(auth)?;
        team::read(&self.store.state, scope, expected)
    }
    fn team_mutate(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        action: TeamAction,
    ) -> Result<TeamCommit, StoreError> {
        self.team_authority(auth)?;
        // Local team edits advance the shared global revision. Until model
        // settlement can safely revalidate an unrelated CAS change, do not
        // race any nonclosed run in a runtime-enabled session. Readback is
        // still available; a definitively refused edit never reaches the log.
        if self.capabilities.runtime
            && self.store.state.desks.values().any(|desk| {
                desk.workspace
                    .list()
                    .any(|run| run.phase != RunPhase::Closed)
            })
        {
            return Err(StoreError::Core(CoreError::InvalidPhase));
        }
        let receipt = self.store.execute(
            None,
            expected,
            |catalog| team::local_record(catalog, scope, action),
            true,
        )?;
        let snapshot = self.team_read(auth, scope, receipt.revision)?;
        Ok(TeamCommit { receipt, snapshot })
    }
    pub fn snapshot(&self, auth: &HostAuthority) -> Result<HostSnapshot, StoreError> {
        self.verify_authority(auth)?;
        let mut workspaces = Vec::new();
        let mut runs = Vec::new();
        for desk in self.store.state.desks.values() {
            let id = desk.workspace.id().get().to_string();
            let epoch = desk.workspace.epoch().get().to_string();
            workspaces.push(SnapshotWorkspace {
                id: id.clone(),
                workspace_epoch: epoch.clone(),
                title: desk.title.clone(),
            });
            for run in desk.workspace.list() {
                runs.push(SnapshotRun {
                    id: run.key.run.get().to_string(),
                    workspace_id: id.clone(),
                    workspace_epoch: epoch.clone(),
                    phase: phase_str(run.phase),
                    cancel_requested: run.cancel_requested,
                    result_state: result_state_str(run.result_id.is_some(), run.review),
                });
            }
        }
        Ok(HostSnapshot {
            schema: 1,
            revision: self.store.state.revision,
            workspaces,
            selected_workspace_id: self.store.state.selected.map(|id| id.get().to_string()),
            runs,
            capabilities: self.capabilities,
        })
    }
    /// Trusted native setup/catalog operations, not renderer-supplied IDs.
    pub fn create_workspace(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        id: WorkspaceId,
        epoch: WorkspaceEpoch,
        title: &str,
        capacity: usize,
    ) -> Result<u64, StoreError> {
        self.verify_authority(auth)?;
        let title = title_input(title)?;
        let r = self.store.execute(
            None,
            expected,
            |_| {
                Ok(Record::Create {
                    workspace: id,
                    epoch,
                    title,
                    capacity,
                })
            },
            false,
        )?;
        Ok(r.revision)
    }
    pub fn select_workspace(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        id: Option<WorkspaceId>,
    ) -> Result<u64, StoreError> {
        self.verify_authority(auth)?;
        Ok(self
            .store
            .execute(None, expected, |_| Ok(Record::Select(id)), false)?
            .revision)
    }
    /// Trusted in-process core fact path only. Do not expose as Tauri command
    /// or let renderer supply a Command/dispatch fence/Confirm* fact.
    pub fn apply_command(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        command: Command,
    ) -> Result<CommittedTransition, StoreError> {
        self.verify_authority(auth)?;
        Ok(self
            .store
            .execute(
                None,
                expected,
                |catalog| catalog.core_record(command),
                false,
            )?
            .into())
    }
    /// Exact native retry envelope: preserve original prior GLOBAL and
    /// workspace revision. Duplicate committed request gets no intent.
    pub fn apply_command_with_id(
        &mut self,
        auth: &HostAuthority,
        id: RequestId,
        expected_global: u64,
        workspace_revision: u64,
        command: Command,
    ) -> Result<CommitReceipt, StoreError> {
        self.verify_authority(auth)?;
        self.store.execute(
            Some(id),
            expected_global,
            |_| {
                Ok(Record::Core {
                    workspace_revision,
                    command,
                })
            },
            false,
        )
    }
    /// Trusted legacy API retained for original boundary tests/runtime owner.
    /// Renderer uses cancel_queued_local ONLY, so disabled runtime cannot
    /// produce Stop intent from UI or pretend to terminate a live process.
    pub fn request_cancel(
        &mut self,
        auth: &HostAuthority,
        workspace_id: WorkspaceId,
        workspace_epoch: WorkspaceEpoch,
        run_id: RunId,
        expected: u64,
    ) -> Result<CommittedTransition, StoreError> {
        self.verify_authority(auth)?;
        self.teams()?;
        self.apply_command(
            auth,
            expected,
            Command::RequestCancel(RunKey {
                workspace: workspace_id,
                epoch: workspace_epoch,
                run: run_id,
            }),
        )
    }
    /// Actual durable local queue with host allocated positive global RunId
    /// and request ID in the same transaction. No external launch.
    pub fn queue_local(
        &mut self,
        auth: &HostAuthority,
        workspace: WorkspaceId,
        epoch: WorkspaceEpoch,
        expected: u64,
    ) -> Result<HostSnapshot, StoreError> {
        self.verify_authority(auth)?;
        self.teams()?;
        self.store.execute(
            None,
            expected,
            |catalog| catalog.local_queue(workspace, epoch),
            true,
        )?;
        self.snapshot(auth)
    }
    pub fn cancel_queued_local(
        &mut self,
        auth: &HostAuthority,
        key: RunKey,
        expected: u64,
    ) -> Result<HostSnapshot, StoreError> {
        self.verify_authority(auth)?;
        self.teams()?;
        self.store
            .execute(None, expected, |catalog| catalog.local_cancel(key), true)?;
        self.snapshot(auth)
    }
    fn commit_transcript(
        &mut self,
        auth: &HostAuthority,
        id: Option<RequestId>,
        expected: u64,
        write: transcript::TranscriptWrite,
    ) -> Result<CommitReceipt, StoreError> {
        self.verify_authority(auth)?;
        self.store
            .execute(id, expected, |_| Ok(Record::Transcript(write)), true)
    }
    fn model_context(
        &self,
        auth: &HostAuthority,
        scope: TranscriptScope,
        user: RequestId,
        expected: u64,
    ) -> Result<ModelContext, StoreError> {
        self.verify_authority(auth)?;
        model::context(&self.store.state, scope, user, expected)
    }
    fn model_readback(
        &self,
        auth: &HostAuthority,
        scope: TranscriptScope,
        user: RequestId,
        expected: u64,
    ) -> Result<Option<ModelReadback>, StoreError> {
        self.verify_authority(auth)?;
        model::readback_for_user(&self.store.state, scope, user, expected)
    }
    fn model_runtime_authority(&self, auth: &HostAuthority) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        if !self.capabilities.runtime {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }
    fn admit_model(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        scope: TranscriptScope,
        user: RequestId,
        selection: ModelSelection,
    ) -> Result<CommitReceipt, StoreError> {
        self.model_runtime_authority(auth)?;
        self.store.execute(
            None,
            expected,
            |state| model::local_admission(state, scope, user, selection),
            false,
        )
    }
    fn complete_model(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        completion: model::Completion,
    ) -> Result<CommitReceipt, StoreError> {
        self.model_runtime_authority(auth)?;
        self.store.execute(
            None,
            expected,
            |_| Ok(Record::ModelComplete(completion)),
            true,
        )
    }
    fn end_model(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        end: model::End,
    ) -> Result<CommitReceipt, StoreError> {
        self.model_runtime_authority(auth)?;
        self.store
            .execute(None, expected, |_| Ok(Record::ModelEnd(end)), true)
    }
    fn cancel_model(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        self.model_runtime_authority(auth)?;
        self.store
            .execute(None, expected, |state| model::cancel(state, key), false)
    }
    fn transcript(
        &self,
        auth: &HostAuthority,
        read: TranscriptRead,
    ) -> Result<TranscriptPage, StoreError> {
        self.verify_authority(auth)?;
        transcript::page(&self.store.state, read)
    }
    pub fn into_profile(self) -> HostProfile {
        self.store.into_profile()
    }
}

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
const MAILBOX: usize = 32;
const REPLY_WAIT: Duration = Duration::from_secs(30);
enum Message {
    Snapshot(SyncSender<Result<HostSnapshot, StoreError>>),
    TeamSetup(SyncSender<Result<TeamCatalogSetupState, StoreError>>),
    EnableTeamCatalog(u64, SyncSender<Result<TeamCatalogSetupState, StoreError>>),
    #[cfg(feature = "provider-profile-metadata")]
    RuntimeSetup(SyncSender<Result<ModelRuntimeSetupState, StoreError>>),
    #[cfg(feature = "provider-profile-metadata")]
    PriorRecoveryCandidates(
        TranscriptScope,
        u64,
        SyncSender<Result<Vec<PriorModelRecoveryCandidate>, StoreError>>,
    ),
    #[cfg(feature = "provider-profile-metadata")]
    ReconcilePriorModel(
        TranscriptScope,
        u64,
        RunId,
        RequestId,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    #[cfg(feature = "provider-profile-metadata")]
    EnableModelRuntime(u64, SyncSender<Result<ModelRuntimeSetupState, StoreError>>),
    #[cfg(feature = "provider-profile-metadata")]
    ProviderSnapshot(SyncSender<Result<ProviderSnapshot, StoreError>>),
    #[cfg(feature = "provider-profile-metadata")]
    ProviderCreate(
        u64,
        ApprovedProviderMetadata,
        SyncSender<Result<ProviderCommit, StoreError>>,
    ),
    #[cfg(feature = "provider-profile-metadata")]
    ProviderState(
        u64,
        ProviderVersion,
        ProfileState,
        SyncSender<Result<ProviderCommit, StoreError>>,
    ),
    #[cfg(feature = "provider-profile-metadata")]
    ProviderActivate(
        u64,
        ProviderVersion,
        SyncSender<Result<ProviderCommit, StoreError>>,
    ),
    #[cfg(feature = "provider-profile-metadata")]
    ProviderMetadata(
        u64,
        ProviderVersion,
        SyncSender<Result<ApprovedProviderMetadata, StoreError>>,
    ),
    Create(
        u64,
        WorkspaceId,
        WorkspaceEpoch,
        String,
        usize,
        SyncSender<Result<u64, StoreError>>,
    ),
    Select(
        u64,
        Option<WorkspaceId>,
        SyncSender<Result<u64, StoreError>>,
    ),
    Queue(
        WorkspaceId,
        WorkspaceEpoch,
        u64,
        SyncSender<Result<HostSnapshot, StoreError>>,
    ),
    Cancel(RunKey, u64, SyncSender<Result<HostSnapshot, StoreError>>),
    TranscriptCommit(
        Option<RequestId>,
        u64,
        transcript::TranscriptWrite,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    TranscriptRead(
        TranscriptRead,
        SyncSender<Result<TranscriptPage, StoreError>>,
    ),
    ModelContext(
        TranscriptScope,
        RequestId,
        u64,
        SyncSender<Result<ModelContext, StoreError>>,
    ),
    ModelReadback(
        TranscriptScope,
        RequestId,
        u64,
        SyncSender<Result<Option<ModelReadback>, StoreError>>,
    ),
    ModelAdmit(
        u64,
        TranscriptScope,
        RequestId,
        ModelSelection,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    ModelComplete(
        u64,
        model::Completion,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    ModelCancel(u64, RunKey, SyncSender<Result<CommitReceipt, StoreError>>),
    ModelEnd(
        u64,
        model::End,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    EnableTeamQueueFixture(u64, SyncSender<Result<(), StoreError>>),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamQueueFixture(
        u64,
        team_dispatch::TaskExpectation,
        ModelSelection,
        [u8; 32],
        SyncSender<Result<(CommitReceipt, team_dispatch::Binding), StoreError>>,
    ),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamArmFixture(
        u64,
        team_dispatch::ArmRecord,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamQueueReadFixture(
        pixh_team::Scope,
        u64,
        pixh_team::TaskId,
        SyncSender<Result<Option<team_dispatch::Binding>, StoreError>>,
    ),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamQueueCancelFixture(u64, RunKey, SyncSender<Result<CommitReceipt, StoreError>>),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamExecutionReadFixture(
        pixh_team::Scope,
        u64,
        pixh_team::TaskId,
        SyncSender<Result<Option<team_dispatch::ExecutionReadback>, StoreError>>,
    ),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamSettleFixture(
        u64,
        team_dispatch::Settlement,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    TeamRead(
        pixh_team::Scope,
        u64,
        SyncSender<Result<pixh_team::Snapshot, StoreError>>,
    ),
    TeamMutate(
        pixh_team::Scope,
        u64,
        TeamAction,
        SyncSender<Result<TeamCommit, StoreError>>,
    ),
}
/// The only production catalog owner. Its nonserializable authority never
/// leaves this worker. No generic renderer core-command path.
pub struct CatalogActor {
    sender: Option<SyncSender<Message>>,
    worker: Option<JoinHandle<()>>,
}
fn receive<T>(rx: Receiver<Result<T, StoreError>>) -> Result<T, StoreError> {
    match rx.recv_timeout(REPLY_WAIT) {
        Ok(r) => r,
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
            Err(StoreError::OutcomeUnknown)
        }
    }
}
impl CatalogActor {
    pub fn open(profile: HostProfile, capabilities: HostCapabilities) -> Result<Self, StoreError> {
        Self::open_mode(profile, capabilities, OpenMode::Ordinary)
    }

    /// Explicit trusted native opt-in to body storage. An existing validated
    /// v2 catalog is upgraded transactionally, never by ordinary open; v2
    /// inline records remain unchanged. Do not expose to renderer or invoke
    /// automatically against previously released user profiles.
    pub fn open_with_body_storage(
        profile: HostProfile,
        capabilities: HostCapabilities,
    ) -> Result<Self, StoreError> {
        Self::open_mode(profile, capabilities, OpenMode::Body)
    }
    /// Explicit trusted opt-in to the original team catalog. Existing v2
    /// must first be explicitly admitted to body storage; v3 -> v4 changes
    /// journal codec version only, with the same sole writer/tables. No
    /// runtime execution, browser data import or automatic migration.
    pub fn open_with_team_catalog(
        profile: HostProfile,
        capabilities: HostCapabilities,
    ) -> Result<Self, StoreError> {
        if !capabilities.teams {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Self::open_mode(profile, capabilities, OpenMode::Team)
    }

    fn open_mode(
        profile: HostProfile,
        capabilities: HostCapabilities,
        mode: OpenMode,
    ) -> Result<Self, StoreError> {
        let (sender, receiver) = mpsc::sync_channel(MAILBOX);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("pixh-native-catalog".into())
            .spawn(
                move || match HostService::open_mode(profile, capabilities, mode) {
                    Ok((mut service, auth)) => {
                        if ready_tx.send(Ok(())).is_err() {
                            return;
                        }
                        while let Ok(msg) = receiver.recv() {
                            match msg {
                                Message::Snapshot(reply) => {
                                    let _ = reply.send(service.snapshot(&auth));
                                }
                                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                                Message::EnableTeamQueueFixture(expected, reply) => {
                                    let _ = reply
                                        .send(service.enable_team_queue_fixture(&auth, expected));
                                }
                                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                                Message::TeamQueueFixture(
                                    expected,
                                    task,
                                    selection,
                                    hash,
                                    reply,
                                ) => {
                                    let _ = reply.send(service.team_queue_fixture(
                                        &auth, expected, task, selection, hash,
                                    ));
                                }
                                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                                Message::TeamArmFixture(expected, record, reply) => {
                                    let _ = reply
                                        .send(service.team_arm_fixture(&auth, expected, record));
                                }
                                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                                Message::TeamQueueReadFixture(scope, expected, task, reply) => {
                                    let _ = reply.send(
                                        service
                                            .team_queue_read_fixture(&auth, scope, expected, task),
                                    );
                                }
                                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                                Message::TeamExecutionReadFixture(scope, expected, task, reply) => {
                                    let _ =
                                        reply.send(service.team_execution_read_fixture(
                                            &auth, scope, expected, task,
                                        ));
                                }
                                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                                Message::TeamSettleFixture(expected, settlement, reply) => {
                                    let _ = reply.send(
                                        service.team_settle_fixture(&auth, expected, settlement),
                                    );
                                }
                                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                                Message::TeamQueueCancelFixture(expected, key, reply) => {
                                    let _ = reply.send(
                                        service.team_queue_cancel_fixture(&auth, expected, key),
                                    );
                                }
                                Message::TeamSetup(reply) => {
                                    let _ = reply.send(service.team_catalog_setup_state(&auth));
                                }
                                Message::EnableTeamCatalog(expected, reply) => {
                                    let _ =
                                        reply.send(service.enable_team_catalog(&auth, expected));
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::RuntimeSetup(reply) => {
                                    let _ = reply.send(service.model_runtime_setup_state(&auth));
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::PriorRecoveryCandidates(scope, expected, reply) => {
                                    let _ =
                                        reply.send(service.prior_model_recovery_candidates(
                                            &auth, scope, expected,
                                        ));
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::ReconcilePriorModel(scope, expected, run, user, reply) => {
                                    let _ =
                                        reply.send(service.reconcile_prior_model(
                                            &auth, scope, expected, run, user,
                                        ));
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::EnableModelRuntime(expected, reply) => {
                                    let _ =
                                        reply.send(service.enable_model_runtime(&auth, expected));
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::ProviderSnapshot(reply) => {
                                    let _ = reply.send(
                                        service
                                            .actor_provider_profiles(&auth)
                                            .and_then(|mut p| p.snapshot()),
                                    );
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::ProviderCreate(expected, metadata, reply) => {
                                    let _ = reply.send(
                                        service
                                            .actor_provider_profiles(&auth)
                                            .and_then(|mut p| p.create(expected, metadata)),
                                    );
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::ProviderState(expected, version, next, reply) => {
                                    let _ = reply.send(
                                        service
                                            .actor_provider_profiles(&auth)
                                            .and_then(|mut p| p.set_state(expected, version, next)),
                                    );
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::ProviderActivate(expected, version, reply) => {
                                    let _ = reply.send(
                                        service.actor_provider_profiles(&auth).and_then(|mut p| {
                                            p.record_activation(expected, version)
                                        }),
                                    );
                                }
                                #[cfg(feature = "provider-profile-metadata")]
                                Message::ProviderMetadata(expected, version, reply) => {
                                    let _ =
                                        reply.send(service.actor_enabled_provider_metadata(
                                            &auth, expected, version,
                                        ));
                                }
                                Message::Create(rev, id, epoch, title, capacity, reply) => {
                                    let _ =
                                        reply.send(service.create_workspace(
                                            &auth, rev, id, epoch, &title, capacity,
                                        ));
                                }
                                Message::Select(rev, id, reply) => {
                                    let _ = reply.send(service.select_workspace(&auth, rev, id));
                                }
                                Message::Queue(id, epoch, rev, reply) => {
                                    let _ = reply.send(service.queue_local(&auth, id, epoch, rev));
                                }
                                Message::Cancel(key, rev, reply) => {
                                    let _ =
                                        reply.send(service.cancel_queued_local(&auth, key, rev));
                                }
                                Message::TranscriptCommit(id, rev, write, reply) => {
                                    let _ = reply
                                        .send(service.commit_transcript(&auth, id, rev, write));
                                }
                                Message::TranscriptRead(read, reply) => {
                                    let _ = reply.send(service.transcript(&auth, read));
                                }
                                Message::ModelContext(scope, user, rev, reply) => {
                                    let _ =
                                        reply.send(service.model_context(&auth, scope, user, rev));
                                }
                                Message::ModelReadback(scope, user, rev, reply) => {
                                    let _ =
                                        reply.send(service.model_readback(&auth, scope, user, rev));
                                }
                                Message::ModelAdmit(rev, scope, user, selection, reply) => {
                                    let _ = reply.send(
                                        service.admit_model(&auth, rev, scope, user, selection),
                                    );
                                }
                                Message::ModelComplete(rev, completion, reply) => {
                                    let _ =
                                        reply.send(service.complete_model(&auth, rev, completion));
                                }
                                Message::ModelCancel(rev, key, reply) => {
                                    let _ = reply.send(service.cancel_model(&auth, rev, key));
                                }
                                Message::ModelEnd(rev, end, reply) => {
                                    let _ = reply.send(service.end_model(&auth, rev, end));
                                }
                                Message::TeamRead(scope, rev, reply) => {
                                    let _ = reply.send(service.team_read(&auth, scope, rev));
                                }
                                Message::TeamMutate(scope, rev, action, reply) => {
                                    let _ =
                                        reply.send(service.team_mutate(&auth, scope, rev, action));
                                }
                            }
                        }
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                    }
                },
            )?;
        receive(ready_rx)?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
        })
    }
    fn send(&self, msg: Message) -> Result<(), StoreError> {
        self.sender
            .as_ref()
            .ok_or(StoreError::Unavailable)?
            .try_send(msg)
            .map_err(|e| match e {
                TrySendError::Full(_) => StoreError::QueueFull,
                TrySendError::Disconnected(_) => StoreError::Unavailable,
            })
    }
    pub fn snapshot(&self) -> Result<HostSnapshot, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::Snapshot(tx))?;
        receive(rx)
    }
    /// Reads durable body-schema support without granting session runtime permission.
    #[cfg(feature = "provider-profile-metadata")]
    pub fn model_runtime_setup_state(&self) -> Result<ModelRuntimeSetupState, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::RuntimeSetup(tx))?;
        receive(rx)
    }
    /// Native-only read of exact unresolved model admissions from this
    /// actor's ordinary startup. No endpoint, prompt, credential or fence.
    #[cfg(feature = "provider-profile-metadata")]
    pub fn prior_model_recovery_candidates(
        &self,
        scope: TranscriptScope,
        expected_revision: u64,
    ) -> Result<Vec<PriorModelRecoveryCandidate>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::PriorRecoveryCandidates(
            scope,
            expected_revision,
            tx,
        ))?;
        receive(rx)
    }

    /// Native trusted action only after actual user acknowledgement that
    /// the remote outcome remains unknown and no current local worker owns
    /// this prior admission. Unknown receipt: read back, never resubmit.
    #[cfg(feature = "provider-profile-metadata")]
    pub fn reconcile_prior_model(
        &self,
        scope: TranscriptScope,
        expected_revision: u64,
        run: RunId,
        user: RequestId,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ReconcilePriorModel(
            scope,
            expected_revision,
            run,
            user,
            tx,
        ))?;
        receive(rx)
    }

    /// Native trusted action only after actual user consent. Exact global CAS;
    /// no automatic migration, provider activation, credential or network call.
    #[cfg(feature = "provider-profile-metadata")]
    pub fn enable_model_runtime(
        &self,
        expected_global_revision: u64,
    ) -> Result<ModelRuntimeSetupState, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::EnableModelRuntime(expected_global_revision, tx))?;
        receive(rx)
    }
    /// Explicit native provider setup only. Never call at ordinary startup.
    #[cfg(feature = "provider-profile-metadata")]
    pub fn provider_snapshot(&self) -> Result<ProviderSnapshot, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProviderSnapshot(tx))?;
        receive(rx)
    }
    #[cfg(feature = "provider-profile-metadata")]
    pub fn create_provider_profile(
        &self,
        expected: u64,
        metadata: ApprovedProviderMetadata,
    ) -> Result<ProviderCommit, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProviderCreate(expected, metadata, tx))?;
        receive(rx)
    }
    #[cfg(feature = "provider-profile-metadata")]
    pub fn set_provider_profile_state(
        &self,
        expected: u64,
        version: ProviderVersion,
        next: ProfileState,
    ) -> Result<ProviderCommit, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProviderState(expected, version, next, tx))?;
        receive(rx)
    }
    #[cfg(feature = "provider-profile-metadata")]
    pub fn activate_provider_profile(
        &self,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProviderCommit, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProviderActivate(expected, version, tx))?;
        receive(rx)
    }
    /// Native-only exact version readback. Destination must never be logged
    /// or marshalled to renderer; no credential is present.
    #[cfg(feature = "provider-profile-metadata")]
    pub fn enabled_provider_metadata(
        &self,
        expected_catalog_revision: u64,
        version: ProviderVersion,
    ) -> Result<ApprovedProviderMetadata, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProviderMetadata(
            expected_catalog_revision,
            version,
            tx,
        ))?;
        receive(rx)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    pub fn enable_team_queue_fixture(&self, expected: u64) -> Result<(), StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::EnableTeamQueueFixture(expected, tx))?;
        receive(rx)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    pub fn team_queue_fixture(
        &self,
        expected: u64,
        task: team_dispatch::TaskExpectation,
        selection: ModelSelection,
        hash: [u8; 32],
    ) -> Result<(CommitReceipt, team_dispatch::Binding), StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamQueueFixture(
            expected, task, selection, hash, tx,
        ))?;
        receive(rx)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    pub fn team_arm_fixture(
        &self,
        expected: u64,
        record: team_dispatch::ArmRecord,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamArmFixture(expected, record, tx))?;
        receive(rx)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    pub fn team_queue_read_fixture(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
    ) -> Result<Option<team_dispatch::Binding>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamQueueReadFixture(scope, expected, task, tx))?;
        receive(rx)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    pub fn team_execution_read_fixture(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
    ) -> Result<Option<team_dispatch::ExecutionReadback>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamExecutionReadFixture(scope, expected, task, tx))?;
        receive(rx)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    pub fn team_settle_fixture(
        &self,
        expected: u64,
        settlement: team_dispatch::Settlement,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamSettleFixture(expected, settlement, tx))?;
        receive(rx)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    pub fn team_queue_cancel_fixture(
        &self,
        expected: u64,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamQueueCancelFixture(expected, key, tx))?;
        receive(rx)
    }
    pub fn team_catalog_setup_state(&self) -> Result<TeamCatalogSetupState, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamSetup(tx))?;
        receive(rx)
    }
    /// Trusted native consent only. The same sole actor upgrades local storage;
    /// no provider metadata, model runtime, dispatch or review authority.
    pub fn enable_team_catalog(
        &self,
        expected_global_revision: u64,
    ) -> Result<TeamCatalogSetupState, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::EnableTeamCatalog(expected_global_revision, tx))?;
        receive(rx)
    }
    /// Read authoritative team catalog only for selected scope, exact
    /// global revision, and explicitly admitted team mode.
    pub fn read_team(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<pixh_team::Snapshot, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamRead(scope, expected, tx))?;
        receive(rx)
    }
    /// Trusted native action only. Caller authenticates human completion;
    /// no dispatch/review/provider authority is granted. Unknown receipt:
    /// reconcile by reading, never automatically retry.
    pub fn mutate_team(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        action: TeamAction,
    ) -> Result<TeamCommit, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamMutate(
            scope,
            expected,
            action.canonicalized()?,
            tx,
        ))?;
        receive(rx)
    }
    /// Trusted native bootstrap only. Renderer cannot allocate its own ID.
    pub fn create_workspace(
        &self,
        rev: u64,
        id: WorkspaceId,
        epoch: WorkspaceEpoch,
        title: &str,
        capacity: usize,
    ) -> Result<u64, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::Create(
            rev,
            id,
            epoch,
            title_input(title)?,
            capacity,
            tx,
        ))?;
        receive(rx)
    }
    pub fn select_workspace(&self, rev: u64, id: Option<WorkspaceId>) -> Result<u64, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::Select(rev, id, tx))?;
        receive(rx)
    }
    pub fn queue_local(
        &self,
        workspace: WorkspaceId,
        epoch: WorkspaceEpoch,
        expected: u64,
    ) -> Result<HostSnapshot, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::Queue(workspace, epoch, expected, tx))?;
        receive(rx)
    }
    pub fn cancel_queued_local(
        &self,
        key: RunKey,
        expected: u64,
    ) -> Result<HostSnapshot, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::Cancel(key, expected, tx))?;
        receive(rx)
    }
    /// Records user-authored text, never causes dispatch. Native caller must
    /// retain the same globally unique request ID and prior revision if it
    /// reconciles an uncertain acknowledgement; do not allocate and resend.
    pub fn append_user_message(
        &self,
        request_id: RequestId,
        expected_revision: u64,
        scope: TranscriptScope,
        text: &str,
    ) -> Result<CommitReceipt, StoreError> {
        self.commit_message(
            Some(request_id),
            expected_revision,
            transcript::TranscriptWrite::new(scope, None, text)?,
        )
    }

    /// Trusted native evidence boundary ONLY: call after a reply was actually
    /// confirmed by its owner. Never expose to renderer/provider as authority.
    /// The stored reply cannot dispatch, settle a run, or fabricate a result.
    pub fn record_confirmed_reply(
        &self,
        request_id: RequestId,
        expected_revision: u64,
        scope: TranscriptScope,
        reply_to: RequestId,
        text: &str,
    ) -> Result<CommitReceipt, StoreError> {
        self.commit_message(
            Some(request_id),
            expected_revision,
            transcript::TranscriptWrite::new(scope, Some(reply_to), text)?,
        )
    }

    /// Persists confirmed user-authored input with a host-allocated request
    /// (also message) ID in the same catalog transaction. No dispatch.
    ///
    /// OutcomeUnknown means stop: read the exact scoped transcript and
    /// reconcile; never automatically submit again with a fresh revision/ID.
    pub fn append_user_message_local(
        &self,
        expected_revision: u64,
        scope: TranscriptScope,
        text: &str,
    ) -> Result<CommitReceipt, StoreError> {
        self.commit_message(
            None,
            expected_revision,
            transcript::TranscriptWrite::new(scope, None, text)?,
        )
    }

    /// Trusted native evidence ONLY, after actual confirmed reply. The
    /// caller supplies the existing user-message ID, never the new message
    /// ID. This does not dispatch, confirm a run, or execute a provider.
    /// Same no-resubmit rule applies on OutcomeUnknown.
    pub fn record_confirmed_reply_local(
        &self,
        expected_revision: u64,
        scope: TranscriptScope,
        reply_to: RequestId,
        text: &str,
    ) -> Result<CommitReceipt, StoreError> {
        self.commit_message(
            None,
            expected_revision,
            transcript::TranscriptWrite::new(scope, Some(reply_to), text)?,
        )
    }

    /// Body-backed user input, no dispatch. Requires previously admitted
    /// body-storage schema. Same global CAS, auto ID and unknown-ACK policy.
    pub fn append_user_message_body_local(
        &self,
        expected_revision: u64,
        scope: TranscriptScope,
        text: &str,
    ) -> Result<CommitReceipt, StoreError> {
        self.commit_message(
            None,
            expected_revision,
            transcript::TranscriptWrite::new_body(scope, None, text)?,
        )
    }

    /// Body-backed confirmed reply, trusted native evidence ONLY. This
    /// persists one full reply in the same transaction, not a model launch,
    /// run settlement or stream fragment. Never expose as renderer command.
    pub fn record_confirmed_reply_body_local(
        &self,
        expected_revision: u64,
        scope: TranscriptScope,
        reply_to: RequestId,
        text: &str,
    ) -> Result<CommitReceipt, StoreError> {
        self.commit_message(
            None,
            expected_revision,
            transcript::TranscriptWrite::new_body(scope, Some(reply_to), text)?,
        )
    }

    fn commit_message(
        &self,
        id: Option<RequestId>,
        expected: u64,
        write: transcript::TranscriptWrite,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TranscriptCommit(id, expected, write, tx))?;
        receive(rx)
    }

    // Test only: model an admitted request whose acknowledgement receiver
    // disappears. The actual actor still owns the transaction and ID.
    #[cfg(test)]
    pub(super) fn abandon_local_message_ack_for_test(
        &self,
        expected: u64,
        scope: TranscriptScope,
        text: &str,
    ) -> Result<(), StoreError> {
        let write = transcript::TranscriptWrite::new(scope, None, text)?;
        let (tx, rx) = mpsc::sync_channel(1);
        drop(rx);
        self.send(Message::TranscriptCommit(None, expected, write, tx))
    }

    pub fn read_transcript(&self, read: TranscriptRead) -> Result<TranscriptPage, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TranscriptRead(read, tx))?;
        receive(rx)
    }
    /// Trusted native read-only context preparation. No endpoint/key access.
    pub fn read_model_context(
        &self,
        scope: TranscriptScope,
        user_message: RequestId,
        expected_revision: u64,
    ) -> Result<ModelContext, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ModelContext(
            scope,
            user_message,
            expected_revision,
            tx,
        ))?;
        receive(rx)
    }

    /// Reconcile a missing admission/settlement receipt without allocating
    /// another request or restarting a model. Exact original user scope.
    pub fn read_model_for_user(
        &self,
        scope: TranscriptScope,
        user_message: RequestId,
        expected_revision: u64,
    ) -> Result<Option<ModelReadback>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ModelReadback(
            scope,
            user_message,
            expected_revision,
            tx,
        ))?;
        receive(rx)
    }

    /// TRUSTED native runtime admission only. Caller must authenticate actual
    /// selected profile ID/version and explicit user authorization. Store
    /// validates the durable context and commits Queue+Arm atomically. Fresh
    /// Launch intent is data, not an execution handle: future private owner
    /// must consume it once; no executor is wired here. OutcomeUnknown means
    /// read_model_for_user and reconcile, never automatically resubmit.
    pub fn admit_model_run(
        &self,
        expected_revision: u64,
        scope: TranscriptScope,
        user_message: RequestId,
        selection: ModelSelection,
    ) -> Result<CommitReceipt, StoreError> {
        selection.validate()?;
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ModelAdmit(
            expected_revision,
            scope,
            user_message,
            selection,
            tx,
        ))?;
        receive(rx)
    }

    /// TRUSTED native confirmed terminal evidence only. Never expose this
    /// method to renderer or invoke on deltas/timeout/unchecked provider text.
    /// One atomic commit of full body, exact user reply and fenced run result.
    pub fn record_confirmed_model_reply(
        &self,
        expected_revision: u64,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        user_message: RequestId,
        selection: &ModelSelection,
        text: &str,
    ) -> Result<CommitReceipt, StoreError> {
        selection.validate()?;
        let scope = TranscriptScope {
            workspace: key.workspace,
            epoch: key.epoch,
        };
        let completion = model::Completion {
            key,
            fence,
            selection_sha256: selection.digest(),
            write: transcript::TranscriptWrite::new_body(scope, Some(user_message), text)?,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ModelComplete(expected_revision, completion, tx))?;
        receive(rx)
    }

    /// Durable cancellation latch only. Without a real owned executor no
    /// remote no-effect/exit is fabricated and no new dispatch is possible.
    pub fn cancel_model_admission(
        &self,
        expected_revision: u64,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ModelCancel(expected_revision, key, tx))?;
        receive(rx)
    }

    /// TRUSTED native owner terminal evidence only, never renderer. Call
    /// once after positively proving this exact admitted request was not
    /// attempted, or after its local transport has actually returned and
    /// remote effect is unknown. A timeout/remote cancel does not prove no
    /// effect. This frees local capacity, never removes binding, never
    /// fabricates a reply/result/remote stop/refund or authorizes a retry.
    pub fn record_model_end(
        &self,
        expected_revision: u64,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        user_message: RequestId,
        selection: &ModelSelection,
        reason: ModelEndReason,
    ) -> Result<CommitReceipt, StoreError> {
        selection.validate()?;
        let end = model::End {
            key,
            fence,
            user_message,
            selection_sha256: selection.digest(),
            reason,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ModelEnd(expected_revision, end, tx))?;
        receive(rx)
    }

    pub fn shutdown(mut self) -> Result<(), StoreError> {
        self.sender.take();
        if let Some(w) = self.worker.take() {
            w.join().map_err(|_| StoreError::Unavailable)?;
        }
        Ok(())
    }
}
