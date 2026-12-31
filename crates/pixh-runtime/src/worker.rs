//! Explicitly enabled native worker for an already admitted private catalog.
//! No Tauri/IPC registration, autostart, provider setup, credential import,
//! profile migration, or reconstruction of an old execution. Native host must
//! authorize each ConfirmedRun; this type is not renderer-deserializable.
use super::{ApprovedRun, RunCompletion, RuntimeError, RuntimeOwner};
use pixh_core::RunKey;
use pixh_provider::{
    registry::{Operation, ProfileSummary, ProfileVersion, ProviderRegistry},
    transport::{Timeouts, Transport},
};
use pixh_store::{CatalogActor, CommitReceipt, RequestId, StoreError, TranscriptScope};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc as sync,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::{mpsc, watch};

const MAILBOX: usize = 16;
const ACK_WAIT: Duration = Duration::from_secs(30);
// First isolated native worker contract. Later product activation must
// explicitly review longer wall limits and shutdown policy.
const MAX_WORKER_WALL: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum WorkerError {
    Runtime(RuntimeError),
    Store(StoreError),
    RuntimeDisabled,
    InvalidTimeout,
    WrongWorker,
    Busy,
    Inactive,
    QueueFull,
    Closed,
    OutcomeUnknown,
    Startup,
    Join,
}
impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Runtime(_) => "model operation did not complete normally",
            Self::Store(_) => "catalog operation refused",
            Self::RuntimeDisabled => "native model runtime disabled",
            Self::InvalidTimeout => "worker wall bound refused",
            Self::WrongWorker => "authorization belongs to another runtime worker",
            Self::Busy => "native model worker busy",
            Self::Inactive => "no matching owned active execution",
            Self::QueueFull => "worker mailbox full; not admitted",
            Self::Closed => "native worker closed",
            Self::OutcomeUnknown => "worker acknowledgement unknown; reconcile",
            Self::Startup => "native runtime worker unavailable",
            Self::Join => "native runtime worker join failed",
        })
    }
}
impl std::error::Error for WorkerError {}

/// Native caller attests real user approval of this precise operation. The
/// process-local marker cannot cross worker/registry incarnation. No Clone,
/// Serialize, Debug, renderer constructor or public credential access.
pub struct ConfirmedRun {
    identity: Arc<()>,
    scope: TranscriptScope,
    user: RequestId,
    expected_revision: u64,
    context_sha256: [u8; 32],
    profile: ProfileVersion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionReceipt {
    pub key: RunKey,
    pub user_message: RequestId,
    pub revision: u64,
}

/// Actual fresh durable admission with exactly one local terminal reply
/// channel. Dropping the ticket does not permit another request.
pub struct RunTicket {
    pub admission: AdmissionReceipt,
    completion: sync::Receiver<Result<RunCompletion, RuntimeError>>,
}
impl RunTicket {
    /// Native worker caller only, never UI event-loop blocking. Timeout is
    /// uncertainty, not a signal to retry or reconstruct the request.
    pub fn wait(self, timeout: Duration) -> Result<RunCompletion, WorkerError> {
        self.completion
            .recv_timeout(timeout)
            .map_err(|_| WorkerError::OutcomeUnknown)?
            .map_err(WorkerError::Runtime)
    }
}

type Reply<T> = sync::SyncSender<Result<T, WorkerError>>;
enum Message {
    Start(ConfirmedRun, Reply<RunTicket>),
    Cancel(RunKey, u64, Reply<CommitReceipt>),
    Profiles(Reply<Vec<ProfileSummary>>),
}
impl Message {
    fn closed(self) {
        match self {
            Self::Start(_, reply) => {
                let _ = reply.send(Err(WorkerError::Closed));
            }
            Self::Cancel(_, _, reply) => {
                let _ = reply.send(Err(WorkerError::Closed));
            }
            Self::Profiles(reply) => {
                let _ = reply.send(Err(WorkerError::Closed));
            }
        }
    }
}

/// Cloneable mailbox handle contains neither catalog nor registry, never a
/// raw cancellation token. Handles retained after shutdown fail closed.
#[derive(Clone)]
pub struct NativeRuntimeHandle {
    sender: mpsc::Sender<Message>,
    accepting: Arc<AtomicBool>,
    identity: Arc<()>,
}
impl NativeRuntimeHandle {
    /// Native trusted host ONLY, after real approval of actual scoped context
    /// and profile. First rehearsal uses only explicitly configured fixture.
    /// Never expose as an unconditional IPC command or renderer boolean.
    pub fn confirmed_by_host(
        &self,
        scope: TranscriptScope,
        user: RequestId,
        expected_revision: u64,
        context_sha256: [u8; 32],
        profile: ProfileVersion,
    ) -> ConfirmedRun {
        ConfirmedRun {
            identity: self.identity.clone(),
            scope,
            user,
            expected_revision,
            context_sha256,
            profile,
        }
    }
    fn call<T>(&self, message: impl FnOnce(Reply<T>) -> Message) -> Result<T, WorkerError> {
        if !self.accepting.load(Ordering::Acquire) {
            return Err(WorkerError::Closed);
        }
        let (tx, rx) = sync::sync_channel(1);
        self.sender
            .try_send(message(tx))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => WorkerError::QueueFull,
                mpsc::error::TrySendError::Closed(_) => WorkerError::Closed,
            })?;
        rx.recv_timeout(ACK_WAIT)
            .map_err(|_| WorkerError::OutcomeUnknown)?
    }
    pub fn start_run(&self, approved: ConfirmedRun) -> Result<RunTicket, WorkerError> {
        self.call(|reply| Message::Start(approved, reply))
    }
    pub fn cancel(
        &self,
        key: RunKey,
        expected_revision: u64,
    ) -> Result<CommitReceipt, WorkerError> {
        self.call(|reply| Message::Cancel(key, expected_revision, reply))
    }
    pub fn profiles(&self) -> Result<Vec<ProfileSummary>, WorkerError> {
        self.call(Message::Profiles)
    }
}

/// Thread owner. Call shutdown off the UI thread; success means actual thread
/// join, not provider remote cancellation or durable acknowledgement.
pub struct NativeRuntimeWorker {
    handle: NativeRuntimeHandle,
    stop: watch::Sender<bool>,
    thread: Option<JoinHandle<()>>,
}
impl NativeRuntimeWorker {
    /// Takes the preconfigured trusted registry by ownership, sharing only
    /// the already admitted single CatalogActor. No automatic profile
    /// creation or v2 migration. Default runtime:false refuses startup.
    pub fn start(
        actor: Arc<CatalogActor>,
        registry: ProviderRegistry,
        timeouts: Timeouts,
    ) -> Result<Self, WorkerError> {
        if !actor
            .snapshot()
            .map_err(WorkerError::Store)?
            .capabilities
            .runtime
        {
            return Err(WorkerError::RuntimeDisabled);
        }
        if timeouts.overall > MAX_WORKER_WALL {
            return Err(WorkerError::InvalidTimeout);
        }
        let (sender, receiver) = mpsc::channel(MAILBOX);
        let (stop, stop_rx) = watch::channel(false);
        let identity = Arc::new(());
        let accepting = Arc::new(AtomicBool::new(true));
        let worker_identity = identity.clone();
        let worker_accepting = accepting.clone();
        let (ready_tx, ready_rx) = sync::sync_channel(1);
        let thread = thread::Builder::new()
            .name("pixh-native-runtime".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let Ok(runtime) = result else {
                    let _ = ready_tx.send(Err(WorkerError::Startup));
                    return;
                };
                runtime.block_on(async move {
                    let Ok(transport) = Transport::new(timeouts) else {
                        let _ = ready_tx.send(Err(WorkerError::Startup));
                        return;
                    };
                    if ready_tx.send(Ok(())).is_err() {
                        return;
                    }
                    run_worker(
                        actor,
                        registry,
                        transport,
                        worker_identity,
                        receiver,
                        stop_rx,
                    )
                    .await;
                });
                worker_accepting.store(false, Ordering::Release);
            })
            .map_err(|_| WorkerError::Startup)?;
        let mut worker = Self {
            handle: NativeRuntimeHandle {
                sender,
                accepting,
                identity,
            },
            stop,
            thread: Some(thread),
        };
        match ready_rx.recv_timeout(ACK_WAIT) {
            Ok(Ok(())) => Ok(worker),
            Ok(Err(error)) => {
                worker.stop_and_join()?;
                Err(error)
            }
            Err(_) => {
                worker.stop_and_join()?;
                Err(WorkerError::OutcomeUnknown)
            }
        }
    }
    pub fn handle(&self) -> NativeRuntimeHandle {
        self.handle.clone()
    }
    pub fn shutdown(mut self) -> Result<(), WorkerError> {
        self.stop_and_join()
    }
    fn stop_and_join(&mut self) -> Result<(), WorkerError> {
        self.handle.accepting.store(false, Ordering::Release);
        self.stop.send_replace(true);
        if let Some(thread) = self.thread.take() {
            thread.join().map_err(|_| WorkerError::Join)?;
        }
        Ok(())
    }
}
impl Drop for NativeRuntimeWorker {
    fn drop(&mut self) {
        // Safety fallback: never silently detach a provider task/profile.
        // Explicit worker shutdown should be called off UI event loop.
        let _ = self.stop_and_join();
    }
}

fn close_queue(receiver: &mut mpsc::Receiver<Message>) {
    receiver.close();
    while let Ok(message) = receiver.try_recv() {
        message.closed();
    }
}

async fn run_worker(
    actor: Arc<CatalogActor>,
    registry: ProviderRegistry,
    transport: Transport,
    identity: Arc<()>,
    mut receiver: mpsc::Receiver<Message>,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        if *stop.borrow() {
            break;
        }
        let message = tokio::select! {
            biased;
            _=stop.changed()=>break,
            message=receiver.recv()=>match message{Some(message)=>message,None=>break},
        };
        match message {
            Message::Profiles(reply) => {
                let _ = reply.send(Ok(registry.list()));
            }
            Message::Cancel(_, _, reply) => {
                let _ = reply.send(Err(WorkerError::Inactive));
            }
            Message::Start(approved, reply) => {
                if *stop.borrow() {
                    let _ = reply.send(Err(WorkerError::Closed));
                    break;
                }
                if !Arc::ptr_eq(&identity, &approved.identity) {
                    let _ = reply.send(Err(WorkerError::WrongWorker));
                    continue;
                }
                let owner = RuntimeOwner::new(&actor, &registry, &transport);
                let consent = ApprovedRun::confirmed_by_host(
                    approved.scope,
                    approved.user,
                    approved.expected_revision,
                    approved.context_sha256,
                    approved.profile,
                    registry.confirmed_approval(approved.profile, Operation::Dispatch),
                );
                let run = match owner.admit(consent) {
                    Ok(run) => run,
                    Err(error) => {
                        let _ = reply.send(Err(WorkerError::Runtime(error)));
                        continue;
                    }
                };
                let key = run.key();
                let (completion_tx, completion) = sync::sync_channel(1);
                let ticket = RunTicket {
                    admission: AdmissionReceipt {
                        key,
                        user_message: approved.user,
                        revision: run.admission_revision(),
                    },
                    completion,
                };
                if reply.send(Ok(ticket)).is_err() {
                    // Receipt receiver disappeared before first provider poll.
                    // Unique owner can prove no attempt. No effect/retry.
                    let _ = run.abandon_before_dispatch();
                    continue;
                }
                if *stop.borrow() {
                    let _ = completion_tx.send(Err(run.abandon_before_dispatch()));
                    break;
                }
                let cancel = run.cancel_handle();
                let execution = run.execute();
                tokio::pin!(execution);
                let mut closing = false;
                // Existing transport bounded overall/idle timeout protects
                // join even if a cancellation CAS is rejected/unknown.
                let result = loop {
                    tokio::select! {
                        biased;
                        _=stop.changed(), if !closing=>{
                            closing=true;
                            close_queue(&mut receiver);
                            if let Ok(snapshot)=actor.snapshot(){
                                let _=cancel.cancel(snapshot.revision);
                            }
                            // Shutdown is a local safety stop even if its
                            // durable cancel CAS was refused/unavailable.
                            // Never claim that the latch or remote stop won.
                            cancel.halt_local_for_shutdown();
                        }
                        result=&mut execution=>break result,
                        message=receiver.recv(), if !closing=>{
                            match message{
                                Some(Message::Start(_,reply))=>{let _=reply.send(Err(WorkerError::Busy));}
                                Some(Message::Profiles(reply))=>{let _=reply.send(Ok(registry.list()));}
                                Some(Message::Cancel(target,revision,reply))=>{
                                    let result=if target==key{
                                        cancel.cancel(revision).map_err(WorkerError::Runtime)
                                    }else{Err(WorkerError::Inactive)};
                                    let _=reply.send(result);
                                }
                                None=>{
                                    closing=true;
                                    if let Ok(snapshot)=actor.snapshot(){
                                        let _=cancel.cancel(snapshot.revision);
                                    }
                                    cancel.halt_local_for_shutdown();
                                }
                            }
                        }
                    }
                };
                let _ = completion_tx.send(result);
                if closing {
                    break;
                }
            }
        }
    }
    close_queue(&mut receiver);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{RunPhase, WorkspaceEpoch, WorkspaceId};
    use pixh_host::HostProfile;
    use pixh_provider::{
        profile::AuthenticationMode,
        registry::{ApprovedProfile, ModelId},
        transport::Endpoint,
    };
    use pixh_store::{HostCapabilities, ModelEndReason};
    use std::{fs, net::TcpListener, path::PathBuf};

    // Fixed private disposable test only; no default/user profile paths.
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dropped_admission_receiver_ends_exact_unpolled_run_without_post() {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("pixh-worker-abandoned-{}", std::process::id()));
        // Exclusive creation before constructing the deletion guard; never
        // remove a pre-existing path even if a previous fixture left it.
        let builder = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut b = fs::DirBuilder::new();
                b.mode(0o700);
                b
            }
            #[cfg(not(unix))]
            {
                fs::DirBuilder::new()
            }
        };
        builder.create(&path).unwrap();
        let scratch = Scratch(path);
        let actor = Arc::new(
            CatalogActor::open_with_body_storage(
                HostProfile::open(&scratch.0.join("profile")).unwrap(),
                HostCapabilities {
                    runtime: true,
                    teams: true,
                },
            )
            .unwrap(),
        );
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 1)
            .unwrap();
        let user = actor
            .append_user_message_local(1, scope, "lost ack input")
            .unwrap()
            .request_id;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut registry = ProviderRegistry::new();
        let profile = registry
            .create(ApprovedProfile::confirmed_by_host(
                Endpoint::loopback_http(&format!(
                    "http://{}/v1/chat/completions",
                    listener.local_addr().unwrap()
                ))
                .unwrap(),
                ModelId::new("fixture").unwrap(),
                AuthenticationMode::Anonymous,
            ))
            .unwrap();
        let worker = NativeRuntimeWorker::start(
            actor.clone(),
            registry,
            Timeouts {
                connect: Duration::from_secs(3),
                idle: Duration::from_secs(5),
                overall: Duration::from_secs(10),
            },
        )
        .unwrap();
        let handle = worker.handle();
        let context = actor.read_model_context(scope, user, 2).unwrap();
        let (reply, receiver) = sync::sync_channel(1);
        drop(receiver);
        let approved = handle.confirmed_by_host(scope, user, 2, context.sha256, profile.version);
        assert!(
            handle
                .sender
                .try_send(Message::Start(approved, reply))
                .is_ok()
        );
        // FIFO barrier on the same mailbox after the real lost receipt.
        assert_eq!(handle.profiles().unwrap(), vec![profile]);
        let status = actor.read_model_for_user(scope, user, 4).unwrap().unwrap();
        assert_eq!(status.run.phase, RunPhase::Closed);
        assert_eq!(status.termination, Some(ModelEndReason::NotAttempted));
        assert!(status.run.result_id.is_none());
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        worker.shutdown().unwrap();
        Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
    }
}
