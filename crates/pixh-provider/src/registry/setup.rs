//! Native-only local setup draft. Configuration review makes no HTTP or DNS
//! request; it is not itself authorization to store, activate or dispatch.
use super::{ActivationCredential, ApprovedProfile, AuthenticationMode, ModelId};
use crate::{
    custody::{CredentialError, valid_bearer},
    transport::Endpoint,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupError {
    InvalidDestination,
    InvalidModel,
    Credential(CredentialError),
}
impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for SetupError {}

/// Exact user-selected setup policy. Local anonymous is deliberately not
/// inferred from the endpoint, and cannot accept a borrowed external key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileSetupTransport {
    PublicHttps,
    LocalLoopbackAnonymous,
}

/// Private, borrowed review of the precise canonical destination and model.
/// Show only in a trusted native dialog; the path may contain private routing
/// information. No key, header, query, body, Debug or serialization.
pub struct ProfileSetupDisplay<'a> {
    endpoint: &'a Endpoint,
    model: &'a ModelId,
    mode: AuthenticationMode,
    transport: ProfileSetupTransport,
}
impl ProfileSetupDisplay<'_> {
    pub fn canonical_destination(&self) -> &str {
        self.endpoint.canonical_url().as_str()
    }
    pub fn scheme(&self) -> &str {
        self.endpoint.canonical_url().scheme()
    }
    pub fn host(&self) -> &str {
        self.endpoint
            .canonical_url()
            .host_str()
            .expect("admitted host")
    }
    pub fn port(&self) -> u16 {
        self.endpoint
            .canonical_url()
            .port_or_known_default()
            .expect("admitted scheme")
    }
    pub fn path(&self) -> &str {
        self.endpoint.canonical_url().path()
    }
    pub fn model(&self) -> &str {
        self.model.as_str()
    }
    pub fn mode(&self) -> AuthenticationMode {
        self.mode
    }
    pub fn transport(&self) -> ProfileSetupTransport {
        self.transport
    }
}

/// Move-only candidate held by the native owner during actual user review.
/// An abandoned or refused draft drops the volatile credential. Construction
/// neither mints approval nor mutates a catalog. Never marshal the draft to
/// a renderer or log its destination. No Clone, Debug or Serialize.
pub struct ProfileSetupDraft {
    endpoint: Endpoint,
    model: ModelId,
    mode: AuthenticationMode,
    credential: ActivationCredential,
    transport: ProfileSetupTransport,
}
impl ProfileSetupDraft {
    /// The caller explicitly supplies the complete Chat Completions endpoint,
    /// not a base URL. No suffix guessing, normalization behind the user's
    /// back, local transport exception, provider probing or default key.
    /// HTTPS admission still applies to the actual DNS/HTTP connector later.
    pub fn https(
        destination: &str,
        model: &str,
        mode: AuthenticationMode,
        key: Option<String>,
    ) -> Result<Self, SetupError> {
        // Wrap the owned key before any validation can return early.
        Self::https_with_credential(
            destination,
            model,
            mode,
            ActivationCredential::from_native_input(key),
        )
    }

    /// Native IPC may already have taken the key into move-only volatile
    /// custody before validating non-secret fields or reading metadata.
    /// This path performs the exact same validations without copying it.
    pub fn https_with_credential(
        destination: &str,
        model: &str,
        mode: AuthenticationMode,
        credential: ActivationCredential,
    ) -> Result<Self, SetupError> {
        Self::for_transport_with_credential(
            ProfileSetupTransport::PublicHttps,
            destination,
            model,
            mode,
            credential,
        )
    }

    /// Explicit local anonymous option. No API key is accepted or converted;
    /// no implicit fallback from public HTTPS and no localhost/DNS lookup.
    pub fn local_anonymous_with_credential(
        destination: &str,
        model: &str,
        credential: ActivationCredential,
    ) -> Result<Self, SetupError> {
        Self::for_transport_with_credential(
            ProfileSetupTransport::LocalLoopbackAnonymous,
            destination,
            model,
            AuthenticationMode::Anonymous,
            credential,
        )
    }

    fn for_transport_with_credential(
        transport: ProfileSetupTransport,
        destination: &str,
        model: &str,
        mode: AuthenticationMode,
        credential: ActivationCredential,
    ) -> Result<Self, SetupError> {
        let endpoint = match transport {
            ProfileSetupTransport::PublicHttps => Endpoint::https(destination),
            ProfileSetupTransport::LocalLoopbackAnonymous => {
                if mode != AuthenticationMode::Anonymous {
                    return Err(SetupError::Credential(CredentialError::AnonymousProfile));
                }
                Endpoint::local_model_http(destination)
            }
        }
        .map_err(|_| SetupError::InvalidDestination)?;
        let canonical = endpoint.canonical_url();
        if canonical.as_str() != destination || canonical.path() == "/" {
            return Err(SetupError::InvalidDestination);
        }
        // Intersection with the durable ModelSelection grammar: accepting
        // provider-only characters here would cause later durable admission
        // to fail after approval. The provider constructor enforces max128.
        if !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b':'))
        {
            return Err(SetupError::InvalidModel);
        }
        let model = ModelId::new(model).map_err(|_| SetupError::InvalidModel)?;
        match (mode, credential.0.as_deref()) {
            (AuthenticationMode::Anonymous, None) => {}
            (AuthenticationMode::Anonymous, Some(_)) => {
                return Err(SetupError::Credential(CredentialError::AnonymousProfile));
            }
            (AuthenticationMode::BearerRequired, None) => {
                return Err(SetupError::Credential(CredentialError::MissingBearer));
            }
            (AuthenticationMode::BearerRequired, Some(key)) if !valid_bearer(key) => {
                return Err(SetupError::Credential(CredentialError::InvalidBearer));
            }
            (AuthenticationMode::BearerRequired, Some(_)) => {}
        }
        Ok(Self {
            endpoint,
            model,
            mode,
            credential,
            transport,
        })
    }

    pub fn display(&self) -> ProfileSetupDisplay<'_> {
        ProfileSetupDisplay {
            endpoint: &self.endpoint,
            model: &self.model,
            mode: self.mode,
            transport: self.transport,
        }
    }

    /// Trusted native owner may consume only after real affirmative approval
    /// of the exact review view. This is a Rust attestation boundary, NOT
    /// authentication for arbitrary IPC callers or a renderer boolean.
    pub fn into_parts_after_native_approval(self) -> ConfirmedProfileSetup {
        let approved = ApprovedProfile::confirmed_by_host(self.endpoint, self.model, self.mode);
        ConfirmedProfileSetup {
            approved,
            credential: self.credential,
            transport: self.transport,
        }
    }
}

/// Exact approved setup, with the same immutable metadata for durable creation
/// and the separate one-use, zeroizing credential for activation. The caller
/// must bind the exact durable identity and revision before activation.
pub struct ConfirmedProfileSetup {
    approved: ApprovedProfile,
    credential: ActivationCredential,
    transport: ProfileSetupTransport,
}
impl ConfirmedProfileSetup {
    pub fn display(&self) -> ProfileSetupDisplay<'_> {
        ProfileSetupDisplay {
            endpoint: &self.approved.endpoint,
            model: &self.approved.model,
            mode: self.approved.authentication,
            transport: self.transport,
        }
    }
    pub fn into_activation_parts(self) -> (ApprovedProfile, ActivationCredential) {
        (self.approved, self.credential)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ProfileId, ProfileVersion, ProviderRegistry};
    use super::*;
    use crate::profile::CredentialStatus;

    const URL: &str = "https://example.test:9443/v1/chat/completions";
    fn scope() -> ProfileVersion {
        ProfileVersion::new(ProfileId::from_raw(7).unwrap(), 3).unwrap()
    }

    #[test]
    fn already_owned_credential_uses_identical_preflight() {
        let already_owned =
            ActivationCredential::from_native_input(Some("synthetic-fixture".into()));
        let draft = ProfileSetupDraft::https_with_credential(
            URL,
            "provider/model-1:chat",
            AuthenticationMode::BearerRequired,
            already_owned,
        )
        .unwrap();
        assert_eq!(draft.display().canonical_destination(), URL);
        assert_eq!(draft.display().model(), "provider/model-1:chat");
        let missing = ActivationCredential::from_native_input(None);
        assert!(matches!(
            ProfileSetupDraft::https_with_credential(
                URL,
                "fixture-model",
                AuthenticationMode::BearerRequired,
                missing
            ),
            Err(SetupError::Credential(CredentialError::MissingBearer))
        ));
    }

    #[test]
    fn exact_native_preview_and_approved_activation_use_same_metadata() {
        let draft = ProfileSetupDraft::https(
            URL,
            "provider/model-1:chat",
            AuthenticationMode::BearerRequired,
            Some("synthetic-fixture".into()),
        )
        .unwrap();
        let view = draft.display();
        assert_eq!(view.canonical_destination(), URL);
        assert_eq!(view.scheme(), "https");
        assert_eq!(view.host(), "example.test");
        assert_eq!(view.port(), 9443);
        assert_eq!(view.path(), "/v1/chat/completions");
        assert_eq!(view.model(), "provider/model-1:chat");
        assert_eq!(view.mode(), AuthenticationMode::BearerRequired);
        let approved = draft.into_parts_after_native_approval();
        assert_eq!(approved.display().canonical_destination(), URL);
        assert_eq!(approved.display().model(), "provider/model-1:chat");
        let (profile, credential) = approved.into_activation_parts();
        let registry =
            ProviderRegistry::from_persisted_activation(scope(), profile, credential).unwrap();
        let summary = registry.summary(scope().id()).unwrap();
        assert_eq!(summary.version, scope());
        assert_eq!(summary.model.as_str(), "provider/model-1:chat");
        assert_eq!(summary.credential_status, CredentialStatus::Ready);
        assert!(!format!("{summary:?}").contains("synthetic-fixture"));
    }

    #[test]
    fn rejects_noncanonical_nonhttps_private_and_malformed_destinations() {
        for url in [
            "http://127.0.0.1:1234/v1/chat/completions",
            "https://127.0.0.1/v1/chat/completions",
            "https://10.0.0.1/v1/chat/completions",
            "https://example.test/",
            "https://EXAMPLE.test/v1/chat/completions",
            "https://example.test:443/v1/chat/completions",
            "https://example.test/v1/../chat/completions",
            "https://example.test/v1/chat/completions?secret=synthetic",
            "https://example.test/v1/chat/completions#secret",
            "https://user:synthetic@example.test/v1/chat/completions",
        ] {
            let error = ProfileSetupDraft::https(
                url,
                "fixture",
                AuthenticationMode::BearerRequired,
                Some("synthetic-key".into()),
            )
            .err()
            .unwrap();
            assert_eq!(error, SetupError::InvalidDestination);
            assert!(!format!("{error:?} {error}").contains("synthetic"));
        }
    }

    #[test]
    fn explicit_local_only_setup_never_reuses_a_public_key_or_guesses_address() {
        for url in [
            "http://127.0.0.1:11434/v1/chat/completions",
            "http://[::1]:1234/v1/chat/completions",
        ] {
            let draft = ProfileSetupDraft::local_anonymous_with_credential(
                url,
                "fixture-model",
                ActivationCredential::from_native_input(None),
            )
            .unwrap();
            assert_eq!(
                draft.display().transport(),
                ProfileSetupTransport::LocalLoopbackAnonymous
            );
            assert_eq!(draft.display().mode(), AuthenticationMode::Anonymous);
            assert_eq!(draft.display().canonical_destination(), url);
            let approved = draft.into_parts_after_native_approval();
            assert_eq!(
                approved.display().transport(),
                ProfileSetupTransport::LocalLoopbackAnonymous
            );
            let (profile, credential) = approved.into_activation_parts();
            let registry =
                ProviderRegistry::from_persisted_activation(scope(), profile, credential).unwrap();
            assert_eq!(
                registry.summary(scope().id()).unwrap().credential_status,
                CredentialStatus::Anonymous
            );
            assert!(matches!(
                ProfileSetupDraft::local_anonymous_with_credential(
                    url,
                    "fixture-model",
                    ActivationCredential::from_native_input(Some("synthetic-fixture".into())),
                ),
                Err(SetupError::Credential(CredentialError::AnonymousProfile))
            ));
            assert!(matches!(
                ProfileSetupDraft::https(url, "fixture-model", AuthenticationMode::Anonymous, None),
                Err(SetupError::InvalidDestination)
            ));
        }
        for url in [
            URL,
            "http://localhost:11434/v1/chat/completions",
            "http://127.0.0.2:11434/v1/chat/completions",
            "http://127.1:11434/v1/chat/completions",
            "http://2130706433:11434/v1/chat/completions",
            "http://[0:0:0:0:0:0:0:1]:11434/v1/chat/completions",
            "http://[::ffff:127.0.0.1]:11434/v1/chat/completions",
            "http://127.0.0.1/v1/chat/completions",
            "http://127.0.0.1:80/v1/chat/completions",
            "http://127.0.0.1:0/v1/chat/completions",
            "http://127.0.0.1:11434/",
            "http://127.0.0.1:11434/v1/../messages",
            "http://127.0.0.1:11434/v1?key=synthetic",
            "http://127.0.0.1:11434/v1#fragment",
            "http://user:synthetic@127.0.0.1:11434/v1",
            "http://192.168.1.2:11434/v1",
        ] {
            assert!(
                matches!(
                    ProfileSetupDraft::local_anonymous_with_credential(
                        url,
                        "fixture-model",
                        ActivationCredential::from_native_input(None),
                    ),
                    Err(SetupError::InvalidDestination)
                ),
                "unexpected local admission"
            );
        }
        let public =
            ProfileSetupDraft::https(URL, "fixture-model", AuthenticationMode::Anonymous, None)
                .unwrap();
        assert_eq!(
            public.display().transport(),
            ProfileSetupTransport::PublicHttps
        );
    }

    #[test]
    fn validates_authentication_and_durable_model_before_approval() {
        for model in [
            "",
            "model@version",
            "model+variant",
            "model space",
            "模型",
            &"x".repeat(129),
        ] {
            let error =
                ProfileSetupDraft::https(URL, model, AuthenticationMode::Anonymous, None).err();
            assert_eq!(error, Some(SetupError::InvalidModel));
        }
        assert!(
            ProfileSetupDraft::https(URL, &"x".repeat(128), AuthenticationMode::Anonymous, None)
                .is_ok()
        );
        for (mode, key, expected) in [
            (
                AuthenticationMode::Anonymous,
                Some("fixture"),
                CredentialError::AnonymousProfile,
            ),
            (
                AuthenticationMode::BearerRequired,
                None,
                CredentialError::MissingBearer,
            ),
            (
                AuthenticationMode::BearerRequired,
                Some("fixture\nsecret"),
                CredentialError::InvalidBearer,
            ),
            (
                AuthenticationMode::BearerRequired,
                Some(""),
                CredentialError::InvalidBearer,
            ),
            (
                AuthenticationMode::BearerRequired,
                Some(&"x".repeat(8193)),
                CredentialError::InvalidBearer,
            ),
        ] {
            let error = ProfileSetupDraft::https(URL, "fixture", mode, key.map(str::to_owned))
                .err()
                .unwrap();
            assert_eq!(error, SetupError::Credential(expected));
            assert!(!format!("{error:?} {error}").contains("fixture"));
        }
        let draft =
            ProfileSetupDraft::https(URL, "fixture", AuthenticationMode::Anonymous, None).unwrap();
        let approved = draft.into_parts_after_native_approval();
        let (profile, credential) = approved.into_activation_parts();
        let registry =
            ProviderRegistry::from_persisted_activation(scope(), profile, credential).unwrap();
        assert_eq!(
            registry.summary(scope().id()).unwrap().credential_status,
            CredentialStatus::Anonymous
        );
    }
}
