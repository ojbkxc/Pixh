//! Explicit non-default native wave admission foundation. Same CatalogActor,
//! old queue/arm/settlement records and sole allocator. No provider poll,
//! renderer command, automatic dependency dispatch or replay in this module.
use super::*;
use pixh_provider::registry::execution::{
    CompletionEvidence, PreparedCompletionWitness, PreparedExecution,
};

const MAX_WAVE: usize = 6;

enum WaveProfileAuthority {
    Single,
    #[cfg(feature = "team-profile-set-mixed-wave")]
    Set(TeamProfileSetReadWitness),
}

#[cfg(feature = "team-profile-set-mixed-wave")]
pub struct TeamMixedWaveAdmission {
    inner: TeamWaveAdmission,
    catalog_revision: u64,
    profiles: Vec<ProviderVersion>,
}
#[cfg(feature = "team-profile-set-mixed-wave")]
impl TeamMixedWaveAdmission {
    pub fn revision(&self) -> u64 {
        self.inner.revision()
    }
    pub fn catalog_revision(&self) -> u64 {
        self.catalog_revision
    }
    pub fn profiles(&self) -> &[ProviderVersion] {
        &self.profiles
    }
    pub fn into_arms(self) -> Vec<TeamWaveArm> {
        self.inner.into_arms()
    }
}

pub struct TeamWaveEntry {
    pub task: pixh_team::TaskId,
    pub configured: TeamMemberProfileBinding,
    pub prepared: PreparedExecution,
}

pub struct TeamWaveAdmission {
    revision: u64,
    arms: Vec<TeamWaveArm>,
}
impl TeamWaveAdmission {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn into_arms(self) -> Vec<TeamWaveArm> {
        self.arms
    }
}

// Move-only: the original provider-owned preparation can be consumed only by
// the trusted native worker after receiving the full admitted wave.
pub struct TeamWaveArm {
    token: WaveToken,
    receipt: CommitReceipt,
    prepared: PreparedExecution,
}
impl TeamWaveArm {
    pub fn target(&self) -> TeamFencedTarget {
        self.token.target
    }
    pub fn revision(&self) -> u64 {
        self.receipt.revision
    }
    pub fn into_dispatch(self) -> (TeamWaveDispatchTicket, PreparedExecution) {
        (TeamWaveDispatchTicket { token: self.token }, self.prepared)
    }
}

pub struct TeamWaveDispatchTicket {
    token: WaveToken,
}
/// Read-only proof of the exact actor-minted ticket, never a settlement
/// authority or constructor. A later claim/run must not reuse it.
#[cfg(feature = "team-profile-set-mixed-wave")]
pub struct TeamMixedWavePollWitness(WaveToken);
impl TeamWaveDispatchTicket {
    #[cfg(feature = "team-profile-set-mixed-wave")]
    pub fn mixed_poll_witness(&self) -> TeamMixedWavePollWitness {
        TeamMixedWavePollWitness(self.token.retained())
    }
    pub fn target(&self) -> TeamFencedTarget {
        self.token.target
    }
}

pub(super) struct WaveLiveTarget {
    target: TeamFencedTarget,
    witness: PreparedCompletionWitness,
}
pub(super) enum WaveSettlement {
    Cancel,
    Unknown,
    Complete(Box<CompletionEvidence>),
}

pub(super) struct WaveToken {
    actor: Arc<()>,
    wave: Arc<()>,
    target: TeamFencedTarget,
}
impl WaveToken {
    fn retained(&self) -> Self {
        Self {
            actor: self.actor.clone(),
            wave: self.wave.clone(),
            target: self.target,
        }
    }
}

struct Planned {
    task: TeamTaskExpectation,
    selection: ModelSelection,
    request_sha256: [u8; 32],
    prepared: PreparedExecution,
    expected: u64,
    binding: TeamExecutionBinding,
    #[cfg(feature = "team-profile-set-mixed-wave")]
    queue: team_dispatch::QueueRecord,
    arm: TeamArmRecord,
    target: TeamFencedTarget,
}

impl HostService {
    // Never reuse ordinary_team_storage: that predicate deliberately admits
    // ProjectInitial for readback. Wave dispatch is only ordinary v5 or the
    // separately approved v7 Team compatibility custody, never ProjectInitial,
    // Local, Model, a synthetic fixture or a future schema.
    fn team_wave_storage_supported(&self, version: i64) -> bool {
        if version == TEAM_QUEUE_VERSION {
            return true;
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
        {
            version == PRODUCT_TOOL_VERSION && self.store.compatible_v7_team()
        }
        #[cfg(not(all(target_os = "linux", feature = "project-storage-ordinary-team")))]
        {
            false
        }
    }
    pub(super) fn team_wave_supported(
        &self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<bool, StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if self.store.state.revision != expected
            || self.store.head.revision != expected
            || metadata(&self.store.conn)? != self.store.head
        {
            return Err(StoreError::RevisionConflict);
        }
        Ok(self.team_wave_storage_supported(schema_version(&self.store.conn)?))
    }

    pub(super) fn admit_team_wave(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        entries: Vec<TeamWaveEntry>,
    ) -> Result<TeamWaveAdmission, StoreError> {
        self.admit_team_wave_internal(auth, scope, expected, entries, None)
    }

    pub(super) fn admit_team_wave_internal(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        entries: Vec<TeamWaveEntry>,
        #[cfg(test)] fail_after: Option<usize>,
        #[cfg(not(test))] _fail_after: Option<usize>,
    ) -> Result<TeamWaveAdmission, StoreError> {
        #[cfg(not(test))]
        let fail_after = None;
        self.admit_team_wave_core(
            auth,
            scope,
            expected,
            entries,
            fail_after,
            WaveProfileAuthority::Single,
        )
    }

    #[cfg(feature = "team-profile-set-mixed-wave")]
    pub(super) fn admit_mixed_team_wave(
        &mut self,
        auth: &HostAuthority,
        witness: TeamProfileSetReadWitness,
        scope: pixh_team::Scope,
        expected: u64,
        entries: Vec<TeamWaveEntry>,
    ) -> Result<TeamMixedWaveAdmission, StoreError> {
        let checked = self.read_team_profile_set(auth, &witness, scope, expected)?;
        let profiles = entries
            .iter()
            .map(|entry| entry.configured.profile)
            .collect();
        let inner = self.admit_team_wave_core(
            auth,
            scope,
            expected,
            entries,
            None,
            WaveProfileAuthority::Set(witness),
        )?;
        Ok(TeamMixedWaveAdmission {
            inner,
            catalog_revision: checked.catalog_revision,
            profiles,
        })
    }

    fn admit_team_wave_core(
        &mut self,
        auth: &HostAuthority,
        scope: pixh_team::Scope,
        expected: u64,
        entries: Vec<TeamWaveEntry>,
        #[cfg(test)] fail_after: Option<usize>,
        #[cfg(not(test))] _fail_after: Option<usize>,
        authority: WaveProfileAuthority,
    ) -> Result<TeamWaveAdmission, StoreError> {
        self.team_authority(auth)?;
        #[cfg(feature = "team-profile-set-activation")]
        if self.store.team_profile_set_lock && matches!(&authority, WaveProfileAuthority::Single) {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.model_runtime_authority(auth)?;
        if !self.team_execution_enabled
            || self.live_team_target.is_some()
            || !self.team_wave_storage_supported(schema_version(&self.store.conn)?)
            || entries.is_empty()
            || entries.len() > MAX_WAVE
            || self.store.state.desks.values().any(|desk| {
                desk.workspace
                    .list()
                    .any(|run| run.phase != RunPhase::Closed)
            })
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let snapshot = self.team_read(auth, scope, expected)?;
        let profiles = self.team_member_profiles(auth, scope, expected)?;
        let single_profile = entries[0].configured.profile;
        let profile_catalog_revision = entries[0].configured.provider_catalog_revision;
        let single_metadata =
            self.actor_enabled_provider_metadata(auth, profile_catalog_revision, single_profile)?;
        #[cfg(feature = "team-profile-set-mixed-wave")]
        let set_witness = match &authority {
            WaveProfileAuthority::Single => None,
            WaveProfileAuthority::Set(witness) => {
                let checked = self.read_team_profile_set(auth, witness, scope, expected)?;
                if checked.catalog_revision != profile_catalog_revision {
                    return Err(StoreError::RequestConflict);
                }
                Some(witness.clone())
            }
        };
        let mut ids = std::collections::BTreeSet::new();
        let mut plans = Vec::with_capacity(entries.len());
        // Preflight every exact existing record on a cloned authoritative
        // projection before the first write. Queue/arm proposals do not use
        // the request ID to generate state: the sole real store allocates IDs.
        let preflight_id = RequestId::new(1).ok_or(StoreError::CorruptState)?;
        let mut simulation = self.store.state.clone();
        for entry in entries {
            #[cfg(feature = "team-profile-set-mixed-wave")]
            let mixed_metadata;
            let (profile, metadata) = match &authority {
                WaveProfileAuthority::Single => (single_profile, &single_metadata),
                #[cfg(feature = "team-profile-set-mixed-wave")]
                WaveProfileAuthority::Set(witness) => {
                    let profile = entry.configured.profile;
                    if !witness.matches_prepared(&entry.prepared) {
                        return Err(StoreError::Unauthorized);
                    }
                    self.verify_team_set_wave_target(auth, witness, scope, expected, profile)?;
                    mixed_metadata = self.actor_enabled_provider_metadata(
                        auth,
                        profile_catalog_revision,
                        profile,
                    )?;
                    (profile, &mixed_metadata)
                }
            };
            if !ids.insert(entry.task)
                || entry.configured.scope != scope
                || entry.configured.profile != profile
                || entry.configured.provider_catalog_revision != profile_catalog_revision
                || entry.configured.model != metadata.model()
                || !profiles.contains(&entry.configured)
            {
                return Err(StoreError::RequestConflict);
            }
            let context = team_dispatch::team_request_context(
                &snapshot,
                scope,
                entry.task,
                expected,
                |id| self.team_execution_read_owned(auth, scope, expected, id),
            )?;
            if context.task.member != entry.configured.member
                || context.task.member_revision != entry.configured.member_revision
                || entry.prepared.profile_version().id().get() != profile.id
                || entry.prepared.profile_version().revision() != profile.revision
                || entry.prepared.model().as_str() != metadata.model()
                || entry.prepared.context_sha256() != context.digest
            {
                return Err(StoreError::RequestConflict);
            }
            let request = serde_json::json!({"model":metadata.model(),"stream":true,"n":1,
                "messages":[{"role":"user","content":context.text}]});
            let bytes = serde_json::to_vec(&request).map_err(|_| StoreError::Bound)?;
            let request_sha256: [u8; 32] = Sha256::digest(bytes).into();
            if request_sha256 != entry.prepared.request_sha256() {
                return Err(StoreError::RequestConflict);
            }
            let selection = ModelSelection {
                profile_id: profile.id,
                profile_revision: profile.revision,
                model: metadata.model().to_owned(),
                context_sha256: context.digest,
            };
            let stage_revision = simulation.revision;
            let record = simulation.team_queue_record(
                stage_revision,
                context.task.clone(),
                selection.clone(),
                request_sha256,
            )?;
            let Record::TeamQueue(write) = &record else {
                return Err(StoreError::CorruptState);
            };
            let binding = write.binding.clone();
            #[cfg(feature = "team-profile-set-mixed-wave")]
            let queue = write.clone();
            let queued = simulation.propose(preflight_id, &record)?;
            if !queued.changed || queued.intent.is_some() {
                return Err(StoreError::CorruptState);
            }
            simulation = queued.next;
            let desk = simulation
                .desks
                .get(&scope.workspace)
                .ok_or(StoreError::CorruptState)?;
            let arm = TeamArmRecord {
                key: binding.key,
                task: binding.task.task,
                approval_revision: simulation.revision,
                workspace_revision: desk.workspace.revision(),
                selection_sha256: binding.selection_sha256(),
                request_sha256: binding.request_sha256,
            };
            let armed = simulation.propose(preflight_id, &Record::TeamArm(arm))?;
            let Some(Intent::Launch { key, fence }) = armed.intent else {
                return Err(StoreError::CorruptState);
            };
            if !armed.changed || key != binding.key {
                return Err(StoreError::CorruptState);
            }
            let target = TeamFencedTarget::from_binding(&binding, fence);
            simulation = armed.next;
            plans.push(Planned {
                task: context.task,
                selection,
                request_sha256,
                prepared: entry.prepared,
                expected: stage_revision,
                binding,
                #[cfg(feature = "team-profile-set-mixed-wave")]
                queue,
                arm,
                target,
            });
        }
        // Actual old records, serialized by the same actor. A partial failure
        // deliberately releases no launch/prepared receipts to the worker.
        // Existing prior-startup cohort recovers any durable partial arms.
        let wave = Arc::new(());
        let result: Result<_, StoreError> = (|| {
            let mut targets = BTreeMap::new();
            let mut arms = Vec::with_capacity(plans.len());
            for plan in plans {
                #[cfg(feature = "team-profile-set-mixed-wave")]
                let (queued, binding) = if set_witness.is_some() {
                    let queued = self.store.execute_verified_team_set_record(
                        plan.expected,
                        TeamSetJournalRecord::Queue(plan.queue),
                    )?;
                    let binding = self
                        .team_queue_read_owned(
                            auth,
                            scope,
                            queued.revision,
                            plan.binding.task.task,
                        )?
                        .ok_or(StoreError::CorruptState)?;
                    if queued.disposition != Disposition::Committed || queued.intent.is_some() {
                        return Err(StoreError::CorruptState);
                    }
                    (queued, binding)
                } else {
                    self.team_queue_owned(
                        auth,
                        plan.expected,
                        plan.task,
                        plan.selection,
                        plan.request_sha256,
                    )?
                };
                #[cfg(not(feature = "team-profile-set-mixed-wave"))]
                let (queued, binding) = self.team_queue_owned(
                    auth,
                    plan.expected,
                    plan.task,
                    plan.selection,
                    plan.request_sha256,
                )?;
                if binding != plan.binding || queued.revision != plan.arm.approval_revision {
                    return Err(StoreError::CorruptState);
                }
                #[cfg(feature = "team-profile-set-mixed-wave")]
                let receipt = if set_witness.is_some() {
                    let receipt = self.store.execute_verified_team_set_record(
                        queued.revision,
                        TeamSetJournalRecord::Arm(plan.arm),
                    )?;
                    if receipt.disposition != Disposition::Committed
                        || queued.revision.checked_add(1) != Some(receipt.revision)
                    {
                        return Err(StoreError::CorruptState);
                    }
                    receipt
                } else {
                    self.team_arm_owned(queued.revision, plan.arm)?
                };
                #[cfg(not(feature = "team-profile-set-mixed-wave"))]
                let receipt = self.team_arm_owned(queued.revision, plan.arm)?;
                if receipt.intent
                    != Some(Intent::Launch {
                        key: plan.target.key,
                        fence: plan.target.fence,
                    })
                    || targets
                        .insert(
                            plan.target.key,
                            WaveLiveTarget {
                                target: plan.target,
                                witness: plan.prepared.completion_witness(),
                            },
                        )
                        .is_some()
                {
                    return Err(StoreError::CorruptState);
                }
                arms.push(TeamWaveArm {
                    token: WaveToken {
                        actor: self.identity.clone(),
                        wave: wave.clone(),
                        target: plan.target,
                    },
                    receipt,
                    prepared: plan.prepared,
                });
                #[cfg(test)]
                if fail_after == Some(arms.len()) {
                    return Err(StoreError::OutcomeUnknown);
                }
            }
            let (durable, head) = reconstruct(&self.store.conn)?;
            if durable != simulation || durable != self.store.state || head != self.store.head {
                return Err(StoreError::CorruptState);
            }
            for arm in &arms {
                let current = self
                    .team_execution_read_owned(
                        auth,
                        scope,
                        durable.revision,
                        arm.token.target.task,
                    )?
                    .ok_or(StoreError::CorruptState)?;
                if current.binding.key != arm.token.target.key
                    || current.run.phase != RunPhase::DispatchUncertain
                    || current.run.fence != Some(arm.token.target.fence)
                    || current.run.cancel_requested
                    || current.result.is_some()
                {
                    return Err(StoreError::CorruptState);
                }
            }
            self.live_team_target = LiveTeamTargets::Wave {
                identity: wave,
                targets,
                #[cfg(feature = "team-profile-set-mixed-wave")]
                set_witness,
            };
            Ok(TeamWaveAdmission {
                revision: durable.revision,
                arms,
            })
        })();
        result.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })
    }

    /// Read the exact active mixed-set arm immediately before a provider
    /// poll. No new permission, mutation, settlement or launch intent.
    #[cfg(feature = "team-profile-set-mixed-wave")]
    pub(super) fn verify_mixed_wave_poll(
        &self,
        auth: &HostAuthority,
        witness: &TeamProfileSetReadWitness,
        token: WaveToken,
        expected: u64,
    ) -> Result<TeamExecutionReadback, StoreError> {
        self.team_authority(auth)?;
        self.model_runtime_authority(auth)?;
        let LiveTeamTargets::Wave {
            identity,
            targets,
            set_witness: Some(active),
        } = &self.live_team_target
        else {
            return Err(StoreError::Unauthorized);
        };
        if !active.same_claim(witness)
            || !Arc::ptr_eq(&token.actor, &self.identity)
            || !Arc::ptr_eq(&token.wave, identity)
            || targets.get(&token.target.key).map(|row| row.target) != Some(token.target)
        {
            return Err(StoreError::Unauthorized);
        }
        let target = token.target;
        let scope = pixh_team::Scope {
            workspace: target.key.workspace,
            epoch: target.key.epoch,
        };
        let current = self
            .team_execution_read_owned(auth, scope, expected, target.task)?
            .ok_or(StoreError::InvalidInput)?;
        if current.revision != expected
            || current.run.phase != RunPhase::DispatchUncertain
            || current.run.fence != Some(target.fence)
            || current.run.cancel_requested
            || current.binding.key != target.key
            || current.binding.selection_sha256() != target.selection_sha256
            || current.binding.request_sha256 != target.request_sha256
            || current.result.is_some()
            || current.run.result_id.is_some()
            || current.termination.is_some()
        {
            return Err(StoreError::RequestConflict);
        }
        self.verify_team_set_wave_target(
            auth,
            witness,
            scope,
            expected,
            ProviderVersion {
                id: current.binding.selection.profile_id,
                revision: current.binding.selection.profile_revision,
            },
        )?;
        Ok(current)
    }

    pub(super) fn settle_team_wave(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        token: WaveToken,
        decision: WaveSettlement,
    ) -> Result<CommitReceipt, StoreError> {
        self.team_authority(auth)?;
        self.model_runtime_authority(auth)?;
        let LiveTeamTargets::Wave {
            identity,
            targets,
            #[cfg(feature = "team-profile-set-mixed-wave")]
            set_witness,
        } = &self.live_team_target
        else {
            return Err(StoreError::CapabilitiesDisabled);
        };
        if !Arc::ptr_eq(&token.actor, &self.identity)
            || !Arc::ptr_eq(&token.wave, identity)
            || targets.get(&token.target.key).map(|row| row.target) != Some(token.target)
        {
            return Err(StoreError::Unauthorized);
        }
        let scope = pixh_team::Scope {
            workspace: token.target.key.workspace,
            epoch: token.target.key.epoch,
        };
        let current = self
            .team_execution_read_owned(auth, scope, expected, token.target.task)?
            .ok_or(StoreError::InvalidInput)?;
        if current.run.phase != RunPhase::DispatchUncertain
            || current.run.fence != Some(token.target.fence)
            || current.binding.key != token.target.key
            || current.binding.selection_sha256() != token.target.selection_sha256
            || current.binding.request_sha256 != token.target.request_sha256
        {
            return Err(StoreError::RequestConflict);
        }
        #[cfg(feature = "team-profile-set-mixed-wave")]
        let mixed = set_witness.is_some();
        #[cfg(feature = "team-profile-set-mixed-wave")]
        if let Some(witness) = set_witness {
            self.verify_team_set_wave_target(
                auth,
                witness,
                scope,
                expected,
                ProviderVersion {
                    id: current.binding.selection.profile_id,
                    revision: current.binding.selection.profile_revision,
                },
            )?;
        }
        let live = targets
            .get(&token.target.key)
            .ok_or(StoreError::Unauthorized)?;
        let cancel = matches!(&decision, WaveSettlement::Cancel);
        let mut completion_sha256 = None;
        let settlement = match decision {
            WaveSettlement::Cancel => TeamSettlement::Cancel {
                target: token.target,
            },
            WaveSettlement::Unknown => TeamSettlement::End {
                target: token.target,
                reason: ModelEndReason::RemoteOutcomeUnknown,
            },
            WaveSettlement::Complete(evidence) => {
                let selection = &current.binding.selection;
                if !evidence.matches_preparation(&live.witness)
                    || evidence.profile_version().id().get() != selection.profile_id
                    || evidence.profile_version().revision() != selection.profile_revision
                    || evidence.model().as_str() != selection.model
                    || evidence.context_sha256() != selection.context_sha256
                    || evidence.request_sha256() != token.target.request_sha256
                {
                    return Err(StoreError::RequestConflict);
                }
                if current.run.cancel_requested {
                    TeamSettlement::End {
                        target: token.target,
                        reason: ModelEndReason::RemoteOutcomeUnknown,
                    }
                } else {
                    let body = evidence.into_body();
                    completion_sha256 = Some(<[u8; 32]>::from(Sha256::digest(body.as_bytes())));
                    TeamSettlement::Complete {
                        target: token.target,
                        body,
                    }
                }
            }
        };
        #[cfg(feature = "team-profile-set-mixed-wave")]
        let receipt = if mixed {
            self.store.execute_verified_team_set_record(
                expected,
                TeamSetJournalRecord::Settlement(settlement),
            )?
        } else {
            self.store.execute(
                None,
                expected,
                |_| Ok(Record::TeamSettlement(settlement)),
                true,
            )?
        };
        #[cfg(not(feature = "team-profile-set-mixed-wave"))]
        let receipt = self.store.execute(
            None,
            expected,
            |_| Ok(Record::TeamSettlement(settlement)),
            true,
        )?;
        let verified = (|| {
            if receipt.disposition != Disposition::Committed
                || receipt.intent.is_some()
                || expected.checked_add(1) != Some(receipt.revision)
            {
                return Err(StoreError::CorruptState);
            }
            let scope = pixh_team::Scope {
                workspace: token.target.key.workspace,
                epoch: token.target.key.epoch,
            };
            let current = self
                .team_execution_read_owned(auth, scope, receipt.revision, token.target.task)?
                .ok_or(StoreError::CorruptState)?;
            if current.binding.key != token.target.key
                || current.run.fence != Some(token.target.fence)
            {
                return Err(StoreError::CorruptState);
            }
            if cancel {
                if current.run.phase != RunPhase::DispatchUncertain
                    || !current.run.cancel_requested
                    || current.result.is_some()
                    || current.run.result_id.is_some()
                {
                    return Err(StoreError::CorruptState);
                }
            } else if let Some(hash) = completion_sha256 {
                let result = current.result.as_ref().ok_or(StoreError::CorruptState)?;
                if current.run.phase != RunPhase::Closed
                    || current.run.cancel_requested
                    || current.run.result_id != Some(result.id)
                    || result.id.get() != receipt.request_id.get()
                    || current.termination.is_some()
                    || <[u8; 32]>::from(Sha256::digest(result.body.as_bytes())) != hash
                {
                    return Err(StoreError::CorruptState);
                }
            } else if current.run.phase != RunPhase::Closed
                || current.result.is_some()
                || current.run.result_id.is_some()
                || current.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
            {
                return Err(StoreError::CorruptState);
            }
            let (durable, head) = reconstruct(&self.store.conn)?;
            if durable != self.store.state || head != self.store.head {
                return Err(StoreError::CorruptState);
            }
            Ok(())
        })();
        if verified.is_err() {
            self.store.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        if !cancel {
            let LiveTeamTargets::Wave { targets, .. } = &mut self.live_team_target else {
                return Err(StoreError::OutcomeUnknown);
            };
            targets.remove(&token.target.key);
            if targets.is_empty() {
                self.live_team_target = LiveTeamTargets::None;
            }
        }
        Ok(receipt)
    }
}

impl HostService {
    pub(super) fn team_wave_mutation_blocked(
        &self,
        auth: &HostAuthority,
        expected: u64,
    ) -> Result<bool, StoreError> {
        let supported = self.team_wave_supported(auth, expected)?;
        let blocked = matches!(&self.live_team_target, LiveTeamTargets::Wave { .. });
        if blocked && !supported {
            return Err(StoreError::CorruptState);
        }
        Ok(blocked)
    }
}
impl CatalogActor {
    pub fn team_wave_mutation_blocked(&self, expected: u64) -> Result<bool, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamWaveMutationBlocked(expected, tx))?;
        receive(rx)
    }

    /// Read-only storage support, not runtime consent or dispatch authority.
    pub fn team_wave_supported(&self, expected: u64) -> Result<bool, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::TeamWaveSupported(expected, tx))?;
        receive(rx)
    }

    /// Only the explicitly enabled native rehearsal feature exposes this typed
    /// boundary. No renderer registration or automatic startup activation.
    pub fn admit_team_wave(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        entries: Vec<TeamWaveEntry>,
    ) -> Result<TeamWaveAdmission, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::AdmitTeamWave(scope, expected, entries, tx))?;
        receive(rx)
    }
    #[cfg(feature = "team-profile-set-mixed-wave")]
    pub fn admit_mixed_team_wave(
        &self,
        witness: &TeamProfileSetReadWitness,
        scope: pixh_team::Scope,
        expected: u64,
        entries: Vec<TeamWaveEntry>,
    ) -> Result<TeamMixedWaveAdmission, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::AdmitMixedTeamWave(
            witness.clone(),
            scope,
            expected,
            entries,
            tx,
        ))?;
        receive(rx)
    }

    #[cfg(test)]
    pub(crate) fn admit_team_wave_partial_fixture(
        &self,
        scope: pixh_team::Scope,
        expected: u64,
        entries: Vec<TeamWaveEntry>,
    ) -> Result<TeamWaveAdmission, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::AdmitTeamWaveTestFailure(
            scope, expected, entries, tx,
        ))?;
        receive(rx)
    }
    #[cfg(feature = "team-profile-set-mixed-wave")]
    pub fn verify_mixed_wave_poll(
        &self,
        witness: &TeamProfileSetReadWitness,
        poll: &TeamMixedWavePollWitness,
        expected: u64,
    ) -> Result<TeamExecutionReadback, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::VerifyMixedWavePoll(
            witness.clone(),
            poll.0.retained(),
            expected,
            tx,
        ))?;
        receive(rx)
    }

    pub fn cancel_team_wave_arm(
        &self,
        expected: u64,
        arm: &TeamWaveArm,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::SettleTeamWave(
            expected,
            arm.token.retained(),
            WaveSettlement::Cancel,
            tx,
        ))?;
        receive(rx)
    }
    pub fn close_team_wave_arm_unknown(
        &self,
        expected: u64,
        arm: TeamWaveArm,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        let TeamWaveArm {
            token, prepared, ..
        } = arm;
        drop(prepared);
        self.send(Message::SettleTeamWave(
            expected,
            token,
            WaveSettlement::Unknown,
            tx,
        ))?;
        receive(rx)
    }

    pub fn cancel_team_wave_ticket(
        &self,
        expected: u64,
        ticket: &TeamWaveDispatchTicket,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::SettleTeamWave(
            expected,
            ticket.token.retained(),
            WaveSettlement::Cancel,
            tx,
        ))?;
        receive(rx)
    }
    pub fn complete_team_wave_ticket(
        &self,
        expected: u64,
        ticket: TeamWaveDispatchTicket,
        evidence: CompletionEvidence,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::SettleTeamWave(
            expected,
            ticket.token,
            WaveSettlement::Complete(Box::new(evidence)),
            tx,
        ))?;
        receive(rx)
    }
    pub fn close_team_wave_ticket_unknown(
        &self,
        expected: u64,
        ticket: TeamWaveDispatchTicket,
    ) -> Result<CommitReceipt, StoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::SettleTeamWave(
            expected,
            ticket.token,
            WaveSettlement::Unknown,
            tx,
        ))?;
        receive(rx)
    }
}
