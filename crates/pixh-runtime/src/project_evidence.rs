//! Read-only same-CatalogActor verification for the future team project-tool
//! initial arm and Requested records. No mutation, tool access, transport,
//! native capability, or continuation approval. Existing ordinary v5 team
//! requests contain no generated tools and cannot pass exact reconstruction.
use crate::{
    RuntimeError,
    team_rehearsal::{Context, context},
};
use pixh_core::{DispatchFence, RunKey, RunPhase};
use pixh_provider::{
    profile::AuthenticationMode,
    project_tool::InitialProjectRequest,
    registry::{
        ModelId, ProfileId, ProfileSetupTransport, ProfileVersion, ProviderRegistry,
        project_evidence::{
            InitialBinding, InitialToolRequestEvidence, NativeProjectAuthority, PreparedInitial,
            ProjectProviderRequirement, VerifiedInitialPreparation, VerifiedInitialToolRequest,
        },
    },
};
use pixh_store::{
    ApprovedProviderMetadata, CatalogActor, ProfileMode, ProviderTransport, ProviderVersion,
    TeamExecutionBinding,
    team_domain::{Scope, TaskId},
    team_request_context_digest,
};
use serde_json::json;
#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
pub mod initial_fixture;
#[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
#[allow(dead_code)] // private until the actor-settlement and effect bridge is connected
mod product_initial;
#[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
pub use product_initial::NativeProjectCancellation;
#[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
pub(crate) use product_initial::ProductOperationStart;
#[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
pub use product_initial::{
    NativeProjectDisclosurePrompt, NativeProjectDispatchReceipt, NativeProjectInitialDisplay,
    NativeProjectInitialPrompt, NativeProjectLocalPrompt, NativeProjectOperation,
    NativeProjectOutcome, NativeProjectPhase,
};

/// Owned only by the original persisted native worker after its exact
/// activation commit/readback with explicitly selected product transport.
/// This private-constructor comparison object contains no grant or permit.
pub struct ProjectProviderAuthority {
    catalog_revision: u64,
    version: ProviderVersion,
    transport: ProfileSetupTransport,
    provider: NativeProjectAuthority,
}

fn profile_version(version: ProviderVersion) -> Result<ProfileVersion, RuntimeError> {
    Ok(ProfileVersion::new(
        ProfileId::from_raw(version.id)?,
        version.revision,
    )?)
}

fn provider_requirement<'a>(
    metadata: &'a ApprovedProviderMetadata,
    profile: ProfileVersion,
    model: &'a ModelId,
    transport: ProfileSetupTransport,
) -> Result<ProjectProviderRequirement<'a>, RuntimeError> {
    let expected = match transport {
        ProfileSetupTransport::PublicHttps => ProviderTransport::PublicHttps,
        ProfileSetupTransport::LocalLoopbackAnonymous => ProviderTransport::LocalLoopbackAnonymous,
    };
    if metadata.transport_eligibility() != expected || metadata.model() != model.as_str() {
        return Err(RuntimeError::BindingMismatch);
    }
    Ok(ProjectProviderRequirement {
        profile,
        model,
        protocol: metadata.protocol(),
        authentication: match metadata.mode() {
            ProfileMode::Anonymous => AuthenticationMode::Anonymous,
            ProfileMode::BearerRequired => AuthenticationMode::BearerRequired,
        },
        transport,
        canonical_destination: metadata.destination(),
    })
}

impl ProjectProviderAuthority {
    pub(crate) fn bind(
        registry: &ProviderRegistry,
        catalog_revision: u64,
        version: ProviderVersion,
        metadata: &ApprovedProviderMetadata,
        transport: ProfileSetupTransport,
    ) -> Result<Self, RuntimeError> {
        const MAX_REVISION: u64 = 9_007_199_254_740_991;
        if !(1..=MAX_REVISION).contains(&catalog_revision) {
            return Err(RuntimeError::BindingMismatch);
        }
        let profile = profile_version(version)?;
        let model = ModelId::new(metadata.model())?;
        let required = provider_requirement(metadata, profile, &model, transport)?;
        let provider = registry
            .bind_native_project_authority(&required)
            .map_err(|_| RuntimeError::BindingMismatch)?;
        Ok(Self {
            catalog_revision,
            version,
            transport,
            provider,
        })
    }

    pub(crate) fn verify_current(
        &self,
        actor: &CatalogActor,
        registry: &ProviderRegistry,
    ) -> Result<(), RuntimeError> {
        let metadata = actor.enabled_provider_metadata(self.catalog_revision, self.version)?;
        let profile = profile_version(self.version)?;
        let model = ModelId::new(metadata.model())?;
        let required = provider_requirement(&metadata, profile, &model, self.transport)?;
        registry
            .verify_native_project_authority(&self.provider, &required)
            .map_err(|_| RuntimeError::BindingMismatch)
    }
}

/// Verified actual transport evidence tied to the same current durable
/// RunKey/fence and rederived immutable historical request. Move-only,
/// no IPC/deserialization, approval, local permit or actor commit. A separate
/// live native ProjectHost grant check is mandatory; no historical fact or
/// provider matching can establish root-handle custody or IO authority.
pub struct VerifiedTeamInitialRequest {
    key: RunKey,
    fence: DispatchFence,
    task: TaskId,
    evidence: VerifiedInitialToolRequest,
}
impl VerifiedTeamInitialRequest {
    pub fn key(&self) -> RunKey {
        self.key
    }
    pub fn fence(&self) -> DispatchFence {
        self.fence
    }
    pub fn task(&self) -> TaskId {
        self.task
    }
    pub fn evidence(&self) -> &VerifiedInitialToolRequest {
        &self.evidence
    }
    /// Retain this exact evidence for the later single-actor v7 admission;
    /// consuming does not return a provider or local IO permit.
    pub fn into_evidence(self) -> VerifiedInitialToolRequest {
        self.evidence
    }
}

fn rederive_initial(
    binding: &TeamExecutionBinding,
    current: &Context,
) -> Result<InitialProjectRequest, RuntimeError> {
    let digest = team_request_context_digest(&current.task, &current.text);
    if current.task != binding.task
        || current.digest != digest
        || binding.selection.context_sha256 != digest
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let text_request = json!({"model":binding.selection.model,"stream":true,"n":1,
        "messages":[{"role":"user","content":current.text}]});
    let initial = InitialProjectRequest::prepare(text_request, digest)
        .map_err(|_| RuntimeError::BindingMismatch)?;
    if initial.context_sha256() != binding.selection.context_sha256
        || initial.request_sha256() != binding.request_sha256
    {
        return Err(RuntimeError::BindingMismatch);
    }
    Ok(initial)
}

/// Read-only exact run and preparation comparison. This does not attest
/// project mode, a positive arm receipt, the live grant, or a dispatch permit.
/// Future native owner must independently check all those facts and consume
/// a unique actual admitted run; this object cannot call the transport.
pub struct VerifiedTeamInitialPreparation {
    key: RunKey,
    fence: DispatchFence,
    task: TaskId,
    revision: u64,
    preparation: VerifiedInitialPreparation,
}
impl VerifiedTeamInitialPreparation {
    pub fn key(&self) -> RunKey {
        self.key
    }
    pub fn fence(&self) -> DispatchFence {
        self.fence
    }
    pub fn task(&self) -> TaskId {
        self.task
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn preparation(&self) -> &VerifiedInitialPreparation {
        &self.preparation
    }
}

struct CurrentInitial {
    key: RunKey,
    fence: DispatchFence,
    initial: InitialProjectRequest,
    expected: InitialBinding,
    metadata: ApprovedProviderMetadata,
    profile: ProfileVersion,
    model: ModelId,
}

// Shared read-only rederivation for both pre-dispatch comparison and later
// actual transport evidence. No registry or synthetic hash can substitute
// for the existing actor's selected exact run/task/member/provider state.
fn current_initial(
    actor: &CatalogActor,
    authority: &ProjectProviderAuthority,
    scope: Scope,
    task: TaskId,
    expected_revision: u64,
) -> Result<CurrentInitial, RuntimeError> {
    let readback = actor
        .read_team_execution(scope, expected_revision, task)?
        .ok_or(RuntimeError::BindingMismatch)?;
    let binding = readback.binding;
    let run = readback.run;
    if readback.revision != expected_revision
        || binding.task.scope != scope
        || binding.task.task != task
        || run.key != binding.key
        || binding.authorized_revision >= expected_revision
        || run.phase != RunPhase::DispatchUncertain
        || run.cancel_requested
        || run.result_id.is_some()
        || readback.result.is_some()
        || readback.termination.is_some()
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let fence = run.fence.ok_or(RuntimeError::BindingMismatch)?;
    let current = context(actor, scope, task, expected_revision)?;
    let initial = rederive_initial(&binding, &current)?;
    let selection = &binding.selection;
    let configured = actor
        .team_member_profiles(scope, expected_revision)?
        .into_iter()
        .find(|row| row.member == binding.task.member)
        .ok_or(RuntimeError::BindingMismatch)?;
    let durable_profile = ProviderVersion {
        id: selection.profile_id,
        revision: selection.profile_revision,
    };
    if configured.scope != scope
        || configured.member_revision != binding.task.member_revision
        || configured.profile != durable_profile
        || configured.model != selection.model
        || authority.catalog_revision != configured.provider_catalog_revision
        || authority.version != durable_profile
    {
        return Err(RuntimeError::BindingMismatch);
    }
    let metadata =
        actor.enabled_provider_metadata(configured.provider_catalog_revision, durable_profile)?;
    if metadata.model() != selection.model {
        return Err(RuntimeError::BindingMismatch);
    }
    let profile = profile_version(durable_profile)?;
    let model = ModelId::new(&selection.model)?;
    let expected = InitialBinding {
        profile,
        model: model.clone(),
        context_sha256: selection.context_sha256,
        request_sha256: binding.request_sha256,
    };
    Ok(CurrentInitial {
        key: binding.key,
        fence,
        initial,
        expected,
        metadata,
        profile,
        model,
    })
}

/// Native-confirmed preparation comparison only. Even a successful result
/// cannot establish a real v7 project arm while non-test actor admission is
/// absent; later actual owner must check project mode and committed arm.
pub fn verify_team_initial_preparation(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    authority: &ProjectProviderAuthority,
    scope: Scope,
    task: TaskId,
    expected_revision: u64,
    prepared: PreparedInitial,
) -> Result<VerifiedTeamInitialPreparation, RuntimeError> {
    let CurrentInitial {
        key,
        fence,
        initial,
        expected,
        metadata,
        profile,
        model,
    } = current_initial(actor, authority, scope, task, expected_revision)?;
    let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
    let preparation = registry
        .verify_native_project_initial_preparation(
            &authority.provider,
            &required,
            prepared,
            initial,
            expected,
        )
        .map_err(|_| RuntimeError::BindingMismatch)?;
    Ok(VerifiedTeamInitialPreparation {
        key,
        fence,
        task,
        revision: expected_revision,
        preparation,
    })
}

/// The trusted existing worker supplies actual move-only registry evidence.
/// Resolve current selected scope, immutable task/member/dependency context
/// and actual provider generation from the same sole actor; compare exact
/// historical wire bytes AND context SHA through the issuing registry.
/// The future v7 actor must atomically commit Requested before any prompt
/// or local read. This feature has no reachable production evidence issuer.
pub fn verify_team_initial_tool_request(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    authority: &ProjectProviderAuthority,
    scope: Scope,
    task: TaskId,
    expected_revision: u64,
    evidence: InitialToolRequestEvidence,
) -> Result<VerifiedTeamInitialRequest, RuntimeError> {
    let CurrentInitial {
        key,
        fence,
        initial,
        expected,
        metadata,
        profile,
        model,
    } = current_initial(actor, authority, scope, task, expected_revision)?;
    let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
    let evidence = registry
        .verify_native_project_authorized_evidence(
            &authority.provider,
            &required,
            evidence,
            initial,
            expected,
        )
        .map_err(|_| RuntimeError::BindingMismatch)?;
    Ok(VerifiedTeamInitialRequest {
        key,
        fence,
        task,
        evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{RunId, WorkspaceEpoch, WorkspaceId};
    use pixh_store::{ModelSelection, TeamTaskExpectation, team_domain::MemberId};

    fn fixture() -> (TeamExecutionBinding, Context) {
        let scope = Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(2).unwrap(),
        };
        let task = TeamTaskExpectation {
            scope,
            task: TaskId::new(3).unwrap(),
            task_revision: 4,
            assignment_revision: 5,
            dependency_revision: 6,
            member: MemberId::new(7).unwrap(),
            member_revision: 8,
        };
        let text="{\"taskTitle\":\"fixed synthetic task\",\"taskDescription\":\"No IO\",\"memberRole\":\"Reviewer\",\"dependencies\":[]}".to_owned();
        let digest = team_request_context_digest(&task, &text);
        let initial = InitialProjectRequest::prepare(
            json!({"model":"fixture","stream":true,"n":1,
            "messages":[{"role":"user","content":text}]}),
            digest,
        )
        .unwrap();
        let binding = TeamExecutionBinding {
            task: task.clone(),
            key: RunKey {
                workspace: scope.workspace,
                epoch: scope.epoch,
                run: RunId::new(9).unwrap(),
            },
            authorized_revision: 10,
            selection: ModelSelection {
                profile_id: 1,
                profile_revision: 2,
                model: "fixture".into(),
                context_sha256: digest,
            },
            request_sha256: initial.request_sha256(),
        };
        (binding, Context { task, text, digest })
    }

    #[test]
    fn derives_exact_task_context_and_tool_request_not_text_or_forged_hash() {
        let (binding, current) = fixture();
        let initial = rederive_initial(&binding, &current).unwrap();
        assert_eq!(initial.request_sha256(), binding.request_sha256);
        assert_eq!(initial.context_sha256(), binding.selection.context_sha256);
        let mut forged = binding.clone();
        forged.selection.context_sha256 = [3; 32];
        assert!(rederive_initial(&forged, &current).is_err());
        let mut forged = binding.clone();
        // Existing ordinary product uses text only; no new tool evidence
        // may be attached to that older request hash.
        forged.request_sha256 = [4; 32];
        assert!(rederive_initial(&forged, &current).is_err());
        let mut changed = current;
        changed.task.member_revision += 1;
        changed.digest = team_request_context_digest(&changed.task, &changed.text);
        assert!(rederive_initial(&binding, &changed).is_err());
    }

    #[test]
    fn same_initial_wire_bytes_do_not_authorize_different_historical_context() {
        let (binding, current) = fixture();
        let original = rederive_initial(&binding, &current).unwrap();
        let changed = InitialProjectRequest::prepare(
            json!({"model":"fixture","stream":true,"n":1,
            "messages":[{"role":"user","content":current.text}]}),
            [7; 32],
        )
        .unwrap();
        assert_eq!(changed.request_sha256(), original.request_sha256());
        assert_ne!(changed.context_sha256(), original.context_sha256());
        let mut forged = binding;
        forged.selection.context_sha256 = changed.context_sha256();
        // Caller cannot simply assert a changed context hash beside the same
        // bytes: recomputation on actual task/member/description refuses.
        let context = Context {
            digest: changed.context_sha256(),
            ..current
        };
        assert!(rederive_initial(&forged, &context).is_err());
    }
}
