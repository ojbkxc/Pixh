//! Explicit bounded native team registry custody composition. This module
//! grants no durable actor activation or dispatch permission: the native
//! owner must independently verify the actual activation transaction and
//! exact profile metadata for every row before retaining this registry.
use super::*;

const MAX_TEAM_PROFILE_SET: usize = 6;

impl ProviderRegistry {
    /// Consume two through six independently prepared immutable single
    /// profile generations. No key export, entry cloning, mutation of
    /// either source, or reuse of its consent/dispatch incarnation.
    ///
    /// This is a pure custody boundary, not proof of a durable activation
    /// receipt. No runtime or renderer route invokes it by default.
    pub fn compose_persisted_team_profiles(registries: Vec<Self>) -> Result<Self, RegistryError> {
        if !(2..=MAX_TEAM_PROFILE_SET).contains(&registries.len()) {
            return Err(RegistryError::Capacity);
        }
        let mut entries = BTreeMap::new();
        for registry in registries {
            if !registry.configuration_locked || registry.entries.len() != 1 {
                return Err(RegistryError::ConfigurationLocked);
            }
            for (id, entry) in registry.entries {
                if entry.version.id() != id || entries.insert(id, entry).is_some() {
                    return Err(RegistryError::InvalidIdentity);
                }
            }
        }
        let next_id = entries
            .last_key_value()
            .ok_or(RegistryError::InvalidIdentity)?
            .0
            .get()
            .checked_add(1)
            .ok_or(RegistryError::IdentifierExhausted)?;
        Ok(Self {
            incarnation: Arc::new(()),
            configuration_locked: true,
            next_id,
            entries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        registry::execution::{DispatchConsentChallenge, ExecutionErrorKind},
        transport::Delivery,
    };
    use serde_json::json;

    fn generation(
        id: u64,
        model: &str,
        destination: &str,
        mode: AuthenticationMode,
    ) -> ProviderRegistry {
        let endpoint = if mode == AuthenticationMode::BearerRequired {
            Endpoint::https(destination).unwrap()
        } else {
            Endpoint::loopback_http(destination).unwrap()
        };
        ProviderRegistry::from_persisted_activation(
            ProfileVersion::new(ProfileId::from_raw(id).unwrap(), 3).unwrap(),
            ApprovedProfile::confirmed_by_host(endpoint, ModelId::new(model).unwrap(), mode),
            ActivationCredential::from_native_input(
                (mode == AuthenticationMode::BearerRequired).then(|| "synthetic-team-key".into()),
            ),
        )
        .unwrap()
    }

    fn local(id: u64) -> ProviderRegistry {
        generation(
            id,
            "local-fixture",
            "http://127.0.0.1:12345/v1/chat/completions",
            AuthenticationMode::Anonymous,
        )
    }

    fn challenge(
        registry: &ProviderRegistry,
        summary: &ProfileSummary,
    ) -> DispatchConsentChallenge {
        registry.dispatch_consent_challenge(
            summary.version,
            [1; 32],
            summary.model.clone(),
            json!({"model":summary.model.as_str(),"stream":true,"n":1,"messages":[{"role":"user","content":"synthetic team task"}]}),
        ).unwrap()
    }

    #[test]
    fn bounded_persisted_set_keeps_exact_distinct_routes_and_invalidates_old_authorizations() {
        let first = local(3);
        let second = generation(
            7,
            "remote-fixture",
            "https://fixture.invalid/v1/chat/completions",
            AuthenticationMode::BearerRequired,
        );
        let one = first.list().pop().unwrap();
        let two = second.list().pop().unwrap();
        let stale = challenge(&first, &one);
        let old_prepared = second
            .confirm_dispatch_by_host(challenge(&second, &two))
            .unwrap();
        let mut set =
            ProviderRegistry::compose_persisted_team_profiles(vec![second, first]).unwrap();
        assert_eq!(set.list(), vec![one.clone(), two.clone()]);
        assert!(!old_prepared.belongs_to(&set));
        let error = set.dispatch_consent_view(&stale).err().unwrap();
        assert_eq!(
            error.kind,
            ExecutionErrorKind::Registry(RegistryError::WrongRegistry)
        );
        assert_eq!(error.delivery, Delivery::NotAttempted);
        let one_prompt = challenge(&set, &one);
        let two_prompt = challenge(&set, &two);
        let a = set.dispatch_consent_view(&one_prompt).unwrap();
        let b = set.dispatch_consent_view(&two_prompt).unwrap();
        assert_eq!(
            (a.scheme(), a.host(), a.port(), a.model().as_str()),
            ("http", "127.0.0.1", 12345, "local-fixture")
        );
        assert_eq!(
            (b.scheme(), b.host(), b.port(), b.model().as_str()),
            ("https", "fixture.invalid", 443, "remote-fixture")
        );
        assert_eq!(a.profile_version(), one.version);
        assert_eq!(b.profile_version(), two.version);
        assert_eq!(a.credential_status(), CredentialStatus::Anonymous);
        assert_eq!(b.credential_status(), CredentialStatus::Ready);
        assert_ne!(a.request_sha256(), b.request_sha256());
        let one_fresh = set.confirm_dispatch_by_host(one_prompt).unwrap();
        let two_fresh = set.confirm_dispatch_by_host(two_prompt).unwrap();
        assert!(one_fresh.belongs_to(&set) && two_fresh.belongs_to(&set));
        assert_eq!(one_fresh.profile_version(), one.version);
        assert_eq!(two_fresh.profile_version(), two.version);
        assert_eq!(
            set.clear_bearer(set.confirmed_approval(two.version, Operation::ClearBearer)),
            Err(RegistryError::ConfigurationLocked)
        );
        // No actual transport attempted in this pure custody test.
    }

    #[test]
    fn duplicate_ephemeral_nested_and_out_of_bound_sets_refuse() {
        assert_eq!(
            ProviderRegistry::compose_persisted_team_profiles(vec![]).err(),
            Some(RegistryError::Capacity)
        );
        assert_eq!(
            ProviderRegistry::compose_persisted_team_profiles(vec![local(1)]).err(),
            Some(RegistryError::Capacity)
        );
        assert_eq!(
            ProviderRegistry::compose_persisted_team_profiles((1..=7).map(local).collect()).err(),
            Some(RegistryError::Capacity)
        );
        assert_eq!(
            ProviderRegistry::compose_persisted_team_profiles(vec![local(1), local(1)]).err(),
            Some(RegistryError::InvalidIdentity)
        );
        assert_eq!(
            ProviderRegistry::compose_persisted_team_profiles(vec![
                local(1),
                ProviderRegistry::new()
            ])
            .err(),
            Some(RegistryError::ConfigurationLocked)
        );
        let nested =
            ProviderRegistry::compose_persisted_team_profiles(vec![local(1), local(2)]).unwrap();
        assert_eq!(
            ProviderRegistry::compose_persisted_team_profiles(vec![nested, local(3)]).err(),
            Some(RegistryError::ConfigurationLocked)
        );
        let full = ProviderRegistry::compose_persisted_team_profiles((1..=6).map(local).collect())
            .unwrap();
        assert_eq!(full.list().len(), 6);
    }
}
