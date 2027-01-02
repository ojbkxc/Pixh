//! A single, separately confirmed GET. No access to active profile secrets.
use super::{ActivationCredential, ModelId, ProfileSetupTransport};
use crate::{
    custody::valid_bearer,
    models::{ModelsProbeAuth, ModelsProbeResult, fetch_models},
    transport::{Cancellation, Endpoint, Timeouts, Transport},
};
use std::time::Duration;

pub struct ModelListing {
    endpoint: Endpoint,
    credential: ActivationCredential,
}

impl ModelListing {
    /// Both URLs are supplied explicitly. The listing may only target the
    /// /models sibling of the exact Chat Completions URL in the form.
    pub fn review(
        chat: &str,
        listing: &str,
        transport: ProfileSetupTransport,
        credential: ActivationCredential,
    ) -> Option<Self> {
        let base = chat.strip_suffix("/chat/completions")?;
        if listing.strip_suffix("/models")? != base {
            return None;
        }
        let parse = match transport {
            ProfileSetupTransport::PublicHttps => Endpoint::https,
            ProfileSetupTransport::LocalLoopbackAnonymous if credential.0.is_none() => {
                Endpoint::local_model_http
            }
            _ => return None,
        };
        let endpoint = parse(listing).ok()?;
        if endpoint.canonical_url().as_str() != listing
            || parse(chat).ok()?.canonical_url().as_str() != chat
            || credential.0.as_ref().is_some_and(|key| !valid_bearer(key))
        {
            return None;
        }
        Some(Self {
            endpoint,
            credential,
        })
    }

    /// Scheme, host, port and path for trusted native confirmation only.
    pub fn destination(&self) -> (&str, &str, u16, &str) {
        let url = self.endpoint.canonical_url();
        (
            url.scheme(),
            url.host_str().expect("admitted host"),
            url.port_or_known_default().expect("admitted scheme"),
            url.path(),
        )
    }

    pub fn uses_bearer(&self) -> bool {
        self.credential.0.is_some()
    }

    pub async fn fetch_after_native_approval(self) -> Option<Vec<ModelId>> {
        let client = Transport::new(Timeouts {
            connect: Duration::from_secs(5),
            idle: Duration::from_secs(8),
            overall: Duration::from_secs(12),
        })
        .ok()?;
        let key = self.credential.0.as_ref().map(|value| value.as_str());
        let auth = key.map_or(ModelsProbeAuth::Anonymous, ModelsProbeAuth::Bearer);
        match fetch_models(&client, &self.endpoint, auth, &Cancellation::new())
            .await
            .ok()?
        {
            ModelsProbeResult::Listed(mut ids) => {
                // Never return a reflected token as an identifier.
                ids.retain(|id| key.is_none_or(|secret| !id.as_str().contains(secret)));
                Some(ids)
            }
            ModelsProbeResult::UnsupportedOrEmpty { .. } => Some(Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_destination_and_fresh_credentials_only() {
        let chat = "https://api.example.com/v1/chat/completions";
        let listing = "https://api.example.com/v1/models";
        let remote = ProfileSetupTransport::PublicHttps;
        let local = ProfileSetupTransport::LocalLoopbackAnonymous;
        let key = || ActivationCredential::from_native_input(Some("fixture".into()));
        let query = ModelListing::review(chat, listing, remote, key()).unwrap();
        assert_eq!(
            query.destination(),
            ("https", "api.example.com", 443, "/v1/models")
        );
        assert!(query.uses_bearer());
        for bad in [
            "https://other.example.com/v1/models",
            "https://api.example.com/models",
            "https://api.example.com:443/v1/models",
            "https://api.example.com/v1/models?debug",
        ] {
            assert!(ModelListing::review(chat, bad, remote, key()).is_none());
        }
        let chat = "http://127.0.0.1:11434/v1/chat/completions";
        let listing = "http://127.0.0.1:11434/v1/models";
        assert!(ModelListing::review(chat, listing, local, key()).is_none());
        assert!(ModelListing::review(chat, listing, remote, key()).is_none());
        let anonymous = ActivationCredential::from_native_input(None);
        assert!(ModelListing::review(chat, listing, local, anonymous).is_some());
    }
}
