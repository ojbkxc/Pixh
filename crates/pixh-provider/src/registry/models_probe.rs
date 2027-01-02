//! Native-only one-shot GET probe authority. The caller supplies the exact
//! explicit canonical URL; this never guesses a /models path, creates a
//! profile, sends a default request, or exposes an owned credential. Only
//! the real native owner may confirm after reviewing BOTH destinations.
use super::{
    CredentialError, CredentialStatus, ProfileError, ProfileVersion, ProviderRegistry,
    RegistryError,
};
use crate::{
    models::{self, ModelsProbeOperation, ModelsProbeOutcome},
    transport::{Cancellation, Endpoint, Failure, FailureKind, Transport},
};
use std::sync::Arc;

// No Clone, Debug, serialization, direct constructor or renderer approval.
pub struct ModelsProbeChallenge {
    incarnation: Arc<()>,
    version: ProfileVersion,
    endpoint: Endpoint,
    operation: ModelsProbeOperation,
}

pub struct ModelsProbeConsentView<'a> {
    profile_url: &'a str,
    probe_url: &'a str,
    version: ProfileVersion,
    operation: ModelsProbeOperation,
    credential: CredentialStatus,
}

impl ModelsProbeConsentView<'_> {
    pub fn profile_destination(&self) -> &str {
        self.profile_url
    }
    pub fn probe_destination(&self) -> &str {
        self.probe_url
    }
    pub fn profile_version(&self) -> ProfileVersion {
        self.version
    }
    pub fn operation(&self) -> ModelsProbeOperation {
        self.operation
    }
    pub fn credential_status(&self) -> CredentialStatus {
        self.credential
    }
}

/// Single-use only after actual native confirmation, never deserialize this
/// from a renderer. Drop on cancel, expiry, actor/profile change or uncertainty.
pub struct ConfirmedModelsProbe(ModelsProbeChallenge);

impl ProviderRegistry {
    fn models_probe_entry(
        &self,
        challenge: &ModelsProbeChallenge,
    ) -> Result<&super::Entry, RegistryError> {
        if !Arc::ptr_eq(&self.incarnation, &challenge.incarnation) {
            return Err(RegistryError::WrongRegistry);
        }
        let entry = self
            .entries
            .get(&challenge.version.id())
            .ok_or(RegistryError::MissingProfile)?;
        if entry.version != challenge.version {
            return Err(RegistryError::StaleRevision);
        }
        if !models::same_origin(entry.profile.endpoint(), &challenge.endpoint) {
            return Err(RegistryError::Profile(ProfileError::Transport(
                Failure::before(FailureKind::InvalidEndpoint),
            )));
        }
        let credential = entry.profile.credential_status();
        if credential == CredentialStatus::Missing {
            return Err(RegistryError::Credential(CredentialError::MissingBearer));
        }
        if challenge.endpoint.canonical_url().scheme() == "http"
            && credential != CredentialStatus::Anonymous
        {
            return Err(RegistryError::Profile(ProfileError::Transport(
                Failure::before(FailureKind::InvalidCredential),
            )));
        }
        Ok(entry)
    }

    pub fn prepare_models_probe(
        &self,
        version: ProfileVersion,
        exact_destination: &str,
        operation: ModelsProbeOperation,
    ) -> Result<ModelsProbeChallenge, RegistryError> {
        let entry = self
            .entries
            .get(&version.id())
            .ok_or(RegistryError::MissingProfile)?;
        if entry.version != version {
            return Err(RegistryError::StaleRevision);
        }
        let endpoint = match entry.profile.endpoint().canonical_url().scheme() {
            "https" => Endpoint::https(exact_destination),
            "http" => Endpoint::local_model_http(exact_destination),
            _ => Err(Failure::before(FailureKind::InvalidEndpoint)),
        }
        .map_err(|e| RegistryError::Profile(ProfileError::Transport(e)))?;
        // Show the EXACT requested canonical destination; no URL rewrite or
        // guessed endpoint. Same origin is necessary but never consent.
        if endpoint.canonical_url().as_str() != exact_destination {
            return Err(RegistryError::Profile(ProfileError::Transport(
                Failure::before(FailureKind::InvalidEndpoint),
            )));
        }
        let challenge = ModelsProbeChallenge {
            incarnation: self.incarnation.clone(),
            version,
            endpoint,
            operation,
        };
        self.models_probe_entry(&challenge)?;
        Ok(challenge)
    }

    /// Native trusted view; both paths can be private. Do not log/serialize.
    pub fn models_probe_consent_view<'a>(
        &'a self,
        challenge: &'a ModelsProbeChallenge,
    ) -> Result<ModelsProbeConsentView<'a>, RegistryError> {
        let entry = self.models_probe_entry(challenge)?;
        Ok(ModelsProbeConsentView {
            profile_url: entry.profile.endpoint().canonical_url().as_str(),
            probe_url: challenge.endpoint.canonical_url().as_str(),
            version: challenge.version,
            operation: challenge.operation,
            credential: entry.profile.credential_status(),
        })
    }

    /// Trusted native owner must have obtained an actual affirmative dialog
    /// for this view and revalidated the selected actor/profile generation.
    /// This is not a renderer bool or authorization by mere profile existence.
    pub fn confirm_models_probe_by_host(
        &self,
        challenge: ModelsProbeChallenge,
    ) -> Result<ConfirmedModelsProbe, RegistryError> {
        self.models_probe_entry(&challenge)?;
        Ok(ConfirmedModelsProbe(challenge))
    }

    pub async fn execute_models_probe(
        &self,
        approval: ConfirmedModelsProbe,
        transport: &Transport,
        cancellation: &Cancellation,
    ) -> Result<ModelsProbeOutcome, RegistryError> {
        let challenge = approval.0;
        let entry = self.models_probe_entry(&challenge)?;
        entry
            .profile
            .approved_models_probe(
                transport,
                &challenge.endpoint,
                challenge.operation,
                cancellation,
            )
            .await
            .map_err(RegistryError::Profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::ModelsProbeResult,
        profile::AuthenticationMode,
        registry::{ApprovedProfile, ModelId, Operation},
        transport::{Delivery, Timeouts},
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };

    fn profile(
        registry: &mut ProviderRegistry,
        endpoint: Endpoint,
        mode: AuthenticationMode,
    ) -> ProfileVersion {
        registry
            .create(ApprovedProfile::confirmed_by_host(
                endpoint,
                ModelId::new("fixture").unwrap(),
                mode,
            ))
            .unwrap()
            .version
    }

    #[tokio::test]
    async fn exact_anonymous_probe_actual_local_get_and_no_unauthorized_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let chat = format!("http://{address}/v1/chat/completions");
        let models = format!("http://{address}/explicit/models");
        let mut registry = ProviderRegistry::new();
        let version = profile(
            &mut registry,
            Endpoint::local_model_http(&chat).unwrap(),
            AuthenticationMode::Anonymous,
        );
        let challenge = registry
            .prepare_models_probe(version, &models, ModelsProbeOperation::ListModels)
            .unwrap();
        let view = registry.models_probe_consent_view(&challenge).unwrap();
        assert_eq!(view.profile_destination(), chat);
        assert_eq!(view.probe_destination(), models);
        assert_eq!(view.operation(), ModelsProbeOperation::ListModels);
        assert_eq!(view.credential_status(), CredentialStatus::Anonymous);
        assert!(
            registry
                .prepare_models_probe(
                    version,
                    "https://api.example.invalid/models",
                    ModelsProbeOperation::ListModels
                )
                .is_err()
        );
        assert!(
            registry
                .prepare_models_probe(
                    version,
                    &format!(
                        "http://{}:{}/explicit/models",
                        address.ip(),
                        if address.port() == 65535 {
                            65534
                        } else {
                            address.port() + 1
                        }
                    ),
                    ModelsProbeOperation::ListModels
                )
                .is_err()
        );
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));

        // Existing ordinary HTTP key-bearing profile must never send GET.
        let keyed = profile(
            &mut registry,
            Endpoint::local_model_http(&chat).unwrap(),
            AuthenticationMode::BearerRequired,
        );
        let keyed = registry
            .set_bearer(
                registry.confirmed_approval(keyed, Operation::SetBearer),
                "synthetic-key".into(),
            )
            .unwrap()
            .version;
        assert_eq!(
            registry
                .prepare_models_probe(keyed, &models, ModelsProbeOperation::ListModels)
                .err(),
            Some(RegistryError::Profile(ProfileError::Transport(Failure {
                kind: FailureKind::InvalidCredential,
                delivery: Delivery::NotAttempted
            })))
        );
        let other = ProviderRegistry::new();
        assert_eq!(
            other.models_probe_consent_view(&challenge).err(),
            Some(RegistryError::WrongRegistry)
        );
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));

        let worker = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("fixture missing request: {e}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0u8; 512];
            while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                assert!(bytes.len() < 8192);
            }
            let text = std::str::from_utf8(&bytes).unwrap().to_ascii_lowercase();
            assert!(text.starts_with("get /explicit/models http/1.1\r\n"));
            assert!(!text.contains("\r\nauthorization:") && !text.contains("\r\nx-api-key:"));
            let body = br#"{"data":[{"id":"fixture-model"}]}"#;
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
            socket.write_all(body).unwrap();
            assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        });
        let approval = registry.confirm_models_probe_by_host(challenge).unwrap();
        let transport = Transport::new(Timeouts {
            connect: Duration::from_secs(1),
            idle: Duration::from_secs(2),
            overall: Duration::from_secs(4),
        })
        .unwrap();
        let result = registry
            .execute_models_probe(approval, &transport, &Cancellation::new())
            .await
            .unwrap();
        assert_eq!(
            result,
            ModelsProbeOutcome::Models(ModelsProbeResult::Listed(vec![
                ModelId::new("fixture-model").unwrap()
            ]))
        );
        worker.join().unwrap();
    }

    #[tokio::test]
    async fn explicit_https_destination_and_credential_version_are_reviewed_without_network() {
        let mut registry = ProviderRegistry::new();
        let chat = "https://api.example.invalid/v1/chat/completions";
        let probe = "https://api.example.invalid/v1/models";
        let initial = profile(
            &mut registry,
            Endpoint::https(chat).unwrap(),
            AuthenticationMode::BearerRequired,
        );
        assert_eq!(
            registry
                .prepare_models_probe(initial, probe, ModelsProbeOperation::ListModels)
                .err(),
            Some(RegistryError::Credential(CredentialError::MissingBearer))
        );
        let ready = registry
            .set_bearer(
                registry.confirmed_approval(initial, Operation::SetBearer),
                "test-native-key".into(),
            )
            .unwrap()
            .version;
        for wrong in [
            "https://else.example.invalid/v1/models",
            "https://api.example.invalid:444/v1/models",
            "https://api.example.invalid:443/v1/models", // noncanonical explicit default port
            "https://api.example.invalid/v1/../models",
            "https://api.example.invalid/v1/models?key=secret",
            "http://127.0.0.1:12345/v1/models",
        ] {
            assert!(
                registry
                    .prepare_models_probe(ready, wrong, ModelsProbeOperation::ListModels)
                    .is_err()
            );
        }
        let challenge = registry
            .prepare_models_probe(ready, probe, ModelsProbeOperation::ListModels)
            .unwrap();
        let view = registry.models_probe_consent_view(&challenge).unwrap();
        assert_eq!(view.profile_destination(), chat);
        assert_eq!(view.probe_destination(), probe);
        assert_eq!(view.profile_version(), ready);
        assert_eq!(view.credential_status(), CredentialStatus::Ready);
        let approval = registry.confirm_models_probe_by_host(challenge).unwrap();
        let cancel = Cancellation::new();
        cancel.cancel();
        // Reserved .invalid destination and already-cancelled request: no
        // network call. The actual credential path reports NotAttempted.
        let transport = Transport::new(Timeouts::default()).unwrap();
        assert_eq!(
            registry
                .execute_models_probe(approval, &transport, &cancel)
                .await,
            Err(RegistryError::Profile(ProfileError::Transport(Failure {
                kind: FailureKind::Cancelled,
                delivery: Delivery::NotAttempted
            })))
        );
    }

    #[tokio::test]
    async fn stale_or_different_registry_approval_and_raw_key_never_dispatch() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let exact = format!("http://{}/models", listener.local_addr().unwrap());
        let endpoint = Endpoint::local_model_http(&exact).unwrap();
        let transport = Transport::new(Timeouts::default()).unwrap();
        for raw in [
            crate::models::ModelsProbeAuth::Bearer("synthetic"),
            crate::models::ModelsProbeAuth::AnthropicApiKey("synthetic"),
        ] {
            assert_eq!(
                crate::models::fetch_models(&transport, &endpoint, raw, &Cancellation::new()).await,
                Err(Failure {
                    kind: FailureKind::InvalidCredential,
                    delivery: Delivery::NotAttempted
                })
            );
        }
        assert_eq!(
            crate::models::probe_endpoint(
                &transport,
                &endpoint,
                crate::models::ModelsProbeAuth::Bearer("synthetic"),
                &Cancellation::new()
            )
            .await,
            Err(Failure {
                kind: FailureKind::InvalidCredential,
                delivery: Delivery::NotAttempted
            })
        );
        let mut registry = ProviderRegistry::new();
        let v = profile(
            &mut registry,
            Endpoint::local_model_http(&exact).unwrap(),
            AuthenticationMode::Anonymous,
        );
        let approved = registry
            .confirm_models_probe_by_host(
                registry
                    .prepare_models_probe(v, &exact, ModelsProbeOperation::Reachability)
                    .unwrap(),
            )
            .unwrap();
        let other = ProviderRegistry::new();
        assert_eq!(
            other
                .execute_models_probe(approved, &transport, &Cancellation::new())
                .await,
            Err(RegistryError::WrongRegistry)
        );
        let approved = registry
            .confirm_models_probe_by_host(
                registry
                    .prepare_models_probe(v, &exact, ModelsProbeOperation::Reachability)
                    .unwrap(),
            )
            .unwrap();
        registry
            .clear_bearer(registry.confirmed_approval(v, Operation::ClearBearer))
            .unwrap();
        assert_eq!(
            registry
                .execute_models_probe(approved, &transport, &Cancellation::new())
                .await,
            Err(RegistryError::StaleRevision)
        );
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }
}
