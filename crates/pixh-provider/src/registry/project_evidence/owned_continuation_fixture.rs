//! Explicit private synthetic two-phase provider owner. It retains the
//! original literal loopback listener after the initial traced POST. No
//! product continuation transport. The trusted sole actor must issue a
//! fresh durable disclosure permit before this isolated fixture sender.
//! No external endpoint, secret, or user data.
use super::{
    owned_loopback_fixture::{
        FIXTURE_MODEL, InitialFixtureStopEvidence, InitialLoopbackFixtureEvidence,
        OwnedInitialLoopbackFixture, start_continuation_fixture_server,
    },
    *,
};
use crate::{
    registry::execution::CompletionEvidence,
    transport::{
        Cancellation, Delivery, Failure, FailureKind, PreparedRequestBody, Transport, request_bytes,
    },
};
use std::{
    cell::Cell,
    net::TcpListener,
    sync::atomic::{AtomicU8, Ordering},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContinuationFixtureObservation {
    Unobserved,
    UntouchedVerified,
    InitialPostVerified,
    InitialOnlyVerified,
    TwoPostsVerified,
}
pub struct ContinuationFixtureObserver(Arc<AtomicU8>);
impl ContinuationFixtureObserver {
    pub fn observation(&self) -> ContinuationFixtureObservation {
        match self.0.load(Ordering::Acquire) {
            1 => ContinuationFixtureObservation::InitialPostVerified,
            2 => ContinuationFixtureObservation::InitialOnlyVerified,
            3 => ContinuationFixtureObservation::TwoPostsVerified,
            4 => ContinuationFixtureObservation::UntouchedVerified,
            _ => ContinuationFixtureObservation::Unobserved,
        }
    }
}

#[derive(Clone, Copy)]
enum FixedContinuationReply {
    Complete,
    MissingDone,
}
pub struct OwnedContinuationLoopbackFixture {
    initial: OwnedInitialLoopbackFixture,
    observation: Arc<AtomicU8>,
    second_reply: FixedContinuationReply,
}

/// Same socket returned only by the actual initial server join. No Clone,
/// arbitrary endpoint, new bind or second transport capability.
pub struct OwnedContinuationPhase {
    listener: TcpListener,
    destination: String,
    initial_witness: InitialPreparationWitness,
    // The held phase is a single owner, not a shared concurrent checker.
    // Unexpected accepts consume sockets; remember refusal permanently.
    tainted: Cell<bool>,
    observation: Arc<AtomicU8>,
    second_reply: FixedContinuationReply,
}
pub struct InitialContinuationFixtureReceipt {
    phase: OwnedContinuationPhase,
    evidence: InitialLoopbackFixtureEvidence,
}
impl InitialContinuationFixtureReceipt {
    pub fn into_parts(self) -> (OwnedContinuationPhase, InitialLoopbackFixtureEvidence) {
        (self.phase, self.evidence)
    }
}

impl OwnedContinuationLoopbackFixture {
    pub fn bind() -> Result<Self, Error> {
        Self::bind_fixed(FixedContinuationReply::Complete)
    }
    /// Explicit negative synthetic fixture. The same actual first response,
    /// same owned listener and exact second request; only the fixed second
    /// SSE terminal marker is absent. No arbitrary response bytes.
    pub fn bind_incomplete_second_for_rehearsal() -> Result<Self, Error> {
        Self::bind_fixed(FixedContinuationReply::MissingDone)
    }
    fn bind_fixed(second_reply: FixedContinuationReply) -> Result<Self, Error> {
        Ok(Self {
            initial: OwnedInitialLoopbackFixture::bind()?,
            observation: Arc::new(AtomicU8::new(0)),
            second_reply,
        })
    }
    pub fn destination(&self) -> &str {
        self.initial.destination()
    }
    pub fn observer(&self) -> ContinuationFixtureObserver {
        ContinuationFixtureObserver(Arc::clone(&self.observation))
    }
    pub fn untouched(self) -> Result<(), Error> {
        self.initial.untouched()?;
        self.observation.store(4, Ordering::Release);
        Ok(())
    }
    pub fn stop_without_dispatch(
        self,
        preparation: VerifiedInitialPreparation,
    ) -> (Result<(), Error>, InitialFixtureStopEvidence) {
        let (result, stop) = self.initial.stop_without_dispatch(preparation);
        if result.is_ok() {
            self.observation.store(4, Ordering::Release);
        }
        (result, stop)
    }

    pub async fn execute_initial_observed(
        self,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        preparation: VerifiedInitialPreparation,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> (
        Result<InitialContinuationFixtureReceipt, Error>,
        InitialFixtureStopEvidence,
    ) {
        let stop = InitialFixtureStopEvidence {
            witness: preparation.witness(),
        };
        let witness = preparation.witness();
        let destination = self.initial.destination().to_owned();
        let result = self
            .initial
            .execute_phase(
                registry,
                authority,
                required,
                preparation,
                transport,
                cancellation,
            )
            .await
            .map(|(evidence, listener)| {
                self.observation.store(1, Ordering::Release);
                InitialContinuationFixtureReceipt {
                    phase: OwnedContinuationPhase {
                        listener,
                        destination,
                        initial_witness: witness,
                        tainted: Cell::new(false),
                        observation: self.observation,
                        second_reply: self.second_reply,
                    },
                    evidence,
                }
            });
        (result, stop)
    }
}

fn no_queued_connection(listener: &TcpListener) -> Result<(), Error> {
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        _ => Err(Error::BindingMismatch),
    }
}

fn exact_fixture_output() -> Vec<u8> {
    // Independent fixed synthetic protocol expectation, not a substitute
    // for the actual actor-owned kernel read or durable local result bytes.
    let text = "Pixh synthetic project fixture.\n";
    serde_json::to_vec(&serde_json::json!({"kind":"text","bytes":text.len(),"text":text}))
        .expect("fixed bounded synthetic JSON")
}

#[derive(Clone, Eq, PartialEq)]
pub struct FixtureContinuationBinding {
    pub profile: ProfileVersion,
    pub model: ModelId,
    pub initial_request_sha256: [u8; 32],
    pub call_sha256: [u8; 32],
    pub output_sha256: [u8; 32],
    pub context_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
}

/// Opaque per-preparation identity. Equal bytes alone cannot satisfy it.
pub struct FixtureContinuationWitness {
    identity: Arc<()>,
    incarnation: Arc<()>,
    binding: FixtureContinuationBinding,
}
impl FixtureContinuationWitness {
    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.identity, &other.identity)
            && Arc::ptr_eq(&self.incarnation, &other.incarnation)
            && self.binding == other.binding
    }
}

/// Move-only exact comparison candidate, not consent or a dispatch permit.
/// Created only from verified actual initial provider evidence and exact
/// fixed synthetic local-output grammar. Actor authenticates actual IO and
/// local-result body before constructing this; hashes alone never suffice.
pub struct FixtureContinuationCandidate {
    verified: VerifiedInitialToolRequest,
    identity: Arc<()>,
    preparation: ContinuationPreparation,
    binding: FixtureContinuationBinding,
    body: PreparedRequestBody,
}
impl FixtureContinuationCandidate {
    pub fn derive(
        initial: VerifiedInitialToolRequest,
        canonical_output: &[u8],
    ) -> Result<Self, Error> {
        use crate::project_tool::Tool;
        use sha2::{Digest, Sha256};
        if initial.call().tool() != Tool::ReadText
            || initial.call().id() != "fixture-call"
            || initial.call().components() != ["docs", "fixture.txt"]
            || canonical_output != exact_fixture_output()
        {
            return Err(Error::BindingMismatch);
        }
        let output_sha256 = Sha256::digest(canonical_output).into();
        let preparation = ContinuationPreparation::prepare(
            &initial.historical,
            initial.call(),
            canonical_output,
            output_sha256,
        )?;
        let binding = FixtureContinuationBinding {
            profile: initial.binding().profile,
            model: initial.binding().model,
            initial_request_sha256: preparation.initial_request_sha256(),
            call_sha256: preparation.call_sha256(),
            output_sha256: preparation.output_sha256(),
            context_sha256: preparation.context_sha256(),
            request_sha256: preparation.request_sha256(),
        };
        let body =
            PreparedRequestBody::from_request(preparation.request()).map_err(Error::Transport)?;
        if body.sha256() != binding.request_sha256
            || binding.initial_request_sha256 != initial.binding().request_sha256
        {
            return Err(Error::BindingMismatch);
        }
        Ok(Self {
            verified: initial,
            identity: Arc::new(()),
            preparation,
            binding,
            body,
        })
    }
    pub fn binding(&self) -> &FixtureContinuationBinding {
        &self.binding
    }
    /// Pure comparison request; cannot produce a new transport authority.
    pub fn preparation(&self) -> &ContinuationPreparation {
        &self.preparation
    }
    pub fn witness(&self) -> FixtureContinuationWitness {
        FixtureContinuationWitness {
            identity: Arc::clone(&self.identity),
            incarnation: Arc::clone(&self.verified.evidence.prepared.incarnation),
            binding: self.binding.clone(),
        }
    }
    /// Separate trusted synthetic disclosure attestation, called by the
    /// owned fixture actor only after its actual fresh tag27 commit and
    /// independently confirmed decision. This provider-local comparison
    /// cannot authenticate a journal receipt; runtime must consume the
    /// exact actor receipt and receive its positive ACK before polling.
    /// No ordinary profile, external destination or generic execution.
    pub fn confirm_fixture_disclosure_by_host(
        self,
        witness: &FixtureContinuationWitness,
    ) -> Result<ConfirmedFixtureContinuation, Error> {
        if !self.matches_witness(witness) {
            return Err(Error::BindingMismatch);
        }
        Ok(ConfirmedFixtureContinuation(self))
    }
    pub fn matches_witness(&self, witness: &FixtureContinuationWitness) -> bool {
        Arc::ptr_eq(&self.identity, &witness.identity)
            && Arc::ptr_eq(
                &self.verified.evidence.prepared.incarnation,
                &witness.incarnation,
            )
            && self.binding == witness.binding
    }
}

impl OwnedContinuationPhase {
    pub fn destination(&self) -> &str {
        &self.destination
    }
    fn check_queue(&self) -> Result<(), Error> {
        if self.tainted.get() {
            return Err(Error::BindingMismatch);
        }
        if let Err(error) = no_queued_connection(&self.listener) {
            self.tainted.set(true);
            return Err(error);
        }
        Ok(())
    }
    pub fn close_initial_only(self) -> Result<(), Error> {
        self.check_queue()?;
        self.observation.store(2, Ordering::Release);
        Ok(())
    }
    /// Read-only fresh comparison before any separate disclosure decision.
    /// The same actual phase, registry incarnation and immutable body must
    /// remain live; this method does not approve or execute anything.
    pub fn verify_candidate(
        &self,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        candidate: &FixtureContinuationCandidate,
    ) -> Result<(), Error> {
        if required.canonical_destination != self.destination
            || required.transport != ProfileSetupTransport::LocalLoopbackAnonymous
            || required.authentication != AuthenticationMode::Anonymous
            || required.model.as_str() != FIXTURE_MODEL
            || !candidate
                .verified
                .matches_preparation_witness(&self.initial_witness)
            || candidate.body.sha256() != candidate.binding.request_sha256
            || candidate.binding.profile != required.profile
            || &candidate.binding.model != required.model
            || candidate.preparation.context_sha256() != candidate.binding.context_sha256
            || candidate.preparation.output_sha256() != candidate.binding.output_sha256
        {
            return Err(Error::BindingMismatch);
        }
        registry.verify_native_project_prepared(
            authority,
            required,
            &candidate.verified.evidence.prepared,
            &candidate.verified.historical,
            &candidate.verified.binding(),
        )?;
        let actual = self
            .listener
            .local_addr()
            .map_err(|_| Error::BindingMismatch)?;
        if self.destination != format!("http://{actual}/v1/chat/completions") {
            return Err(Error::BindingMismatch);
        }
        self.check_queue()
    }
}

/// Move-only separate synthetic disclosure preparation. Neither an
/// ordinary request nor a reconstructed historical hash can create it.
pub struct ConfirmedFixtureContinuation(FixtureContinuationCandidate);
impl ConfirmedFixtureContinuation {
    pub fn binding(&self) -> &FixtureContinuationBinding {
        self.0.binding()
    }
    pub fn witness(&self) -> FixtureContinuationWitness {
        self.0.witness()
    }
    pub fn matches_witness(&self, witness: &FixtureContinuationWitness) -> bool {
        self.0.matches_witness(witness)
    }
}

/// Opaque evidence that the exact second local preparation/socket owner
/// has returned or been dropped before dispatch. No remote no-effect.
pub struct ContinuationFixtureStopEvidence {
    witness: FixtureContinuationWitness,
    never_polled_verified: bool,
}
impl ContinuationFixtureStopEvidence {
    pub fn matches_preparation(&self, witness: &FixtureContinuationWitness) -> bool {
        self.witness.matches(witness)
    }
    pub fn never_polled_verified(&self) -> bool {
        self.never_polled_verified
    }
}

/// Actual strict final transport evidence and verified two synthetic POSTs,
/// same original listener and no queued third connection. The actor must
/// match all retained receipt/slot/fence/disclosure fields before settlement.
pub struct FixtureContinuationReceipt {
    evidence: CompletionEvidence,
    witness: FixtureContinuationWitness,
}
impl FixtureContinuationReceipt {
    pub fn matches_preparation(&self, witness: &FixtureContinuationWitness) -> bool {
        self.witness.matches(witness)
    }
    pub fn binding(&self) -> &FixtureContinuationBinding {
        &self.witness.binding
    }
    pub fn post_count(&self) -> u8 {
        2
    }
    pub fn body(&self) -> &str {
        self.evidence.body()
    }
    pub fn into_body(self) -> String {
        self.evidence.into_body()
    }
}

// The shared strict text collector consumes only this private sealed
// preparation, never caller-provided scope/body/hashes.
pub(in crate::registry) struct FixtureContinuationDispatch(ConfirmedFixtureContinuation);
impl FixtureContinuationDispatch {
    pub(in crate::registry) fn into_payload(
        self,
    ) -> (FixtureContinuationBinding, PreparedRequestBody) {
        (self.0.0.binding, self.0.0.body)
    }
}

fn fixed_response(reply: FixedContinuationReply) -> Vec<u8> {
    let delta = serde_json::json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"Verified synthetic continuation."}}]});
    let finish = serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    let done = match reply {
        FixedContinuationReply::Complete => "data: [DONE]\n\n",
        FixedContinuationReply::MissingDone => "",
    };
    format!("data: {delta}\n\ndata: {finish}\n\n{done}").into_bytes()
}

impl OwnedContinuationPhase {
    /// The sole trusted runtime calls this after the actual actor arm is
    /// consumed when no second request can be dispatched. Exact initial
    /// socket identity and empty untainted queue are required for no poll
    /// observation; any uncertain custody remains conservative.
    pub fn stop_without_dispatch(
        self,
        prepared: ConfirmedFixtureContinuation,
    ) -> (Result<(), Error>, ContinuationFixtureStopEvidence) {
        let witness = prepared.witness();
        let exact = prepared
            .0
            .verified
            .matches_preparation_witness(&self.initial_witness);
        drop(prepared);
        let result = if exact {
            self.close_initial_only()
        } else {
            Err(Error::BindingMismatch)
        };
        let never_polled_verified = result.is_ok();
        (
            result,
            ContinuationFixtureStopEvidence {
                witness,
                never_polled_verified,
            },
        )
    }

    /// Fixture-only second dispatch, after separate actor disclosure commit,
    /// consumption and positive bounded runtime acknowledgement. The fixed
    /// output and actual same listener/registry are independently checked.
    /// Stop evidence is minted only after return of the owned future and
    /// its bounded server join; a dropped future produces no stop proof.
    pub async fn execute_once_observed(
        self,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        prepared: ConfirmedFixtureContinuation,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> (
        Result<FixtureContinuationReceipt, Error>,
        ContinuationFixtureStopEvidence,
    ) {
        let response = fixed_response(self.second_reply);
        self.execute_reply_observed(
            registry,
            authority,
            required,
            prepared,
            transport,
            cancellation,
            response,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_reply_observed(
        self,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        prepared: ConfirmedFixtureContinuation,
        transport: &Transport,
        cancellation: &Cancellation,
        response: Vec<u8>,
    ) -> (
        Result<FixtureContinuationReceipt, Error>,
        ContinuationFixtureStopEvidence,
    ) {
        let before = self.verify_candidate(registry, authority, required, &prepared.0);
        if before.is_err() || cancellation.is_cancelled() {
            let (stopped, stop) = self.stop_without_dispatch(prepared);
            let error = before.err().unwrap_or(Error::Transport(Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::NotAttempted,
            }));
            return (stopped.and(Err(error)), stop);
        }
        let witness = prepared.witness();
        let stop = ContinuationFixtureStopEvidence {
            witness: prepared.witness(),
            never_polled_verified: false,
        };
        let result = self
            .execute_second_phase(
                registry,
                prepared,
                transport,
                cancellation,
                response,
                witness,
            )
            .await;
        (result, stop)
    }

    async fn execute_second_phase(
        self,
        registry: &ProviderRegistry,
        prepared: ConfirmedFixtureContinuation,
        transport: &Transport,
        cancellation: &Cancellation,
        response: Vec<u8>,
        witness: FixtureContinuationWitness,
    ) -> Result<FixtureContinuationReceipt, Error> {
        let expected = request_bytes(prepared.0.preparation.request()).map_err(Error::Transport)?;
        let server = start_continuation_fixture_server(self.listener, expected, response)?;
        let result = registry
            .execute_project_fixture_continuation(
                FixtureContinuationDispatch(prepared),
                transport,
                cancellation,
            )
            .await;
        let (posts, listener) = server.finish()?;
        if posts != 1 {
            return Err(Error::BindingMismatch);
        }
        no_queued_connection(&listener)?;
        drop(listener);
        self.observation.store(3, Ordering::Release);
        let evidence = result.map_err(|_| Error::BindingMismatch)?;
        if !evidence.belongs_to(registry)
            || evidence.profile_version() != witness.binding.profile
            || evidence.model() != &witness.binding.model
            || evidence.context_sha256() != witness.binding.context_sha256
            || evidence.request_sha256() != witness.binding.request_sha256
        {
            return Err(Error::BindingMismatch);
        }
        Ok(FixtureContinuationReceipt { evidence, witness })
    }
}

// Tests exercise the real provider owner through separate synthetic
// confirmation and a bounded positive ACK; no actor or product claim.
#[cfg(test)]
mod tests {
    use super::super::owned_loopback_fixture::fixture_request;
    use super::*;
    use crate::{
        registry::{ActivationCredential, ApprovedProfile, ProfileId},
        transport::tests::normal_transport,
    };
    use std::time::Duration;

    struct SyntheticDisclosureApproval(FixtureContinuationCandidate);
    fn explicit_disclosure_approval(
        candidate: FixtureContinuationCandidate,
    ) -> SyntheticDisclosureApproval {
        SyntheticDisclosureApproval(candidate)
    }
    #[derive(Clone, Copy)]
    enum SecondReply {
        Complete,
        AttemptedTool,
        MissingDone,
    }
    fn response(reply: SecondReply) -> Vec<u8> {
        let delta = match reply {
            SecondReply::AttemptedTool => {
                serde_json::json!({"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"third-call","type":"function","function":{"name":"pixh_project_read_text","arguments":"{}"}}]}}]})
            }
            _ => {
                serde_json::json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"Verified synthetic continuation."}}]})
            }
        };
        let finish = serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        let done = if matches!(reply, SecondReply::MissingDone) {
            ""
        } else {
            "data: [DONE]\n\n"
        };
        format!("data: {delta}\n\ndata: {finish}\n\n{done}").into_bytes()
    }
    #[allow(clippy::too_many_arguments)]
    async fn execute_second_for_test(
        phase: OwnedContinuationPhase,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        approved: SyntheticDisclosureApproval,
        acknowledgement: tokio::sync::oneshot::Receiver<()>,
        reply: SecondReply,
        cancellation: &Cancellation,
    ) -> Result<FixtureContinuationReceipt, Error> {
        let candidate = approved.0;
        phase.verify_candidate(registry, authority, required, &candidate)?;
        let witness = candidate.witness();
        let prepared = candidate.confirm_fixture_disclosure_by_host(&witness)?;
        let acknowledged = tokio::select! { biased;
            _=cancellation.cancelled()=>false,
            result=tokio::time::timeout(Duration::from_secs(1), acknowledgement)=>matches!(result,Ok(Ok(()))),
        };
        if !acknowledged || cancellation.is_cancelled() {
            let (stopped, stop) = phase.stop_without_dispatch(prepared);
            stopped?;
            assert!(stop.matches_preparation(&witness));
            assert!(stop.never_polled_verified());
            return Err(Error::Transport(Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::NotAttempted,
            }));
        }
        let (result, stop) = if matches!(reply, SecondReply::Complete | SecondReply::MissingDone) {
            phase
                .execute_once_observed(
                    registry,
                    authority,
                    required,
                    prepared,
                    &normal_transport(),
                    cancellation,
                )
                .await
        } else {
            phase
                .execute_reply_observed(
                    registry,
                    authority,
                    required,
                    prepared,
                    &normal_transport(),
                    cancellation,
                    response(reply),
                )
                .await
        };
        assert!(stop.matches_preparation(&witness));
        assert!(!stop.never_polled_verified());
        result
    }

    #[test]
    fn owned_continuation_fixture_untouched_zero_post() {
        let fixture = OwnedContinuationLoopbackFixture::bind().unwrap();
        let observer = fixture.observer();
        fixture.untouched().unwrap();
        assert_eq!(
            observer.observation(),
            ContinuationFixtureObservation::UntouchedVerified
        );
    }

    #[tokio::test]
    async fn actual_same_listener_continuation_requires_separate_decision_and_ack() {
        // Explicit deny, missing ACK, verified success, any second tool or
        // incomplete terminal refused. No third request can be accepted.
        for disposition in 0..10 {
            let fixture = if disposition == 4 {
                OwnedContinuationLoopbackFixture::bind_incomplete_second_for_rehearsal().unwrap()
            } else {
                OwnedContinuationLoopbackFixture::bind().unwrap()
            };
            let observer = fixture.observer();
            let destination = fixture.destination().to_owned();
            let model = ModelId::new(FIXTURE_MODEL).unwrap();
            let profile = ProfileVersion::new(ProfileId::from_raw(1).unwrap(), 3).unwrap();
            let registry = ProviderRegistry::from_persisted_activation(
                profile,
                ApprovedProfile::confirmed_by_host(
                    Endpoint::local_model_http(&destination).unwrap(),
                    model.clone(),
                    AuthenticationMode::Anonymous,
                ),
                ActivationCredential::from_native_input(None),
            )
            .unwrap();
            let required = ProjectProviderRequirement {
                profile,
                model: &model,
                protocol: Protocol::OpenAiChatCompletions,
                authentication: AuthenticationMode::Anonymous,
                transport: ProfileSetupTransport::LocalLoopbackAnonymous,
                canonical_destination: &destination,
            };
            let authority = registry.bind_native_project_authority(&required).unwrap();
            let challenge = registry
                .initial_project_tool_challenge(
                    profile,
                    model.clone(),
                    fixture_request([1; 32]).unwrap(),
                )
                .unwrap();
            let prepared = registry
                .confirm_initial_project_tool_by_host(challenge)
                .unwrap();
            let expected = prepared.binding();
            let verified = registry
                .verify_native_project_initial_preparation(
                    &authority,
                    &required,
                    prepared,
                    fixture_request([1; 32]).unwrap(),
                    expected.clone(),
                )
                .unwrap();
            let initial_witness = verified.witness();
            let cancellation = Cancellation::new();
            let (result, stop) = fixture
                .execute_initial_observed(
                    &registry,
                    &authority,
                    &required,
                    verified,
                    &normal_transport(),
                    &cancellation,
                )
                .await;
            assert!(stop.matches_preparation(&initial_witness));
            let (phase, first) = result.unwrap().into_parts();
            assert_eq!(phase.destination(), destination);
            assert_eq!(first.post_count(), 1);
            assert_eq!(
                observer.observation(),
                ContinuationFixtureObservation::InitialPostVerified
            );
            let verified = registry
                .verify_native_project_authorized_evidence(
                    &authority,
                    &required,
                    first.into_evidence(),
                    fixture_request([1; 32]).unwrap(),
                    expected,
                )
                .unwrap();
            if disposition == 5 {
                assert!(
                    FixtureContinuationCandidate::derive(
                        verified,
                        b"{\"kind\":\"text\",\"bytes\":0,\"text\":\"\"}"
                    )
                    .is_err()
                );
                phase.close_initial_only().unwrap();
                assert_eq!(
                    observer.observation(),
                    ContinuationFixtureObservation::InitialOnlyVerified
                );
                continue;
            }
            let candidate =
                FixtureContinuationCandidate::derive(verified, &exact_fixture_output()).unwrap();
            let witness = candidate.witness();
            assert!(candidate.matches_witness(&witness));
            phase
                .verify_candidate(&registry, &authority, &required, &candidate)
                .unwrap();
            // Equal profile/version/model with different registry incarnation
            // still cannot claim this actual initial result or second request.
            let foreign = ProviderRegistry::from_persisted_activation(
                profile,
                ApprovedProfile::confirmed_by_host(
                    Endpoint::local_model_http(&destination).unwrap(),
                    model.clone(),
                    AuthenticationMode::Anonymous,
                ),
                ActivationCredential::from_native_input(None),
            )
            .unwrap();
            let foreign_authority = foreign.bind_native_project_authority(&required).unwrap();
            assert!(
                phase
                    .verify_candidate(&foreign, &foreign_authority, &required, &candidate)
                    .is_err()
            );
            if disposition == 9 {
                // A separately constructed same-value comparison is not
                // the candidate's exact retained preparation identity.
                let foreign_witness = FixtureContinuationWitness {
                    identity: Arc::new(()),
                    incarnation: Arc::clone(&witness.incarnation),
                    binding: witness.binding.clone(),
                };
                assert!(
                    candidate
                        .confirm_fixture_disclosure_by_host(&foreign_witness)
                        .is_err()
                );
                phase.close_initial_only().unwrap();
                assert_eq!(
                    observer.observation(),
                    ContinuationFixtureObservation::InitialOnlyVerified
                );
                continue;
            }
            if disposition == 8 {
                // Actual unexpected incoming connection on the retained
                // fixture listener. The verifier consumes that connection
                // when refusing it; a later empty queue must not clear the
                // same phase's refusal or mint an initial-only proof.
                let unexpected = std::net::TcpStream::connect_timeout(
                    &phase.listener.local_addr().unwrap(),
                    Duration::from_secs(1),
                )
                .unwrap();
                assert!(
                    phase
                        .verify_candidate(&registry, &authority, &required, &candidate)
                        .is_err()
                );
                drop(unexpected);
                assert!(
                    phase
                        .verify_candidate(&registry, &authority, &required, &candidate)
                        .is_err()
                );
                assert!(phase.close_initial_only().is_err());
                assert_eq!(
                    observer.observation(),
                    ContinuationFixtureObservation::InitialPostVerified
                );
                continue;
            }
            if disposition == 0 {
                drop(candidate);
                phase.close_initial_only().unwrap();
                assert_eq!(
                    observer.observation(),
                    ContinuationFixtureObservation::InitialOnlyVerified
                );
                continue;
            }
            let approved = explicit_disclosure_approval(candidate);
            let (ack, acknowledged) = tokio::sync::oneshot::channel();
            let mut held_ack = Some(ack);
            if disposition == 1 {
                drop(held_ack.take());
            } else if disposition != 6 {
                held_ack.take().unwrap().send(()).unwrap();
            }
            if disposition == 7 {
                cancellation.cancel();
            }
            let reply = match disposition {
                3 => SecondReply::AttemptedTool,
                4 => SecondReply::MissingDone,
                _ => SecondReply::Complete,
            };
            let result = execute_second_for_test(
                phase,
                &registry,
                &authority,
                &required,
                approved,
                acknowledged,
                reply,
                &cancellation,
            )
            .await;
            drop(held_ack);
            if matches!(disposition, 1 | 6 | 7) {
                assert!(result.is_err());
                assert_eq!(
                    observer.observation(),
                    ContinuationFixtureObservation::InitialOnlyVerified
                );
            } else {
                assert_eq!(
                    observer.observation(),
                    ContinuationFixtureObservation::TwoPostsVerified
                );
                if disposition == 2 {
                    let receipt = result.unwrap();
                    assert!(receipt.matches_preparation(&witness));
                    assert_eq!(receipt.body(), "Verified synthetic continuation.");
                } else {
                    assert!(result.is_err());
                }
            }
        }
    }
}
