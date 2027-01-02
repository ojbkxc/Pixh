//! Explicit native-only in-memory activation from exact durable metadata.
//! Borrowed service activation and actor-owned worker activation retain their
//! original profile lease. No UI, persistent secret or automatic model call.
use pixh_provider::{
    profile::{AuthenticationMode, CredentialStatus},
    registry::{
        ActivationCredential, ApprovedProfile, ModelId, ProfileId, ProfileSummary, ProfileVersion,
        ProviderRegistry, RegistryError,
    },
    transport::{Endpoint, Failure},
};
use pixh_store::{
    ApprovedProviderMetadata, ProfileMode, ProfileState, ProviderCatalog, ProviderCommit,
    ProviderVersion, StoreError,
};
#[cfg(feature = "native-worker")]
use {
    crate::worker::{
        NativeRuntimeHandle, NativeRuntimeWorker, PersistedGeneration, WorkerError,
        validate_worker_timeouts,
    },
    pixh_provider::{registry::ProfileSetupTransport, transport::Timeouts},
    pixh_store::{CatalogActor, purge::PurgeSettings},
    std::sync::{Arc, RwLock},
};

#[derive(Debug)]
pub enum ActivationError {
    Store(StoreError),
    Registry(RegistryError),
    Endpoint(Failure),
    BindingMismatch,
    #[cfg(feature = "native-worker")]
    Worker(WorkerError),
}
impl std::fmt::Display for ActivationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Store(_) => "durable provider metadata unavailable",
            Self::Registry(_) => "provider activation refused",
            Self::Endpoint(_) => "provider destination refused",
            Self::BindingMismatch => "provider activation binding mismatch",
            #[cfg(feature = "native-worker")]
            Self::Worker(_) => "native provider worker unavailable",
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
/// custody. The distinct actor-owned bridge below never detaches this
/// borrowed service registry or reopens an unchecked profile.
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
    let (registry, summary) = prepare_registry(&metadata, version, credential)?;
    let new_version = summary.version;
    let receipt = catalog.record_activation(expected_catalog_revision, version)?;
    verify_receipt(expected_catalog_revision, new_version, receipt)?;
    let current = catalog.enabled_metadata(receipt.version)?;
    verify_metadata(&metadata, &current)?;
    Ok(NativeProfileActivation {
        _catalog: catalog,
        registry,
        version: new_version,
        catalog_revision: receipt.catalog_revision,
    })
}

fn prepare_registry(
    metadata: &ApprovedProviderMetadata,
    version: ProviderVersion,
    credential: ActivationCredential,
) -> Result<(ProviderRegistry, ProfileSummary), ActivationError> {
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
    Ok((registry, summary))
}

fn verify_receipt(
    expected_catalog_revision: u64,
    version: ProfileVersion,
    receipt: ProviderCommit,
) -> Result<(), ActivationError> {
    if receipt.catalog_revision
        != expected_catalog_revision
            .checked_add(1)
            .ok_or(StoreError::Bound)?
        || receipt.version.id != version.id().get()
        || receipt.version.revision != version.revision()
        || receipt.state != ProfileState::Enabled
    {
        return Err(ActivationError::BindingMismatch);
    }
    Ok(())
}

fn verify_metadata(
    expected: &ApprovedProviderMetadata,
    current: &ApprovedProviderMetadata,
) -> Result<(), ActivationError> {
    if current.destination() != expected.destination()
        || current.model() != expected.model()
        || current.mode() != expected.mode()
    {
        return Err(ActivationError::BindingMismatch);
    }
    Ok(())
}

/// The normal native host retains one instance for the same CatalogActor.
/// No registry/key escape, no boot replay, and no renderer approval token.
#[cfg(feature = "native-worker")]
pub struct ActivatedProfileWorker {
    worker: NativeRuntimeWorker,
    summary: ProfileSummary,
    catalog_revision: u64,
    // Some only when the product supplied an explicit transport policy and
    // the same actor positively read back the exact activated generation.
    setup_transport: Option<ProfileSetupTransport>,
}
#[cfg(feature = "native-worker")]
impl ActivatedProfileWorker {
    pub fn summary(&self) -> &ProfileSummary {
        &self.summary
    }
    pub fn catalog_revision(&self) -> u64 {
        self.catalog_revision
    }
    pub fn profile_version(&self) -> ProfileVersion {
        self.summary.version
    }
    pub fn setup_transport(&self) -> Option<ProfileSetupTransport> {
        self.setup_transport
    }
    pub fn handle(&self) -> NativeRuntimeHandle {
        self.worker.handle()
    }
    pub fn shutdown(self) -> Result<(), WorkerError> {
        self.worker.shutdown()
    }
}

/// Trusted native setup only after actual user approval of the exact
/// configured profile and credential. The host serializes setup changes,
/// joins a previous worker before replacement, and never replaces an
/// active/unresolved run. No metadata/key is loaded automatically.
#[cfg(feature = "native-worker")]
pub fn activate_current_profile_worker(
    actor: Arc<CatalogActor>,
    expected_catalog_revision: u64,
    version: ProviderVersion,
    credential: ActivationCredential,
    timeouts: Timeouts,
) -> Result<ActivatedProfileWorker, ActivationError> {
    activate_current_profile_worker_inner(
        actor,
        expected_catalog_revision,
        version,
        credential,
        timeouts,
        None,
        None,
    )
}

#[cfg(feature = "native-worker")]
pub fn activate_current_profile_worker_with_purge(
    actor: Arc<CatalogActor>,
    expected_catalog_revision: u64,
    version: ProviderVersion,
    credential: ActivationCredential,
    timeouts: Timeouts,
    purge: Arc<RwLock<PurgeSettings>>,
) -> Result<ActivatedProfileWorker, ActivationError> {
    activate_current_profile_worker_inner(
        actor,
        expected_catalog_revision,
        version,
        credential,
        timeouts,
        Some(purge),
        None,
    )
}

/// Future product boundary: no automatic HTTPS/local fallthrough. The
/// caller must already have shown the exact proper native consent, and the
/// actor verifies that the explicitly selected transport matches the current
/// durable generation before a worker or activation record is created.
#[cfg(feature = "native-worker")]
pub fn activate_current_profile_worker_for_transport_with_purge(
    actor: Arc<CatalogActor>,
    expected_catalog_revision: u64,
    version: ProviderVersion,
    credential: ActivationCredential,
    timeouts: Timeouts,
    purge: Arc<RwLock<PurgeSettings>>,
    transport: ProfileSetupTransport,
) -> Result<ActivatedProfileWorker, ActivationError> {
    activate_current_profile_worker_inner(
        actor,
        expected_catalog_revision,
        version,
        credential,
        timeouts,
        Some(purge),
        Some(transport),
    )
}

#[cfg(feature = "native-worker")]
fn verify_product_transport(
    metadata: &ApprovedProviderMetadata,
    transport: ProfileSetupTransport,
) -> Result<(), ActivationError> {
    match transport {
        ProfileSetupTransport::PublicHttps => {
            Endpoint::https(metadata.destination()).map_err(ActivationError::Endpoint)?;
        }
        ProfileSetupTransport::LocalLoopbackAnonymous => {
            if !metadata.matches_local_anonymous() {
                return Err(ActivationError::BindingMismatch);
            }
        }
    }
    Ok(())
}

#[cfg(feature = "native-worker")]
fn activate_current_profile_worker_inner(
    actor: Arc<CatalogActor>,
    expected_catalog_revision: u64,
    version: ProviderVersion,
    credential: ActivationCredential,
    timeouts: Timeouts,
    purge: Option<Arc<RwLock<PurgeSettings>>>,
    setup_transport: Option<ProfileSetupTransport>,
) -> Result<ActivatedProfileWorker, ActivationError> {
    if !actor.snapshot()?.capabilities.runtime {
        return Err(ActivationError::Worker(WorkerError::RuntimeDisabled));
    }
    validate_worker_timeouts(timeouts).map_err(ActivationError::Worker)?;
    // The actor retains the original HostProfile lease. Both metadata
    // reads are exact revision/state operations on that same sole writer.
    let metadata = actor.enabled_provider_metadata(expected_catalog_revision, version)?;
    if let Some(transport) = setup_transport {
        verify_product_transport(&metadata, transport)?;
    }
    let (registry, summary) = prepare_registry(&metadata, version, credential)?;
    let receipt = actor.activate_provider_profile(expected_catalog_revision, version)?;
    verify_receipt(expected_catalog_revision, summary.version, receipt)?;
    let current = actor.enabled_provider_metadata(receipt.catalog_revision, receipt.version)?;
    verify_metadata(&metadata, &current)?;
    if let Some(transport) = setup_transport {
        verify_product_transport(&current, transport)?;
    }
    // A lost activation acknowledgement or worker startup failure never
    // causes an activation retry or a recovered key; reconcile metadata.
    #[cfg(feature = "native-project-tool-evidence")]
    let project_authority = setup_transport
        .map(|transport| {
            crate::project_evidence::ProjectProviderAuthority::bind(
                &registry,
                receipt.catalog_revision,
                receipt.version,
                &current,
                transport,
            )
            .map_err(|_| ActivationError::BindingMismatch)
        })
        .transpose()?;
    let generation = PersistedGeneration {
        catalog_revision: receipt.catalog_revision,
        version: receipt.version,
        #[cfg(feature = "native-project-tool-evidence")]
        project_authority,
    };
    let worker = match purge {
        Some(purge) => NativeRuntimeWorker::start_persisted_with_purge(
            actor, registry, timeouts, generation, purge,
        ),
        None => NativeRuntimeWorker::start_persisted(actor, registry, timeouts, generation),
    }
    .map_err(ActivationError::Worker)?;
    Ok(ActivatedProfileWorker {
        worker,
        summary,
        catalog_revision: receipt.catalog_revision,
        setup_transport,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_host::HostProfile;
    use pixh_provider::profile::CredentialError;
    use pixh_provider::registry::{Operation, execution::ExecutionErrorKind};
    use pixh_store::{HostAuthority, HostCapabilities, HostService};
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
    #[cfg(feature = "native-worker")]
    #[test]
    fn explicit_local_worker_transport_rejects_cross_mode_and_key_before_activation() {
        let scratch = Scratch::new();
        let listener = listener();
        let url = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let actor = Arc::new(
            CatalogActor::open(
                HostProfile::open(&scratch.app()).unwrap(),
                HostCapabilities::default(),
            )
            .unwrap(),
        );
        actor.enable_model_runtime(0).unwrap();
        let created = actor
            .create_provider_profile(
                0,
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(&url, "fixture-model")
                    .unwrap(),
            )
            .unwrap();
        let enabled = actor
            .set_provider_profile_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        let timeout = Timeouts {
            connect: std::time::Duration::from_secs(1),
            idle: std::time::Duration::from_secs(2),
            overall: std::time::Duration::from_secs(3),
        };
        let purge = Arc::new(RwLock::new(PurgeSettings::default()));
        let activate = |credential, mode| {
            activate_current_profile_worker_for_transport_with_purge(
                actor.clone(),
                2,
                enabled.version,
                credential,
                timeout,
                purge.clone(),
                mode,
            )
        };
        assert!(matches!(
            activate(absent(), ProfileSetupTransport::PublicHttps),
            Err(ActivationError::Endpoint(_))
        ));
        assert!(matches!(
            activate(
                key("synthetic-fixture"),
                ProfileSetupTransport::LocalLoopbackAnonymous
            ),
            Err(ActivationError::Registry(_))
        ));
        assert_eq!(actor.provider_snapshot().unwrap().revision, 2);
        no_tcp(&listener);
        let worker = activate(absent(), ProfileSetupTransport::LocalLoopbackAnonymous).unwrap();
        assert_eq!(
            worker.setup_transport(),
            Some(ProfileSetupTransport::LocalLoopbackAnonymous)
        );
        assert_eq!(worker.catalog_revision(), 3);
        assert_eq!(worker.profile_version().revision(), 3);
        assert_eq!(
            worker.summary().credential_status,
            CredentialStatus::Anonymous
        );
        no_tcp(&listener);
        worker.shutdown().unwrap();
        let actor = Arc::try_unwrap(actor).ok().unwrap();
        actor.shutdown().unwrap();
        no_tcp(&listener);
    }

    #[cfg(feature = "native-project-tool-evidence")]
    #[test]
    fn native_project_authority_rechecks_exact_actual_durable_generation_without_post() {
        use crate::project_evidence::ProjectProviderAuthority;
        use pixh_store::ProviderProtocol;
        let scratch = Scratch::new();
        let listener = listener();
        let url = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let actor = CatalogActor::open(
            HostProfile::open(&scratch.app()).unwrap(),
            HostCapabilities::default(),
        )
        .unwrap();
        actor.enable_model_runtime(0).unwrap();
        let created = actor
            .create_provider_profile(
                0,
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(&url, "fixture-model")
                    .unwrap(),
            )
            .unwrap();
        assert!(actor.enabled_provider_metadata(1, created.version).is_err());
        let enabled = actor
            .set_provider_profile_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        let metadata = actor.enabled_provider_metadata(2, enabled.version).unwrap();
        let (registry, summary) = prepare_registry(&metadata, enabled.version, absent()).unwrap();
        let (foreign, foreign_summary) =
            prepare_registry(&metadata, enabled.version, absent()).unwrap();
        assert_eq!(summary, foreign_summary);
        let receipt = actor.activate_provider_profile(2, enabled.version).unwrap();
        verify_receipt(2, summary.version, receipt).unwrap();
        let current = actor
            .enabled_provider_metadata(receipt.catalog_revision, receipt.version)
            .unwrap();
        verify_metadata(&metadata, &current).unwrap();
        assert_eq!(current.protocol(), ProviderProtocol::OpenAiChatCompletions);
        let policy = ProfileSetupTransport::LocalLoopbackAnonymous;
        let authority = ProjectProviderAuthority::bind(
            &registry,
            receipt.catalog_revision,
            receipt.version,
            &current,
            policy,
        )
        .unwrap();
        authority.verify_current(&actor, &registry).unwrap();
        assert!(authority.verify_current(&actor, &foreign).is_err());
        assert!(
            ProjectProviderAuthority::bind(
                &registry,
                receipt.catalog_revision,
                receipt.version,
                &current,
                ProfileSetupTransport::PublicHttps
            )
            .is_err()
        );
        let wrong = ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
            &format!("http://{}/v1/other", listener.local_addr().unwrap()),
            "fixture-model",
        )
        .unwrap();
        assert!(
            ProjectProviderAuthority::bind(
                &registry,
                receipt.catalog_revision,
                receipt.version,
                &wrong,
                policy
            )
            .is_err()
        );
        let wrong_mode = ApprovedProviderMetadata::confirmed_by_host(
            &url,
            "fixture-model",
            ProfileMode::BearerRequired,
        )
        .unwrap();
        assert!(
            ProjectProviderAuthority::bind(
                &registry,
                receipt.catalog_revision,
                receipt.version,
                &wrong_mode,
                policy
            )
            .is_err()
        );
        assert!(
            ProjectProviderAuthority::bind(
                &registry,
                receipt.catalog_revision,
                enabled.version,
                &current,
                policy
            )
            .is_err()
        );
        no_tcp(&listener);
        actor
            .set_provider_profile_state(
                receipt.catalog_revision,
                receipt.version,
                ProfileState::Disabled,
            )
            .unwrap();
        assert!(authority.verify_current(&actor, &registry).is_err());
        actor.shutdown().unwrap();
        no_tcp(&listener);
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
