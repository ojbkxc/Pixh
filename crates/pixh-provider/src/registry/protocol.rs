//! Original protocol selection and native-consent planning, plus a sealed
//! Anthropic provider owner after explicit native setup/dispatch approval.
//! Deliberately separate from OpenAI activation and execution types; no
//! implicit protocol conversion, credential reuse, provider fallback, worker
//! registration, durable mutation or renderer authority. The actual host
//! must verify an independently enabled durable protocol generation and run
//! admission before invoking this native-only owner.

use super::{ModelId, ProfileVersion};
use crate::{
    anthropic::{self, Message},
    transport::{Endpoint, request_bytes},
};
use sha2::{Digest, Sha256};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_DURABLE_ID: u64 = 9_007_199_254_740_991;
// Match the existing runtime worker's upper bound; the future native owner
// must additionally enforce its own actual actor/worker lease.
const CONSENT_MAX_AGE: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    OpenAiChatCompletions,
    AnthropicMessages,
}
impl Protocol {
    pub fn exact_id(value: &str) -> Result<Self, Error> {
        match value {
            "openai-completions" => Ok(Self::OpenAiChatCompletions),
            "anthropic-messages" => Ok(Self::AnthropicMessages),
            _ => Err(Error::UnsupportedProtocol),
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenAiChatCompletions => "openai-completions",
            Self::AnthropicMessages => "anthropic-messages",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialPolicy {
    Anonymous,
    OpenAiBearer,
    FreshAnthropicApiKey,
}
impl CredentialPolicy {
    fn id(self) -> &'static str {
        match self {
            Self::Anonymous => "anonymous",
            Self::OpenAiBearer => "openai-bearer",
            Self::FreshAnthropicApiKey => "fresh-anthropic-api-key",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    UnsupportedProtocol,
    ProtocolMismatch,
    CredentialPolicyMismatch,
    InvalidDestination,
    InvalidModel,
    InvalidScope,
    WrongBinding,
    StaleScope,
    StaleContext,
    Expired,
    InvalidRequest,
    RequestBindingMismatch,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

/// Borrowed private review only. Endpoint path may disclose private routing
/// data. Never log or marshal this view to a renderer; it contains no key,
/// presence status, credential lease, network authority or arbitrary headers.
pub struct ProfileReview<'a> {
    endpoint: &'a Endpoint,
    model: &'a ModelId,
    protocol: Protocol,
    credential_policy: CredentialPolicy,
}
impl ProfileReview<'_> {
    pub fn protocol(&self) -> Protocol {
        self.protocol
    }
    pub fn credential_policy(&self) -> CredentialPolicy {
        self.credential_policy
    }
    pub fn destination(&self) -> &str {
        self.endpoint.canonical_url().as_str()
    }
    pub fn model(&self) -> &ModelId {
        self.model
    }
    pub fn api_version(&self) -> &'static str {
        anthropic::API_VERSION
    }
    pub fn key_header_name(&self) -> &'static str {
        anthropic::KEY_HEADER
    }
}

/// Unapproved immutable setup candidate. This is not an existing
/// ApprovedProfile and cannot be used by ProviderRegistry activation.
/// Even a known OpenAI protocol does not fall through to its existing route.
pub struct ProfileDraft {
    endpoint: Endpoint,
    model: ModelId,
    protocol: Protocol,
    credential_policy: CredentialPolicy,
}
impl ProfileDraft {
    pub fn https(
        protocol: Protocol,
        destination: &str,
        model: &str,
        credential_policy: CredentialPolicy,
    ) -> Result<Self, Error> {
        Self::validate_selection(protocol, credential_policy)?;
        let endpoint = Endpoint::https(destination).map_err(|_| Error::InvalidDestination)?;
        Self::from_admitted_endpoint(endpoint, protocol, destination, model, credential_policy)
    }

    #[cfg(test)]
    fn literal_loopback_fixture(destination: &str, model: &str) -> Result<Self, Error> {
        let protocol = Protocol::AnthropicMessages;
        let credential_policy = CredentialPolicy::FreshAnthropicApiKey;
        Self::validate_selection(protocol, credential_policy)?;
        let endpoint =
            Endpoint::loopback_http(destination).map_err(|_| Error::InvalidDestination)?;
        Self::from_admitted_endpoint(endpoint, protocol, destination, model, credential_policy)
    }

    fn validate_selection(
        protocol: Protocol,
        credential_policy: CredentialPolicy,
    ) -> Result<(), Error> {
        if protocol != Protocol::AnthropicMessages {
            return Err(Error::UnsupportedProtocol);
        }
        if credential_policy != CredentialPolicy::FreshAnthropicApiKey {
            return Err(Error::CredentialPolicyMismatch);
        }
        Ok(())
    }

    fn from_admitted_endpoint(
        endpoint: Endpoint,
        protocol: Protocol,
        destination: &str,
        model: &str,
        credential_policy: CredentialPolicy,
    ) -> Result<Self, Error> {
        // Exact complete canonical route; no guessed path or protocol fallback.
        if endpoint.canonical_url().as_str() != destination
            || !endpoint.canonical_url().path().ends_with("/messages")
        {
            return Err(Error::InvalidDestination);
        }
        // Use the existing conservative durable model identity intersection.
        if !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b':'))
        {
            return Err(Error::InvalidModel);
        }
        let model = ModelId::new(model).map_err(|_| Error::InvalidModel)?;
        Ok(Self {
            endpoint,
            model,
            protocol,
            credential_policy,
        })
    }
    pub fn review(&self) -> ProfileReview<'_> {
        ProfileReview {
            endpoint: &self.endpoint,
            model: &self.model,
            protocol: self.protocol,
            credential_policy: self.credential_policy,
        }
    }

    /// Creates a fresh empty `AnthropicProfile` bound to this draft's exact
    /// canonical destination. Never copies, shares, or inherits credentials.
    pub fn empty_anthropic_profile(
        &self,
    ) -> Result<crate::profile::AnthropicProfile, crate::profile::ProfileError> {
        let url = self.endpoint.canonical_url();
        match url.scheme() {
            "https" => crate::profile::AnthropicProfile::https(url.as_str()),
            "http" => crate::profile::AnthropicProfile::loopback_http(url.as_str()),
            _ => Err(crate::profile::ProfileError::Transport(
                crate::transport::Failure::before(crate::transport::FailureKind::InvalidEndpoint),
            )),
        }
    }

    /// Trusted host attestation *only* after a real affirmative native setup
    /// decision and exact durable profile generation verification. This
    /// consumes the plan but cannot create a profile, activate a worker or
    /// assume that a credential has been entered.
    pub fn bind_after_native_approval(
        self,
        scope: ProfileVersion,
    ) -> Result<ProfileBinding, Error> {
        if scope.id().get() > MAX_DURABLE_ID || scope.revision() > MAX_DURABLE_ID {
            return Err(Error::InvalidScope);
        }
        let binding_sha256 = route_digest(&self, scope);
        Ok(ProfileBinding {
            profile: self,
            scope,
            incarnation: Arc::new(()),
            binding_sha256,
        })
    }
}

fn part(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

fn route_digest(profile: &ProfileDraft, scope: ProfileVersion) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"pixh-protocol-profile-plan-v1\0");
    part(&mut h, profile.protocol.id().as_bytes());
    part(&mut h, profile.credential_policy.id().as_bytes());
    part(&mut h, anthropic::VERSION_HEADER.as_bytes());
    part(&mut h, anthropic::API_VERSION.as_bytes());
    part(&mut h, anthropic::KEY_HEADER.as_bytes());
    part(&mut h, profile.endpoint.canonical_url().as_str().as_bytes());
    part(&mut h, profile.model.as_str().as_bytes());
    h.update(scope.id().get().to_be_bytes());
    h.update(scope.revision().to_be_bytes());
    h.finalize().into()
}

fn consent_digest(
    binding: [u8; 32],
    context: [u8; 32],
    request: [u8; 32],
    message_count: usize,
    content_bytes: usize,
    max_tokens: u32,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"pixh-protocol-dispatch-plan-v1\0");
    h.update(binding);
    h.update(context);
    h.update(request);
    h.update((message_count as u64).to_be_bytes());
    h.update((content_bytes as u64).to_be_bytes());
    h.update(max_tokens.to_be_bytes());
    h.finalize().into()
}

/// Fixed generation, process-local incarnation, move-only. No credential
/// field, no old registry activation conversion, no mutation or fallback.
pub struct ProfileBinding {
    profile: ProfileDraft,
    scope: ProfileVersion,
    incarnation: Arc<()>,
    binding_sha256: [u8; 32],
}
/// Non-secret current metadata supplied by the trusted owner from a fresh,
/// verified durable generation. Never accept this projection from renderer
/// input or pretend it proves a credential is present.
pub struct CurrentRoute<'a> {
    pub scope: ProfileVersion,
    pub protocol: Protocol,
    pub credential_policy: CredentialPolicy,
    pub destination: &'a str,
    pub model: &'a ModelId,
}

impl ProfileBinding {
    pub fn review(&self) -> ProfileReview<'_> {
        self.profile.review()
    }
    pub fn scope(&self) -> ProfileVersion {
        self.scope
    }
    pub fn binding_sha256(&self) -> [u8; 32] {
        self.binding_sha256
    }

    fn verify_current_route(&self, current: &CurrentRoute<'_>) -> Result<(), Error> {
        if current.scope != self.scope {
            return Err(Error::StaleScope);
        }
        if current.protocol != self.profile.protocol
            || current.credential_policy != self.profile.credential_policy
            || current.destination != self.profile.endpoint.canonical_url().as_str()
            || current.model != &self.profile.model
        {
            return Err(Error::WrongBinding);
        }
        Ok(())
    }

    /// The native owner supplies text from an independently verified durable
    /// context and the explicit requested protocol and model. Never accept a
    /// prebuilt arbitrary JSON request from a renderer.
    pub fn dispatch_challenge(
        &self,
        current: &CurrentRoute<'_>,
        context_sha256: [u8; 32],
        requested_protocol: Protocol,
        requested_model: &ModelId,
        turns: &[Message<'_>],
        max_tokens: u32,
    ) -> Result<DispatchChallenge, Error> {
        self.verify_current_route(current)?;
        if requested_protocol != self.profile.protocol {
            return Err(Error::ProtocolMismatch);
        }
        if requested_model != &self.profile.model {
            return Err(Error::InvalidModel);
        }
        let body = anthropic::request_body(requested_model, turns, max_tokens)
            .map_err(|_| Error::InvalidRequest)?;
        if turns.iter().any(|turn| turn.text.contains('\0')) {
            return Err(Error::InvalidRequest);
        }
        // Exactly the common transport serialization, without sending.
        let bytes = request_bytes(&body).map_err(|_| Error::InvalidRequest)?;
        let request_sha256 = Sha256::digest(&bytes).into();
        let content_bytes = turns
            .iter()
            .try_fold(0usize, |total, turn| total.checked_add(turn.text.len()))
            .ok_or(Error::InvalidRequest)?;
        let consent_sha256 = consent_digest(
            self.binding_sha256,
            context_sha256,
            request_sha256,
            turns.len(),
            content_bytes,
            max_tokens,
        );
        Ok(DispatchChallenge {
            prepared: PreparedProtocolRequest {
                incarnation: Arc::clone(&self.incarnation),
                #[cfg(any(test, feature = "persisted-activation"))]
                preparation: Arc::new(()),
                scope: self.scope,
                model: requested_model.clone(),
                protocol: self.profile.protocol,
                credential_policy: self.profile.credential_policy,
                binding_sha256: self.binding_sha256,
                context_sha256,
                request_sha256,
                consent_sha256,
                bytes,
            },
            created_at: Instant::now(),
            #[cfg(any(test, feature = "persisted-activation"))]
            expectation_issued: false,
            message_count: turns.len(),
            content_bytes,
            max_tokens,
        })
    }

    fn verify_challenge(
        &self,
        challenge: &DispatchChallenge,
        current: &CurrentRoute<'_>,
        current_context_sha256: [u8; 32],
        now: Instant,
    ) -> Result<(), Error> {
        let plan = &challenge.prepared;
        if !Arc::ptr_eq(&self.incarnation, &plan.incarnation) {
            return Err(Error::WrongBinding);
        }
        self.verify_current_route(current)?;
        if plan.scope != self.scope {
            return Err(Error::StaleScope);
        }
        if plan.protocol != self.profile.protocol
            || plan.credential_policy != self.profile.credential_policy
            || plan.model != self.profile.model
            || plan.binding_sha256 != self.binding_sha256
        {
            return Err(Error::WrongBinding);
        }
        if plan.context_sha256 != current_context_sha256 {
            return Err(Error::StaleContext);
        }
        if now
            .checked_duration_since(challenge.created_at)
            .is_none_or(|age| age >= CONSENT_MAX_AGE)
        {
            return Err(Error::Expired);
        }
        if <[u8; 32]>::from(Sha256::digest(&plan.bytes)) != plan.request_sha256
            || consent_digest(
                self.binding_sha256,
                current_context_sha256,
                plan.request_sha256,
                challenge.message_count,
                challenge.content_bytes,
                challenge.max_tokens,
            ) != plan.consent_sha256
        {
            return Err(Error::RequestBindingMismatch);
        }
        Ok(())
    }

    /// Native-only borrowed review; the exact opaque challenge remains
    /// private through the actual consent dialog. Recheck actor/context before
    /// showing it and again after any user decision.
    pub fn dispatch_review<'a>(
        &'a self,
        challenge: &'a DispatchChallenge,
        current: &CurrentRoute<'_>,
        current_context_sha256: [u8; 32],
    ) -> Result<DispatchReview<'a>, Error> {
        self.verify_challenge(challenge, current, current_context_sha256, Instant::now())?;
        Ok(DispatchReview {
            profile: self.review(),
            challenge,
        })
    }

    /// Consume only after affirmative native approval of the exact review.
    /// Returns a planning receipt, not a dispatch token or credential lease.
    /// Actual production integration must independently prove durable model
    /// admission/worker identity and fresh protocol-scoped credential custody.
    pub fn confirm_dispatch_by_host(
        &self,
        challenge: DispatchChallenge,
        current: &CurrentRoute<'_>,
        current_context_sha256: [u8; 32],
    ) -> Result<PreparedProtocolRequest, Error> {
        self.verify_challenge(&challenge, current, current_context_sha256, Instant::now())?;
        Ok(challenge.prepared)
    }
}

pub struct DispatchChallenge {
    prepared: PreparedProtocolRequest,
    created_at: Instant,
    #[cfg(any(test, feature = "persisted-activation"))]
    expectation_issued: bool,
    message_count: usize,
    content_bytes: usize,
    max_tokens: u32,
}

pub struct DispatchReview<'a> {
    profile: ProfileReview<'a>,
    challenge: &'a DispatchChallenge,
}
impl DispatchReview<'_> {
    pub fn profile(&self) -> &ProfileReview<'_> {
        &self.profile
    }
    pub fn scope(&self) -> ProfileVersion {
        self.challenge.prepared.scope
    }
    pub fn context_sha256(&self) -> [u8; 32] {
        self.challenge.prepared.context_sha256
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.challenge.prepared.request_sha256
    }
    pub fn consent_sha256(&self) -> [u8; 32] {
        self.challenge.prepared.consent_sha256
    }
    pub fn message_count(&self) -> usize {
        self.challenge.message_count
    }
    pub fn content_bytes(&self) -> usize {
        self.challenge.content_bytes
    }
    pub fn max_tokens(&self) -> u32 {
        self.challenge.max_tokens
    }
}

/// No Clone, Debug, Serialize, credential, public body getter, public
/// constructor or conversion to the existing OpenAI PreparedExecution.
/// This receipt alone cannot dispatch; the separately bound owner consumes
/// the still-private, freshly reviewed challenge at its dispatch boundary.
pub struct PreparedProtocolRequest {
    incarnation: Arc<()>,
    #[cfg(any(test, feature = "persisted-activation"))]
    preparation: Arc<()>,
    scope: ProfileVersion,
    model: ModelId,
    protocol: Protocol,
    credential_policy: CredentialPolicy,
    binding_sha256: [u8; 32],
    context_sha256: [u8; 32],
    request_sha256: [u8; 32],
    consent_sha256: [u8; 32],
    bytes: Vec<u8>,
}
impl PreparedProtocolRequest {
    pub fn scope(&self) -> ProfileVersion {
        self.scope
    }
    pub fn protocol(&self) -> Protocol {
        self.protocol
    }
    pub fn model(&self) -> &ModelId {
        &self.model
    }
    pub fn credential_policy(&self) -> CredentialPolicy {
        self.credential_policy
    }
    pub fn binding_sha256(&self) -> [u8; 32] {
        self.binding_sha256
    }
    pub fn context_sha256(&self) -> [u8; 32] {
        self.context_sha256
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
    pub fn consent_sha256(&self) -> [u8; 32] {
        self.consent_sha256
    }
}

// Native owner is explicitly feature-gated just like persisted provider
// activation. The pure protocol planning API remains independently usable.
#[cfg(any(test, feature = "persisted-activation"))]
mod owner;
#[cfg(any(test, feature = "persisted-activation"))]
pub use owner::{
    AnthropicBoundOwner, AnthropicCompletionEvidence, AnthropicCompletionExpectation,
    AnthropicExecutionError, AnthropicExecutionOutcome, AnthropicTerminalEvidence,
    FreshAnthropicCredential,
};

#[cfg(test)]
mod tests {
    use super::super::ProfileId;
    use super::*;
    use crate::anthropic::Role;

    const URL: &str = "https://example.test/gateway/v1/messages";
    const CONTEXT: [u8; 32] = [11; 32];
    fn scope(revision: u64) -> ProfileVersion {
        ProfileVersion::new(ProfileId::from_raw(7).unwrap(), revision).unwrap()
    }
    fn model() -> ModelId {
        ModelId::new("fixture-model").unwrap()
    }
    fn binding(url: &str) -> ProfileBinding {
        ProfileDraft::https(
            Protocol::AnthropicMessages,
            url,
            "fixture-model",
            CredentialPolicy::FreshAnthropicApiKey,
        )
        .unwrap()
        .bind_after_native_approval(scope(1))
        .unwrap()
    }
    fn current(b: &ProfileBinding, revision: u64) -> CurrentRoute<'_> {
        CurrentRoute {
            scope: scope(revision),
            protocol: b.profile.protocol,
            credential_policy: b.profile.credential_policy,
            destination: b.profile.endpoint.canonical_url().as_str(),
            model: &b.profile.model,
        }
    }
    fn challenge(b: &ProfileBinding) -> DispatchChallenge {
        b.dispatch_challenge(
            &current(b, 1),
            CONTEXT,
            Protocol::AnthropicMessages,
            &model(),
            &[Message {
                role: Role::User,
                text: "你好",
            }],
            128,
        )
        .unwrap()
    }

    #[test]
    fn exact_selection_no_fallback_or_credential_inheritance() {
        assert_eq!(
            Protocol::exact_id("anthropic-messages"),
            Ok(Protocol::AnthropicMessages)
        );
        assert_eq!(
            Protocol::exact_id("openai-responses"),
            Err(Error::UnsupportedProtocol)
        );
        assert_eq!(
            Protocol::exact_id("Anthropic-Messages"),
            Err(Error::UnsupportedProtocol)
        );
        assert!(matches!(
            ProfileDraft::https(
                Protocol::OpenAiChatCompletions,
                URL,
                "fixture-model",
                CredentialPolicy::OpenAiBearer
            ),
            Err(Error::UnsupportedProtocol)
        ));
        for policy in [CredentialPolicy::OpenAiBearer, CredentialPolicy::Anonymous] {
            assert!(matches!(
                ProfileDraft::https(Protocol::AnthropicMessages, URL, "fixture-model", policy),
                Err(Error::CredentialPolicyMismatch)
            ));
        }
        let b = binding(URL);
        assert_eq!(
            b.review().credential_policy(),
            CredentialPolicy::FreshAnthropicApiKey
        );
        assert_eq!(b.review().key_header_name(), "x-api-key");
        assert_eq!(b.review().api_version(), "2023-06-01");
    }

    #[test]
    fn exact_https_messages_destination_no_route_rewrite() {
        for url in [
            "https://example.test/v1/chat/completions",
            "https://example.test/v1/",
            "https://example.test/v1/messages/",
            "https://EXAMPLE.test/v1/messages",
            "https://example.test/v1/messages?key=not-a-real-key",
            "http://127.0.0.1/v1/messages",
        ] {
            assert!(matches!(
                ProfileDraft::https(
                    Protocol::AnthropicMessages,
                    url,
                    "fixture-model",
                    CredentialPolicy::FreshAnthropicApiKey
                ),
                Err(Error::InvalidDestination)
            ));
        }
        assert_eq!(binding(URL).review().destination(), URL);
        assert_ne!(
            binding(URL).binding_sha256(),
            binding("https://example.test/another/v1/messages").binding_sha256()
        );
    }

    #[test]
    fn exact_body_hash_and_review_scope_matches_plan() {
        let b = binding(URL);
        let c = challenge(&b);
        let r = b.dispatch_review(&c, &current(&b, 1), CONTEXT).unwrap();
        assert_eq!(r.profile().destination(), URL);
        assert_eq!(r.profile().model(), &model());
        assert_eq!(r.profile().protocol(), Protocol::AnthropicMessages);
        assert_eq!(
            (r.message_count(), r.content_bytes(), r.max_tokens()),
            (1, 6, 128)
        );
        let request_hash = r.request_sha256();
        let consent_hash = r.consent_sha256();
        let plan = b
            .confirm_dispatch_by_host(c, &current(&b, 1), CONTEXT)
            .unwrap();
        let expected = anthropic::request_body(
            &model(),
            &[Message {
                role: Role::User,
                text: "你好",
            }],
            128,
        )
        .unwrap();
        assert_eq!(plan.bytes, request_bytes(&expected).unwrap());
        assert_eq!(plan.request_sha256(), request_hash);
        assert_eq!(plan.consent_sha256(), consent_hash);
        assert_eq!(plan.context_sha256(), CONTEXT);
        assert_eq!(plan.scope(), scope(1));
        assert_eq!(plan.protocol(), Protocol::AnthropicMessages);
    }

    #[test]
    fn mismatch_protocol_model_scope_context_or_request_refused() {
        let b = binding(URL);
        let turns = [Message {
            role: Role::User,
            text: "fixture",
        }];
        assert!(matches!(
            b.dispatch_challenge(
                &current(&b, 1),
                CONTEXT,
                Protocol::OpenAiChatCompletions,
                &model(),
                &turns,
                128
            ),
            Err(Error::ProtocolMismatch)
        ));
        assert!(matches!(
            b.dispatch_challenge(
                &current(&b, 1),
                CONTEXT,
                Protocol::AnthropicMessages,
                &ModelId::new("other").unwrap(),
                &turns,
                128
            ),
            Err(Error::InvalidModel)
        ));
        assert!(matches!(
            b.dispatch_challenge(
                &current(&b, 2),
                CONTEXT,
                Protocol::AnthropicMessages,
                &model(),
                &turns,
                128
            ),
            Err(Error::StaleScope)
        ));
        let c = challenge(&b);
        assert!(matches!(
            b.confirm_dispatch_by_host(c, &current(&b, 1), [12; 32]),
            Err(Error::StaleContext)
        ));
        assert!(matches!(
            b.confirm_dispatch_by_host(challenge(&b), &current(&b, 2), CONTEXT),
            Err(Error::StaleScope)
        ));
        let bad = [Message {
            role: Role::User,
            text: "bad\0text",
        }];
        assert!(matches!(
            b.dispatch_challenge(
                &current(&b, 1),
                CONTEXT,
                Protocol::AnthropicMessages,
                &model(),
                &bad,
                128
            ),
            Err(Error::InvalidRequest)
        ));
        let mut summary = challenge(&b);
        summary.message_count += 1;
        assert!(matches!(
            b.confirm_dispatch_by_host(summary, &current(&b, 1), CONTEXT),
            Err(Error::RequestBindingMismatch)
        ));
        let mut c = challenge(&b);
        c.prepared.bytes.push(b' ');
        assert!(matches!(
            b.confirm_dispatch_by_host(c, &current(&b, 1), CONTEXT),
            Err(Error::RequestBindingMismatch)
        ));
    }

    #[test]
    fn same_scope_changed_live_metadata_is_refused_before_and_after_review() {
        let b = binding(URL);
        let mut changed = current(&b, 1);
        changed.destination = "https://example.test/changed/v1/messages";
        let c = challenge(&b);
        assert!(matches!(
            b.dispatch_review(&c, &changed, CONTEXT),
            Err(Error::WrongBinding)
        ));
        assert!(matches!(
            b.confirm_dispatch_by_host(c, &changed, CONTEXT),
            Err(Error::WrongBinding)
        ));
        let mut changed = current(&b, 1);
        changed.credential_policy = CredentialPolicy::OpenAiBearer;
        assert!(matches!(
            b.confirm_dispatch_by_host(challenge(&b), &changed, CONTEXT),
            Err(Error::WrongBinding)
        ));
    }

    #[test]
    fn replacement_same_route_or_different_route_cannot_reuse_consent() {
        let old = binding(URL);
        let replacement = binding(URL);
        assert_eq!(old.binding_sha256(), replacement.binding_sha256());
        assert!(matches!(
            replacement.confirm_dispatch_by_host(
                challenge(&old),
                &current(&replacement, 1),
                CONTEXT
            ),
            Err(Error::WrongBinding)
        ));
        let different = binding("https://example.test/other/v1/messages");
        assert!(matches!(
            different.confirm_dispatch_by_host(challenge(&old), &current(&different, 1), CONTEXT),
            Err(Error::WrongBinding)
        ));
    }

    #[test]
    fn expiry_and_changed_content_are_distinct() {
        let b = binding(URL);
        let c = challenge(&b);
        let expired = c.created_at + CONSENT_MAX_AGE;
        assert_eq!(
            b.verify_challenge(&c, &current(&b, 1), CONTEXT, expired),
            Err(Error::Expired)
        );
        let other = b
            .dispatch_challenge(
                &current(&b, 1),
                CONTEXT,
                Protocol::AnthropicMessages,
                &model(),
                &[Message {
                    role: Role::User,
                    text: "another text",
                }],
                128,
            )
            .unwrap();
        assert_ne!(c.prepared.request_sha256, other.prepared.request_sha256);
        assert_ne!(c.prepared.consent_sha256, other.prepared.consent_sha256);
    }
}

#[cfg(test)]
mod fixture;
