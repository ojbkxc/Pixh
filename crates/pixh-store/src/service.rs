//! Native-only authenticated boundary. Renderer adapters must expose only
//! approved local methods, not arbitrary core facts or command construction.
use super::*;
#[cfg(feature = "team-execution-product")]
use pixh_core::Review;
#[cfg(feature = "team-execution-wave-rehearsal")]
mod team_wave;
#[cfg(feature = "team-profile-set-mixed-wave")]
pub use team_wave::{TeamMixedWaveAdmission, TeamMixedWavePollWitness};
#[cfg(feature = "team-execution-wave-rehearsal")]
pub use team_wave::{TeamWaveAdmission, TeamWaveArm, TeamWaveDispatchTicket, TeamWaveEntry};
#[cfg(feature = "team-profile-set-activation")]
mod team_profile_set;
#[cfg(feature = "team-profile-set-activation")]
pub use team_profile_set::{
    ClaimedTeamProfileSet, TeamProfileSetActivation, TeamProfileSetReadWitness,
    TeamProfileSetReadback, TeamProfileSetWorkerClaim,
};
#[cfg(feature = "team-execution-product")]
enum LiveTeamTargets {
    None,
    Single(TeamFencedTarget),
    #[cfg(feature = "team-execution-wave-rehearsal")]
    Wave {
        identity: Arc<()>,
        targets: BTreeMap<RunKey, team_wave::WaveLiveTarget>,
        #[cfg(feature = "team-profile-set-mixed-wave")]
        set_witness: Option<TeamProfileSetReadWitness>,
    },
}
#[cfg(feature = "team-execution-product")]
impl LiveTeamTargets {
    fn is_some(&self) -> bool {
        !matches!(self, Self::None)
    }
}
use serde::Serialize;
use std::sync::Arc;
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
mod project_initial_product_mode;
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
mod project_product_context;
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
mod project_product_review;
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
mod project_product_status;
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use project_product_review::{
    ProjectResultReviewDecision, ProjectResultReviewPreview, ProjectResultReviewReceipt,
    ProjectResultReviewView,
};
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use project_product_status::{
    ProjectProductFinalText, ProjectProductPolicyView, ProjectProductStage, ProjectProductStatus,
};
#[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
mod project_storage_compatible_actor;
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use project_initial_product_mode::ProjectInitialProductModeView;
#[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
mod project_storage_readonly_actor;
#[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
pub use project_storage_compatible_actor::{
    CompatibleV7OpenApproval, CompatibleV7OpenPreview, CompatibleV7OpenView,
};
#[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
pub use project_storage_compatible_actor::{
    NativeV7Startup, NativeV7StartupPreview, NativeV7StartupView,
};
#[cfg(feature = "provider-protocol-journal")]
mod protocol_model_actor;
#[cfg(feature = "provider-protocol-activation")]
mod provider_protocol_actor;
mod selected_model_status;
#[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
pub use project_storage_readonly_actor::ProjectStorageReadback;
#[cfg(feature = "provider-protocol-journal")]
pub use protocol_model_actor::{
    NativeProtocolStartup, ProtocolModelAdmissionPreview, ProtocolModelAdmissionRequest,
    ProtocolModelMigrationPreview, ProtocolModelRecoveryPreview, ProtocolModelSetupState,
    ProtocolModelStorage, ProtocolWorkerAuthorization, ProtocolWorkerClaim,
};
#[cfg(feature = "provider-protocol-activation")]
pub use provider_protocol_actor::{
    ProtocolActorChangePreview, ProtocolActorChangeReceipt, ProtocolActorMigrationPreview,
    ProtocolActorOperation,
};
#[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
mod project_storage_migration;
#[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
pub use project_storage_migration::{
    ProjectStorageMigrationApproval, ProjectStorageMigrationPreview,
    ProjectStorageMigrationReceipt, ProjectStorageMigrationView,
};
#[cfg(feature = "tool-execution-rehearsal")]
mod tool_fixture_actor;
#[cfg(feature = "tool-execution-rehearsal")]
pub use tool_fixture_actor::{SyntheticFixtureDecision, ToolFixtureReadback};
#[cfg(any(
    all(test, feature = "project-initial-arm-rehearsal"),
    all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
    all(target_os = "linux", feature = "project-storage-project-initial")
))]
mod project_initial_actor;
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use project_initial_actor::{
    ActualProjectLocalReadResult, ConsumedProjectDisclosureProductArm,
    ConsumedProjectInitialProductArm, FreshProjectDisclosureProductArm,
    FreshProjectInitialProductArm, FreshProjectLocalReadArm, ProjectContinuationTerminalReceipt,
    ProjectContinuationTerminalStatus, ProjectDisclosureDenied, ProjectDisclosurePreparationTicket,
    ProjectDisclosureProductDecision, ProjectDisclosureProductReview, ProjectDisclosureProductStep,
    ProjectDisclosureProductTicket, ProjectDisclosureReviewView, ProjectInitialProductTicket,
    ProjectLocalProductChallenge, ProjectLocalProductDecision, ProjectLocalProductDecisionOutcome,
    ProjectLocalResultReady,
};
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
mod project_initial_fixture;
#[cfg(all(test, feature = "project-tool-product"))]
mod project_migration;
#[cfg(all(test, feature = "project-tool-product"))]
mod project_ordinary_compat;
#[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
pub use project_initial_actor::{
    ConsumedProjectDisclosureFixture, FreshProjectDisclosureArm, ProjectContinuationFixtureOutcome,
    ProjectContinuationLocalStep, ProjectContinuationTerminal, ProjectDisclosureFixtureChallenge,
    ProjectDisclosureFixtureDecision, ProjectDisclosureFixtureStep, ProjectDisclosureFixtureTicket,
};
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
pub use project_initial_actor::{
    ConsumedProjectInitialArm, FreshProjectInitialArm, ProjectInitialFixtureOutcome,
    ProjectInitialFixtureTicket,
};
#[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
pub use project_initial_actor::{
    ProjectLocalFixtureChallenge, ProjectLocalFixtureDecision, ProjectLocalReadOutcome,
};
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
pub use project_initial_fixture::{
    PrivateProjectFixtureRuntimeLease, PrivateProjectFixtureSetup, PrivateProjectInitialFixture,
};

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
#[cfg(feature = "team-execution-product")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TeamExecutionSetupState {
    pub revision: u64,
    pub team_enabled: bool,
    pub execution_storage: bool,
    pub execution_enabled: bool,
    pub runtime_enabled: bool,
}
#[cfg(feature = "team-execution-product")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TeamMemberProfileRequest {
    pub expected_revision: u64,
    pub scope: pixh_team::Scope,
    pub member: pixh_team::MemberId,
    pub member_revision: u64,
    pub expected_binding_revision: Option<u64>,
    pub provider_catalog_revision: u64,
    pub profile: ProviderVersion,
}
#[cfg(feature = "team-execution-product")]
#[derive(Clone, Eq, PartialEq)]
pub struct TeamMemberProfilePreview {
    pub request: TeamMemberProfileRequest,
    pub member_name: String,
    pub model: String,
    pub destination: String,
    pub transport: ProviderTransport,
}
/// Native session state. Body storage is durable; runtime permission is not.
#[cfg(feature = "provider-profile-metadata")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelRuntimeSetupState {
    pub revision: u64,
    pub body_storage: bool,
    pub runtime_enabled: bool,
}
/// Same-actor, read-only projection of already configured, eligible
/// existing provider versions. No credential, endpoint or authority.
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectReactivationSnapshot {
    pub snapshot: ProviderSnapshot,
    pub eligible: Vec<ProviderVersion>,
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
    #[cfg(feature = "team-execution-product")]
    team_execution_enabled: bool,
    #[cfg(feature = "team-execution-product")]
    live_team_target: LiveTeamTargets,
    #[cfg(feature = "team-profile-set-activation")]
    pending_team_profile_set: Option<Arc<()>>,
    #[cfg(feature = "team-profile-set-activation")]
    active_team_profile_set: Option<Arc<team_profile_set::worker_claim::ClaimFacts>>,
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    live_project_initial_product: Option<project_initial_actor::LiveProductInitial>,
    #[cfg(feature = "team-execution-product")]
    prior_team_recovery: Option<BTreeMap<RunKey, TeamExecutionBinding>>,
    #[cfg(all(test, feature = "project-tool-product"))]
    prior_project_recovery: Option<BTreeMap<RunKey, project_prior::Captured>>,
    #[cfg(any(
        all(test, feature = "project-tool-product"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    ordinary_v7_fixture: bool,
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    live_project_initial_fixture: Option<project_initial_actor::LiveProjectInitialFixture>,
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    live_project_local_fixture: Option<project_initial_actor::LiveProjectLocalFixture>,
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    local_fixture_root: Option<pixh_project::OwnedProjectReadFixture>,
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    live_project_disclosure_fixture: Option<project_initial_actor::LiveProjectDisclosureFixture>,
    #[cfg(feature = "tool-execution-rehearsal")]
    prior_tool_fixtures: BTreeMap<RunKey, tool_fixture::Binding>,
    /// Only admissions reconstructed at ordinary startup with runtime off.
    /// Never capture a run created by this session or repurpose a live worker.
    #[cfg(feature = "provider-profile-metadata")]
    prior_model_recovery: Option<BTreeMap<RunKey, PriorModelBinding>>,
    #[cfg(feature = "provider-protocol-journal")]
    live_protocol_activation: Option<(u64, ProviderVersion)>,
    #[cfg(feature = "provider-protocol-journal")]
    live_protocol_runs: BTreeMap<RunKey, protocol_model_actor::LiveProtocolRun>,
    #[cfg(feature = "provider-protocol-journal")]
    prior_protocol_recovery: BTreeMap<RunKey, ProtocolModelReadback>,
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
        #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
        if mode == OpenMode::ProjectStorageReadonly && (capabilities.runtime || !capabilities.teams)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let store = match mode {
            OpenMode::Ordinary => CatalogStore::open(profile)?,
            #[cfg(feature = "provider-protocol-journal")]
            OpenMode::ProtocolModel => {
                if capabilities.runtime {
                    return Err(StoreError::CapabilitiesDisabled);
                }
                CatalogStore::open_version(profile, mode)?
            }
            OpenMode::Body => CatalogStore::open_mode(profile, true)?,
            OpenMode::Team => CatalogStore::open_version(profile, OpenMode::Team)?,
            #[cfg(any(test, feature = "team-execution-rehearsal"))]
            OpenMode::TeamQueue => return Err(StoreError::InvalidInput),
            #[cfg(feature = "tool-execution-rehearsal")]
            OpenMode::ToolFixture => return Err(StoreError::InvalidInput),
            #[cfg(any(
                all(test, feature = "project-tool-product"),
                all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
                all(target_os = "linux", feature = "project-storage-migration")
            ))]
            OpenMode::ProjectToolProduct => return Err(StoreError::InvalidInput),
            #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
            OpenMode::ProjectStorageReadonly => {
                CatalogStore::open_project_storage_readonly(profile)?
            }
        };
        Self::from_opened_store(store, capabilities, mode)
    }
    fn from_opened_store(
        store: CatalogStore,
        capabilities: HostCapabilities,
        mode: OpenMode,
    ) -> Result<(Self, HostAuthority), StoreError> {
        #[cfg(all(test, feature = "project-tool-product"))]
        {
            let ordinary = mode == OpenMode::Ordinary;
            #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
            let ordinary = ordinary || mode == OpenMode::ProjectStorageReadonly;
            if schema_version(&store.conn)? == PRODUCT_TOOL_VERSION
                && (!ordinary || capabilities.runtime)
            {
                return Err(StoreError::CapabilitiesDisabled);
            }
        }
        #[cfg(feature = "tool-execution-rehearsal")]
        if schema_version(&store.conn)? == TOOL_FIXTURE_VERSION && capabilities.runtime {
            return Err(StoreError::CapabilitiesDisabled);
        }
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
        #[cfg(feature = "tool-execution-rehearsal")]
        let prior_tool_fixtures = {
            let mut captured = BTreeMap::new();
            if mode == OpenMode::Ordinary && !capabilities.runtime {
                for d in store.state.desks.values() {
                    for b in d.tool_fixtures.values() {
                        if d.workspace.get(b.identity.key)?.phase != RunPhase::Closed
                            && captured.insert(b.identity.key, b.clone()).is_some()
                        {
                            return Err(StoreError::CorruptState);
                        }
                    }
                }
            }
            captured
        };
        #[cfg(feature = "team-execution-product")]
        let prior_team_recovery = if mode == OpenMode::Ordinary && !capabilities.runtime {
            let mut captured = BTreeMap::new();
            let version = schema_version(&store.conn)?;
            let is_team_queue = version == TEAM_QUEUE_VERSION;
            #[cfg(all(test, feature = "project-tool-product"))]
            let is_team_queue = is_team_queue || version == PRODUCT_TOOL_VERSION;
            #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
            let is_team_queue =
                is_team_queue || (version == PRODUCT_TOOL_VERSION && store.compatible_v7_team());
            for desk in store.state.desks.values().filter(|_| is_team_queue) {
                for binding in desk.team_runs.bindings() {
                    #[cfg(all(test, feature = "project-tool-product"))]
                    if version == PRODUCT_TOOL_VERSION
                        && desk.project_runs.contains_key(&binding.key.run)
                    {
                        continue;
                    }
                    let run = desk.workspace.get(binding.key)?;
                    if matches!(run.phase, RunPhase::Queued | RunPhase::DispatchUncertain)
                        && (run.result_id.is_some()
                            || (run.phase == RunPhase::Queued) != run.fence.is_none()
                            || captured.insert(binding.key, binding.clone()).is_some())
                    {
                        return Err(StoreError::CorruptState);
                    }
                }
            }
            Some(captured)
        } else {
            None
        };
        #[cfg(all(test, feature = "project-tool-product"))]
        let prior_project_recovery = if mode == OpenMode::Ordinary
            && !capabilities.runtime
            && schema_version(&store.conn)? == PRODUCT_TOOL_VERSION
        {
            Some(project_prior::capture_startup(&store.state)?)
        } else {
            None
        };
        #[cfg(feature = "provider-protocol-journal")]
        let prior_protocol_recovery = if mode == OpenMode::ProtocolModel {
            protocol_model_actor::capture_prior_protocol_runs(&store.state)?
        } else {
            BTreeMap::new()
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
                #[cfg(feature = "team-execution-product")]
                team_execution_enabled: false,
                #[cfg(feature = "team-execution-product")]
                live_team_target: LiveTeamTargets::None,
                #[cfg(feature = "team-profile-set-activation")]
                pending_team_profile_set: None,
                #[cfg(feature = "team-profile-set-activation")]
                active_team_profile_set: None,
                #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
                live_project_initial_product: None,
                #[cfg(feature = "team-execution-product")]
                prior_team_recovery,
                #[cfg(all(test, feature = "project-tool-product"))]
                prior_project_recovery,
                #[cfg(any(
                    all(test, feature = "project-tool-product"),
                    all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
                ))]
                ordinary_v7_fixture: false,
                #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
                live_project_initial_fixture: None,
                #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
                live_project_local_fixture: None,
                #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
                local_fixture_root: None,
                #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
                live_project_disclosure_fixture: None,
                #[cfg(feature = "tool-execution-rehearsal")]
                prior_tool_fixtures,
                #[cfg(feature = "provider-profile-metadata")]
                prior_model_recovery,
                #[cfg(feature = "provider-protocol-journal")]
                live_protocol_activation: None,
                #[cfg(feature = "provider-protocol-journal")]
                live_protocol_runs: BTreeMap::new(),
                #[cfg(feature = "provider-protocol-journal")]
                prior_protocol_recovery,
            },
            auth,
        ))
    }
    #[cfg(feature = "team-execution-wave-rehearsal")]
    fn reject_live_team_wave_mutation(&self) -> Result<(), StoreError> {
        if matches!(&self.live_team_target, LiveTeamTargets::Wave { .. }) {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
        #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
        if self.store.project_storage_readonly.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        if self.store.project_storage_compatible.is_some() {
            #[cfg(not(feature = "project-storage-ordinary-model"))]
            let permitted = false;
            #[cfg(feature = "project-storage-ordinary-model")]
            let permitted = self.store.compatible_v7_model() && self.capabilities.runtime;
            #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
            let permitted = permitted
                || (self.store.compatible_v7_project_initial()
                    && self.capabilities.runtime
                    && self.store.state.project_initial_setup_idle());
            if !permitted {
                return Err(StoreError::CapabilitiesDisabled);
            }
        }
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
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-model"))]
        let compatible_model = self.store.compatible_v7_model();
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        let compatible_model = compatible_model || self.store.compatible_v7_project_initial();
        #[cfg(not(all(target_os = "linux", feature = "project-storage-ordinary-model")))]
        let compatible_model = false;
        let _ = compatible_model;
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        if self.store.compatible_v7_project_initial()
            && (!self.team_enabled
                || !self.team_execution_enabled
                || !self.store.state.project_initial_run_idle())
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        if self.store.project_storage_compatible.is_some()
            && (!compatible_model || self.capabilities.runtime)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(any(
            all(test, feature = "project-tool-product"),
            all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
        ))]
        if schema_version(&self.store.conn)? == PRODUCT_TOOL_VERSION
            && !self.ordinary_v7_fixture
            && !compatible_model
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(feature = "tool-execution-rehearsal")]
        if schema_version(&self.store.conn)? == TOOL_FIXTURE_VERSION {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.store.enable_body_runtime(expected)?;
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-model"))]
        if compatible_model {
            let custody = self
                .store
                .project_storage_compatible
                .as_mut()
                .ok_or(StoreError::CorruptState)?;
            if let Err(error) = custody.grant_provider_sidecars(&self.store.profile) {
                self.store.poisoned = true;
                return Err(error);
            }
        }
        // Never reopen the prior-session reconciliation door after a grant.
        self.prior_model_recovery = None;
        #[cfg(feature = "provider-protocol-journal")]
        self.prior_protocol_recovery.clear();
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
    fn actor_provider_snapshot(
        &mut self,
        auth: &HostAuthority,
    ) -> Result<ProviderSnapshot, StoreError> {
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        if self.store.compatible_v7_project_initial()
            && !self.store.state.project_initial_setup_idle()
        {
            self.model_runtime_authority(auth)?;
            if !self.store.state.project_initial_run_idle()
                || self.live_project_initial_product.is_some()
            {
                return Err(StoreError::CapabilitiesDisabled);
            }
            return ProviderCatalog::read_existing_project_snapshot(&self.store);
        }
        self.actor_provider_profiles(auth)?.snapshot()
    }

    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn project_reactivation_context(
        &self,
        auth: &HostAuthority,
    ) -> Result<(pixh_team::Scope, &Desk, pixh_team::Snapshot), StoreError> {
        if !self.store.compatible_v7_project_initial()
            || self.store.state.project_initial_setup_idle()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.model_runtime_authority(auth)?;
        self.store.available()?;
        if !self.store.state.project_initial_run_idle()
            || self.live_project_initial_product.is_some()
            || self.live_team_target.is_some()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let selected = self.store.state.selected.ok_or(StoreError::InvalidInput)?;
        let desk = self
            .store
            .state
            .desks
            .get(&selected)
            .ok_or(StoreError::CorruptState)?;
        let scope = pixh_team::Scope {
            workspace: selected,
            epoch: desk.workspace.epoch(),
        };
        let team = self.team_read(auth, scope, self.store.state.revision)?;
        Ok((scope, desk, team))
    }

    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn project_has_bound_profile(
        scope: pixh_team::Scope,
        desk: &Desk,
        team: &pixh_team::Snapshot,
        expected: u64,
        version: ProviderVersion,
        model: &str,
    ) -> bool {
        // At least one exact still-configured member owns this prior
        // profile ID/model. No arbitrary existing profile may take
        // over closed project history.
        desk.member_profiles.values().any(|binding| {
            binding.scope == scope
                && binding.profile.id == version.id
                && binding.profile.revision <= version.revision
                && binding.provider_catalog_revision <= expected
                && binding.model == model
                && team.members.iter().any(|member| {
                    member.id == binding.member
                        && member.config_revision == binding.member_revision
                        && member.kind == pixh_team::MemberKind::AgentSeat
                })
        })
    }

    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn project_existing_reactivation_metadata(
        &self,
        auth: &HostAuthority,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ApprovedProviderMetadata, StoreError> {
        let (scope, desk, team) = self.project_reactivation_context(auth)?;
        let metadata = self.actor_enabled_provider_metadata(auth, expected, version)?;
        if !Self::project_has_bound_profile(scope, desk, &team, expected, version, metadata.model())
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(metadata)
    }

    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn read_project_reactivation_snapshot(
        &self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<Option<ProjectReactivationSnapshot>, StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if self.store.state.revision != expected || self.store.head.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        if !self.store.compatible_v7_project_initial()
            || self.store.state.project_initial_setup_idle()
        {
            return Ok(None);
        }
        let (scope, desk, team) = self.project_reactivation_context(auth)?;
        // One verified read-only metadata snapshot, one actor-selected team
        // context. No row-wise DB reopens and no renderer inference.
        let snapshot = ProviderCatalog::read_existing_project_snapshot(&self.store)?;
        let eligible = snapshot
            .profiles
            .iter()
            .filter(|row| {
                row.state == ProfileState::Enabled
                    && row.transport != ProviderTransport::Unavailable
                    && snapshot.revision < MAX_REV
                    && row.version.revision < MAX_REV
                    && Self::project_has_bound_profile(
                        scope,
                        desk,
                        &team,
                        snapshot.revision,
                        row.version,
                        &row.model,
                    )
            })
            .map(|row| row.version)
            .collect();
        Ok(Some(ProjectReactivationSnapshot { snapshot, eligible }))
    }

    #[cfg(feature = "provider-profile-metadata")]
    fn actor_activate_provider_profile(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProviderCommit, StoreError> {
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        if self.store.compatible_v7_project_initial()
            && !self.store.state.project_initial_setup_idle()
        {
            let metadata = self.project_existing_reactivation_metadata(auth, expected, version)?;
            // Existing metadata must still be exact at the activation
            // transaction. No namespace allocation, route or model edit.
            return ProviderCatalog::open_existing_project_metadata(&mut self.store)?
                .record_project_reactivation(expected, version, &metadata);
        }
        self.actor_provider_profiles(auth)?
            .record_activation(expected, version)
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
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        if self.store.compatible_v7_project_initial()
            && !self.store.state.project_initial_run_idle()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        let compatible = self.store.project_storage_compatible.is_some();
        #[cfg(not(all(target_os = "linux", feature = "project-storage-ordinary-compat")))]
        let compatible = false;
        let _ = compatible;
        #[cfg(any(
            all(test, feature = "project-tool-product"),
            all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
        ))]
        if schema_version(&self.store.conn)? == PRODUCT_TOOL_VERSION
            && !self.ordinary_v7_fixture
            && !compatible
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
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
    // Normal v5 behavior is unchanged. Only a separately approved team
    // compatibility lease or the existing disposable fixture admits v7.
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn ordinary_team_storage(&self, version: i64) -> bool {
        // ProjectInitial may read retained ordinary team results and set up
        // the same provider/member catalog. Its distinct record policy and
        // direct admission gate still forbid ordinary team execution.
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        if version == PRODUCT_TOOL_VERSION && self.store.compatible_v7_project_initial() {
            return true;
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
        if version == PRODUCT_TOOL_VERSION && self.store.compatible_v7_team() {
            return true;
        }
        #[cfg(any(
            all(test, feature = "project-tool-product"),
            all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
        ))]
        if version == PRODUCT_TOOL_VERSION && self.ordinary_v7_fixture {
            return true;
        }
        version == TEAM_QUEUE_VERSION
    }
    #[cfg(feature = "team-execution-product")]
    fn team_execution_setup_state(
        &self,
        auth: &HostAuthority,
    ) -> Result<TeamExecutionSetupState, StoreError> {
        self.verify_authority(auth)?;
        let version = schema_version(&self.store.conn)?;
        verify_schema(&self.store.conn, version)?;
        if metadata(&self.store.conn)? != self.store.head
            || self.store.state.revision != self.store.head.revision
            || (self.team_execution_enabled
                && (!self.team_enabled || !self.ordinary_team_storage(version)))
        {
            return Err(StoreError::CorruptState);
        }
        Ok(TeamExecutionSetupState {
            revision: self.store.state.revision,
            team_enabled: self.team_enabled,
            execution_storage: self.ordinary_team_storage(version),
            execution_enabled: self.team_execution_enabled,
            runtime_enabled: self.capabilities.runtime,
        })
    }
    #[cfg(feature = "team-execution-product")]
    fn enable_team_execution(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<TeamExecutionSetupState, StoreError> {
        self.team_authority(auth)?;
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        if self.store.project_storage_compatible.is_some() {
            #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
            let permitted = self.store.compatible_v7_team();
            #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
            let permitted = permitted
                || (self.store.compatible_v7_project_initial()
                    && self.store.state.project_initial_run_idle());
            #[cfg(not(feature = "project-storage-ordinary-team"))]
            let permitted = false;
            if !permitted {
                return Err(StoreError::CapabilitiesDisabled);
            }
        }
        if self.capabilities.runtime || self.team_execution_enabled {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(any(
            all(test, feature = "project-tool-product"),
            all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
            all(target_os = "linux", feature = "project-storage-ordinary-team")
        ))]
        if schema_version(&self.store.conn)? == PRODUCT_TOOL_VERSION
            && self.ordinary_team_storage(PRODUCT_TOOL_VERSION)
        {
            // No downgrade or schema mutation. Reuse the existing exact
            // body-storage no-op transaction, including idle/head CAS.
            self.store.enable_catalog_schema(expected, OpenMode::Body)?;
        } else {
            self.store
                .enable_catalog_schema(expected, OpenMode::TeamQueue)?;
        }
        #[cfg(not(any(
            all(test, feature = "project-tool-product"),
            all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
            all(target_os = "linux", feature = "project-storage-ordinary-team")
        )))]
        self.store
            .enable_catalog_schema(expected, OpenMode::TeamQueue)?;
        let after = self.team_execution_setup_state(auth)?;
        if after.revision != expected || !after.execution_storage {
            return Err(StoreError::OutcomeUnknown);
        }
        self.team_execution_enabled = true;
        Ok(TeamExecutionSetupState {
            execution_enabled: true,
            ..after
        })
    }
    #[cfg(feature = "team-execution-product")]
    fn team_member_profiles(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<Vec<TeamMemberProfileBinding>, StoreError> {
        self.team_authority(auth)?;
        if !self.team_execution_enabled
            || !self.ordinary_team_storage(schema_version(&self.store.conn)?)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        team_member_profile::read(&self.store.state, scope, expected)
    }
    #[cfg(feature = "team-execution-product")]
    fn preview_team_member_profile(
        &self,
        auth: &HostAuthority,
        request: TeamMemberProfileRequest,
    ) -> Result<TeamMemberProfilePreview, StoreError> {
        let TeamMemberProfileRequest {
            scope,
            expected_revision: expected,
            member,
            member_revision,
            expected_binding_revision,
            provider_catalog_revision,
            profile,
        } = request;
        self.team_authority(auth)?;
        if !self.team_execution_enabled
            || !self.capabilities.runtime
            || !self.ordinary_team_storage(schema_version(&self.store.conn)?)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self
            .store
            .state
            .desks
            .values()
            .any(|desk| desk.workspace.list().any(|r| r.phase != RunPhase::Closed))
        {
            return Err(StoreError::Core(CoreError::InvalidPhase));
        }
        let snapshot = self.team_read(auth, scope, expected)?;
        let row = snapshot
            .members
            .iter()
            .find(|m| {
                m.id == member
                    && m.config_revision == member_revision
                    && m.kind == pixh_team::MemberKind::AgentSeat
            })
            .ok_or(StoreError::InvalidInput)?;
        let current = self.team_member_profiles(auth, scope, expected)?;
        if current
            .iter()
            .find(|b| b.member == member)
            .map(|b| b.binding_revision)
            != expected_binding_revision
        {
            return Err(StoreError::RevisionConflict);
        }
        let metadata =
            self.actor_enabled_provider_metadata(auth, provider_catalog_revision, profile)?;
        let transport = metadata.transport_eligibility();
        if transport == ProviderTransport::Unavailable {
            return Err(StoreError::InvalidInput);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        if self.store.compatible_v7_project_initial()
            && !self.store.state.project_initial_setup_idle()
        {
            let candidate = team_member_profile::Write {
                expected_binding_revision,
                binding: TeamMemberProfileBinding {
                    scope,
                    member,
                    member_revision,
                    binding_revision: expected.checked_add(1).ok_or(StoreError::Bound)?,
                    provider_catalog_revision,
                    profile,
                    model: metadata.model().to_owned(),
                },
            };
            if !self.store.state.project_same_profile_rebind(&candidate) {
                return Err(StoreError::CapabilitiesDisabled);
            }
        }
        Ok(TeamMemberProfilePreview {
            request,
            member_name: row.name.clone(),
            model: metadata.model().to_owned(),
            destination: metadata.destination().to_owned(),
            transport,
        })
    }
    #[cfg(feature = "team-execution-product")]
    fn bind_team_member_profile(
        &mut self,
        auth: &HostAuthority,
        approved: TeamMemberProfilePreview,
    ) -> Result<(CommitReceipt, TeamMemberProfileBinding), StoreError> {
        let current = self.preview_team_member_profile(auth, approved.request)?;
        if current != approved {
            return Err(StoreError::RevisionConflict);
        }
        let binding = TeamMemberProfileBinding {
            scope: approved.request.scope,
            member: approved.request.member,
            member_revision: approved.request.member_revision,
            binding_revision: approved
                .request
                .expected_revision
                .checked_add(1)
                .ok_or(StoreError::Bound)?,
            provider_catalog_revision: approved.request.provider_catalog_revision,
            profile: approved.request.profile,
            model: approved.model,
        };
        let write = team_member_profile::Write {
            expected_binding_revision: approved.request.expected_binding_revision,
            binding: binding.clone(),
        };
        let receipt = self.store.execute(
            None,
            approved.request.expected_revision,
            |_| Ok(Record::TeamMemberProfile(write)),
            true,
        )?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || receipt.revision != binding.binding_revision
            || !self
                .team_member_profiles(auth, binding.scope, receipt.revision)?
                .contains(&binding)
        {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok((receipt, binding))
    }
    /// Trusted runtime owner only, after affirmative native consent to the
    /// exact prepared request. No renderer command or remote effect here.
    /// Queue then arm occur in the same actor message, with two separate
    /// durable records. A lost acknowledgement never authorizes execution.
    #[cfg(feature = "team-execution-product")]
    fn admit_team_execution(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        task: TeamTaskExpectation,
        configured: TeamMemberProfileBinding,
        selection: ModelSelection,
        request_sha256: [u8; 32],
    ) -> Result<(CommitReceipt, TeamExecutionReadback), StoreError> {
        self.team_authority(auth)?;
        self.model_runtime_authority(auth)?;
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        if self.store.compatible_v7_project_initial() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !self.team_execution_enabled
            || self.live_team_target.is_some()
            || !self.ordinary_team_storage(schema_version(&self.store.conn)?)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.store.state.desks.values().any(|desk| {
            desk.workspace
                .list()
                .any(|run| run.phase != RunPhase::Closed)
        }) {
            return Err(StoreError::Core(CoreError::InvalidPhase));
        }
        let scope = task.scope;
        if configured.scope != scope
            || configured.member != task.member
            || configured.member_revision != task.member_revision
            || configured.profile.id != selection.profile_id
            || configured.profile.revision != selection.profile_revision
            || configured.model != selection.model
            || !self
                .team_member_profiles(auth, scope, expected)?
                .contains(&configured)
        {
            return Err(StoreError::RequestConflict);
        }
        let metadata = self.actor_enabled_provider_metadata(
            auth,
            configured.provider_catalog_revision,
            configured.profile,
        )?;
        if metadata.model() != selection.model {
            return Err(StoreError::RequestConflict);
        }
        let (queued, binding) =
            self.team_queue_owned(auth, expected, task, selection, request_sha256)?;
        let queued_state = self
            .team_execution_read_owned(auth, scope, queued.revision, binding.task.task)
            .map_err(|_| StoreError::OutcomeUnknown)?
            .ok_or(StoreError::OutcomeUnknown)?;
        if queued_state.binding != binding || queued_state.run.phase != RunPhase::Queued {
            return Err(StoreError::OutcomeUnknown);
        }
        let receipt = self
            .team_arm_owned(
                queued.revision,
                TeamArmRecord {
                    key: binding.key,
                    task: binding.task.task,
                    approval_revision: queued.revision,
                    workspace_revision: queued_state.workspace_revision,
                    selection_sha256: binding.selection_sha256(),
                    request_sha256: binding.request_sha256,
                },
            )
            .map_err(|_| StoreError::OutcomeUnknown)?;
        let Some(Intent::Launch { key, fence }) = receipt.intent else {
            return Err(StoreError::OutcomeUnknown);
        };
        if key != binding.key {
            return Err(StoreError::OutcomeUnknown);
        }
        let target = TeamFencedTarget::from_binding(&binding, fence);
        self.live_team_target = LiveTeamTargets::Single(target);
        let armed = self
            .team_execution_read_owned(auth, scope, receipt.revision, binding.task.task)
            .map_err(|_| StoreError::OutcomeUnknown)?
            .ok_or(StoreError::OutcomeUnknown)?;
        if armed.binding != binding
            || armed.run.phase != RunPhase::DispatchUncertain
            || armed.run.fence != Some(fence)
            || armed.run.cancel_requested
        {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok((receipt, armed))
    }
    /// Exact live local worker target only. No prior-session completion.
    #[cfg(feature = "team-execution-product")]
    fn settle_team_execution(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        settlement: TeamSettlement,
    ) -> Result<CommitReceipt, StoreError> {
        self.team_authority(auth)?;
        self.model_runtime_authority(auth)?;
        if !self.team_execution_enabled
            || !matches!(&self.live_team_target, LiveTeamTargets::Single(target) if *target == settlement.target())
            || matches!(&settlement, TeamSettlement::Review { .. })
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let terminal = !matches!(&settlement, TeamSettlement::Cancel { .. });
        let receipt = self.store.execute(
            None,
            expected,
            |_| Ok(Record::TeamSettlement(settlement)),
            true,
        )?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || expected.checked_add(1) != Some(receipt.revision)
        {
            return Err(StoreError::OutcomeUnknown);
        }
        if terminal {
            self.live_team_target = LiveTeamTargets::None;
        }
        Ok(receipt)
    }

    /// Read retained task state in the selected exact scope, even after cold
    /// restart. No team/runtime admission or provider access is implied.
    #[cfg(feature = "team-execution-product")]
    fn read_team_execution(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
    ) -> Result<Option<TeamExecutionReadback>, StoreError> {
        self.team_execution_read_owned(auth, scope, expected, task)
    }

    /// Trusted explicit result review after actual OS consent; the renderer
    /// never constructs a fence or completion fact.
    #[cfg(feature = "team-execution-product")]
    fn review_team_execution(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        result: pixh_core::ResultId,
        accept: bool,
    ) -> Result<CommitReceipt, StoreError> {
        self.team_authority(auth)?;
        if !self.team_execution_enabled
            || self.live_team_target.is_some()
            || self
                .store
                .state
                .desks
                .values()
                .any(|desk| desk.workspace.list().any(|r| r.phase != RunPhase::Closed))
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let prior = self
            .read_team_execution(auth, scope, expected, task)?
            .ok_or(StoreError::InvalidInput)?;
        if prior.run.phase != RunPhase::Closed
            || prior.run.cancel_requested
            || prior.run.review != Review::Unreviewed
            || prior.run.result_id != Some(result)
            || prior.result.as_ref().map(|r| r.id) != Some(result)
            || prior.termination.is_some()
        {
            return Err(StoreError::Core(CoreError::InvalidPhase));
        }
        let target = TeamFencedTarget::from_binding(
            &prior.binding,
            prior.run.fence.ok_or(StoreError::CorruptState)?,
        );
        let receipt = self.store.execute(
            None,
            expected,
            |_| {
                Ok(Record::TeamSettlement(TeamSettlement::Review {
                    target,
                    result,
                    accept,
                }))
            },
            true,
        )?;
        let verified = self
            .read_team_execution(auth, scope, receipt.revision, task)
            .is_ok_and(|after| {
                after.is_some_and(|after| {
                    after.binding == prior.binding
                        && after.result == prior.result
                        && after.run.phase == RunPhase::Closed
                        && after.run.fence == Some(target.fence)
                        && after.termination.is_none()
                        && !after.run.cancel_requested
                        && if accept {
                            matches!(after.run.review, Review::Accepted(_))
                        } else {
                            matches!(after.run.review, Review::Rejected(_))
                        }
                })
            });
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || expected.checked_add(1) != Some(receipt.revision)
            || !verified
        {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }

    #[cfg(feature = "team-execution-product")]
    fn prior_team_candidates(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<Vec<TeamExecutionReadback>, StoreError> {
        let version = TEAM_QUEUE_VERSION;
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
        let version = if self.store.compatible_v7_team() {
            PRODUCT_TOOL_VERSION
        } else {
            version
        };
        self.prior_team_candidates_at_version(auth, scope, expected, version)
    }
    #[cfg(feature = "team-execution-product")]
    fn prior_team_candidates_at_version(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        version: i64,
    ) -> Result<Vec<TeamExecutionReadback>, StoreError> {
        self.verify_authority(auth)?;
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
        if version == PRODUCT_TOOL_VERSION
            && self.store.compatible_v7_team()
            && (self.team_enabled || self.team_execution_enabled)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(test, feature = "project-tool-product"))]
        if version == PRODUCT_TOOL_VERSION
            && (self.team_enabled
                || self.team_execution_enabled
                || self.ordinary_v7_fixture
                || self.prior_project_recovery.is_none())
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.capabilities.runtime || self.live_team_target.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        // Validate selected scope even when no candidates exist.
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
        if desk.workspace.epoch() != scope.epoch || schema_version(&self.store.conn)? != version {
            return Err(StoreError::InvalidInput);
        }
        let captured = self
            .prior_team_recovery
            .as_ref()
            .ok_or(StoreError::CapabilitiesDisabled)?;
        let mut candidates = Vec::new();
        for binding in captured.values().filter(|b| b.task.scope == scope) {
            let read = self
                .read_prior_team_at_version(auth, scope, expected, binding.task.task, version)?
                .ok_or(StoreError::CorruptState)?;
            if &read.binding != binding
                || !matches!(
                    read.run.phase,
                    RunPhase::Queued | RunPhase::DispatchUncertain
                )
                || read.result.is_some()
                || read.termination.is_some()
            {
                return Err(StoreError::CorruptState);
            }
            candidates.push(read);
        }
        Ok(candidates)
    }

    #[cfg(feature = "team-execution-product")]
    fn read_prior_team_at_version(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        version: i64,
    ) -> Result<Option<TeamExecutionReadback>, StoreError> {
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
        if version == PRODUCT_TOOL_VERSION && self.store.compatible_v7_team() {
            return self.read_team_execution(auth, scope, expected, task);
        }
        #[cfg(all(test, feature = "project-tool-product"))]
        if version == PRODUCT_TOOL_VERSION {
            self.verify_authority(auth)?;
            self.teams()?;
            if schema_version(&self.store.conn)? != version
                || self.store.state.revision != expected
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
            if desk
                .team_runs
                .get(task)
                .is_some_and(|binding| desk.project_runs.contains_key(&binding.key.run))
            {
                return Err(StoreError::CapabilitiesDisabled);
            }
            return desk
                .team_runs
                .read_execution(&desk.workspace, expected, task);
        }
        if version != TEAM_QUEUE_VERSION {
            return Err(StoreError::InvalidInput);
        }
        self.read_team_execution(auth, scope, expected, task)
    }

    /// Prior lease local closure only. A queued task has never been armed;
    /// an armed task closes as RemoteOutcomeUnknown, never NotAttempted.
    #[cfg(feature = "team-execution-product")]
    fn reconcile_prior_team(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        let version = TEAM_QUEUE_VERSION;
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
        let version = if self.store.compatible_v7_team() {
            PRODUCT_TOOL_VERSION
        } else {
            version
        };
        self.reconcile_prior_team_at_version(auth, scope, expected, task, key, version)
    }
    #[cfg(feature = "team-execution-product")]
    fn reconcile_prior_team_at_version(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        key: RunKey,
        version: i64,
    ) -> Result<CommitReceipt, StoreError> {
        let prior = self
            .prior_team_candidates_at_version(auth, scope, expected, version)?
            .into_iter()
            .find(|r| r.binding.key == key && r.binding.task.task == task)
            .ok_or(StoreError::InvalidInput)?;
        let queued = prior.run.phase == RunPhase::Queued;
        let record = if queued {
            Record::TeamQueueCancel {
                workspace_revision: prior.workspace_revision,
                key,
            }
        } else {
            let target = TeamFencedTarget::from_binding(
                &prior.binding,
                prior.run.fence.ok_or(StoreError::CorruptState)?,
            );
            Record::TeamSettlement(TeamSettlement::End {
                target,
                reason: ModelEndReason::RemoteOutcomeUnknown,
            })
        };
        let receipt = self.store.execute(None, expected, |_| Ok(record), true)?;
        let verified = self
            .read_prior_team_at_version(auth, scope, receipt.revision, task, version)
            .is_ok_and(|after| {
                after.is_some_and(|after| {
                    after.binding == prior.binding
                        && after.run.phase == RunPhase::Closed
                        && after.result.is_none()
                        && after.run.result_id.is_none()
                        && if queued {
                            after.run.fence.is_none()
                                && after.termination.is_none()
                                && after.run.closed_by
                                    == Some(pixh_core::ClosedBy::CancelledBeforeDispatch)
                        } else {
                            after.run.fence == prior.run.fence
                                && after.termination == Some(ModelEndReason::RemoteOutcomeUnknown)
                                && after.run.closed_by == Some(pixh_core::ClosedBy::ConfirmedExit)
                        }
                })
            });
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || expected.checked_add(1) != Some(receipt.revision)
            || !verified
            || self
                .prior_team_recovery
                .as_mut()
                .and_then(|rows| rows.remove(&key))
                .is_none()
        {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }

    /// Disposable fixture-only list from the exact ordinary startup cohort.
    /// Neither a live ProjectGrant nor provider/worker authority is created.
    #[cfg(all(test, feature = "project-tool-product"))]
    fn prior_project_candidates(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<Vec<project_prior::Candidate>, StoreError> {
        self.verify_authority(auth)?;
        if self.capabilities.runtime
            || self.team_enabled
            || self.team_execution_enabled
            || self.live_team_target.is_some()
            || schema_version(&self.store.conn)? != PRODUCT_TOOL_VERSION
        {
            return Err(StoreError::CapabilitiesDisabled);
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
        let cohort = self
            .prior_project_recovery
            .as_ref()
            .ok_or(StoreError::CapabilitiesDisabled)?;
        let mut result = Vec::new();
        for (key, prior) in cohort {
            let candidate = prior.candidate(expected);
            if candidate.scope != scope {
                continue;
            }
            if project_prior::capture_current(state, *key)?.as_ref() != Some(prior) {
                return Err(StoreError::CorruptState);
            }
            result.push(candidate);
        }
        Ok(result)
    }

    #[cfg(all(test, feature = "project-tool-product"))]
    fn reconcile_prior_project(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        self.prior_project_candidates(auth, scope, expected)?
            .into_iter()
            .find(|c| c.key == key && c.task == task)
            .ok_or(StoreError::InvalidInput)?;
        let prior = self
            .prior_project_recovery
            .as_ref()
            .and_then(|rows| rows.get(&key))
            .cloned()
            .ok_or(StoreError::CorruptState)?;
        let record = prior.record(&self.store.state)?;
        let receipt =
            self.store
                .execute(None, expected, |_| Ok(Record::ProjectPrior(record)), true)?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || expected.checked_add(1) != Some(receipt.revision)
            || prior.verify_closed(&self.store.state, expected).is_err()
            || self
                .prior_project_recovery
                .as_mut()
                .and_then(|rows| rows.remove(&key))
                .as_ref()
                != Some(&prior)
        {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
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
        self.team_queue_owned(auth, expected, task, selection, request_sha256)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_queue_owned(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        task: TeamTaskExpectation,
        selection: ModelSelection,
        request_sha256: [u8; 32],
    ) -> Result<(CommitReceipt, TeamExecutionBinding), StoreError> {
        if !self.ordinary_team_storage(schema_version(&self.store.conn)?) {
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
            || self.team_queue_read_owned(auth, scope, receipt.revision, binding.task.task)?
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
        self.team_arm_owned(expected, record)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_arm_owned(
        &mut self,
        expected: u64,
        record: TeamArmRecord,
    ) -> Result<CommitReceipt, StoreError> {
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
        self.verify_authority(auth)?;
        self.teams()?;
        if schema_version(&self.store.conn)? != TEAM_QUEUE_VERSION {
            return Err(StoreError::MigrationRequired);
        }
        self.team_queue_read_owned(auth, scope, expected, task)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_queue_read_owned(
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
        if !self.ordinary_team_storage(schema_version(&self.store.conn)?) {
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
        let binding = desk.team_runs.get(task);
        #[cfg(any(
            all(test, feature = "project-tool-product"),
            all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
            all(target_os = "linux", feature = "project-storage-ordinary-team")
        ))]
        if binding.is_some_and(|b| desk.project_runs.contains_key(&b.key.run)) {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(binding.cloned())
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_execution_read_fixture(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
    ) -> Result<Option<team_dispatch::ExecutionReadback>, StoreError> {
        self.verify_authority(auth)?;
        self.teams()?;
        if schema_version(&self.store.conn)? != TEAM_QUEUE_VERSION {
            return Err(StoreError::MigrationRequired);
        }
        self.team_execution_read_owned(auth, scope, expected, task)
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_execution_read_owned(
        &self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
    ) -> Result<Option<team_dispatch::ExecutionReadback>, StoreError> {
        let binding = self.team_queue_read_owned(auth, scope, expected, task)?;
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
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
        #[cfg(feature = "team-execution-wave-rehearsal")]
        self.reject_live_team_wave_mutation()?;
        #[cfg(feature = "provider-protocol-activation")]
        ProviderCatalog::reject_nonlegacy_model_selection(&self.store, &selection)?;
        #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
        if self.store.compatible_v7_project_initial() {
            return Err(StoreError::CapabilitiesDisabled);
        }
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
    fn transcript_window(
        &self,
        auth: &HostAuthority,
        read: TranscriptWindowRead,
    ) -> Result<TranscriptWindow, StoreError> {
        self.verify_authority(auth)?;
        transcript::window(&self.store.state, read)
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
    #[cfg(feature = "team-profile-set-activation")]
    TeamProfileSet(Box<team_profile_set::TeamProfileSetMessage>),
    #[cfg(feature = "provider-protocol-journal")]
    ProtocolJournal(Box<protocol_model_actor::JournalCommand>),
    #[cfg(feature = "provider-protocol-activation")]
    ProtocolProvider(Box<provider_protocol_actor::ProtocolActorCommand>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectProductStatus(RunKey, u64, SyncSender<Result<ProjectProductStatus, StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectProductPolicy(u64,SyncSender<Result<ProjectProductPolicyView,StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectProductFinalText(RunKey, u64, SyncSender<Result<ProjectProductFinalText, StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectProductTaskStatus(pixh_team::Scope,pixh_team::TaskId,u64,SyncSender<Result<Option<ProjectProductStatus>,StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectResultReviewPreview(pixh_team::Scope,pixh_team::TaskId,RunKey,ResultId,u64,SyncSender<Result<ProjectResultReviewPreview,StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectResultReviewCommit(Box<ProjectResultReviewDecision>,SyncSender<Result<ProjectResultReviewReceipt,StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectInitialModeReadback(pixh_team::Scope,u64,SyncSender<Result<ProjectInitialProductModeView,StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectProductContext(pixh_team::Scope, pixh_team::TaskId, u64, SyncSender<Result<TeamRequestContext, StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectInitialProduct(Box<project_initial_actor::ProductInitialMessage>),
    #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
    PreviewProjectStorageMigration(pixh_team::Scope,u64,SyncSender<Result<ProjectStorageMigrationPreview,StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
    CommitProjectStorageMigration(Box<ProjectStorageMigrationApproval>,SyncSender<Result<ProjectStorageMigrationReceipt,StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
    ProjectStorageReadback(pixh_team::Scope,u64,SyncSender<Result<ProjectStorageReadback,StoreError>>),
    #[cfg(feature = "tool-execution-rehearsal")]
    ToolFixtureEnable(
        u64,
        SyntheticFixtureDecision,
        SyncSender<Result<(), StoreError>>,
    ),
    #[cfg(feature = "tool-execution-rehearsal")]
    ToolFixtureRun(
        u64,
        WorkspaceId,
        WorkspaceEpoch,
        Vec<u8>,
        SyntheticFixtureDecision,
        SyncSender<Result<ToolFixtureReadback, StoreError>>,
    ),
    #[cfg(feature = "tool-execution-rehearsal")]
    ToolFixtureRead(
        u64,
        RunKey,
        String,
        SyncSender<Result<ToolFixtureReadback, StoreError>>,
    ),
    #[cfg(feature = "tool-execution-rehearsal")]
    ToolFixtureRecover(
        u64,
        RunKey,
        SyntheticFixtureDecision,
        SyncSender<Result<u64, StoreError>>,
    ),
    #[cfg(all(test, feature = "tool-execution-rehearsal"))]
    ToolFixtureFault(
        u64,
        WorkspaceId,
        WorkspaceEpoch,
        Vec<u8>,
        bool,
        SyncSender<Result<ToolFixtureReadback, StoreError>>,
    ),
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
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    ProjectReactivationSnapshot(u64, SyncSender<Result<Option<ProjectReactivationSnapshot>, StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    CheckProjectExistingReactivation(
        u64,
        ProviderVersion,
        SyncSender<Result<(), StoreError>>,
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
    TranscriptWindowRead(
        TranscriptWindowRead,
        SyncSender<Result<TranscriptWindow, StoreError>>,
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
    SelectedModelReadback(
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
    #[cfg(feature = "team-execution-product")]
    TeamExecutionSetup(SyncSender<Result<TeamExecutionSetupState, StoreError>>),
    #[cfg(feature = "team-execution-product")]
    EnableTeamExecution(u64, SyncSender<Result<TeamExecutionSetupState, StoreError>>),
    #[cfg(feature = "team-execution-product")]
    TeamMemberProfiles(
        pixh_team::Scope,
        u64,
        SyncSender<Result<Vec<TeamMemberProfileBinding>, StoreError>>,
    ),
    #[cfg(feature = "team-execution-product")]
    PreviewTeamMemberProfile(
        TeamMemberProfileRequest,
        SyncSender<Result<TeamMemberProfilePreview, StoreError>>,
    ),
    #[cfg(feature = "team-execution-product")]
    BindTeamMemberProfile(
        TeamMemberProfilePreview,
        SyncSender<Result<(CommitReceipt, TeamMemberProfileBinding), StoreError>>,
    ),
    #[cfg(feature = "team-execution-wave-rehearsal")]
    TeamWaveMutationBlocked(u64, SyncSender<Result<bool, StoreError>>),
    #[cfg(feature = "team-execution-wave-rehearsal")]
    TeamWaveSupported(u64, SyncSender<Result<bool, StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
    NativeV7StartupMode(u64, SyncSender<Result<Option<CompatibleV7OpenKind>, StoreError>>),
    #[cfg(feature = "team-execution-wave-rehearsal")]
    AdmitTeamWave(pixh_team::Scope, u64, Vec<TeamWaveEntry>, SyncSender<Result<TeamWaveAdmission, StoreError>>),
    #[cfg(feature = "team-profile-set-mixed-wave")]
    AdmitMixedTeamWave(TeamProfileSetReadWitness,pixh_team::Scope,u64,Vec<TeamWaveEntry>,SyncSender<Result<TeamMixedWaveAdmission,StoreError>>),
    #[cfg(feature = "team-profile-set-mixed-wave")]
    VerifyMixedWavePoll(TeamProfileSetReadWitness,team_wave::WaveToken,u64,SyncSender<Result<TeamExecutionReadback,StoreError>>),
    #[cfg(all(test,feature = "team-execution-wave-rehearsal"))]
    AdmitTeamWaveTestFailure(pixh_team::Scope, u64, Vec<TeamWaveEntry>, SyncSender<Result<TeamWaveAdmission, StoreError>>),
    #[cfg(feature = "team-execution-wave-rehearsal")]
    SettleTeamWave(u64, team_wave::WaveToken, team_wave::WaveSettlement, SyncSender<Result<CommitReceipt, StoreError>>),
    #[cfg(feature = "team-execution-product")]
    AdmitTeamExecution(
        u64,
        TeamTaskExpectation,
        TeamMemberProfileBinding,
        ModelSelection,
        [u8; 32],
        SyncSender<Result<(CommitReceipt, TeamExecutionReadback), StoreError>>,
    ),
    #[cfg(feature = "team-execution-product")]
    SettleTeamExecution(
        u64,
        TeamSettlement,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),

    #[cfg(feature = "team-execution-product")]
    ReadTeamExecution(
        pixh_team::Scope,
        u64,
        pixh_team::TaskId,
        SyncSender<Result<Option<TeamExecutionReadback>, StoreError>>,
    ),
    #[cfg(feature = "team-execution-product")]
    ReviewTeamExecution(
        pixh_team::Scope,
        u64,
        pixh_team::TaskId,
        pixh_core::ResultId,
        bool,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    #[cfg(feature = "team-execution-product")]
    PriorTeamCandidates(
        pixh_team::Scope,
        u64,
        SyncSender<Result<Vec<TeamExecutionReadback>, StoreError>>,
    ),
    #[cfg(feature = "team-execution-product")]
    ReconcilePriorTeam(
        pixh_team::Scope,
        u64,
        pixh_team::TaskId,
        RunKey,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    #[cfg(all(test, feature = "project-tool-product"))]
    PriorOrdinaryV7Candidates(
        pixh_team::Scope,
        u64,
        SyncSender<Result<Vec<TeamExecutionReadback>, StoreError>>,
    ),
    #[cfg(all(test, feature = "project-tool-product"))]
    ReconcilePriorOrdinaryV7(
        pixh_team::Scope,
        u64,
        pixh_team::TaskId,
        RunKey,
        SyncSender<Result<CommitReceipt, StoreError>>,
    ),
    #[cfg(all(test, feature = "project-tool-product"))]
    AdmitOrdinaryV7Fixture(pixh_team::Scope, u64, SyncSender<Result<(), StoreError>>),
    #[cfg(all(test, feature = "project-tool-product"))]
    ProjectStorageSetupFixture(
        pixh_team::Scope,
        u64,
        SyncSender<Result<project_migration::ProjectStorageSetupState, StoreError>>,
    ),
    #[cfg(all(test, feature = "project-tool-product"))]
    EnableProjectStorageFixture(
        pixh_team::Scope,
        u64,
        SyncSender<Result<project_migration::ProjectStorageSetupState, StoreError>>,
    ),
    #[cfg(any(
        all(test, feature = "project-initial-arm-rehearsal"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    AdmitProjectInitialFixture(
        pixh_team::Scope,
        pixh_team::TaskId,
        u64,
        Box<pixh_provider::registry::project_evidence::VerifiedInitialPreparation>,
        SyncSender<Result<project_initial_actor::FreshProjectInitialArm, StoreError>>,
    ),
    #[cfg(any(
        all(test, feature = "project-initial-arm-rehearsal"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    ConsumeProjectInitialFixture(
        Box<project_initial_actor::FreshProjectInitialArm>,
        SyncSender<Result<project_initial_actor::ConsumedProjectInitialArm, StoreError>>,
    ),
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    FinishProjectInitialFixture(
        Box<project_initial_actor::ProjectInitialFixtureTicket>,
        Box<pixh_provider::registry::project_evidence::VerifiedInitialToolRequest>,
        SyncSender<Result<project_initial_actor::ProjectInitialFixtureOutcome, StoreError>>,
    ),
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    ReadProjectInitialFixtureOutcome(SyncSender<Result<project_initial_actor::ProjectInitialFixtureOutcome,StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    VerifyProjectInitialFixtureOutcome(project_initial_actor::ProjectInitialFixtureOutcome,SyncSender<Result<(),StoreError>>),
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    AbortProjectInitialFixture(
        Box<project_initial_actor::ProjectInitialFixtureTicket>,
        Box<pixh_provider::registry::project_evidence::owned_loopback_fixture::InitialFixtureStopEvidence>,
        SyncSender<Result<project_initial_actor::ProjectInitialFixtureOutcome, StoreError>>,
    ),
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    RequestProjectLocalFixture(
        Box<ProjectInitialFixtureTicket>,
        Box<pixh_provider::registry::project_evidence::VerifiedInitialToolRequest>,
        SyncSender<Result<ProjectLocalFixtureChallenge,StoreError>>,
    ),
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    DecideProjectLocalFixture(
        Box<ProjectLocalFixtureDecision>,
        pixh_provider::transport::Cancellation,
        SyncSender<Result<ProjectInitialFixtureOutcome,StoreError>>,
    ),
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    ContinuationFixture(Box<project_initial_actor::ContinuationFixtureMessage>),
    #[cfg(all(test, feature = "project-tool-product"))]
    PriorProjectCandidates(
        pixh_team::Scope,
        u64,
        SyncSender<Result<Vec<project_prior::Candidate>, StoreError>>,
    ),
    #[cfg(all(test, feature = "project-tool-product"))]
    ReconcilePriorProject(
        pixh_team::Scope,
        u64,
        pixh_team::TaskId,
        RunKey,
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
        Self::open_mode_with_bootstrap(profile, capabilities, mode, false, |_, _| Ok(()))
    }

    fn open_mode_with_bootstrap(
        profile: HostProfile,
        capabilities: HostCapabilities,
        mode: OpenMode,
        join_startup_failure: bool,
        bootstrap: impl FnOnce(&mut HostService, &HostAuthority) -> Result<(), StoreError>
        + Send
        + 'static,
    ) -> Result<Self, StoreError> {
        Self::open_with_opener(
            join_startup_failure,
            move || HostService::open_mode(profile, capabilities, mode),
            bootstrap,
        )
    }
    fn open_with_opener(
        join_startup_failure: bool,
        opener: impl FnOnce() -> Result<(HostService, HostAuthority), StoreError> + Send + 'static,
        bootstrap: impl FnOnce(&mut HostService, &HostAuthority) -> Result<(), StoreError>
        + Send
        + 'static,
    ) -> Result<Self, StoreError> {
        let (sender, receiver) = mpsc::sync_channel(MAILBOX);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("pixh-native-catalog".into())
            .spawn(move || match opener() {
                Ok((mut service, auth)) => {
                    if let Err(error) = bootstrap(&mut service, &auth) {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                    if ready_tx.send(Ok(())).is_err() {
                        return;
                    }
                    while let Ok(msg) = receiver.recv() {
                        match msg {
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectInitialProduct(message) => {
                                service.product_initial_message(&auth, *message)
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectProductTaskStatus(scope, task, expected, reply) => {
                                let _ = reply.send(service.read_project_product_task_status(
                                    &auth, scope, task, expected,
                                ));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectResultReviewPreview(
                                scope,
                                task,
                                key,
                                result,
                                expected,
                                reply,
                            ) => {
                                let _ = reply.send(service.preview_project_result_review(
                                    &auth, scope, task, key, result, expected,
                                ));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectResultReviewCommit(decision, reply) => {
                                let _ = reply
                                    .send(service.commit_project_result_review(&auth, *decision));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectProductFinalText(key, expected, reply) => {
                                let _ = reply.send(
                                    service.read_project_product_final_text(&auth, key, expected),
                                );
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectProductPolicy(expected, reply) => {
                                let _ = reply
                                    .send(service.read_project_product_policy(&auth, expected));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectProductStatus(key, expected, reply) => {
                                let _ = reply.send(
                                    service.read_project_product_status(&auth, key, expected),
                                );
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectProductContext(scope, task, expected, reply) => {
                                let _ = reply
                                    .send(service.read_project_product_context(
                                        &auth, scope, task, expected,
                                    ));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectInitialModeReadback(scope, expected, reply) => {
                                let _ =
                                    reply.send(service.project_initial_product_mode_readback(
                                        &auth, scope, expected,
                                    ));
                            }
                            #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
                            Message::PreviewProjectStorageMigration(scope, expected, reply) => {
                                let _ = reply.send(
                                    service
                                        .preview_project_storage_migration(&auth, scope, expected),
                                );
                            }
                            #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
                            Message::CommitProjectStorageMigration(approval, reply) => {
                                let _ = reply.send(
                                    service.commit_project_storage_migration(&auth, *approval),
                                );
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-readonly-support"
                            ))]
                            Message::ProjectStorageReadback(scope, expected, reply) => {
                                let _ = reply
                                    .send(service.project_storage_readback(&auth, scope, expected));
                            }
                            Message::Snapshot(reply) => {
                                let _ = reply.send(service.snapshot(&auth));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::TeamExecutionSetup(reply) => {
                                let _ = reply.send(service.team_execution_setup_state(&auth));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::EnableTeamExecution(expected, reply) => {
                                let _ = reply.send(service.enable_team_execution(&auth, expected));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::TeamMemberProfiles(scope, expected, reply) => {
                                let _ = reply
                                    .send(service.team_member_profiles(&auth, scope, expected));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::PreviewTeamMemberProfile(request, reply) => {
                                let _ =
                                    reply.send(service.preview_team_member_profile(&auth, request));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::BindTeamMemberProfile(preview, reply) => {
                                let _ =
                                    reply.send(service.bind_team_member_profile(&auth, preview));
                            }
                            #[cfg(feature = "tool-execution-rehearsal")]
                            Message::ToolFixtureEnable(expected, decision, reply) => {
                                let _ = reply
                                    .send(service.enable_tool_fixture(&auth, expected, decision));
                            }
                            #[cfg(feature = "tool-execution-rehearsal")]
                            Message::ToolFixtureRun(expected, w, e, call, decision, reply) => {
                                let _ = reply.send(
                                    service
                                        .run_tool_fixture(&auth, expected, w, e, &call, decision),
                                );
                            }
                            #[cfg(feature = "tool-execution-rehearsal")]
                            Message::ToolFixtureRead(expected, key, id, reply) => {
                                let _ = reply
                                    .send(service.read_tool_fixture(&auth, expected, key, &id));
                            }
                            #[cfg(feature = "tool-execution-rehearsal")]
                            Message::ToolFixtureRecover(expected, key, decision, reply) => {
                                let _ = reply.send(
                                    service.recover_tool_fixture(&auth, expected, key, decision),
                                );
                            }
                            #[cfg(all(test, feature = "tool-execution-rehearsal"))]
                            Message::ToolFixtureFault(expected, w, e, call, after, reply) => {
                                let _ =
                                    reply
                                        .send(service.run_fixture_fault(
                                            &auth, expected, w, e, &call, after,
                                        ));
                            }
                            #[cfg(feature = "team-execution-wave-rehearsal")]
                            Message::TeamWaveMutationBlocked(expected, reply) => {
                                let _ =
                                    reply.send(service.team_wave_mutation_blocked(&auth, expected));
                            }
                            #[cfg(feature = "team-execution-wave-rehearsal")]
                            Message::TeamWaveSupported(expected, reply) => {
                                let _ = reply.send(service.team_wave_supported(&auth, expected));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-ordinary-team"
                            ))]
                            Message::NativeV7StartupMode(expected, reply) => {
                                let _ = reply.send(service.native_v7_startup_mode(&auth, expected));
                            }
                            #[cfg(feature = "team-profile-set-mixed-wave")]
                            Message::VerifyMixedWavePoll(witness, token, expected, reply) => {
                                let _ = reply.send(
                                    service
                                        .verify_mixed_wave_poll(&auth, &witness, token, expected),
                                );
                            }
                            #[cfg(feature = "team-profile-set-mixed-wave")]
                            Message::AdmitMixedTeamWave(
                                witness,
                                scope,
                                expected,
                                entries,
                                reply,
                            ) => {
                                let result = service.admit_mixed_team_wave(
                                    &auth, witness, scope, expected, entries,
                                );
                                let committed = result.is_ok();
                                if reply.send(result).is_err() && committed {
                                    service.store.poisoned = true;
                                }
                            }
                            #[cfg(feature = "team-execution-wave-rehearsal")]
                            Message::AdmitTeamWave(scope, expected, entries, reply) => {
                                let _ = reply
                                    .send(service.admit_team_wave(&auth, scope, expected, entries));
                            }
                            #[cfg(all(test, feature = "team-execution-wave-rehearsal"))]
                            Message::AdmitTeamWaveTestFailure(scope, expected, entries, reply) => {
                                let _ = reply.send(service.admit_team_wave_internal(
                                    &auth,
                                    scope,
                                    expected,
                                    entries,
                                    Some(1),
                                ));
                            }
                            #[cfg(feature = "team-execution-wave-rehearsal")]
                            Message::SettleTeamWave(expected, token, cancel, reply) => {
                                let _ = reply
                                    .send(service.settle_team_wave(&auth, expected, token, cancel));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::AdmitTeamExecution(
                                expected,
                                task,
                                configured,
                                selection,
                                hash,
                                reply,
                            ) => {
                                let _ = reply.send(service.admit_team_execution(
                                    &auth, expected, task, configured, selection, hash,
                                ));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::SettleTeamExecution(expected, settlement, reply) => {
                                let _ = reply.send(
                                    service.settle_team_execution(&auth, expected, settlement),
                                );
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::ReadTeamExecution(scope, expected, task, reply) => {
                                let _ = reply.send(
                                    service.read_team_execution(&auth, scope, expected, task),
                                );
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::ReviewTeamExecution(
                                scope,
                                expected,
                                task,
                                result,
                                accept,
                                reply,
                            ) => {
                                let _ = reply.send(service.review_team_execution(
                                    &auth, scope, expected, task, result, accept,
                                ));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::PriorTeamCandidates(scope, expected, reply) => {
                                let _ = reply
                                    .send(service.prior_team_candidates(&auth, scope, expected));
                            }
                            #[cfg(feature = "team-execution-product")]
                            Message::ReconcilePriorTeam(scope, expected, task, key, reply) => {
                                let _ = reply.send(
                                    service.reconcile_prior_team(&auth, scope, expected, task, key),
                                );
                            }
                            #[cfg(all(test, feature = "project-tool-product"))]
                            Message::PriorOrdinaryV7Candidates(scope, expected, reply) => {
                                let _ = reply.send(service.prior_team_candidates_at_version(
                                    &auth,
                                    scope,
                                    expected,
                                    PRODUCT_TOOL_VERSION,
                                ));
                            }
                            #[cfg(all(test, feature = "project-tool-product"))]
                            Message::ReconcilePriorOrdinaryV7(
                                scope,
                                expected,
                                task,
                                key,
                                reply,
                            ) => {
                                let _ = reply.send(service.reconcile_prior_team_at_version(
                                    &auth,
                                    scope,
                                    expected,
                                    task,
                                    key,
                                    PRODUCT_TOOL_VERSION,
                                ));
                            }
                            #[cfg(all(test, feature = "project-tool-product"))]
                            Message::AdmitOrdinaryV7Fixture(scope, expected, reply) => {
                                let _ = reply.send(
                                    service.admit_ordinary_v7_fixture(&auth, scope, expected),
                                );
                            }
                            #[cfg(all(test, feature = "project-tool-product"))]
                            Message::ProjectStorageSetupFixture(scope, expected, reply) => {
                                let _ = reply.send(
                                    service.project_storage_setup_fixture(&auth, scope, expected),
                                );
                            }
                            #[cfg(all(test, feature = "project-tool-product"))]
                            Message::EnableProjectStorageFixture(scope, expected, reply) => {
                                let _ =
                                    reply
                                        .send(service.enable_project_storage_fixture(
                                            &auth, scope, expected,
                                        ));
                            }
                            #[cfg(any(
                                all(test, feature = "project-initial-arm-rehearsal"),
                                all(
                                    target_os = "linux",
                                    feature = "project-initial-e2e-rehearsal"
                                )
                            ))]
                            Message::AdmitProjectInitialFixture(
                                scope,
                                task,
                                expected,
                                preparation,
                                reply,
                            ) => {
                                let _ = reply.send(service.admit_project_initial_fixture(
                                    &auth,
                                    scope,
                                    task,
                                    expected,
                                    *preparation,
                                ));
                            }
                            #[cfg(any(
                                all(test, feature = "project-initial-arm-rehearsal"),
                                all(
                                    target_os = "linux",
                                    feature = "project-initial-e2e-rehearsal"
                                )
                            ))]
                            Message::ConsumeProjectInitialFixture(arm, reply) => {
                                let _ = reply
                                    .send(service.consume_project_initial_arm_fixture(&auth, *arm));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-initial-e2e-rehearsal"
                            ))]
                            Message::FinishProjectInitialFixture(ticket, evidence, reply) => {
                                let _ = reply.send(
                                    service
                                        .finish_project_initial_fixture(&auth, *ticket, *evidence),
                                );
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-initial-e2e-rehearsal"
                            ))]
                            Message::ReadProjectInitialFixtureOutcome(reply) => {
                                let _ =
                                    reply.send(service.read_project_initial_fixture_outcome(&auth));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-initial-e2e-rehearsal"
                            ))]
                            Message::VerifyProjectInitialFixtureOutcome(outcome, reply) => {
                                let _ =
                                    reply
                                        .send(service.verify_project_initial_fixture_outcome(
                                            &auth, outcome,
                                        ));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-initial-e2e-rehearsal"
                            ))]
                            Message::AbortProjectInitialFixture(ticket, stop, reply) => {
                                let _ = reply.send(
                                    service.abort_project_initial_fixture(&auth, *ticket, *stop),
                                );
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-local-read-e2e-rehearsal"
                            ))]
                            Message::RequestProjectLocalFixture(ticket, evidence, reply) => {
                                let _ = reply.send(
                                    service
                                        .request_project_local_fixture(&auth, *ticket, *evidence),
                                );
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-local-read-e2e-rehearsal"
                            ))]
                            Message::DecideProjectLocalFixture(decision, cancellation, reply) => {
                                let _ = reply.send(service.decide_project_local_fixture(
                                    &auth,
                                    *decision,
                                    cancellation,
                                ));
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-continuation-e2e-rehearsal"
                            ))]
                            Message::ContinuationFixture(message) => {
                                message.handle(&mut service, &auth)
                            }
                            #[cfg(all(test, feature = "project-tool-product"))]
                            Message::PriorProjectCandidates(scope, expected, reply) => {
                                let _ = reply
                                    .send(service.prior_project_candidates(&auth, scope, expected));
                            }
                            #[cfg(all(test, feature = "project-tool-product"))]
                            Message::ReconcilePriorProject(scope, expected, task, key, reply) => {
                                let _ = reply
                                    .send(service.reconcile_prior_project(
                                        &auth, scope, expected, task, key,
                                    ));
                            }
                            #[cfg(any(test, feature = "team-execution-rehearsal"))]
                            Message::EnableTeamQueueFixture(expected, reply) => {
                                let _ =
                                    reply.send(service.enable_team_queue_fixture(&auth, expected));
                            }
                            #[cfg(any(test, feature = "team-execution-rehearsal"))]
                            Message::TeamQueueFixture(expected, task, selection, hash, reply) => {
                                let _ = reply
                                    .send(service.team_queue_fixture(
                                        &auth, expected, task, selection, hash,
                                    ));
                            }
                            #[cfg(any(test, feature = "team-execution-rehearsal"))]
                            Message::TeamArmFixture(expected, record, reply) => {
                                let _ =
                                    reply.send(service.team_arm_fixture(&auth, expected, record));
                            }
                            #[cfg(any(test, feature = "team-execution-rehearsal"))]
                            Message::TeamQueueReadFixture(scope, expected, task, reply) => {
                                let _ = reply.send(
                                    service.team_queue_read_fixture(&auth, scope, expected, task),
                                );
                            }
                            #[cfg(any(test, feature = "team-execution-rehearsal"))]
                            Message::TeamExecutionReadFixture(scope, expected, task, reply) => {
                                let _ = reply.send(
                                    service
                                        .team_execution_read_fixture(&auth, scope, expected, task),
                                );
                            }
                            #[cfg(any(test, feature = "team-execution-rehearsal"))]
                            Message::TeamSettleFixture(expected, settlement, reply) => {
                                let _ = reply
                                    .send(service.team_settle_fixture(&auth, expected, settlement));
                            }
                            #[cfg(any(test, feature = "team-execution-rehearsal"))]
                            Message::TeamQueueCancelFixture(expected, key, reply) => {
                                let _ = reply
                                    .send(service.team_queue_cancel_fixture(&auth, expected, key));
                            }
                            Message::TeamSetup(reply) => {
                                let _ = reply.send(service.team_catalog_setup_state(&auth));
                            }
                            Message::EnableTeamCatalog(expected, reply) => {
                                let _ = reply.send(service.enable_team_catalog(&auth, expected));
                            }
                            #[cfg(feature = "provider-profile-metadata")]
                            Message::RuntimeSetup(reply) => {
                                let _ = reply.send(service.model_runtime_setup_state(&auth));
                            }
                            #[cfg(feature = "provider-profile-metadata")]
                            Message::PriorRecoveryCandidates(scope, expected, reply) => {
                                let _ = reply.send(
                                    service.prior_model_recovery_candidates(&auth, scope, expected),
                                );
                            }
                            #[cfg(feature = "provider-profile-metadata")]
                            Message::ReconcilePriorModel(scope, expected, run, user, reply) => {
                                let _ = reply.send(
                                    service
                                        .reconcile_prior_model(&auth, scope, expected, run, user),
                                );
                            }
                            #[cfg(feature = "provider-profile-metadata")]
                            Message::EnableModelRuntime(expected, reply) => {
                                let _ = reply.send(service.enable_model_runtime(&auth, expected));
                            }
                            #[cfg(feature = "provider-profile-metadata")]
                            Message::ProviderSnapshot(reply) => {
                                let _ = reply.send(service.actor_provider_snapshot(&auth));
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
                                    service
                                        .actor_activate_provider_profile(&auth, expected, version),
                                );
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::ProjectReactivationSnapshot(expected, reply) => {
                                let _ = reply.send(
                                    service.read_project_reactivation_snapshot(&auth, expected),
                                );
                            }
                            #[cfg(all(
                                target_os = "linux",
                                feature = "project-storage-project-initial"
                            ))]
                            Message::CheckProjectExistingReactivation(expected, version, reply) => {
                                let _ = reply.send(
                                    service
                                        .project_existing_reactivation_metadata(
                                            &auth, expected, version,
                                        )
                                        .map(|_| ()),
                                );
                            }
                            #[cfg(feature = "provider-profile-metadata")]
                            Message::ProviderMetadata(expected, version, reply) => {
                                let _ = reply.send(
                                    service
                                        .actor_enabled_provider_metadata(&auth, expected, version),
                                );
                            }
                            Message::Create(rev, id, epoch, title, capacity, reply) => {
                                let _ = reply.send(
                                    service
                                        .create_workspace(&auth, rev, id, epoch, &title, capacity),
                                );
                            }
                            Message::Select(rev, id, reply) => {
                                let _ = reply.send(service.select_workspace(&auth, rev, id));
                            }
                            Message::Queue(id, epoch, rev, reply) => {
                                let _ = reply.send(service.queue_local(&auth, id, epoch, rev));
                            }
                            Message::Cancel(key, rev, reply) => {
                                let _ = reply.send(service.cancel_queued_local(&auth, key, rev));
                            }
                            Message::TranscriptCommit(id, rev, write, reply) => {
                                let _ =
                                    reply.send(service.commit_transcript(&auth, id, rev, write));
                            }
                            Message::TranscriptRead(read, reply) => {
                                let _ = reply.send(service.transcript(&auth, read));
                            }
                            Message::TranscriptWindowRead(read, reply) => {
                                let _ = reply.send(service.transcript_window(&auth, read));
                            }
                            Message::ModelContext(scope, user, rev, reply) => {
                                let _ = reply.send(service.model_context(&auth, scope, user, rev));
                            }
                            Message::ModelReadback(scope, user, rev, reply) => {
                                let _ = reply.send(service.model_readback(&auth, scope, user, rev));
                            }
                            Message::SelectedModelReadback(scope, user, rev, reply) => {
                                let _ = reply
                                    .send(service.selected_model_readback(&auth, scope, user, rev));
                            }
                            #[cfg(feature = "team-profile-set-activation")]
                            Message::TeamProfileSet(command) => {
                                service.handle_team_profile_set_message(&auth, *command);
                            }
                            #[cfg(feature = "provider-protocol-activation")]
                            Message::ProtocolProvider(command) => {
                                (*command).handle(&mut service, &auth)
                            }
                            #[cfg(feature = "provider-protocol-journal")]
                            Message::ProtocolJournal(command) => {
                                (*command).handle(&mut service, &auth)
                            }
                            Message::ModelAdmit(rev, scope, user, selection, reply) => {
                                let _ = reply
                                    .send(service.admit_model(&auth, rev, scope, user, selection));
                            }
                            Message::ModelComplete(rev, completion, reply) => {
                                let _ = reply.send(service.complete_model(&auth, rev, completion));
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
                                let _ = reply.send(service.team_mutate(&auth, scope, rev, action));
                            }
                        }
                    }
                }
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                }
            })?;
        if let Err(error) = receive(ready_rx) {
            if join_startup_failure {
                drop(sender);
                worker.join().map_err(|_| StoreError::Unavailable)?;
            }
            return Err(error);
        }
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
    /// Read-only existing-route eligibility. None means the selected
    /// actor mode is not closed ProjectInitial history. An unavailable
    /// or conflicted actor never fabricates an empty eligibility list.
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    pub fn project_reactivation_snapshot(
        &self,
        expected_global_revision: u64,
    ) -> Result<Option<ProjectReactivationSnapshot>, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectReactivationSnapshot(
            expected_global_revision,
            reply,
        ))?;
        receive(rx)
    }

    /// Native-only read-only preflight. The activation commit independently
    /// repeats all selected-member, profile, revision and idle checks.
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    pub fn check_project_existing_reactivation(
        &self,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<(), StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::CheckProjectExistingReactivation(
            expected, version, tx,
        ))?;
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
    #[cfg(feature = "team-execution-product")]
    pub fn team_execution_setup_state(&self) -> Result<TeamExecutionSetupState, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamExecutionSetup(tx))?;
        receive(rx)
    }
    #[cfg(feature = "team-execution-product")]
    pub fn enable_team_execution(
        &self,
        expected: u64,
    ) -> Result<TeamExecutionSetupState, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::EnableTeamExecution(expected, tx))?;
        receive(rx)
    }
    #[cfg(feature = "team-execution-product")]
    pub fn team_member_profiles(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<Vec<TeamMemberProfileBinding>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamMemberProfiles(scope, expected, tx))?;
        receive(rx)
    }
    #[cfg(feature = "team-execution-product")]
    pub fn preview_team_member_profile(
        &self,
        request: TeamMemberProfileRequest,
    ) -> Result<TeamMemberProfilePreview, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::PreviewTeamMemberProfile(request, tx))?;
        receive(rx)
    }
    #[cfg(feature = "team-execution-product")]
    pub fn bind_team_member_profile(
        &self,
        approved: TeamMemberProfilePreview,
    ) -> Result<(CommitReceipt, TeamMemberProfileBinding), StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::BindTeamMemberProfile(approved, tx))?;
        receive(rx)
    }
    /// Private synthetic fixture schema admission only; no production setup.
    #[cfg(feature = "tool-execution-rehearsal")]
    pub fn enable_tool_fixture(
        &self,
        expected: u64,
        decision: SyntheticFixtureDecision,
    ) -> Result<(), StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ToolFixtureEnable(expected, decision, tx))?;
        receive(rx)
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    pub fn run_tool_fixture(
        &self,
        expected: u64,
        workspace: WorkspaceId,
        epoch: WorkspaceEpoch,
        call: Vec<u8>,
        decision: SyntheticFixtureDecision,
    ) -> Result<ToolFixtureReadback, StoreError> {
        if call.len() > pixh_tool_broker::MAX_CALL_BYTES {
            return Err(StoreError::Bound);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ToolFixtureRun(
            expected, workspace, epoch, call, decision, tx,
        ))?;
        receive(rx)
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    pub fn read_tool_fixture(
        &self,
        expected: u64,
        key: RunKey,
        id: String,
    ) -> Result<ToolFixtureReadback, StoreError> {
        if id.len() > 64 {
            return Err(StoreError::Bound);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ToolFixtureRead(expected, key, id, tx))?;
        receive(rx)
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    pub fn recover_tool_fixture(
        &self,
        expected: u64,
        key: RunKey,
        decision: SyntheticFixtureDecision,
    ) -> Result<u64, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ToolFixtureRecover(expected, key, decision, tx))?;
        receive(rx)
    }
    #[cfg(all(test, feature = "tool-execution-rehearsal"))]
    pub(crate) fn tool_fixture_fault(
        &self,
        expected: u64,
        workspace: WorkspaceId,
        epoch: WorkspaceEpoch,
        call: Vec<u8>,
        after: bool,
    ) -> Result<ToolFixtureReadback, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ToolFixtureFault(
            expected, workspace, epoch, call, after, tx,
        ))?;
        receive(rx)
    }
    /// Native worker only; the exact move-only provider challenge must have
    /// been confirmed before entry. Never register this as renderer IPC.
    #[cfg(feature = "team-execution-product")]
    pub fn admit_team_execution(
        &self,
        expected: u64,
        task: TeamTaskExpectation,
        configured: TeamMemberProfileBinding,
        selection: ModelSelection,
        hash: [u8; 32],
    ) -> Result<(CommitReceipt, TeamExecutionReadback), StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::AdmitTeamExecution(
            expected, task, configured, selection, hash, tx,
        ))?;
        receive(rx)
    }
    /// Matching active owned worker only. No prior-run or generic review.
    #[cfg(feature = "team-execution-product")]
    pub fn settle_team_execution(
        &self,
        expected: u64,
        settlement: TeamSettlement,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::SettleTeamExecution(expected, settlement, tx))?;
        receive(rx)
    }

    #[cfg(feature = "team-execution-product")]
    pub fn read_team_execution(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
    ) -> Result<Option<TeamExecutionReadback>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ReadTeamExecution(scope, expected, task, tx))?;
        receive(rx)
    }
    /// Only trusted native explicitly confirmed review.
    #[cfg(feature = "team-execution-product")]
    pub fn review_team_execution(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        result: pixh_core::ResultId,
        accept: bool,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ReviewTeamExecution(
            scope, expected, task, result, accept, tx,
        ))?;
        receive(rx)
    }
    #[cfg(feature = "team-execution-product")]
    pub fn prior_team_candidates(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<Vec<TeamExecutionReadback>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::PriorTeamCandidates(scope, expected, tx))?;
        receive(rx)
    }
    /// Only trusted native explicitly confirmed prior local closure.
    #[cfg(feature = "team-execution-product")]
    pub fn reconcile_prior_team(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ReconcilePriorTeam(scope, expected, task, key, tx))?;
        receive(rx)
    }
    #[cfg(all(test, feature = "project-tool-product"))]
    pub(super) fn prior_ordinary_v7_candidates_fixture(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<Vec<TeamExecutionReadback>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::PriorOrdinaryV7Candidates(scope, expected, tx))?;
        receive(rx)
    }
    #[cfg(all(test, feature = "project-tool-product"))]
    pub(super) fn reconcile_prior_ordinary_v7_fixture(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ReconcilePriorOrdinaryV7(
            scope, expected, task, key, tx,
        ))?;
        receive(rx)
    }
    #[cfg(all(test, feature = "project-tool-product"))]
    pub(super) fn prior_project_candidates_fixture(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<Vec<project_prior::Candidate>, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::PriorProjectCandidates(scope, expected, tx))?;
        receive(rx)
    }
    #[cfg(all(test, feature = "project-tool-product"))]
    pub(super) fn reconcile_prior_project_fixture(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        task: pixh_team::TaskId,
        key: RunKey,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ReconcilePriorProject(
            scope, expected, task, key, tx,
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
    pub fn read_transcript_window(
        &self,
        read: TranscriptWindowRead,
    ) -> Result<TranscriptWindow, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TranscriptWindowRead(read, tx))?;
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
