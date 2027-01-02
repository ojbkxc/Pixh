//! A single NativeRuntimeWorker owning an actual actor-claimed heterogeneous
//! profile set. This stage is read-only: every dispatch/probe/chat/ordinary
//! team or C5 command is refused before any transport poll.
use super::*;
use pixh_store::{
    TeamProfileSetActivation, TeamProfileSetReadWitness, TeamProfileSetReadback,
    TeamProfileSetWorkerClaim, team_domain::Scope,
};

#[cfg(feature = "native-team-mixed-wave")]
pub(super) mod mixed;
struct ClaimedSetOwner {
    actor: Arc<CatalogActor>,
    registry: ProviderRegistry,
    witness: TeamProfileSetReadWitness,
    scope: Scope,
}
pub(super) struct TeamProfileSetClaimGuard {
    actor: Arc<CatalogActor>,
    claim: TeamProfileSetWorkerClaim,
}
impl TeamProfileSetClaimGuard {
    pub(super) fn release_after_join(self) -> Result<(), WorkerError> {
        self.actor
            .release_team_profile_set_worker_after_join(self.claim)
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
}

impl NativeRuntimeWorker {
    /// Explicit trusted native handoff after the previous owner was
    /// stopped/joined and after actual atomic actor profile activation.
    /// No creation, synthetic token, worker retry or provider dispatch.
    pub fn start_team_profile_set(
        actor: Arc<CatalogActor>,
        activated: TeamProfileSetActivation,
        timeouts: Timeouts,
    ) -> Result<Self, WorkerError> {
        validate_worker_timeouts(timeouts)?;
        let scope = activated.scope();
        let expected = activated.global_revision();
        let claimed = actor
            .claim_team_profile_set_worker(activated)
            .map_err(WorkerError::Store)?;
        let (claim, registry) = claimed.into_worker_parts();
        let witness = claim.witness();
        let checked = actor
            .read_claimed_team_profile_set(&witness, scope, expected)
            .map_err(WorkerError::Store)?;
        if checked.profiles != registry.list() || !witness.matches_registry(&registry) {
            // No release on failed validation/startup; the actor stays
            // locked until a trusted restart, dropping volatile credentials.
            return Err(WorkerError::Runtime(RuntimeError::BindingMismatch));
        }
        let guard = TeamProfileSetClaimGuard {
            actor: actor.clone(),
            claim,
        };
        let mut worker =
            Self::spawn_owned(timeouts, move |transport, identity, receiver, stop| {
                run_claimed(
                    ClaimedSetOwner {
                        actor,
                        registry,
                        witness,
                        scope,
                    },
                    transport,
                    identity,
                    receiver,
                    stop,
                )
            })?;
        worker.team_profile_set_claim = Some(guard);
        Ok(worker)
    }
}

impl NativeRuntimeHandle {
    pub fn read_claimed_team_profile_set(
        &self,
        scope: Scope,
        expected: u64,
    ) -> Result<TeamProfileSetReadback, WorkerError> {
        self.call(|reply| Message::TeamProfileSetRead(scope, expected, reply))
    }
}

fn read_exact(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    witness: &TeamProfileSetReadWitness,
    scope: Scope,
    expected: u64,
) -> Result<TeamProfileSetReadback, WorkerError> {
    let read = actor
        .read_claimed_team_profile_set(witness, scope, expected)
        .map_err(WorkerError::Store)?;
    if read.scope != scope
        || read.revision != expected
        || read.profiles != registry.list()
        || !witness.matches_registry(registry)
    {
        return Err(WorkerError::Runtime(RuntimeError::BindingMismatch));
    }
    Ok(read)
}

async fn run_claimed(
    owner: ClaimedSetOwner,
    transport: Transport,
    identity: Arc<()>,
    mut receiver: mpsc::Receiver<Message>,
    mut stop: watch::Receiver<bool>,
) {
    let ClaimedSetOwner {
        actor,
        registry,
        witness,
        scope,
    } = owner;
    #[cfg(not(feature = "native-team-mixed-wave"))]
    let _ = (transport, identity);
    #[cfg(feature = "native-team-mixed-wave")]
    let mut pending: Option<mixed::PendingMixedWave> = None;
    loop {
        if *stop.borrow() {
            break;
        }
        #[cfg(feature = "native-team-mixed-wave")]
        let expires = pending.as_ref().map(|pending| pending.deadline);
        #[cfg(not(feature = "native-team-mixed-wave"))]
        let expires: Option<tokio::time::Instant> = None;
        let message = tokio::select! {
            biased;
            _=stop.changed()=>break,
            _=async{if let Some(expires)=expires{tokio::time::sleep_until(expires).await}}, if expires.is_some()=>{
                #[cfg(feature="native-team-mixed-wave")]
                {pending=None;}
                continue;
            },
            message=receiver.recv()=>match message{Some(message)=>message,None=>break},
        };
        match message {
            #[cfg(feature = "native-team-mixed-wave")]
            Message::MixedWave(message) => {
                let mut context = mixed::MixedWaveContext {
                    actor: &actor,
                    registry: &registry,
                    witness: &witness,
                    scope,
                    transport: &transport,
                    identity: &identity,
                    receiver: &mut receiver,
                    stop: &mut stop,
                };
                if context.handle(message, &mut pending).await {
                    break;
                }
            }
            Message::TeamProfileSetRead(requested, expected, reply) => {
                let result = if requested == scope {
                    read_exact(&actor, &registry, &witness, requested, expected)
                } else {
                    Err(WorkerError::Store(StoreError::RequestConflict))
                };
                let _ = reply.send(result);
            }
            Message::Profiles(reply) => {
                let result = actor
                    .snapshot()
                    .map_err(WorkerError::Store)
                    .and_then(|snapshot| {
                        read_exact(&actor, &registry, &witness, scope, snapshot.revision)
                    })
                    .map(|read| read.profiles);
                let _ = reply.send(result);
            }
            other => other.reject(WorkerError::RuntimeDisabled),
        }
    }
    close_queue(&mut receiver);
}
