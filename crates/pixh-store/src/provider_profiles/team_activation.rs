//! One atomic metadata-only activation transaction for the bounded Team set.
//! Only the authenticated store actor calls this after separate native
//! profile setup approval. No provider transport, stored key, or worker.
use super::*;
use pixh_provider::{
    profile::{AuthenticationMode, CredentialStatus},
    registry::{
        ConfirmedProfileSetup, ProfileId, ProfileSetupTransport, ProfileSummary, ProfileVersion,
        ProviderRegistry,
    },
};

pub(crate) const MAX_TEAM_ACTIVATION_SET: usize = 6;

pub(crate) struct ActivatedSetRow {
    pub(crate) version: ProviderVersion,
    pub(crate) metadata: ApprovedProviderMetadata,
    pub(crate) transport: ProfileSetupTransport,
}
pub(crate) struct ActivatedSetCustody {
    pub(crate) revision: u64,
    pub(crate) rows: Vec<ActivatedSetRow>,
    pub(crate) registry: ProviderRegistry,
}

fn expected_mode(mode: ProfileMode) -> AuthenticationMode {
    match mode {
        ProfileMode::Anonymous => AuthenticationMode::Anonymous,
        ProfileMode::BearerRequired => AuthenticationMode::BearerRequired,
    }
}
fn expected_transport(
    metadata: &ApprovedProviderMetadata,
) -> Result<ProfileSetupTransport, StoreError> {
    match metadata.transport_eligibility() {
        ProviderTransport::PublicHttps => Ok(ProfileSetupTransport::PublicHttps),
        ProviderTransport::LocalLoopbackAnonymous => {
            Ok(ProfileSetupTransport::LocalLoopbackAnonymous)
        }
        ProviderTransport::Unavailable => Err(StoreError::InvalidInput),
    }
}

impl ActivatedSetRow {
    pub(crate) fn matches_metadata(&self, actual: &ApprovedProviderMetadata) -> bool {
        actual.protocol() == ProviderProtocol::OpenAiChatCompletions
            && actual.destination() == self.metadata.destination()
            && actual.model() == self.metadata.model()
            && actual.mode() == self.metadata.mode()
            && expected_transport(actual).is_ok_and(|transport| transport == self.transport)
    }
    pub(crate) fn matches_summary(&self, summary: &ProfileSummary) -> bool {
        summary.version.id().get() == self.version.id
            && summary.version.revision() == self.version.revision
            && summary.model.as_str() == self.metadata.model()
            && summary.credential_status
                == match self.metadata.mode() {
                    ProfileMode::Anonymous => CredentialStatus::Anonymous,
                    ProfileMode::BearerRequired => CredentialStatus::Ready,
                }
    }
}

impl ProviderCatalog<'_> {
    pub(crate) fn open_existing_team_activation(
        owner: &mut CatalogStore,
    ) -> Result<ProviderCatalog<'_>, StoreError> {
        ProviderCatalog::open_with_creation(owner, false)
    }

    pub(crate) fn record_team_profile_activation_set(
        &mut self,
        expected: u64,
        entries: Vec<(ProviderVersion, ConfirmedProfileSetup)>,
        #[cfg(test)] fail_after_profile_id: Option<u64>,
        #[cfg(not(test))] _fail_after_profile_id: Option<u64>,
    ) -> Result<ActivatedSetCustody, StoreError> {
        if self.owner.team_profile_set_lock {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !(2..=MAX_TEAM_ACTIVATION_SET).contains(&entries.len()) {
            return Err(StoreError::Bound);
        }
        #[cfg(feature = "provider-protocol-journal")]
        if self.owner.protocol_worker_claim.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let before = self.current()?;
        if before.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        let mut after = before.clone();
        after.revision = expected
            .checked_add(entries.len() as u64)
            .filter(|value| *value <= MAX_REV)
            .ok_or(StoreError::Bound)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut activated = Vec::with_capacity(entries.len());
        let mut registries = Vec::with_capacity(entries.len());
        // All input/destination/key validation and new registry construction
        // happen before the first database write. Each approval is consumed.
        for (old, confirmation) in entries {
            if !seen.insert(old.id) {
                return Err(StoreError::InvalidInput);
            }
            let metadata = Self::enabled_metadata_from(before.clone(), old)?;
            let display = confirmation.display();
            let transport = expected_transport(&metadata)?;
            if display.canonical_destination() != metadata.destination()
                || display.model() != metadata.model()
                || display.mode() != expected_mode(metadata.mode())
                || display.transport() != transport
            {
                return Err(StoreError::RequestConflict);
            }
            let next = ProviderVersion {
                id: old.id,
                revision: old
                    .revision
                    .checked_add(1)
                    .filter(|value| *value <= MAX_REV)
                    .ok_or(StoreError::Bound)?,
            };
            let version = ProfileVersion::new(
                ProfileId::from_raw(next.id).map_err(|_| StoreError::InvalidInput)?,
                next.revision,
            )
            .map_err(|_| StoreError::InvalidInput)?;
            let (approved, credential) = confirmation.into_activation_parts();
            let registry =
                ProviderRegistry::from_persisted_activation(version, approved, credential)
                    .map_err(|_| StoreError::InvalidInput)?;
            let fact = ActivatedSetRow {
                version: next,
                metadata,
                transport,
            };
            if !registry
                .summary(version.id())
                .is_ok_and(|summary| fact.matches_summary(&summary))
            {
                return Err(StoreError::RequestConflict);
            }
            let row = after
                .rows
                .iter_mut()
                .find(|row| row.summary.version == old)
                .ok_or(StoreError::CorruptState)?;
            row.summary.version = next;
            activated.push(fact);
            registries.push(registry);
        }
        let registry = ProviderRegistry::compose_persisted_team_profiles(registries)
            .map_err(|_| StoreError::InvalidInput)?;
        after.validate(&self.owner.state)?;
        let result = (|| -> Result<(), StoreError> {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if read_state(&tx, &self.owner.state)? != before {
                return Err(StoreError::RevisionConflict);
            }
            for fact in &activated {
                let changed = tx.execute(
                    "UPDATE provider_profiles SET revision=?1 WHERE id=?2 AND revision=?3 AND state=?4",
                    params![
                        fact.version.revision as i64,
                        fact.version.id as i64,
                        (fact.version.revision-1) as i64,
                        ProfileState::Enabled.code()
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::RevisionConflict);
                }
                #[cfg(test)]
                if fail_after_profile_id == Some(fact.version.id) {
                    return Err(StoreError::Unavailable);
                }
            }
            let changed = tx.execute(
                "UPDATE provider_meta SET revision=?1,digest=?2 WHERE singleton=1 AND revision=?3 AND high_water=?4 AND legacy_floor=?5",
                params![after.revision as i64,&after.digest()[..],before.revision as i64,before.high_water as i64,before.legacy_floor as i64],
            )?;
            if changed != 1 || read_state(&tx, &self.owner.state)? != after {
                return Err(StoreError::CorruptState);
            }
            tx.commit().map_err(|_| StoreError::OutcomeUnknown)
        })();
        if !self.conn.is_autocommit() || matches!(result, Err(StoreError::OutcomeUnknown)) {
            self.poisoned = true;
            self.owner.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        result?;
        match self.current() {
            Ok(actual) if actual == after => Ok(ActivatedSetCustody {
                revision: after.revision,
                rows: activated,
                registry,
            }),
            _ => {
                self.poisoned = true;
                self.owner.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }
}
