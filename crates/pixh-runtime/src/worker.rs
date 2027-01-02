//! Explicitly enabled native worker for an already admitted private catalog.
//! No Tauri/IPC registration, autostart, provider setup, credential import,
//! profile migration, or reconstruction of an old execution. Native host must
//! authorize each ConfirmedRun; this type is not renderer-deserializable.
use super::{ApprovedRun, ConsentDraft, RunCompletion, RuntimeError, RuntimeOwner};
use pixh_core::RunKey;
use pixh_provider::{
    profile::CredentialStatus,
    registry::{
        Operation, ProfileSummary, ProfileVersion, ProviderRegistry,
        execution::DispatchConsentChallenge,
    },
    transport::{Timeouts, Transport},
};
use pixh_store::{
    CatalogActor, CommitReceipt, RequestId, StoreError, TranscriptScope, purge::PurgeSettings,
};
use std::{
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc as sync,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::{mpsc, watch};

#[cfg(feature = "native-team-execution-product")]
use crate::team_product::{self, TeamConsentDisplay, TeamConsentRequest, TeamPreparation};
#[cfg(feature = "native-team-execution-product")]
use pixh_provider::transport::Cancellation;
#[cfg(feature = "native-team-execution-product")]
use pixh_store::{TeamExecutionReadback, TeamSettlement};

#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
use crate::project_evidence::initial_fixture::{
    self, ActiveInitialFixture, FixtureRunReadback, FixtureSocket, ProjectInitialFixtureReadback,
};
#[cfg(all(
    target_os = "linux",
    feature = "native-project-continuation-e2e-rehearsal"
))]
use pixh_provider::registry::project_evidence::owned_continuation_fixture::OwnedContinuationLoopbackFixture;
#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
use pixh_provider::registry::project_evidence::owned_loopback_fixture::OwnedInitialLoopbackFixture;
#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
use pixh_store::PrivateProjectFixtureSetup;

#[cfg(feature = "native-model-discovery")]
mod models_probe;
#[cfg(feature = "native-model-discovery")]
pub use models_probe::{ModelsProbeDisplay, ModelsProbePrompt, ModelsProbeRequest};

#[cfg(feature = "native-team-profile-set-worker")]
mod team_profile_set;
#[cfg(feature = "native-team-wave-rehearsal")]
mod team_wave;
#[cfg(feature = "native-team-mixed-wave")]
pub use team_profile_set::mixed::{MixedTeamConsentDisplay, NativeMixedTeamWavePrompt};
#[cfg(feature = "native-team-mixed-wave")]
pub use team_wave::{MixedTeamWaveRunTicket, PendingMixedTeamWaveRun};
#[cfg(feature = "native-team-wave-rehearsal")]
pub use team_wave::{NativeTeamWavePrompt, PendingTeamWaveRun, TeamWaveRunTicket, TeamWaveRunView};

#[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
use crate::project_evidence::{NativeProjectOperation, ProductOperationStart};

#[cfg(feature = "native-protocol-worker")]
mod protocol_worker;
#[cfg(feature = "native-protocol-worker")]
pub use protocol_worker::{
    NativeProtocolConsentPrompt, ProtocolConsentDisplay, ProtocolConsentRequest, ProtocolRunTicket,
};

const MAILBOX: usize = 16;
const ACK_WAIT: Duration = Duration::from_secs(30);
// Private synthetic fixture only; an enqueued reply is not an admission ACK.
#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
const PROJECT_INITIAL_ACK_WAIT: Duration = Duration::from_secs(5);
const CONSENT_TTL: Duration = Duration::from_secs(90);
// First isolated native worker contract. Later product activation must
// explicitly review longer wall limits and shutdown policy.
const MAX_WORKER_WALL: Duration = Duration::from_secs(30);

pub(crate) fn validate_worker_timeouts(timeouts: Timeouts) -> Result<(), WorkerError> {
    if timeouts.connect.is_zero()
        || timeouts.connect > timeouts.idle
        || timeouts.idle > timeouts.overall
        || timeouts.overall > MAX_WORKER_WALL
    {
        return Err(WorkerError::InvalidTimeout);
    }
    Ok(())
}

#[derive(Debug)]
pub enum WorkerError {
    Runtime(RuntimeError),
    Store(StoreError),
    RuntimeDisabled,
    InvalidTimeout,
    WrongWorker,
    ConsentInactive,
    Busy,
    Inactive,
    QueueFull,
    Closed,
    OutcomeUnknown,
    Startup,
    Join,
}
impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Runtime(_) => "model operation did not complete normally",
            Self::Store(_) => "catalog operation refused",
            Self::RuntimeDisabled => "native model runtime disabled",
            Self::InvalidTimeout => "worker wall bound refused",
            Self::WrongWorker => "authorization belongs to another runtime worker",
            Self::ConsentInactive => "native consent expired or is no longer pending",
            Self::Busy => "native model worker busy",
            Self::Inactive => "no matching owned active execution",
            Self::QueueFull => "worker mailbox full; not admitted",
            Self::Closed => "native worker closed",
            Self::OutcomeUnknown => "worker acknowledgement unknown; reconcile",
            Self::Startup => "native runtime worker unavailable",
            Self::Join => "native runtime worker join failed",
        })
    }
}
impl std::error::Error for WorkerError {}

/// Native caller attests real user approval of this precise operation. The
/// process-local marker cannot cross worker/registry incarnation. No Clone,
/// Serialize, Debug, renderer constructor or public credential access.
pub struct ConfirmedRun {
    identity: Arc<()>,
    scope: TranscriptScope,
    user: RequestId,
    expected_revision: u64,
    context_sha256: [u8; 32],
    profile: ProfileVersion,
}

/// Private native decision authority. No public construction, cloning,
/// serialization, Debug or renderer token. Pointer equality binds each exact
/// pending prompt to its worker and slot without exposing numeric handles.
struct ConsentIdentity {
    worker: Arc<()>,
    slot: Arc<()>,
}

/// Native-only plain display data. Never send this view to renderer IPC or
/// logs; even a canonical URL path may contain private routing details.
pub struct NativeConsentDisplay {
    pub scope: TranscriptScope,
    pub user_message: RequestId,
    pub revision: u64,
    pub profile: ProfileVersion,
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub model: String,
    pub context_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
    pub message_count: usize,
    pub content_bytes: usize,
    pub credential_status: CredentialStatus,
}

/// Native host retains this move-only object during an actual trusted OS
/// prompt. Only affirmative human approval may consume it via approve.
pub struct NativeConsentPrompt {
    identity: ConsentIdentity,
    display: NativeConsentDisplay,
}
impl NativeConsentPrompt {
    pub fn display(&self) -> &NativeConsentDisplay {
        &self.display
    }
}

#[cfg(feature = "native-team-execution-product")]
pub struct NativeTeamConsentPrompt {
    identity: ConsentIdentity,
    display: TeamConsentDisplay,
}
#[cfg(feature = "native-team-execution-product")]
impl NativeTeamConsentPrompt {
    pub fn display(&self) -> &TeamConsentDisplay {
        &self.display
    }
}
#[cfg(feature = "native-team-execution-product")]
struct PendingTeamConsent {
    slot: Arc<()>,
    deadline: tokio::time::Instant,
    prepared: TeamPreparation,
}
#[cfg(feature = "native-team-execution-product")]
pub struct TeamRunTicket {
    pub key: RunKey,
    pub task: pixh_store::team_domain::TaskId,
    pub revision: u64,
    completion: sync::Receiver<Result<TeamExecutionReadback, RuntimeError>>,
}
#[cfg(feature = "native-team-execution-product")]
impl TeamRunTicket {
    pub fn wait(self, timeout: Duration) -> Result<TeamExecutionReadback, WorkerError> {
        self.completion
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)?
            .map_err(WorkerError::Runtime)
    }
}

#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
pub struct ProjectInitialFixtureRunTicket {
    pub key: RunKey,
    pub revision: u64,
    completion: sync::Receiver<Result<FixtureRunReadback, RuntimeError>>,
    acknowledgement: Option<tokio::sync::oneshot::Sender<()>>,
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-local-read-e2e-rehearsal"
    ))]
    local_review: Option<sync::Receiver<initial_fixture::ProjectFixtureLocalReview>>,
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    disclosure_review: Option<sync::Receiver<initial_fixture::ProjectFixtureDisclosureReview>>,
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    disclosure_arm: Option<sync::Receiver<initial_fixture::ProjectFixtureDisclosureArmNotice>>,
}
#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
impl ProjectInitialFixtureRunTicket {
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-local-read-e2e-rehearsal"
    ))]
    pub fn local_review(
        &mut self,
        timeout: Duration,
    ) -> Result<initial_fixture::ProjectFixtureLocalReview, WorkerError> {
        self.local_review
            .take()
            .ok_or(WorkerError::Inactive)?
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    pub fn disclosure_review(
        &mut self,
        timeout: Duration,
    ) -> Result<initial_fixture::ProjectFixtureDisclosureReview, WorkerError> {
        self.disclosure_review
            .take()
            .ok_or(WorkerError::Inactive)?
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    pub fn disclosure_arm(
        &mut self,
        timeout: Duration,
    ) -> Result<initial_fixture::ProjectFixtureDisclosureArmNotice, WorkerError> {
        self.disclosure_arm
            .take()
            .ok_or(WorkerError::Inactive)?
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
    // Only the trusted handle, after actually receiving the private ticket,
    // may signal the worker to poll the one-shot provider future.
    fn acknowledge(mut self) -> Result<Self, WorkerError> {
        self.acknowledgement
            .take()
            .ok_or(WorkerError::OutcomeUnknown)?
            .send(())
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        Ok(self)
    }
    pub fn wait(self, timeout: Duration) -> Result<ProjectInitialFixtureReadback, WorkerError> {
        let read = self
            .completion
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)?
            .map_err(WorkerError::Runtime)?;
        match read {
            FixtureRunReadback::Initial(read) => Ok(read),
            #[cfg(all(
                target_os = "linux",
                feature = "native-project-continuation-e2e-rehearsal"
            ))]
            FixtureRunReadback::Continuation(_) => Err(WorkerError::Inactive),
        }
    }
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    pub fn wait_continuation(
        self,
        timeout: Duration,
    ) -> Result<initial_fixture::ProjectContinuationFixtureReadback, WorkerError> {
        let read = self
            .completion
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)?
            .map_err(WorkerError::Runtime)?;
        match read {
            FixtureRunReadback::Continuation(read) => Ok(read),
            FixtureRunReadback::Initial(_) => Err(WorkerError::Inactive),
        }
    }
}

struct PendingConsent {
    slot: Arc<()>,
    deadline: tokio::time::Instant,
    draft: ConsentDraft,
    context_sha256: [u8; 32],
    request_sha256: [u8; 32],
    challenge: DispatchConsentChallenge,
}
fn take_pending(
    pending: &mut Option<PendingConsent>,
    worker: &Arc<()>,
    identity: ConsentIdentity,
) -> Result<PendingConsent, WorkerError> {
    if !Arc::ptr_eq(worker, &identity.worker) {
        return Err(WorkerError::WrongWorker);
    }
    let current = pending.as_ref().ok_or(WorkerError::ConsentInactive)?;
    if !Arc::ptr_eq(&current.slot, &identity.slot) {
        return Err(WorkerError::ConsentInactive);
    }
    let current = pending.take().ok_or(WorkerError::ConsentInactive)?;
    if tokio::time::Instant::now() >= current.deadline {
        return Err(WorkerError::ConsentInactive);
    }
    Ok(current)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionReceipt {
    pub key: RunKey,
    pub user_message: RequestId,
    pub revision: u64,
}

/// Actual fresh durable admission with exactly one local terminal reply
/// channel. Dropping the ticket does not permit another request.
pub struct RunTicket {
    pub admission: AdmissionReceipt,
    completion: sync::Receiver<Result<RunCompletion, RuntimeError>>,
    preview: Arc<RwLock<String>>,
}
impl RunTicket {
    /// Tentative accepted text only; the worker clears this on every terminal outcome.
    pub fn preview(&self) -> Option<String> {
        let text = self.preview.read().ok()?;
        (!text.is_empty()).then(|| text.clone())
    }

    /// Native worker caller only, never UI event-loop blocking. Timeout is
    /// uncertainty, not a signal to retry or reconstruct the request.
    pub fn wait(self, timeout: Duration) -> Result<RunCompletion, WorkerError> {
        self.completion
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)?
            .map_err(WorkerError::Runtime)
    }
}

type Reply<T> = sync::SyncSender<Result<T, WorkerError>>;
enum Message {
    #[cfg(feature = "native-protocol-worker")]
    Protocol(protocol_worker::ProtocolMessage),
    #[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
    ProjectProduct(Box<ProductOperationStart>, Reply<()>),
    Start(ConfirmedRun, Reply<RunTicket>),
    Preview(ConsentDraft, Reply<NativeConsentPrompt>),
    Approve(ConsentIdentity, Reply<RunTicket>),
    Dismiss(ConsentIdentity, Reply<()>),
    Cancel(RunKey, u64, Reply<CommitReceipt>),
    Profiles(Reply<Vec<ProfileSummary>>),
    #[cfg(feature = "native-team-profile-set-worker")]
    TeamProfileSetRead(
        pixh_store::team_domain::Scope,
        u64,
        Reply<pixh_store::TeamProfileSetReadback>,
    ),
    #[cfg(feature = "native-team-wave-rehearsal")]
    Wave(team_wave::WaveMessage),
    #[cfg(feature = "native-team-mixed-wave")]
    MixedWave(team_profile_set::mixed::MixedWaveMessage),
    #[cfg(feature = "native-model-discovery")]
    Probe(models_probe::ProbeMessage),
    #[cfg(feature = "native-team-execution-product")]
    TeamPreview(TeamConsentRequest, Reply<NativeTeamConsentPrompt>),
    #[cfg(feature = "native-team-execution-product")]
    TeamApprove(ConsentIdentity, Reply<TeamRunTicket>),
    #[cfg(feature = "native-team-execution-product")]
    TeamDismiss(ConsentIdentity, Reply<()>),
    #[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
    ProjectInitialFixture(
        Box<FixtureSocket>,
        PrivateProjectFixtureSetup,
        u64,
        Reply<ProjectInitialFixtureRunTicket>,
    ),
}
#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
fn reject_initial_fixture(
    fixture: FixtureSocket,
    reply: Reply<ProjectInitialFixtureRunTicket>,
    error: WorkerError,
) {
    let actual = if fixture.untouched().is_ok() {
        error
    } else {
        WorkerError::OutcomeUnknown
    };
    let _ = reply.send(Err(actual));
}
impl Message {
    fn closed(self) {
        self.reject(WorkerError::Closed);
    }
    fn reject(self, error: WorkerError) {
        match self {
            #[cfg(feature = "native-protocol-worker")]
            Self::Protocol(message) => message.reject(error),
            #[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
            Self::ProjectProduct(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Start(_, reply) | Self::Approve(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Preview(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Dismiss(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Cancel(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            #[cfg(feature = "native-model-discovery")]
            Self::Probe(message) => message.reject(error),
            #[cfg(feature = "native-team-wave-rehearsal")]
            Self::Wave(message) => message.reject(error),
            #[cfg(feature = "native-team-mixed-wave")]
            Self::MixedWave(message) => message.reject(error),
            #[cfg(feature = "native-team-profile-set-worker")]
            Self::TeamProfileSetRead(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Profiles(reply) => {
                let _ = reply.send(Err(error));
            }
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamPreview(_, reply) => {
                let _ = reply.send(Err(error));
            }
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamApprove(_, reply) => {
                let _ = reply.send(Err(error));
            }
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamDismiss(_, reply) => {
                let _ = reply.send(Err(error));
            }
            #[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
            Self::ProjectInitialFixture(fixture, _, _, reply) => {
                reject_initial_fixture(*fixture, reply, error)
            }
        }
    }
}

/// Cloneable mailbox handle contains neither catalog nor registry, never a
/// raw cancellation token. Handles retained after shutdown fail closed.
#[derive(Clone)]
pub struct NativeRuntimeHandle {
    sender: mpsc::Sender<Message>,
    accepting: Arc<AtomicBool>,
    identity: Arc<()>,
}
impl NativeRuntimeHandle {
    /// Native trusted host ONLY, after real approval of actual scoped context
    /// and profile. First rehearsal uses only explicitly configured fixture.
    /// Never expose as an unconditional IPC command or renderer boolean.
    pub fn confirmed_by_host(
        &self,
        scope: TranscriptScope,
        user: RequestId,
        expected_revision: u64,
        context_sha256: [u8; 32],
        profile: ProfileVersion,
    ) -> ConfirmedRun {
        ConfirmedRun {
            identity: self.identity.clone(),
            scope,
            user,
            expected_revision,
            context_sha256,
            profile,
        }
    }
    fn call<T>(&self, message: impl FnOnce(Reply<T>) -> Message) -> Result<T, WorkerError> {
        if !self.accepting.load(Ordering::Acquire) {
            return Err(WorkerError::Closed);
        }
        let (tx, rx) = sync::sync_channel(1);
        self.sender
            .try_send(message(tx))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => WorkerError::QueueFull,
                mpsc::error::TrySendError::Closed(_) => WorkerError::Closed,
            })?;
        rx.recv_timeout(ACK_WAIT)
            .map_err(|_| WorkerError::OutcomeUnknown)?
    }
    /// Prepare an actual native dialog from a selected, pinned durable
    /// workspace and configured profile. No external request or admission.
    /// The caller is trusted native code, not a renderer command.
    pub fn preview_consent(
        &self,
        scope: TranscriptScope,
        user_message: RequestId,
        expected_revision: u64,
        profile: ProfileVersion,
    ) -> Result<NativeConsentPrompt, WorkerError> {
        self.call(|reply| {
            Message::Preview(
                ConsentDraft {
                    scope,
                    user_message,
                    revision: expected_revision,
                    profile,
                },
                reply,
            )
        })
    }
    /// Trusted native caller invokes ONLY following an affirmative actual OS
    /// dialog. Never expose to renderer IPC. One pending slot is consumed
    /// whether revalidation/admission succeeds or not.
    pub fn approve_consent_by_host(
        &self,
        prompt: NativeConsentPrompt,
    ) -> Result<RunTicket, WorkerError> {
        self.call(|reply| Message::Approve(prompt.identity, reply))
    }
    /// Negative decision clears matching pending slot without admission.
    /// If prompt is dropped or unreachable, the worker expires it.
    pub fn dismiss_consent(&self, prompt: NativeConsentPrompt) -> Result<(), WorkerError> {
        self.call(|reply| Message::Dismiss(prompt.identity, reply))
    }
    pub fn start_run(&self, approved: ConfirmedRun) -> Result<RunTicket, WorkerError> {
        self.call(|reply| Message::Start(approved, reply))
    }
    pub fn cancel(
        &self,
        key: RunKey,
        expected_revision: u64,
    ) -> Result<CommitReceipt, WorkerError> {
        self.call(|reply| Message::Cancel(key, expected_revision, reply))
    }
    /// Explicit C5 native worker operation; no IPC/default activation. The
    /// move-only actual grant is retained for all phases and every approval
    /// still comes from a separately verified native OS owner.
    #[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
    pub fn start_project_product(
        &self,
        scope: pixh_store::team_domain::Scope,
        task: pixh_store::team_domain::TaskId,
        expected: u64,
        grant: pixh_project::ProjectGrantUse,
    ) -> Result<NativeProjectOperation, WorkerError> {
        let (start, operation) = ProductOperationStart::new(scope, task, expected, grant);
        self.call(|reply| Message::ProjectProduct(Box::new(start), reply))?;
        Ok(operation)
    }

    /// Native-only exact team prompt; no network or durable admission.
    #[cfg(feature = "native-team-execution-product")]
    pub fn preview_team_consent(
        &self,
        request: TeamConsentRequest,
    ) -> Result<NativeTeamConsentPrompt, WorkerError> {
        self.call(|reply| Message::TeamPreview(request, reply))
    }
    /// Only after actual affirmative OS dialog, never renderer boolean.
    #[cfg(feature = "native-team-execution-product")]
    pub fn approve_team_consent_by_host(
        &self,
        prompt: NativeTeamConsentPrompt,
    ) -> Result<TeamRunTicket, WorkerError> {
        self.call(|reply| Message::TeamApprove(prompt.identity, reply))
    }
    #[cfg(feature = "native-team-execution-product")]
    pub fn dismiss_team_consent(&self, prompt: NativeTeamConsentPrompt) -> Result<(), WorkerError> {
        self.call(|reply| Message::TeamDismiss(prompt.identity, reply))
    }
    #[cfg(all(
        test,
        target_os = "linux",
        feature = "native-project-initial-e2e-rehearsal"
    ))]
    pub(crate) fn project_initial_fixture_reply_for_test(
        &self,
        fixture: OwnedInitialLoopbackFixture,
        setup: PrivateProjectFixtureSetup,
        revision: u64,
    ) -> Result<sync::Receiver<Result<ProjectInitialFixtureRunTicket, WorkerError>>, WorkerError>
    {
        let (tx, rx) = sync::sync_channel(1);
        self.sender
            .try_send(Message::ProjectInitialFixture(
                Box::new(FixtureSocket::Initial(fixture)),
                setup,
                revision,
                tx,
            ))
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => WorkerError::QueueFull,
                mpsc::error::TrySendError::Closed(_) => WorkerError::Closed,
            })?;
        Ok(rx)
    }
    #[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
    pub(crate) fn project_initial_fixture(
        &self,
        fixture: OwnedInitialLoopbackFixture,
        setup: PrivateProjectFixtureSetup,
        revision: u64,
    ) -> Result<ProjectInitialFixtureRunTicket, WorkerError> {
        self.call(|reply| {
            Message::ProjectInitialFixture(
                Box::new(FixtureSocket::Initial(fixture)),
                setup,
                revision,
                reply,
            )
        })?
        .acknowledge()
    }
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    pub(crate) fn project_continuation_fixture(
        &self,
        fixture: OwnedContinuationLoopbackFixture,
        setup: PrivateProjectFixtureSetup,
        revision: u64,
    ) -> Result<ProjectInitialFixtureRunTicket, WorkerError> {
        self.call(|reply| {
            Message::ProjectInitialFixture(
                Box::new(FixtureSocket::Continuation(fixture)),
                setup,
                revision,
                reply,
            )
        })?
        .acknowledge()
    }
    pub fn profiles(&self) -> Result<Vec<ProfileSummary>, WorkerError> {
        self.call(Message::Profiles)
    }
}

/// A positively acknowledged persistent generation on the *same* actor.
#[cfg(feature = "native-profile-activation")]
pub(crate) struct PersistedGeneration {
    pub(crate) catalog_revision: u64,
    pub(crate) version: pixh_store::ProviderVersion,
    #[cfg(feature = "native-project-tool-evidence")]
    pub(crate) project_authority: Option<crate::project_evidence::ProjectProviderAuthority>,
}

enum WorkerGeneration {
    Fixture,
    #[cfg(feature = "native-profile-activation")]
    Persisted(PersistedGeneration),
}
impl WorkerGeneration {
    fn verify_current(&self, actor: &CatalogActor) -> Result<(), WorkerError> {
        match self {
            Self::Fixture => {
                let _ = actor;
                Ok(())
            }
            #[cfg(feature = "native-profile-activation")]
            Self::Persisted(generation) => actor
                .enabled_provider_metadata(generation.catalog_revision, generation.version)
                .map(|_| ())
                .map_err(WorkerError::Store),
        }
    }
    #[cfg(feature = "native-team-execution-product")]
    fn persisted_team(&self) -> Result<&PersistedGeneration, WorkerError> {
        match self {
            Self::Persisted(generation) => Ok(generation),
            Self::Fixture => Err(WorkerError::RuntimeDisabled),
        }
    }
    fn requires_native_consent(&self) -> bool {
        match self {
            Self::Fixture => false,
            #[cfg(feature = "native-profile-activation")]
            Self::Persisted(_) => true,
        }
    }
}

/// Thread owner. Call shutdown off the UI thread; success means actual thread
/// join, not provider remote cancellation or durable acknowledgement.
pub struct NativeRuntimeWorker {
    handle: NativeRuntimeHandle,
    stop: watch::Sender<bool>,
    thread: Option<JoinHandle<()>>,
    #[cfg(feature = "native-protocol-worker")]
    protocol_claim: Option<protocol_worker::WorkerClaimGuard>,
    #[cfg(feature = "native-team-profile-set-worker")]
    team_profile_set_claim: Option<team_profile_set::TeamProfileSetClaimGuard>,
}
impl NativeRuntimeWorker {
    /// Takes the preconfigured trusted registry by ownership, sharing only
    /// the already admitted single CatalogActor. No automatic profile
    /// creation or v2 migration. Default runtime:false refuses startup.
    pub fn start(
        actor: Arc<CatalogActor>,
        registry: ProviderRegistry,
        timeouts: Timeouts,
    ) -> Result<Self, WorkerError> {
        Self::start_inner(
            actor,
            registry,
            timeouts,
            CONSENT_TTL,
            WorkerGeneration::Fixture,
            None,
        )
    }

    #[cfg(feature = "native-profile-activation")]
    pub(crate) fn start_persisted(
        actor: Arc<CatalogActor>,
        registry: ProviderRegistry,
        timeouts: Timeouts,
        generation: PersistedGeneration,
    ) -> Result<Self, WorkerError> {
        Self::start_inner(
            actor,
            registry,
            timeouts,
            CONSENT_TTL,
            WorkerGeneration::Persisted(generation),
            None,
        )
    }

    #[cfg(feature = "native-profile-activation")]
    pub(crate) fn start_persisted_with_purge(
        actor: Arc<CatalogActor>,
        registry: ProviderRegistry,
        timeouts: Timeouts,
        generation: PersistedGeneration,
        purge: Arc<RwLock<PurgeSettings>>,
    ) -> Result<Self, WorkerError> {
        Self::start_inner(
            actor,
            registry,
            timeouts,
            CONSENT_TTL,
            WorkerGeneration::Persisted(generation),
            Some(purge),
        )
    }

    fn start_inner(
        actor: Arc<CatalogActor>,
        registry: ProviderRegistry,
        timeouts: Timeouts,
        consent_ttl: Duration,
        generation: WorkerGeneration,
        purge: Option<Arc<RwLock<PurgeSettings>>>,
    ) -> Result<Self, WorkerError> {
        if !actor
            .snapshot()
            .map_err(WorkerError::Store)?
            .capabilities
            .runtime
        {
            return Err(WorkerError::RuntimeDisabled);
        }
        validate_worker_timeouts(timeouts)?;
        generation.verify_current(&actor)?;
        // Same actual registry and actor enter the original worker thread.
        // No project route/permit is exposed; a legacy no-policy worker has
        // no authority to bind future project evidence.
        #[cfg(feature = "native-project-tool-evidence")]
        if let WorkerGeneration::Persisted(persisted) = &generation
            && let Some(authority) = &persisted.project_authority
        {
            authority
                .verify_current(&actor, &registry)
                .map_err(WorkerError::Runtime)?;
        }
        Self::spawn_owned(
            timeouts,
            move |transport, worker_identity, receiver, stop_rx| {
                run_worker(
                    actor,
                    registry,
                    transport,
                    worker_identity,
                    receiver,
                    stop_rx,
                    WorkerPolicy {
                        consent_ttl,
                        generation,
                        purge,
                    },
                )
            },
        )
    }

    // Shared sole worker/thread startup. The closure owns either the
    // existing OpenAI registry OR one protocol-bound owner, never both.
    fn spawn_owned<F, Fut>(timeouts: Timeouts, run: F) -> Result<Self, WorkerError>
    where
        F: FnOnce(Transport, Arc<()>, mpsc::Receiver<Message>, watch::Receiver<bool>) -> Fut
            + Send
            + 'static,
        Fut: std::future::Future<Output = ()> + 'static,
    {
        Self::spawn_owned_with_transport(move || Transport::new(timeouts), run)
    }

    // Private shared startup. Only the explicitly owned TLS fixture
    // acceptance may supply alternate transport construction.
    fn spawn_owned_with_transport<B, F, Fut>(build: B, run: F) -> Result<Self, WorkerError>
    where
        B: FnOnce() -> Result<Transport, pixh_provider::transport::Failure> + Send + 'static,
        F: FnOnce(Transport, Arc<()>, mpsc::Receiver<Message>, watch::Receiver<bool>) -> Fut
            + Send
            + 'static,
        Fut: std::future::Future<Output = ()> + 'static,
    {
        let (sender, receiver) = mpsc::channel(MAILBOX);
        let (stop, stop_rx) = watch::channel(false);
        let identity = Arc::new(());
        let accepting = Arc::new(AtomicBool::new(true));
        let worker_identity = identity.clone();
        let worker_accepting = accepting.clone();
        let (ready_tx, ready_rx) = sync::sync_channel(1);
        let thread = thread::Builder::new()
            .name("pixh-native-runtime".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let Ok(runtime) = result else {
                    let _ = ready_tx.send(Err(WorkerError::Startup));
                    return;
                };
                runtime.block_on(async move {
                    let Ok(transport) = build() else {
                        let _ = ready_tx.send(Err(WorkerError::Startup));
                        return;
                    };
                    if ready_tx.send(Ok(())).is_err() {
                        return;
                    }
                    run(transport, worker_identity, receiver, stop_rx).await;
                });
                worker_accepting.store(false, Ordering::Release);
            })
            .map_err(|_| WorkerError::Startup)?;
        let mut worker = Self {
            handle: NativeRuntimeHandle {
                sender,
                accepting,
                identity,
            },
            stop,
            thread: Some(thread),
            #[cfg(feature = "native-protocol-worker")]
            protocol_claim: None,
            #[cfg(feature = "native-team-profile-set-worker")]
            team_profile_set_claim: None,
        };
        match ready_rx.recv_timeout(ACK_WAIT) {
            Ok(Ok(())) => Ok(worker),
            Ok(Err(error)) => {
                worker.stop_and_join()?;
                Err(error)
            }
            Err(_) => {
                worker.stop_and_join()?;
                Err(WorkerError::OutcomeUnknown)
            }
        }
    }
    pub fn handle(&self) -> NativeRuntimeHandle {
        self.handle.clone()
    }
    pub fn shutdown(mut self) -> Result<(), WorkerError> {
        self.stop_and_join()
    }
    fn stop_and_join(&mut self) -> Result<(), WorkerError> {
        self.handle.accepting.store(false, Ordering::Release);
        self.stop.send_replace(true);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            // No automatic unlock after an abnormal join. Dropping the
            // move-only token deliberately leaves the actor claim locked.
            #[cfg(feature = "native-protocol-worker")]
            {
                let _ = self.protocol_claim.take();
            }
            #[cfg(feature = "native-team-profile-set-worker")]
            {
                let _ = self.team_profile_set_claim.take();
            }
            return Err(WorkerError::Join);
        }
        #[cfg(feature = "native-team-profile-set-worker")]
        if let Some(claim) = self.team_profile_set_claim.take() {
            claim.release_after_join()?;
        }
        #[cfg(feature = "native-protocol-worker")]
        if let Some(claim) = self.protocol_claim.take() {
            claim.release_after_join()?;
        }
        Ok(())
    }
}
impl Drop for NativeRuntimeWorker {
    fn drop(&mut self) {
        // Safety fallback: never silently detach a provider task/profile.
        // Explicit worker shutdown should be called off UI event loop.
        let _ = self.stop_and_join();
    }
}

fn close_queue(receiver: &mut mpsc::Receiver<Message>) {
    receiver.close();
    while let Ok(message) = receiver.try_recv() {
        message.closed();
    }
}

struct WorkerPolicy {
    consent_ttl: Duration,
    generation: WorkerGeneration,
    purge: Option<Arc<RwLock<PurgeSettings>>>,
}
async fn run_worker(
    actor: Arc<CatalogActor>,
    registry: ProviderRegistry,
    transport: Transport,
    identity: Arc<()>,
    mut receiver: mpsc::Receiver<Message>,
    mut stop: watch::Receiver<bool>,
    policy: WorkerPolicy,
) {
    let WorkerPolicy {
        consent_ttl,
        generation,
        purge,
    } = policy;
    let mut pending: Option<PendingConsent> = None;
    #[cfg(feature = "native-team-wave-rehearsal")]
    let mut wave_pending: Option<team_wave::PendingWave> = None;
    #[cfg(feature = "native-model-discovery")]
    let mut probe_pending: Option<models_probe::PendingProbe> = None;
    #[cfg(feature = "native-team-execution-product")]
    let mut team_pending: Option<PendingTeamConsent> = None;
    loop {
        if *stop.borrow() {
            break;
        }
        let expires = pending.as_ref().map(|p| p.deadline);
        #[cfg(feature = "native-team-wave-rehearsal")]
        let expires = expires.or_else(|| wave_pending.as_ref().map(|p| p.deadline));
        #[cfg(feature = "native-model-discovery")]
        let expires = expires.or_else(|| probe_pending.as_ref().map(|p| p.deadline));
        #[cfg(feature = "native-team-execution-product")]
        let expires = expires.or_else(|| team_pending.as_ref().map(|p| p.deadline));
        let message = tokio::select! {
            biased;
            _=stop.changed()=>break,
            _=async { if let Some(expires)=expires {tokio::time::sleep_until(expires).await} }, if expires.is_some()=>{
                pending=None;
                #[cfg(feature = "native-team-wave-rehearsal")]
                {wave_pending=None;}
                #[cfg(feature = "native-model-discovery")]
                {probe_pending=None;}
                #[cfg(feature = "native-team-execution-product")]
                {team_pending=None;}
                continue;
            },
            message=receiver.recv()=>match message{Some(message)=>message,None=>break},
        };
        let governed = purge
            .as_ref()
            .and_then(|settings| settings.read().ok().map(|guard| (*guard).clone()));
        let owner = RuntimeOwner::new(&actor, &registry, &transport).with_purge(governed);
        #[cfg(feature = "native-team-execution-product")]
        let team_busy = team_pending.is_some();
        #[cfg(not(feature = "native-team-execution-product"))]
        let team_busy = false;
        #[cfg(feature = "native-team-wave-rehearsal")]
        let team_busy = team_busy || wave_pending.is_some();
        #[cfg(feature = "native-model-discovery")]
        let probe_busy = probe_pending.is_some();
        #[cfg(not(feature = "native-model-discovery"))]
        let probe_busy = false;
        let (run, user, reply) = match message {
            #[cfg(feature = "native-team-mixed-wave")]
            Message::MixedWave(message) => {
                message.reject(WorkerError::RuntimeDisabled);
                continue;
            }
            #[cfg(feature = "native-team-wave-rehearsal")]
            Message::Wave(message) => {
                let mut context = team_wave::WaveContext {
                    actor: &actor,
                    registry: &registry,
                    generation: &generation,
                    transport: &transport,
                    identity: &identity,
                    consent_ttl,
                    receiver: &mut receiver,
                    stop: &mut stop,
                };
                if context
                    .handle(
                        message,
                        &mut wave_pending,
                        pending.is_some() || team_pending.is_some() || probe_busy,
                    )
                    .await
                {
                    break;
                }
                continue;
            }
            #[cfg(feature = "native-model-discovery")]
            Message::Probe(message) => {
                let mut context = models_probe::ProbeContext {
                    actor: &actor,
                    registry: &registry,
                    generation: &generation,
                    transport: &transport,
                    identity: &identity,
                    consent_ttl,
                    receiver: &mut receiver,
                    stop: &mut stop,
                };
                if context
                    .handle(message, &mut probe_pending, pending.is_some() || team_busy)
                    .await
                {
                    break;
                }
                continue;
            }
            #[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
            Message::ProjectProduct(start, reply) => {
                if pending.is_some() || team_busy || probe_busy {
                    let _ = reply.send(Err(WorkerError::Busy));
                    continue;
                }
                let authority = match generation.persisted_team().and_then(|g| {
                    g.project_authority
                        .as_ref()
                        .ok_or(WorkerError::RuntimeDisabled)
                }) {
                    Ok(authority) => authority,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        continue;
                    }
                };
                if reply.send(Ok(())).is_err() {
                    continue;
                }
                let cancel = start.cancellation();
                let mut mailbox_closed = false;
                {
                    let operation =
                        (*start).execute(&actor, &registry, authority, &transport, &mut stop);
                    tokio::pin!(operation);
                    loop {
                        tokio::select! {
                            biased;
                            _=&mut operation=>break,
                            message=receiver.recv(), if !mailbox_closed=>match message {
                                Some(message)=>message.reject(WorkerError::Busy),
                                None=>{ mailbox_closed=true; cancel.cancel(); }
                            }
                        }
                    }
                }
                if mailbox_closed || *stop.borrow() {
                    break;
                }
                continue;
            }
            #[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
            Message::ProjectInitialFixture(fixture, setup, revision, reply) => {
                if pending.is_some() || team_busy || probe_busy {
                    reject_initial_fixture(*fixture, reply, WorkerError::Busy);
                    continue;
                }
                if *stop.borrow() {
                    reject_initial_fixture(*fixture, reply, WorkerError::Closed);
                    break;
                }
                let authority = match generation.persisted_team().and_then(|g| {
                    g.project_authority
                        .as_ref()
                        .ok_or(WorkerError::RuntimeDisabled)
                }) {
                    Ok(authority) => authority,
                    Err(error) => {
                        reject_initial_fixture(*fixture, reply, error);
                        continue;
                    }
                };
                let run = match initial_fixture::admit(
                    &actor, &registry, authority, setup, revision, *fixture,
                ) {
                    Ok(run) => run,
                    Err(error) => {
                        let _ = reply.send(Err(WorkerError::Runtime(error)));
                        continue;
                    }
                };
                if execute_project_initial_fixture_owned(
                    &actor,
                    &registry,
                    authority,
                    &transport,
                    &mut receiver,
                    &mut stop,
                    run,
                    reply,
                )
                .await
                {
                    break;
                }
                continue;
            }
            #[cfg(feature = "native-team-execution-product")]
            Message::TeamPreview(request, reply) => {
                if pending.is_some() || team_busy || probe_busy {
                    let _ = reply.send(Err(WorkerError::Busy));
                    continue;
                }
                if *stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    break;
                }
                let result = (|| {
                    generation.verify_current(&actor)?;
                    let persisted = generation.persisted_team()?;
                    team_product::prepare(
                        &actor,
                        &registry,
                        request,
                        persisted.catalog_revision,
                        persisted.version,
                    )
                    .map_err(WorkerError::Runtime)
                })();
                match result {
                    Ok((prepared, display)) => {
                        let slot = Arc::new(());
                        let prompt = NativeTeamConsentPrompt {
                            identity: ConsentIdentity {
                                worker: identity.clone(),
                                slot: slot.clone(),
                            },
                            display,
                        };
                        if reply.send(Ok(prompt)).is_ok() {
                            team_pending = Some(PendingTeamConsent {
                                slot,
                                deadline: tokio::time::Instant::now() + consent_ttl,
                                prepared,
                            });
                        }
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
                continue;
            }
            #[cfg(feature = "native-team-execution-product")]
            Message::TeamDismiss(decision, reply) => {
                let result = take_team_pending(&mut team_pending, &identity, decision).map(|_| ());
                let _ = reply.send(result);
                continue;
            }
            #[cfg(feature = "native-team-execution-product")]
            Message::TeamApprove(decision, reply) => {
                if *stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    break;
                }
                let approved = match take_team_pending(&mut team_pending, &identity, decision) {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        continue;
                    }
                };
                if let Err(error) = generation.verify_current(&actor) {
                    let _ = reply.send(Err(error));
                    continue;
                }
                if tokio::time::Instant::now() >= approved.deadline {
                    let _ = reply.send(Err(WorkerError::ConsentInactive));
                    continue;
                }
                let run =
                    match team_product::admit(&actor, &registry, &transport, approved.prepared) {
                        Ok(run) => run,
                        Err(error) => {
                            let _ = reply.send(Err(WorkerError::Runtime(error)));
                            continue;
                        }
                    };
                let deadline = approved.deadline;
                if execute_team_owned(
                    &actor,
                    &registry,
                    &generation,
                    &mut receiver,
                    &mut stop,
                    run,
                    reply,
                    deadline,
                )
                .await
                {
                    break;
                }
                continue;
            }
            #[cfg(feature = "native-protocol-worker")]
            Message::Protocol(message) => {
                message.reject(WorkerError::RuntimeDisabled);
                continue;
            }
            #[cfg(feature = "native-team-profile-set-worker")]
            Message::TeamProfileSetRead(_, _, reply) => {
                let _ = reply.send(Err(WorkerError::RuntimeDisabled));
                continue;
            }
            Message::Profiles(reply) => {
                let _ = reply.send(generation.verify_current(&actor).map(|_| registry.list()));
                continue;
            }
            Message::Cancel(_, _, reply) => {
                let _ = reply.send(Err(WorkerError::Inactive));
                continue;
            }
            Message::Preview(draft, reply) => {
                if pending.is_some() || team_busy || probe_busy {
                    let _ = reply.send(Err(WorkerError::Busy));
                    continue;
                }
                if *stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    break;
                }
                if let Err(error) = generation.verify_current(&actor) {
                    let _ = reply.send(Err(error));
                    continue;
                }
                let (context_sha256, challenge) = match owner.prepare_consent(draft) {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = reply.send(Err(WorkerError::Runtime(error)));
                        continue;
                    }
                };
                let view = match registry.dispatch_consent_view(&challenge) {
                    Ok(view) => view,
                    Err(error) => {
                        let _ = reply.send(Err(WorkerError::Runtime(error.into())));
                        continue;
                    }
                };
                let slot = Arc::new(());
                let request_sha256 = view.request_sha256();
                let display = NativeConsentDisplay {
                    scope: draft.scope,
                    user_message: draft.user_message,
                    revision: draft.revision,
                    profile: view.profile_version(),
                    scheme: view.scheme().to_owned(),
                    host: view.host().to_owned(),
                    port: view.port(),
                    path: view.path().to_owned(),
                    model: view.model().as_str().to_owned(),
                    context_sha256: view.context_sha256(),
                    request_sha256,
                    message_count: view.message_count(),
                    content_bytes: view.content_bytes(),
                    credential_status: view.credential_status(),
                };
                let prompt = NativeConsentPrompt {
                    identity: ConsentIdentity {
                        worker: identity.clone(),
                        slot: slot.clone(),
                    },
                    display,
                };
                // A vanished preview receiver must not reserve the slot or
                // leave reusable authority. Reply delivers no prepared body.
                if reply.send(Ok(prompt)).is_ok() {
                    pending = Some(PendingConsent {
                        slot,
                        deadline: tokio::time::Instant::now() + consent_ttl,
                        draft,
                        context_sha256,
                        request_sha256,
                        challenge,
                    });
                }
                continue;
            }
            Message::Dismiss(decision, reply) => {
                let result = take_pending(&mut pending, &identity, decision).map(|_| ());
                let _ = reply.send(result);
                continue;
            }
            Message::Approve(decision, reply) => {
                if *stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    break;
                }
                let approved = match take_pending(&mut pending, &identity, decision) {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        continue;
                    }
                };
                if let Err(error) = generation.verify_current(&actor) {
                    let _ = reply.send(Err(error));
                    continue;
                }
                let user = approved.draft.user_message;
                let run = match owner.admit_consent(
                    approved.draft,
                    approved.context_sha256,
                    approved.request_sha256,
                    approved.challenge,
                    approved.deadline,
                ) {
                    Ok(run) => run,
                    Err(error) => {
                        let _ = reply.send(Err(WorkerError::Runtime(error)));
                        continue;
                    }
                };
                (run, user, reply)
            }
            Message::Start(approved, reply) => {
                if *stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    break;
                }
                if !Arc::ptr_eq(&identity, &approved.identity) {
                    let _ = reply.send(Err(WorkerError::WrongWorker));
                    continue;
                }
                // Persisted profiles require a real scoped native prompt.
                // The legacy trusted fixture marker has no such authority.
                if generation.requires_native_consent() {
                    let _ = reply.send(Err(WorkerError::ConsentInactive));
                    continue;
                }
                // Legacy trusted fixture API does not bypass a live native
                // consent prompt. No renderer start command is registered.
                if pending.is_some() || team_busy || probe_busy {
                    let _ = reply.send(Err(WorkerError::Busy));
                    continue;
                }
                let consent = ApprovedRun::confirmed_by_host(
                    approved.scope,
                    approved.user,
                    approved.expected_revision,
                    approved.context_sha256,
                    approved.profile,
                    registry.confirmed_approval(approved.profile, Operation::Dispatch),
                );
                let run = match owner.admit(consent) {
                    Ok(run) => run,
                    Err(error) => {
                        let _ = reply.send(Err(WorkerError::Runtime(error)));
                        continue;
                    }
                };
                (run, approved.user, reply)
            }
        };
        let key = run.key();
        let (completion_tx, completion) = sync::sync_channel(1);
        let preview = Arc::new(RwLock::new(String::new()));
        let ticket = RunTicket {
            preview: Arc::clone(&preview),
            admission: AdmissionReceipt {
                key,
                user_message: user,
                revision: run.admission_revision(),
            },
            completion,
        };
        if reply.send(Ok(ticket)).is_err() {
            // Receipt receiver disappeared before first provider poll.
            // Unique owner can prove no attempt. No effect/retry.
            let _ = run.abandon_before_dispatch();
            continue;
        }
        if *stop.borrow() {
            let _ = completion_tx.send(Err(run.abandon_before_dispatch()));
            break;
        }
        if generation.verify_current(&actor).is_err() {
            // Positive local ownership still proves this exact admitted
            // request was never polled. Settle that fact, not a remote
            // effect or a second admission.
            let _ = completion_tx.send(Err(run.abandon_before_dispatch()));
            continue;
        }
        let cancel = run.cancel_handle();
        let execution = run.execute_observed(|text| {
            if let Ok(mut buffer) = preview.write() {
                buffer.push_str(text);
            }
        });
        tokio::pin!(execution);
        let mut closing = false;
        // Existing transport bounded overall/idle timeout protects
        // join even if a cancellation CAS is rejected/unknown.
        let result = loop {
            tokio::select! {
                biased;
                _=stop.changed(), if !closing=>{
                    closing=true;
                    close_queue(&mut receiver);
                    if let Ok(snapshot)=actor.snapshot(){
                        let _=cancel.cancel(snapshot.revision);
                    }
                    // Shutdown is a local safety stop even if its
                    // durable cancel CAS was refused/unavailable.
                    // Never claim that the latch or remote stop won.
                    cancel.halt_local_for_shutdown();
                }
                result=&mut execution=>break result,
                message=receiver.recv(), if !closing=>{
                    match message{
                        Some(Message::Start(_,reply) | Message::Approve(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                        Some(Message::Preview(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                        #[cfg(feature = "native-model-discovery")]
                        Some(Message::Probe(message))=>message.reject(WorkerError::Busy),
                        Some(Message::Dismiss(_,reply))=>{let _=reply.send(Err(WorkerError::ConsentInactive));}
                        #[cfg(feature = "native-team-execution-product")]
                        Some(Message::TeamPreview(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    #[cfg(feature = "native-team-wave-rehearsal")]
                    Some(Message::Wave(message))=>message.reject(WorkerError::Busy),
                    #[cfg(feature="native-team-mixed-wave")]
                    Some(Message::MixedWave(message))=>message.reject(WorkerError::RuntimeDisabled),
                        #[cfg(feature = "native-team-execution-product")]
                        Some(Message::TeamApprove(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                        #[cfg(feature = "native-team-execution-product")]
                        Some(Message::TeamDismiss(_,reply))=>{let _=reply.send(Err(WorkerError::ConsentInactive));}
                        #[cfg(feature = "native-protocol-worker")]
                        Some(Message::Protocol(message))=>message.reject(WorkerError::Busy),
                    #[cfg(feature = "native-team-profile-set-worker")]
                    Some(Message::TeamProfileSetRead(_,_,reply))=>{let _=reply.send(Err(WorkerError::RuntimeDisabled));},
                        #[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
                        Some(Message::ProjectProduct(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                        #[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
                        Some(Message::ProjectInitialFixture(fixture,_,_,reply))=>reject_initial_fixture(*fixture,reply,WorkerError::Busy),
                        Some(Message::Profiles(reply))=>{let _=reply.send(generation.verify_current(&actor).map(|_| registry.list()));}
                        Some(Message::Cancel(target,revision,reply))=>{
                            let result=if target==key{
                                cancel.cancel(revision).map_err(WorkerError::Runtime)
                            }else{Err(WorkerError::Inactive)};
                            let _=reply.send(result);
                        }
                        None=>{
                            closing=true;
                            if let Ok(snapshot)=actor.snapshot(){
                                let _=cancel.cancel(snapshot.revision);
                            }
                            cancel.halt_local_for_shutdown();
                        }
                    }
                }
            }
        };
        if let Ok(mut buffer) = preview.write() {
            buffer.clear();
        }
        let _ = completion_tx.send(result);
        if closing {
            break;
        }
    }
    close_queue(&mut receiver);
}

#[cfg(feature = "native-team-execution-product")]
fn take_team_pending(
    pending: &mut Option<PendingTeamConsent>,
    worker: &Arc<()>,
    identity: ConsentIdentity,
) -> Result<PendingTeamConsent, WorkerError> {
    if !Arc::ptr_eq(worker, &identity.worker) {
        return Err(WorkerError::WrongWorker);
    }
    let current = pending.as_ref().ok_or(WorkerError::ConsentInactive)?;
    if !Arc::ptr_eq(&current.slot, &identity.slot) {
        return Err(WorkerError::ConsentInactive);
    }
    let current = pending.take().ok_or(WorkerError::ConsentInactive)?;
    if tokio::time::Instant::now() >= current.deadline {
        return Err(WorkerError::ConsentInactive);
    }
    Ok(current)
}

/// Same native worker slot/registry/receiver; no second task runner.
#[cfg(feature = "native-team-execution-product")]
#[allow(clippy::too_many_arguments)]
async fn execute_team_owned(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    generation: &WorkerGeneration,
    receiver: &mut mpsc::Receiver<Message>,
    stop: &mut watch::Receiver<bool>,
    run: team_product::ActiveTeam<'_>,
    reply: Reply<TeamRunTicket>,
    deadline: tokio::time::Instant,
) -> bool {
    let target = run.target;
    let (completion_tx, completion) = sync::sync_channel(1);
    let ticket = TeamRunTicket {
        key: target.key,
        task: target.task,
        revision: run.admission.revision,
        completion,
    };
    if reply.send(Ok(ticket)).is_err() {
        let _ = run.abandon();
        return false;
    }
    if *stop.borrow()
        || tokio::time::Instant::now() >= deadline
        || generation.verify_current(actor).is_err()
    {
        let _ = completion_tx.send(run.abandon());
        return *stop.borrow();
    }
    let cancellation = Cancellation::new();
    let execution = run.execute(&cancellation);
    tokio::pin!(execution);
    let mut closing = false;
    let result = loop {
        tokio::select! {
            biased;
            _=stop.changed(),if !closing=>{
                closing=true;close_queue(receiver);
                if let Ok(snapshot)=actor.snapshot(){
                    let _=actor.settle_team_execution(snapshot.revision,TeamSettlement::Cancel{target});
                }
                cancellation.cancel();
            }
            result=&mut execution=>break result,
            message=receiver.recv(),if !closing=>{
                match message{
                    Some(Message::Start(_,reply)|Message::Approve(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    Some(Message::Preview(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                        #[cfg(feature = "native-model-discovery")]
                        Some(Message::Probe(message))=>message.reject(WorkerError::Busy),
                    Some(Message::Dismiss(_,reply))=>{let _=reply.send(Err(WorkerError::ConsentInactive));}
                    Some(Message::TeamPreview(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    #[cfg(feature = "native-team-wave-rehearsal")]
                    Some(Message::Wave(message))=>message.reject(WorkerError::Busy),
                    #[cfg(feature="native-team-mixed-wave")]
                    Some(Message::MixedWave(message))=>message.reject(WorkerError::RuntimeDisabled),
                    Some(Message::TeamApprove(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    Some(Message::TeamDismiss(_,reply))=>{let _=reply.send(Err(WorkerError::ConsentInactive));}
                    #[cfg(feature = "native-protocol-worker")]
                    Some(Message::Protocol(message))=>message.reject(WorkerError::Busy),
                    #[cfg(feature = "native-team-profile-set-worker")]
                    Some(Message::TeamProfileSetRead(_,_,reply))=>{let _=reply.send(Err(WorkerError::RuntimeDisabled));},
                    #[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
                    Some(Message::ProjectProduct(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    #[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
                    Some(Message::ProjectInitialFixture(fixture,_,_,reply))=>reject_initial_fixture(*fixture,reply,WorkerError::Busy),
                    Some(Message::Profiles(reply))=>{let _=reply.send(generation.verify_current(actor).map(|_|registry.list()));}
                    Some(Message::Cancel(key,revision,reply))=>{
                        let result=if key==target.key{
                            match actor.settle_team_execution(revision,TeamSettlement::Cancel{target}) {
                                Ok(receipt) if receipt.intent.is_none()=>{
                                    cancellation.cancel();
                                    Ok(receipt)
                                }
                                Ok(_)|Err(StoreError::OutcomeUnknown)=>{
                                    cancellation.cancel();
                                    Err(WorkerError::Runtime(RuntimeError::CancellationUnknown))
                                }
                                Err(error)=>Err(WorkerError::Store(error)),
                            }
                        }else{Err(WorkerError::Inactive)};
                        let _=reply.send(result);
                    }
                    None=>{
                        closing=true;
                        if let Ok(snapshot)=actor.snapshot(){
                            let _=actor.settle_team_execution(snapshot.revision,TeamSettlement::Cancel{target});
                        }
                        cancellation.cancel();
                    }
                }
            }
        }
    };
    let _ = completion_tx.send(result);
    closing
}

#[cfg(all(target_os = "linux", feature = "native-project-initial-e2e-rehearsal"))]
#[allow(clippy::too_many_arguments)]
async fn execute_project_initial_fixture_owned(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    authority: &crate::project_evidence::ProjectProviderAuthority,
    transport: &Transport,
    receiver: &mut mpsc::Receiver<Message>,
    stop: &mut watch::Receiver<bool>,
    run: ActiveInitialFixture,
    reply: Reply<ProjectInitialFixtureRunTicket>,
) -> bool {
    let (completion_tx, completion) = sync::sync_channel(1);
    let (acknowledgement, acknowledged) = tokio::sync::oneshot::channel();
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-local-read-e2e-rehearsal"
    ))]
    let (local_review_tx, local_review) = if run.local_read_rehearsal() {
        let (tx, rx) = sync::sync_channel(1);
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    let (disclosure_channels, disclosure_review, disclosure_arm) = if run.continuation_rehearsal() {
        let (review_tx, review_rx) = sync::sync_channel(1);
        let (arm_tx, arm_rx) = sync::sync_channel(1);
        (
            Some(initial_fixture::DisclosureChannels { review_tx, arm_tx }),
            Some(review_rx),
            Some(arm_rx),
        )
    } else {
        (None, None, None)
    };
    let ticket = ProjectInitialFixtureRunTicket {
        key: run.key(),
        revision: run.revision(),
        completion,
        acknowledgement: Some(acknowledgement),
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-local-read-e2e-rehearsal"
        ))]
        local_review,
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-continuation-e2e-rehearsal"
        ))]
        disclosure_review,
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-continuation-e2e-rehearsal"
        ))]
        disclosure_arm,
    };
    // The buffered reply is not proof of receipt. Only positive one-shot
    // ACK from the trusted handle authorizes the first poll. Timeout/drop
    // and shutdown always retire the owned preparation without a POST.
    if reply.send(Ok(ticket)).is_err() {
        let _ = run.abandon(actor);
        return *stop.borrow();
    }
    let (accepted, closing) = if *stop.borrow() {
        (false, true)
    } else {
        tokio::select! {
            biased;
            _=stop.changed()=>(false,true),
            _=tokio::time::sleep(PROJECT_INITIAL_ACK_WAIT)=>(false,false),
            received=acknowledged=>(received.is_ok(),false),
        }
    };
    if !accepted || closing || *stop.borrow() {
        let _ = completion_tx.send(run.abandon(actor));
        return closing || *stop.borrow();
    }
    let cancellation = Cancellation::new();
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    let execution = run.execute(
        actor,
        registry,
        authority,
        transport,
        &cancellation,
        initial_fixture::FixtureReviewChannels {
            local_review: local_review_tx,
            disclosure_channels,
        },
    );
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-local-read-e2e-rehearsal",
        not(feature = "native-project-continuation-e2e-rehearsal")
    ))]
    let execution = run.execute(
        actor,
        registry,
        authority,
        transport,
        &cancellation,
        initial_fixture::FixtureReviewChannels {
            local_review: local_review_tx,
        },
    );
    #[cfg(not(feature = "native-project-local-read-e2e-rehearsal"))]
    let execution = run.execute(actor, registry, authority, transport, &cancellation);
    tokio::pin!(execution);
    let mut closing = false;
    let result = loop {
        tokio::select! {
            biased;
            _=stop.changed(), if !closing=>{
                closing=true;
                close_queue(receiver);
                cancellation.cancel();
            }
            result=&mut execution=>break result,
            message=receiver.recv(),if !closing=>{
                match message{
                    Some(Message::Start(_,reply)|Message::Approve(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    Some(Message::Preview(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                        #[cfg(feature = "native-model-discovery")]
                        Some(Message::Probe(message))=>message.reject(WorkerError::Busy),
                    Some(Message::Dismiss(_,reply))=>{let _=reply.send(Err(WorkerError::ConsentInactive));}
                    Some(Message::TeamPreview(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    #[cfg(feature = "native-team-wave-rehearsal")]
                    Some(Message::Wave(message))=>message.reject(WorkerError::Busy),
                    #[cfg(feature="native-team-mixed-wave")]
                    Some(Message::MixedWave(message))=>message.reject(WorkerError::RuntimeDisabled),
                    Some(Message::TeamApprove(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    Some(Message::TeamDismiss(_,reply))=>{let _=reply.send(Err(WorkerError::ConsentInactive));}
                    #[cfg(feature = "native-protocol-worker")]
                    Some(Message::Protocol(message))=>message.reject(WorkerError::Busy),
                    #[cfg(feature = "native-team-profile-set-worker")]
                    Some(Message::TeamProfileSetRead(_,_,reply))=>{let _=reply.send(Err(WorkerError::RuntimeDisabled));},
                    #[cfg(all(target_os = "linux", feature = "native-project-initial-product"))]
                    Some(Message::ProjectProduct(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                    Some(Message::ProjectInitialFixture(fixture,_,_,reply))=>reject_initial_fixture(*fixture,reply,WorkerError::Busy),
                    Some(Message::Profiles(reply))=>{let _=reply.send(authority.verify_current(actor,registry).map(|_|registry.list()).map_err(WorkerError::Runtime));}
                    Some(Message::Cancel(_,_,reply))=>{let _=reply.send(Err(WorkerError::Inactive));}
                    None=>{closing=true;cancellation.cancel();}
                }
            }
        }
    };
    // The transport future and its owned server have returned before any
    // opaque local-stop proof is handed to the actor. No background POST.
    let _ = completion_tx.send(result);
    closing
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{RunPhase, WorkspaceEpoch, WorkspaceId};
    use pixh_host::HostProfile;
    use pixh_provider::{
        profile::AuthenticationMode,
        registry::{ApprovedProfile, ModelId},
        transport::Endpoint,
    };
    use pixh_store::{HostCapabilities, ModelEndReason};
    use std::{fs, net::TcpListener, path::PathBuf};

    // Fixed private disposable test only; no default/user profile paths.
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dropped_admission_receiver_ends_exact_unpolled_run_without_post() {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("pixh-worker-abandoned-{}", std::process::id()));
        // Exclusive creation before constructing the deletion guard; never
        // remove a pre-existing path even if a previous fixture left it.
        let builder = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut b = fs::DirBuilder::new();
                b.mode(0o700);
                b
            }
            #[cfg(not(unix))]
            {
                fs::DirBuilder::new()
            }
        };
        builder.create(&path).unwrap();
        let scratch = Scratch(path);
        let actor = Arc::new(
            CatalogActor::open_with_body_storage(
                HostProfile::open(&scratch.0.join("profile")).unwrap(),
                HostCapabilities {
                    runtime: true,
                    teams: true,
                },
            )
            .unwrap(),
        );
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 1)
            .unwrap();
        let user = actor
            .append_user_message_local(1, scope, "lost ack input")
            .unwrap()
            .request_id;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut registry = ProviderRegistry::new();
        let profile = registry
            .create(ApprovedProfile::confirmed_by_host(
                Endpoint::loopback_http(&format!(
                    "http://{}/v1/chat/completions",
                    listener.local_addr().unwrap()
                ))
                .unwrap(),
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::Anonymous,
            ))
            .unwrap();
        let worker = NativeRuntimeWorker::start(
            actor.clone(),
            registry,
            Timeouts {
                connect: Duration::from_secs(3),
                idle: Duration::from_secs(5),
                overall: Duration::from_secs(10),
            },
        )
        .unwrap();
        let handle = worker.handle();
        let context = actor.read_model_context(scope, user, 2).unwrap();
        let (reply, receiver) = sync::sync_channel(1);
        drop(receiver);
        let approved = handle.confirmed_by_host(scope, user, 2, context.sha256, profile.version);
        assert!(
            handle
                .sender
                .try_send(Message::Start(approved, reply))
                .is_ok()
        );
        // FIFO barrier on the same mailbox after the real lost receipt.
        assert_eq!(handle.profiles().unwrap(), vec![profile]);
        let status = actor.read_model_for_user(scope, user, 4).unwrap().unwrap();
        assert_eq!(status.run.phase, RunPhase::Closed);
        assert_eq!(status.termination, Some(ModelEndReason::NotAttempted));
        assert!(status.run.result_id.is_none());
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        worker.shutdown().unwrap();
        Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    }
    #[test]
    fn committed_admission_readback_movement_settles_only_exact_unpolled_owner() {
        use pixh_core::{DispatchFence, Intent};
        use pixh_store::{Disposition, ModelSelection};
        use serde_json::json;

        for case in ["cancel", "other-cas", "stale-fence", "unknown-receipt"] {
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "pixh-worker-admission-readback-{}-{case}",
                std::process::id()
            ));
            let builder = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut b = fs::DirBuilder::new();
                    b.mode(0o700);
                    b
                }
                #[cfg(not(unix))]
                {
                    fs::DirBuilder::new()
                }
            };
            // Own the temporary directory before creating its deletion guard.
            builder.create(&path).unwrap();
            let scratch = Scratch(path);
            let actor = CatalogActor::open_with_body_storage(
                HostProfile::open(&scratch.0.join("profile")).unwrap(),
                HostCapabilities {
                    runtime: true,
                    teams: true,
                },
            )
            .unwrap();
            let scope = TranscriptScope {
                workspace: WorkspaceId::new(1).unwrap(),
                epoch: WorkspaceEpoch::new(1).unwrap(),
            };
            actor
                .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 1)
                .unwrap();
            let user = actor
                .append_user_message_local(1, scope, "readback race input")
                .unwrap()
                .request_id;
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let mut registry = ProviderRegistry::new();
            let profile = registry
                .create(ApprovedProfile::confirmed_by_host(
                    Endpoint::loopback_http(&format!(
                        "http://{}/v1/chat/completions",
                        listener.local_addr().unwrap()
                    ))
                    .unwrap(),
                    ModelId::new("fixture").unwrap(),
                    AuthenticationMode::Anonymous,
                ))
                .unwrap();
            let transport = Transport::new(Timeouts {
                connect: Duration::from_secs(3),
                idle: Duration::from_secs(5),
                overall: Duration::from_secs(10),
            })
            .unwrap();
            let owner = RuntimeOwner::new(&actor, &registry, &transport);
            let context = actor.read_model_context(scope, user, 2).unwrap();
            let messages = owner.messages(scope, user, 2).unwrap();
            let prepared = registry
                .prepare_execution(
                    registry.confirmed_approval(profile.version, Operation::Dispatch),
                    context.sha256,
                    profile.model.clone(),
                    json!({"model":profile.model.as_str(),"messages":messages,"stream":true,"n":1}),
                )
                .unwrap();
            let selection = ModelSelection {
                profile_id: profile.version.id().get(),
                profile_revision: profile.version.revision(),
                model: prepared.model().as_str().to_owned(),
                context_sha256: context.sha256,
            };
            let receipt = actor
                .admit_model_run(2, scope, user, selection.clone())
                .unwrap();
            let Some(Intent::Launch { key, fence }) = receipt.intent else {
                panic!("expected exact fresh launch receipt");
            };
            assert_eq!(receipt.disposition, Disposition::Committed);
            assert_eq!(receipt.revision, 3);

            // Deterministically place trusted durable actor movement between
            // the actual admission commit and the exact handoff readback.
            // No external provider future is ever polled.
            let received = match case {
                "cancel" => {
                    assert_eq!(actor.cancel_model_admission(3, key).unwrap().revision, 4);
                    Ok(receipt)
                }
                "other-cas" => {
                    assert_eq!(
                        actor
                            .create_workspace(
                                3,
                                WorkspaceId::new(2).unwrap(),
                                WorkspaceEpoch::new(1).unwrap(),
                                "Other",
                                1
                            )
                            .unwrap(),
                        4
                    );
                    Ok(receipt)
                }
                "stale-fence" => Ok(CommitReceipt {
                    intent: Some(Intent::Launch {
                        key,
                        fence: DispatchFence::from_persisted(fence.get() + 1).unwrap(),
                    }),
                    ..receipt
                }),
                "unknown-receipt" => Err(StoreError::OutcomeUnknown),
                _ => unreachable!(),
            };
            let err =
                match owner.finish_admission(received, scope, user, 2, selection.clone(), prepared)
                {
                    Ok(_) => panic!("stale/unknown admission must not return execution authority"),
                    Err(err) => err,
                };
            let snapshot = actor.snapshot().unwrap();
            let status = actor
                .read_model_for_user(scope, user, snapshot.revision)
                .unwrap()
                .unwrap();
            assert_eq!(status.run.key, key);
            assert_eq!(status.run.fence, Some(fence));
            assert_eq!(status.binding.selection, selection);
            assert!(status.run.result_id.is_none());
            if matches!(case, "cancel" | "other-cas") {
                assert!(matches!(err, RuntimeError::Ended {
                    reason: ModelEndReason::NotAttempted, receipt: terminal, provider: None,
                } if terminal.revision == 5 && terminal.disposition == Disposition::Committed && terminal.intent.is_none()));
                assert_eq!(status.run.phase, RunPhase::Closed);
                assert_eq!(status.termination, Some(ModelEndReason::NotAttempted));
                assert_eq!(status.run.cancel_requested, case == "cancel");
                assert!(matches!(
                    actor.admit_model_run(5, scope, user, selection),
                    Err(StoreError::RequestConflict)
                ));
            } else {
                assert!(matches!(
                    (case, err),
                    ("stale-fence", RuntimeError::UnconfirmedCompletion)
                        | (
                            "unknown-receipt",
                            RuntimeError::Store(StoreError::OutcomeUnknown)
                        )
                ));
                assert_eq!(snapshot.revision, 3);
                assert_eq!(status.run.phase, RunPhase::DispatchUncertain);
                assert!(status.termination.is_none());
            }
            assert!(
                matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
            );
            actor.shutdown().unwrap();
        }
    }
    #[test]
    fn consent_expiry_and_lost_ack_never_dispatch() {
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "pixh-worker-consent-expired-{}",
            std::process::id()
        ));
        let builder = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut b = fs::DirBuilder::new();
                b.mode(0o700);
                b
            }
            #[cfg(not(unix))]
            {
                fs::DirBuilder::new()
            }
        };
        builder.create(&path).unwrap();
        let scratch = Scratch(path);
        let actor = Arc::new(
            CatalogActor::open_with_body_storage(
                HostProfile::open(&scratch.0.join("profile")).unwrap(),
                HostCapabilities {
                    runtime: true,
                    teams: true,
                },
            )
            .unwrap(),
        );
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 1)
            .unwrap();
        let user = actor
            .append_user_message_local(1, scope, "expiry fixture")
            .unwrap()
            .request_id;
        let mut rev = 2;
        if actor.snapshot().unwrap().selected_workspace_id.as_deref() != Some("1") {
            rev = actor.select_workspace(rev, Some(scope.workspace)).unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut registry = ProviderRegistry::new();
        let profile = registry
            .create(ApprovedProfile::confirmed_by_host(
                Endpoint::loopback_http(&format!(
                    "http://{}/v1/chat/completions",
                    listener.local_addr().unwrap()
                ))
                .unwrap(),
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::Anonymous,
            ))
            .unwrap();
        // Private test-only short duration via start_inner; public startup
        // always uses production fixed bound.
        let worker = NativeRuntimeWorker::start_inner(
            actor.clone(),
            registry,
            Timeouts {
                connect: Duration::from_secs(3),
                idle: Duration::from_secs(5),
                overall: Duration::from_secs(10),
            },
            Duration::from_secs(1),
            WorkerGeneration::Fixture,
            None,
        )
        .unwrap();
        let handle = worker.handle();
        let draft = ConsentDraft {
            scope,
            user_message: user,
            revision: rev,
            profile: profile.version,
        };
        let (reply, receiver) = sync::sync_channel(1);
        drop(receiver);
        assert!(
            handle
                .sender
                .try_send(Message::Preview(draft, reply))
                .is_ok()
        );
        assert_eq!(handle.profiles().unwrap(), vec![profile.clone()]);
        let prompt = handle
            .preview_consent(scope, user, rev, profile.version)
            .unwrap();
        thread::sleep(Duration::from_millis(1200));
        let fresh = handle
            .preview_consent(scope, user, rev, profile.version)
            .unwrap();
        assert!(matches!(
            handle.approve_consent_by_host(prompt),
            Err(WorkerError::ConsentInactive)
        ));
        assert_eq!(actor.snapshot().unwrap().revision, rev);
        assert!(
            actor
                .read_model_for_user(scope, user, rev)
                .unwrap()
                .is_none()
        );
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        assert!(matches!(
            handle.preview_consent(scope, user, rev, profile.version),
            Err(WorkerError::Busy)
        ));
        handle.dismiss_consent(fresh).unwrap();
        let prompt = handle
            .preview_consent(scope, user, rev, profile.version)
            .unwrap();
        let (reply, receiver) = sync::sync_channel(1);
        drop(receiver);
        assert!(
            handle
                .sender
                .try_send(Message::Approve(prompt.identity, reply))
                .is_ok()
        );
        assert_eq!(handle.profiles().unwrap(), vec![profile]);
        let result = actor
            .read_model_for_user(scope, user, rev + 2)
            .unwrap()
            .unwrap();
        assert_eq!(result.run.phase, RunPhase::Closed);
        assert_eq!(result.termination, Some(ModelEndReason::NotAttempted));
        assert!(result.run.result_id.is_none());
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        worker.shutdown().unwrap();
        Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    }
}
