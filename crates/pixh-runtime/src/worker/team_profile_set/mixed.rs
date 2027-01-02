//! Dedicated mixed-profile wave on the already claimed single native
//! Team set worker. No ordinary model/probe/C5/v8 route or new owner.
use super::*;
use crate::worker::team_wave::{
    PendingMixedTeamWaveRun, WaveExecutionAuthority, WaveExecutionContext, WaveReply,
};
use pixh_provider::registry::ProfileSetupTransport;
use pixh_store::{ProviderVersion, TeamWaveEntry};
use std::collections::BTreeSet;

const MAX_MIXED_WAVE: usize = 6;

pub struct MixedTeamConsentDisplay {
    pub task: TeamConsentDisplay,
    pub transport: ProfileSetupTransport,
    pub credential_status: CredentialStatus,
}
pub struct NativeMixedTeamWavePrompt {
    identity: ConsentIdentity,
    catalog_revision: u64,
    displays: Vec<MixedTeamConsentDisplay>,
}
impl NativeMixedTeamWavePrompt {
    pub fn catalog_revision(&self) -> u64 {
        self.catalog_revision
    }
    pub fn displays(&self) -> &[MixedTeamConsentDisplay] {
        &self.displays
    }
}
pub(super) struct PendingMixedWave {
    slot: Arc<()>,
    pub(super) deadline: tokio::time::Instant,
    scope: Scope,
    revision: u64,
    catalog_revision: u64,
    profiles: Vec<ProviderVersion>,
    preparations: Vec<TeamPreparation>,
}
pub(in crate::worker) enum MixedWaveMessage {
    Preview(Vec<TeamConsentRequest>, Reply<NativeMixedTeamWavePrompt>),
    Approve(ConsentIdentity, Reply<PendingMixedTeamWaveRun>),
    Dismiss(ConsentIdentity, Reply<()>),
}
impl MixedWaveMessage {
    pub(in crate::worker) fn reject(self, error: WorkerError) {
        match self {
            Self::Preview(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Approve(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Dismiss(_, reply) => {
                let _ = reply.send(Err(error));
            }
        }
    }
}
impl NativeRuntimeHandle {
    pub fn preview_mixed_team_wave(
        &self,
        requests: Vec<TeamConsentRequest>,
    ) -> Result<NativeMixedTeamWavePrompt, WorkerError> {
        self.call(|reply| Message::MixedWave(MixedWaveMessage::Preview(requests, reply)))
    }
    /// Only after actual whole-batch native affirmative consent.
    pub fn approve_mixed_team_wave_by_host(
        &self,
        prompt: NativeMixedTeamWavePrompt,
    ) -> Result<PendingMixedTeamWaveRun, WorkerError> {
        self.call(|reply| Message::MixedWave(MixedWaveMessage::Approve(prompt.identity, reply)))
    }
    pub fn dismiss_mixed_team_wave(
        &self,
        prompt: NativeMixedTeamWavePrompt,
    ) -> Result<(), WorkerError> {
        self.call(|reply| Message::MixedWave(MixedWaveMessage::Dismiss(prompt.identity, reply)))
    }
}

fn take_pending(
    pending: &mut Option<PendingMixedWave>,
    identity: &Arc<()>,
    decision: ConsentIdentity,
) -> Result<PendingMixedWave, WorkerError> {
    if !Arc::ptr_eq(identity, &decision.worker) {
        return Err(WorkerError::WrongWorker);
    }
    let current = pending.as_ref().ok_or(WorkerError::ConsentInactive)?;
    if !Arc::ptr_eq(&current.slot, &decision.slot) {
        return Err(WorkerError::ConsentInactive);
    }
    let current = pending.take().ok_or(WorkerError::ConsentInactive)?;
    if tokio::time::Instant::now() >= current.deadline {
        return Err(WorkerError::ConsentInactive);
    }
    Ok(current)
}

pub(super) struct MixedWaveContext<'a> {
    pub(super) actor: &'a CatalogActor,
    pub(super) registry: &'a ProviderRegistry,
    pub(super) witness: &'a TeamProfileSetReadWitness,
    pub(super) scope: Scope,
    pub(super) transport: &'a Transport,
    pub(super) identity: &'a Arc<()>,
    pub(super) receiver: &'a mut mpsc::Receiver<Message>,
    pub(super) stop: &'a mut watch::Receiver<bool>,
}
impl MixedWaveContext<'_> {
    fn preview(
        &self,
        requests: Vec<TeamConsentRequest>,
    ) -> Result<(NativeMixedTeamWavePrompt, PendingMixedWave), WorkerError> {
        if !(1..=MAX_MIXED_WAVE).contains(&requests.len()) {
            return Err(WorkerError::Inactive);
        }
        let first = requests[0];
        if first.scope != self.scope {
            return Err(WorkerError::Store(StoreError::RequestConflict));
        }
        let read = read_exact(
            self.actor,
            self.registry,
            self.witness,
            self.scope,
            first.expected_revision,
        )?;
        let team = self
            .actor
            .read_team(self.scope, first.expected_revision)
            .map_err(WorkerError::Store)?;
        let bindings = self
            .actor
            .team_member_profiles(self.scope, first.expected_revision)
            .map_err(WorkerError::Store)?;
        let mut seen = BTreeSet::new();
        let mut profiles = Vec::with_capacity(requests.len());
        let mut preparations = Vec::with_capacity(requests.len());
        let mut displays = Vec::with_capacity(requests.len());
        for request in requests {
            if request.scope != self.scope
                || request.expected_revision != first.expected_revision
                || !seen.insert(request.task)
            {
                return Err(WorkerError::Inactive);
            }
            let member = team
                .tasks
                .iter()
                .find(|row| row.task.id == request.task)
                .and_then(|row| row.task.assignee)
                .ok_or(WorkerError::Inactive)?;
            let binding = bindings
                .iter()
                .find(|binding| {
                    binding.member == member && binding.binding_revision == request.binding_revision
                })
                .ok_or(WorkerError::Inactive)?;
            let profile = binding.profile;
            let transport = read
                .transports
                .iter()
                .find_map(|(version, transport)| (*version == profile).then_some(*transport))
                .ok_or(WorkerError::Runtime(RuntimeError::BindingMismatch))?;
            let credential_status = read
                .profiles
                .iter()
                .find(|summary| {
                    summary.version.id().get() == profile.id
                        && summary.version.revision() == profile.revision
                })
                .map(|summary| summary.credential_status)
                .filter(|status| {
                    matches!(
                        status,
                        CredentialStatus::Anonymous | CredentialStatus::Ready
                    )
                })
                .ok_or(WorkerError::Runtime(RuntimeError::BindingMismatch))?;
            let (preparation, display) = team_product::prepare(
                self.actor,
                self.registry,
                request,
                read.catalog_revision,
                profile,
            )
            .map_err(WorkerError::Runtime)?;
            if display.profile.id().get() != profile.id
                || display.profile.revision() != profile.revision
            {
                return Err(WorkerError::Runtime(RuntimeError::BindingMismatch));
            }
            profiles.push(profile);
            preparations.push(preparation);
            displays.push(MixedTeamConsentDisplay {
                task: display,
                transport,
                credential_status,
            });
        }
        let slot = Arc::new(());
        Ok((
            NativeMixedTeamWavePrompt {
                identity: ConsentIdentity {
                    worker: self.identity.clone(),
                    slot: slot.clone(),
                },
                catalog_revision: read.catalog_revision,
                displays,
            },
            PendingMixedWave {
                slot,
                deadline: tokio::time::Instant::now() + CONSENT_TTL,
                scope: self.scope,
                revision: first.expected_revision,
                catalog_revision: read.catalog_revision,
                profiles,
                preparations,
            },
        ))
    }

    fn admit(
        &self,
        accepted: PendingMixedWave,
    ) -> Result<(pixh_store::TeamMixedWaveAdmission, tokio::time::Instant), WorkerError> {
        let current = read_exact(
            self.actor,
            self.registry,
            self.witness,
            accepted.scope,
            accepted.revision,
        )?;
        if current.catalog_revision != accepted.catalog_revision {
            return Err(WorkerError::Store(StoreError::RevisionConflict));
        }
        if accepted.preparations.len() != accepted.profiles.len() {
            return Err(WorkerError::Runtime(RuntimeError::BindingMismatch));
        }
        let mut entries: Vec<TeamWaveEntry> = Vec::with_capacity(accepted.preparations.len());
        for (preparation, profile) in accepted.preparations.into_iter().zip(&accepted.profiles) {
            let entry = team_product::confirm_wave_entry(self.actor, self.registry, preparation)
                .map_err(WorkerError::Runtime)?;
            if entry.configured.profile != *profile
                || !self.witness.matches_prepared(&entry.prepared)
            {
                return Err(WorkerError::Runtime(RuntimeError::BindingMismatch));
            }
            entries.push(entry);
        }
        if entries.len() != accepted.profiles.len()
            || tokio::time::Instant::now() >= accepted.deadline
            || *self.stop.borrow()
        {
            return Err(WorkerError::ConsentInactive);
        }
        let wave = self
            .actor
            .admit_mixed_team_wave(self.witness, accepted.scope, accepted.revision, entries)
            .map_err(WorkerError::Store)?;
        if wave.catalog_revision() != accepted.catalog_revision
            || wave.profiles() != accepted.profiles.as_slice()
        {
            // No future was constructed or polled. Close only exact arms;
            // no reconstruction or automatic second attempt.
            for arm in wave.into_arms() {
                if let Ok(snapshot) = self.actor.snapshot() {
                    let _ = self
                        .actor
                        .close_team_wave_arm_unknown(snapshot.revision, arm);
                }
            }
            return Err(WorkerError::OutcomeUnknown);
        }
        Ok((wave, accepted.deadline))
    }

    pub(super) async fn handle(
        &mut self,
        message: MixedWaveMessage,
        pending: &mut Option<PendingMixedWave>,
    ) -> bool {
        match message {
            MixedWaveMessage::Preview(requests, reply) => {
                if pending.is_some() {
                    let _ = reply.send(Err(WorkerError::Busy));
                    return false;
                }
                if *self.stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    return true;
                }
                match self.preview(requests) {
                    Ok((prompt, current)) => {
                        if reply.send(Ok(prompt)).is_ok() {
                            *pending = Some(current);
                        }
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
                false
            }
            MixedWaveMessage::Dismiss(decision, reply) => {
                let _ = reply.send(take_pending(pending, self.identity, decision).map(|_| ()));
                false
            }
            MixedWaveMessage::Approve(decision, reply) => {
                if *self.stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    return true;
                }
                let result = take_pending(pending, self.identity, decision)
                    .and_then(|accepted| self.admit(accepted));
                match result {
                    Ok((wave, deadline)) => {
                        let revision = wave.revision();
                        let catalog_revision = wave.catalog_revision();
                        let profiles = wave.profiles().to_vec();
                        WaveExecutionContext {
                            actor: self.actor,
                            registry: self.registry,
                            transport: self.transport,
                            authority: WaveExecutionAuthority::Mixed(self.witness),
                            receiver: self.receiver,
                            stop: self.stop,
                        }
                        .execute(
                            revision,
                            wave.into_arms(),
                            deadline,
                            WaveReply::Mixed(reply, catalog_revision, profiles),
                        )
                        .await
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        false
                    }
                }
            }
        }
    }
}
