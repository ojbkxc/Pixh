//! One worker-owned, non-default wave. No independent task runner, registry,
//! or journal. Only an explicitly acknowledged fresh native consent batch
//! can poll the six bounded immutable provider futures.
use super::*;
use pixh_provider::registry::execution::{CompletionEvidence, ExecutionFailure};
use pixh_store::{TeamWaveAdmission, TeamWaveArm, TeamWaveDispatchTicket};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::{Future, poll_fn},
    pin::Pin,
    task::Poll,
};
use tokio::sync::oneshot;

const MAX_WAVE: usize = 6;
const WAVE_ACK_WAIT: Duration = Duration::from_secs(5);

pub struct NativeTeamWavePrompt {
    identity: ConsentIdentity,
    displays: Vec<TeamConsentDisplay>,
}
impl NativeTeamWavePrompt {
    pub fn displays(&self) -> &[TeamConsentDisplay] {
        &self.displays
    }
}

pub(super) struct PendingWave {
    slot: Arc<()>,
    pub(super) deadline: tokio::time::Instant,
    scope: pixh_store::team_domain::Scope,
    revision: u64,
    preparations: Vec<TeamPreparation>,
}
pub(super) enum WaveMessage {
    Preview(Vec<TeamConsentRequest>, Reply<NativeTeamWavePrompt>),
    Approve(ConsentIdentity, Reply<PendingTeamWaveRun>),
    Dismiss(ConsentIdentity, Reply<()>),
}
impl WaveMessage {
    pub(super) fn reject(self, error: WorkerError) {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeamWaveRunView {
    pub key: RunKey,
    pub task: pixh_store::team_domain::TaskId,
    pub arm_revision: u64,
    pub fence: pixh_core::DispatchFence,
    pub selection_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
}
pub struct TeamWaveRunTicket {
    pub revision: u64,
    pub runs: Vec<TeamWaveRunView>,
    completion: sync::Receiver<Result<Vec<TeamExecutionReadback>, RuntimeError>>,
}
impl TeamWaveRunTicket {
    pub fn wait(self, timeout: Duration) -> Result<Vec<TeamExecutionReadback>, WorkerError> {
        self.completion
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)?
            .map_err(WorkerError::Runtime)
    }
}
/// Explicit receipt handshake: queueing an approval reply is not ACK. The
/// caller must actually receive the full exact durable wave and acknowledge
/// it once. Drop/timeout/shutdown never produce a second admission.
pub struct PendingTeamWaveRun {
    ticket: TeamWaveRunTicket,
    ack: oneshot::Sender<()>,
}
impl PendingTeamWaveRun {
    pub fn revision(&self) -> u64 {
        self.ticket.revision
    }
    pub fn runs(&self) -> &[TeamWaveRunView] {
        &self.ticket.runs
    }
    pub fn acknowledge(self) -> Result<TeamWaveRunTicket, WorkerError> {
        self.ack.send(()).map_err(|_| WorkerError::OutcomeUnknown)?;
        Ok(self.ticket)
    }
}
#[cfg(feature = "native-team-mixed-wave")]
pub struct PendingMixedTeamWaveRun {
    pending: PendingTeamWaveRun,
    catalog_revision: u64,
    profiles: Vec<pixh_store::ProviderVersion>,
}
#[cfg(feature = "native-team-mixed-wave")]
impl PendingMixedTeamWaveRun {
    pub fn revision(&self) -> u64 {
        self.pending.revision()
    }
    pub fn runs(&self) -> &[TeamWaveRunView] {
        self.pending.runs()
    }
    pub fn catalog_revision(&self) -> u64 {
        self.catalog_revision
    }
    pub fn profiles(&self) -> &[pixh_store::ProviderVersion] {
        &self.profiles
    }
    pub fn acknowledge(self) -> Result<MixedTeamWaveRunTicket, WorkerError> {
        Ok(MixedTeamWaveRunTicket {
            ticket: self.pending.acknowledge()?,
            catalog_revision: self.catalog_revision,
            profiles: self.profiles,
        })
    }
}
#[cfg(feature = "native-team-mixed-wave")]
pub struct MixedTeamWaveRunTicket {
    ticket: TeamWaveRunTicket,
    catalog_revision: u64,
    profiles: Vec<pixh_store::ProviderVersion>,
}
#[cfg(feature = "native-team-mixed-wave")]
impl MixedTeamWaveRunTicket {
    pub fn revision(&self) -> u64 {
        self.ticket.revision
    }
    pub fn runs(&self) -> &[TeamWaveRunView] {
        &self.ticket.runs
    }
    pub fn catalog_revision(&self) -> u64 {
        self.catalog_revision
    }
    pub fn profiles(&self) -> &[pixh_store::ProviderVersion] {
        &self.profiles
    }
    pub fn wait(self, timeout: Duration) -> Result<Vec<TeamExecutionReadback>, WorkerError> {
        self.ticket.wait(timeout)
    }
}

pub(super) enum WaveReply {
    Single(Reply<PendingTeamWaveRun>),
    #[cfg(feature = "native-team-mixed-wave")]
    Mixed(
        Reply<PendingMixedTeamWaveRun>,
        u64,
        Vec<pixh_store::ProviderVersion>,
    ),
}
impl WaveReply {
    fn send(self, pending: PendingTeamWaveRun) -> bool {
        match self {
            Self::Single(reply) => reply.send(Ok(pending)).is_ok(),
            #[cfg(feature = "native-team-mixed-wave")]
            Self::Mixed(reply, catalog_revision, profiles) => reply
                .send(Ok(PendingMixedTeamWaveRun {
                    pending,
                    catalog_revision,
                    profiles,
                }))
                .is_ok(),
        }
    }
}

impl NativeRuntimeHandle {
    pub fn preview_team_wave(
        &self,
        requests: Vec<TeamConsentRequest>,
    ) -> Result<NativeTeamWavePrompt, WorkerError> {
        self.call(|reply| Message::Wave(WaveMessage::Preview(requests, reply)))
    }
    /// Trusted native OS affirmative decision only, never renderer boolean.
    pub fn approve_team_wave_by_host(
        &self,
        prompt: NativeTeamWavePrompt,
    ) -> Result<PendingTeamWaveRun, WorkerError> {
        self.call(|reply| Message::Wave(WaveMessage::Approve(prompt.identity, reply)))
    }
    pub fn dismiss_team_wave(&self, prompt: NativeTeamWavePrompt) -> Result<(), WorkerError> {
        self.call(|reply| Message::Wave(WaveMessage::Dismiss(prompt.identity, reply)))
    }
}

fn take_pending(
    pending: &mut Option<PendingWave>,
    worker: &Arc<()>,
    decision: ConsentIdentity,
) -> Result<PendingWave, WorkerError> {
    if !Arc::ptr_eq(&decision.worker, worker) {
        return Err(WorkerError::WrongWorker);
    }
    let current = pending.as_ref().ok_or(WorkerError::ConsentInactive)?;
    if !Arc::ptr_eq(&decision.slot, &current.slot) {
        return Err(WorkerError::ConsentInactive);
    }
    let current = pending.take().ok_or(WorkerError::ConsentInactive)?;
    if tokio::time::Instant::now() >= current.deadline {
        return Err(WorkerError::ConsentInactive);
    }
    Ok(current)
}

pub(super) struct WaveContext<'a> {
    pub(super) actor: &'a CatalogActor,
    pub(super) registry: &'a ProviderRegistry,
    pub(super) generation: &'a WorkerGeneration,
    pub(super) transport: &'a Transport,
    pub(super) identity: &'a Arc<()>,
    pub(super) consent_ttl: Duration,
    pub(super) receiver: &'a mut mpsc::Receiver<Message>,
    pub(super) stop: &'a mut watch::Receiver<bool>,
}
impl WaveContext<'_> {
    pub(super) async fn handle(
        &mut self,
        message: WaveMessage,
        pending: &mut Option<PendingWave>,
        other_busy: bool,
    ) -> bool {
        match message {
            WaveMessage::Preview(requests, reply) => {
                if other_busy || pending.is_some() {
                    let _ = reply.send(Err(WorkerError::Busy));
                    return false;
                }
                if *self.stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    return true;
                }
                let result = (|| {
                    self.generation.verify_current(self.actor)?;
                    let persisted = self.generation.persisted_team()?;
                    let first = *requests.first().ok_or(WorkerError::Inactive)?;
                    if requests.len() > MAX_WAVE {
                        return Err(WorkerError::Inactive);
                    }
                    let mut ids = BTreeSet::new();
                    let mut preparations = Vec::with_capacity(requests.len());
                    let mut displays = Vec::with_capacity(requests.len());
                    for request in requests {
                        if request.scope != first.scope
                            || request.expected_revision != first.expected_revision
                            || !ids.insert(request.task)
                        {
                            return Err(WorkerError::Inactive);
                        }
                        let (prepared, display) = team_product::prepare(
                            self.actor,
                            self.registry,
                            request,
                            persisted.catalog_revision,
                            persisted.version,
                        )
                        .map_err(WorkerError::Runtime)?;
                        preparations.push(prepared);
                        displays.push(display);
                    }
                    let slot = Arc::new(());
                    Ok((
                        NativeTeamWavePrompt {
                            identity: ConsentIdentity {
                                worker: self.identity.clone(),
                                slot: slot.clone(),
                            },
                            displays,
                        },
                        PendingWave {
                            slot,
                            deadline: tokio::time::Instant::now() + self.consent_ttl,
                            scope: first.scope,
                            revision: first.expected_revision,
                            preparations,
                        },
                    ))
                })();
                match result {
                    Ok((prompt, prepared)) => {
                        if reply.send(Ok(prompt)).is_ok() {
                            *pending = Some(prepared);
                        }
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
                false
            }
            WaveMessage::Dismiss(decision, reply) => {
                let _ = reply.send(take_pending(pending, self.identity, decision).map(|_| ()));
                false
            }
            WaveMessage::Approve(decision, reply) => {
                if *self.stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    return true;
                }
                let result = (|| {
                    if other_busy {
                        return Err(WorkerError::Busy);
                    }
                    let accepted = take_pending(pending, self.identity, decision)?;
                    self.generation.verify_current(self.actor)?;
                    let mut entries = Vec::with_capacity(accepted.preparations.len());
                    for prepared in accepted.preparations {
                        entries.push(
                            team_product::confirm_wave_entry(self.actor, self.registry, prepared)
                                .map_err(WorkerError::Runtime)?,
                        );
                    }
                    if tokio::time::Instant::now() >= accepted.deadline {
                        return Err(WorkerError::ConsentInactive);
                    }
                    let wave = self
                        .actor
                        .admit_team_wave(accepted.scope, accepted.revision, entries)
                        .map_err(WorkerError::Store)?;
                    Ok((wave, accepted.deadline))
                })();
                match result {
                    Ok((wave, deadline)) => self.execute_wave(wave, deadline, reply).await,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        false
                    }
                }
            }
        }
    }

    async fn execute_wave(
        &mut self,
        wave: TeamWaveAdmission,
        deadline: tokio::time::Instant,
        reply: Reply<PendingTeamWaveRun>,
    ) -> bool {
        let revision = wave.revision();
        WaveExecutionContext {
            actor: self.actor,
            registry: self.registry,
            transport: self.transport,
            authority: WaveExecutionAuthority::Single(self.generation),
            receiver: self.receiver,
            stop: self.stop,
        }
        .execute(
            revision,
            wave.into_arms(),
            deadline,
            WaveReply::Single(reply),
        )
        .await
    }
}

#[derive(Clone, Copy)]
pub(super) enum WaveExecutionAuthority<'a> {
    Single(&'a WorkerGeneration),
    #[cfg(feature = "native-team-mixed-wave")]
    Mixed(&'a pixh_store::TeamProfileSetReadWitness),
}
impl WaveExecutionAuthority<'_> {
    fn verify_registry(
        self,
        actor: &CatalogActor,
        registry: &ProviderRegistry,
    ) -> Result<(), WorkerError> {
        #[cfg(not(feature = "native-team-mixed-wave"))]
        let _ = registry;
        match self {
            Self::Single(generation) => generation.verify_current(actor),
            #[cfg(feature = "native-team-mixed-wave")]
            Self::Mixed(witness) if witness.matches_registry(registry) => Ok(()),
            #[cfg(feature = "native-team-mixed-wave")]
            Self::Mixed(_) => Err(WorkerError::Runtime(RuntimeError::BindingMismatch)),
        }
    }
    fn read_arm(
        self,
        actor: &CatalogActor,
        target: pixh_store::TeamFencedTarget,
        expected: u64,
        #[cfg(feature = "native-team-mixed-wave")] poll: &pixh_store::TeamMixedWavePollWitness,
    ) -> Result<TeamExecutionReadback, StoreError> {
        match self {
            Self::Single(_) => actor
                .read_team_execution(
                    pixh_store::team_domain::Scope {
                        workspace: target.key.workspace,
                        epoch: target.key.epoch,
                    },
                    expected,
                    target.task,
                )?
                .ok_or(StoreError::InvalidInput),
            #[cfg(feature = "native-team-mixed-wave")]
            Self::Mixed(witness) => actor.verify_mixed_wave_poll(witness, poll, expected),
        }
    }
    fn prepared_valid(
        self,
        prepared: &pixh_provider::registry::execution::PreparedExecution,
        registry: &ProviderRegistry,
        read: &TeamExecutionReadback,
    ) -> bool {
        if !prepared.belongs_to(registry) {
            return false;
        }
        #[cfg(not(feature = "native-team-mixed-wave"))]
        let _ = read;
        match self {
            Self::Single(_) => true,
            #[cfg(feature = "native-team-mixed-wave")]
            Self::Mixed(witness) => {
                witness.matches_registry(registry)
                    && witness.matches_prepared(prepared)
                    && crate::execution_binding::matches_prepared(
                        &read.binding.selection,
                        read.binding.request_sha256,
                        prepared,
                    )
            }
        }
    }
}

pub(super) struct WaveExecutionContext<'a> {
    pub(super) actor: &'a CatalogActor,
    pub(super) registry: &'a ProviderRegistry,
    pub(super) transport: &'a Transport,
    pub(super) authority: WaveExecutionAuthority<'a>,
    pub(super) receiver: &'a mut mpsc::Receiver<Message>,
    pub(super) stop: &'a mut watch::Receiver<bool>,
}
impl WaveExecutionContext<'_> {
    pub(super) async fn execute(
        &mut self,
        revision: u64,
        arms: Vec<TeamWaveArm>,
        deadline: tokio::time::Instant,
        reply: WaveReply,
    ) -> bool {
        let runs = arms
            .iter()
            .map(|arm| TeamWaveRunView {
                key: arm.target().key,
                task: arm.target().task,
                arm_revision: arm.revision(),
                fence: arm.target().fence,
                selection_sha256: arm.target().selection_sha256,
                request_sha256: arm.target().request_sha256,
            })
            .collect();
        let (completion_tx, completion) = sync::sync_channel(1);
        let (ack, acknowledged) = oneshot::channel();
        let sent = reply.send(PendingTeamWaveRun {
            ticket: TeamWaveRunTicket {
                revision,
                runs,
                completion,
            },
            ack,
        });
        let ack_deadline = deadline.min(tokio::time::Instant::now() + WAVE_ACK_WAIT);
        let acknowledged = sent && wait_ack(acknowledged, self.stop, ack_deadline).await;
        if !acknowledged
            || *self.stop.borrow()
            || self
                .authority
                .verify_registry(self.actor, self.registry)
                .is_err()
        {
            for arm in arms {
                if let Ok(snapshot) = self.actor.snapshot() {
                    let _ = self
                        .actor
                        .close_team_wave_arm_unknown(snapshot.revision, arm);
                }
            }
            let _ = completion_tx.send(Err(RuntimeError::UnconfirmedCompletion));
            return *self.stop.borrow();
        }

        type Effect = Option<Result<CompletionEvidence, ExecutionFailure>>;
        type ActiveFuture<'a> = Pin<Box<dyn Future<Output = (RunKey, Effect)> + 'a>>;
        let mut active: BTreeMap<RunKey, (TeamWaveDispatchTicket, Cancellation)> = BTreeMap::new();
        let mut futures: Vec<Option<ActiveFuture<'_>>> = Vec::with_capacity(arms.len());
        let mut failed = false;
        // Preflight the whole admitted wave at its exact current revision
        // before constructing any transport future. Each unique preparation
        // still belongs to the worker's registry, not a restored snapshot.
        for arm in arms {
            let target = arm.target();
            let (ticket, prepared) = arm.into_dispatch();
            #[cfg(feature = "native-team-mixed-wave")]
            let poll = ticket.mixed_poll_witness();
            let verified = (|| {
                #[cfg(feature = "native-team-mixed-wave")]
                let current = self
                    .authority
                    .read_arm(self.actor, target, revision, &poll)?;
                #[cfg(not(feature = "native-team-mixed-wave"))]
                let current = self.authority.read_arm(self.actor, target, revision)?;
                if current.run.phase != pixh_core::RunPhase::DispatchUncertain
                    || current.run.fence != Some(target.fence)
                    || current.run.cancel_requested
                    || current.binding.request_sha256 != target.request_sha256
                    || current.binding.selection_sha256() != target.selection_sha256
                    || !self
                        .authority
                        .prepared_valid(&prepared, self.registry, &current)
                {
                    return Err(StoreError::RequestConflict);
                }
                Ok(())
            })();
            if verified.is_err() {
                failed = true;
            }
            let cancellation = Cancellation::new();
            let future_cancel = cancellation.clone();
            let registry = self.registry;
            let transport = self.transport;
            let actor = self.actor;
            let authority = self.authority;
            futures.push(Some(Box::pin(async move {
                // Individual latest exact readback immediately before this
                // provider future's first poll; prior sibling settlement may
                // have advanced the global revision without changing this run.
                let valid = authority.verify_registry(actor, registry).is_ok()
                    && actor
                        .snapshot()
                        .ok()
                        .and_then(|snapshot| {
                            #[cfg(feature = "native-team-mixed-wave")]
                            let row = authority.read_arm(actor, target, snapshot.revision, &poll);
                            #[cfg(not(feature = "native-team-mixed-wave"))]
                            let row = authority.read_arm(actor, target, snapshot.revision);
                            row.ok()
                        })
                        .is_some_and(|run| {
                            run.run.phase == pixh_core::RunPhase::DispatchUncertain
                                && run.run.fence == Some(target.fence)
                                && !run.run.cancel_requested
                                && run.binding.request_sha256 == target.request_sha256
                                && run.binding.selection_sha256() == target.selection_sha256
                                && authority.prepared_valid(&prepared, registry, &run)
                        });
                if !valid || future_cancel.is_cancelled() || tokio::time::Instant::now() >= deadline
                {
                    return (target.key, None);
                }
                (
                    target.key,
                    Some(registry.execute(prepared, transport, &future_cancel).await),
                )
            })));
            active.insert(target.key, (ticket, cancellation));
        }
        if failed || *self.stop.borrow() {
            // No future was polled. Drop immutable requests before closure.
            drop(futures);
            for (_, (ticket, _)) in active {
                if let Ok(snapshot) = self.actor.snapshot() {
                    let _ = self
                        .actor
                        .close_team_wave_ticket_unknown(snapshot.revision, ticket);
                }
            }
            let _ = completion_tx.send(Err(RuntimeError::UnconfirmedCompletion));
            return *self.stop.borrow();
        }
        let mut closing = false;
        let mut results = Vec::with_capacity(active.len());
        while !active.is_empty() {
            tokio::select! {
                biased;
                _=self.stop.changed(),if !closing=>{
                    closing=true;close_queue(self.receiver);cancel_all(self.actor,&active);
                }
                item=poll_fn(|cx|{
                    // Poll every active future once, rather than spawning
                    // detached tasks or awaiting one request at a time.
                    for future in &mut futures{
                        if let Some(f)=future.as_mut() && let Poll::Ready(value)=f.as_mut().poll(cx){*future=None;return Poll::Ready(value);}
                    }
                    Poll::Pending
                })=>{
                    let (key,effect)=item;
                    if let Some((ticket,cancellation))=active.remove(&key){
                        let target=ticket.target();
                        let outcome=(||{
                            let snapshot=self.actor.snapshot()?;
                            let receipt=match effect {
                                Some(Ok(evidence)) if !cancellation.is_cancelled()&&evidence.belongs_to(self.registry)=>{
                                    self.actor.complete_team_wave_ticket(snapshot.revision,ticket,evidence)?
                                }
                                _=>self.actor.close_team_wave_ticket_unknown(snapshot.revision,ticket)?
                            };
                            let scope=pixh_store::team_domain::Scope{workspace:key.workspace,epoch:key.epoch};
                            self.actor.read_team_execution(scope,receipt.revision,target.task)?.ok_or(StoreError::CorruptState)
                        })();
                        match outcome{Ok(value)=>results.push(value),Err(_)=>{failed=true;cancel_all(self.actor,&active);}}
                    }else{failed=true;cancel_all(self.actor,&active);}
                }
                message=self.receiver.recv(),if !closing=>{
                    match message{
                        Some(Message::Cancel(key,revision,reply))=>{
                            let result=if let Some((ticket,cancellation))=active.get(&key){
                                match self.actor.cancel_team_wave_ticket(revision,ticket){
                                    Ok(receipt)=>{cancellation.cancel();Ok(receipt)}
                                    Err(StoreError::OutcomeUnknown)=>{cancellation.cancel();Err(WorkerError::OutcomeUnknown)}
                                    Err(error)=>Err(WorkerError::Store(error))
                                }
                            }else{Err(WorkerError::Inactive)};
                            let _=reply.send(result);
                        }
                        Some(Message::Profiles(reply))=>{
                            let result=match self.authority{
                                WaveExecutionAuthority::Single(generation)=>generation.verify_current(self.actor).map(|_|self.registry.list()),
                                #[cfg(feature="native-team-mixed-wave")]
                                WaveExecutionAuthority::Mixed(_)=>Err(WorkerError::Busy),
                            };
                            let _=reply.send(result);
                        }
                        Some(message)=>message.reject(WorkerError::Busy),
                        None=>{closing=true;cancel_all(self.actor,&active);}
                    }
                }
            }
        }
        let _ = completion_tx.send(if failed {
            Err(RuntimeError::UnconfirmedCompletion)
        } else {
            Ok(results)
        });
        closing
    }
}
async fn wait_ack(
    ack: oneshot::Receiver<()>,
    stop: &mut watch::Receiver<bool>,
    deadline: tokio::time::Instant,
) -> bool {
    if *stop.borrow() || tokio::time::Instant::now() >= deadline {
        return false;
    }
    tokio::select! {biased;_=stop.changed()=>false,_=tokio::time::sleep_until(deadline)=>false,result=ack=>result.is_ok()&&!*stop.borrow()}
}
fn cancel_all(
    actor: &CatalogActor,
    active: &BTreeMap<RunKey, (TeamWaveDispatchTicket, Cancellation)>,
) {
    for (ticket, cancellation) in active.values() {
        if !cancellation.is_cancelled() {
            if let Ok(snapshot) = actor.snapshot() {
                let _ = actor.cancel_team_wave_ticket(snapshot.revision, ticket);
            }
            cancellation.cancel();
        }
    }
}
