//! Private synthetic continuation on the same persisted runtime worker,
//! same actor, protected read and retained original literal listener.
//! No new worker/registry, real provider/user data or product IPC.
use super::*;
use pixh_provider::registry::project_evidence::owned_continuation_fixture::{
    ConfirmedFixtureContinuation, FixtureContinuationBinding, OwnedContinuationPhase,
};
use pixh_store::{
    ProjectContinuationFixtureOutcome, ProjectContinuationLocalStep, ProjectDisclosureFixtureStep,
    ProjectDisclosureFixtureTicket, ProjectLocalFixtureDecision,
};
use std::{sync::mpsc::SyncSender, time::Duration};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectContinuationFixtureReadback {
    pub outcome: ProjectContinuationFixtureOutcome,
    pub verified_posts: Option<u8>,
}

/// Separate explicit synthetic disclosure decision, issued only after
/// actual local-result durable readback. No credential or arbitrary source.
pub struct ProjectFixtureDisclosureReview {
    pub key: RunKey,
    pub revision: u64,
    pub destination: String,
    pub binding: FixtureContinuationBinding,
    pub canonical_output: Vec<u8>,
    reply: tokio::sync::oneshot::Sender<bool>,
}
impl ProjectFixtureDisclosureReview {
    pub fn approve_fixture_disclosure(self) -> Result<(), WorkerError> {
        self.reply
            .send(true)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
    pub fn deny_fixture_disclosure(self) -> Result<(), WorkerError> {
        self.reply
            .send(false)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
}

/// Actual fresh tag27 arm consumed on the same actor. The caller must
/// affirmatively receive this notice; buffered enqueue is not receipt.
pub struct ProjectFixtureDisclosureArmNotice {
    pub key: RunKey,
    pub revision: u64,
    acknowledgement: tokio::sync::oneshot::Sender<()>,
}
impl ProjectFixtureDisclosureArmNotice {
    pub fn acknowledge(self) -> Result<(), WorkerError> {
        self.acknowledgement
            .send(())
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
}
pub(crate) struct DisclosureChannels {
    pub(crate) review_tx: SyncSender<ProjectFixtureDisclosureReview>,
    pub(crate) arm_tx: SyncSender<ProjectFixtureDisclosureArmNotice>,
}

async fn await_choice<T>(
    mut choice: tokio::sync::oneshot::Receiver<T>,
    cancellation: &Cancellation,
) -> Option<T> {
    let wait = async {
        loop {
            if cancellation.is_cancelled() {
                return None;
            }
            tokio::select! { biased;
                result=&mut choice=>return result.ok(),
                _=tokio::time::sleep(Duration::from_millis(25))=>{},
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), wait)
        .await
        .ok()
        .flatten()
}

fn before_disclosure(
    phase: OwnedContinuationPhase,
    outcome: ProjectInitialFixtureOutcome,
) -> Result<ProjectContinuationFixtureReadback, RuntimeError> {
    phase
        .close_initial_only()
        .map_err(|_| RuntimeError::UnconfirmedCompletion)?;
    Ok(ProjectContinuationFixtureReadback {
        outcome: ProjectContinuationFixtureOutcome::BeforeDisclosure(outcome),
        verified_posts: Some(1),
    })
}
fn stop_prepared(
    actor: &CatalogActor,
    phase: OwnedContinuationPhase,
    ticket: ProjectDisclosureFixtureTicket,
    prepared: ConfirmedFixtureContinuation,
) -> Result<ProjectContinuationFixtureReadback, RuntimeError> {
    let (stopped, stop) = phase.stop_without_dispatch(prepared);
    let no_second = stopped.is_ok() && stop.never_polled_verified();
    let outcome = actor.abort_project_disclosure_fixture(ticket, stop)?;
    if !no_second {
        return Err(RuntimeError::UnconfirmedCompletion);
    }
    Ok(ProjectContinuationFixtureReadback {
        outcome: ProjectContinuationFixtureOutcome::AfterDisclosure(outcome),
        verified_posts: Some(1),
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_after_local_decision(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    authority: &ProjectProviderAuthority,
    transport: &Transport,
    cancellation: &Cancellation,
    phase: OwnedContinuationPhase,
    decision: ProjectLocalFixtureDecision,
    channels: Option<DisclosureChannels>,
) -> Result<ProjectContinuationFixtureReadback, RuntimeError> {
    let challenge = match actor
        .decide_project_continuation_local_fixture(decision, cancellation.clone())?
    {
        ProjectContinuationLocalStep::Closed(outcome) => return before_disclosure(phase, outcome),
        ProjectContinuationLocalStep::Ready(challenge) => *challenge,
    };
    // Read-only comparison of this actual phase, current persisted profile,
    // immutable request and exact first transport witness BEFORE the second
    // independent fixture consent. No provider future is created here.
    let before = (|| {
        authority.verify_current(actor, registry)?;
        let metadata =
            actor.enabled_provider_metadata(authority.catalog_revision, authority.version)?;
        let profile = profile_version(authority.version)?;
        let model = ModelId::new(metadata.model())?;
        let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
        phase
            .verify_candidate(
                registry,
                &authority.provider,
                &required,
                challenge.candidate(),
            )
            .map_err(|_| RuntimeError::BindingMismatch)
    })();
    let (review_tx, arm_tx) = match channels {
        Some(channels) => (Some(channels.review_tx), Some(channels.arm_tx)),
        None => (None, None),
    };
    let (reply, choice) = tokio::sync::oneshot::channel();
    let review = ProjectFixtureDisclosureReview {
        key: challenge.key(),
        revision: challenge.revision(),
        destination: phase.destination().to_owned(),
        binding: challenge.candidate().binding().clone(),
        canonical_output: challenge.canonical_output().to_vec(),
        reply,
    };
    let delivered = before.is_ok()
        && !cancellation.is_cancelled()
        && review_tx.is_some_and(|tx| tx.send(review).is_ok());
    let allowed = delivered
        && await_choice(choice, cancellation).await == Some(true)
        && !cancellation.is_cancelled();
    let decision = if allowed {
        challenge.approve_fixture_disclosure()
    } else {
        challenge.deny_fixture_disclosure()
    };
    let arm = match actor.decide_project_disclosure_fixture(decision, cancellation.clone())? {
        ProjectDisclosureFixtureStep::Closed(outcome) => return before_disclosure(phase, outcome),
        ProjectDisclosureFixtureStep::Armed(arm) => *arm,
    };
    let consumed = actor.consume_project_disclosure_fixture(arm)?;
    let key = consumed.key();
    let revision = consumed.revision();
    let (ticket, prepared) = consumed.into_dispatch();
    let (acknowledgement, acknowledged) = tokio::sync::oneshot::channel();
    let notice = ProjectFixtureDisclosureArmNotice {
        key,
        revision,
        acknowledgement,
    };
    let delivered =
        !cancellation.is_cancelled() && arm_tx.is_some_and(|tx| tx.send(notice).is_ok());
    if !delivered
        || await_choice(acknowledged, cancellation).await.is_none()
        || cancellation.is_cancelled()
    {
        return stop_prepared(actor, phase, ticket, prepared);
    }
    // Exact consumed tag27 AND real positive receipt AND current actor and
    // provider metadata. Actual protected file metadata is reobserved by
    // the actor without a second data read. No retry on any mismatch.
    let before = (|| {
        authority.verify_current(actor, registry)?;
        actor.verify_project_disclosure_dispatch(&ticket)?;
        let metadata =
            actor.enabled_provider_metadata(authority.catalog_revision, authority.version)?;
        let profile = profile_version(authority.version)?;
        let model = ModelId::new(metadata.model())?;
        let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
        if required.canonical_destination != phase.destination()
            || prepared.binding().profile != profile
            || prepared.binding().model != model
            || cancellation.is_cancelled()
        {
            return Err(RuntimeError::BindingMismatch);
        }
        Ok((metadata, profile, model))
    })();
    let (metadata, profile, model) = match before {
        Ok(value) => value,
        Err(_) => return stop_prepared(actor, phase, ticket, prepared),
    };
    let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
    let (result, stop) = phase
        .execute_once_observed(
            registry,
            &authority.provider,
            &required,
            prepared,
            transport,
            cancellation,
        )
        .await;
    let (outcome, verified_posts) = match result {
        Ok(receipt) => {
            if receipt.post_count() != 2 {
                return Err(RuntimeError::UnconfirmedCompletion);
            }
            (
                actor.finish_project_disclosure_fixture(ticket, receipt)?,
                Some(2),
            )
        }
        Err(_) => {
            let never_polled = stop.never_polled_verified();
            (
                actor.abort_project_disclosure_fixture(ticket, stop)?,
                if never_polled { Some(1) } else { None },
            )
        }
    };
    Ok(ProjectContinuationFixtureReadback {
        outcome: ProjectContinuationFixtureOutcome::AfterDisclosure(outcome),
        verified_posts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_provider::registry::project_evidence::owned_continuation_fixture::{
        ContinuationFixtureObservation, OwnedContinuationLoopbackFixture,
    };
    use pixh_store::PrivateProjectInitialFixture;

    fn timeouts() -> Timeouts {
        Timeouts {
            connect: Duration::from_secs(1),
            idle: Duration::from_secs(2),
            overall: Duration::from_secs(4),
        }
    }
    #[test]
    fn actual_owned_worker_separate_disclosure_and_arm_ack_then_atomic_result() {
        // Local denial; actual disclosure denial/drop; missing second ACK;
        // worker stop holding arm notice; actual complete two POSTs.
        for disposition in 0..6 {
            let socket = OwnedContinuationLoopbackFixture::bind().unwrap();
            let observer = socket.observer();
            let mut fixture = PrivateProjectInitialFixture::new_continuation(&socket).unwrap();
            let lease = fixture.take_runtime_lease().unwrap();
            let mut worker =
                Some(PrivateInitialFixtureWorker::activate(lease, timeouts()).unwrap());
            let revision = worker.as_ref().unwrap().revision();
            let mut ticket = worker
                .as_mut()
                .unwrap()
                .run_continuation(socket, revision)
                .unwrap();
            let key = ticket.key;
            let review = ticket.local_review(Duration::from_secs(10)).unwrap();
            assert_eq!(review.key, key);
            assert_eq!(review.revision, revision + 3);
            assert_eq!(
                observer.observation(),
                ContinuationFixtureObservation::InitialPostVerified
            );
            if disposition == 0 {
                review.deny_fixture_read().unwrap();
            } else {
                review.approve_fixture_read_only().unwrap();
                let disclosure = ticket.disclosure_review(Duration::from_secs(10)).unwrap();
                assert_eq!(disclosure.key, key);
                assert_eq!(disclosure.revision, revision + 5);
                assert_eq!(fixture.current_revision().unwrap(), revision + 5);
                assert_eq!(
                    observer.observation(),
                    ContinuationFixtureObservation::InitialPostVerified
                );
                assert!(!disclosure.canonical_output.is_empty());
                if disposition == 1 {
                    disclosure.deny_fixture_disclosure().unwrap();
                } else if disposition == 2 {
                    drop(disclosure);
                } else {
                    disclosure.approve_fixture_disclosure().unwrap();
                    let arm = ticket.disclosure_arm(Duration::from_secs(10)).unwrap();
                    assert_eq!(arm.key, key);
                    assert_eq!(arm.revision, revision + 6);
                    assert_eq!(fixture.current_revision().unwrap(), revision + 6);
                    // Actual consumed durable tag27 alone did not send.
                    assert_eq!(
                        observer.observation(),
                        ContinuationFixtureObservation::InitialPostVerified
                    );
                    if disposition == 3 {
                        drop(arm);
                    } else if disposition == 4 {
                        worker.take().unwrap().shutdown().unwrap();
                        assert!(arm.acknowledge().is_err());
                    } else {
                        arm.acknowledge().unwrap();
                    }
                }
            }
            let read = ticket.wait_continuation(Duration::from_secs(10)).unwrap();
            if disposition <= 2 {
                let ProjectContinuationFixtureOutcome::BeforeDisclosure(outcome) = read.outcome
                else {
                    panic!("unexpected disclosure");
                };
                assert_eq!(outcome.key, key);
                assert_eq!(
                    outcome.closed_revision,
                    revision + if disposition == 0 { 4 } else { 6 }
                );
                assert_eq!(outcome.local.is_some(), disposition != 0);
                assert_eq!(
                    outcome.termination,
                    pixh_store::ModelEndReason::RemoteOutcomeUnknown
                );
                assert_eq!(read.verified_posts, Some(1));
                assert_eq!(
                    observer.observation(),
                    ContinuationFixtureObservation::InitialOnlyVerified
                );
            } else {
                let ProjectContinuationFixtureOutcome::AfterDisclosure(outcome) = read.outcome
                else {
                    panic!("missing durable disclosure");
                };
                assert_eq!(outcome.key, key);
                assert_eq!(outcome.disclosure_revision, revision + 6);
                assert_eq!(outcome.closed_revision, revision + 7);
                if disposition == 5 {
                    assert!(outcome.result_request.is_some());
                    assert!(outcome.final_body.is_some());
                    assert!(outcome.termination.is_none());
                    assert!(outcome.reason.is_none());
                    assert_eq!(read.verified_posts, Some(2));
                    assert_eq!(
                        observer.observation(),
                        ContinuationFixtureObservation::TwoPostsVerified
                    );
                } else {
                    assert!(outcome.result_request.is_none());
                    assert!(outcome.final_body.is_none());
                    assert_eq!(
                        outcome.termination,
                        Some(pixh_store::ModelEndReason::RemoteOutcomeUnknown)
                    );
                    assert_eq!(read.verified_posts, Some(1));
                    assert_eq!(
                        observer.observation(),
                        ContinuationFixtureObservation::InitialOnlyVerified
                    );
                }
            }
            if let Some(worker) = worker {
                worker.shutdown().unwrap();
            }
            fixture.verify_continuation_closed(read.outcome).unwrap();
            assert_eq!(fixture.read_continuation_closed().unwrap(), read.outcome);
            fixture.finish_continuation_verified(read.outcome).unwrap();
        }
    }
    #[test]
    fn actual_owned_worker_incomplete_second_post_closes_unknown_without_result() {
        let socket =
            OwnedContinuationLoopbackFixture::bind_incomplete_second_for_rehearsal().unwrap();
        let observer = socket.observer();
        let mut fixture = PrivateProjectInitialFixture::new_continuation(&socket).unwrap();
        let lease = fixture.take_runtime_lease().unwrap();
        let mut worker = PrivateInitialFixtureWorker::activate(lease, timeouts()).unwrap();
        let revision = worker.revision();
        let mut ticket = worker.run_continuation(socket, revision).unwrap();
        let key = ticket.key;
        let local = ticket.local_review(Duration::from_secs(10)).unwrap();
        assert_eq!(local.key, key);
        assert_eq!(local.revision, revision + 3);
        local.approve_fixture_read_only().unwrap();
        let disclosure = ticket.disclosure_review(Duration::from_secs(10)).unwrap();
        assert_eq!(disclosure.key, key);
        assert_eq!(disclosure.revision, revision + 5);
        assert_eq!(
            observer.observation(),
            ContinuationFixtureObservation::InitialPostVerified
        );
        disclosure.approve_fixture_disclosure().unwrap();
        let arm = ticket.disclosure_arm(Duration::from_secs(10)).unwrap();
        assert_eq!(arm.key, key);
        assert_eq!(arm.revision, revision + 6);
        assert_eq!(fixture.current_revision().unwrap(), revision + 6);
        assert_eq!(
            observer.observation(),
            ContinuationFixtureObservation::InitialPostVerified
        );
        arm.acknowledge().unwrap();
        let read = ticket.wait_continuation(Duration::from_secs(10)).unwrap();
        // The actual owned server saw both exact POST bytes and no third.
        // Runtime does not synthesize a success/count from invalid SSE.
        assert_eq!(
            observer.observation(),
            ContinuationFixtureObservation::TwoPostsVerified
        );
        assert_eq!(read.verified_posts, None);
        let ProjectContinuationFixtureOutcome::AfterDisclosure(outcome) = read.outcome else {
            panic!("missing durable disclosure");
        };
        assert_eq!(outcome.key, key);
        assert_eq!(outcome.requested_revision, revision + 3);
        assert_eq!(outcome.local_admission_revision, revision + 4);
        assert_eq!(outcome.local_result_revision, revision + 5);
        assert_eq!(outcome.disclosure_revision, revision + 6);
        assert_eq!(outcome.closed_revision, revision + 7);
        assert!(outcome.result_request.is_none());
        assert!(outcome.final_body.is_none());
        assert_eq!(
            outcome.termination,
            Some(pixh_store::ModelEndReason::RemoteOutcomeUnknown)
        );
        // The durable typed reason distinguishes attempted incomplete
        // continuation from the actual never-polled ACK-denial cases.
        assert_eq!(
            outcome
                .reason
                .map(|reason| format!("{reason:?}"))
                .as_deref(),
            Some("ContinuationOutcomeUnknown")
        );
        let unused = OwnedContinuationLoopbackFixture::bind().unwrap();
        let unused_observer = unused.observer();
        assert!(worker.run_continuation(unused, revision).is_err());
        assert_eq!(
            unused_observer.observation(),
            ContinuationFixtureObservation::UntouchedVerified
        );
        worker.shutdown().unwrap();
        fixture.verify_continuation_closed(read.outcome).unwrap();
        assert_eq!(fixture.read_continuation_closed().unwrap(), read.outcome);
        fixture.finish_continuation_verified(read.outcome).unwrap();
    }
}
