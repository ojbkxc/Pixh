//! Local in-memory credential custody. Never reads environment variables,
//! files, keychains, or a default token. No public secret accessor, Debug,
//! Display or serialization implementation exists for the stored value.
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthenticationMode {
    Anonymous,
    BearerRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialStatus {
    Anonymous,
    Missing,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialError {
    AnonymousProfile,
    InvalidBearer,
    MissingBearer,
}

impl std::fmt::Display for CredentialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for CredentialError {}

/// The same grammar used at the actual HTTP header boundary. No trimming,
/// silent correction, blank bearer or control characters are allowed.
pub(crate) fn valid_bearer(key: &str) -> bool {
    !key.is_empty() && key.len() <= 8192 && key.bytes().all(|b| matches!(b, 33..=126))
}

/// No Clone, Debug, Display or Serialize for the stored secret. Zeroizing
/// scrubs the owned String on replacement, rejected mutation, clear or drop;
/// it cannot erase copies a caller or the HTTP stack has independently made.
pub(crate) struct Credentials {
    mode: AuthenticationMode,
    secret: Option<Zeroizing<String>>,
}

impl Credentials {
    pub(crate) fn new(mode: AuthenticationMode) -> Self {
        Self { mode, secret: None }
    }
    #[cfg(all(feature = "project-tool-response", feature = "persisted-activation"))]
    pub(crate) fn authentication_mode(&self) -> AuthenticationMode {
        self.mode
    }
    pub(crate) fn status(&self) -> CredentialStatus {
        match (self.mode, self.secret.is_some()) {
            (AuthenticationMode::Anonymous, _) => CredentialStatus::Anonymous,
            (AuthenticationMode::BearerRequired, true) => CredentialStatus::Ready,
            (AuthenticationMode::BearerRequired, false) => CredentialStatus::Missing,
        }
    }
    pub(crate) fn set(&mut self, key: String) -> Result<(), CredentialError> {
        let key = Zeroizing::new(key);
        if self.mode == AuthenticationMode::Anonymous {
            return Err(CredentialError::AnonymousProfile);
        }
        if !valid_bearer(&key) {
            return Err(CredentialError::InvalidBearer);
        }
        self.secret = Some(key);
        Ok(())
    }
    pub(crate) fn clear(&mut self) {
        self.secret = None;
    }
    /// Internal borrow for the exact profile-bound request. Never serializes
    /// credentials or returns an owned copy to the calling UI.
    pub(crate) fn for_request(&self) -> Result<Option<&str>, CredentialError> {
        match self.mode {
            AuthenticationMode::Anonymous => Ok(None),
            AuthenticationMode::BearerRequired => self
                .secret
                .as_deref()
                .map(|s| Some(s.as_str()))
                .ok_or(CredentialError::MissingBearer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymous_never_inherits_or_accepts_a_bearer() {
        let mut c = Credentials::new(AuthenticationMode::Anonymous);
        assert_eq!(c.status(), CredentialStatus::Anonymous);
        assert!(c.for_request().unwrap().is_none());
        assert_eq!(
            c.set("synthetic".into()),
            Err(CredentialError::AnonymousProfile)
        );
        assert!(c.for_request().unwrap().is_none());
        c.clear();
        assert_eq!(c.status(), CredentialStatus::Anonymous);
    }

    #[test]
    fn required_bearer_is_missing_by_default_and_after_clear() {
        let mut c = Credentials::new(AuthenticationMode::BearerRequired);
        assert_eq!(c.status(), CredentialStatus::Missing);
        assert_eq!(c.for_request().err(), Some(CredentialError::MissingBearer));
        c.set("synthetic".into()).unwrap();
        assert_eq!(c.status(), CredentialStatus::Ready);
        assert!(c.for_request().unwrap().is_some_and(|s| s == "synthetic"));
        c.clear();
        assert_eq!(c.for_request().err(), Some(CredentialError::MissingBearer));
    }

    #[test]
    fn invalid_replacement_does_not_erase_previous_credential() {
        let mut c = Credentials::new(AuthenticationMode::BearerRequired);
        c.set("first-synthetic".into()).unwrap();
        for invalid in [
            "",
            " leading",
            "trailing ",
            "new\nline",
            "null\0value",
            "密钥",
        ] {
            assert_eq!(c.set(invalid.into()), Err(CredentialError::InvalidBearer));
            assert!(
                c.for_request()
                    .unwrap()
                    .is_some_and(|s| s == "first-synthetic")
            );
        }
        c.set("second-synthetic".into()).unwrap();
        assert!(
            c.for_request()
                .unwrap()
                .is_some_and(|s| s == "second-synthetic")
        );
    }

    #[test]
    fn limits_and_errors_have_no_secret_payload() {
        assert!(valid_bearer(&"x".repeat(8192)));
        assert!(!valid_bearer(&"x".repeat(8193)));
        let mut c = Credentials::new(AuthenticationMode::BearerRequired);
        let e = c.set("fixture-secret\n".into()).unwrap_err();
        assert!(!format!("{e:?} {e}").contains("fixture-secret"));
    }
}
