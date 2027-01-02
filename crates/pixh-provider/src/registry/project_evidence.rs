//! Feature-only native project-model evidence boundary. Actual anonymous
//! loopback body driver is compiled privately, but only fixtures can reach
//! it until the same-actor v7 arm receipt and owner permit are connected.
//! No reachable production dispatch or continuation approval method.
use super::{CredentialStatus, Entry, ModelId, ProfileVersion, ProviderRegistry, RegistryError};
use crate::project_tool::{
    ContinuationPreparation, Error as PreparationError, InitialProjectRequest, ParsedCall,
};
use std::sync::Arc;
#[cfg(all(feature = "project-continuation-e2e-rehearsal", target_os = "linux"))]
pub mod owned_continuation_fixture;
#[cfg(all(feature = "project-initial-e2e-rehearsal", target_os = "linux"))]
pub mod owned_loopback_fixture;
#[cfg(feature = "project-product-wire-preparation")]
pub mod product_wire;
#[cfg(feature = "persisted-activation")]
use {
    super::{ProfileSetupTransport, protocol::Protocol},
    crate::{profile::AuthenticationMode, transport::Endpoint},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Registry(RegistryError),
    Preparation(PreparationError),
    BindingMismatch,
    #[cfg(any(test, feature = "persisted-activation"))]
    Transport(crate::transport::Failure),
}
impl From<RegistryError> for Error {
    fn from(value: RegistryError) -> Self {
        Self::Registry(value)
    }
}
impl From<PreparationError> for Error {
    fn from(value: PreparationError) -> Self {
        Self::Preparation(value)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

/// Actual durable owner must derive these identities from its selected
/// run/profile/model/context. This is comparison data, not a token.
#[derive(Clone, Eq, PartialEq)]
pub struct InitialBinding {
    pub profile: ProfileVersion,
    pub model: ModelId,
    pub context_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
}

/// Exact durable provider comparison data from the native actor. This is
/// not approval or execution authority and is never renderer input.
#[cfg(feature = "persisted-activation")]
pub struct ProjectProviderRequirement<'a> {
    pub profile: ProfileVersion,
    pub model: &'a ModelId,
    pub protocol: Protocol,
    pub authentication: AuthenticationMode,
    pub transport: ProfileSetupTransport,
    pub canonical_destination: &'a str,
}

/// Opaque non-clone comparison binding held by the single persisted worker.
/// No key, destination getter, Debug/Serialize, native approval, or POST.
#[cfg(feature = "persisted-activation")]
pub struct NativeProjectAuthority {
    incarnation: Arc<()>,
    profile: ProfileVersion,
    model: ModelId,
    protocol: Protocol,
    authentication: AuthenticationMode,
    transport: ProfileSetupTransport,
    destination: String,
}

/// Move-only initial preparation after affirmative native host consent.
/// No reachable production transport consumes it until the v7 owner exists.
pub struct PreparedInitial {
    incarnation: Arc<()>,
    #[cfg(feature = "persisted-activation")]
    request_identity: Arc<()>,
    profile: ProfileVersion,
    model: ModelId,
    request: InitialProjectRequest,
}
impl PreparedInitial {
    pub fn binding(&self) -> InitialBinding {
        InitialBinding {
            profile: self.profile,
            model: self.model.clone(),
            context_sha256: self.request.context_sha256(),
            request_sha256: self.request.request_sha256(),
        }
    }
}

/// Opaque comparison witness for one exact native-confirmed preparation.
/// No caller construction, clone, dispatch or admission authority.
#[cfg(feature = "persisted-activation")]
pub struct InitialPreparationWitness {
    incarnation: Arc<()>,
    request_identity: Arc<()>,
    binding: InitialBinding,
}

/// Move-only preparation checked against the exact live provider authority
/// and rederived historical bytes. Comparison data only, never a durable
/// admission, native grant, or dispatch permit.
#[cfg(feature = "persisted-activation")]
pub struct VerifiedInitialPreparation {
    prepared: PreparedInitial,
    historical: InitialProjectRequest,
    expected: InitialBinding,
    protocol: Protocol,
    authentication: AuthenticationMode,
    transport: ProfileSetupTransport,
    canonical_destination: String,
    #[cfg(feature = "project-product-wire-preparation")]
    wire: crate::transport::PreparedRequestBody,
}
#[cfg(feature = "persisted-activation")]
impl VerifiedInitialPreparation {
    pub fn binding(&self) -> &InitialBinding {
        &self.expected
    }
    pub fn witness(&self) -> InitialPreparationWitness {
        InitialPreparationWitness {
            incarnation: Arc::clone(&self.prepared.incarnation),
            request_identity: Arc::clone(&self.prepared.request_identity),
            binding: self.expected.clone(),
        }
    }

    /// The sole actor may independently compare the exact durable provider
    /// metadata and reconstructed task bytes with this held preparation.
    /// No secret accessor and no dispatch or live registry authority: the
    /// worker must still recheck its actual registry incarnation at send.
    pub fn verify_actor_requirement(
        &self,
        required: &ProjectProviderRequirement<'_>,
        historical: &InitialProjectRequest,
    ) -> Result<(), Error> {
        if self.expected.profile != required.profile
            || &self.expected.model != required.model
            || self.protocol != required.protocol
            || self.authentication != required.authentication
            || self.transport != required.transport
            || self.canonical_destination != required.canonical_destination
        {
            return Err(Error::BindingMismatch);
        }
        verify_historical_initial(&self.prepared, historical, &self.expected)
    }
}

/// The private executor has NO production constructor or public transport
/// method. Tests construct this only after the real registry comparison;
/// it is not an actor commit receipt. Future runtime integration must
/// introduce a real one-time admitted owner proof, not export this seal.
#[cfg(feature = "persisted-activation")]
#[allow(dead_code)] // compiled private boundary; fixture-only issuer until durable v7 arm integration
struct PrivateInitialLoopbackDispatch {
    verified: VerifiedInitialPreparation,
}

/// Opaque move-only prompt; never deserialize or IPC-expose as approval.
pub struct InitialConsentChallenge {
    prepared: PreparedInitial,
}
pub struct InitialConsentView<'a> {
    destination: &'a reqwest::Url,
    prepared: &'a PreparedInitial,
    credential_status: CredentialStatus,
}
impl InitialConsentView<'_> {
    pub fn scheme(&self) -> &str {
        self.destination.scheme()
    }
    pub fn host(&self) -> &str {
        self.destination.host_str().expect("validated endpoint")
    }
    pub fn port(&self) -> u16 {
        self.destination
            .port_or_known_default()
            .expect("validated scheme")
    }
    pub fn path(&self) -> &str {
        self.destination.path()
    }
    pub fn profile(&self) -> ProfileVersion {
        self.prepared.profile
    }
    pub fn model(&self) -> &ModelId {
        &self.prepared.model
    }
    pub fn credential_status(&self) -> CredentialStatus {
        self.credential_status
    }
    pub fn context_sha256(&self) -> [u8; 32] {
        self.prepared.request.context_sha256()
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.prepared.request.request_sha256()
    }
    pub fn message_count(&self) -> usize {
        self.prepared.request.message_count()
    }
    pub fn content_bytes(&self) -> usize {
        self.prepared.request.content_bytes()
    }
    pub fn allowed_tool_names(&self) -> [&'static str; 2] {
        use crate::project_tool::Tool;
        [Tool::ListDirectory.name(), Tool::ReadText.name()]
    }
}

/// Only a validated actual transport completion can construct this value.
/// No public constructor, Clone, Debug or Serialize. The test-only producer
/// uses a fixed anonymous literal-loopback endpoint; no product effect.
pub struct InitialToolRequestEvidence {
    prepared: PreparedInitial,
    call: ParsedCall,
}
impl InitialToolRequestEvidence {
    pub fn belongs_to(&self, registry: &ProviderRegistry) -> bool {
        Arc::ptr_eq(&self.prepared.incarnation, &registry.incarnation)
    }
    pub fn binding(&self) -> InitialBinding {
        self.prepared.binding()
    }
    pub fn call(&self) -> &ParsedCall {
        &self.call
    }
}

/// Move-only exact rederived evidence, not a local read permit or durable
/// admission receipt. The future actor must commit the Requested event,
/// then collect separate native local-read consent.
pub struct VerifiedInitialToolRequest {
    evidence: InitialToolRequestEvidence,
    historical: InitialProjectRequest,
}
impl VerifiedInitialToolRequest {
    pub fn binding(&self) -> InitialBinding {
        self.evidence.binding()
    }
    pub fn call(&self) -> &ParsedCall {
        self.evidence.call()
    }
    /// Compare actual transport evidence with the exact single preparation
    /// retained by the actor, not just equal context/model/request hashes.
    #[cfg(feature = "persisted-activation")]
    pub fn matches_preparation_witness(&self, witness: &InitialPreparationWitness) -> bool {
        Arc::ptr_eq(&self.evidence.prepared.incarnation, &witness.incarnation)
            && Arc::ptr_eq(
                &self.evidence.prepared.request_identity,
                &witness.request_identity,
            )
            && self.binding() == witness.binding
    }

    /// Read-only comparison for future actor verified durable continuation
    /// records. Rebuild exact request/context from retained historical
    /// message bytes and original provider call, and compare both new
    /// digests. No native consent/approval token or transport method is
    /// returned. Caller-supplied result bytes are NOT proof of actual IO;
    /// the v7 local-result owner must separately authenticate them.
    /// Pure continuation comparison from the retained actual initial
    /// evidence and caller-supplied canonical local result bytes. The actor
    /// must independently authenticate the local result; this is not an
    /// approval, admission or dispatch authority.
    pub fn derive_continuation_comparison(
        &self,
        body: &[u8],
        expected_output_sha256: [u8; 32],
    ) -> Result<ContinuationPreparation, Error> {
        let prepared = ContinuationPreparation::prepare(
            &self.historical,
            self.call(),
            body,
            expected_output_sha256,
        )?;
        if prepared.initial_request_sha256() != self.binding().request_sha256
            || prepared.call_sha256() != self.call().request_sha256()
            || prepared.output_sha256() != expected_output_sha256
        {
            return Err(Error::BindingMismatch);
        }
        Ok(prepared)
    }

    pub fn verify_rederived_continuation(
        &self,
        body: &[u8],
        expected_output_sha256: [u8; 32],
        expected_context_sha256: [u8; 32],
        expected_request_sha256: [u8; 32],
    ) -> Result<ContinuationPreparation, Error> {
        let prepared = self.derive_continuation_comparison(body, expected_output_sha256)?;
        if prepared.context_sha256() != expected_context_sha256
            || prepared.request_sha256() != expected_request_sha256
        {
            return Err(Error::BindingMismatch);
        }
        Ok(prepared)
    }
}

fn verify_historical_initial(
    prepared: &PreparedInitial,
    historical: &InitialProjectRequest,
    expected: &InitialBinding,
) -> Result<(), Error> {
    if &prepared.binding() != expected
        || historical.context_sha256() != expected.context_sha256
        || historical.request_sha256() != expected.request_sha256
        || historical.request() != prepared.request.request()
        || historical.message_count() != prepared.request.message_count()
        || historical.content_bytes() != prepared.request.content_bytes()
    {
        return Err(Error::BindingMismatch);
    }
    Ok(())
}

impl ProviderRegistry {
    #[cfg(feature = "persisted-activation")]
    fn checked_native_project_provider(
        &self,
        required: &ProjectProviderRequirement<'_>,
    ) -> Result<(), Error> {
        if !self.configuration_locked
            || self.entries.len() != 1
            || required.protocol != Protocol::OpenAiChatCompletions
        {
            return Err(Error::BindingMismatch);
        }
        let entry = self
            .entries
            .get(&required.profile.id())
            .ok_or(RegistryError::MissingProfile)?;
        if entry.version != required.profile {
            return Err(RegistryError::StaleRevision.into());
        }
        if &entry.model != required.model {
            return Err(RegistryError::ModelMismatch.into());
        }
        // Use actual immutable profile mode and status, never inspect key bytes.
        let status = match required.authentication {
            AuthenticationMode::Anonymous => CredentialStatus::Anonymous,
            AuthenticationMode::BearerRequired => CredentialStatus::Ready,
        };
        if entry.profile.authentication_mode() != required.authentication
            || entry.profile.credential_status() != status
        {
            return Err(Error::BindingMismatch);
        }
        let endpoint = match required.transport {
            ProfileSetupTransport::PublicHttps => Endpoint::https(required.canonical_destination),
            ProfileSetupTransport::LocalLoopbackAnonymous => {
                if required.authentication != AuthenticationMode::Anonymous {
                    return Err(Error::BindingMismatch);
                }
                Endpoint::local_model_http(required.canonical_destination)
            }
        }
        .map_err(|_| Error::BindingMismatch)?;
        if endpoint.canonical_url().as_str() != required.canonical_destination
            || entry.profile.endpoint().canonical_url().as_str() != required.canonical_destination
        {
            return Err(Error::BindingMismatch);
        }
        Ok(())
    }

    /// Only a trusted persisted activation owner may retain this comparison
    /// object after exact actor acknowledgement. It cannot admit or send.
    #[cfg(feature = "persisted-activation")]
    pub fn bind_native_project_authority(
        &self,
        required: &ProjectProviderRequirement<'_>,
    ) -> Result<NativeProjectAuthority, Error> {
        self.checked_native_project_provider(required)?;
        Ok(NativeProjectAuthority {
            incarnation: Arc::clone(&self.incarnation),
            profile: required.profile,
            model: required.model.clone(),
            protocol: required.protocol,
            authentication: required.authentication,
            transport: required.transport,
            destination: required.canonical_destination.to_owned(),
        })
    }

    #[cfg(feature = "persisted-activation")]
    pub fn verify_native_project_authority(
        &self,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
    ) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.incarnation, &authority.incarnation) {
            return Err(RegistryError::WrongRegistry.into());
        }
        if authority.profile != required.profile
            || &authority.model != required.model
            || authority.protocol != required.protocol
            || authority.authentication != required.authentication
            || authority.transport != required.transport
            || authority.destination != required.canonical_destination
        {
            return Err(Error::BindingMismatch);
        }
        self.checked_native_project_provider(required)
    }

    /// Read-only preflight of the actual move-only prepared request. Requires
    /// fresh actor metadata supplied by the same native persisted worker.
    #[cfg(feature = "persisted-activation")]
    pub fn verify_native_project_prepared(
        &self,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        prepared: &PreparedInitial,
        historical: &InitialProjectRequest,
        expected: &InitialBinding,
    ) -> Result<(), Error> {
        self.verify_native_project_authority(authority, required)?;
        self.checked_project_initial(prepared)?;
        if prepared.profile != required.profile || &prepared.model != required.model {
            return Err(Error::BindingMismatch);
        }
        verify_historical_initial(prepared, historical, expected)
    }

    /// Consume native-confirmed preparation into an exact comparison object.
    /// A caller cannot use it to execute; the durable arm is a distinct
    /// future owner boundary.
    #[cfg(feature = "persisted-activation")]
    pub fn verify_native_project_initial_preparation(
        &self,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        prepared: PreparedInitial,
        historical: InitialProjectRequest,
        expected: InitialBinding,
    ) -> Result<VerifiedInitialPreparation, Error> {
        self.verify_native_project_prepared(
            authority,
            required,
            &prepared,
            &historical,
            &expected,
        )?;
        #[cfg(feature = "project-product-wire-preparation")]
        let wire = {
            let wire =
                crate::transport::PreparedRequestBody::from_request(prepared.request.request())
                    .map_err(Error::Transport)?;
            if wire.sha256() != expected.request_sha256 {
                return Err(Error::BindingMismatch);
            }
            wire
        };
        Ok(VerifiedInitialPreparation {
            prepared,
            historical,
            expected,
            protocol: required.protocol,
            authentication: required.authentication,
            transport: required.transport,
            canonical_destination: required.canonical_destination.to_owned(),
            #[cfg(feature = "project-product-wire-preparation")]
            wire,
        })
    }

    /// Recheck the returned actor-owned comparison against the same live
    /// registry and exact historical request. Not permission to dispatch.
    #[cfg(feature = "persisted-activation")]
    pub fn verify_native_project_initial_comparison(
        &self,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        verified: &VerifiedInitialPreparation,
    ) -> Result<(), Error> {
        verified.verify_actor_requirement(required, &verified.historical)?;
        #[cfg(feature = "project-product-wire-preparation")]
        if verified.wire.sha256() != verified.expected.request_sha256 {
            return Err(Error::BindingMismatch);
        }
        self.verify_native_project_prepared(
            authority,
            required,
            &verified.prepared,
            &verified.historical,
            &verified.expected,
        )
    }

    /// Provider/team evidence comparison only; still no actual local grant,
    /// native IO/disclosure approval, dispatch, or durable receipt.
    #[cfg(feature = "persisted-activation")]
    pub fn verify_native_project_authorized_evidence(
        &self,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        evidence: InitialToolRequestEvidence,
        historical: InitialProjectRequest,
        expected: InitialBinding,
    ) -> Result<VerifiedInitialToolRequest, Error> {
        self.verify_native_project_prepared(
            authority,
            required,
            &evidence.prepared,
            &historical,
            &expected,
        )?;
        Ok(VerifiedInitialToolRequest {
            evidence,
            historical,
        })
    }

    fn checked_project_initial(&self, prepared: &PreparedInitial) -> Result<&Entry, Error> {
        if !Arc::ptr_eq(&self.incarnation, &prepared.incarnation) {
            return Err(RegistryError::WrongRegistry.into());
        }
        let entry = self
            .entries
            .get(&prepared.profile.id())
            .ok_or(RegistryError::MissingProfile)?;
        if entry.version != prepared.profile {
            return Err(RegistryError::StaleRevision.into());
        }
        if entry.model != prepared.model
            || prepared
                .request
                .request()
                .get("model")
                .and_then(serde_json::Value::as_str)
                != Some(prepared.model.as_str())
        {
            return Err(RegistryError::ModelMismatch.into());
        }
        if entry.profile.credential_status() == CredentialStatus::Missing {
            return Err(
                RegistryError::Credential(crate::profile::CredentialError::MissingBearer).into(),
            );
        }
        Ok(entry)
    }

    /// Preparation is entirely local: exact fixed tools, original approved
    /// text context, zero project bytes, no network. The native owner must
    /// derive the initial request from authoritative durable task context.
    pub fn initial_project_tool_challenge(
        &self,
        profile: ProfileVersion,
        model: ModelId,
        request: InitialProjectRequest,
    ) -> Result<InitialConsentChallenge, Error> {
        let challenge = InitialConsentChallenge {
            prepared: PreparedInitial {
                incarnation: Arc::clone(&self.incarnation),
                #[cfg(feature = "persisted-activation")]
                request_identity: Arc::new(()),
                profile,
                model,
                request,
            },
        };
        self.initial_project_tool_view(&challenge)?;
        Ok(challenge)
    }
    pub fn initial_project_tool_view<'a>(
        &'a self,
        challenge: &'a InitialConsentChallenge,
    ) -> Result<InitialConsentView<'a>, Error> {
        let prepared = &challenge.prepared;
        let entry = self.checked_project_initial(prepared)?;
        Ok(InitialConsentView {
            destination: entry.profile.endpoint().canonical_url(),
            prepared,
            credential_status: entry.profile.credential_status(),
        })
    }
    /// Trusted native use ONLY following affirmative actual OS consent to
    /// this exact view. No boolean approval and no production dispatch.
    pub fn confirm_initial_project_tool_by_host(
        &self,
        challenge: InitialConsentChallenge,
    ) -> Result<PreparedInitial, Error> {
        self.initial_project_tool_view(&challenge)?;
        Ok(challenge.prepared)
    }

    /// Compare the actual transport-owned move-only evidence with both the
    /// authoritative owner binding and the freshly rederived exact historical
    /// initial request (including equal wire bytes with DIFFERENT context).
    /// Hash equality alone is insufficient: compare immutable JSON values
    /// and current registry incarnation/generation. This does not commit
    /// any actor admission or authorize local IO/continuation.
    pub fn verify_initial_project_tool_evidence(
        &self,
        evidence: InitialToolRequestEvidence,
        historical: InitialProjectRequest,
        expected: InitialBinding,
    ) -> Result<VerifiedInitialToolRequest, Error> {
        self.checked_project_initial(&evidence.prepared)?;
        verify_historical_initial(&evidence.prepared, &historical, &expected)?;
        Ok(VerifiedInitialToolRequest {
            evidence,
            historical,
        })
    }

    /// Compile-ready private one-shot path: recheck same live authority
    /// and exact immutable prepared bytes immediately before any POST. The
    /// fixture-only seal is not a durable actor arm, and cannot be issued
    /// by production code. This deliberately remains literal-loopback only.
    #[cfg(feature = "persisted-activation")]
    #[allow(dead_code)] // no public production issuer or caller
    async fn execute_native_initial_loopback_once(
        &self,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        dispatch: PrivateInitialLoopbackDispatch,
        transport: &crate::transport::Transport,
        cancellation: &crate::transport::Cancellation,
    ) -> Result<InitialToolRequestEvidence, Error> {
        self.verify_native_project_initial_comparison(authority, required, &dispatch.verified)?;
        let VerifiedInitialPreparation { prepared, .. } = dispatch.verified;
        if required.transport != ProfileSetupTransport::LocalLoopbackAnonymous
            || required.authentication != AuthenticationMode::Anonymous
        {
            return Err(Error::BindingMismatch);
        }
        self.execute_initial_project_tool_loopback(prepared, transport, cancellation)
            .await
    }

    /// Legacy private synthetic fixture remains compatible when the provider
    /// feature is tested alone, without a persisted-activation registry.
    #[cfg(test)]
    async fn execute_initial_project_tool_fixture(
        &self,
        prepared: PreparedInitial,
        transport: &crate::transport::Transport,
        cancellation: &crate::transport::Cancellation,
    ) -> Result<InitialToolRequestEvidence, Error> {
        self.execute_initial_project_tool_loopback(prepared, transport, cancellation)
            .await
    }

    #[cfg(any(test, feature = "persisted-activation"))]
    async fn execute_initial_project_tool_loopback(
        &self,
        prepared: PreparedInitial,
        transport: &crate::transport::Transport,
        cancellation: &crate::transport::Cancellation,
    ) -> Result<InitialToolRequestEvidence, Error> {
        let entry = self.checked_project_initial(&prepared)?;
        if entry.profile.credential_status() != CredentialStatus::Anonymous {
            return Err(Error::BindingMismatch);
        }
        let call = transport
            .stream_project_tool_prepared_loopback(
                entry.profile.endpoint(),
                &prepared.request,
                cancellation,
            )
            .await
            .map_err(Error::Transport)?;
        if cancellation.is_cancelled() {
            return Err(Error::Transport(crate::transport::Failure {
                kind: crate::transport::FailureKind::Cancelled,
                delivery: crate::transport::Delivery::MayHaveReachedProvider,
            }));
        }
        Ok(InitialToolRequestEvidence { prepared, call })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        profile::AuthenticationMode,
        registry::{ApprovedProfile, Operation},
        transport::{
            Cancellation, Delivery, Endpoint, FailureKind,
            tests::{headers, normal_transport, read_request, serve},
        },
    };
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::{io::Write, net::TcpListener};

    fn initial(context: [u8; 32]) -> InitialProjectRequest {
        InitialProjectRequest::prepare(
            json!({"model":"fixture","stream":true,"n":1,
            "messages":[{"role":"user","content":"Exact fixed historical team task"}]}),
            context,
        )
        .unwrap()
    }
    fn registry(endpoint: Endpoint) -> (ProviderRegistry, ProfileVersion) {
        let mut registry = ProviderRegistry::new();
        let profile = registry
            .create(ApprovedProfile::confirmed_by_host(
                endpoint,
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::Anonymous,
            ))
            .unwrap();
        (registry, profile.version)
    }
    #[cfg(feature = "persisted-activation")]
    fn locked_project_registry(
        endpoint: Endpoint,
        profile: ProfileVersion,
        mode: AuthenticationMode,
    ) -> ProviderRegistry {
        ProviderRegistry::from_persisted_activation(
            profile,
            ApprovedProfile::confirmed_by_host(endpoint, ModelId::new("fixture").unwrap(), mode),
            super::super::ActivationCredential::from_native_input(match mode {
                AuthenticationMode::Anonymous => None,
                AuthenticationMode::BearerRequired => Some("synthetic-fixture-key".into()),
            }),
        )
        .unwrap()
    }

    #[cfg(feature = "persisted-activation")]
    #[test]
    fn native_project_binding_requires_exact_endpoint_auth_policy_protocol_and_incarnation() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let destination = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let endpoint = Endpoint::local_model_http(&destination).unwrap();
        let model = ModelId::new("fixture").unwrap();
        let profile =
            ProfileVersion::new(super::super::ProfileId::from_raw(1).unwrap(), 1).unwrap();
        let registry = locked_project_registry(endpoint, profile, AuthenticationMode::Anonymous);
        let requirement = ProjectProviderRequirement {
            profile,
            model: &model,
            protocol: Protocol::OpenAiChatCompletions,
            authentication: AuthenticationMode::Anonymous,
            transport: ProfileSetupTransport::LocalLoopbackAnonymous,
            canonical_destination: &destination,
        };
        let authority = registry
            .bind_native_project_authority(&requirement)
            .unwrap();
        registry
            .verify_native_project_authority(&authority, &requirement)
            .unwrap();
        let foreign = locked_project_registry(
            Endpoint::local_model_http(&destination).unwrap(),
            profile,
            AuthenticationMode::Anonymous,
        );
        assert_eq!(
            registry.summary(profile.id()).unwrap(),
            foreign.summary(profile.id()).unwrap()
        );
        assert!(matches!(
            foreign.verify_native_project_authority(&authority, &requirement),
            Err(Error::Registry(RegistryError::WrongRegistry))
        ));
        let other_destination = format!("http://{}/v1/other", listener.local_addr().unwrap());
        let other = locked_project_registry(
            Endpoint::local_model_http(&other_destination).unwrap(),
            profile,
            AuthenticationMode::Anonymous,
        );
        assert_eq!(
            registry.summary(profile.id()).unwrap(),
            other.summary(profile.id()).unwrap()
        );
        assert!(other.bind_native_project_authority(&requirement).is_err());
        let bearer = locked_project_registry(
            Endpoint::local_model_http(&destination).unwrap(),
            profile,
            AuthenticationMode::BearerRequired,
        );
        assert!(bearer.bind_native_project_authority(&requirement).is_err());

        let stale = ProfileVersion::new(profile.id(), 2).unwrap();
        let another_profile =
            ProfileVersion::new(super::super::ProfileId::from_raw(2).unwrap(), 1).unwrap();
        let another_model = ModelId::new("different").unwrap();
        let normalized = format!(
            "http://{}/v1/a/../chat/completions",
            listener.local_addr().unwrap()
        );
        for wrong in [
            ProjectProviderRequirement {
                profile: stale,
                ..requirement
            },
            ProjectProviderRequirement {
                profile: another_profile,
                ..requirement
            },
            ProjectProviderRequirement {
                model: &another_model,
                ..requirement
            },
            ProjectProviderRequirement {
                protocol: Protocol::AnthropicMessages,
                ..requirement
            },
            ProjectProviderRequirement {
                authentication: AuthenticationMode::BearerRequired,
                ..requirement
            },
            ProjectProviderRequirement {
                transport: ProfileSetupTransport::PublicHttps,
                ..requirement
            },
            ProjectProviderRequirement {
                canonical_destination: &other_destination,
                ..requirement
            },
            ProjectProviderRequirement {
                canonical_destination: &normalized,
                ..requirement
            },
        ] {
            assert!(registry.bind_native_project_authority(&wrong).is_err());
            assert!(
                registry
                    .verify_native_project_authority(&authority, &wrong)
                    .is_err()
            );
        }
        let (ephemeral, same_profile) =
            self::registry(Endpoint::local_model_http(&destination).unwrap());
        assert_eq!(same_profile, profile);
        assert!(
            ephemeral
                .bind_native_project_authority(&requirement)
                .is_err()
        );
        let challenge = registry
            .initial_project_tool_challenge(profile, model.clone(), initial([1; 32]))
            .unwrap();
        let prepared = registry
            .confirm_initial_project_tool_by_host(challenge)
            .unwrap();
        let expected = prepared.binding();
        registry
            .verify_native_project_prepared(
                &authority,
                &requirement,
                &prepared,
                &initial([1; 32]),
                &expected,
            )
            .unwrap();
        assert!(
            registry
                .verify_native_project_prepared(
                    &authority,
                    &requirement,
                    &prepared,
                    &initial([2; 32]),
                    &expected
                )
                .is_err()
        );
        let other_request=InitialProjectRequest::prepare(
            json!({"model":"fixture","stream":true,"n":1,"messages":[{"role":"user","content":"different text"}]}),[1;32]).unwrap();
        assert!(
            registry
                .verify_native_project_prepared(
                    &authority,
                    &requirement,
                    &prepared,
                    &other_request,
                    &expected
                )
                .is_err()
        );
        let foreign_prepared = foreign
            .confirm_initial_project_tool_by_host(
                foreign
                    .initial_project_tool_challenge(profile, model.clone(), initial([1; 32]))
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(
            foreign_prepared.binding().request_sha256,
            expected.request_sha256
        );
        assert!(
            registry
                .verify_native_project_prepared(
                    &authority,
                    &requirement,
                    &foreign_prepared,
                    &initial([1; 32]),
                    &expected
                )
                .is_err()
        );
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }

    #[cfg(feature = "persisted-activation")]
    #[test]
    fn native_project_https_bearer_mode_is_exact_and_never_local_fallback() {
        let destination = "https://fixture.invalid/v1/chat/completions";
        let model = ModelId::new("fixture").unwrap();
        let profile =
            ProfileVersion::new(super::super::ProfileId::from_raw(7).unwrap(), 3).unwrap();
        let registry = locked_project_registry(
            Endpoint::https(destination).unwrap(),
            profile,
            AuthenticationMode::BearerRequired,
        );
        let requirement = ProjectProviderRequirement {
            profile,
            model: &model,
            protocol: Protocol::OpenAiChatCompletions,
            authentication: AuthenticationMode::BearerRequired,
            transport: ProfileSetupTransport::PublicHttps,
            canonical_destination: destination,
        };
        let authority = registry
            .bind_native_project_authority(&requirement)
            .unwrap();
        registry
            .verify_native_project_authority(&authority, &requirement)
            .unwrap();
        for wrong in [
            ProjectProviderRequirement {
                authentication: AuthenticationMode::Anonymous,
                ..requirement
            },
            ProjectProviderRequirement {
                transport: ProfileSetupTransport::LocalLoopbackAnonymous,
                ..requirement
            },
            ProjectProviderRequirement {
                canonical_destination: "https://FIXTURE.invalid/v1/chat/completions",
                ..requirement
            },
        ] {
            assert!(registry.bind_native_project_authority(&wrong).is_err());
        }
        let other = locked_project_registry(
            Endpoint::https(destination).unwrap(),
            profile,
            AuthenticationMode::Anonymous,
        );
        assert!(other.bind_native_project_authority(&requirement).is_err());
        // No transport exists here, so this fixture cannot send a request.
    }

    fn stream(done: bool) -> Vec<u8> {
        let args = "{ \"components\": [\"docs\", \"fixture.txt\"] }";
        let first = json!({"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{
            "index":0,"id":"fixture-call","type":"function","function":{"name":"pixh_project_read_text","arguments":args}
        }]}}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
        let mut body = format!("data: {first}\n\ndata: {finish}\n\n").into_bytes();
        if done {
            body.extend_from_slice(b"data: [DONE]\n\n");
        }
        body
    }
    fn challenge(
        registry: &ProviderRegistry,
        profile: ProfileVersion,
        context: [u8; 32],
    ) -> PreparedInitial {
        let pending = registry
            .initial_project_tool_challenge(
                profile,
                ModelId::new("fixture").unwrap(),
                initial(context),
            )
            .unwrap();
        let view = registry.initial_project_tool_view(&pending).unwrap();
        assert_eq!(view.scheme(), "http");
        assert_eq!(view.host(), "127.0.0.1");
        assert_ne!(view.port(), 80);
        assert_eq!(view.path(), "/v1/chat/completions");
        assert_eq!(view.profile(), profile);
        assert_eq!(view.model().as_str(), "fixture");
        assert_eq!(view.credential_status(), CredentialStatus::Anonymous);
        assert_eq!(view.context_sha256(), context);
        assert_eq!(view.message_count(), 1);
        assert_eq!(
            view.content_bytes(),
            "Exact fixed historical team task".len()
        );
        assert_eq!(
            view.allowed_tool_names(),
            ["pixh_project_list", "pixh_project_read_text"]
        );
        registry
            .confirm_initial_project_tool_by_host(pending)
            .unwrap()
    }

    async fn actual_evidence(
        context: [u8; 32],
    ) -> (ProviderRegistry, InitialBinding, InitialToolRequestEvidence) {
        let expected = initial(context).request().clone();
        let (endpoint, server) = serve(move |mut socket| {
            let (header, request) = read_request(&mut socket);
            assert!(header.starts_with("POST /v1/chat/completions HTTP/1.1"));
            assert!(!header.to_ascii_lowercase().contains("authorization:"));
            assert_eq!(request, expected);
            let body = stream(true);
            headers(&mut socket, "text/event-stream", body.len());
            for chunk in body.chunks(3) {
                socket.write_all(chunk).unwrap();
            }
        });
        let (registry, profile) = registry(endpoint);
        let prepared = challenge(&registry, profile, context);
        let binding = prepared.binding();
        let evidence = registry
            .execute_initial_project_tool_fixture(
                prepared,
                &normal_transport(),
                &Cancellation::new(),
            )
            .await
            .unwrap();
        server.join().unwrap();
        (registry, binding, evidence)
    }

    #[cfg(feature = "persisted-activation")]
    fn local_requirement<'a>(
        profile: ProfileVersion,
        model: &'a ModelId,
        destination: &'a str,
    ) -> ProjectProviderRequirement<'a> {
        ProjectProviderRequirement {
            profile,
            model,
            protocol: Protocol::OpenAiChatCompletions,
            authentication: AuthenticationMode::Anonymous,
            transport: ProfileSetupTransport::LocalLoopbackAnonymous,
            canonical_destination: destination,
        }
    }

    #[cfg(feature = "persisted-activation")]
    fn private_seal(
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
    ) -> PrivateInitialLoopbackDispatch {
        // Synthetic native-consent seam, no actor arm or product authority.
        // Only this module's test can construct the deliberately unreachable seal.
        let prepared = challenge(registry, required.profile, [1; 32]);
        let expected = prepared.binding();
        let verified = registry
            .verify_native_project_initial_preparation(
                authority,
                required,
                prepared,
                initial([1; 32]),
                expected,
            )
            .unwrap();
        PrivateInitialLoopbackDispatch { verified }
    }

    #[cfg(feature = "persisted-activation")]
    #[tokio::test]
    async fn private_native_locked_initial_path_posts_exactly_once_and_requires_clean_completion() {
        for done in [true, false] {
            let expected = initial([1; 32]).request().clone();
            // Existing fixture explicitly rejects another connection after the
            // single POST and uses Connection: close (no pooled second write).
            let (endpoint, server) = serve(move |mut socket| {
                let (header, request) = read_request(&mut socket);
                assert!(header.starts_with("POST /v1/chat/completions HTTP/1.1"));
                assert!(!header.to_ascii_lowercase().contains("authorization:"));
                assert_eq!(request, expected);
                let body = stream(done);
                headers(&mut socket, "text/event-stream", body.len());
                for chunk in body.chunks(3) {
                    socket.write_all(chunk).unwrap();
                }
            });
            let destination = endpoint.canonical_url().as_str().to_owned();
            let model = ModelId::new("fixture").unwrap();
            let profile =
                ProfileVersion::new(super::super::ProfileId::from_raw(7).unwrap(), 9).unwrap();
            let registry =
                locked_project_registry(endpoint, profile, AuthenticationMode::Anonymous);
            let required = local_requirement(profile, &model, &destination);
            let authority = registry.bind_native_project_authority(&required).unwrap();
            let sealed = private_seal(&registry, &authority, &required);
            let expected = sealed.verified.binding().clone();
            let result = registry
                .execute_native_initial_loopback_once(
                    &authority,
                    &required,
                    sealed,
                    &normal_transport(),
                    &Cancellation::new(),
                )
                .await;
            server.join().unwrap();
            if done {
                let evidence = result.unwrap();
                assert!(evidence.belongs_to(&registry) && evidence.binding() == expected);
                let verified = registry
                    .verify_native_project_authorized_evidence(
                        &authority,
                        &required,
                        evidence,
                        initial([1; 32]),
                        expected,
                    )
                    .unwrap();
                assert_eq!(verified.call().id(), "fixture-call");
                // No continuation, local IO or store mutation is called.
            } else {
                assert_eq!(
                    result.err(),
                    Some(Error::Transport(crate::transport::Failure {
                        kind: FailureKind::ProjectToolDecode(PreparationError::Incomplete),
                        delivery: Delivery::MayHaveReachedProvider
                    }))
                );
            }
        }
    }

    #[cfg(feature = "persisted-activation")]
    #[tokio::test]
    async fn private_native_initial_rechecks_incarnation_generation_policy_and_cancel_before_network()
     {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let destination = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let model = ModelId::new("fixture").unwrap();
        let profile =
            ProfileVersion::new(super::super::ProfileId::from_raw(7).unwrap(), 9).unwrap();
        let registry = locked_project_registry(
            Endpoint::local_model_http(&destination).unwrap(),
            profile,
            AuthenticationMode::Anonymous,
        );
        let foreign = locked_project_registry(
            Endpoint::local_model_http(&destination).unwrap(),
            profile,
            AuthenticationMode::Anonymous,
        );
        let required = local_requirement(profile, &model, &destination);
        let authority = registry.bind_native_project_authority(&required).unwrap();
        let foreign_authority = foreign.bind_native_project_authority(&required).unwrap();
        let transport = normal_transport();
        let prepared = challenge(&registry, profile, [1; 32]);
        let expected = prepared.binding();
        assert_eq!(
            registry
                .verify_native_project_initial_preparation(
                    &authority,
                    &required,
                    prepared,
                    initial([2; 32]),
                    expected
                )
                .err(),
            Some(Error::BindingMismatch)
        );
        let sealed = private_seal(&registry, &authority, &required);
        assert_eq!(
            foreign
                .execute_native_initial_loopback_once(
                    &foreign_authority,
                    &required,
                    sealed,
                    &transport,
                    &Cancellation::new()
                )
                .await
                .err(),
            Some(Error::Registry(RegistryError::WrongRegistry))
        );
        for wrong in [
            ProjectProviderRequirement {
                profile: ProfileVersion::new(profile.id(), 10).unwrap(),
                ..required
            },
            ProjectProviderRequirement {
                transport: ProfileSetupTransport::PublicHttps,
                ..required
            },
            ProjectProviderRequirement {
                authentication: AuthenticationMode::BearerRequired,
                ..required
            },
            ProjectProviderRequirement {
                protocol: Protocol::AnthropicMessages,
                ..required
            },
        ] {
            let sealed = private_seal(&registry, &authority, &required);
            assert!(
                registry
                    .execute_native_initial_loopback_once(
                        &authority,
                        &wrong,
                        sealed,
                        &transport,
                        &Cancellation::new()
                    )
                    .await
                    .is_err()
            );
        }
        // The locked registry cannot rotate behind this held owner; equal
        // IDs in a second registry and stale required versions are refused.
        let sealed = private_seal(&registry, &authority, &required);
        let cancellation = Cancellation::new();
        cancellation.cancel();
        assert_eq!(
            registry
                .execute_native_initial_loopback_once(
                    &authority,
                    &required,
                    sealed,
                    &transport,
                    &cancellation
                )
                .await
                .err(),
            Some(Error::Transport(crate::transport::Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::NotAttempted
            }))
        );
        assert!(
            matches!(listener.accept(),Err(error) if error.kind()==std::io::ErrorKind::WouldBlock)
        );
    }

    #[tokio::test]
    async fn actual_exact_initial_evidence_rederives_historical_context_and_pure_continuation() {
        let (registry, binding, evidence) = actual_evidence([1; 32]).await;
        assert!(evidence.belongs_to(&registry) && evidence.binding() == binding);
        assert_eq!(evidence.call().id(), "fixture-call");
        assert_eq!(
            evidence.call().raw_arguments(),
            "{ \"components\": [\"docs\", \"fixture.txt\"] }"
        );
        let verified = registry
            .verify_initial_project_tool_evidence(evidence, initial([1; 32]), binding.clone())
            .unwrap();
        assert!(verified.binding() == binding);
        let output = serde_json::to_vec(&json!({"kind":"text","bytes":5,"text":"hello"})).unwrap();
        let output_sha = Sha256::digest(&output).into();
        let expected = ContinuationPreparation::prepare(
            &initial([1; 32]),
            verified.call(),
            &output,
            output_sha,
        )
        .unwrap();
        let actual = verified
            .verify_rederived_continuation(
                &output,
                output_sha,
                expected.context_sha256(),
                expected.request_sha256(),
            )
            .unwrap();
        assert_eq!(actual.request(), expected.request());
        assert_eq!(
            actual.request()["messages"][1]["tool_calls"][0]["function"]["arguments"],
            verified.call().raw_arguments()
        );
        assert_eq!(actual.request()["tool_choice"], "none");
        assert!(
            verified
                .verify_rederived_continuation(
                    &output,
                    output_sha,
                    [7; 32],
                    expected.request_sha256()
                )
                .is_err()
        );
        assert!(
            verified
                .verify_rederived_continuation(
                    &output,
                    output_sha,
                    expected.context_sha256(),
                    [7; 32]
                )
                .is_err()
        );
        // Same immutable request bytes and call/output, but another original
        // context digest must never produce the same continuation context.
        let changed = ContinuationPreparation::prepare(
            &initial([2; 32]),
            verified.call(),
            &output,
            output_sha,
        )
        .unwrap();
        assert_eq!(changed.request_sha256(), expected.request_sha256());
        assert_ne!(changed.context_sha256(), expected.context_sha256());
        assert!(
            verified
                .verify_rederived_continuation(
                    &output,
                    output_sha,
                    changed.context_sha256(),
                    changed.request_sha256()
                )
                .is_err()
        );
        // No continuation is dispatched by these pure comparisons.
    }

    #[tokio::test]
    async fn actual_equal_initial_wire_request_but_different_context_is_refused() {
        let (registry, binding, evidence) = actual_evidence([1; 32]).await;
        let historical = initial([2; 32]);
        assert_eq!(historical.request_sha256(), binding.request_sha256);
        assert_ne!(historical.context_sha256(), binding.context_sha256);
        assert_eq!(
            registry
                .verify_initial_project_tool_evidence(evidence, historical, binding)
                .err(),
            Some(Error::BindingMismatch)
        );
    }

    #[tokio::test]
    async fn actual_evidence_cannot_cross_registry_incarnation() {
        let (_registry, binding, evidence) = actual_evidence([1; 32]).await;
        let (other, profile) =
            registry(Endpoint::loopback_http("http://127.0.0.1:1/v1/chat/completions").unwrap());
        assert_eq!(profile, binding.profile);
        assert!(!evidence.belongs_to(&other));
        assert_eq!(
            other
                .verify_initial_project_tool_evidence(evidence, initial([1; 32]), binding)
                .err(),
            Some(Error::Registry(RegistryError::WrongRegistry))
        );
    }

    #[test]
    fn native_challenge_rejects_wrong_owner_removed_profile_and_wrong_model_without_network() {
        let listen = TcpListener::bind("127.0.0.1:0").unwrap();
        listen.set_nonblocking(true).unwrap();
        let url = format!(
            "http://{}/v1/chat/completions",
            listen.local_addr().unwrap()
        );
        let (mut owner, profile) = registry(Endpoint::loopback_http(&url).unwrap());
        let (other, other_profile) = registry(Endpoint::loopback_http(&url).unwrap());
        assert_eq!(profile, other_profile);
        let challenge = owner
            .initial_project_tool_challenge(
                profile,
                ModelId::new("fixture").unwrap(),
                initial([1; 32]),
            )
            .unwrap();
        assert_eq!(
            other.confirm_initial_project_tool_by_host(challenge).err(),
            Some(Error::Registry(RegistryError::WrongRegistry))
        );
        assert_eq!(
            owner
                .initial_project_tool_challenge(
                    profile,
                    ModelId::new("wrong").unwrap(),
                    initial([1; 32])
                )
                .err(),
            Some(Error::Registry(RegistryError::ModelMismatch))
        );
        let challenge = owner
            .initial_project_tool_challenge(
                profile,
                ModelId::new("fixture").unwrap(),
                initial([1; 32]),
            )
            .unwrap();
        owner
            .remove(owner.confirmed_approval(profile, Operation::Remove))
            .unwrap();
        assert_eq!(
            owner.confirm_initial_project_tool_by_host(challenge).err(),
            Some(Error::Registry(RegistryError::MissingProfile))
        );
        assert!(
            matches!(listen.accept(),Err(error) if error.kind()==std::io::ErrorKind::WouldBlock)
        );
    }

    #[tokio::test]
    async fn actual_missing_done_never_mints_initial_evidence() {
        let (endpoint, server) = serve(move |mut socket| {
            let _ = read_request(&mut socket);
            let body = stream(false);
            headers(&mut socket, "text/event-stream", body.len());
            socket.write_all(&body).unwrap();
        });
        let (registry, profile) = registry(endpoint);
        let prepared = challenge(&registry, profile, [1; 32]);
        let error = registry
            .execute_initial_project_tool_fixture(
                prepared,
                &normal_transport(),
                &Cancellation::new(),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(
            error,
            Error::Transport(crate::transport::Failure {
                kind: FailureKind::ProjectToolDecode(PreparationError::Incomplete),
                delivery: Delivery::MayHaveReachedProvider,
            })
        );
        server.join().unwrap();
    }
}
