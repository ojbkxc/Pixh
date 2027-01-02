//! Explicit Linux-only private fixture composition on the original
//! persisted native worker and sole owned v7 actor. No ordinary IPC, caller
//! profile, external endpoint/key, OS prompt claim, local read or continuation.
use super::*;
use crate::{
    profile_activation::{
        ActivatedProfileWorker, ActivationError,
        activate_current_profile_worker_for_transport_with_purge,
    },
    worker::{ProjectInitialFixtureRunTicket, WorkerError},
};
use pixh_provider::{
    registry::{
        ActivationCredential,
        project_evidence::owned_loopback_fixture::{FIXTURE_MODEL, OwnedInitialLoopbackFixture},
    },
    transport::{Cancellation, Timeouts, Transport},
};
use pixh_store::{
    ConsumedProjectInitialArm, PrivateProjectFixtureRuntimeLease, PrivateProjectFixtureSetup,
    ProjectInitialFixtureOutcome, TeamMemberProfileRequest, purge::PurgeSettings,
};
use std::sync::{Arc, RwLock};
#[cfg(all(
    target_os = "linux",
    feature = "native-project-continuation-e2e-rehearsal"
))]
#[path = "continuation_fixture.rs"]
mod continuation_fixture;
#[cfg(all(
    target_os = "linux",
    feature = "native-project-continuation-e2e-rehearsal"
))]
pub(crate) use continuation_fixture::DisclosureChannels;
#[cfg(all(
    target_os = "linux",
    feature = "native-project-continuation-e2e-rehearsal"
))]
pub use continuation_fixture::{
    ProjectContinuationFixtureReadback, ProjectFixtureDisclosureArmNotice,
    ProjectFixtureDisclosureReview,
};
#[cfg(all(
    target_os = "linux",
    feature = "native-project-continuation-e2e-rehearsal"
))]
use pixh_provider::registry::project_evidence::owned_continuation_fixture::{
    OwnedContinuationLoopbackFixture, OwnedContinuationPhase,
};

#[cfg(all(
    target_os = "linux",
    feature = "native-project-local-read-e2e-rehearsal"
))]
pub(crate) struct FixtureReviewChannels {
    pub(crate) local_review: Option<std::sync::mpsc::SyncSender<ProjectFixtureLocalReview>>,
    #[cfg(feature = "native-project-continuation-e2e-rehearsal")]
    pub(crate) disclosure_channels: Option<DisclosureChannels>,
}

pub(crate) enum FixtureSocket {
    Initial(OwnedInitialLoopbackFixture),
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    Continuation(OwnedContinuationLoopbackFixture),
}
impl FixtureSocket {
    fn destination(&self) -> &str {
        match self {
            Self::Initial(f) => f.destination(),
            #[cfg(all(
                target_os = "linux",
                feature = "native-project-continuation-e2e-rehearsal"
            ))]
            Self::Continuation(f) => f.destination(),
        }
    }
    pub(crate) fn untouched(self) -> Result<(), pixh_provider::registry::project_evidence::Error> {
        match self {
            Self::Initial(f) => f.untouched(),
            #[cfg(all(
                target_os = "linux",
                feature = "native-project-continuation-e2e-rehearsal"
            ))]
            Self::Continuation(f) => f.untouched(),
        }
    }
    fn continuation(&self) -> bool {
        match self {
            Self::Initial(_) => false,
            #[cfg(all(
                target_os = "linux",
                feature = "native-project-continuation-e2e-rehearsal"
            ))]
            Self::Continuation(_) => true,
        }
    }
    fn stop_without_dispatch(self, preparation: VerifiedInitialPreparation) -> (Result<(),pixh_provider::registry::project_evidence::Error>,pixh_provider::registry::project_evidence::owned_loopback_fixture::InitialFixtureStopEvidence){
        match self {
            Self::Initial(f) => f.stop_without_dispatch(preparation),
            #[cfg(all(
                target_os = "linux",
                feature = "native-project-continuation-e2e-rehearsal"
            ))]
            Self::Continuation(f) => f.stop_without_dispatch(preparation),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FixtureRunReadback {
    Initial(ProjectInitialFixtureReadback),
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    Continuation(ProjectContinuationFixtureReadback),
}
fn wrap_initial(
    continuation: bool,
    outcome: ProjectInitialFixtureOutcome,
    posts: Option<u8>,
) -> FixtureRunReadback {
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    if continuation {
        return FixtureRunReadback::Continuation(ProjectContinuationFixtureReadback {
            outcome: pixh_store::ProjectContinuationFixtureOutcome::BeforeDisclosure(outcome),
            verified_posts: posts,
        });
    }
    let _ = continuation;
    FixtureRunReadback::Initial(ProjectInitialFixtureReadback {
        outcome,
        verified_posts: posts,
    })
}

/// Existing real persisted native worker. The fixture lease can only come
/// from the store-owned disposable scratch and does not expose credentials.
pub struct PrivateInitialFixtureWorker {
    worker: Option<ActivatedProfileWorker>,
    setup: PrivateProjectFixtureSetup,
    revision: u64,
    started: bool,
}
impl PrivateInitialFixtureWorker {
    pub fn activate(
        lease: PrivateProjectFixtureRuntimeLease,
        timeouts: Timeouts,
    ) -> Result<Self, ActivationError> {
        let (actor, setup) = lease.into_restricted_actor();
        let worker = activate_current_profile_worker_for_transport_with_purge(
            Arc::clone(&actor),
            setup.provider_catalog_revision,
            setup.profile,
            ActivationCredential::from_native_input(None),
            timeouts,
            Arc::new(RwLock::new(PurgeSettings::default())),
            ProfileSetupTransport::LocalLoopbackAnonymous,
        )?;
        let result = (|| {
            let version = worker.profile_version();
            if version.id().get() != setup.profile.id
                || setup.profile.revision.checked_add(1) != Some(version.revision())
                || setup.provider_catalog_revision.checked_add(1) != Some(worker.catalog_revision())
                || worker.setup_transport() != Some(ProfileSetupTransport::LocalLoopbackAnonymous)
                || worker.summary().credential_status
                    != pixh_provider::profile::CredentialStatus::Anonymous
            {
                return Err(ActivationError::BindingMismatch);
            }
            let preview = actor.preview_team_member_profile(TeamMemberProfileRequest {
                scope: setup.scope,
                expected_revision: setup.revision,
                member: setup.member,
                member_revision: setup.member_revision,
                expected_binding_revision: None,
                provider_catalog_revision: worker.catalog_revision(),
                profile: ProviderVersion {
                    id: version.id().get(),
                    revision: version.revision(),
                },
            })?;
            let (receipt, binding) = actor.bind_team_member_profile(preview)?;
            if receipt.revision != setup.revision + 1
                || receipt.intent.is_some()
                || binding.profile.id != setup.profile.id
                || binding.profile.revision != version.revision()
                || binding.provider_catalog_revision != worker.catalog_revision()
            {
                return Err(ActivationError::BindingMismatch);
            }
            Ok(receipt.revision)
        })();
        match result {
            Ok(revision) => Ok(Self {
                worker: Some(worker),
                setup,
                revision,
                started: false,
            }),
            Err(error) => {
                worker.shutdown().map_err(ActivationError::Worker)?;
                Err(error)
            }
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Explicit single-use synthetic fixture action. A stale revision is a
    /// definite refusal (zero POST), never a reason to retry this socket.
    pub fn run(
        &mut self,
        fixture: OwnedInitialLoopbackFixture,
        expected_revision: u64,
    ) -> Result<ProjectInitialFixtureRunTicket, WorkerError> {
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-continuation-e2e-rehearsal"
        ))]
        if self.setup.continuation_rehearsal {
            fixture
                .untouched()
                .map_err(|_| WorkerError::OutcomeUnknown)?;
            return Err(WorkerError::Inactive);
        }
        if self.started {
            fixture
                .untouched()
                .map_err(|_| WorkerError::OutcomeUnknown)?;
            return Err(WorkerError::Inactive);
        }
        self.started = true;
        self.worker
            .as_ref()
            .ok_or(WorkerError::Closed)?
            .handle()
            .project_initial_fixture(fixture, self.setup, expected_revision)
    }
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    pub fn run_continuation(
        &mut self,
        fixture: OwnedContinuationLoopbackFixture,
        expected_revision: u64,
    ) -> Result<ProjectInitialFixtureRunTicket, WorkerError> {
        if self.started || !self.setup.continuation_rehearsal {
            fixture
                .untouched()
                .map_err(|_| WorkerError::OutcomeUnknown)?;
            return Err(WorkerError::Inactive);
        }
        self.started = true;
        self.worker
            .as_ref()
            .ok_or(WorkerError::Closed)?
            .handle()
            .project_continuation_fixture(fixture, self.setup, expected_revision)
    }
    pub fn shutdown(mut self) -> Result<(), WorkerError> {
        self.worker.take().ok_or(WorkerError::Closed)?.shutdown()
    }
}
impl Drop for PrivateInitialFixtureWorker {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.shutdown();
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectInitialFixtureReadback {
    pub outcome: ProjectInitialFixtureOutcome,
    // One only after the actual fixture service verified its same socket,
    // exact POST and actual evidence. Unknown failure never asserts count.
    pub verified_posts: Option<u8>,
}

#[cfg(all(
    target_os = "linux",
    feature = "native-project-local-read-e2e-rehearsal"
))]
/// Synthetic local review only; a separate actual positive acknowledgement
/// can authorize the single fixed file read, never disclosure/second POST.
pub struct ProjectFixtureLocalReview {
    pub key: RunKey,
    pub revision: u64,
    pub call_sha256: [u8; 32],
    reply: tokio::sync::oneshot::Sender<bool>,
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    continuation: bool,
}
#[cfg(all(
    target_os = "linux",
    feature = "native-project-local-read-e2e-rehearsal"
))]
impl ProjectFixtureLocalReview {
    pub fn approve_fixture_read_and_deny_disclosure(self) -> Result<(), WorkerError> {
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-continuation-e2e-rehearsal"
        ))]
        if self.continuation {
            return Err(WorkerError::Inactive);
        }
        self.reply
            .send(true)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    pub fn approve_fixture_read_only(self) -> Result<(), WorkerError> {
        if !self.continuation {
            return Err(WorkerError::Inactive);
        }
        self.reply
            .send(true)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
    pub fn deny_fixture_read(self) -> Result<(), WorkerError> {
        self.reply
            .send(false)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
}

pub(crate) struct ActiveInitialFixture {
    fixture: FixtureSocket,
    consumed: ConsumedProjectInitialArm,
    historical: InitialProjectRequest,
    expected: InitialBinding,
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-local-read-e2e-rehearsal"
    ))]
    local_read_rehearsal: bool,
}
impl ActiveInitialFixture {
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-local-read-e2e-rehearsal"
    ))]
    pub(crate) fn local_read_rehearsal(&self) -> bool {
        self.local_read_rehearsal
    }
    #[cfg(all(
        target_os = "linux",
        feature = "native-project-continuation-e2e-rehearsal"
    ))]
    pub(crate) fn continuation_rehearsal(&self) -> bool {
        self.fixture.continuation()
    }
    pub(crate) fn key(&self) -> RunKey {
        self.consumed.key()
    }
    pub(crate) fn revision(&self) -> u64 {
        self.consumed.revision()
    }
    pub(crate) fn abandon(self, actor: &CatalogActor) -> Result<FixtureRunReadback, RuntimeError> {
        let continuation = self.fixture.continuation();
        let (ticket, preparation) = self.consumed.into_dispatch();
        let (untouched, stop) = self.fixture.stop_without_dispatch(preparation);
        let outcome = actor.abort_project_initial_fixture(ticket, stop)?;
        if untouched.is_err() {
            return Err(RuntimeError::UnconfirmedCompletion);
        }
        Ok(wrap_initial(continuation, outcome, None))
    }

    pub(crate) async fn execute(
        self,
        actor: &CatalogActor,
        registry: &ProviderRegistry,
        authority: &ProjectProviderAuthority,
        transport: &Transport,
        cancellation: &Cancellation,
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-local-read-e2e-rehearsal"
        ))]
        review_channels: FixtureReviewChannels,
    ) -> Result<FixtureRunReadback, RuntimeError> {
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-local-read-e2e-rehearsal"
        ))]
        let local_review = review_channels.local_review;
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-continuation-e2e-rehearsal"
        ))]
        let disclosure_channels = review_channels.disclosure_channels;
        let continuation = self.fixture.continuation();
        let (ticket, preparation) = self.consumed.into_dispatch();
        let before = (|| {
            authority.verify_current(actor, registry)?;
            let metadata =
                actor.enabled_provider_metadata(authority.catalog_revision, authority.version)?;
            let model = ModelId::new(metadata.model())?;
            let profile = profile_version(authority.version)?;
            let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
            if required.canonical_destination != self.fixture.destination()
                || cancellation.is_cancelled()
            {
                return Err(RuntimeError::Inactive);
            }
            registry
                .verify_native_project_initial_comparison(
                    &authority.provider,
                    &required,
                    &preparation,
                )
                .map_err(|_| RuntimeError::BindingMismatch)?;
            Ok((metadata, model, profile))
        })();
        let (metadata, model, profile) = match before {
            Ok(values) => values,
            Err(_) => {
                let (untouched, stop) = self.fixture.stop_without_dispatch(preparation);
                let outcome = actor.abort_project_initial_fixture(ticket, stop)?;
                if untouched.is_err() {
                    return Err(RuntimeError::UnconfirmedCompletion);
                }
                return Ok(wrap_initial(continuation, outcome, None));
            }
        };
        let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-continuation-e2e-rehearsal"
        ))]
        let mut continuation_phase: Option<OwnedContinuationPhase> = None;
        let (result, stop) = match self.fixture {
            FixtureSocket::Initial(fixture) => {
                fixture
                    .execute_once_observed(
                        registry,
                        &authority.provider,
                        &required,
                        preparation,
                        transport,
                        cancellation,
                    )
                    .await
            }
            #[cfg(all(
                target_os = "linux",
                feature = "native-project-continuation-e2e-rehearsal"
            ))]
            FixtureSocket::Continuation(fixture) => {
                let (result, stop) = fixture
                    .execute_initial_observed(
                        registry,
                        &authority.provider,
                        &required,
                        preparation,
                        transport,
                        cancellation,
                    )
                    .await;
                let result = result.map(|receipt| {
                    let (phase, evidence) = receipt.into_parts();
                    continuation_phase = Some(phase);
                    evidence
                });
                (result, stop)
            }
        };
        match result {
            Ok(receipt)
                if receipt.post_count() == 1
                    && receipt.request_sha256() == self.expected.request_sha256 =>
            {
                let evidence = registry.verify_native_project_authorized_evidence(
                    &authority.provider,
                    &required,
                    receipt.into_evidence(),
                    self.historical,
                    self.expected,
                );
                match evidence {
                    Ok(evidence) => {
                        #[cfg(all(
                            target_os = "linux",
                            feature = "native-project-local-read-e2e-rehearsal"
                        ))]
                        let outcome = if self.local_read_rehearsal {
                            let challenge =
                                actor.request_project_local_fixture(ticket, evidence)?;
                            let (reply, mut decision) = tokio::sync::oneshot::channel();
                            let review = ProjectFixtureLocalReview {
                                key: challenge.key(),
                                revision: challenge.revision(),
                                call_sha256: challenge.call_sha256(),
                                reply,
                                #[cfg(all(
                                    target_os = "linux",
                                    feature = "native-project-continuation-e2e-rehearsal"
                                ))]
                                continuation,
                            };
                            let delivered = local_review.is_some_and(|tx| tx.send(review).is_ok());
                            let allowed = if delivered && !cancellation.is_cancelled() {
                                let wait = async {
                                    loop {
                                        if cancellation.is_cancelled() {
                                            return false;
                                        }
                                        tokio::select! { biased;
                                            choice=&mut decision=>return choice.unwrap_or(false),
                                            _=tokio::time::sleep(std::time::Duration::from_millis(25))=>{},
                                        }
                                    }
                                };
                                tokio::time::timeout(std::time::Duration::from_secs(5), wait)
                                    .await
                                    .unwrap_or(false)
                            } else {
                                false
                            };
                            let decision = if allowed && !cancellation.is_cancelled() {
                                challenge.approve_fixture_read()
                            } else {
                                challenge.deny_fixture_read()
                            };
                            #[cfg(all(
                                target_os = "linux",
                                feature = "native-project-continuation-e2e-rehearsal"
                            ))]
                            if continuation {
                                let phase = continuation_phase
                                    .take()
                                    .ok_or(RuntimeError::BindingMismatch)?;
                                return continuation_fixture::run_after_local_decision(
                                    actor,
                                    registry,
                                    authority,
                                    transport,
                                    cancellation,
                                    phase,
                                    decision,
                                    disclosure_channels,
                                )
                                .await
                                .map(FixtureRunReadback::Continuation);
                            }
                            actor.decide_project_local_fixture(decision, cancellation.clone())?
                        } else {
                            actor.finish_project_initial_fixture(ticket, evidence)?
                        };
                        #[cfg(not(feature = "native-project-local-read-e2e-rehearsal"))]
                        let outcome = actor.finish_project_initial_fixture(ticket, evidence)?;
                        Ok(wrap_initial(continuation, outcome, Some(1)))
                    }
                    Err(_) => {
                        let _ = actor.abort_project_initial_fixture(ticket, stop)?;
                        Err(RuntimeError::UnconfirmedCompletion)
                    }
                }
            }
            _ => {
                // Actual local transport returned; remote outcome remains
                // unknown. No retry, even if failure appears before send.
                let outcome = actor.abort_project_initial_fixture(ticket, stop)?;
                Ok(wrap_initial(continuation, outcome, None))
            }
        }
    }
}

/// Fixture-only synthetic confirmation seam; no actual OS prompt claim.
/// Revalidate exact same actual actor/generation and owned listener before
/// creating the native-prepared request; store independently rederives it.
pub(crate) fn admit(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    authority: &ProjectProviderAuthority,
    setup: PrivateProjectFixtureSetup,
    expected_revision: u64,
    fixture: FixtureSocket,
) -> Result<ActiveInitialFixture, RuntimeError> {
    let result = (|| {
        #[cfg(all(
            target_os = "linux",
            feature = "native-project-continuation-e2e-rehearsal"
        ))]
        if setup.continuation_rehearsal != fixture.continuation() {
            return Err(RuntimeError::BindingMismatch);
        }
        if setup.revision.checked_add(1) != Some(expected_revision)
            || setup.profile.id != authority.version.id
            || setup.profile.revision.checked_add(1) != Some(authority.version.revision)
            || setup.provider_catalog_revision.checked_add(1) != Some(authority.catalog_revision)
            || authority.transport != ProfileSetupTransport::LocalLoopbackAnonymous
        {
            return Err(RuntimeError::BindingMismatch);
        }
        authority.verify_current(actor, registry)?;
        let current = context(actor, setup.scope, setup.task, expected_revision)?;
        if current.task.member != setup.member
            || current.task.member_revision != setup.member_revision
        {
            return Err(RuntimeError::BindingMismatch);
        }
        let configured = actor
            .team_member_profiles(setup.scope, expected_revision)?
            .into_iter()
            .find(|row| row.member == setup.member)
            .ok_or(RuntimeError::BindingMismatch)?;
        if configured.profile != authority.version
            || configured.provider_catalog_revision != authority.catalog_revision
            || configured.binding_revision != expected_revision
            || configured.model != FIXTURE_MODEL
        {
            return Err(RuntimeError::BindingMismatch);
        }
        let metadata =
            actor.enabled_provider_metadata(authority.catalog_revision, authority.version)?;
        let profile = profile_version(authority.version)?;
        let model = ModelId::new(metadata.model())?;
        let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
        if required.canonical_destination != fixture.destination() {
            return Err(RuntimeError::BindingMismatch);
        }
        let message = json!({"model":model.as_str(),"stream":true,"n":1,"messages":[{"role":"user","content":current.text}]});
        let initial = || {
            InitialProjectRequest::prepare(message.clone(), current.digest)
                .map_err(|_| RuntimeError::BindingMismatch)
        };
        let challenge = registry
            .initial_project_tool_challenge(profile, model.clone(), initial()?)
            .map_err(|_| RuntimeError::BindingMismatch)?;
        // Only the owned fixed fixture path; no general approval token/IPC.
        let view = registry
            .initial_project_tool_view(&challenge)
            .map_err(|_| RuntimeError::BindingMismatch)?;
        if view.credential_status() != pixh_provider::profile::CredentialStatus::Anonymous
            || view.allowed_tool_names() != ["pixh_project_list", "pixh_project_read_text"]
        {
            return Err(RuntimeError::BindingMismatch);
        }
        let prepared = registry
            .confirm_initial_project_tool_by_host(challenge)
            .map_err(|_| RuntimeError::BindingMismatch)?;
        let expected = prepared.binding();
        let historical = initial()?;
        let verified = registry
            .verify_native_project_initial_preparation(
                &authority.provider,
                &required,
                prepared,
                initial()?,
                expected.clone(),
            )
            .map_err(|_| RuntimeError::BindingMismatch)?;
        let arm = actor.admit_project_initial_fixture(
            setup.scope,
            setup.task,
            expected_revision,
            verified,
        )?;
        let consumed = actor.consume_project_initial_arm_fixture(arm)?;
        Ok((consumed, historical, expected))
    })();
    match result {
        Ok((consumed, historical, expected)) => Ok(ActiveInitialFixture {
            fixture,
            consumed,
            historical,
            expected,
            #[cfg(all(
                target_os = "linux",
                feature = "native-project-local-read-e2e-rehearsal"
            ))]
            local_read_rehearsal: setup.local_read_rehearsal,
        }),
        Err(error) => {
            fixture
                .untouched()
                .map_err(|_| RuntimeError::UnconfirmedCompletion)?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_provider::registry::project_evidence::owned_loopback_fixture::InitialFixtureObservation;
    use pixh_store::PrivateProjectInitialFixture;
    use std::time::Duration;
    fn timeouts() -> Timeouts {
        Timeouts {
            connect: Duration::from_secs(1),
            idle: Duration::from_secs(2),
            overall: Duration::from_secs(4),
        }
    }

    #[test]
    fn actual_owned_worker_one_initial_post_requested_and_unknown_close() {
        let socket = OwnedInitialLoopbackFixture::bind().unwrap();
        let observer = socket.observer();
        let mut fixture = PrivateProjectInitialFixture::new(&socket).unwrap();
        let lease = fixture.take_runtime_lease().unwrap();
        assert!(fixture.take_runtime_lease().is_err());
        let mut worker = PrivateInitialFixtureWorker::activate(lease, timeouts()).unwrap();
        let revision = worker.revision();
        let ticket = worker.run(socket, revision).unwrap();
        assert_eq!(ticket.revision, revision + 2);
        let key = ticket.key;
        let read = ticket.wait(Duration::from_secs(10)).unwrap();
        assert_eq!(read.verified_posts, Some(1));
        assert_eq!(
            observer.observation(),
            InitialFixtureObservation::OnePostVerified
        );
        assert_eq!(read.outcome.key, key);
        assert_eq!(read.outcome.requested_revision, Some(revision + 3));
        assert_eq!(read.outcome.closed_revision, revision + 4);
        assert!(read.outcome.call_sha256.is_some());
        assert_eq!(
            read.outcome.termination,
            pixh_store::ModelEndReason::RemoteOutcomeUnknown
        );
        worker.shutdown().unwrap();
        fixture.verify_closed(read.outcome).unwrap();
        fixture.finish().unwrap();
    }

    #[cfg(all(
        target_os = "linux",
        feature = "native-project-local-read-e2e-rehearsal"
    ))]
    #[test]
    fn actual_local_read_needs_separate_decision_and_never_discloses() {
        for approve in [true, false] {
            let socket = OwnedInitialLoopbackFixture::bind().unwrap();
            let observer = socket.observer();
            let mut fixture = PrivateProjectInitialFixture::new_local_read(&socket).unwrap();
            let lease = fixture.take_runtime_lease().unwrap();
            let mut worker = PrivateInitialFixtureWorker::activate(lease, timeouts()).unwrap();
            let revision = worker.revision();
            let mut ticket = worker.run(socket, revision).unwrap();
            let review = ticket.local_review(Duration::from_secs(10)).unwrap();
            assert_eq!(review.key, ticket.key);
            assert_eq!(review.revision, revision + 3);
            assert_eq!(fixture.current_revision().unwrap(), revision + 3);
            assert_eq!(
                observer.observation(),
                InitialFixtureObservation::OnePostVerified
            );
            if approve {
                review.approve_fixture_read_and_deny_disclosure().unwrap();
            } else {
                review.deny_fixture_read().unwrap();
            }
            let read = ticket.wait(Duration::from_secs(10)).unwrap();
            assert_eq!(read.verified_posts, Some(1));
            assert_eq!(read.outcome.requested_revision, Some(revision + 3));
            if approve {
                let local = read.outcome.local.unwrap();
                assert_eq!(local.admission_revision, revision + 4);
                assert_eq!(local.result_revision, Some(revision + 5));
                assert!(local.output.is_some());
                assert_eq!(read.outcome.closed_revision, revision + 6);
            } else {
                assert!(read.outcome.local.is_none());
                assert_eq!(read.outcome.closed_revision, revision + 4);
            }
            assert_eq!(
                read.outcome.termination,
                pixh_store::ModelEndReason::RemoteOutcomeUnknown
            );
            worker.shutdown().unwrap();
            fixture.verify_closed(read.outcome).unwrap();
            assert_eq!(fixture.read_closed().unwrap(), read.outcome);
            fixture.finish().unwrap();
        }
    }

    #[cfg(all(
        target_os = "linux",
        feature = "native-project-local-read-e2e-rehearsal"
    ))]
    #[test]
    fn actual_missing_local_review_or_worker_stop_never_admits_a_read() {
        // Dropped actual prompt, unpolled local-review receiver through its
        // deadline, and shutdown while an actual positive decision is held.
        for disposition in 0..3 {
            let socket = OwnedInitialLoopbackFixture::bind().unwrap();
            let observer = socket.observer();
            let mut fixture = PrivateProjectInitialFixture::new_local_read(&socket).unwrap();
            let lease = fixture.take_runtime_lease().unwrap();
            let mut worker =
                Some(PrivateInitialFixtureWorker::activate(lease, timeouts()).unwrap());
            let revision = worker.as_ref().unwrap().revision();
            let mut ticket = worker.as_mut().unwrap().run(socket, revision).unwrap();
            let key = ticket.key;
            if disposition == 1 {
                // Keep the receiver alive but never poll it. The actual
                // terminal readback below independently proves Requested
                // preceded the bounded denial, even on a slow runner.
            } else {
                let review = ticket.local_review(Duration::from_secs(10)).unwrap();
                assert_eq!(review.key, key);
                assert_eq!(review.revision, revision + 3);
                assert_eq!(fixture.current_revision().unwrap(), revision + 3);
                assert_eq!(
                    observer.observation(),
                    InitialFixtureObservation::OnePostVerified
                );
                if disposition == 0 {
                    drop(review);
                } else {
                    worker.take().unwrap().shutdown().unwrap();
                    // A late affirmative choice cannot revive the closed
                    // worker or the consumed actor-local review slot.
                    assert!(review.approve_fixture_read_and_deny_disclosure().is_err());
                }
            }
            let read = ticket.wait(Duration::from_secs(10)).unwrap();
            assert_eq!(read.verified_posts, Some(1));
            assert_eq!(
                observer.observation(),
                InitialFixtureObservation::OnePostVerified
            );
            assert_eq!(read.outcome.key, key);
            assert_eq!(read.outcome.requested_revision, Some(revision + 3));
            assert_eq!(read.outcome.closed_revision, revision + 4);
            assert!(read.outcome.local.is_none());
            assert_eq!(
                read.outcome.termination,
                pixh_store::ModelEndReason::RemoteOutcomeUnknown
            );
            if let Some(worker) = worker {
                worker.shutdown().unwrap();
            }
            // This exact durable verification also requires absent local
            // admission, output/body reference, and disclosure, not just
            // an in-memory completion signal.
            fixture.verify_closed(read.outcome).unwrap();
            assert_eq!(fixture.read_closed().unwrap(), read.outcome);
            fixture.finish().unwrap();
        }
    }

    #[test]
    fn actual_delayed_missing_ack_retires_owned_preparation_without_a_post() {
        // Distinguish an unpolled buffered reply, a received ticket without
        // positive ACK, a held receiver through timeout, and worker stop.
        for disposition in 0..4 {
            let socket = OwnedInitialLoopbackFixture::bind().unwrap();
            let observer = socket.observer();
            let mut fixture = PrivateProjectInitialFixture::new(&socket).unwrap();
            let lease = fixture.take_runtime_lease().unwrap();
            let mut worker = PrivateInitialFixtureWorker::activate(lease, timeouts()).unwrap();
            let revision = worker.revision();
            worker.started = true;
            let mut reply = Some(
                worker
                    .worker
                    .as_ref()
                    .unwrap()
                    .handle()
                    .project_initial_fixture_reply_for_test(socket, worker.setup, revision)
                    .unwrap(),
            );
            let mut worker = Some(worker);
            // Actual durable arm has happened, but the caller still has not
            // polled the buffered reply or sent its independent ACK.
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            while fixture.current_revision().unwrap() < revision + 2
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(fixture.current_revision().unwrap(), revision + 2);
            assert_eq!(
                observer.observation(),
                InitialFixtureObservation::Unobserved
            );
            match disposition {
                0 => drop(reply.take()), // caller disappeared before receiving
                1 => {
                    let ticket = reply
                        .as_ref()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(3))
                        .unwrap()
                        .unwrap();
                    assert_eq!(ticket.revision, revision + 2);
                    assert_eq!(
                        observer.observation(),
                        InitialFixtureObservation::Unobserved
                    );
                    drop(ticket); // received but never sent positive ACK
                    drop(reply.take());
                }
                2 => {} // held unpolled receiver until bounded ACK timeout
                3 => worker.take().unwrap().shutdown().unwrap(), // stop cannot block on receiver
                _ => unreachable!(),
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            while observer.observation() == InitialFixtureObservation::Unobserved
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(
                observer.observation(),
                InitialFixtureObservation::UntouchedVerified
            );
            drop(reply);
            if let Some(worker) = worker.take() {
                worker.shutdown().unwrap();
            }
            let read = fixture.read_closed().unwrap();
            assert!(read.requested_revision.is_none() && read.call_sha256.is_none());
            assert_eq!(read.closed_revision, revision + 4);
            assert_eq!(
                read.termination,
                pixh_store::ModelEndReason::RemoteOutcomeUnknown
            );
            fixture.finish().unwrap();
        }
    }

    #[test]
    fn actual_owned_worker_stale_revision_refused_without_dispatch() {
        let socket = OwnedInitialLoopbackFixture::bind().unwrap();
        let observer = socket.observer();
        let mut fixture = PrivateProjectInitialFixture::new(&socket).unwrap();
        let lease = fixture.take_runtime_lease().unwrap();
        let mut worker = PrivateInitialFixtureWorker::activate(lease, timeouts()).unwrap();
        let revision = worker.revision();
        assert!(worker.run(socket, revision - 1).is_err());
        assert_eq!(
            observer.observation(),
            InitialFixtureObservation::UntouchedVerified
        );
        // No automatic retry or second fixture action.
        let another = OwnedInitialLoopbackFixture::bind().unwrap();
        let another_observer = another.observer();
        assert!(matches!(
            worker.run(another, revision),
            Err(WorkerError::Inactive)
        ));
        assert_eq!(
            another_observer.observation(),
            InitialFixtureObservation::UntouchedVerified
        );
        worker.shutdown().unwrap();
        fixture.finish().unwrap();
    }
}
