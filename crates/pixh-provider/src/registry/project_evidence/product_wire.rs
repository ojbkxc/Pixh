//! Explicit non-fixture native project wire custody. The actual provider
//! registry owns credentials and immutable request bytes. These public
//! comparison objects are NOT actor receipts, native consent, local IO or
//! dispatch authority. Until C5 supplies an actor-issued consumed arm, the
//! sealed transport constructors remain private (unit tests exercise them).
use super::*;
use crate::{
    profile::ProfileError,
    registry::execution::{CompletionEvidence, ExecutionFailure},
    transport::{Cancellation, Delivery, Failure, FailureKind, PreparedRequestBody, Transport},
};

/// Exact actor-derived comparison inputs for the continuation. The actor
/// must authenticate the local result and obtain separate disclosure consent.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ProductContinuationDigests {
    pub output_sha256: [u8; 32],
    pub context_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
}

#[derive(Clone, Eq, PartialEq)]
pub struct ProductContinuationBinding {
    pub initial: InitialBinding,
    pub call_sha256: [u8; 32],
    pub continuation: ProductContinuationDigests,
}

/// Distinguishes independently derived byte-identical preparations and
/// registry incarnations. No public constructor, Clone, serialization or
/// authority to send. Retain in the actual actor before the future tag27.
pub struct ProductContinuationWitness {
    registry: Arc<()>,
    slot: Arc<()>,
    binding: ProductContinuationBinding,
}
impl ProductContinuationWitness {
    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.registry, &other.registry)
            && Arc::ptr_eq(&self.slot, &other.slot)
            && self.binding == other.binding
    }
}

/// Derived from actual verified initial transport evidence, not historical
/// scalar hashes alone. Canonical local output comparison does not prove
/// that a file was actually read. No fixed fixture model, tool or path.
pub struct ProductContinuationCandidate {
    initial: VerifiedInitialToolRequest,
    preparation: ContinuationPreparation,
    binding: ProductContinuationBinding,
    wire: PreparedRequestBody,
    slot: Arc<()>,
}
impl ProductContinuationCandidate {
    pub fn derive(
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        initial: VerifiedInitialToolRequest,
        canonical_output: &[u8],
        expected: ProductContinuationDigests,
    ) -> Result<Self, Error> {
        registry.verify_native_project_prepared(
            authority,
            required,
            &initial.evidence.prepared,
            &initial.historical,
            &initial.binding(),
        )?;
        let preparation = initial.verify_rederived_continuation(
            canonical_output,
            expected.output_sha256,
            expected.context_sha256,
            expected.request_sha256,
        )?;
        let wire =
            PreparedRequestBody::from_request(preparation.request()).map_err(Error::Transport)?;
        if wire.sha256() != expected.request_sha256 {
            return Err(Error::BindingMismatch);
        }
        let binding = ProductContinuationBinding {
            initial: initial.binding(),
            call_sha256: initial.call().request_sha256(),
            continuation: expected,
        };
        Ok(Self {
            initial,
            preparation,
            binding,
            wire,
            slot: Arc::new(()),
        })
    }
    pub fn binding(&self) -> &ProductContinuationBinding {
        &self.binding
    }
    pub fn preparation(&self) -> &ContinuationPreparation {
        &self.preparation
    }
    pub fn witness(&self) -> ProductContinuationWitness {
        ProductContinuationWitness {
            registry: Arc::clone(&self.initial.evidence.prepared.incarnation),
            slot: Arc::clone(&self.slot),
            binding: self.binding.clone(),
        }
    }
    pub fn matches_witness(&self, witness: &ProductContinuationWitness) -> bool {
        self.witness().matches(witness)
    }
    pub fn matches_initial(&self, witness: &InitialPreparationWitness) -> bool {
        self.initial.matches_preparation_witness(witness)
    }
    /// Fresh exact native registry comparison. No send or permission.
    pub fn verify_current(
        &self,
        registry: &ProviderRegistry,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
    ) -> Result<(), Error> {
        registry.verify_native_project_prepared(
            authority,
            required,
            &self.initial.evidence.prepared,
            &self.initial.historical,
            &self.binding.initial,
        )?;
        let expected = self.binding.continuation;
        if self.preparation.initial_request_sha256() != self.binding.initial.request_sha256
            || self.preparation.call_sha256() != self.binding.call_sha256
            || self.preparation.output_sha256() != expected.output_sha256
            || self.preparation.context_sha256() != expected.context_sha256
            || self.preparation.request_sha256() != expected.request_sha256
            || self.wire.sha256() != expected.request_sha256
        {
            return Err(Error::BindingMismatch);
        }
        Ok(())
    }
}

// No non-test constructor exists. The eventual runtime owner must consume
// the exact C5 actor permit and positive receipt, not expose these seals.
#[allow(dead_code)]
struct ProductInitialDispatch(VerifiedInitialPreparation);
#[allow(dead_code)]
impl ProviderRegistry {
    async fn execute_native_product_initial(
        &self,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        dispatch: ProductInitialDispatch,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<InitialToolRequestEvidence, Error> {
        self.verify_native_project_initial_comparison(authority, required, &dispatch.0)?;
        let VerifiedInitialPreparation { prepared, wire, .. } = dispatch.0;
        let entry = self.checked_project_initial(&prepared)?;
        let expected = prepared.binding().request_sha256;
        let call = entry
            .profile
            .stream_product_project_tool(
                transport,
                required.transport,
                wire,
                expected,
                cancellation,
            )
            .await
            .map_err(|error| match error {
                ProfileError::Credential(error) => {
                    Error::Registry(RegistryError::Credential(error))
                }
                ProfileError::Transport(error) => Error::Transport(error),
            })?;
        if cancellation.is_cancelled() {
            return Err(Error::Transport(Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::MayHaveReachedProvider,
            }));
        }
        Ok(InitialToolRequestEvidence { prepared, call })
    }
}

/// Private move-only continuation dispatch seal: only the module's tests
/// construct this until real actor-issued disclosure receipt integration.
#[allow(dead_code)]
pub(in crate::registry) struct ProductContinuationDispatch(ProductContinuationCandidate);
#[allow(dead_code)]
impl ProductContinuationDispatch {
    pub(in crate::registry) fn into_payload(
        self,
    ) -> (Arc<()>, ProductContinuationBinding, PreparedRequestBody) {
        let candidate = self.0;
        (
            candidate.initial.evidence.prepared.incarnation,
            candidate.binding,
            candidate.wire,
        )
    }
}

#[allow(dead_code)]
struct ProductContinuationReceipt {
    evidence: CompletionEvidence,
    witness: ProductContinuationWitness,
}
#[allow(dead_code)]
#[derive(Debug)]
enum ProductContinuationFailure {
    Comparison(Error),
    Execution(ExecutionFailure),
}
#[allow(dead_code)]
impl ProviderRegistry {
    async fn execute_native_product_continuation(
        &self,
        authority: &NativeProjectAuthority,
        required: &ProjectProviderRequirement<'_>,
        dispatch: ProductContinuationDispatch,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<ProductContinuationReceipt, ProductContinuationFailure> {
        dispatch
            .0
            .verify_current(self, authority, required)
            .map_err(ProductContinuationFailure::Comparison)?;
        let witness = dispatch.0.witness();
        let evidence = self
            .execute_project_product_continuation(dispatch, transport, cancellation)
            .await
            .map_err(ProductContinuationFailure::Execution)?;
        let binding = &witness.binding;
        if !evidence.belongs_to(self)
            || evidence.profile_version() != binding.initial.profile
            || evidence.model() != &binding.initial.model
            || evidence.context_sha256() != binding.continuation.context_sha256
            || evidence.request_sha256() != binding.continuation.request_sha256
        {
            return Err(ProductContinuationFailure::Execution(ExecutionFailure {
                kind: super::super::execution::ExecutionErrorKind::InvalidRequest,
                delivery: Delivery::MayHaveReachedProvider,
            }));
        }
        Ok(ProductContinuationReceipt { evidence, witness })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        project_tool::Tool,
        registry::{ActivationCredential, ApprovedProfile, ProfileId},
        transport::{
            Endpoint,
            tests::{headers, normal_transport, read_request_bytes},
        },
    };
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::{
        io::{self, Write},
        net::TcpListener,
        thread,
        time::{Duration, Instant},
    };

    fn no_request(listener: &TcpListener) {
        assert!(matches!(listener.accept(), Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    }
    fn phase(
        listener: TcpListener,
        expected: Vec<u8>,
        response: Vec<u8>,
    ) -> thread::JoinHandle<TcpListener> {
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(2))
                    }
                    other => panic!("owned phase connection absent: {other:?}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            let (head, bytes) = read_request_bytes(&mut socket);
            assert!(head.starts_with("POST /custom/product/chat HTTP/1.1\r\n"));
            assert!(!head.to_ascii_lowercase().contains("authorization:"));
            assert_eq!(bytes, expected);
            headers(&mut socket, "text/event-stream", response.len());
            socket.write_all(&response).unwrap();
            drop(socket);
            no_request(&listener);
            listener
        })
    }
    fn initial() -> InitialProjectRequest {
        InitialProjectRequest::prepare(
            json!({"model":"actual-local-model","stream":true,"n":1,
            "messages":[{"role":"user","content":"List a selected project subdirectory"}]}),
            [83; 32],
        )
        .unwrap()
    }
    fn tool_response() -> Vec<u8> {
        let delta = json!({"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"list-actual","type":"function","function":{"name":"pixh_project_list","arguments":"{\"components\":[\"src\"]}"}}]}}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
        format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n").into_bytes()
    }
    fn text_response() -> Vec<u8> {
        let delta = json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"Observed project listing."}}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n").into_bytes()
    }
    #[tokio::test]
    async fn actual_nonfixture_initial_wire_and_strict_continuation_only_after_private_seals() {
        for action in 0..5 {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let destination = format!(
                "http://{}/custom/product/chat",
                listener.local_addr().unwrap()
            );
            let model = ModelId::new("actual-local-model").unwrap();
            let profile = ProfileVersion::new(ProfileId::from_raw(3).unwrap(), 7).unwrap();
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
            let prompt = registry
                .initial_project_tool_challenge(profile, model.clone(), initial())
                .unwrap();
            assert_eq!(
                registry.initial_project_tool_view(&prompt).unwrap().path(),
                "/custom/product/chat"
            );
            let prepared = registry
                .confirm_initial_project_tool_by_host(prompt)
                .unwrap();
            let expected = prepared.binding();
            let verified = registry
                .verify_native_project_initial_preparation(
                    &authority,
                    &required,
                    prepared,
                    initial(),
                    expected.clone(),
                )
                .unwrap();
            let initial_witness = verified.witness();
            no_request(&listener);
            let cancel = Cancellation::new();
            if action == 0 {
                cancel.cancel();
                assert!(matches!(
                    registry
                        .execute_native_product_initial(
                            &authority,
                            &required,
                            ProductInitialDispatch(verified),
                            &normal_transport(),
                            &cancel
                        )
                        .await,
                    Err(Error::Transport(Failure {
                        delivery: Delivery::NotAttempted,
                        ..
                    }))
                ));
                no_request(&listener);
                continue;
            }
            let first = phase(
                listener,
                serde_json::to_vec(initial().request()).unwrap(),
                tool_response(),
            );
            let actual = registry
                .execute_native_product_initial(
                    &authority,
                    &required,
                    ProductInitialDispatch(verified),
                    &normal_transport(),
                    &cancel,
                )
                .await
                .unwrap();
            let listener = first.join().unwrap();
            let actual = registry
                .verify_native_project_authorized_evidence(
                    &authority,
                    &required,
                    actual,
                    initial(),
                    expected,
                )
                .unwrap();
            assert!(actual.matches_preparation_witness(&initial_witness));
            assert_eq!(actual.call().tool(), Tool::ListDirectory);
            assert_eq!(actual.call().components(), ["src"]);
            let output=serde_json::to_vec(&json!({"kind":"directory","entries":[{"name":"sample.rs","kind":"file","bytes":12}],"excluded":0})).unwrap();
            let output_sha256 = Sha256::digest(&output).into();
            let comparison =
                ContinuationPreparation::prepare(&initial(), actual.call(), &output, output_sha256)
                    .unwrap();
            let mut digests = ProductContinuationDigests {
                output_sha256,
                context_sha256: comparison.context_sha256(),
                request_sha256: comparison.request_sha256(),
            };
            if action == 1 {
                digests.request_sha256 = [1; 32];
                assert!(
                    ProductContinuationCandidate::derive(
                        &registry, &authority, &required, actual, &output, digests
                    )
                    .is_err()
                );
                no_request(&listener);
                continue;
            }
            let candidate = ProductContinuationCandidate::derive(
                &registry, &authority, &required, actual, &output, digests,
            )
            .unwrap();
            assert!(candidate.matches_initial(&initial_witness));
            let witness = candidate.witness();
            assert!(candidate.matches_witness(&witness));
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
            let foreign_auth = foreign.bind_native_project_authority(&required).unwrap();
            assert!(
                candidate
                    .verify_current(&foreign, &foreign_auth, &required)
                    .is_err()
            );
            no_request(&listener);
            if action == 2 {
                drop(candidate);
                no_request(&listener);
                continue;
            }
            // Synthetic test-only seal; real application must instead wait for
            // the actor's actual independently approved disclosure arm.
            let second = phase(
                listener,
                serde_json::to_vec(comparison.request()).unwrap(),
                if action == 3 {
                    text_response()
                } else {
                    tool_response()
                },
            );
            let result = registry
                .execute_native_product_continuation(
                    &authority,
                    &required,
                    ProductContinuationDispatch(candidate),
                    &normal_transport(),
                    &cancel,
                )
                .await;
            let listener = second.join().unwrap();
            no_request(&listener);
            if action == 3 {
                let receipt = result.unwrap();
                assert!(receipt.witness.matches(&witness));
                assert_eq!(receipt.evidence.body(), "Observed project listing.");
            } else {
                assert!(matches!(
                    result,
                    Err(ProductContinuationFailure::Execution(ExecutionFailure {
                        delivery: Delivery::MayHaveReachedProvider,
                        ..
                    }))
                ));
            }
        }
    }
}
