//! Explicit product-only model setup and execution adapter. One catalog actor
//! owns the whole profile; secrets are move-only and volatile. No automatic
//! activation, migration, retries, or renderer-supplied consent.
// Explicit file-relative paths keep this same module usable by the
// ordinary product and by the separately scoped private native rehearsal.
#[cfg(feature = "native-model-discovery")]
#[path = "model_host/discovery.rs"]
pub(crate) mod discovery;
#[cfg(all(feature = "native-project-storage-migration", target_os = "linux"))]
#[allow(dead_code)] // No IPC/capability wired until native migration-only lifecycle verification.
#[path = "model_host/project_storage_migration.rs"]
pub(crate) mod project_storage_migration;
#[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
#[path = "model_host/project_worker_host.rs"]
pub(crate) mod project_worker_host;
#[cfg(feature = "native-anthropic-model-runtime")]
#[path = "model_host/protocol_host.rs"]
pub(crate) mod protocol_host;
#[cfg(feature = "native-team-execution-product")]
#[path = "model_host/team_execution_host.rs"]
pub(crate) mod team_execution_host;
#[cfg(feature = "native-team-product")]
#[path = "model_host/team_host.rs"]
pub(crate) mod team_host;

use crate::{
    host::{MAX_REVISION, NativeHost, id, scope},
    native_consent::{self, ConsentDisplay, ConsentText, DestinationPolicy, NativeDecision},
    native_origin::allowed_main,
};
use pixh_core::{RunId, RunKey, RunPhase};
use pixh_provider::{
    profile::{AuthenticationMode, CredentialStatus},
    registry::{ActivationCredential, ProfileSetupDraft, ProfileSetupTransport},
    transport::Timeouts,
};
use pixh_runtime::{
    RuntimeError,
    profile_activation::{
        ActivatedProfileWorker, ActivationError,
        activate_current_profile_worker_for_transport_with_purge,
    },
    worker::{RunTicket, WorkerError},
};
use pixh_store::{
    ApprovedProviderMetadata, CatalogActor, Disposition, ModelEndReason,
    PriorModelRecoveryCandidate, ProfileMode, ProfileState, ProviderSnapshot, ProviderTransport,
    ProviderVersion, RequestId, StoreError, TranscriptScope, purge::PurgeSettings,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tauri::{
    State, WebviewWindow,
    ipc::{InvokeBody, Request},
};

const REFUSED: &str = "native model request refused";
const UNKNOWN: &str = "native model outcome unknown; refresh state";
const UNAVAILABLE: &str = "native model runtime unavailable";
const MAX_PURGE_FILE_BYTES: usize = 256 * 1024;

#[derive(Default)]
struct Session {
    worker: Option<ActivatedProfileWorker>,
    active_ticket: Option<RunTicket>,
    #[cfg(feature = "native-anthropic-model-runtime")]
    protocol: protocol_host::ProtocolSession,
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    project_active: Option<project_worker_host::ActiveProjectTask>,
    // An unconfirmed admission/configuration must not be replaced/replayed
    // by a subsequent renderer operation in this session.
    uncertain: bool,
    // Only this exact positive durable profile state can settle an ambiguous
    // lifecycle acknowledgement. No other uncertainty is cleared by a read.
    profile_change_unknown: Option<ProviderSnapshot>,
    // A failed recovery receipt can still represent a committed closure.
    // Keep the exact old identity until read-only proof of that closure,
    // never resend the native action to resolve an unknown result.
    recovery_unknown: Option<PriorModelRecoveryCandidate>,
}
pub(crate) struct ModelHost {
    actor: RwLock<Option<Arc<CatalogActor>>>,
    session: Mutex<Session>,
    closing: AtomicBool,
    #[cfg(feature = "native-anthropic-model-runtime")]
    protocol_storage: AtomicBool,
    purge: Arc<RwLock<PurgeSettings>>,
    purge_path: PathBuf,
}
impl ModelHost {
    pub(crate) fn new(actor: Arc<CatalogActor>, purge_path: PathBuf) -> Self {
        let purge = load_purge(&purge_path);
        Self {
            actor: RwLock::new(Some(actor)),
            session: Mutex::new(Session::default()),
            closing: AtomicBool::new(false),
            #[cfg(feature = "native-anthropic-model-runtime")]
            protocol_storage: AtomicBool::new(false),
            purge: Arc::new(RwLock::new(purge)),
            purge_path,
        }
    }
    pub(crate) fn legacy_model_available(&self) -> bool {
        #[cfg(feature = "native-anthropic-model-runtime")]
        if self.protocol_storage.load(Ordering::Acquire) {
            return false;
        }
        true
    }
    #[cfg(feature = "native-anthropic-model-runtime")]
    pub(crate) fn mark_protocol_storage(&self) {
        self.protocol_storage.store(true, Ordering::Release);
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Session>, &'static str> {
        if self.closing.load(Ordering::Acquire) || !self.legacy_model_available() {
            return Err(UNAVAILABLE);
        }
        let state = self.session.try_lock().map_err(|_| UNAVAILABLE)?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        if state.project_active.is_some() {
            return Err(UNAVAILABLE);
        }
        if self.closing.load(Ordering::Acquire) || !self.legacy_model_available() {
            return Err(UNAVAILABLE);
        }
        Ok(state)
    }
    /// Reject new native work and late consent before requesting UI exit.
    /// This only marks closing: the run-loop owner still joins the worker
    /// and catalog outside the native UI callback.
    pub(crate) fn begin_shutdown(&self) -> bool {
        !self.closing.swap(true, Ordering::AcqRel)
    }

    fn require_open(&self) -> Result<(), &'static str> {
        if self.closing.load(Ordering::Acquire) {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    /// A positive dialog reply may have arrived just before the renderer
    /// closed. Recheck at the handoff to admission, so a newly closed
    /// owner uses the existing prompt-dismissal path instead. This isn't
    /// an atomic dispatch fence: previously accepted work can still settle.
    fn affirmative_while_open(
        &self,
        decision: Result<bool, &'static str>,
    ) -> Result<bool, &'static str> {
        let approved = decision?;
        if approved {
            self.require_open()?;
        }
        Ok(approved)
    }

    pub(crate) fn shutdown(&self) -> Result<(), &'static str> {
        self.begin_shutdown();
        let mut session = self.session.lock().map_err(|_| UNAVAILABLE)?;
        session.active_ticket = None;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        if let Some(active) = session.project_active.take() {
            active.cancel();
        }
        let worker_closed = session
            .worker
            .take()
            .is_none_or(|worker| worker.shutdown().is_ok());
        #[cfg(feature = "native-anthropic-model-runtime")]
        let worker_closed = session.protocol.stop().is_ok() && worker_closed;
        // No retained managed clone has independent catalog ownership.
        // Wait for in-flight ordinary read guards, revoke the sole actor,
        // and join it only after the model worker's actual thread join.
        let actor = self
            .actor
            .write()
            .map_err(|_| UNAVAILABLE)?
            .take()
            .ok_or(UNAVAILABLE)?;
        let actor = Arc::try_unwrap(actor).map_err(|_| UNKNOWN)?;
        let catalog_closed = actor.shutdown().is_ok();
        if worker_closed && catalog_closed {
            Ok(())
        } else {
            Err(UNKNOWN)
        }
    }
    fn actor(
        &self,
    ) -> Result<std::sync::RwLockReadGuard<'_, Option<Arc<CatalogActor>>>, &'static str> {
        if self.closing.load(Ordering::Acquire) {
            return Err(UNAVAILABLE);
        }
        let owned = self.actor.read().map_err(|_| UNAVAILABLE)?;
        if self.closing.load(Ordering::Acquire) || owned.is_none() {
            return Err(UNAVAILABLE);
        }
        Ok(owned)
    }
    pub(crate) fn with_catalog<T>(
        &self,
        operation: impl FnOnce(&CatalogActor) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let owned = self.actor()?;
        operation(owned.as_deref().ok_or(UNAVAILABLE)?)
    }
    pub(crate) fn body_storage(&self) -> Result<bool, &'static str> {
        self.with_catalog(|actor| {
            actor
                .model_runtime_setup_state()
                .map(|state| state.body_storage)
                .map_err(|_| UNAVAILABLE)
        })
    }
    #[cfg(test)]
    pub(crate) fn runtime_enabled(&self) -> Result<bool, &'static str> {
        if self.closing.load(Ordering::Acquire) {
            return Err(UNAVAILABLE);
        }
        self.with_catalog(|actor| {
            let state = actor.model_runtime_setup_state().map_err(|_| UNAVAILABLE)?;
            Ok(state.runtime_enabled && state.body_storage)
        })
    }
    fn decision(&self, window: &WebviewWindow, text: ConsentText) -> Result<bool, &'static str> {
        if self.closing.load(Ordering::Acquire) || !allowed_main(window) {
            return Err(REFUSED);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        native_consent::request_dialog(
            window,
            text,
            allowed_main,
            Box::new(move |decision| {
                let _ = tx.send(decision);
            }),
        );
        // Runs only on spawn_blocking, never the native UI thread. A late or
        // lost decision cannot trigger a new action after the owner closes.
        let deadline = Instant::now() + Duration::from_secs(80);
        loop {
            if self.closing.load(Ordering::Acquire) || Instant::now() >= deadline {
                return Err(UNAVAILABLE);
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(NativeDecision::Approved)
                    if !self.closing.load(Ordering::Acquire) && allowed_main(window) =>
                {
                    return Ok(true);
                }
                Ok(NativeDecision::Denied) => return Ok(false),
                Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err(UNAVAILABLE),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    fn project_runtime_enable_preflight(
        actor: &CatalogActor,
        expected: u64,
    ) -> Result<(), &'static str> {
        match actor.project_product_policy(expected) {
            // Not the actual retained ProjectInitial mode. Preserve the
            // existing ordinary enable path.
            Err(StoreError::CapabilitiesDisabled) => Ok(()),
            Err(StoreError::RevisionConflict) => Err(REFUSED),
            Err(_) => Err(UNAVAILABLE),
            Ok(policy) => {
                let setup = actor
                    .team_execution_setup_state()
                    .map_err(|_| UNAVAILABLE)?;
                if policy.revision != expected
                    || !policy.run_idle
                    || setup.revision != expected
                    || !setup.team_enabled
                    || !setup.execution_storage
                    || !setup.execution_enabled
                    || setup.runtime_enabled
                {
                    return Err(REFUSED);
                }
                Ok(())
            }
        }
    }

    fn enable(&self, window: &WebviewWindow, expected: u64) -> Result<Value, &'static str> {
        safe_revision(expected)?;
        let session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() || session.worker.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let before = actor.model_runtime_setup_state().map_err(|_| UNAVAILABLE)?;
        if before.revision != expected || before.runtime_enabled {
            return Err(REFUSED);
        }
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        Self::project_runtime_enable_preflight(actor, expected)?;
        if !self.decision(window, ConsentText::enable(before.body_storage, expected))? {
            return Ok(
                json!({"status":"denied","revision":before.revision,"transcriptBody":before.body_storage}),
            );
        }
        self.require_open()?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        Self::project_runtime_enable_preflight(actor, expected)?;
        let after = actor.enable_model_runtime(expected).map_err(|_| UNKNOWN)?;
        if after.revision != expected || !after.runtime_enabled || !after.body_storage {
            return Err(UNKNOWN);
        }
        Ok(json!({"status":"enabled", "revision":after.revision, "transcriptBody":true}))
    }
    fn profiles(&self) -> Result<Value, &'static str> {
        let mut session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let state = actor.model_runtime_setup_state().map_err(|_| UNAVAILABLE)?;
        // Report sticky native session uncertainty, not a guess derived from
        // whether a saved profile or active key is visible. Prior-session
        // recovery has its own exact durable readback and is not this signal.
        // Do not open/create the provider metadata DB as a side effect of
        // ordinary startup or a disabled settings read.
        if !state.runtime_enabled {
            return Ok(
                json!({"runtimeEnabled":false, "transcriptBody":state.body_storage,
                "sessionUncertain":session.uncertain,
                "catalogRevision":null, "profiles":[], "activeProfileId":null, "activeProfileRevision":null}),
            );
        }
        if !state.body_storage {
            return Err(UNAVAILABLE);
        }
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        let (snapshot, project_eligible) = match actor
            .project_reactivation_snapshot(state.revision)
            .map_err(|_| UNAVAILABLE)?
        {
            Some(view) => (view.snapshot, Some(view.eligible)),
            None => (actor.provider_snapshot().map_err(|_| UNAVAILABLE)?, None),
        };
        #[cfg(not(all(target_os = "linux", feature = "native-project-worker-product")))]
        let snapshot = actor.provider_snapshot().map_err(|_| UNAVAILABLE)?;
        safe_revision(snapshot.revision)?;
        if session.uncertain
            && session.worker.is_none()
            && session.recovery_unknown.is_none()
            && session.profile_change_unknown.as_ref() == Some(&snapshot)
        {
            session.profile_change_unknown = None;
            session.uncertain = false;
        }
        let active = session.worker.as_ref().map(|worker| worker.summary());
        let active_version = active.map(|s| s.version);
        let mut profiles = Vec::with_capacity(snapshot.profiles.len());
        let mut found_active = false;
        for row in snapshot.profiles {
            safe_revision(row.version.revision)?;
            let credential_status = if let Some(active) = active.filter(|s| {
                s.version.id().get() == row.version.id
                    && s.version.revision() == row.version.revision
            }) {
                if row.state != ProfileState::Enabled || active.model.as_str() != row.model {
                    return Err(UNKNOWN);
                }
                // The stored eligibility and exact successfully activated
                // transport are independent of renderer input or URL suffix.
                let worker = session.worker.as_ref().ok_or(UNKNOWN)?;
                if worker.setup_transport().is_none()
                    || worker.setup_transport() != setup_transport_for(row.transport)
                {
                    return Err(UNKNOWN);
                }
                found_active = true;
                match active.credential_status {
                    CredentialStatus::Anonymous => "anonymous",
                    CredentialStatus::Missing => "missing",
                    CredentialStatus::Ready => "ready",
                }
            } else {
                "missing"
            };
            let wire = json!({"id":row.version.id.to_string(), "revision":row.version.revision,
                "model":row.model, "mode":mode_name(row.mode), "state":state_name(row.state), "credentialStatus":credential_status,
                "transport":transport_name(row.transport)});
            #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
            let wire = {
                let mut wire = wire;
                if let Some(eligible) = &project_eligible {
                    wire["projectReactivationEligible"] = json!(eligible.contains(&row.version));
                }
                wire
            };
            profiles.push(wire);
        }
        if active_version.is_some() && !found_active {
            return Err(UNKNOWN);
        }
        Ok(
            json!({"runtimeEnabled":true, "transcriptBody":true, "catalogRevision":snapshot.revision,
            "sessionUncertain":session.uncertain,
            "profiles":profiles, "activeProfileId":active_version.map(|v|v.id().get().to_string()),
            "activeProfileRevision":active_version.map(|v|v.revision())}),
        )
    }

    fn get_purge(&self) -> Result<Value, &'static str> {
        let settings = self.purge.read().map_err(|_| UNAVAILABLE)?.clone();
        Ok(json!({"settings": settings}))
    }

    fn set_purge(&self, settings: PurgeSettings) -> Result<Value, &'static str> {
        let settings = settings.normalized().map_err(|_| REFUSED)?;
        let mut current = self.purge.write().map_err(|_| UNAVAILABLE)?;
        save_purge(&self.purge_path, &settings).map_err(|_| UNAVAILABLE)?;
        *current = settings.clone();
        Ok(json!({"settings": settings}))
    }
    fn guard_change(
        actor: &CatalogActor,
        session: &Session,
        expected: u64,
    ) -> Result<ProviderSnapshot, &'static str> {
        safe_revision(expected)?;
        if session.uncertain
            || !actor
                .model_runtime_setup_state()
                .map_err(|_| UNAVAILABLE)?
                .runtime_enabled
        {
            return Err(REFUSED);
        }
        let snapshot = actor.provider_snapshot().map_err(|_| UNAVAILABLE)?;
        if snapshot.revision != expected {
            return Err(REFUSED);
        }
        let catalog = actor.snapshot().map_err(|_| UNAVAILABLE)?;
        // Local queued work does not represent a model execution. Do not
        // replace any owned running/uncertain/stopping execution.
        if catalog
            .runs
            .iter()
            .any(|run| matches!(run.phase, "dispatch-uncertain" | "running" | "stopping"))
        {
            return Err(REFUSED);
        }
        Ok(snapshot)
    }
    fn stop_worker(session: &mut Session) -> Result<(), &'static str> {
        session.active_ticket = None;
        if let Some(worker) = session.worker.take()
            && worker.shutdown().is_err()
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(())
    }
    fn activate(
        actor: &Arc<CatalogActor>,
        session: &mut Session,
        expected: u64,
        version: ProviderVersion,
        credential: ActivationCredential,
        purge: Arc<RwLock<PurgeSettings>>,
        transport: ProfileSetupTransport,
    ) -> Result<Value, &'static str> {
        // Worker currently admits a 30-second overall bound. Do not silently
        // use the provider's longer default or loosen tested shutdown bounds.
        let timeouts = Timeouts {
            connect: Duration::from_secs(10),
            idle: Duration::from_secs(20),
            overall: Duration::from_secs(30),
        };
        let worker = match activate_current_profile_worker_for_transport_with_purge(
            actor.clone(),
            expected,
            version,
            credential,
            timeouts,
            purge,
            transport,
        ) {
            Ok(worker) => worker,
            Err(error) => {
                if matches!(
                    error,
                    ActivationError::Store(StoreError::OutcomeUnknown)
                        | ActivationError::BindingMismatch
                        | ActivationError::Worker(_)
                ) {
                    session.uncertain = true;
                }
                return Err(UNKNOWN);
            }
        };
        let active = worker.profile_version();
        let revision = worker.catalog_revision();
        if revision != expected.checked_add(1).ok_or(UNKNOWN)?
            || active.id().get() != version.id
            || active.revision() != version.revision.checked_add(1).ok_or(UNKNOWN)?
            || revision > MAX_REVISION
            || active.revision() > MAX_REVISION
            || worker.setup_transport() != Some(transport)
        {
            worker.shutdown().map_err(|_| UNKNOWN)?;
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        session.worker = Some(worker);
        Ok(json!({"status":"activated", "catalogRevision":revision,
            "profileId":active.id().get().to_string(), "profileRevision":active.revision()}))
    }
    fn list_models(
        &self,
        window: &WebviewWindow,
        payload: ListingPayload,
    ) -> Result<Value, &'static str> {
        use pixh_provider::registry::model_listing::ModelListing;
        let expected = payload.expected_catalog_revision;
        let session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        Self::guard_change(actor, &session, expected)?;
        let query = ModelListing::review(
            &payload.endpoint,
            &payload.listing,
            payload.transport.into(),
            payload.credential.0,
        )
        .ok_or(REFUSED)?;
        let text = ConsentText::listing(&query).ok_or(REFUSED)?;
        if !self.decision(window, text)? {
            return Ok(json!({"status":"denied"}));
        }
        Self::guard_change(actor, &session, expected)?;
        self.require_open()?;
        let ids = tauri::async_runtime::block_on(query.fetch_after_native_approval())
            .ok_or(UNAVAILABLE)?;
        self.require_open()?;
        Self::guard_change(actor, &session, expected)?;
        let models: Vec<_> = ids.iter().map(|id| id.as_str()).collect();
        Ok(json!({"status":"listed","models": models}))
    }
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    fn project_profile_preflight(
        actor: &CatalogActor,
        existing: Option<(u64, ProviderVersion)>,
    ) -> Result<(), &'static str> {
        let revision = actor.snapshot().map_err(|_| UNAVAILABLE)?.revision;
        match actor.project_product_policy(revision) {
            Ok(policy) if policy.setup_allowed => Ok(()),
            Ok(_) => {
                let (expected, version) = existing.ok_or(REFUSED)?;
                actor
                    .check_project_existing_reactivation(expected, version)
                    .map_err(|_| REFUSED)
            }
            // This exact actor method returns CapabilitiesDisabled only
            // when the retained storage mode is not ProjectInitial.
            Err(StoreError::CapabilitiesDisabled) => Ok(()),
            Err(_) => Err(UNAVAILABLE),
        }
    }

    fn create(
        &self,
        window: &WebviewWindow,
        payload: CreatePayload,
    ) -> Result<Value, &'static str> {
        let expected = payload.expected_catalog_revision;
        let mode: ProfileMode = payload.mode.into();
        let transport = payload.transport.into();
        let mut session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        safe_revision(expected.checked_add(3).ok_or(REFUSED)?)?;
        Self::guard_change(actor, &session, expected)?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        Self::project_profile_preflight(actor, None)?;
        let draft = setup_draft(
            &payload.endpoint,
            &payload.model,
            mode,
            payload.credential.0,
            transport,
        )?;
        let text = ConsentText::setup(draft.display(), false).ok_or(REFUSED)?;
        if !self.decision(window, text)? {
            return Ok(json!({"status":"denied"}));
        }
        Self::guard_change(actor, &session, expected)?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        Self::project_profile_preflight(actor, None)?;
        // Validate both durable grammar and credential before replacing the
        // old worker. Consume the exact draft only after actual approval.
        let approved = draft.into_parts_after_native_approval();
        let view = approved.display();
        let metadata = match transport {
            ProfileSetupTransport::PublicHttps => ApprovedProviderMetadata::confirmed_by_host(
                view.canonical_destination(),
                view.model(),
                mode,
            ),
            ProfileSetupTransport::LocalLoopbackAnonymous => {
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                    view.canonical_destination(),
                    view.model(),
                )
            }
        }
        .map_err(|_| REFUSED)?;
        let (_, credential) = approved.into_activation_parts();
        self.require_open()?;
        Self::stop_worker(&mut session)?;
        self.require_open()?;
        let created = actor
            .create_provider_profile(expected, metadata)
            .map_err(|error| {
                if matches!(error, StoreError::OutcomeUnknown) {
                    session.uncertain = true;
                }
                UNKNOWN
            })?;
        if created.catalog_revision != expected.checked_add(1).ok_or(UNKNOWN)?
            || created.version.revision != 1
            || created.state != ProfileState::Disabled
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        let enabled = actor
            .set_provider_profile_state(
                created.catalog_revision,
                created.version,
                ProfileState::Enabled,
            )
            .map_err(|error| {
                if matches!(error, StoreError::OutcomeUnknown) {
                    session.uncertain = true;
                }
                UNKNOWN
            })?;
        if enabled.catalog_revision != expected.checked_add(2).ok_or(UNKNOWN)?
            || enabled.version.id != created.version.id
            || enabled.version.revision != 2
            || enabled.state != ProfileState::Enabled
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Self::activate(
            actor,
            &mut session,
            enabled.catalog_revision,
            enabled.version,
            credential,
            self.purge.clone(),
            transport,
        )
    }
    fn activate_existing(
        &self,
        window: &WebviewWindow,
        payload: ActivatePayload,
    ) -> Result<Value, &'static str> {
        let expected = payload.expected_catalog_revision;
        let version = provider_version(&payload.profile_id, payload.profile_revision)?;
        let transport = payload.transport.into();
        let mut session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        safe_revision(expected.checked_add(1).ok_or(REFUSED)?)?;
        safe_revision(version.revision.checked_add(1).ok_or(REFUSED)?)?;
        Self::guard_change(actor, &session, expected)?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        Self::project_profile_preflight(actor, Some((expected, version)))?;
        let metadata = actor
            .enabled_provider_metadata(expected, version)
            .map_err(|_| REFUSED)?;
        let draft = setup_draft(
            metadata.destination(),
            metadata.model(),
            metadata.mode(),
            payload.credential.0,
            transport,
        )?;
        let text = ConsentText::setup(draft.display(), true).ok_or(REFUSED)?;
        if !self.decision(window, text)? {
            return Ok(json!({"status":"denied"}));
        }
        Self::guard_change(actor, &session, expected)?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        Self::project_profile_preflight(actor, Some((expected, version)))?;
        let current = actor
            .enabled_provider_metadata(expected, version)
            .map_err(|_| REFUSED)?;
        if current.destination() != metadata.destination()
            || current.model() != metadata.model()
            || current.mode() != metadata.mode()
        {
            return Err(REFUSED);
        }
        let (_, credential) = draft
            .into_parts_after_native_approval()
            .into_activation_parts();
        self.require_open()?;
        Self::stop_worker(&mut session)?;
        self.require_open()?;
        Self::activate(
            actor,
            &mut session,
            expected,
            version,
            credential,
            self.purge.clone(),
            transport,
        )
    }
    // A disconnected provider is still saved but has no active session or
    // credential. Re-activation requires a new setup approval and key input.
    fn disconnect_target(
        actor: &CatalogActor,
        session: &Session,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<String, &'static str> {
        Self::guard_change(actor, session, expected)?;
        if session.recovery_unknown.is_some() {
            return Err(REFUSED);
        }
        let worker = session.worker.as_ref().ok_or(REFUSED)?;
        let active = worker.profile_version();
        if active.id().get() != version.id
            || active.revision() != version.revision
            || worker.catalog_revision() != expected
        {
            return Err(REFUSED);
        }
        let metadata = actor
            .enabled_provider_metadata(expected, version)
            .map_err(|_| REFUSED)?;
        if metadata.model() != worker.summary().model.as_str() {
            return Err(UNKNOWN);
        }
        Ok(metadata.model().to_owned())
    }

    fn disconnect_after_approval(
        actor: &CatalogActor,
        session: &mut Session,
        expected: u64,
        version: ProviderVersion,
        approved_model: &str,
    ) -> Result<Value, &'static str> {
        // The exact target is rechecked after the native dialog. No mutation
        // of the durable provider catalog and no provider request is issued.
        if Self::disconnect_target(actor, session, expected, version)? != approved_model {
            return Err(REFUSED);
        }
        Self::stop_worker(session)?;
        // The joined worker drops its owned registry and zeroizing key. Do
        // not claim durable metadata vanished; read-only confirmation keeps
        // the same profile and catalog revision available for reactivation.
        let current = actor.enabled_provider_metadata(expected, version);
        if !current.is_ok_and(|metadata| metadata.model() == approved_model) {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(json!({"status":"disconnected", "catalogRevision":expected,
            "profileId":version.id.to_string(), "profileRevision":version.revision}))
    }

    fn disconnect(
        &self,
        window: &WebviewWindow,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<Value, &'static str> {
        let mut session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let model = Self::disconnect_target(actor, &session, expected, version)?;
        let text = ConsentText::disconnect(version.id, version.revision, expected, &model)
            .ok_or(REFUSED)?;
        if !self.decision(window, text)? {
            return Ok(json!({"status":"denied"}));
        }
        self.require_open()?;
        Self::disconnect_after_approval(actor, &mut session, expected, version, &model)
    }

    fn profile_state_scope(
        actor: &CatalogActor,
        session: &Session,
        expected: u64,
    ) -> Result<ProviderSnapshot, &'static str> {
        if session.recovery_unknown.is_some() || session.profile_change_unknown.is_some() {
            return Err(REFUSED);
        }
        let snapshot = Self::guard_change(actor, session, expected)?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        Self::project_profile_preflight(actor, None)?;
        if let Some(worker) = session.worker.as_ref() {
            let active = worker.profile_version();
            let version = ProviderVersion {
                id: active.id().get(),
                revision: active.revision(),
            };
            if worker.catalog_revision() != expected
                || !snapshot.profiles.iter().any(|row| {
                    row.version == version
                        && row.state == ProfileState::Enabled
                        && row.model == worker.summary().model.as_str()
                        && worker.setup_transport().is_some()
                        && worker.setup_transport() == setup_transport_for(row.transport)
                })
            {
                return Err(REFUSED);
            }
        }
        Ok(snapshot)
    }

    fn change_profile_state(
        &self,
        expected: u64,
        version: ProviderVersion,
        next: ProfileState,
        confirm: impl FnOnce(ConsentText) -> Result<bool, &'static str>,
    ) -> Result<Value, &'static str> {
        safe_revision(expected.checked_add(1).ok_or(REFUSED)?)?;
        safe_revision(version.revision.checked_add(1).ok_or(REFUSED)?)?;
        let mut session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let before = Self::profile_state_scope(actor, &session, expected)?;
        let mut after = before.clone();
        let row = after
            .profiles
            .iter_mut()
            .find(|row| row.version == version)
            .ok_or(REFUSED)?;
        if row.state == ProfileState::Removed || row.state == next {
            return Err(REFUSED);
        }
        let text = ConsentText::provider_state(row, next, expected, session.worker.is_some())
            .ok_or(REFUSED)?;
        row.version.revision += 1;
        row.state = next;
        if next == ProfileState::Removed {
            row.transport = ProviderTransport::Unavailable;
        }
        after.revision += 1;
        let next_version = row.version;
        if !confirm(text)? {
            return Ok(json!({"status":"denied"}));
        }
        if self.closing.load(Ordering::Acquire)
            || Self::profile_state_scope(actor, &session, expected)? != before
        {
            return Err(REFUSED);
        }
        // Every durable profile change advances the catalog generation. Even
        // an unrelated profile invalidates the active worker's exact catalog
        // fence. Retire/join it and drop its credential before the mutation.
        self.require_open()?;
        Self::stop_worker(&mut session)?;
        if self.closing.load(Ordering::Acquire)
            || !Self::profile_state_scope(actor, &session, expected)
                .is_ok_and(|snapshot| snapshot == before)
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        self.require_open()?;
        let receipt = actor.set_provider_profile_state(expected, version, next);
        match receipt {
            Err(
                StoreError::RevisionConflict
                | StoreError::InvalidInput
                | StoreError::CapabilitiesDisabled
                | StoreError::Bound
                | StoreError::QueueFull,
            ) => return Err(REFUSED),
            Ok(receipt)
                if receipt.catalog_revision == after.revision
                    && receipt.version == next_version
                    && receipt.state == next
                    && actor
                        .provider_snapshot()
                        .is_ok_and(|snapshot| snapshot == after) => {}
            _ => {
                session.uncertain = true;
                session.profile_change_unknown = Some(after);
                return Err(UNKNOWN);
            }
        }
        Ok(
            json!({"status":"state-changed","catalogRevision":after.revision,
            "profileId":next_version.id.to_string(),"profileRevision":next_version.revision,
            "state":state_name(next)}),
        )
    }

    fn send(&self, window: &WebviewWindow, payload: SendPayload) -> Result<Value, &'static str> {
        let mut session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        if session.uncertain
            || !actor
                .model_runtime_setup_state()
                .map_err(|_| UNAVAILABLE)?
                .runtime_enabled
        {
            return Err(REFUSED);
        }
        let (workspace, epoch) = scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
        )?;
        let user = request_id(&payload.user_message_id)?;
        let request_scope = TranscriptScope { workspace, epoch };
        if actor
            .read_model_for_user(request_scope, user, payload.expected_revision)
            .map_err(|_| REFUSED)?
            .is_some()
        {
            return Err(REFUSED);
        }
        let version = provider_version(&payload.profile_id, payload.profile_revision)?;
        let worker = session.worker.as_ref().ok_or(REFUSED)?;
        let profile = worker.profile_version();
        if profile.id().get() != version.id || profile.revision() != version.revision {
            return Err(REFUSED);
        }
        let policy = worker_destination_policy(worker)?;
        let handle = worker.handle();
        let prompt = handle
            .preview_consent(request_scope, user, payload.expected_revision, profile)
            .map_err(|_| REFUSED)?;
        let display = prompt.display();
        let profile_id = display.profile.id().get().to_string();
        let text = if policy == DestinationPolicy::LocalLoopbackOnly
            && display.credential_status != CredentialStatus::Anonymous
        {
            None
        } else {
            ConsentText::from_display(
                ConsentDisplay {
                    workspace_id: display.scope.workspace.get(),
                    workspace_epoch: display.scope.epoch.get(),
                    user_message_id: display.user_message.get(),
                    revision: display.revision,
                    profile_id: &profile_id,
                    profile_revision: display.profile.revision(),
                    scheme: &display.scheme,
                    host: &display.host,
                    port: display.port,
                    path: &display.path,
                    model: &display.model,
                    message_count: display.message_count,
                    content_bytes: display.content_bytes,
                },
                policy,
            )
        };
        let decision = self.affirmative_while_open(
            text.ok_or(REFUSED)
                .and_then(|text| self.decision(window, text)),
        );
        if !matches!(decision, Ok(true)) {
            handle.dismiss_consent(prompt).map_err(|_| UNKNOWN)?;
            return decision.map(|_| json!({"status":"denied"}));
        }
        let ticket = match handle.approve_consent_by_host(prompt) {
            Ok(ticket) => ticket,
            Err(error) => {
                if admission_not_attempted(actor, request_scope, user, error) {
                    return Ok(json!({"status":"not-attempted"}));
                }
                session.uncertain = true;
                return Err(UNKNOWN);
            }
        };
        let admitted = ticket.admission;
        if admitted.key.workspace != workspace
            || admitted.key.epoch != epoch
            || admitted.user_message != user
            || payload.expected_revision.checked_add(1) != Some(admitted.revision)
            || admitted.revision > MAX_REVISION
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        // Tentative text belongs solely to this exact, freshly admitted ticket.
        // Durable actor readback remains the only completion authority.
        session.active_ticket = Some(ticket);
        Ok(
            json!({"status":"admitted", "runId":admitted.key.run.get().to_string(),
            "userMessageId":user.get().to_string(), "revision":admitted.revision}),
        )
    }
    fn recovery_candidates(&self, payload: RecoveryScopePayload) -> Result<Value, &'static str> {
        let mut session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let (workspace, epoch) = scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
        )?;
        let scope = TranscriptScope { workspace, epoch };
        let candidates =
            checked_recovery_candidates(actor, &session, scope, payload.expected_revision)?;
        // A lost closure receipt can be reconciled only by exact durable
        // readback. This read path never submits or retries a mutation.
        if let Some(prior) = session.recovery_unknown.as_ref()
            && prior.key.workspace == workspace
            && prior.key.epoch == epoch
            && prior.revision < payload.expected_revision
            && prior_closed(actor, prior, payload.expected_revision, &candidates)
        {
            session.recovery_unknown = None;
        }
        let rows: Vec<Value> = candidates
            .iter()
            .map(|candidate| {
                json!({
                    "runId":candidate.key.run.get().to_string(),
                    "userMessageId":candidate.user_message.get().to_string(),
                    "profileId":candidate.profile_id.to_string(),
                    "profileRevision":candidate.profile_revision,
                    "cancelRequested":candidate.cancel_requested
                })
            })
            .collect();
        Ok(
            json!({"workspaceId":payload.workspace_id,"workspaceEpoch":payload.workspace_epoch,
            "revision":payload.expected_revision,"candidates":rows}),
        )
    }

    fn close_prior(
        &self,
        window: &WebviewWindow,
        payload: RecoveryClosePayload,
    ) -> Result<Value, &'static str> {
        let mut session = self.lock()?;
        if session.uncertain || session.recovery_unknown.is_some() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let (workspace, epoch) = scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
        )?;
        let scope = TranscriptScope { workspace, epoch };
        safe_revision(payload.expected_revision.checked_add(1).ok_or(REFUSED)?)?;
        let run = id(&payload.run_id).and_then(RunId::new).ok_or(REFUSED)?;
        let user = request_id(&payload.user_message_id)?;
        let before =
            checked_recovery_candidates(actor, &session, scope, payload.expected_revision)?;
        let prior = before
            .into_iter()
            .find(|candidate| candidate.key.run == run && candidate.user_message == user)
            .ok_or(REFUSED)?;
        // Native dialog contents derive only from the exact durable cohort,
        // not from a renderer-supplied approval or remote result assertion.
        let text = ConsentText::recovery(
            prior.key.workspace.get(),
            prior.key.epoch.get(),
            prior.key.run.get(),
            prior.user_message.get(),
            prior.revision,
        );
        if !self.decision(window, text)? {
            return Ok(json!({"status":"denied","revision":prior.revision}));
        }
        // The session/actor ownership is pinned across the real native
        // dialog, but ordinary workspace actions may have changed revision.
        // Re-read exact scope and identity after affirmative; actor CAS is
        // still mandatory even after this check.
        let current = checked_recovery_candidates(actor, &session, scope, prior.revision)?;
        if !current.contains(&prior) {
            return Err(REFUSED);
        }
        self.require_open()?;
        let receipt = match actor.reconcile_prior_model(scope, prior.revision, run, user) {
            Ok(receipt) => receipt,
            // These actor replies are explicit precondition refusals.
            // Do not turn a known stale/foreign request into a sticky
            // unknown closure; all other failure classes remain uncertain.
            Err(
                StoreError::RevisionConflict
                | StoreError::CapabilitiesDisabled
                | StoreError::InvalidInput
                | StoreError::RequestConflict
                | StoreError::WorkspaceNotFound,
            ) => return Err(REFUSED),
            Err(_) => {
                session.recovery_unknown = Some(prior);
                return Err(UNKNOWN);
            }
        };
        let verified = receipt.disposition == Disposition::Committed
            && receipt.intent.is_none()
            && prior.revision.checked_add(1) == Some(receipt.revision)
            && receipt.revision <= MAX_REVISION
            && checked_recovery_candidates(actor, &session, scope, receipt.revision)
                .is_ok_and(|candidates| prior_closed(actor, &prior, receipt.revision, &candidates));
        if !verified {
            session.recovery_unknown = Some(prior);
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"closed","revision":receipt.revision,"workspaceId":payload.workspace_id,
            "workspaceEpoch":payload.workspace_epoch,"runId":payload.run_id,"userMessageId":payload.user_message_id,
            "termination":"remote-outcome-unknown"}),
        )
    }

    fn status(&self, payload: StatusPayload) -> Result<Value, &'static str> {
        if self.closing.load(Ordering::Acquire) {
            return Err(UNAVAILABLE);
        }
        let (workspace, epoch) = scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
        )?;
        let user = request_id(&payload.user_message_id)?;
        // Optional readback text never changes the result of a durable status read.
        // Keep the established Session-before-actor lock order, without waiting.
        let mut preview_session = self.lock().ok();
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        // One authoritative actor read validates selected scope and revision
        // and returns only this model status. Do not project every retained
        // workspace/run on each streaming poll.
        let Some(read) = actor
            .read_selected_model_for_user(
                TranscriptScope { workspace, epoch },
                user,
                payload.expected_revision,
            )
            .map_err(|error| match error {
                StoreError::RevisionConflict => REFUSED,
                _ => UNAVAILABLE,
            })?
        else {
            return Ok(Value::Null);
        };
        let b = &read.binding;
        if read.revision != payload.expected_revision
            || b.key.workspace != workspace
            || b.key.epoch != epoch
            || b.user_message != user
            || read.run.key != b.key
        {
            return Err(UNKNOWN);
        }
        safe_revision(b.selection.profile_revision)?;
        let mut status = json!({"workspaceId":payload.workspace_id,"workspaceEpoch":payload.workspace_epoch,"userMessageId":payload.user_message_id,
            "runId":b.key.run.get().to_string(),"revision":read.revision,"phase":phase_name(read.run.phase),
            "cancelRequested":read.run.cancel_requested,"termination":read.termination.map(termination_name),
            "resultMessageId":read.run.result_id.map(|id|id.get().to_string()),"profileId":b.selection.profile_id.to_string(),"profileRevision":b.selection.profile_revision});
        if let Some(session) = &mut preview_session
            && session.active_ticket.as_ref().is_some_and(|ticket| {
                ticket.admission.key == b.key && ticket.admission.user_message == user
            })
        {
            if read.run.phase != RunPhase::DispatchUncertain || read.run.cancel_requested {
                session.active_ticket = None;
            } else if !session.uncertain
                && let Some(text) = session.active_ticket.as_ref().and_then(RunTicket::preview)
            {
                status["preview"] = Value::String(text);
            }
        }
        Ok(status)
    }
    fn cancel(&self, payload: CancelPayload) -> Result<Value, &'static str> {
        let session = self.lock()?;
        let (workspace, epoch) = scope(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
        )?;
        let run = id(&payload.run_id).and_then(RunId::new).ok_or(REFUSED)?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let snapshot = actor.snapshot().map_err(|_| UNAVAILABLE)?;
        if snapshot.revision != payload.expected_revision
            || snapshot.selected_workspace_id.as_deref() != Some(payload.workspace_id.as_str())
            || !snapshot.workspaces.iter().any(|w| {
                w.id == payload.workspace_id && w.workspace_epoch == payload.workspace_epoch
            })
        {
            return Err(REFUSED);
        }
        let worker = session.worker.as_ref().ok_or(REFUSED)?;
        let receipt = worker
            .handle()
            .cancel(
                RunKey {
                    workspace,
                    epoch,
                    run,
                },
                payload.expected_revision,
            )
            .map_err(|_| UNKNOWN)?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || payload.expected_revision.checked_add(1) != Some(receipt.revision)
            || receipt.revision > MAX_REVISION
        {
            return Err(UNKNOWN);
        }
        Ok(json!({"status":"requested","revision":receipt.revision}))
    }
}
/// Only the still-disabled ordinary lease may recover its captured prior
/// admissions. An empty selected list is not evidence that other workspaces
/// or ordinary queued jobs are clear; runtime enable retains the global gate.
fn checked_recovery_candidates(
    actor: &CatalogActor,
    session: &Session,
    scope: TranscriptScope,
    expected: u64,
) -> Result<Vec<PriorModelRecoveryCandidate>, &'static str> {
    safe_revision(expected)?;
    if session.worker.is_some() {
        return Err(REFUSED);
    }
    let state = actor.model_runtime_setup_state().map_err(|_| UNAVAILABLE)?;
    if state.runtime_enabled || !state.body_storage || state.revision != expected {
        return Err(REFUSED);
    }
    let candidates = actor
        .prior_model_recovery_candidates(scope, expected)
        .map_err(|_| REFUSED)?;
    if candidates.len() > 10000 {
        return Err(UNKNOWN);
    }
    let mut runs = BTreeSet::new();
    let mut users = BTreeSet::new();
    for prior in &candidates {
        if prior.key.workspace != scope.workspace
            || prior.key.epoch != scope.epoch
            || prior.revision != expected
            || prior.profile_id == 0
            || prior.profile_revision == 0
            || prior.profile_revision > MAX_REVISION
            || !runs.insert(prior.key.run)
            || !users.insert(prior.user_message.get())
        {
            return Err(UNKNOWN);
        }
    }
    Ok(candidates)
}
fn prior_closed(
    actor: &CatalogActor,
    prior: &PriorModelRecoveryCandidate,
    revision: u64,
    candidates: &[PriorModelRecoveryCandidate],
) -> bool {
    if candidates
        .iter()
        .any(|candidate| candidate.key == prior.key || candidate.user_message == prior.user_message)
    {
        return false;
    }
    let scope = TranscriptScope {
        workspace: prior.key.workspace,
        epoch: prior.key.epoch,
    };
    actor
        .read_model_for_user(scope, prior.user_message, revision)
        .is_ok_and(|result| {
            result.is_some_and(|read| {
                read.revision == revision
                    && read.binding.key == prior.key
                    && read.binding.user_message == prior.user_message
                    && read.binding.selection.profile_id == prior.profile_id
                    && read.binding.selection.profile_revision == prior.profile_revision
                    && read.run.key == prior.key
                    && read.run.phase == RunPhase::Closed
                    && read.run.closed_by == Some(pixh_core::ClosedBy::ConfirmedExit)
                    && read.run.result_id.is_none()
                    && read.run.cancel_requested == prior.cancel_requested
                    && read.termination == Some(ModelEndReason::RemoteOutcomeUnknown)
            })
        })
}
fn safe_revision(value: u64) -> Result<(), &'static str> {
    if value > MAX_REVISION {
        Err(REFUSED)
    } else {
        Ok(())
    }
}
fn request_id(value: &str) -> Result<RequestId, &'static str> {
    id(value).and_then(RequestId::new).ok_or(REFUSED)
}
fn provider_version(value: &str, revision: u64) -> Result<ProviderVersion, &'static str> {
    safe_revision(revision)?;
    if revision == 0 {
        return Err(REFUSED);
    }
    Ok(ProviderVersion {
        id: id(value).ok_or(REFUSED)?,
        revision,
    })
}
fn mode_name(mode: ProfileMode) -> &'static str {
    match mode {
        ProfileMode::Anonymous => "anonymous",
        ProfileMode::BearerRequired => "bearer-required",
    }
}
fn state_name(state: ProfileState) -> &'static str {
    match state {
        ProfileState::Enabled => "enabled",
        ProfileState::Disabled => "disabled",
        ProfileState::Removed => "removed",
    }
}
fn phase_name(phase: RunPhase) -> &'static str {
    match phase {
        RunPhase::Queued => "queued",
        RunPhase::DispatchUncertain => "dispatch-uncertain",
        RunPhase::Running => "running",
        RunPhase::Stopping => "stopping",
        RunPhase::Closed => "closed",
    }
}
fn termination_name(reason: ModelEndReason) -> &'static str {
    match reason {
        ModelEndReason::NotAttempted => "not-attempted",
        ModelEndReason::RemoteOutcomeUnknown => "remote-outcome-unknown",
    }
}
fn setup_transport_for(transport: ProviderTransport) -> Option<ProfileSetupTransport> {
    match transport {
        ProviderTransport::PublicHttps => Some(ProfileSetupTransport::PublicHttps),
        ProviderTransport::LocalLoopbackAnonymous => {
            Some(ProfileSetupTransport::LocalLoopbackAnonymous)
        }
        ProviderTransport::Unavailable => None,
    }
}
fn transport_name(transport: ProviderTransport) -> &'static str {
    match transport {
        ProviderTransport::PublicHttps => "public-https",
        ProviderTransport::LocalLoopbackAnonymous => "local-loopback-anonymous",
        ProviderTransport::Unavailable => "unavailable",
    }
}
fn worker_destination_policy(
    worker: &ActivatedProfileWorker,
) -> Result<DestinationPolicy, &'static str> {
    match worker.setup_transport() {
        Some(ProfileSetupTransport::PublicHttps) => Ok(DestinationPolicy::HttpsOnly),
        Some(ProfileSetupTransport::LocalLoopbackAnonymous)
            if worker.summary().credential_status == CredentialStatus::Anonymous =>
        {
            Ok(DestinationPolicy::LocalLoopbackOnly)
        }
        _ => Err(REFUSED),
    }
}
fn setup_draft(
    endpoint: &str,
    model: &str,
    mode: ProfileMode,
    credential: ActivationCredential,
    transport: ProfileSetupTransport,
) -> Result<ProfileSetupDraft, &'static str> {
    if transport == ProfileSetupTransport::LocalLoopbackAnonymous {
        if mode != ProfileMode::Anonymous {
            return Err(REFUSED);
        }
        return ProfileSetupDraft::local_anonymous_with_credential(endpoint, model, credential)
            .map_err(|_| REFUSED);
    }
    let mode = match mode {
        ProfileMode::Anonymous => AuthenticationMode::Anonymous,
        ProfileMode::BearerRequired => AuthenticationMode::BearerRequired,
    };
    ProfileSetupDraft::https_with_credential(endpoint, model, mode, credential).map_err(|_| REFUSED)
}

fn load_purge(path: &Path) -> PurgeSettings {
    let Ok(meta) = fs::metadata(path) else {
        return PurgeSettings::default();
    };
    if !meta.is_file() || meta.len() > MAX_PURGE_FILE_BYTES as u64 {
        return PurgeSettings::default();
    }
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<PurgeSettings>(&text).ok())
        .and_then(|settings| settings.normalized().ok())
        .unwrap_or_default()
}

fn save_purge(path: &Path, settings: &PurgeSettings) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec_pretty(settings).map_err(|_| UNAVAILABLE)?;
    if bytes.len() > MAX_PURGE_FILE_BYTES {
        return Err(REFUSED);
    }
    fs::write(path, bytes).map_err(|_| UNAVAILABLE)?;
    Ok(())
}
/// Only acknowledged pre-admission refusals, or positive durable readback,
/// prove this exact request was not attempted. A missing worker ACK can
/// still commit later; never use absence in that case to allow replay.
fn admission_not_attempted(
    actor: &CatalogActor,
    scope: TranscriptScope,
    user: RequestId,
    error: WorkerError,
) -> bool {
    match error {
        WorkerError::Busy
        | WorkerError::QueueFull
        | WorkerError::WrongWorker
        | WorkerError::ConsentInactive
        | WorkerError::Closed
        | WorkerError::Store(StoreError::RevisionConflict | StoreError::InvalidInput) => true,
        WorkerError::Runtime(RuntimeError::Ended {
            reason: ModelEndReason::NotAttempted,
            receipt,
            ..
        }) if receipt.disposition == Disposition::Committed && receipt.intent.is_none() => actor
            .snapshot()
            .ok()
            .and_then(|snapshot| {
                actor
                    .read_model_for_user(scope, user, snapshot.revision)
                    .ok()
                    .flatten()
            })
            .is_some_and(|read| {
                read.termination == Some(ModelEndReason::NotAttempted)
                    && read.run.phase == RunPhase::Closed
                    && read.run.result_id.is_none()
            }),
        WorkerError::Runtime(
            RuntimeError::BindingMismatch
            | RuntimeError::ContextBound
            | RuntimeError::CredentialMissing
            | RuntimeError::Registry(_)
            | RuntimeError::Store(StoreError::RevisionConflict | StoreError::InvalidInput),
        ) => {
            // A BindingMismatch can also follow malformed positive receipt;
            // prove actual absence against the exact current durable scope.
            actor.snapshot().ok().is_some_and(|snapshot| {
                matches!(
                    actor.read_model_for_user(scope, user, snapshot.revision),
                    Ok(None)
                )
            })
        }
        _ => false,
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EnablePayload {
    expected_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    Anonymous,
    BearerRequired,
}
impl From<Mode> for ProfileMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Anonymous => Self::Anonymous,
            Mode::BearerRequired => Self::BearerRequired,
        }
    }
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum TransportChoice {
    #[default]
    PublicHttps,
    LocalLoopbackAnonymous,
}
impl From<TransportChoice> for ProfileSetupTransport {
    fn from(choice: TransportChoice) -> Self {
        match choice {
            TransportChoice::PublicHttps => Self::PublicHttps,
            TransportChoice::LocalLoopbackAnonymous => Self::LocalLoopbackAnonymous,
        }
    }
}
struct CredentialInput(ActivationCredential);
impl<'de> Deserialize<'de> for CredentialInput {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<String>::deserialize(deserializer)
            .map(|key| Self(ActivationCredential::from_native_input(key)))
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListingPayload {
    expected_catalog_revision: u64,
    endpoint: String,
    listing: String,
    transport: TransportChoice,
    credential: CredentialInput,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreatePayload {
    expected_catalog_revision: u64,
    endpoint: String,
    model: String,
    mode: Mode,
    credential: CredentialInput,
    #[serde(default)]
    transport: TransportChoice,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActivatePayload {
    expected_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
    credential: CredentialInput,
    #[serde(default)]
    transport: TransportChoice,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DisconnectPayload {
    expected_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum StateChange {
    Enabled,
    Disabled,
    Removed,
}
impl From<StateChange> for ProfileState {
    fn from(value: StateChange) -> Self {
        match value {
            StateChange::Enabled => Self::Enabled,
            StateChange::Disabled => Self::Disabled,
            StateChange::Removed => Self::Removed,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StatePayload {
    expected_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
    state: StateChange,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendPayload {
    workspace_id: String,
    workspace_epoch: String,
    user_message_id: String,
    expected_revision: u64,
    profile_id: String,
    profile_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecoveryScopePayload {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecoveryClosePayload {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    run_id: String,
    user_message_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StatusPayload {
    workspace_id: String,
    workspace_epoch: String,
    user_message_id: String,
    expected_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CancelPayload {
    workspace_id: String,
    workspace_epoch: String,
    run_id: String,
    expected_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PurgePayload {
    settings: PurgeSettings,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PurgePreviewPayload {
    settings: PurgeSettings,
    text: String,
}

// Only a single caller-provided test message. This path has no catalog,
// worker, credentials or reference to the live settings.
fn preview_purge(payload: PurgePreviewPayload) -> Result<Value, &'static str> {
    if payload.text.len() > pixh_store::MAX_USER_BODY_BYTES
        || payload.text.trim().is_empty()
        || payload.text.contains('\0')
    {
        return Err(REFUSED);
    }
    let settings = payload.settings.normalized().map_err(|_| REFUSED)?;
    let mut messages = [json!({"role":"user","content":payload.text})];
    let applied =
        pixh_store::purge::govern_messages(&mut messages, &settings).map_err(|_| REFUSED)?;
    Ok(json!({
        "text": messages[0]["content"],
        "rewrites": applied.rewrites,
        "presetInjected": applied.preset_injected,
    }))
}

fn parse_value<T: serde::de::DeserializeOwned>(
    value: &Value,
    keys: &[&str],
) -> Result<T, &'static str> {
    let object = value.as_object().ok_or(REFUSED)?;
    if object.len() != keys.len() || keys.iter().any(|key| !object.contains_key(*key)) {
        return Err(REFUSED);
    }
    T::deserialize(value).map_err(|_| REFUSED)
}
fn parse<T: serde::de::DeserializeOwned>(
    request: &Request<'_>,
    keys: &[&str],
) -> Result<T, &'static str> {
    let InvokeBody::Json(value) = request.body() else {
        return Err(REFUSED);
    };
    parse_value(value, keys)
}
// Keep old required key set exact, adding only one known optional transport
// field. Serde denies null, unknown strings and any additional field.
fn parse_transport_value<T: serde::de::DeserializeOwned>(
    value: &Value,
    keys: &[&str],
) -> Result<T, &'static str> {
    let object = value.as_object().ok_or(REFUSED)?;
    let mut expected = keys.to_vec();
    if object.contains_key("transport") {
        expected.push("transport");
    }
    parse_value(value, &expected)
}
fn parse_transport<T: serde::de::DeserializeOwned>(
    request: &Request<'_>,
    keys: &[&str],
) -> Result<T, &'static str> {
    let InvokeBody::Json(value) = request.body() else {
        return Err(REFUSED);
    };
    parse_transport_value(value, keys)
}
fn model_host(
    window: &WebviewWindow,
    host: &State<'_, NativeHost>,
) -> Result<Arc<ModelHost>, &'static str> {
    if !allowed_main(window) || !host.model.legacy_model_available() {
        return Err(REFUSED);
    }
    Ok(host.model.clone())
}
#[tauri::command]
pub(crate) async fn get_provider_profiles(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let _: Empty = parse(&request, &[])?;
    tauri::async_runtime::spawn_blocking(move || owner.profiles())
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn get_purge_settings(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let _: Empty = parse(&request, &[])?;
    tauri::async_runtime::spawn_blocking(move || owner.get_purge())
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn set_purge_settings(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: PurgePayload = parse(&request, &["settings"])?;
    tauri::async_runtime::spawn_blocking(move || owner.set_purge(payload.settings))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn preview_purge_settings(
    window: WebviewWindow,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err(REFUSED);
    }
    let payload = parse(&request, &["settings", "text"])?;
    tauri::async_runtime::spawn_blocking(move || preview_purge(payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn enable_model_runtime(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: EnablePayload = parse(&request, &["expectedRevision"])?;
    tauri::async_runtime::spawn_blocking(move || owner.enable(&window, payload.expected_revision))
        .await
        .map_err(|_| UNKNOWN)?
}
#[path = "model_host/pi_session.rs"]
mod pi_session;

#[tauri::command]
pub(crate) async fn pi_session_request(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: pi_session::Payload = parse(&request, &["link", "action", "expected", "text"])?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.require_open()?;
        if !allowed_main(&window) {
            return Err(REFUSED);
        }
        pi_session::exchange(payload).ok_or(UNAVAILABLE)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) async fn list_provider_models(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ListingPayload = parse(
        &request,
        &[
            "expectedCatalogRevision",
            "endpoint",
            "listing",
            "transport",
            "credential",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.list_models(&window, payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn create_provider_profile(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: CreatePayload = parse_transport(
        &request,
        &[
            "expectedCatalogRevision",
            "endpoint",
            "model",
            "mode",
            "credential",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.create(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn activate_provider_profile(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: ActivatePayload = parse_transport(
        &request,
        &[
            "expectedCatalogRevision",
            "profileId",
            "profileRevision",
            "credential",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.activate_existing(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn forget_provider_credential(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: DisconnectPayload = parse(
        &request,
        &["expectedCatalogRevision", "profileId", "profileRevision"],
    )?;
    let version = provider_version(&payload.profile_id, payload.profile_revision)?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.disconnect(&window, payload.expected_catalog_revision, version)
    })
    .await
    .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn set_provider_profile_state(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: StatePayload = parse(
        &request,
        &[
            "expectedCatalogRevision",
            "profileId",
            "profileRevision",
            "state",
        ],
    )?;
    let version = provider_version(&payload.profile_id, payload.profile_revision)?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.change_profile_state(
            payload.expected_catalog_revision,
            version,
            payload.state.into(),
            |text| owner.decision(&window, text),
        )
    })
    .await
    .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn send_model_message(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: SendPayload = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "userMessageId",
            "expectedRevision",
            "profileId",
            "profileRevision",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.send(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn prior_model_recovery_candidates(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: RecoveryScopePayload = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "expectedRevision"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.recovery_candidates(payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn close_prior_model_run(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: RecoveryClosePayload = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "runId",
            "userMessageId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.close_prior(&window, payload))
        .await
        .map_err(|_| UNKNOWN)?
}
#[tauri::command]
pub(crate) async fn read_model_run_status(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: StatusPayload = parse(
        &request,
        &[
            "workspaceId",
            "workspaceEpoch",
            "userMessageId",
            "expectedRevision",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.status(payload))
        .await
        .map_err(|_| UNAVAILABLE)?
}
#[tauri::command]
pub(crate) async fn cancel_model_run(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: CancelPayload = parse(
        &request,
        &["workspaceId", "workspaceEpoch", "runId", "expectedRevision"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.cancel(payload))
        .await
        .map_err(|_| UNKNOWN)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_host::{HostError, HostProfile};
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "pixh-model-setup-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    #[test]
    fn c5_runtime_enable_requires_actual_current_team_execution_setup() {
        use pixh_core::{WorkspaceEpoch, WorkspaceId};
        use pixh_store::HostCapabilities;
        use pixh_team::Scope;
        let scratch = Scratch::new();
        let app = scratch.0.join("app");
        let scope = Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        let actor = CatalogActor::open(
            HostProfile::open(&app).unwrap(),
            HostCapabilities::default(),
        )
        .unwrap();
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "C5 setup boundary", 2)
            .unwrap();
        actor.select_workspace(1, Some(scope.workspace)).unwrap();
        // Ordinary startup is not forced through team-first setup.
        assert_eq!(
            ModelHost::project_runtime_enable_preflight(&actor, 2),
            Ok(())
        );
        actor.enable_team_catalog(2).unwrap();
        actor.enable_team_execution(2).unwrap();
        actor.shutdown().unwrap();

        let actor = CatalogActor::open(
            HostProfile::open(&app).unwrap(),
            HostCapabilities::default(),
        )
        .unwrap();
        let preview = actor.preview_project_storage_migration(scope, 2).unwrap();
        actor
            .commit_project_storage_migration(preview.approve_by_host())
            .unwrap();
        actor.shutdown().unwrap();

        let preview = CatalogActor::preview_project_initial_v7_open(
            HostProfile::open(&app).unwrap(),
            scope,
            2,
        )
        .unwrap();
        let actor = CatalogActor::open_project_initial_v7(preview.approve_by_host()).unwrap();
        let before = actor.model_runtime_setup_state().unwrap();
        assert_eq!(
            ModelHost::project_runtime_enable_preflight(&actor, 2),
            Err(REFUSED)
        );
        assert_eq!(actor.model_runtime_setup_state().unwrap(), before);
        actor.enable_team_catalog(2).unwrap();
        assert_eq!(
            ModelHost::project_runtime_enable_preflight(&actor, 2),
            Err(REFUSED)
        );
        assert_eq!(actor.model_runtime_setup_state().unwrap(), before);
        actor.enable_team_execution(2).unwrap();
        assert_eq!(
            ModelHost::project_runtime_enable_preflight(&actor, 1),
            Err(REFUSED)
        );
        assert_eq!(
            ModelHost::project_runtime_enable_preflight(&actor, 2),
            Ok(())
        );
        assert_eq!(actor.model_runtime_setup_state().unwrap(), before);
        actor.enable_model_runtime(2).unwrap();
        assert_eq!(
            ModelHost::project_runtime_enable_preflight(&actor, 2),
            Err(REFUSED)
        );
        actor.shutdown().unwrap();
    }

    #[test]
    fn renderer_shutdown_mark_is_nonblocking_and_revokes_native_access() {
        let scratch = Scratch::new();
        let app = scratch.0.join("app");
        let host = NativeHost::open(&app).unwrap();
        let before = host.snapshot_wire().unwrap();
        // Hold both ordinary locks while marking. A renderer callback must
        // not synchronously join a worker or wait for a UI-dependent lock.
        let session = host.model.session.lock().unwrap();
        let actor = host.model.actor.read().unwrap();
        assert_eq!(host.model.affirmative_while_open(Ok(true)), Ok(true));
        assert!(host.model.begin_shutdown());
        assert!(!host.model.begin_shutdown());
        assert_eq!(
            host.model.affirmative_while_open(Ok(true)),
            Err(UNAVAILABLE)
        );
        assert_eq!(host.model.affirmative_while_open(Ok(false)), Ok(false));
        assert_eq!(
            host.model.affirmative_while_open(Err(REFUSED)),
            Err(REFUSED)
        );
        drop(actor);
        drop(session);
        assert!(host.model.lock().is_err());
        assert!(host.model.actor().is_err());
        assert!(
            host.model
                .with_catalog::<()>(|_| panic!("closed owner used catalog"))
                .is_err()
        );
        host.model.shutdown().unwrap();
        drop(host);
        let reopened = NativeHost::open(&app).unwrap();
        assert_eq!(reopened.snapshot_wire().unwrap(), before);
        reopened.model.shutdown().unwrap();
    }

    #[cfg(feature = "native-team-product")]
    #[test]
    fn team_setup_refuses_affirmative_if_renderer_closed_before_mutation() {
        let scratch = Scratch::new();
        let app = scratch.0.join("app");
        let host = NativeHost::open(&app).unwrap();
        let result = host.model.enable_team_with_decision(2, |_| {
            assert!(host.model.begin_shutdown());
            Ok(true)
        });
        assert_eq!(result, Err(UNAVAILABLE));
        host.model.shutdown().unwrap();
        drop(host);
        let reopened = NativeHost::open(&app).unwrap();
        assert_eq!(
            reopened.model.team_setup().unwrap(),
            json!({
                "revision":2,"bodyStorage":false,"teamStorage":false,
                "teamEnabled":false,"runtimeEnabled":false
            })
        );
        assert!(
            !app.join("profile-v1/catalog-v2.pre-team-backup.sqlite3")
                .exists()
        );
        reopened.model.shutdown().unwrap();
    }

    #[cfg(feature = "native-team-product")]
    #[test]
    fn native_team_product_explicit_local_consent_and_same_actor_readback() {
        let scratch = Scratch::new();
        let app = scratch.0.join("app");
        let host = NativeHost::open(&app).unwrap();
        let before = host.model.team_setup().unwrap();
        assert_eq!(
            before,
            json!({"revision":2,"bodyStorage":false,"teamStorage":false,
            "teamEnabled":false,"runtimeEnabled":false})
        );
        let wire = host.snapshot_wire().unwrap();
        assert_eq!(wire["capabilities"]["teamSetup"], true);
        assert!(wire["capabilities"].get("teamCatalog").is_none());
        assert!(wire["capabilities"].get("teamManualLifecycle").is_none());
        assert!(host.model.team_capabilities().is_err());
        let request = || {
            serde_json::from_value(json!({
                "workspaceId":"1","workspaceEpoch":"1","expectedRevision":2
            }))
            .unwrap()
        };
        let edit = |revision, value: Value| {
            serde_json::from_value(json!({
                "scope":{"workspaceId":"1","workspaceEpoch":"1","expectedRevision":revision},
                "edit":value
            }))
            .unwrap()
        };
        assert!(host.model.read_team_catalog(request()).is_err());
        assert!(
            host.model
                .edit_team_catalog(edit(
                    2,
                    json!({"type":"create-member","kind":"human",
            "name":"Reviewer","roleLabel":"Review"})
                ))
                .is_err()
        );
        assert!(
            host.model
                .enable_team_with_decision(1, |_| panic!("stale request must not prompt"))
                .is_err()
        );
        let denied = host
            .model
            .enable_team_with_decision(2, |_| Ok(false))
            .unwrap();
        assert_eq!(
            denied,
            json!({"status":"denied","revision":2,"bodyStorage":false,
            "teamStorage":false,"teamEnabled":false})
        );
        assert_eq!(host.model.team_setup().unwrap(), before);
        assert!(
            !app.join("profile-v1/catalog-v2.pre-team-backup.sqlite3")
                .exists()
        );

        // Only a native unit fixture controls this decision seam. It tests
        // durable actor admission, not an actual OS dialog or renderer approval.
        let allowed = host
            .model
            .enable_team_with_decision(2, |_| Ok(true))
            .unwrap();
        assert_eq!(
            allowed,
            json!({"status":"enabled","revision":2,"bodyStorage":true,
            "teamStorage":true,"teamEnabled":true})
        );
        assert!(
            app.join("profile-v1/catalog-v2.pre-team-backup.sqlite3")
                .is_file()
        );
        assert_eq!(
            host.snapshot_wire().unwrap()["capabilities"]["teamCatalog"],
            true
        );
        assert_eq!(
            host.snapshot_wire().unwrap()["capabilities"]["teamManualLifecycle"],
            true
        );
        let scoped = host.model.team_capabilities().unwrap();
        assert_eq!(
            scoped,
            json!({"schema":1,"workspaceId":"1","workspaceEpoch":"1",
            "revision":2,"capabilities":{"teamCatalog":true,"teamManualLifecycle":true,
            "teamExecution":false,"teamReview":false}})
        );
        let created = host
            .model
            .edit_team_catalog(edit(
                2,
                json!({"type":"create-member","kind":"human",
            "name":"Reviewer","roleLabel":"Review"}),
            ))
            .unwrap();
        assert_eq!(created["snapshot"]["revision"], 3);
        assert_eq!(host.model.team_setup().unwrap()["runtimeEnabled"], false);
        assert!(!app.join("profile-v1/provider-profiles-v1.sqlite3").exists());
        assert!(host.snapshot().unwrap().runs.is_empty());
        host.model.shutdown().unwrap();
        // Ordinary restart never implicitly admits the durable v4 team state.
        let reopened = NativeHost::open(&app).unwrap();
        assert_eq!(
            reopened.model.team_setup().unwrap(),
            json!({"revision":3,"bodyStorage":true,
            "teamStorage":true,"teamEnabled":false,"runtimeEnabled":false})
        );
        assert!(
            reopened.snapshot_wire().unwrap()["capabilities"]
                .get("teamCatalog")
                .is_none()
        );
        assert!(reopened.model.team_capabilities().is_err());
        reopened
            .model
            .enable_team_with_decision(3, |_| Ok(true))
            .unwrap();
        let read = reopened
            .model
            .read_team_catalog(
                serde_json::from_value(json!({
                    "workspaceId":"1","workspaceEpoch":"1","expectedRevision":3
                }))
                .unwrap(),
            )
            .unwrap();
        assert_eq!(read, created["snapshot"]);
        reopened.model.shutdown().unwrap();
    }

    #[cfg(feature = "native-team-product")]
    #[test]
    fn native_team_consent_refuses_runtime_first_and_changed_global_cas() {
        let scratch = Scratch::new();
        let app = scratch.0.join("app");
        let host = NativeHost::open(&app).unwrap();
        let changed = host.model.enable_team_with_decision(2, |_| {
            // Explicit trusted synthetic intervening local edit during the
            // modal; it must prevent the old affirmative decision migrating.
            host.append_user_message("1", "1", 2, "fixed synthetic note")
                .unwrap();
            Ok(true)
        });
        assert!(changed.is_err());
        assert_eq!(
            host.model.team_setup().unwrap(),
            json!({"revision":3,"bodyStorage":false,
            "teamStorage":false,"teamEnabled":false,"runtimeEnabled":false})
        );
        assert!(
            !app.join("profile-v1/catalog-v2.pre-team-backup.sqlite3")
                .exists()
        );
        // Trusted actor call is only the independent native-runtime fixture;
        // no worker/credential/model/network operation.
        host.model
            .with_catalog(|actor| {
                actor
                    .enable_model_runtime(3)
                    .map(|_| ())
                    .map_err(|_| "fixture migration")
            })
            .unwrap();
        assert!(
            host.model
                .enable_team_with_decision(3, |_| panic!("runtime-first must not prompt"))
                .is_err()
        );
        assert_eq!(host.model.team_setup().unwrap()["teamEnabled"], false);
        host.model.shutdown().unwrap();
    }

    #[test]
    fn ordinary_startup_and_disabled_profile_read_do_not_activate_or_create_metadata() {
        let scratch = Scratch::new();
        let app = scratch.0.join("app");
        let host = NativeHost::open(&app).unwrap();
        let old = host.clone();
        let wire = host.snapshot_wire().unwrap();
        assert_eq!(wire["capabilities"]["runtime"], false);
        assert_eq!(wire["capabilities"]["modelSetup"], true);
        assert_eq!(wire["capabilities"]["modelRecovery"], true);
        let disabled = host.model.profiles().unwrap();
        assert_eq!(
            disabled,
            json!({"runtimeEnabled":false,"transcriptBody":false,"sessionUncertain":false,
            "catalogRevision":null,"profiles":[],"activeProfileId":null,"activeProfileRevision":null})
        );
        assert!(!host.model.runtime_enabled().unwrap());
        assert!(matches!(HostProfile::open(&app), Err(HostError::Occupied)));
        host.model.shutdown().unwrap();
        assert!(old.snapshot().is_err());
        assert!(old.model.profiles().is_err());
        let profile = HostProfile::open(&app).unwrap();
        for suffix in ["", "-wal", "-shm", "-journal"] {
            assert!(
                !profile
                    .root()
                    .join(format!("provider-profiles-v1.sqlite3{suffix}"))
                    .exists()
            );
        }
        drop(profile);
        let reopened = NativeHost::open(&app).unwrap();
        assert_eq!(reopened.model.profiles().unwrap(), disabled);
        reopened.model.shutdown().unwrap();
    }
    #[test]
    fn acknowledged_pre_admission_refusal_is_distinct_from_unknown() {
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        host.append_user_message("1", "1", 2, "synthetic local message")
            .unwrap();
        let page = host.read_transcript("1", "1", 3, 0, 10).unwrap();
        let owned = host.model.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        let (workspace, epoch) = scope("1", "1", 3).unwrap();
        let scope = TranscriptScope { workspace, epoch };
        let user = request_id(&page.entries[0].id).unwrap();
        // Real durable actor readback proves this returned rejection did not
        // admit a model; even the same absence cannot prove a lost mailbox ACK.
        assert!(admission_not_attempted(
            actor,
            scope,
            user,
            WorkerError::Runtime(RuntimeError::BindingMismatch)
        ));
        assert!(admission_not_attempted(
            actor,
            scope,
            user,
            WorkerError::ConsentInactive
        ));
        assert!(!admission_not_attempted(
            actor,
            scope,
            user,
            WorkerError::OutcomeUnknown
        ));
        assert!(!admission_not_attempted(
            actor,
            scope,
            RequestId::new(999).unwrap(),
            WorkerError::Runtime(RuntimeError::BindingMismatch)
        ));
        assert_eq!(actor.snapshot().unwrap().revision, 3);
        drop(owned);
        host.model.shutdown().unwrap();
    }
    #[test]
    fn recovery_wire_is_exact_prior_scope_and_readback_never_retries() {
        use pixh_core::{WorkspaceEpoch, WorkspaceId};
        use pixh_store::{HostCapabilities, ModelSelection};
        let scratch = Scratch::new();
        let app = scratch.0.join("app");
        let actor = CatalogActor::open_with_body_storage(
            HostProfile::open(&app).unwrap(),
            HostCapabilities {
                runtime: true,
                teams: true,
            },
        )
        .unwrap();
        let workspace = WorkspaceId::new(1).unwrap();
        let epoch = WorkspaceEpoch::new(1).unwrap();
        let scope = TranscriptScope { workspace, epoch };
        actor
            .create_workspace(0, workspace, epoch, "Synthetic", 2)
            .unwrap();
        actor.select_workspace(1, Some(workspace)).unwrap();
        let user = actor
            .append_user_message_body_local(2, scope, "synthetic user")
            .unwrap();
        let context = actor
            .read_model_context(scope, user.request_id, user.revision)
            .unwrap();
        let admitted = actor
            .admit_model_run(
                user.revision,
                scope,
                user.request_id,
                ModelSelection {
                    profile_id: 17,
                    profile_revision: 3,
                    model: "fixture-model".into(),
                    context_sha256: context.sha256,
                },
            )
            .unwrap();
        assert!(admitted.intent.is_some());
        // Only direct synthetic store admission; no provider or actual
        // dispatch. Closing this test actor and taking a new ordinary lease
        // witnesses prior-session identity, not a physical crash or native
        // OS approval. Store's crash fixture covers actual process exit.
        actor.shutdown().unwrap();
        let host = NativeHost::open(&app).unwrap();
        assert!(!host.snapshot().unwrap().capabilities.runtime);
        host.append_user_message("1", "1", admitted.revision, "later local record")
            .unwrap();
        let revision = host.snapshot().unwrap().revision;
        assert_eq!(revision, admitted.revision + 1);
        let request = |rev| RecoveryScopePayload {
            workspace_id: "1".into(),
            workspace_epoch: "1".into(),
            expected_revision: rev,
        };
        assert!(
            host.model
                .recovery_candidates(request(admitted.revision))
                .is_err()
        );
        assert!(
            host.model
                .recovery_candidates(RecoveryScopePayload {
                    workspace_id: "1".into(),
                    workspace_epoch: "2".into(),
                    expected_revision: revision
                })
                .is_err()
        );
        let current = host.model.recovery_candidates(request(revision)).unwrap();
        let prior = {
            let state = host.model.lock().unwrap();
            host.model
                .with_catalog(|actor| {
                    checked_recovery_candidates(actor, &state, scope, revision)
                        .map(|mut candidates| candidates.remove(0))
                })
                .unwrap()
        };
        assert_eq!(prior.user_message, user.request_id);
        assert_eq!(
            current,
            json!({"workspaceId":"1","workspaceEpoch":"1","revision":revision,
            "candidates":[{"runId":prior.key.run.get().to_string(),"userMessageId":user.request_id.get().to_string(),"profileId":"17","profileRevision":3,"cancelRequested":false}]})
        );
        // Only simulate missing acknowledgement custody, never a second
        // model or recovery mutation from the read route.
        host.model.lock().unwrap().recovery_unknown = Some(prior.clone());
        assert_eq!(host.model.profiles().unwrap()["sessionUncertain"], false);
        assert_eq!(
            host.model.recovery_candidates(request(revision)).unwrap(),
            current
        );
        assert!(host.model.lock().unwrap().recovery_unknown.is_some());
        assert_eq!(host.snapshot().unwrap().revision, revision);
        // Test-only direct store closure (not OS dialog automation), then
        // authoritative read-only native recovery clears only that identity.
        let closed = host
            .model
            .with_catalog(|actor| {
                actor
                    .reconcile_prior_model(scope, revision, prior.key.run, prior.user_message)
                    .map_err(|_| UNKNOWN)
            })
            .unwrap();
        assert!(closed.intent.is_none());
        assert_eq!(closed.revision, revision + 1);
        assert_eq!(
            host.model
                .recovery_candidates(request(closed.revision))
                .unwrap(),
            json!({"workspaceId":"1","workspaceEpoch":"1","revision":closed.revision,"candidates":[]})
        );
        assert!(host.model.lock().unwrap().recovery_unknown.is_none());
        let status = host
            .model
            .status(StatusPayload {
                workspace_id: "1".into(),
                workspace_epoch: "1".into(),
                user_message_id: user.request_id.get().to_string(),
                expected_revision: closed.revision,
            })
            .unwrap();
        assert_eq!(status["phase"], "closed");
        assert_eq!(status["termination"], "remote-outcome-unknown");
        assert!(status["resultMessageId"].is_null());
        // Preserve the native UI's exact refusal/unavailability distinction.
        // Scope and revision are now checked in the same actor read as status.
        for (workspace_id, workspace_epoch, revision) in [
            ("1", "1", closed.revision - 1),
            ("1", "2", closed.revision),
            ("2", "1", closed.revision),
        ] {
            assert_eq!(
                host.model.status(StatusPayload {
                    workspace_id: workspace_id.into(),
                    workspace_epoch: workspace_epoch.into(),
                    user_message_id: user.request_id.get().to_string(),
                    expected_revision: revision,
                }),
                Err(REFUSED)
            );
        }
        assert_eq!(
            host.model.status(StatusPayload {
                workspace_id: "1".into(),
                workspace_epoch: "1".into(),
                user_message_id: "999999".into(),
                expected_revision: closed.revision,
            }),
            Err(UNAVAILABLE)
        );
        assert_eq!(
            host.read_transcript("1", "1", closed.revision, 0, 10)
                .unwrap()
                .entries
                .len(),
            2
        );
        assert!(!host.snapshot().unwrap().capabilities.runtime);
        host.model.shutdown().unwrap();
    }

    fn activate_disconnect_fixture(host: &NativeHost) -> (u64, ProviderVersion) {
        let owned = host.model.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        let setup = actor.model_runtime_setup_state().unwrap();
        actor.enable_model_runtime(setup.revision).unwrap();
        let before = actor.provider_snapshot().unwrap();
        let meta = ApprovedProviderMetadata::confirmed_by_host(
            "https://example.com/v1/chat/completions",
            "fixture-model",
            ProfileMode::BearerRequired,
        )
        .unwrap();
        let created = actor
            .create_provider_profile(before.revision, meta)
            .unwrap();
        let enabled = actor
            .set_provider_profile_state(
                created.catalog_revision,
                created.version,
                ProfileState::Enabled,
            )
            .unwrap();
        let mut session = host.model.lock().unwrap();
        // Test-only direct activation: no actual OS decision or provider
        // dispatch is claimed. Production enters only via native setup.
        let receipt = ModelHost::activate(
            actor,
            &mut session,
            enabled.catalog_revision,
            enabled.version,
            ActivationCredential::from_native_input(Some("fixture-not-a-real-key".into())),
            host.model.purge.clone(),
            ProfileSetupTransport::PublicHttps,
        )
        .unwrap();
        let expected = receipt["catalogRevision"].as_u64().unwrap();
        let version = provider_version(
            receipt["profileId"].as_str().unwrap(),
            receipt["profileRevision"].as_u64().unwrap(),
        )
        .unwrap();
        (expected, version)
    }

    #[test]
    fn disconnect_joins_active_worker_and_preserves_saved_profile_without_key() {
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let (expected, version) = activate_disconnect_fixture(&host);
        let active = host.model.profiles().unwrap();
        assert_eq!(active["activeProfileId"], version.id.to_string());
        assert_eq!(active["profiles"][0]["credentialStatus"], "ready");
        let mut session = host.model.lock().unwrap();
        let owned = host.model.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        let catalog_before = actor.provider_snapshot().unwrap();
        let old_handle = session.worker.as_ref().unwrap().handle();
        assert!(old_handle.profiles().is_ok());
        assert!(ModelHost::disconnect_target(actor, &session, expected - 1, version).is_err());
        assert!(
            ModelHost::disconnect_target(
                actor,
                &session,
                expected,
                ProviderVersion {
                    id: version.id,
                    revision: version.revision - 1,
                },
            )
            .is_err()
        );
        session.uncertain = true;
        assert!(ModelHost::disconnect_target(actor, &session, expected, version).is_err());
        session.uncertain = false;
        let (workspace, epoch) = scope("1", "1", 2).unwrap();
        // Inject only a recoverable prior-ack marker in the isolated fixture;
        // the normal active session never offers this state to the renderer.
        session.recovery_unknown = Some(PriorModelRecoveryCandidate {
            key: RunKey {
                workspace,
                epoch,
                run: RunId::new(99).unwrap(),
            },
            user_message: RequestId::new(98).unwrap(),
            profile_id: version.id,
            profile_revision: version.revision,
            cancel_requested: false,
            revision: 2,
        });
        assert!(ModelHost::disconnect_target(actor, &session, expected, version).is_err());
        assert!(session.worker.is_some());
        session.recovery_unknown = None;
        assert!(
            ModelHost::disconnect_after_approval(
                actor,
                &mut session,
                expected,
                version,
                "foreign-model",
            )
            .is_err()
        );
        assert!(session.worker.is_some());
        // Direct test of the exact post-approval continuation, not of OS UI.
        let receipt = ModelHost::disconnect_after_approval(
            actor,
            &mut session,
            expected,
            version,
            "fixture-model",
        )
        .unwrap();
        assert_eq!(receipt["status"], "disconnected");
        assert_eq!(receipt["catalogRevision"], expected);
        assert!(session.worker.is_none());
        assert!(matches!(old_handle.profiles(), Err(WorkerError::Closed)));
        assert!(!session.uncertain);
        assert!(ModelHost::disconnect_target(actor, &session, expected, version).is_err());
        let catalog_after = actor.provider_snapshot().unwrap();
        assert_eq!(catalog_before.revision, catalog_after.revision);
        assert_eq!(catalog_after.profiles[0].version.id, version.id);
        assert_eq!(catalog_after.profiles[0].version.revision, version.revision);
        assert_eq!(catalog_after.profiles[0].state, ProfileState::Enabled);
        drop(owned);
        drop(session);
        let disconnected = host.model.profiles().unwrap();
        assert_eq!(disconnected["activeProfileId"], Value::Null);
        assert_eq!(disconnected["activeProfileRevision"], Value::Null);
        assert_eq!(disconnected["profiles"][0]["credentialStatus"], "missing");
        assert!(!disconnected.to_string().contains("fixture-not-a-real-key"));
        host.model.shutdown().unwrap();
    }

    #[test]
    fn disconnect_refuses_changed_metadata_after_exact_target_precheck() {
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let (expected, version) = activate_disconnect_fixture(&host);
        let mut session = host.model.lock().unwrap();
        let owned = host.model.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        let model = ModelHost::disconnect_target(actor, &session, expected, version).unwrap();
        // Test-only actor mutation simulates a stale metadata generation
        // between target snapshot and approved continuation.
        let metadata = ApprovedProviderMetadata::confirmed_by_host(
            "https://example.com/v1/chat/completions",
            "other-fixture-model",
            ProfileMode::Anonymous,
        )
        .unwrap();
        let changed = actor.create_provider_profile(expected, metadata).unwrap();
        assert_eq!(changed.catalog_revision, expected + 1);
        assert!(
            ModelHost::disconnect_after_approval(actor, &mut session, expected, version, &model,)
                .is_err()
        );
        assert!(session.worker.is_some());
        assert!(!session.uncertain);
        drop(owned);
        drop(session);
        host.model.shutdown().unwrap();
    }

    #[test]
    fn provider_readback_reports_sticky_session_uncertainty_without_inventing_state() {
        let scratch = Scratch::new();
        let app = scratch.0.join("app");
        let host = NativeHost::open(&app).unwrap();
        assert_eq!(host.model.profiles().unwrap()["sessionUncertain"], false);
        {
            let mut session = host.model.lock().unwrap();
            // Simulate the conservative native post-error marker; no model
            // request or provider credentials are involved in this branch.
            session.uncertain = true;
        }
        for _ in 0..2 {
            let readback = host.model.profiles().unwrap();
            assert_eq!(readback["sessionUncertain"], true);
            assert_eq!(readback["runtimeEnabled"], false);
            assert_eq!(readback["catalogRevision"], Value::Null);
            assert_eq!(readback["profiles"], json!([]));
        }
        host.model.shutdown().unwrap();
        let profile = HostProfile::open(&app).unwrap();
        for suffix in ["", "-wal", "-shm", "-journal"] {
            assert!(
                !profile
                    .root()
                    .join(format!("provider-profiles-v1.sqlite3{suffix}"))
                    .exists()
            );
        }
        drop(profile);
        let reopened = NativeHost::open(&app).unwrap();
        assert_eq!(
            reopened.model.profiles().unwrap()["sessionUncertain"],
            false
        );
        let (expected, version) = activate_disconnect_fixture(&reopened);
        let known = reopened.model.profiles().unwrap();
        assert_eq!(known["sessionUncertain"], false);
        assert_eq!(known["profiles"][0]["credentialStatus"], "ready");
        {
            let mut session = reopened.model.lock().unwrap();
            session.uncertain = true;
            let owned = reopened.model.actor().unwrap();
            let actor = owned.as_ref().unwrap();
            assert!(ModelHost::disconnect_target(actor, &session, expected, version).is_err());
        }
        let mut expected_readback = known;
        expected_readback["sessionUncertain"] = true.into();
        for _ in 0..2 {
            let readback = reopened.model.profiles().unwrap();
            assert_eq!(readback, expected_readback);
            assert!(!readback.to_string().contains("fixture-not-a-real-key"));
        }
        reopened.model.shutdown().unwrap();
    }

    #[test]
    fn disconnect_refuses_unresolved_durable_run() {
        use pixh_store::ModelSelection;
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let (expected, version) = activate_disconnect_fixture(&host);
        host.append_user_message("1", "1", 2, "fixture user")
            .unwrap();
        let transcript = host.read_transcript("1", "1", 3, 0, 10).unwrap();
        let user = request_id(&transcript.entries[0].id).unwrap();
        let owned = host.model.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        let (workspace, epoch) = scope("1", "1", 3).unwrap();
        let scope = TranscriptScope { workspace, epoch };
        let context = actor.read_model_context(scope, user, 3).unwrap();
        let admitted = actor
            .admit_model_run(
                3,
                scope,
                user,
                ModelSelection {
                    profile_id: version.id,
                    profile_revision: version.revision,
                    model: "fixture-model".into(),
                    context_sha256: context.sha256,
                },
            )
            .unwrap();
        assert!(admitted.intent.is_some());
        let session = host.model.lock().unwrap();
        assert!(ModelHost::disconnect_target(actor, &session, expected, version).is_err());
        assert!(session.worker.is_some());
        drop(session);
        drop(owned);
        host.model.shutdown().unwrap();
    }

    #[test]
    fn provider_state_change_requires_consent_and_stops_exact_idle_worker() {
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let owner = &host.model;
        let version = ProviderVersion { id: 1, revision: 1 };
        assert!(
            owner
                .change_profile_state(0, version, ProfileState::Enabled, |_| panic!(
                    "disabled runtime must not prompt"
                ))
                .is_err()
        );
        let owned = owner.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        actor
            .enable_model_runtime(actor.snapshot().unwrap().revision)
            .unwrap();
        let draft = || {
            ApprovedProviderMetadata::confirmed_by_host(
                "https://example.invalid/v1/chat/completions",
                "fixture-model",
                ProfileMode::BearerRequired,
            )
            .unwrap()
        };
        let created = actor.create_provider_profile(0, draft()).unwrap();
        let enabled = actor
            .set_provider_profile_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        let other = actor.create_provider_profile(2, draft()).unwrap();
        {
            let mut session = owner.lock().unwrap();
            ModelHost::activate(
                actor,
                &mut session,
                3,
                enabled.version,
                ActivationCredential::from_native_input(Some("synthetic-memory-only".into())),
                owner.purge.clone(),
                ProfileSetupTransport::PublicHttps,
            )
            .unwrap();
        }
        drop(owned);
        let before = owner.profiles().unwrap();
        assert_eq!(before["catalogRevision"], 4);
        assert_eq!(before["profiles"][0]["credentialStatus"], "ready");
        assert_eq!(
            owner
                .change_profile_state(4, other.version, ProfileState::Enabled, |_| Ok(false))
                .unwrap(),
            json!({"status":"denied"})
        );
        assert_eq!(owner.profiles().unwrap(), before);
        assert!(
            owner
                .change_profile_state(3, other.version, ProfileState::Enabled, |_| panic!(
                    "stale revision must not prompt"
                ))
                .is_err()
        );
        let receipt = owner
            .change_profile_state(4, other.version, ProfileState::Enabled, |_| Ok(true))
            .unwrap(); // synthetic native owner decision, no OS dialog.
        assert_eq!(
            receipt,
            json!({"status":"state-changed", "catalogRevision":5,
            "profileId":other.version.id.to_string(),"profileRevision":2,"state":"enabled"})
        );
        let after = owner.profiles().unwrap();
        assert_eq!(after["catalogRevision"], 5);
        assert!(after["activeProfileId"].is_null());
        assert!(after["activeProfileRevision"].is_null());
        assert_eq!(after["profiles"][0]["credentialStatus"], "missing");
        assert!(!after.to_string().contains("synthetic"));
        assert!(owner.lock().unwrap().worker.is_none());
        let other_enabled = ProviderVersion {
            id: other.version.id,
            revision: 2,
        };
        assert!(
            owner
                .change_profile_state(5, other_enabled, ProfileState::Enabled, |_| panic!(
                    "same state must not prompt"
                ))
                .is_err()
        );
        let disabled = owner
            .change_profile_state(5, other_enabled, ProfileState::Disabled, |_| Ok(true))
            .unwrap();
        assert_eq!(disabled["profileRevision"], 3);
        let removed = owner
            .change_profile_state(
                6,
                ProviderVersion {
                    id: other.version.id,
                    revision: 3,
                },
                ProfileState::Removed,
                |_| Ok(true),
            )
            .unwrap();
        assert_eq!(removed["profileRevision"], 4);
        assert!(
            owner
                .change_profile_state(
                    7,
                    ProviderVersion {
                        id: other.version.id,
                        revision: 4
                    },
                    ProfileState::Enabled,
                    |_| panic!("removed state is terminal")
                )
                .is_err()
        );
        // Simulate an uncertain acknowledgement of the exact expected positive
        // state. A read of an older state never clears or retries the mutation.
        let mut expected = owner
            .with_catalog(|actor| actor.provider_snapshot().map_err(|_| UNKNOWN))
            .unwrap();
        let actual = expected.clone();
        expected.revision += 1;
        expected.profiles[0].version.revision += 1;
        expected.profiles[0].state = ProfileState::Disabled;
        {
            let mut session = owner.lock().unwrap();
            session.uncertain = true;
            session.profile_change_unknown = Some(expected.clone());
        }
        let _ = owner.profiles().unwrap();
        assert!(owner.lock().unwrap().uncertain);
        assert!(
            owner
                .change_profile_state(
                    7,
                    actual.profiles[0].version,
                    ProfileState::Disabled,
                    |_| panic!("unknown acknowledgement cannot be retried")
                )
                .is_err()
        );
        owner
            .with_catalog(|actor| {
                actor
                    .set_provider_profile_state(
                        7,
                        actual.profiles[0].version,
                        ProfileState::Disabled,
                    )
                    .map_err(|_| UNKNOWN)
            })
            .unwrap();
        assert_eq!(owner.profiles().unwrap()["catalogRevision"], 8);
        assert!(!owner.lock().unwrap().uncertain);
        assert!(owner.lock().unwrap().profile_change_unknown.is_none());
        owner.shutdown().unwrap();
    }

    #[test]
    fn provider_state_change_refuses_unresolved_model_without_prompt() {
        use pixh_store::ModelSelection;
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let owner = &host.model;
        let owned = owner.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        actor
            .enable_model_runtime(actor.snapshot().unwrap().revision)
            .unwrap();
        let created = actor
            .create_provider_profile(
                0,
                ApprovedProviderMetadata::confirmed_by_host(
                    "https://example.invalid/v1/chat/completions",
                    "fixture-model",
                    ProfileMode::Anonymous,
                )
                .unwrap(),
            )
            .unwrap();
        let enabled = actor
            .set_provider_profile_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        let (workspace, epoch) = scope("1", "1", actor.snapshot().unwrap().revision).unwrap();
        let scope = TranscriptScope { workspace, epoch };
        let user = actor
            .append_user_message_body_local(
                actor.snapshot().unwrap().revision,
                scope,
                "synthetic user",
            )
            .unwrap();
        let context = actor
            .read_model_context(scope, user.request_id, user.revision)
            .unwrap();
        actor
            .admit_model_run(
                user.revision,
                scope,
                user.request_id,
                ModelSelection {
                    profile_id: enabled.version.id,
                    profile_revision: enabled.version.revision,
                    model: "fixture-model".into(),
                    context_sha256: context.sha256,
                },
            )
            .unwrap(); // durable synthetic admission only, no provider request.
        drop(owned);
        assert!(
            owner
                .change_profile_state(2, enabled.version, ProfileState::Disabled, |_| panic!(
                    "unresolved model must not prompt"
                ))
                .is_err()
        );
        owner.shutdown().unwrap();
    }

    #[test]
    fn profile_state_refuses_drift_after_consent_and_never_clears_other_unknowns() {
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let owner = &host.model;
        let owned = owner.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        actor
            .enable_model_runtime(actor.snapshot().unwrap().revision)
            .unwrap();
        let draft = || {
            ApprovedProviderMetadata::confirmed_by_host(
                "https://example.invalid/v1/chat/completions",
                "fixture-model",
                ProfileMode::Anonymous,
            )
            .unwrap()
        };
        let first = actor.create_provider_profile(0, draft()).unwrap();
        let second = actor.create_provider_profile(1, draft()).unwrap();
        drop(owned);
        // Trusted synthetic catalog mutation while the approval callback is
        // outstanding. The stale approval must never alter the first row.
        assert!(
            owner
                .change_profile_state(2, first.version, ProfileState::Enabled, |_| {
                    owner.with_catalog(|actor| {
                        actor
                            .set_provider_profile_state(2, second.version, ProfileState::Enabled)
                            .map_err(|_| UNKNOWN)
                    })?;
                    Ok(true)
                })
                .is_err()
        );
        let actual = owner
            .with_catalog(|actor| actor.provider_snapshot().map_err(|_| UNKNOWN))
            .unwrap();
        assert_eq!(actual.revision, 3);
        assert_eq!(actual.profiles[0].version, first.version);
        assert_eq!(actual.profiles[0].state, ProfileState::Disabled);
        assert_eq!(actual.profiles[1].state, ProfileState::Enabled);
        let (workspace, epoch) = scope("1", "1", 2).unwrap();
        {
            let mut session = owner.lock().unwrap();
            session.uncertain = true;
            session.profile_change_unknown = Some(actual.clone());
            session.recovery_unknown = Some(PriorModelRecoveryCandidate {
                key: RunKey {
                    workspace,
                    epoch,
                    run: RunId::new(99).unwrap(),
                },
                user_message: RequestId::new(98).unwrap(),
                profile_id: first.version.id,
                profile_revision: first.version.revision,
                cancel_requested: false,
                revision: 2,
            });
        }
        // Even exact profile readback must not clear an unrelated recovery
        // uncertainty or permit a new mutation while it remains.
        assert_eq!(owner.profiles().unwrap()["sessionUncertain"], true);
        assert!(owner.lock().unwrap().profile_change_unknown.is_some());
        assert!(
            owner
                .change_profile_state(3, first.version, ProfileState::Enabled, |_| {
                    panic!("unresolved recovery must not prompt")
                })
                .is_err()
        );
        {
            let mut session = owner.lock().unwrap();
            session.profile_change_unknown = None;
            session.recovery_unknown = None;
        }
        assert_eq!(owner.profiles().unwrap()["sessionUncertain"], true);
        owner.shutdown().unwrap();
    }

    #[test]
    fn purge_preview_applies_draft_to_one_sample_only() {
        let mut request = json!({
            "text":"a a",
            "settings":{
                "enabled":true,
                "presetText":"test",
                "presetPosition":"tail",
                "rewriteRules":[
                    {"from":" a ","to":"b","enabled":true},
                    {"from":"b","to":"c","enabled":false}
                ]
            }
        });
        let parse_preview =
            |value: &Value| parse_value::<PurgePreviewPayload>(value, &["settings", "text"]);
        assert_eq!(
            preview_purge(parse_preview(&request).unwrap()).unwrap(),
            json!({"text":"b b\n\ntest","rewrites":2,"presetInjected":true})
        );
        request["settings"]["enabled"] = false.into();
        assert_eq!(
            preview_purge(parse_preview(&request).unwrap()).unwrap(),
            json!({"text":"a a","rewrites":0,"presetInjected":false})
        );
        request["workspaceId"] = "1".into();
        assert!(parse_preview(&request).is_err());
    }

    #[test]
    fn purge_preview_respects_native_text_and_settings_limits() {
        for text in [
            " ".into(),
            "a\0b".into(),
            "中".repeat(pixh_store::MAX_USER_BODY_BYTES / 3 + 1),
        ] {
            assert_eq!(
                preview_purge(PurgePreviewPayload {
                    settings: PurgeSettings::default(),
                    text,
                }),
                Err(REFUSED)
            );
        }
        let settings = PurgeSettings {
            preset_text: "x".repeat(pixh_store::purge::MAX_PRESET_BYTES + 1),
            ..PurgeSettings::default()
        };
        assert_eq!(
            preview_purge(PurgePreviewPayload {
                settings,
                text: "sample".into(),
            }),
            Err(REFUSED)
        );
    }

    #[test]
    fn strict_payload_requires_every_key_and_rejects_renderer_approval() {
        let keys = [
            "expectedCatalogRevision",
            "endpoint",
            "model",
            "mode",
            "credential",
        ];
        let value = json!({"expectedCatalogRevision":0,"endpoint":"https://example.com/v1/chat/completions",
            "model":"fixture-model","mode":"anonymous","credential":null});
        assert!(parse_value::<CreatePayload>(&value, &keys).is_ok());
        assert!(matches!(
            parse_transport_value::<CreatePayload>(&value, &keys)
                .unwrap()
                .transport,
            TransportChoice::PublicHttps
        ));
        let mut local = value.clone();
        local["transport"] = "local-loopback-anonymous".into();
        assert!(matches!(
            parse_transport_value::<CreatePayload>(&local, &keys)
                .unwrap()
                .transport,
            TransportChoice::LocalLoopbackAnonymous
        ));
        for wrong in [json!(null), json!("auto"), json!(true)] {
            local["transport"] = wrong;
            assert!(parse_transport_value::<CreatePayload>(&local, &keys).is_err());
        }
        local["transport"] = "public-https".into();
        local["approved"] = true.into();
        assert!(parse_transport_value::<CreatePayload>(&local, &keys).is_err());
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove("credential");
        assert!(parse_value::<CreatePayload>(&missing, &keys).is_err());
        let mut excess = value;
        excess["approved"] = true.into();
        assert!(parse_value::<CreatePayload>(&excess, &keys).is_err());
        assert!(parse_value::<Empty>(&json!({"approved":true}), &[]).is_err());
        let disconnect_keys = ["expectedCatalogRevision", "profileId", "profileRevision"];
        let disconnect = json!({"expectedCatalogRevision":3, "profileId":"1", "profileRevision":3});
        assert!(parse_value::<DisconnectPayload>(&disconnect, &disconnect_keys).is_ok());
        let mut spoof = disconnect;
        spoof["approved"] = true.into();
        assert!(parse_value::<DisconnectPayload>(&spoof, &disconnect_keys).is_err());
        let state_keys = [
            "expectedCatalogRevision",
            "profileId",
            "profileRevision",
            "state",
        ];
        let state = json!({"expectedCatalogRevision":3,"profileId":"1","profileRevision":3,"state":"removed"});
        assert!(parse_value::<StatePayload>(&state, &state_keys).is_ok());
        let mut spoof = state.clone();
        spoof["approved"] = true.into();
        assert!(parse_value::<StatePayload>(&spoof, &state_keys).is_err());
        let mut invalid = state;
        invalid["state"] = "activated".into();
        assert!(parse_value::<StatePayload>(&invalid, &state_keys).is_err());
        let recovery_keys = [
            "workspaceId",
            "workspaceEpoch",
            "expectedRevision",
            "runId",
            "userMessageId",
        ];
        let recovery = json!({"workspaceId":"1","workspaceEpoch":"1","expectedRevision":4,"runId":"1","userMessageId":"3"});
        assert!(parse_value::<RecoveryClosePayload>(&recovery, &recovery_keys).is_ok());
        let mut spoof = recovery;
        spoof["termination"] = "not-attempted".into();
        assert!(parse_value::<RecoveryClosePayload>(&spoof, &recovery_keys).is_err());

        assert!(provider_version("01", 1).is_err());
        assert!(provider_version("1", 0).is_err());
        assert!(provider_version("1", MAX_REVISION + 1).is_err());
        assert!(
            setup_draft(
                "https://example.com/v1/chat/completions",
                "fixture-model",
                ProfileMode::BearerRequired,
                ActivationCredential::from_native_input(None),
                ProfileSetupTransport::PublicHttps,
            )
            .is_err()
        );
        assert!(
            setup_draft(
                "https://example.com/v1/chat/completions",
                "fixture@model",
                ProfileMode::Anonymous,
                ActivationCredential::from_native_input(None),
                ProfileSetupTransport::PublicHttps,
            )
            .is_err()
        );
        assert!(
            setup_draft(
                "http://127.0.0.1/v1/chat/completions",
                "fixture-model",
                ProfileMode::Anonymous,
                ActivationCredential::from_native_input(None),
                ProfileSetupTransport::PublicHttps,
            )
            .is_err()
        );
        assert!(
            setup_draft(
                "https://user:password@example.com/",
                "fixture-model",
                ProfileMode::Anonymous,
                ActivationCredential::from_native_input(None),
                ProfileSetupTransport::PublicHttps,
            )
            .is_err()
        );
        assert!(
            setup_draft(
                "https://example.com/v1/chat/completions",
                "fixture-model",
                ProfileMode::Anonymous,
                ActivationCredential::from_native_input(None),
                ProfileSetupTransport::PublicHttps,
            )
            .is_ok()
        );
    }
    #[test]
    fn native_local_worker_marker_and_saved_transport_are_exact_without_dispatch() {
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let owner = &host.model;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let destination = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let owned = owner.actor().unwrap();
        let actor = owned.as_ref().unwrap();
        let setup = actor.model_runtime_setup_state().unwrap();
        actor.enable_model_runtime(setup.revision).unwrap();
        let created = actor
            .create_provider_profile(
                0,
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                    &destination,
                    "fixture-model",
                )
                .unwrap(),
            )
            .unwrap();
        let enabled = actor
            .set_provider_profile_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        {
            let mut session = owner.lock().unwrap();
            // Test-only activation attestation, not an actual OS approval.
            ModelHost::activate(
                actor,
                &mut session,
                2,
                enabled.version,
                ActivationCredential::from_native_input(None),
                owner.purge.clone(),
                ProfileSetupTransport::LocalLoopbackAnonymous,
            )
            .unwrap();
            assert_eq!(
                worker_destination_policy(session.worker.as_ref().unwrap()).unwrap(),
                DestinationPolicy::LocalLoopbackOnly
            );
        }
        drop(owned);
        let active = owner.profiles().unwrap();
        assert_eq!(active["catalogRevision"], 3);
        assert_eq!(
            active["profiles"][0]["transport"],
            "local-loopback-anonymous"
        );
        assert_eq!(active["profiles"][0]["credentialStatus"], "anonymous");
        assert!(!active.to_string().contains(destination.as_str()));
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
        let version = provider_version(
            active["activeProfileId"].as_str().unwrap(),
            active["activeProfileRevision"].as_u64().unwrap(),
        )
        .unwrap();
        let removed = owner
            .change_profile_state(3, version, ProfileState::Removed, |_| Ok(true))
            .unwrap();
        assert_eq!(removed["state"], "removed");
        let after = owner.profiles().unwrap();
        assert_eq!(after["profiles"][0]["transport"], "unavailable");
        assert_eq!(after["activeProfileId"], Value::Null);
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
        owner.shutdown().unwrap();
    }

    #[test]
    fn native_local_setup_is_explicit_anonymous_and_never_falls_back() {
        let url = "http://127.0.0.1:11434/v1/chat/completions";
        let local = ProfileSetupTransport::LocalLoopbackAnonymous;
        assert!(
            setup_draft(
                url,
                "fixture-model",
                ProfileMode::Anonymous,
                ActivationCredential::from_native_input(None),
                local
            )
            .is_ok()
        );
        assert!(
            setup_draft(
                url,
                "fixture-model",
                ProfileMode::BearerRequired,
                ActivationCredential::from_native_input(Some("synthetic".into())),
                local
            )
            .is_err()
        );
        assert!(
            setup_draft(
                url,
                "fixture-model",
                ProfileMode::Anonymous,
                ActivationCredential::from_native_input(Some("synthetic".into())),
                local
            )
            .is_err()
        );
        assert!(
            setup_draft(
                url,
                "fixture-model",
                ProfileMode::Anonymous,
                ActivationCredential::from_native_input(None),
                ProfileSetupTransport::PublicHttps
            )
            .is_err()
        );
        assert!(
            setup_draft(
                "https://example.com/v1/chat/completions",
                "fixture-model",
                ProfileMode::Anonymous,
                ActivationCredential::from_native_input(None),
                local
            )
            .is_err()
        );
    }
    #[cfg(feature = "native-team-execution-product")]
    #[test]
    fn native_team_execution_setup_and_member_binding_consent_stays_local() {
        use pixh_store::{
            TeamAction, TeamMemberProfileRequest,
            team_domain::{MemberKind, Scope},
        };
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let model = &host.model;
        model.enable_team_with_decision(2, |_| Ok(true)).unwrap();
        let scope = Scope {
            workspace: pixh_core::WorkspaceId::new(1).unwrap(),
            epoch: pixh_core::WorkspaceEpoch::new(1).unwrap(),
        };
        let member = {
            let owned = model.actor().unwrap();
            let actor = owned.as_ref().unwrap();
            actor
                .mutate_team(
                    scope,
                    2,
                    TeamAction::CreateMember {
                        kind: MemberKind::AgentSeat,
                        name: "Fixture seat".into(),
                        role_label: "Reviewer".into(),
                    },
                )
                .unwrap()
                .snapshot
                .members[0]
                .clone()
        };
        let denied = model
            .enable_execution_with_decision(3, |_| Ok(false))
            .unwrap();
        assert_eq!(denied["status"], "denied");
        assert_eq!(denied["executionStorage"], false);
        let enabled = model
            .enable_execution_with_decision(3, |_| Ok(true))
            .unwrap();
        assert_eq!(enabled["status"], "enabled");
        assert_eq!(enabled["teamExecution"], false);
        let (profile, provider_revision) = {
            let owned = model.actor().unwrap();
            let actor = owned.as_ref().unwrap();
            actor.enable_model_runtime(3).unwrap();
            let metadata = ApprovedProviderMetadata::confirmed_by_host(
                "https://example.org/v1/chat/completions",
                "fixture-model",
                ProfileMode::Anonymous,
            )
            .unwrap();
            let created = actor.create_provider_profile(0, metadata).unwrap();
            let enabled = actor
                .set_provider_profile_state(
                    created.catalog_revision,
                    created.version,
                    ProfileState::Enabled,
                )
                .unwrap();
            (enabled.version, enabled.catalog_revision)
        };
        let request = TeamMemberProfileRequest {
            expected_revision: 3,
            scope,
            member: member.id,
            member_revision: member.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: provider_revision,
            profile,
        };
        assert_eq!(
            model
                .bind_member_with_decision(request, |_| Ok(false))
                .unwrap()["status"],
            "denied"
        );
        let receipt = model
            .bind_member_with_decision(request, |_| Ok(true))
            .unwrap();
        assert_eq!(receipt["status"], "bound");
        assert_eq!(receipt["revision"], 4);
        assert_eq!(receipt["binding"]["model"], "fixture-model");
        assert_eq!(receipt["teamExecution"], false);
        assert!(!receipt.to_string().contains("https://"));
        assert!(
            model
                .bind_member_with_decision(request, |_| panic!("stale request must not prompt"))
                .is_err()
        );
        let (local, revision) = {
            let owned = model.actor().unwrap();
            let actor = owned.as_ref().unwrap();
            let created = actor
                .create_provider_profile(
                    provider_revision,
                    ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                        "http://127.0.0.1:11434/v1/chat/completions",
                        "local-fixture",
                    )
                    .unwrap(),
                )
                .unwrap();
            let enabled = actor
                .set_provider_profile_state(
                    created.catalog_revision,
                    created.version,
                    ProfileState::Enabled,
                )
                .unwrap();
            (enabled.version, enabled.catalog_revision)
        };
        let local_request = TeamMemberProfileRequest {
            expected_revision: 4,
            expected_binding_revision: Some(4),
            provider_catalog_revision: revision,
            profile: local,
            ..request
        };
        assert_eq!(
            model
                .bind_member_with_decision(local_request, |_| Ok(false))
                .unwrap()["status"],
            "denied"
        );
        let receipt = model
            .bind_member_with_decision(local_request, |_| Ok(true))
            .unwrap();
        assert_eq!(receipt["revision"], 5);
        assert_eq!(receipt["binding"]["model"], "local-fixture");
        assert!(!receipt.to_string().contains("http://"));
        let (unavailable, revision) = {
            let owned = model.actor().unwrap();
            let actor = owned.as_ref().unwrap();
            // A historical fixture row with local bearer auth is not eligible
            // for product local review, despite its parseable HTTP endpoint.
            let created = actor
                .create_provider_profile(
                    revision,
                    ApprovedProviderMetadata::confirmed_by_host(
                        "http://127.0.0.1:11434/v1/chat/completions",
                        "legacy-fixture",
                        ProfileMode::BearerRequired,
                    )
                    .unwrap(),
                )
                .unwrap();
            let enabled = actor
                .set_provider_profile_state(
                    created.catalog_revision,
                    created.version,
                    ProfileState::Enabled,
                )
                .unwrap();
            (enabled.version, enabled.catalog_revision)
        };
        assert!(
            model
                .bind_member_with_decision(
                    TeamMemberProfileRequest {
                        expected_revision: 5,
                        expected_binding_revision: Some(5),
                        provider_catalog_revision: revision,
                        profile: unavailable,
                        ..request
                    },
                    |_| panic!("ineligible local profile must not prompt")
                )
                .is_err()
        );
        assert!(host.snapshot().unwrap().runs.is_empty());
        assert!(model.lock().unwrap().worker.is_none());
        model.shutdown().unwrap();
    }
}
