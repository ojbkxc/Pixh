//! Memory-only registry for explicitly configured providers.
//! Only trusted native host code may mint the approval values below after
//! collecting actual user approval. They are operation/revision-bound markers,
//! not an authentication mechanism for an untrusted IPC caller.
use crate::{
    Event,
    profile::{
        AuthenticationMode, CredentialError, CredentialStatus, ProfileError, ProviderProfile,
    },
    transport::{Cancellation, Endpoint, Transport},
};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};
use zeroize::Zeroizing;

const MAX_PROFILES: usize = 64;
const MAX_MODEL_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProfileId(u64);
impl ProfileId {
    pub fn get(self) -> u64 {
        self.0
    }
    pub fn from_raw(value: u64) -> Result<Self, RegistryError> {
        if value == 0 {
            return Err(RegistryError::InvalidIdentity);
        }
        Ok(Self(value))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileVersion {
    id: ProfileId,
    revision: u64,
}
impl ProfileVersion {
    pub fn new(id: ProfileId, revision: u64) -> Result<Self, RegistryError> {
        if revision == 0 {
            return Err(RegistryError::InvalidIdentity);
        }
        Ok(Self { id, revision })
    }
    pub fn id(self) -> ProfileId {
        self.id
    }
    pub fn revision(self) -> u64 {
        self.revision
    }
}

/// Model identity is immutable for the lifetime of its profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelId(String);
impl ModelId {
    pub fn new(value: &str) -> Result<Self, RegistryError> {
        if value.is_empty()
            || value.len() > MAX_MODEL_BYTES
            || !value.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(b, b'.' | b'_' | b'-' | b'/' | b':' | b'@' | b'+')
            })
        {
            return Err(RegistryError::InvalidModel);
        }
        Ok(Self(value.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Ordinary public summary from the registry. No URL, secret, header or
/// underlying ProviderProfile/Transport access is returned. A separate native-only
/// dispatch consent view is not safe for renderer readback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileSummary {
    pub version: ProfileVersion,
    pub model: ModelId,
    pub credential_status: CredentialStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistryError {
    InvalidIdentity,
    InvalidModel,
    Capacity,
    IdentifierExhausted,
    RevisionExhausted,
    MissingProfile,
    StaleRevision,
    WrongApproval,
    WrongRegistry,
    ConfigurationLocked,
    ModelMismatch,
    Credential(CredentialError),
    Profile(ProfileError),
}
impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for RegistryError {}

/// A new profile has no credential. Endpoint and model cannot be edited or
/// rebound; replacing either requires a new approved profile.
pub struct ApprovedProfile {
    endpoint: Endpoint,
    authentication: AuthenticationMode,
    model: ModelId,
}
impl ApprovedProfile {
    /// Trusted host must verify approval of these precise canonical parameters
    /// before construction. No UI/IPC deserialization or network activity.
    pub fn confirmed_by_host(
        endpoint: Endpoint,
        model: ModelId,
        authentication: AuthenticationMode,
    ) -> Self {
        Self {
            endpoint,
            model,
            authentication,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    SetBearer,
    ClearBearer,
    Remove,
    Dispatch,
}

/// Single-use by Rust ownership; credential mutations also change the scoped
/// revision so a separately minted stale marker cannot repeat a mutation.
/// A real native bridge must verify the actor and consent; it must never expose
/// this constructor as an unconditional IPC action.
pub struct Approval {
    scope: ProfileVersion,
    operation: Operation,
    incarnation: Arc<()>,
}

/// Native input is wrapped immediately and never exposed or serialized.
/// An abandoned/stale activation drops this value, including its secret.
#[cfg(feature = "persisted-activation")]
pub struct ActivationCredential(Option<Zeroizing<String>>);
#[cfg(feature = "persisted-activation")]
impl ActivationCredential {
    pub fn from_native_input(key: Option<String>) -> Self {
        Self(key.map(Zeroizing::new))
    }
}

struct Entry {
    version: ProfileVersion,
    model: ModelId,
    profile: ProviderProfile,
}
impl Entry {
    fn summary(&self) -> ProfileSummary {
        ProfileSummary {
            version: self.version,
            model: self.model.clone(),
            credential_status: self.profile.credential_status(),
        }
    }
    fn next_revision(&self) -> Result<u64, RegistryError> {
        self.version
            .revision
            .checked_add(1)
            .ok_or(RegistryError::RevisionExhausted)
    }
}

/// Registry has no Clone, Debug or serialization. Dropping it drops all owned
/// credentials. IDs never reuse within this registry lifetime; no persistence.
pub struct ProviderRegistry {
    // Pointer identity is process-local, private and held alive by admitted
    // values. Equal profile numbers from a different registry never match.
    incarnation: Arc<()>,
    // Persisted-profile activation is a fixed, single-generation registry.
    // Ordinary ephemeral create/mutations cannot invent durable identity.
    configuration_locked: bool,
    next_id: u64,
    entries: BTreeMap<ProfileId, Entry>,
}
impl Default for ProviderRegistry {
    fn default() -> Self {
        Self {
            incarnation: Arc::new(()),
            configuration_locked: false,
            next_id: 1,
            entries: BTreeMap::new(),
        }
    }
}
impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Trusted native owner constructs one exact persisted profile generation
    /// in memory. Caller must validate the durable owner/version and keep this
    /// registry private until that generation's exact commit is confirmed.
    /// No credential persistence, network, old registry reuse or mutations.
    #[cfg(feature = "persisted-activation")]
    pub fn from_persisted_activation(
        scope: ProfileVersion,
        approved: ApprovedProfile,
        credential: ActivationCredential,
    ) -> Result<Self, RegistryError> {
        const MAX_DURABLE_ID: u64 = 9_007_199_254_740_991;
        if scope.id.get() > MAX_DURABLE_ID || scope.revision > MAX_DURABLE_ID {
            return Err(RegistryError::InvalidIdentity);
        }
        let mut profile = ProviderProfile::new(approved.endpoint, approved.authentication);
        match (approved.authentication, credential.0) {
            (AuthenticationMode::Anonymous, None) => {}
            (AuthenticationMode::Anonymous, Some(_)) => {
                return Err(RegistryError::Credential(CredentialError::AnonymousProfile));
            }
            (AuthenticationMode::BearerRequired, None) => {
                return Err(RegistryError::Credential(CredentialError::MissingBearer));
            }
            (AuthenticationMode::BearerRequired, Some(mut key)) => {
                profile
                    .set_bearer(std::mem::take(&mut *key))
                    .map_err(RegistryError::Credential)?;
            }
        }
        let entry = Entry {
            version: scope,
            model: approved.model,
            profile,
        };
        Ok(Self {
            incarnation: Arc::new(()),
            configuration_locked: true,
            next_id: scope.id.get() + 1,
            entries: BTreeMap::from([(scope.id, entry)]),
        })
    }

    /// Trusted host attests this exact operation and version for this registry
    /// only. This method still does not authenticate an untrusted IPC caller.
    pub fn confirmed_approval(&self, scope: ProfileVersion, operation: Operation) -> Approval {
        Approval {
            scope,
            operation,
            incarnation: Arc::clone(&self.incarnation),
        }
    }

    pub fn create(&mut self, approved: ApprovedProfile) -> Result<ProfileSummary, RegistryError> {
        if self.configuration_locked {
            return Err(RegistryError::ConfigurationLocked);
        }
        if self.entries.len() >= MAX_PROFILES {
            return Err(RegistryError::Capacity);
        }
        let id = ProfileId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(RegistryError::IdentifierExhausted)?;
        let version = ProfileVersion { id, revision: 1 };
        let entry = Entry {
            version,
            model: approved.model,
            profile: ProviderProfile::new(approved.endpoint, approved.authentication),
        };
        let summary = entry.summary();
        self.entries.insert(id, entry);
        Ok(summary)
    }
    pub fn list(&self) -> Vec<ProfileSummary> {
        self.entries.values().map(Entry::summary).collect()
    }
    pub fn summary(&self, id: ProfileId) -> Result<ProfileSummary, RegistryError> {
        self.entries
            .get(&id)
            .map(Entry::summary)
            .ok_or(RegistryError::MissingProfile)
    }

    fn checked(
        &self,
        approval: Approval,
        operation: Operation,
    ) -> Result<ProfileId, RegistryError> {
        if !Arc::ptr_eq(&self.incarnation, &approval.incarnation) {
            return Err(RegistryError::WrongRegistry);
        }
        if approval.operation != operation {
            return Err(RegistryError::WrongApproval);
        }
        let current = self
            .entries
            .get(&approval.scope.id)
            .ok_or(RegistryError::MissingProfile)?;
        if current.version != approval.scope {
            return Err(RegistryError::StaleRevision);
        }
        Ok(approval.scope.id)
    }

    pub fn set_bearer(
        &mut self,
        approval: Approval,
        key: String,
    ) -> Result<ProfileSummary, RegistryError> {
        // Wrap immediately, including wrong/stale authorization refusal. The
        // successful path moves the owned buffer, without cloning its bytes.
        let mut key = Zeroizing::new(key);
        if self.configuration_locked {
            return Err(RegistryError::ConfigurationLocked);
        }
        let id = self.checked(approval, Operation::SetBearer)?;
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(RegistryError::MissingProfile)?;
        let revision = entry.next_revision()?;
        entry
            .profile
            .set_bearer(std::mem::take(&mut *key))
            .map_err(RegistryError::Credential)?;
        entry.version.revision = revision;
        Ok(entry.summary())
    }
    pub fn clear_bearer(&mut self, approval: Approval) -> Result<ProfileSummary, RegistryError> {
        if self.configuration_locked {
            return Err(RegistryError::ConfigurationLocked);
        }
        let id = self.checked(approval, Operation::ClearBearer)?;
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(RegistryError::MissingProfile)?;
        let revision = entry.next_revision()?;
        entry.profile.clear_bearer();
        entry.version.revision = revision;
        Ok(entry.summary())
    }
    pub fn remove(&mut self, approval: Approval) -> Result<(), RegistryError> {
        if self.configuration_locked {
            return Err(RegistryError::ConfigurationLocked);
        }
        let id = self.checked(approval, Operation::Remove)?;
        self.entries
            .remove(&id)
            .ok_or(RegistryError::MissingProfile)?;
        Ok(())
    }

    /// Authorize one stream from the selected immutable profile/model. URL,
    /// credential and Authorization header remain in the profile/transport.
    /// The owning host must authorize the request content and hold this borrow
    /// until completion/cancellation before mutating the registry.
    pub async fn stream(
        &self,
        approval: Approval,
        transport: &Transport,
        request: &Value,
        cancellation: &Cancellation,
        emit: impl FnMut(Event),
    ) -> Result<(), RegistryError> {
        let id = self.checked(approval, Operation::Dispatch)?;
        let entry = self.entries.get(&id).ok_or(RegistryError::MissingProfile)?;
        if request.get("model").and_then(Value::as_str) != Some(entry.model.as_str()) {
            return Err(RegistryError::ModelMismatch);
        }
        entry
            .profile
            .stream(transport, request, cancellation, emit)
            .await
            .map_err(RegistryError::Profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{Delivery, Failure, FailureKind, Timeouts};

    fn approved(mode: AuthenticationMode) -> ApprovedProfile {
        ApprovedProfile::confirmed_by_host(
            Endpoint::https("https://fixture.invalid/private-path").unwrap(),
            ModelId::new("provider/model:fixture").unwrap(),
            mode,
        )
    }
    fn approval(
        registry: &ProviderRegistry,
        version: ProfileVersion,
        operation: Operation,
    ) -> Approval {
        registry.confirmed_approval(version, operation)
    }

    #[test]
    fn exact_revision_and_operation_scope_mutate_without_key_readback() {
        let mut registry = ProviderRegistry::new();
        let start = registry
            .create(approved(AuthenticationMode::BearerRequired))
            .unwrap();
        assert_eq!(start.credential_status, CredentialStatus::Missing);
        assert_eq!(start.version.revision(), 1);
        assert_eq!(
            registry.set_bearer(
                approval(&registry, start.version, Operation::Remove),
                "synthetic-secret".into()
            ),
            Err(RegistryError::WrongApproval)
        );
        assert_eq!(registry.summary(start.version.id()).unwrap(), start);
        let ready = registry
            .set_bearer(
                approval(&registry, start.version, Operation::SetBearer),
                "synthetic-secret".into(),
            )
            .unwrap();
        assert_eq!(ready.credential_status, CredentialStatus::Ready);
        assert_eq!(ready.version.revision(), 2);
        assert!(!format!("{:?}", registry.list()).contains("synthetic-secret"));
        assert!(!format!("{:?}", registry.list()).contains("private-path"));
        assert_eq!(
            registry.clear_bearer(approval(&registry, start.version, Operation::ClearBearer)),
            Err(RegistryError::StaleRevision)
        );
        assert_eq!(
            registry.set_bearer(
                approval(&registry, ready.version, Operation::SetBearer),
                "bad\nsecret".into()
            ),
            Err(RegistryError::Credential(CredentialError::InvalidBearer))
        );
        assert_eq!(registry.summary(ready.version.id()).unwrap(), ready);
        let cleared = registry
            .clear_bearer(approval(&registry, ready.version, Operation::ClearBearer))
            .unwrap();
        assert_eq!(cleared.credential_status, CredentialStatus::Missing);
        assert_eq!(cleared.version.revision(), 3);
        assert_eq!(
            registry.remove(approval(&registry, ready.version, Operation::Remove)),
            Err(RegistryError::StaleRevision)
        );
        registry
            .remove(approval(&registry, cleared.version, Operation::Remove))
            .unwrap();
        assert_eq!(
            registry.summary(cleared.version.id()),
            Err(RegistryError::MissingProfile)
        );
        let replacement = registry
            .create(approved(AuthenticationMode::BearerRequired))
            .unwrap();
        assert_ne!(replacement.version.id(), start.version.id());
        assert_eq!(replacement.credential_status, CredentialStatus::Missing);
    }

    #[test]
    fn same_numeric_scope_in_another_registry_cannot_mutate() {
        let mut a = ProviderRegistry::new();
        let mut b = ProviderRegistry::new();
        let a_scope = a
            .create(approved(AuthenticationMode::BearerRequired))
            .unwrap()
            .version;
        let b_scope = b
            .create(approved(AuthenticationMode::BearerRequired))
            .unwrap()
            .version;
        assert_eq!(a_scope, b_scope);
        let wrong = a.confirmed_approval(a_scope, Operation::SetBearer);
        assert_eq!(
            b.set_bearer(wrong, "fixture-secret".into()),
            Err(RegistryError::WrongRegistry)
        );
        assert_eq!(
            b.summary(b_scope.id()).unwrap().credential_status,
            CredentialStatus::Missing
        );
        assert_eq!(
            a.summary(a_scope.id()).unwrap().credential_status,
            CredentialStatus::Missing
        );
    }

    #[test]
    fn independent_profile_scope_and_explicit_anonymous() {
        let mut registry = ProviderRegistry::new();
        let a = registry
            .create(approved(AuthenticationMode::BearerRequired))
            .unwrap();
        let b = registry
            .create(approved(AuthenticationMode::Anonymous))
            .unwrap();
        let ready = registry
            .set_bearer(
                approval(&registry, a.version, Operation::SetBearer),
                "fixture-a".into(),
            )
            .unwrap();
        assert_eq!(
            registry.set_bearer(
                approval(&registry, b.version, Operation::SetBearer),
                "fixture-b".into()
            ),
            Err(RegistryError::Credential(CredentialError::AnonymousProfile))
        );
        assert_eq!(registry.summary(b.version.id()).unwrap(), b);
        assert_eq!(registry.summary(a.version.id()).unwrap(), ready);
        registry
            .remove(approval(&registry, b.version, Operation::Remove))
            .unwrap();
        assert_eq!(registry.summary(a.version.id()).unwrap(), ready);
    }

    #[test]
    fn bounded_registry_and_typed_id_no_wrap() {
        for bad in ["", " model", "m\nn", "m?token", "中文"] {
            assert_eq!(ModelId::new(bad), Err(RegistryError::InvalidModel));
        }
        assert!(ModelId::new(&"x".repeat(MAX_MODEL_BYTES + 1)).is_err());
        assert!(ProfileId::from_raw(0).is_err());
        assert!(ProfileVersion::new(ProfileId::from_raw(1).unwrap(), 0).is_err());
        let mut registry = ProviderRegistry::new();
        for n in 1..=MAX_PROFILES {
            assert_eq!(
                registry
                    .create(approved(AuthenticationMode::Anonymous))
                    .unwrap()
                    .version
                    .id()
                    .get(),
                n as u64
            );
        }
        assert_eq!(
            registry.create(approved(AuthenticationMode::Anonymous)),
            Err(RegistryError::Capacity)
        );
        assert_eq!(registry.list().len(), MAX_PROFILES);
        let mut registry = ProviderRegistry {
            next_id: u64::MAX,
            ..ProviderRegistry::new()
        };
        assert_eq!(
            registry.create(approved(AuthenticationMode::Anonymous)),
            Err(RegistryError::IdentifierExhausted)
        );
        assert!(registry.list().is_empty());
        let mut registry = ProviderRegistry::new();
        let scope = registry
            .create(approved(AuthenticationMode::BearerRequired))
            .unwrap()
            .version;
        registry
            .entries
            .get_mut(&scope.id())
            .unwrap()
            .version
            .revision = u64::MAX;
        let scope = registry.summary(scope.id()).unwrap().version;
        assert_eq!(
            registry.set_bearer(
                approval(&registry, scope, Operation::SetBearer),
                "fixture".into()
            ),
            Err(RegistryError::RevisionExhausted)
        );
        assert_eq!(
            registry.summary(scope.id()).unwrap().credential_status,
            CredentialStatus::Missing
        );
    }

    #[tokio::test]
    async fn model_mismatch_wrong_approval_and_cancellation_never_dispatch() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint =
            Endpoint::loopback_http(&format!("http://{}/v1", listener.local_addr().unwrap()))
                .unwrap();
        let mut registry = ProviderRegistry::new();
        let scope = registry
            .create(ApprovedProfile::confirmed_by_host(
                endpoint,
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::BearerRequired,
            ))
            .unwrap()
            .version;
        let ready = registry
            .set_bearer(
                approval(&registry, scope, Operation::SetBearer),
                "fixture-secret".into(),
            )
            .unwrap()
            .version;
        let transport = Transport::new(Timeouts::default()).unwrap();
        let request = serde_json::json!({"stream":true,"model":"fixture"});
        let wrong = serde_json::json!({"stream":true,"model":"other"});
        let cancel = Cancellation::new();
        assert_eq!(
            registry
                .stream(
                    approval(&registry, ready, Operation::Dispatch),
                    &transport,
                    &wrong,
                    &cancel,
                    |_| panic!("no dispatch")
                )
                .await,
            Err(RegistryError::ModelMismatch)
        );
        assert_eq!(
            registry
                .stream(
                    approval(&registry, ready, Operation::ClearBearer),
                    &transport,
                    &request,
                    &cancel,
                    |_| panic!("no dispatch")
                )
                .await,
            Err(RegistryError::WrongApproval)
        );
        assert_eq!(
            registry
                .stream(
                    approval(&registry, scope, Operation::Dispatch),
                    &transport,
                    &request,
                    &cancel,
                    |_| panic!("no dispatch")
                )
                .await,
            Err(RegistryError::StaleRevision)
        );
        cancel.cancel();
        assert_eq!(
            registry
                .stream(
                    approval(&registry, ready, Operation::Dispatch),
                    &transport,
                    &request,
                    &cancel,
                    |_| panic!("no dispatch")
                )
                .await,
            Err(RegistryError::Profile(ProfileError::Transport(Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::NotAttempted
            })))
        );
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }
}

pub mod execution;
#[cfg(feature = "persisted-activation")]
pub mod model_listing;
pub mod models_probe;
#[cfg(feature = "project-tool-response")]
pub mod project_evidence;
#[cfg(feature = "persisted-team-profile-set")]
mod team_profile_set;
#[cfg(feature = "persisted-team-profile-set")]
pub use team_profile_set::TeamProfileSetRegistryWitness;

#[cfg(feature = "persisted-activation")]
mod setup;
#[cfg(feature = "persisted-activation")]
pub use setup::{
    ConfirmedProfileSetup, ProfileSetupDisplay, ProfileSetupDraft, ProfileSetupTransport,
    SetupError,
};

// Candidate-only planning; no production route or credential authority.
pub mod protocol;
