//! Move-only exact worker claim on the already activated Team profile set.
//! This phase only permits verified scoped readback. It does not admit or
//! dispatch any task, and cannot be released by a dropped token.
use super::*;
use crate::provider_profiles::team_activation::ActivatedSetRow;
use pixh_provider::registry::{
    ProviderRegistry, TeamProfileSetRegistryWitness, execution::PreparedExecution,
};

pub(in crate::service) struct ClaimFacts {
    actor: Arc<()>,
    slot: Arc<()>,
    scope: pixh_team::Scope,
    catalog_revision: u64,
    rows: Vec<ActivatedSetRow>,
    summaries: Vec<ProfileSummary>,
    registry_witness: TeamProfileSetRegistryWitness,
}

pub struct TeamProfileSetWorkerClaim(Arc<ClaimFacts>);
#[derive(Clone)]
pub struct TeamProfileSetReadWitness(Arc<ClaimFacts>);
impl TeamProfileSetReadWitness {
    #[cfg(feature = "team-profile-set-mixed-wave")]
    pub(in crate::service) fn same_claim(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    /// Pure comparison, not an actor admission or live claim verification.
    pub fn matches_registry(&self, registry: &ProviderRegistry) -> bool {
        self.0.registry_witness.matches_registry(registry)
    }
    pub fn matches_prepared(&self, prepared: &PreparedExecution) -> bool {
        prepared.matches_team_profile_set(&self.0.registry_witness)
    }
}
impl TeamProfileSetWorkerClaim {
    pub fn witness(&self) -> TeamProfileSetReadWitness {
        TeamProfileSetReadWitness(self.0.clone())
    }
}
pub struct ClaimedTeamProfileSet {
    claim: TeamProfileSetWorkerClaim,
    registry: ProviderRegistry,
}
impl ClaimedTeamProfileSet {
    /// Trusted native worker startup consumes both owned halves. No raw
    /// key or constructor for the claim, no renderer serialization.
    pub fn into_worker_parts(self) -> (TeamProfileSetWorkerClaim, ProviderRegistry) {
        (self.claim, self.registry)
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TeamProfileSetReadback {
    pub scope: pixh_team::Scope,
    pub revision: u64,
    pub catalog_revision: u64,
    pub profiles: Vec<ProfileSummary>,
    pub transports: Vec<(ProviderVersion, ProfileSetupTransport)>,
}

pub(in crate::service) enum WorkerMessage {
    Claim(
        TeamProfileSetActivation,
        SyncSender<Result<ClaimedTeamProfileSet, StoreError>>,
    ),
    Read(
        TeamProfileSetReadWitness,
        pixh_team::Scope,
        u64,
        SyncSender<Result<TeamProfileSetReadback, StoreError>>,
    ),
    Release {
        claim: TeamProfileSetWorkerClaim,
        preview: SyncSender<Result<(), StoreError>>,
        ack: Receiver<()>,
        finished: SyncSender<Result<(), StoreError>>,
    },
}
impl HostService {
    fn claim_team_profile_set(
        &mut self,
        auth: &HostAuthority,
        receipt: TeamProfileSetActivation,
    ) -> Result<ClaimedTeamProfileSet, StoreError> {
        if self.active_team_profile_set.is_some() || !self.store.team_profile_set_lock {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let receipt = self.verify_team_profile_set(auth, receipt)?;
        let summaries = receipt.profiles();
        let TeamProfileSetActivation {
            actor,
            slot,
            scope,
            custody,
            ..
        } = receipt;
        let ActivatedSetCustody {
            revision,
            rows,
            registry,
        } = custody;
        let registry_witness = registry
            .team_profile_set_registry_witness()
            .map_err(|_| StoreError::CorruptState)?;
        let facts = Arc::new(ClaimFacts {
            actor,
            slot,
            scope,
            catalog_revision: revision,
            rows,
            summaries,
            registry_witness,
        });
        self.active_team_profile_set = Some(facts.clone());
        Ok(ClaimedTeamProfileSet {
            claim: TeamProfileSetWorkerClaim(facts),
            registry,
        })
    }

    // Exact claimed authority for one planned profile, including while
    // this claim's own fenced wave has unresolved runs. Caller is the
    // separately typed wave admission/settlement path, never generic IPC.
    #[cfg(feature = "team-profile-set-mixed-wave")]
    pub(in crate::service) fn verify_team_set_wave_target(
        &self,
        auth: &HostAuthority,
        witness: &TeamProfileSetReadWitness,
        scope: pixh_team::Scope,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<(), StoreError> {
        self.team_authority(auth)?;
        self.model_runtime_authority(auth)?;
        let fact = &witness.0;
        if !self.store.team_profile_set_lock
            || !Arc::ptr_eq(&self.identity, &fact.actor)
            || !self
                .pending_team_profile_set
                .as_ref()
                .is_some_and(|slot| Arc::ptr_eq(slot, &fact.slot))
            || !self
                .active_team_profile_set
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, fact))
        {
            return Err(StoreError::Unauthorized);
        }
        if scope != fact.scope
            || self.store.state.selected != Some(scope.workspace)
            || self.store.state.revision != expected
            || self.store.head.revision != expected
            || metadata(&self.store.conn)? != self.store.head
        {
            return Err(StoreError::RevisionConflict);
        }
        let desk = self
            .store
            .state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.epoch() != scope.epoch {
            return Err(StoreError::InvalidInput);
        }
        let row = fact
            .rows
            .iter()
            .find(|row| row.version == version)
            .ok_or(StoreError::Unauthorized)?;
        let actual = self.actor_enabled_provider_metadata(auth, fact.catalog_revision, version)?;
        if !row.matches_metadata(&actual)
            || !fact
                .summaries
                .iter()
                .any(|summary| row.matches_summary(summary))
        {
            return Err(StoreError::RequestConflict);
        }
        Ok(())
    }

    pub(in crate::service) fn read_team_profile_set(
        &self,
        auth: &HostAuthority,
        witness: &TeamProfileSetReadWitness,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<TeamProfileSetReadback, StoreError> {
        self.verify_authority(auth)?;
        let fact = &witness.0;
        if !self.store.team_profile_set_lock
            || !Arc::ptr_eq(&self.identity, &fact.actor)
            || !self
                .pending_team_profile_set
                .as_ref()
                .is_some_and(|slot| Arc::ptr_eq(slot, &fact.slot))
            || !self
                .active_team_profile_set
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, fact))
        {
            return Err(StoreError::Unauthorized);
        }
        if scope != fact.scope {
            return Err(StoreError::RequestConflict);
        }
        self.team_profile_set_guard(auth, scope, expected)?;
        for row in &fact.rows {
            let current =
                self.actor_enabled_provider_metadata(auth, fact.catalog_revision, row.version)?;
            if !row.matches_metadata(&current)
                || !fact
                    .summaries
                    .iter()
                    .any(|summary| row.matches_summary(summary))
            {
                return Err(StoreError::RequestConflict);
            }
        }
        let mut transports = fact
            .rows
            .iter()
            .map(|row| (row.version, row.transport))
            .collect::<Vec<_>>();
        transports.sort_by_key(|(version, _)| version.id);
        Ok(TeamProfileSetReadback {
            scope,
            revision: expected,
            catalog_revision: fact.catalog_revision,
            profiles: fact.summaries.clone(),
            transports,
        })
    }

    pub(super) fn handle_team_profile_set_worker_message(
        &mut self,
        auth: &HostAuthority,
        message: WorkerMessage,
    ) {
        match message {
            WorkerMessage::Claim(receipt, reply) => {
                let result = self.claim_team_profile_set(auth, receipt);
                let claimed = result.is_ok();
                if reply.send(result).is_err() && claimed {
                    self.store.poisoned = true;
                }
            }
            WorkerMessage::Read(witness, scope, expected, reply) => {
                let _ = reply.send(self.read_team_profile_set(auth, &witness, scope, expected));
            }
            WorkerMessage::Release {
                claim,
                preview,
                ack,
                finished,
            } => {
                let witness = claim.witness();
                let result = self
                    .read_team_profile_set(auth, &witness, claim.0.scope, self.store.state.revision)
                    .map(|_| ());
                let valid = result.is_ok();
                if preview.send(result).is_err() || !valid {
                    return;
                }
                // Only the native guard after real join receives this
                // exact confirmed release view. Lost/dropped ACK retains
                // the claim; no unbounded actor wait or auto-unlock.
                if ack.recv_timeout(REPLY_WAIT).is_err() {
                    return;
                }
                self.active_team_profile_set = None;
                self.pending_team_profile_set = None;
                self.store.team_profile_set_lock = false;
                if finished.send(Ok(())).is_err() {
                    self.active_team_profile_set = Some(claim.0.clone());
                    self.pending_team_profile_set = Some(claim.0.slot.clone());
                    self.store.team_profile_set_lock = true;
                    self.store.poisoned = true;
                }
            }
        }
    }
}
impl CatalogActor {
    pub fn claim_team_profile_set_worker(
        &self,
        receipt: TeamProfileSetActivation,
    ) -> Result<ClaimedTeamProfileSet, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamProfileSet(Box::new(
            TeamProfileSetMessage::Worker(Box::new(WorkerMessage::Claim(receipt, tx))),
        )))?;
        receive(rx)
    }
    pub fn read_claimed_team_profile_set(
        &self,
        witness: &TeamProfileSetReadWitness,
        scope: pixh_team::Scope,
        expected: u64,
    ) -> Result<TeamProfileSetReadback, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamProfileSet(Box::new(
            TeamProfileSetMessage::Worker(Box::new(WorkerMessage::Read(
                witness.clone(),
                scope,
                expected,
                tx,
            ))),
        )))?;
        receive(rx)
    }
    pub fn release_team_profile_set_worker_after_join(
        &self,
        claim: TeamProfileSetWorkerClaim,
    ) -> Result<(), StoreError> {
        let (preview, preview_rx) = mpsc::sync_channel(1);
        let (ack, ack_rx) = mpsc::sync_channel(1);
        let (finished, finished_rx) = mpsc::sync_channel(1);
        self.send(Message::TeamProfileSet(Box::new(
            TeamProfileSetMessage::Worker(Box::new(WorkerMessage::Release {
                claim,
                preview,
                ack: ack_rx,
                finished,
            })),
        )))?;
        receive(preview_rx)?;
        ack.send(()).map_err(|_| StoreError::OutcomeUnknown)?;
        receive(finished_rx)
    }
}
