//! Explicit native-only in-memory activation while the original metadata
//! lease is exclusively borrowed. No UI, persistent secret, model call,
//! worker startup or cross-lease registry transfer.
use pixh_provider::{
    profile::{AuthenticationMode, CredentialStatus},
    registry::{
        ActivationCredential, ApprovedProfile, ModelId, ProfileId, ProfileSummary, ProfileVersion,
        ProviderRegistry, RegistryError,
    },
    transport::{Endpoint, Failure},
};
use pixh_store::{ProfileMode, ProfileState, ProviderCatalog, ProviderVersion, StoreError};

#[derive(Debug)]
pub enum ActivationError {
    Store(StoreError),
    Registry(RegistryError),
    Endpoint(Failure),
    BindingMismatch,
}
impl std::fmt::Display for ActivationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Store(_) => "durable provider metadata unavailable",
            Self::Registry(_) => "provider activation refused",
            Self::Endpoint(_) => "provider destination refused",
            Self::BindingMismatch => "provider activation binding mismatch",
        })
    }
}
impl std::error::Error for ActivationError {}
impl From<StoreError> for ActivationError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}
impl From<RegistryError> for ActivationError {
    fn from(error: RegistryError) -> Self {
        Self::Registry(error)
    }
}
/// Owns one volatile, immutable registry generation from an exact durable
/// configuration. Native catalog lease remains held for its lifetime; no
/// public registry-transfer or raw key/URL accessor. Dropping it drops secret
/// custody. Future actor-worker bridge must preserve the actual same lease,
/// never detach this registry and reopen an unchecked profile.
pub struct NativeProfileActivation<'a, 'catalog> {
    _catalog: &'a mut ProviderCatalog<'catalog>,
    registry: ProviderRegistry,
    version: ProfileVersion,
    catalog_revision: u64,
}
impl NativeProfileActivation<'_, '_> {
    pub fn summary(&self) -> Result<ProfileSummary, ActivationError> {
        Ok(self.registry.summary(self.version.id())?)
    }
    pub fn catalog_revision(&self) -> u64 {
        self.catalog_revision
    }
    pub fn profile_version(&self) -> ProfileVersion {
        self.version
    }
}

/// Trusted native owner invokes only after an explicit actual user approval
/// to activate the exact enabled profile/mode. Credential input is already
/// move-only zeroizing memory; the metadata adapter never receives a key.
/// Validate everything before advancing the durable activation generation.
/// Any error drops volatile custody; no automatic retry after uncertainty.
pub fn activate_current_profile<'a, 'catalog>(
    catalog: &'a mut ProviderCatalog<'catalog>,
    expected_catalog_revision: u64,
    version: ProviderVersion,
    credential: ActivationCredential,
) -> Result<NativeProfileActivation<'a, 'catalog>, ActivationError> {
    let snapshot = catalog.snapshot()?;
    if snapshot.revision != expected_catalog_revision {
        return Err(StoreError::RevisionConflict.into());
    }
    let metadata = catalog.enabled_metadata(version)?;
    let mode = match metadata.mode() {
        ProfileMode::Anonymous => AuthenticationMode::Anonymous,
        ProfileMode::BearerRequired => AuthenticationMode::BearerRequired,
    };
    let endpoint = if metadata.destination().starts_with("https://") {
        Endpoint::https(metadata.destination())
    } else {
        Endpoint::loopback_http(metadata.destination())
    }
    .map_err(ActivationError::Endpoint)?;
    let model = ModelId::new(metadata.model())?;
    let new_version = ProfileVersion::new(
        ProfileId::from_raw(version.id)?,
        version.revision.checked_add(1).ok_or(StoreError::Bound)?,
    )?;
    let approved = ApprovedProfile::confirmed_by_host(endpoint, model, mode);
    // Constructor validates authentication and key, but remains purely
    // local until the durable generation is positively confirmed below.
    let registry = ProviderRegistry::from_persisted_activation(new_version, approved, credential)?;
    let expected_status = match mode {
        AuthenticationMode::Anonymous => CredentialStatus::Anonymous,
        AuthenticationMode::BearerRequired => CredentialStatus::Ready,
    };
    let summary = registry.summary(new_version.id())?;
    if summary.version != new_version
        || summary.model.as_str() != metadata.model()
        || summary.credential_status != expected_status
    {
        return Err(ActivationError::BindingMismatch);
    }
    let receipt = catalog.record_activation(expected_catalog_revision, version)?;
    if receipt.catalog_revision
        != expected_catalog_revision
            .checked_add(1)
            .ok_or(StoreError::Bound)?
        || receipt.version.id != new_version.id().get()
        || receipt.version.revision != new_version.revision()
        || receipt.state != ProfileState::Enabled
    {
        return Err(ActivationError::BindingMismatch);
    }
    let current = catalog.enabled_metadata(receipt.version)?;
    if current.destination() != metadata.destination()
        || current.model() != metadata.model()
        || current.mode() != metadata.mode()
    {
        return Err(ActivationError::BindingMismatch);
    }
    Ok(NativeProfileActivation {
        _catalog: catalog,
        registry,
        version: new_version,
        catalog_revision: receipt.catalog_revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_host::HostProfile;
    use pixh_provider::profile::CredentialError;
    use pixh_provider::registry::{Operation, execution::ExecutionErrorKind};
    use pixh_store::{ApprovedProviderMetadata, HostAuthority, HostCapabilities, HostService};
    use std::{
        fs,
        net::TcpListener,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "pixh-activation-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut b = builder;
                b.mode(0o700);
                b
            };
            builder.create(&path).unwrap();
            Self(path)
        }
        fn app(&self) -> PathBuf {
            self.0.join("app")
        }
        fn open(&self) -> (HostService, HostAuthority) {
            HostService::open(
                HostProfile::open(&self.app()).unwrap(),
                HostCapabilities::default(),
            )
            .unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn listener() -> TcpListener {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        listener
    }
    fn metadata(listener: &TcpListener, mode: ProfileMode) -> ApprovedProviderMetadata {
        ApprovedProviderMetadata::confirmed_by_host(
            &format!(
                "http://{}/v1/chat/completions",
                listener.local_addr().unwrap()
            ),
            "fixture-model",
            mode,
        )
        .unwrap()
    }
    fn key(value: &str) -> ActivationCredential {
        ActivationCredential::from_native_input(Some(value.to_owned()))
    }
    fn absent() -> ActivationCredential {
        ActivationCredential::from_native_input(None)
    }
    fn no_tcp(listener: &TcpListener) {
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }
    #[test]
    fn exact_enabled_activation_single_generation_and_restart_secret_unavailable() {
        let scratch = Scratch::new();
        let listener = listener();
        let (mut service, auth) = scratch.open();
        let mut catalog = service.open_provider_profiles(&auth).unwrap();
        let disabled = catalog
            .create(0, metadata(&listener, ProfileMode::BearerRequired))
            .unwrap();
        assert!(matches!(
            activate_current_profile(
                &mut catalog,
                1,
                disabled.version,
                key("fixture-not-enabled")
            ),
            Err(ActivationError::Store(StoreError::InvalidInput))
        ));
        let enabled = catalog
            .set_state(1, disabled.version, ProfileState::Enabled)
            .unwrap();
        assert!(matches!(
            activate_current_profile(
                &mut catalog,
                1,
                enabled.version,
                key("fixture-stale-revision")
            ),
            Err(ActivationError::Store(StoreError::RevisionConflict))
        ));
        assert!(matches!(
            activate_current_profile(
                &mut catalog,
                2,
                disabled.version,
                key("fixture-stale-version")
            ),
            Err(ActivationError::Store(StoreError::RevisionConflict))
        ));
        assert!(matches!(
            activate_current_profile(&mut catalog, 2, enabled.version, absent()),
            Err(ActivationError::Registry(RegistryError::Credential(
                CredentialError::MissingBearer
            )))
        ));
        assert!(matches!(
            activate_current_profile(&mut catalog, 2, enabled.version, key("invalid key")),
            Err(ActivationError::Registry(RegistryError::Credential(
                CredentialError::InvalidBearer
            )))
        ));
        assert_eq!(catalog.snapshot().unwrap().revision, 2);
        no_tcp(&listener);
        let secret = "synthetic-activation-key-never-on-disk";
        let (old_approval, version) = {
            let mut active =
                activate_current_profile(&mut catalog, 2, enabled.version, key(secret)).unwrap();
            assert_eq!(active.catalog_revision(), 3);
            let version = active.profile_version();
            assert_eq!(version.id().get(), enabled.version.id);
            assert_eq!(version.revision(), enabled.version.revision + 1);
            let summary = active.summary().unwrap();
            assert_eq!(summary.version, version);
            assert_eq!(summary.credential_status, CredentialStatus::Ready);
            assert!(!format!("{summary:?}").contains(secret));
            assert_eq!(
                active.registry.set_bearer(
                    active
                        .registry
                        .confirmed_approval(version, Operation::SetBearer),
                    "other-key".into()
                ),
                Err(RegistryError::ConfigurationLocked)
            );
            assert_eq!(
                active.registry.clear_bearer(
                    active
                        .registry
                        .confirmed_approval(version, Operation::ClearBearer)
                ),
                Err(RegistryError::ConfigurationLocked)
            );
            assert_eq!(
                active.registry.remove(
                    active
                        .registry
                        .confirmed_approval(version, Operation::Remove)
                ),
                Err(RegistryError::ConfigurationLocked)
            );
            assert_eq!(
                active.registry.create(ApprovedProfile::confirmed_by_host(
                    Endpoint::loopback_http("http://127.0.0.1:8080/v1").unwrap(),
                    ModelId::new("other").unwrap(),
                    AuthenticationMode::Anonymous
                )),
                Err(RegistryError::ConfigurationLocked)
            );
            no_tcp(&listener);
            (
                active
                    .registry
                    .confirmed_approval(version, Operation::Dispatch),
                version,
            )
        };
        assert!(matches!(
            activate_current_profile(&mut catalog, 2, enabled.version, key("replay")),
            Err(ActivationError::Store(StoreError::RevisionConflict))
        ));
        let current = ProviderVersion {
            id: version.id().get(),
            revision: version.revision(),
        };
        assert_eq!(catalog.snapshot().unwrap().revision, 3);
        drop(catalog);
        drop(service);
        for entry in fs::read_dir(scratch.app().join("profile-v1")).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                let bytes = fs::read(entry.path()).unwrap();
                assert!(
                    !bytes
                        .windows(secret.len())
                        .any(|window| window == secret.as_bytes())
                );
            }
        }
        let (mut service, auth) = scratch.open();
        let mut catalog = service.open_provider_profiles(&auth).unwrap();
        assert!(matches!(
            activate_current_profile(&mut catalog, 3, current, absent()),
            Err(ActivationError::Registry(RegistryError::Credential(
                CredentialError::MissingBearer
            )))
        ));
        assert_eq!(catalog.snapshot().unwrap().revision, 3);
        let active =
            activate_current_profile(&mut catalog, 3, current, key("fresh-fixture-key")).unwrap();
        assert_eq!(active.profile_version().id(), version.id());
        assert_eq!(active.profile_version().revision(), version.revision() + 1);
        let request = serde_json::json!({"model":"fixture-model","stream":true,"messages":[{"role":"user","content":"fixture"}]});
        assert!(
            matches!(active.registry.prepare_execution(old_approval,[0;32],ModelId::new("fixture-model").unwrap(),request),Err(error) if error.kind==ExecutionErrorKind::Registry(RegistryError::WrongRegistry))
        );
        no_tcp(&listener);
        let version = ProviderVersion {
            id: active.profile_version().id().get(),
            revision: active.profile_version().revision(),
        };
        drop(active);
        let removed = catalog
            .set_state(4, version, ProfileState::Removed)
            .unwrap();
        assert!(matches!(
            activate_current_profile(&mut catalog, 5, removed.version, key("fixture-removed")),
            Err(ActivationError::Store(StoreError::InvalidInput))
        ));
        assert_eq!(catalog.snapshot().unwrap().revision, 5);
        no_tcp(&listener);
    }

    #[test]
    fn anonymous_activation_refuses_key_without_mutating_generation() {
        let scratch = Scratch::new();
        let listener = listener();
        let (mut service, auth) = scratch.open();
        let mut catalog = service.open_provider_profiles(&auth).unwrap();
        let created = catalog
            .create(0, metadata(&listener, ProfileMode::Anonymous))
            .unwrap();
        let enabled = catalog
            .set_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        assert!(matches!(
            activate_current_profile(&mut catalog, 2, enabled.version, key("must-not-attach")),
            Err(ActivationError::Registry(RegistryError::Credential(
                CredentialError::AnonymousProfile
            )))
        ));
        assert_eq!(catalog.snapshot().unwrap().revision, 2);
        let active = activate_current_profile(&mut catalog, 2, enabled.version, absent()).unwrap();
        assert_eq!(
            active.summary().unwrap().credential_status,
            CredentialStatus::Anonymous
        );
        assert_eq!(active.catalog_revision(), 3);
        no_tcp(&listener);
    }
}
