//! Explicit native-only Anthropic provider owner over the existing immutable
//! protocol binding and AnthropicProfile (the sole credential custodian).
//! No durable writer, default activation, renderer key, protocol fallback,
//! unapproved raw request, or ordinary HTTP credential path.
use super::*;
use crate::{
    anthropic::{Event, Usage},
    profile::{AnthropicProfile, CredentialError, CredentialStatus, ProfileError},
    transport::{Cancellation, Delivery, Failure, FailureKind, Transport},
};
use zeroize::Zeroizing;

/// Fresh native-only credential input for Anthropic; no copy, Debug, raw
/// getter or conversion from a stored OpenAI Bearer. The serialized HTTP
/// header is sensitive and remains the transport's own unavoidable copy.
pub struct FreshAnthropicCredential(Zeroizing<String>);
impl FreshAnthropicCredential {
    pub fn from_native_input(value: String) -> Self {
        Self(Zeroizing::new(value))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnthropicExecutionError {
    Plan(Error),
    Profile(ProfileError),
    Reply(Failure),
}
impl AnthropicExecutionError {
    pub fn delivery(self) -> Delivery {
        match self {
            Self::Profile(ProfileError::Transport(failure)) | Self::Reply(failure) => {
                failure.delivery
            }
            _ => Delivery::NotAttempted,
        }
    }
}
impl std::fmt::Display for AnthropicExecutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for AnthropicExecutionError {}
impl From<Error> for AnthropicExecutionError {
    fn from(error: Error) -> Self {
        Self::Plan(error)
    }
}
impl From<ProfileError> for AnthropicExecutionError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}

/// Result evidence only after actual terminal end_turn, clean HTTP EOF,
/// bounded nonblank text and final cancellation check. Raw usage fields
/// are provider observations, not a total bill or synthesized token counts.
pub struct AnthropicCompletionEvidence {
    pub(super) profile: ProfileVersion,
    pub(super) protocol: Protocol,
    pub(super) model: ModelId,
    pub(super) context_sha256: [u8; 32],
    pub(super) request_sha256: [u8; 32],
    pub(super) consent_sha256: [u8; 32],
    pub(super) usage: Usage,
    pub(super) text: String,
    incarnation: Arc<()>,
}
impl AnthropicCompletionEvidence {
    pub fn belongs_to(&self, owner: &AnthropicBoundOwner) -> bool {
        Arc::ptr_eq(&self.incarnation, &owner.binding.incarnation)
    }
    pub fn profile_version(&self) -> ProfileVersion {
        self.profile
    }
    pub fn protocol(&self) -> Protocol {
        self.protocol
    }
    pub fn model(&self) -> &ModelId {
        &self.model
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
    pub fn usage(&self) -> Usage {
        self.usage
    }
    pub fn body(&self) -> &str {
        &self.text
    }
    /// Consume only after the actual owner verifies durable run/fence and
    /// exact protocol/profile/request/context/consent binding.
    pub fn into_body(self) -> String {
        self.text
    }
}

/// Immutable native-owned provider generation. No public key getter,
/// mutable endpoint/model, raw body execute or authority to activate a
/// currently-disabled durable protocol row.
pub struct AnthropicBoundOwner {
    pub(super) binding: ProfileBinding,
    profile: AnthropicProfile,
}
impl AnthropicBoundOwner {
    /// Trusted native caller only, after actual explicit HTTPS protocol
    /// setup approval AND an independently enabled durable protocol-aware
    /// generation. The current store candidate still refuses Enabled
    /// Anthropic rows; this API alone does not change that or mint a worker.
    pub fn activate_https_after_native_approval(
        binding: ProfileBinding,
        current: &CurrentRoute<'_>,
        credential: FreshAnthropicCredential,
    ) -> Result<Self, AnthropicExecutionError> {
        binding.verify_current_route(current)?;
        if binding.profile.endpoint.canonical_url().scheme() != "https" {
            return Err(Error::InvalidDestination.into());
        }
        Self::from_binding(binding, credential)
    }

    // Only HTTPS activation above and cfg(test) fixed fixture construction
    // use this private constructor. It never accepts an OpenAI credential.
    fn from_binding(
        binding: ProfileBinding,
        mut credential: FreshAnthropicCredential,
    ) -> Result<Self, AnthropicExecutionError> {
        let mut profile = binding.profile.empty_anthropic_profile()?;
        profile
            .set_api_key(std::mem::take(&mut *credential.0))
            .map_err(ProfileError::Credential)?;
        Ok(Self { binding, profile })
    }

    pub fn credential_status(&self) -> CredentialStatus {
        self.profile.credential_status()
    }

    pub fn dispatch_challenge(
        &self,
        current: &CurrentRoute<'_>,
        context_sha256: [u8; 32],
        requested_model: &ModelId,
        turns: &[Message<'_>],
        max_tokens: u32,
    ) -> Result<DispatchChallenge, AnthropicExecutionError> {
        if self.credential_status() != CredentialStatus::Ready {
            return Err(ProfileError::Credential(CredentialError::MissingBearer).into());
        }
        self.binding
            .dispatch_challenge(
                current,
                context_sha256,
                Protocol::AnthropicMessages,
                requested_model,
                turns,
                max_tokens,
            )
            .map_err(Into::into)
    }

    pub fn dispatch_review<'a>(
        &'a self,
        challenge: &'a DispatchChallenge,
        current: &CurrentRoute<'_>,
        current_context_sha256: [u8; 32],
    ) -> Result<DispatchReview<'a>, AnthropicExecutionError> {
        self.binding
            .dispatch_review(challenge, current, current_context_sha256)
            .map_err(Into::into)
    }

    /// This is the final trusted native dispatch boundary: actual affirmative
    /// review plus durable admission must already be verified by the host.
    /// Recheck exact generation/context/request and challenge age immediately
    /// here, consume once, and publish only after terminal+EOF. No provisional
    /// text callback leaks an eventual refusal or truncation.
    pub async fn execute_after_native_approval(
        &self,
        challenge: DispatchChallenge,
        current: &CurrentRoute<'_>,
        current_context_sha256: [u8; 32],
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<AnthropicCompletionEvidence, AnthropicExecutionError> {
        let plan =
            self.binding
                .confirm_dispatch_by_host(challenge, current, current_context_sha256)?;
        let mut text = String::new();
        let usage = self
            .profile
            .stream_messages(transport, plan.bytes, cancellation, |event| {
                if let Event::Text(delta) = event {
                    text.push_str(&delta);
                }
            })
            .await?;
        // Parser already bounds text and refuses non-success finish; defend
        // this receipt boundary independently without guessing any content.
        if text.trim().is_empty()
            || text.contains('\0')
            || text.len() > crate::registry::execution::MAX_ASSISTANT_BODY_BYTES
        {
            return Err(AnthropicExecutionError::Reply(Failure::after(
                FailureKind::AnthropicDecode(anthropic::Error::Incomplete),
            )));
        }
        if cancellation.is_cancelled() {
            return Err(AnthropicExecutionError::Reply(Failure::after(
                FailureKind::Cancelled,
            )));
        }
        Ok(AnthropicCompletionEvidence {
            profile: plan.scope,
            protocol: plan.protocol,
            model: plan.model,
            context_sha256: plan.context_sha256,
            request_sha256: plan.request_sha256,
            consent_sha256: plan.consent_sha256,
            usage,
            text,
            incarnation: plan.incarnation,
        })
    }

    #[cfg(test)]
    pub(super) fn after_fixed_fixture_setup(
        binding: ProfileBinding,
    ) -> Result<Self, AnthropicExecutionError> {
        Endpoint::loopback_http(binding.profile.endpoint.canonical_url().as_str())
            .map_err(ProfileError::Transport)?;
        Self::from_binding(
            binding,
            FreshAnthropicCredential::from_native_input(
                crate::transport::ANTHROPIC_FIXTURE_KEY.to_owned(),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{anthropic::Role, registry::ProfileId, transport::Timeouts};
    use std::{io, net::TcpListener};

    #[tokio::test]
    async fn https_native_owner_requires_fresh_generation_and_cancellation_is_not_attempted() {
        let url = "https://api.example.invalid/v1/messages";
        let model = ModelId::new("fixture-model").unwrap();
        let scope = ProfileVersion::new(ProfileId::from_raw(9).unwrap(), 2).unwrap();
        let current = CurrentRoute {
            scope,
            protocol: Protocol::AnthropicMessages,
            credential_policy: CredentialPolicy::FreshAnthropicApiKey,
            destination: url,
            model: &model,
        };
        let draft = || {
            ProfileDraft::https(
                Protocol::AnthropicMessages,
                url,
                model.as_str(),
                CredentialPolicy::FreshAnthropicApiKey,
            )
            .unwrap()
            .bind_after_native_approval(scope)
            .unwrap()
        };
        assert!(matches!(
            AnthropicBoundOwner::activate_https_after_native_approval(
                draft(),
                &current,
                FreshAnthropicCredential::from_native_input("bad\nkey".into())
            ),
            Err(AnthropicExecutionError::Profile(ProfileError::Credential(
                CredentialError::InvalidBearer
            )))
        ));
        let stale = CurrentRoute {
            scope: ProfileVersion::new(scope.id(), 3).unwrap(),
            ..current
        };
        assert!(matches!(
            AnthropicBoundOwner::activate_https_after_native_approval(
                draft(),
                &stale,
                FreshAnthropicCredential::from_native_input("test-key".into())
            ),
            Err(AnthropicExecutionError::Plan(Error::StaleScope))
        ));
        let current = CurrentRoute {
            scope,
            protocol: Protocol::AnthropicMessages,
            credential_policy: CredentialPolicy::FreshAnthropicApiKey,
            destination: url,
            model: &model,
        };
        let owner = AnthropicBoundOwner::activate_https_after_native_approval(
            draft(),
            &current,
            FreshAnthropicCredential::from_native_input("fresh-test-key".into()),
        )
        .unwrap();
        let challenge = owner
            .dispatch_challenge(
                &current,
                [3; 32],
                &model,
                &[Message {
                    role: Role::User,
                    text: "text fixture",
                }],
                32,
            )
            .unwrap();
        let review = owner
            .dispatch_review(&challenge, &current, [3; 32])
            .unwrap();
        assert_eq!(review.profile().destination(), url);
        assert_eq!(review.profile().key_header_name(), "x-api-key");
        let cancellation = Cancellation::new();
        cancellation.cancel();
        let error = owner
            .execute_after_native_approval(
                challenge,
                &current,
                [3; 32],
                &Transport::new(Timeouts::default()).unwrap(),
                &cancellation,
            )
            .await
            .err()
            .unwrap();
        assert_eq!(error.delivery(), Delivery::NotAttempted);
        assert_eq!(
            error,
            AnthropicExecutionError::Profile(ProfileError::Transport(Failure::before(
                FailureKind::Cancelled
            )))
        );
    }

    #[tokio::test]
    async fn raw_tool_body_is_refused_before_any_actual_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::loopback_http(&format!(
            "http://{}/v1/messages",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let body=serde_json::to_vec(&serde_json::json!({"model":"fixture-model","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"fixture"}],"tools":[]})).unwrap();
        let failure = Transport::new(Timeouts::default())
            .unwrap()
            .stream_anthropic_messages(
                &endpoint,
                crate::transport::ANTHROPIC_FIXTURE_KEY,
                body,
                &Cancellation::new(),
                |_| panic!("no wire"),
            )
            .await
            .unwrap_err();
        assert_eq!(failure, Failure::before(FailureKind::InvalidRequest));
        assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    }
}
