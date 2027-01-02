//! Zero-dependency fail-closed in-memory credential custody layer.
//!
//! Secrets are never written to disk, never exposed through `Debug`, `Display`,
//! `Clone`, or `Serialize`, and are bound strictly to `(profile_id, canonical_endpoint)`.
//! This isolated native library is not the product provider's credential
//! owner and is not an OS keychain. Secret access and explicit rebind wipe
//! mismatched entries; the read-only status query reports a mismatch without
//! changing custody. An actual profile transition must explicitly invalidate.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::ptr;
use std::sync::atomic::{Ordering, compiler_fence};

#[cfg(target_os = "linux")]
const PLATFORM_BACKEND_INFO: (&str, &str) = (
    "linux",
    "volatile memory-only custody active; native OS keychain adapter not yet wired",
);
#[cfg(target_os = "windows")]
const PLATFORM_BACKEND_INFO: (&str, &str) = (
    "windows",
    "volatile memory-only custody active; native OS keychain adapter not yet wired",
);
#[cfg(target_os = "macos")]
const PLATFORM_BACKEND_INFO: (&str, &str) = (
    "macos",
    "volatile memory-only custody active; native OS keychain adapter not yet wired",
);
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
const PLATFORM_BACKEND_INFO: (&str, &str) = (
    "other",
    "volatile memory-only custody active; native OS keychain adapter not yet wired",
);

fn zeroize_bytes(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, uniquely borrowed mutable reference to an
        // initialized byte within `bytes`.
        unsafe {
            ptr::write_volatile(byte, 0);
        }
    }
    compiler_fence(Ordering::SeqCst);
}

fn is_valid_endpoint(canonical_endpoint: &str) -> bool {
    !canonical_endpoint.is_empty()
        && canonical_endpoint.trim() == canonical_endpoint
        && !canonical_endpoint
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
}

/// Errors produced by credential custody operations.
///
/// Messages never contain secret bytes or endpoint URLs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialError {
    InvalidSecret,
    InvalidEndpoint,
    Missing,
    EndpointMismatch,
}

impl fmt::Display for CredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidSecret => "invalid credential secret",
            Self::InvalidEndpoint => "invalid credential endpoint binding",
            Self::Missing => "credential not present",
            Self::EndpointMismatch => "credential endpoint binding changed; secret invalidated",
        })
    }
}

impl std::error::Error for CredentialError {}

/// Active credential custody backend implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialCustodyBackend {
    MemoryOnly,
}

/// Truthful runtime description of the platform credential custody backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CredentialBackendStatus {
    pub backend: CredentialCustodyBackend,
    pub platform: &'static str,
    pub persistent_os_keychain: bool,
    pub reason: &'static str,
}

/// Returns the truthful custody status for the current compilation target.
///
/// Never claims persistent OS keychain storage while memory-only custody is active.
pub fn platform_credential_backend_status() -> CredentialBackendStatus {
    let (platform, reason) = PLATFORM_BACKEND_INFO;
    CredentialBackendStatus {
        backend: CredentialCustodyBackend::MemoryOnly,
        platform,
        persistent_os_keychain: false,
        reason,
    }
}

/// Presence state of a profile credential for a requested canonical endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialPresence {
    Present,
    Missing,
    EndpointChanged,
}

/// Non-cloneable, non-serializable secret buffer wiped on drop.
pub struct SecretValue {
    bytes: Vec<u8>,
}

impl SecretValue {
    /// Constructs a secret from UTF-8 text, rejecting empty, whitespace-only,
    /// or control-character-bearing values. Rejected input bytes are wiped.
    pub fn from_utf8_string(value: String) -> Result<Self, CredentialError> {
        if value.is_empty() || value.trim().is_empty() || value.chars().any(char::is_control) {
            let mut rejected = value.into_bytes();
            zeroize_bytes(&mut rejected);
            return Err(CredentialError::InvalidSecret);
        }
        Ok(Self {
            bytes: value.into_bytes(),
        })
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue([REDACTED])")
    }
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.bytes);
    }
}

struct BoundSecret {
    endpoint_binding: String,
    secret: SecretValue,
}

/// Volatile in-memory vault binding each profile secret to its exact canonical endpoint.
#[derive(Default)]
pub struct CredentialVault {
    entries: BTreeMap<u64, BoundSecret>,
}

impl CredentialVault {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores `secret` bound strictly to `(profile_id, canonical_endpoint)`.
    /// Replacing an existing entry drops and wipes the previous secret.
    pub fn store(
        &mut self,
        profile_id: u64,
        canonical_endpoint: &str,
        secret: SecretValue,
    ) -> Result<(), CredentialError> {
        if !is_valid_endpoint(canonical_endpoint) {
            return Err(CredentialError::InvalidEndpoint);
        }
        let _replaced = self.entries.insert(
            profile_id,
            BoundSecret {
                endpoint_binding: canonical_endpoint.to_owned(),
                secret,
            },
        );
        Ok(())
    }

    /// Read-only presence observation, never an authorization or profile
    /// transition. A mismatch reports EndpointChanged without wiping; the
    /// native owner must call rebind_or_invalidate on any actual rebind.
    /// Never exposes secret bytes or endpoint strings.
    pub fn status(&self, profile_id: u64, canonical_endpoint: &str) -> CredentialPresence {
        match self.entries.get(&profile_id) {
            None => CredentialPresence::Missing,
            Some(entry) if entry.endpoint_binding == canonical_endpoint => {
                CredentialPresence::Present
            }
            Some(_) => CredentialPresence::EndpointChanged,
        }
    }

    /// Grants temporary scoped access to the secret only on an exact endpoint match.
    ///
    /// If the stored endpoint differs from `canonical_endpoint`, the stored secret
    /// is immediately wiped and removed before returning `Err(CredentialError::EndpointMismatch)`.
    pub fn with_secret<R>(
        &mut self,
        profile_id: u64,
        canonical_endpoint: &str,
        f: impl FnOnce(&str) -> R,
    ) -> Result<R, CredentialError> {
        match self.entries.entry(profile_id) {
            Entry::Vacant(_) => Err(CredentialError::Missing),
            Entry::Occupied(occupied) => {
                if occupied.get().endpoint_binding != canonical_endpoint {
                    let _removed = occupied.remove();
                    return Err(CredentialError::EndpointMismatch);
                }
                let secret = std::str::from_utf8(&occupied.get().secret.bytes)
                    .map_err(|_| CredentialError::InvalidSecret)?;
                Ok(f(secret))
            }
        }
    }

    /// Wipes and removes the secret for `profile_id` if `new_canonical_endpoint`
    /// differs from the bound endpoint. Returns `true` when invalidated.
    pub fn rebind_or_invalidate(&mut self, profile_id: u64, new_canonical_endpoint: &str) -> bool {
        match self.entries.entry(profile_id) {
            Entry::Vacant(_) => false,
            Entry::Occupied(occupied) => {
                if occupied.get().endpoint_binding != new_canonical_endpoint {
                    let _removed = occupied.remove();
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Removes and wipes the secret stored for `profile_id`. Returns `true` if one existed.
    pub fn revoke(&mut self, profile_id: u64) -> bool {
        self.entries.remove(&profile_id).is_some()
    }

    /// Removes and wipes every stored secret.
    pub fn revoke_all(&mut self) {
        self.entries.clear();
    }
}

impl fmt::Debug for CredentialVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialVault")
            .field("stored_profiles", &self.entries.len())
            .finish()
    }
}

impl Drop for CredentialVault {
    fn drop(&mut self) {
        self.revoke_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_secret_and_vault() {
        let secret_text = "sk-super-secret-token-value";
        let endpoint = "https://api.example.invalid/v1";
        let secret = SecretValue::from_utf8_string(secret_text.to_owned()).unwrap();
        let secret_debug = format!("{secret:?}");
        assert_eq!(secret_debug, "SecretValue([REDACTED])");
        assert!(!secret_debug.contains(secret_text));

        let mut vault = CredentialVault::new();
        vault.store(42, endpoint, secret).unwrap();
        let vault_debug = format!("{vault:?}");
        assert!(!vault_debug.contains(secret_text));
        assert!(!vault_debug.contains(endpoint));
        assert!(vault_debug.contains("stored_profiles"));
    }

    #[test]
    fn rejects_empty_whitespace_and_control_secrets() {
        for bad in [
            "",
            " ",
            "   \t\n",
            "sk-valid\0tail",
            "sk-valid\ntail",
            "sk-valid\rtail",
            "sk-valid\x1btail",
            "sk-valid\x7ftail",
        ] {
            assert_eq!(
                SecretValue::from_utf8_string(bad.to_owned()).unwrap_err(),
                CredentialError::InvalidSecret
            );
        }
    }

    #[test]
    fn rejects_invalid_endpoints_on_store() {
        for bad in [
            "",
            "   ",
            " https://api.example.invalid/v1",
            "https://api.example.invalid/v1 ",
            "https://api.example.invalid/v1\n",
            "https://api.example.invalid/v 1",
        ] {
            let secret = SecretValue::from_utf8_string("sk-test-123".to_owned()).unwrap();
            let mut vault = CredentialVault::new();
            assert_eq!(
                vault.store(1, bad, secret),
                Err(CredentialError::InvalidEndpoint)
            );
            assert_eq!(vault.status(1, bad), CredentialPresence::Missing);
        }
    }

    #[test]
    fn exact_endpoint_match_required_for_status_and_access() {
        let mut vault = CredentialVault::new();
        let endpoint = "https://api.example.invalid/v1";
        let secret = SecretValue::from_utf8_string("sk-exact-match".to_owned()).unwrap();
        vault.store(7, endpoint, secret).unwrap();

        assert_eq!(vault.status(7, endpoint), CredentialPresence::Present);
        assert_eq!(
            vault.status(7, "https://api.example.invalid/v1/"),
            CredentialPresence::EndpointChanged
        );
        assert_eq!(
            vault.status(7, "https://other.example.invalid/v1"),
            CredentialPresence::EndpointChanged
        );
        assert_eq!(vault.status(8, endpoint), CredentialPresence::Missing);

        let observed_len = vault
            .with_secret(7, endpoint, |s| {
                assert_eq!(s, "sk-exact-match");
                s.len()
            })
            .unwrap();
        assert_eq!(observed_len, "sk-exact-match".len());
    }

    #[test]
    fn endpoint_change_immediately_wipes_secret_and_refuses_reuse() {
        let mut vault = CredentialVault::new();
        let original = "https://origin.example.invalid/v1";
        let switched = "https://attacker.example.invalid/v1";
        let secret = SecretValue::from_utf8_string("sk-do-not-leak".to_owned()).unwrap();
        vault.store(9, original, secret).unwrap();

        let mut closure_called = false;
        let err = vault
            .with_secret(9, switched, |_| {
                closure_called = true;
            })
            .unwrap_err();
        assert_eq!(err, CredentialError::EndpointMismatch);
        assert!(!closure_called);

        // Old secret must be gone immediately even when retrying the original endpoint.
        assert_eq!(vault.status(9, original), CredentialPresence::Missing);
        assert_eq!(vault.status(9, switched), CredentialPresence::Missing);
        assert_eq!(
            vault.with_secret(9, original, |_| ()),
            Err(CredentialError::Missing)
        );
    }

    #[test]
    fn rebind_or_invalidate_wipes_only_on_endpoint_change() {
        let mut vault = CredentialVault::new();
        let original = "https://origin.example.invalid/v1";
        let updated = "https://updated.example.invalid/v1";
        let secret = SecretValue::from_utf8_string("sk-rebind-check".to_owned()).unwrap();
        vault.store(1, original, secret).unwrap();

        assert!(!vault.rebind_or_invalidate(99, original));
        assert!(!vault.rebind_or_invalidate(1, original));
        assert_eq!(vault.status(1, original), CredentialPresence::Present);

        assert!(vault.rebind_or_invalidate(1, updated));
        assert_eq!(vault.status(1, original), CredentialPresence::Missing);
        assert_eq!(vault.status(1, updated), CredentialPresence::Missing);
        assert!(!vault.rebind_or_invalidate(1, updated));
    }

    #[test]
    fn revoke_and_revoke_all_clear_entries() {
        let mut vault = CredentialVault::new();
        let endpoint = "https://api.example.invalid/v1";
        vault
            .store(
                1,
                endpoint,
                SecretValue::from_utf8_string("sk-one".to_owned()).unwrap(),
            )
            .unwrap();
        vault
            .store(
                2,
                endpoint,
                SecretValue::from_utf8_string("sk-two".to_owned()).unwrap(),
            )
            .unwrap();
        vault
            .store(
                3,
                endpoint,
                SecretValue::from_utf8_string("sk-three".to_owned()).unwrap(),
            )
            .unwrap();

        assert!(vault.revoke(2));
        assert!(!vault.revoke(2));
        assert_eq!(vault.status(2, endpoint), CredentialPresence::Missing);
        assert_eq!(vault.status(1, endpoint), CredentialPresence::Present);
        assert_eq!(vault.status(3, endpoint), CredentialPresence::Present);

        vault.revoke_all();
        assert_eq!(vault.status(1, endpoint), CredentialPresence::Missing);
        assert_eq!(vault.status(3, endpoint), CredentialPresence::Missing);
    }

    #[test]
    fn platform_backend_status_is_truthful() {
        let status = platform_credential_backend_status();
        assert_eq!(status.backend, CredentialCustodyBackend::MemoryOnly);
        assert!(!status.persistent_os_keychain);
        let expected_platform = if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "other"
        };
        assert_eq!(status.platform, expected_platform);
        assert!(!status.reason.is_empty());
        assert!(status.reason.contains("memory-only"));
    }

    #[test]
    fn zeroize_bytes_clears_entire_slice() {
        let mut buffer = b"sk-volatile-wipe-check-0123456789".to_vec();
        zeroize_bytes(&mut buffer);
        assert!(buffer.iter().all(|&b| b == 0));
    }
}
