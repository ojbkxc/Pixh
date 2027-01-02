//! Native-only, single persisted-registry model discovery on the existing
//! runtime worker. No renderer approval token, credential, or second owner.
use super::*;
use pixh_provider::{
    models::{ModelsProbeOperation, ModelsProbeOutcome, ModelsProbeResult},
    registry::models_probe::ModelsProbeChallenge,
    transport::Cancellation,
};

/// Native trusted input. The exact URL is user-supplied; no inferred endpoint.
pub struct ModelsProbeRequest {
    pub catalog_revision: u64,
    pub profile: ProfileVersion,
    pub destination: String,
}

/// Private native-only prompt data. Never log or serialize these URLs.
pub struct ModelsProbeDisplay {
    pub catalog_revision: u64,
    pub profile: ProfileVersion,
    pub profile_destination: String,
    pub probe_destination: String,
    pub credential_status: CredentialStatus,
}

pub struct ModelsProbePrompt {
    identity: ConsentIdentity,
    display: ModelsProbeDisplay,
}
impl ModelsProbePrompt {
    pub fn display(&self) -> &ModelsProbeDisplay {
        &self.display
    }
}

pub(super) struct PendingProbe {
    slot: Arc<()>,
    pub(super) deadline: tokio::time::Instant,
    challenge: ModelsProbeChallenge,
    catalog_revision: u64,
    profile: ProfileVersion,
}

pub(super) struct ProbeTicket {
    acknowledgement: tokio::sync::oneshot::Sender<()>,
    completion: sync::Receiver<Result<ModelsProbeResult, WorkerError>>,
}

pub(super) enum ProbeMessage {
    Preview(ModelsProbeRequest, Reply<ModelsProbePrompt>),
    Approve(ConsentIdentity, Reply<ProbeTicket>),
    Dismiss(ConsentIdentity, Reply<()>),
}
impl ProbeMessage {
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

impl NativeRuntimeHandle {
    pub fn preview_models_probe(
        &self,
        request: ModelsProbeRequest,
    ) -> Result<ModelsProbePrompt, WorkerError> {
        self.call(|reply| Message::Probe(ProbeMessage::Preview(request, reply)))
    }

    /// Trusted host invokes only after actual native approval of both URLs.
    /// Positive mailbox receipt comes before a second acknowledgement permits
    /// one GET to be polled. Lost acknowledgement never starts a request.
    pub fn approve_models_probe_by_host(
        &self,
        prompt: ModelsProbePrompt,
    ) -> Result<ModelsProbeResult, WorkerError> {
        let ticket =
            self.call(|reply| Message::Probe(ProbeMessage::Approve(prompt.identity, reply)))?;
        ticket
            .acknowledgement
            .send(())
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        ticket
            .completion
            .recv_timeout(ACK_WAIT + Duration::from_secs(2))
            .map_err(|_| WorkerError::OutcomeUnknown)?
    }

    pub fn dismiss_models_probe(&self, prompt: ModelsProbePrompt) -> Result<(), WorkerError> {
        self.call(|reply| Message::Probe(ProbeMessage::Dismiss(prompt.identity, reply)))
    }
}

fn take_pending_probe(
    pending: &mut Option<PendingProbe>,
    worker: &Arc<()>,
    decision: ConsentIdentity,
) -> Result<PendingProbe, WorkerError> {
    if !Arc::ptr_eq(worker, &decision.worker) {
        return Err(WorkerError::WrongWorker);
    }
    if !pending
        .as_ref()
        .is_some_and(|value| Arc::ptr_eq(&value.slot, &decision.slot))
    {
        return Err(WorkerError::ConsentInactive);
    }
    let value = pending.take().ok_or(WorkerError::ConsentInactive)?;
    if tokio::time::Instant::now() >= value.deadline {
        return Err(WorkerError::ConsentInactive);
    }
    Ok(value)
}

pub(super) struct ProbeContext<'a> {
    pub(super) actor: &'a CatalogActor,
    pub(super) registry: &'a ProviderRegistry,
    pub(super) generation: &'a WorkerGeneration,
    pub(super) transport: &'a Transport,
    pub(super) identity: &'a Arc<()>,
    pub(super) consent_ttl: Duration,
    pub(super) receiver: &'a mut mpsc::Receiver<Message>,
    pub(super) stop: &'a mut watch::Receiver<bool>,
}

impl ProbeContext<'_> {
    fn verify(&self, catalog_revision: u64, profile: ProfileVersion) -> Result<(), WorkerError> {
        let WorkerGeneration::Persisted(generation) = self.generation else {
            return Err(WorkerError::RuntimeDisabled);
        };
        if generation.catalog_revision != catalog_revision
            || generation.version.id != profile.id().get()
            || generation.version.revision != profile.revision()
        {
            return Err(WorkerError::ConsentInactive);
        }
        self.generation.verify_current(self.actor)?;
        let snapshot = self.actor.snapshot().map_err(WorkerError::Store)?;
        if !snapshot.capabilities.runtime
            || snapshot
                .runs
                .iter()
                .any(|run| matches!(run.phase, "dispatch-uncertain" | "running" | "stopping"))
        {
            return Err(WorkerError::Busy);
        }
        Ok(())
    }

    fn preview(
        &self,
        request: ModelsProbeRequest,
    ) -> Result<(ModelsProbePrompt, PendingProbe), WorkerError> {
        self.verify(request.catalog_revision, request.profile)?;
        let challenge = self
            .registry
            .prepare_models_probe(
                request.profile,
                &request.destination,
                ModelsProbeOperation::ListModels,
            )
            .map_err(|e| WorkerError::Runtime(e.into()))?;
        let view = self
            .registry
            .models_probe_consent_view(&challenge)
            .map_err(|e| WorkerError::Runtime(e.into()))?;
        // First native product scope is anonymous only. The model-list
        // response is server-controlled; do not let a credentialed endpoint
        // reflect owned key material into a renderer-bound model ID.
        if view.credential_status() != CredentialStatus::Anonymous {
            return Err(WorkerError::ConsentInactive);
        }
        let slot = Arc::new(());
        let prompt = ModelsProbePrompt {
            identity: ConsentIdentity {
                worker: self.identity.clone(),
                slot: slot.clone(),
            },
            display: ModelsProbeDisplay {
                catalog_revision: request.catalog_revision,
                profile: view.profile_version(),
                profile_destination: view.profile_destination().to_owned(),
                probe_destination: view.probe_destination().to_owned(),
                credential_status: view.credential_status(),
            },
        };
        Ok((
            prompt,
            PendingProbe {
                slot,
                deadline: tokio::time::Instant::now() + self.consent_ttl,
                challenge,
                catalog_revision: request.catalog_revision,
                profile: request.profile,
            },
        ))
    }

    pub(super) async fn handle(
        &mut self,
        message: ProbeMessage,
        pending: &mut Option<PendingProbe>,
        other_busy: bool,
    ) -> bool {
        if *self.stop.borrow() {
            message.reject(WorkerError::Closed);
            return true;
        }
        match message {
            ProbeMessage::Preview(request, reply) => {
                if other_busy || pending.is_some() {
                    let _ = reply.send(Err(WorkerError::Busy));
                    return false;
                }
                match self.preview(request) {
                    Ok((prompt, value)) => {
                        if reply.send(Ok(prompt)).is_ok() {
                            *pending = Some(value);
                        }
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
                false
            }
            ProbeMessage::Dismiss(decision, reply) => {
                let _ =
                    reply.send(take_pending_probe(pending, self.identity, decision).map(|_| ()));
                false
            }
            ProbeMessage::Approve(decision, reply) => {
                let approved = match take_pending_probe(pending, self.identity, decision) {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        return false;
                    }
                };
                if other_busy {
                    let _ = reply.send(Err(WorkerError::Busy));
                    return false;
                }
                if let Err(error) = self.verify(approved.catalog_revision, approved.profile) {
                    let _ = reply.send(Err(error));
                    return false;
                }
                let (acknowledgement, ack) = tokio::sync::oneshot::channel();
                let (complete, completion) = sync::sync_channel(1);
                let ticket = ProbeTicket {
                    acknowledgement,
                    completion,
                };
                if reply.send(Ok(ticket)).is_err() {
                    return false;
                }
                let positive = tokio::select! {
                    biased;
                    _=self.stop.changed()=>return true,
                    result=ack=>result.is_ok(),
                    _=tokio::time::sleep_until(approved.deadline)=>false,
                };
                if !positive
                    || *self.stop.borrow()
                    || tokio::time::Instant::now() >= approved.deadline
                {
                    let _ = complete.send(Err(WorkerError::ConsentInactive));
                    return *self.stop.borrow();
                }
                if let Err(error) = self.verify(approved.catalog_revision, approved.profile) {
                    let _ = complete.send(Err(error));
                    return false;
                }
                let confirmation = match self
                    .registry
                    .confirm_models_probe_by_host(approved.challenge)
                {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = complete.send(Err(WorkerError::Runtime(error.into())));
                        return false;
                    }
                };
                if *self.stop.borrow() || tokio::time::Instant::now() >= approved.deadline {
                    let _ = complete.send(Err(WorkerError::ConsentInactive));
                    return *self.stop.borrow();
                }
                let cancellation = Cancellation::new();
                let execution =
                    self.registry
                        .execute_models_probe(confirmation, self.transport, &cancellation);
                tokio::pin!(execution);
                let mut closing = false;
                let result = loop {
                    tokio::select! {
                        biased;
                        _=self.stop.changed(),if !closing=>{closing=true;close_queue(self.receiver);cancellation.cancel();}
                        result=&mut execution=>break result,
                        message=self.receiver.recv(),if !closing=>{
                            if let Some(message)=message{message.reject(WorkerError::Busy);}else{closing=true;cancellation.cancel();}
                        }
                    }
                };
                // Do not return a result for a changed catalog generation.
                let result = if closing {
                    Err(WorkerError::Closed)
                } else {
                    self.verify(approved.catalog_revision, approved.profile)
                        .and_then(|()| match result {
                            Ok(ModelsProbeOutcome::Models(models)) => Ok(models),
                            Ok(ModelsProbeOutcome::Reachability(_)) => {
                                Err(WorkerError::OutcomeUnknown)
                            }
                            Err(error) => Err(WorkerError::Runtime(error.into())),
                        })
                };
                let _ = complete.send(result);
                closing
            }
        }
    }
}
