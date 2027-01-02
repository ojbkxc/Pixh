//! Bind an admitted endpoint and its in-memory credential together.
//! No persistence/keychain integration, UI command or automatic source
//! discovery. Changing an endpoint means constructing a new empty profile.
pub use crate::custody::{AuthenticationMode, CredentialError, CredentialStatus};
use crate::{
    Event,
    custody::Credentials,
    transport::{
        Cancellation, Delivery, Endpoint, Failure, FailureKind, PreparedRequestBody, Transport,
    },
};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileError {
    Credential(CredentialError),
    Transport(Failure),
}
impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Credential(e) => write!(f, "Credential: {e}"),
            Self::Transport(e) => write!(f, "Transport: {e}"),
        }
    }
}
impl std::error::Error for ProfileError {}

/// Memory-only profile. Endpoint and authentication mode never change:
/// rotating a key requires exclusive access. The native registry may
/// authorize one explicit same-origin GET to a separately displayed exact
/// probe URL; the key stays in the borrowed profile, never copied between
/// profiles or exposed to the renderer. No Clone, Debug, Display or serialization of
/// this object. The caller may expose only CredentialStatus to user interfaces.
pub struct ProviderProfile {
    endpoint: Endpoint,
    credentials: Credentials,
}

impl ProviderProfile {
    pub fn new(endpoint: Endpoint, mode: AuthenticationMode) -> Self {
        Self {
            endpoint,
            credentials: Credentials::new(mode),
        }
    }
    pub fn https(url: &str, mode: AuthenticationMode) -> Result<Self, ProfileError> {
        Ok(Self::new(
            Endpoint::https(url).map_err(ProfileError::Transport)?,
            mode,
        ))
    }
    pub fn loopback_http(url: &str, mode: AuthenticationMode) -> Result<Self, ProfileError> {
        Ok(Self::new(
            Endpoint::loopback_http(url).map_err(ProfileError::Transport)?,
            mode,
        ))
    }
    // Internal native consent review uses the same immutable admitted endpoint.
    pub(crate) fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }
    #[cfg(all(feature = "project-tool-response", feature = "persisted-activation"))]
    pub(crate) fn authentication_mode(&self) -> AuthenticationMode {
        self.credentials.authentication_mode()
    }
    pub fn credential_status(&self) -> CredentialStatus {
        self.credentials.status()
    }
    pub fn set_bearer(&mut self, key: String) -> Result<(), CredentialError> {
        self.credentials.set(key)
    }
    pub fn clear_bearer(&mut self) {
        self.credentials.clear();
    }

    /// Does not expose an owned secret or send a request to another endpoint.
    /// Cancel and await the current request before rotating/clearing a key:
    /// this borrow remains active for the admitted stream's lifetime.
    pub async fn stream(
        &self,
        transport: &Transport,
        request: &Value,
        cancellation: &Cancellation,
        emit: impl FnMut(Event),
    ) -> Result<(), ProfileError> {
        let key = self.request_key(cancellation)?;
        transport
            .stream(&self.endpoint, key, request, cancellation, emit)
            .await
            .map_err(ProfileError::Transport)
    }

    pub(crate) async fn stream_prepared(
        &self,
        transport: &Transport,
        request: PreparedRequestBody,
        cancellation: &Cancellation,
        emit: impl FnMut(Event),
    ) -> Result<(), ProfileError> {
        let key = self.request_key(cancellation)?;
        transport
            .stream_prepared(&self.endpoint, key, request, cancellation, emit)
            .await
            .map_err(ProfileError::Transport)
    }

    #[cfg(feature = "project-product-wire-preparation")]
    #[allow(dead_code)] // called only within the sealed product proof boundary
    pub(crate) async fn stream_product_project_tool(
        &self,
        transport: &Transport,
        policy: crate::registry::ProfileSetupTransport,
        body: PreparedRequestBody,
        expected_sha256: [u8; 32],
        cancellation: &Cancellation,
    ) -> Result<crate::project_tool::ParsedCall, ProfileError> {
        let key = self.request_key(cancellation)?;
        transport
            .stream_product_project_tool(
                &self.endpoint,
                key,
                policy,
                body,
                expected_sha256,
                cancellation,
            )
            .await
            .map_err(ProfileError::Transport)
    }

    // The registry is the only caller and must consume an exact native
    // challenge before this method. Recheck same origin and HTTP anonymous
    // policy at the credential boundary too; never copy raw key out.
    pub(crate) async fn approved_models_probe(
        &self,
        transport: &Transport,
        endpoint: &Endpoint,
        operation: crate::models::ModelsProbeOperation,
        cancellation: &Cancellation,
    ) -> Result<crate::models::ModelsProbeOutcome, ProfileError> {
        use crate::models::{self, ModelsProbeAuth, ModelsProbeOperation, ModelsProbeOutcome};
        if !models::same_origin(&self.endpoint, endpoint) {
            return Err(ProfileError::Transport(Failure::before(
                FailureKind::InvalidEndpoint,
            )));
        }
        let key = self.request_key(cancellation)?;
        if endpoint.canonical_url().scheme() == "http" && key.is_some() {
            return Err(ProfileError::Transport(Failure::before(
                FailureKind::InvalidCredential,
            )));
        }
        let auth = key.map_or(ModelsProbeAuth::Anonymous, ModelsProbeAuth::Bearer);
        match operation {
            ModelsProbeOperation::ListModels => {
                models::fetch_models_bound(transport, endpoint, auth, cancellation)
                    .await
                    .map(ModelsProbeOutcome::Models)
                    .map_err(ProfileError::Transport)
            }
            ModelsProbeOperation::Reachability => {
                models::probe_endpoint_bound(transport, endpoint, auth, cancellation)
                    .await
                    .map(ModelsProbeOutcome::Reachability)
                    .map_err(ProfileError::Transport)
            }
        }
    }

    fn request_key(&self, cancellation: &Cancellation) -> Result<Option<&str>, ProfileError> {
        if cancellation.is_cancelled() {
            return Err(ProfileError::Transport(Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::NotAttempted,
            }));
        }
        self.credentials
            .for_request()
            .map_err(ProfileError::Credential)
    }
}

/// Memory-only Anthropic Messages profile bound strictly to one admitted
/// `/messages` endpoint and its isolated `x-api-key` credential.
/// No Clone, Debug, Display or Serialize exists for this object; the stored key
/// is scrubbed via `Zeroizing<String>` on replacement, clear or drop and is
/// never reusable across endpoints or shared with Bearer profiles.
pub struct AnthropicProfile {
    endpoint: Endpoint,
    credentials: Credentials,
}

impl AnthropicProfile {
    pub fn new(endpoint: Endpoint) -> Result<Self, ProfileError> {
        if !endpoint.canonical_url().path().ends_with("/messages") {
            return Err(ProfileError::Transport(Failure::before(
                FailureKind::InvalidEndpoint,
            )));
        }
        Ok(Self {
            endpoint,
            credentials: Credentials::new(AuthenticationMode::BearerRequired),
        })
    }

    pub fn https(url: &str) -> Result<Self, ProfileError> {
        let endpoint = Endpoint::https(url).map_err(ProfileError::Transport)?;
        Self::new(endpoint)
    }

    pub fn loopback_http(url: &str) -> Result<Self, ProfileError> {
        let endpoint = Endpoint::loopback_http(url).map_err(ProfileError::Transport)?;
        Self::new(endpoint)
    }

    pub fn credential_status(&self) -> CredentialStatus {
        self.credentials.status()
    }

    pub fn set_api_key(&mut self, key: String) -> Result<(), CredentialError> {
        self.credentials.set(key)
    }

    pub fn clear_api_key(&mut self) {
        self.credentials.clear();
    }

    #[cfg(any(test, feature = "persisted-activation"))]
    /// Private exact plaintext-echo check for the trusted protocol owner.
    /// The current key is only borrowed; never cloned, returned or logged.
    /// A missing required credential is not evidence the reply is safe.
    pub(crate) fn reply_contains_api_key(&self, text: &str) -> Result<bool, CredentialError> {
        let key = self
            .credentials
            .for_request()?
            .ok_or(CredentialError::MissingBearer)?;
        Ok(text.contains(key))
    }

    pub async fn stream_messages(
        &self,
        transport: &Transport,
        prepared_bytes: Vec<u8>,
        cancellation: &Cancellation,
        emit: impl FnMut(crate::anthropic::Event),
    ) -> Result<crate::anthropic::Usage, ProfileError> {
        if cancellation.is_cancelled() {
            return Err(ProfileError::Transport(Failure::before(
                FailureKind::Cancelled,
            )));
        }
        let key = self
            .credentials
            .for_request()
            .map_err(ProfileError::Credential)?
            .ok_or(ProfileError::Credential(CredentialError::MissingBearer))?;
        transport
            .stream_anthropic_messages(&self.endpoint, key, prepared_bytes, cancellation, emit)
            .await
            .map_err(ProfileError::Transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_exact_reply_key_check_is_private_and_refuses_missing_key() {
        let mut profile =
            AnthropicProfile::new(Endpoint::https("https://example.invalid/v1/messages").unwrap())
                .unwrap();
        assert_eq!(
            profile.reply_contains_api_key("ordinary response"),
            Err(CredentialError::MissingBearer)
        );
        profile
            .set_api_key("public-synthetic-fixture-key".into())
            .unwrap();
        assert_eq!(
            profile.reply_contains_api_key("ordinary response"),
            Ok(false)
        );
        assert_eq!(
            profile.reply_contains_api_key("prefix public-synthetic-fixture-key suffix"),
            Ok(true)
        );
        assert_eq!(
            profile.reply_contains_api_key("public-synthetic-fixture"),
            Ok(false)
        );
        profile.clear_api_key();
        assert_eq!(
            profile.reply_contains_api_key("ordinary response"),
            Err(CredentialError::MissingBearer)
        );
    }
    use crate::transport::Timeouts;
    use std::{io, net::TcpListener};

    #[tokio::test]
    async fn missing_credential_and_pre_cancel_are_pre_dispatch_refusals() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut profile = ProviderProfile::loopback_http(
            &format!("http://{}", listener.local_addr().unwrap()),
            AuthenticationMode::BearerRequired,
        )
        .unwrap();
        let transport = Transport::new(Timeouts::default()).unwrap();
        let request = serde_json::json!({"model":"fixture","messages":[],"stream":true});
        let cancel = Cancellation::new();
        assert_eq!(profile.credential_status(), CredentialStatus::Missing);
        assert_eq!(
            profile
                .stream(&transport, &request, &cancel, |_| panic!("no request"))
                .await,
            Err(ProfileError::Credential(CredentialError::MissingBearer))
        );
        profile.set_bearer("fixed-synthetic".into()).unwrap();
        cancel.cancel();
        assert_eq!(
            profile
                .stream(&transport, &request, &cancel, |_| panic!("cancelled"))
                .await,
            Err(ProfileError::Transport(Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::NotAttempted
            }))
        );
        assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
        profile.clear_bearer();
        assert_eq!(profile.credential_status(), CredentialStatus::Missing);
    }

    #[test]
    fn replacement_endpoint_is_a_separate_empty_profile() {
        let mut profile = ProviderProfile::https(
            "https://fixture.invalid/v1",
            AuthenticationMode::BearerRequired,
        )
        .unwrap();
        profile.set_bearer("synthetic".into()).unwrap();
        let replacement = ProviderProfile::https(
            "https://another.invalid/v1",
            AuthenticationMode::BearerRequired,
        )
        .unwrap();
        assert_eq!(profile.credential_status(), CredentialStatus::Ready);
        assert_eq!(replacement.credential_status(), CredentialStatus::Missing);
    }
}
