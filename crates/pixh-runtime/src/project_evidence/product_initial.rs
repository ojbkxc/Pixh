//! Candidate-only C5 owner handoff. Real store-issued one-shot slot plus
//! exact provider preparation, independent positive ACK, and a fresh
//! held-grant/current-registry comparison. The sole private owner effect
//! seam returns actual verified tool evidence to the future actor settlement.
//! No renderer/default route is enabled. Continuation has its own
//! actor-issued disclosure and ACK handoff, never automatic.
use super::*;
use pixh_provider::{
    registry::project_evidence::Error as ProviderProjectError,
    transport::{Cancellation, Transport},
};
use pixh_store::{
    ConsumedProjectInitialProductArm, LiveGrantObservation, ProjectInitialProductTicket,
};
use std::time::Duration;
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};

const PRODUCT_ACK_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AckFailure {
    Closed,
    Timeout,
    Lost,
}

mod native_owner;
mod product_continuation;
pub use native_owner::NativeProjectCancellation;
pub(crate) use native_owner::ProductOperationStart;
pub use native_owner::{
    NativeProjectDisclosurePrompt, NativeProjectDispatchReceipt, NativeProjectInitialDisplay,
    NativeProjectInitialPrompt, NativeProjectLocalPrompt, NativeProjectOperation,
    NativeProjectOutcome, NativeProjectPhase,
};

struct ProductDispatchAck {
    key: RunKey,
    fence: DispatchFence,
    revision: u64,
    acknowledgement: oneshot::Sender<()>,
}

impl ProductDispatchAck {
    fn key(&self) -> RunKey {
        self.key
    }
    fn fence(&self) -> DispatchFence {
        self.fence
    }
    fn revision(&self) -> u64 {
        self.revision
    }
    fn acknowledge(self) -> Result<(), AckFailure> {
        self.acknowledgement.send(()).map_err(|_| AckFailure::Lost)
    }
}

fn issue_ack(
    key: RunKey,
    fence: DispatchFence,
    revision: u64,
) -> (ProductDispatchAck, oneshot::Receiver<()>, Instant) {
    let (acknowledgement, acknowledged) = oneshot::channel();
    (
        ProductDispatchAck {
            key,
            fence,
            revision,
            acknowledgement,
        },
        acknowledged,
        Instant::now() + PRODUCT_ACK_WAIT,
    )
}

struct AwaitingProductInitial {
    ticket: ProjectInitialProductTicket,
    preparation: VerifiedInitialPreparation,
    acknowledged: oneshot::Receiver<()>,
    deadline: Instant,
}

struct AcknowledgedProductInitial {
    ticket: ProjectInitialProductTicket,
    preparation: VerifiedInitialPreparation,
}

// Preserve consumed actor slot and exact preparation on every refusal.
// Dropping them would not mean cancellation, no effect or durable closure.
struct RefusedProductInitial {
    ticket: ProjectInitialProductTicket,
    preparation: VerifiedInitialPreparation,
}

struct ReadyProductInitial<'a> {
    ticket: ProjectInitialProductTicket,
    preparation: VerifiedInitialPreparation,
    // Retain the genuinely held protected-root observation throughout a
    // future immediate admission/effect handoff; not a raw path or permit.
    grant: &'a LiveGrantObservation<'a>,
    actor: &'a CatalogActor,
    registry: &'a ProviderRegistry,
    authority: &'a ProjectProviderAuthority,
}

impl AwaitingProductInitial {
    fn new(consumed: ConsumedProjectInitialProductArm) -> (Self, ProductDispatchAck) {
        let (ticket, preparation) = consumed.into_dispatch();
        let (ack, acknowledged, deadline) =
            issue_ack(ticket.key(), ticket.fence(), ticket.revision());
        (
            Self {
                ticket,
                preparation,
                acknowledged,
                deadline,
            },
            ack,
        )
    }

    async fn wait(
        self,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<AcknowledgedProductInitial, (Box<RefusedProductInitial>, AckFailure)> {
        let Self {
            ticket,
            preparation,
            acknowledged,
            deadline,
        } = self;
        match wait_for_ack(acknowledged, stop, deadline).await {
            Ok(()) => Ok(AcknowledgedProductInitial {
                ticket,
                preparation,
            }),
            Err(reason) => Err((
                Box::new(RefusedProductInitial {
                    ticket,
                    preparation,
                }),
                reason,
            )),
        }
    }
}

fn stopping(stop: &watch::Receiver<bool>) -> bool {
    *stop.borrow() || !matches!(stop.has_changed(), Ok(false))
}

// A buffered receipt, dropped sender or elapsed deadline is never consent.
// Stop wins over a simultaneously ready positive acknowledgement.
async fn wait_for_ack(
    acknowledged: oneshot::Receiver<()>,
    stop: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> Result<(), AckFailure> {
    if stopping(stop) {
        return Err(AckFailure::Closed);
    }
    if Instant::now() >= deadline {
        return Err(AckFailure::Timeout);
    }
    let result = tokio::select! {
        biased;
        _=stop.changed()=>Err(AckFailure::Closed),
        _=tokio::time::sleep_until(deadline)=>Err(AckFailure::Timeout),
        received=acknowledged=>received.map_err(|_| AckFailure::Lost),
    };
    if stopping(stop) {
        return Err(AckFailure::Closed);
    }
    if result.is_ok() && Instant::now() >= deadline {
        return Err(AckFailure::Timeout);
    }
    result
}

impl AcknowledgedProductInitial {
    fn verify_current<'a>(
        self,
        actor: &'a CatalogActor,
        registry: &'a ProviderRegistry,
        authority: &'a ProjectProviderAuthority,
        grant: &'a LiveGrantObservation<'a>,
        stop: &watch::Receiver<bool>,
    ) -> Result<ReadyProductInitial<'a>, (Box<RefusedProductInitial>, RuntimeError)> {
        // Exact same live actor/slot, current scope revision, protected
        // root and persisted enabled provider generation. The provider
        // checks immutable canonical body and its original incarnation.
        let checked = check_current(
            actor,
            registry,
            authority,
            grant,
            &self.ticket,
            &self.preparation,
            stop,
        );
        match checked {
            Ok(()) => Ok(ReadyProductInitial {
                ticket: self.ticket,
                preparation: self.preparation,
                grant,
                actor,
                registry,
                authority,
            }),
            Err(error) => Err((
                Box::new(RefusedProductInitial {
                    ticket: self.ticket,
                    preparation: self.preparation,
                }),
                error,
            )),
        }
    }
}

fn current_product_provider(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    authority: &ProjectProviderAuthority,
) -> Result<(ApprovedProviderMetadata, ProfileVersion, ModelId), RuntimeError> {
    authority.verify_current(actor, registry)?;
    let metadata =
        actor.enabled_provider_metadata(authority.catalog_revision, authority.version)?;
    let profile = profile_version(authority.version)?;
    let model = ModelId::new(metadata.model())?;
    Ok((metadata, profile, model))
}

fn check_current(
    actor: &CatalogActor,
    registry: &ProviderRegistry,
    authority: &ProjectProviderAuthority,
    grant: &LiveGrantObservation<'_>,
    ticket: &ProjectInitialProductTicket,
    preparation: &VerifiedInitialPreparation,
    stop: &watch::Receiver<bool>,
) -> Result<(), RuntimeError> {
    if stopping(stop) {
        return Err(RuntimeError::Inactive);
    }
    actor.check_project_initial_product_slot(grant, ticket)?;
    let (metadata, profile, model) = current_product_provider(actor, registry, authority)?;
    let required = provider_requirement(&metadata, profile, &model, authority.transport)?;
    registry
        .verify_native_project_initial_comparison(&authority.provider, &required, preparation)
        .map_err(|_| RuntimeError::BindingMismatch)?;
    actor.check_project_initial_product_slot(grant, ticket)?;
    if stopping(stop) {
        return Err(RuntimeError::Inactive);
    }
    Ok(())
}

// After entry into the effect substrate even an error can mean a remotely
// observed request. The original actor ticket is retained; only later
// actor settlement can commit Requested or close Unknown.
struct ProductInitialTransportResult {
    ticket: ProjectInitialProductTicket,
    evidence: Result<VerifiedInitialToolRequest, ProviderProjectError>,
}

impl ReadyProductInitial<'_> {
    async fn execute(
        self,
        transport: &Transport,
        cancellation: &Cancellation,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<ProductInitialTransportResult, (Box<RefusedProductInitial>, RuntimeError)> {
        let Self {
            ticket,
            preparation,
            grant,
            actor,
            registry,
            authority,
        } = self;
        // All comparisons are repeated immediately before constructing the
        // one-shot provider future. The native owner retains exclusive
        // admission and the real grant guard across this call.
        let current = (|| {
            check_current(
                actor,
                registry,
                authority,
                grant,
                &ticket,
                &preparation,
                stop,
            )?;
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Inactive);
            }
            let metadata =
                actor.enabled_provider_metadata(authority.catalog_revision, authority.version)?;
            let profile = profile_version(authority.version)?;
            let model = ModelId::new(metadata.model())?;
            actor.check_project_initial_product_slot(grant, &ticket)?;
            if stopping(stop) || cancellation.is_cancelled() {
                return Err(RuntimeError::Inactive);
            }
            Ok((metadata, profile, model))
        })();
        let (metadata, profile, model) = match current {
            Ok(current) => current,
            Err(error) => {
                return Err((
                    Box::new(RefusedProductInitial {
                        ticket,
                        preparation,
                    }),
                    error,
                ));
            }
        };
        let required = match provider_requirement(&metadata, profile, &model, authority.transport) {
            Ok(required) => required,
            Err(error) => {
                return Err((
                    Box::new(RefusedProductInitial {
                        ticket,
                        preparation,
                    }),
                    error,
                ));
            }
        };
        let execution = registry.execute_product_initial_substrate(
            &authority.provider,
            &required,
            preparation,
            transport,
            cancellation,
        );
        tokio::pin!(execution);
        // Stop wins before the first poll and cancels the very same future
        // thereafter; await its real terminal result, never detach/retry.
        let evidence = tokio::select! {
            biased;
            _=stop.changed()=>{cancellation.cancel(); execution.await},
            result=&mut execution=>result,
        };
        Ok(ProductInitialTransportResult { ticket, evidence })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_positive_ack_accepts_not_buffered_drop_timeout_or_shutdown() {
        let short = Duration::from_millis(10);
        let (stop_tx, mut stop) = watch::channel(false);
        let (tx, rx) = oneshot::channel();
        tx.send(()).unwrap();
        assert_eq!(
            wait_for_ack(rx, &mut stop, Instant::now() + short).await,
            Ok(())
        );
        let (tx, rx) = oneshot::channel();
        drop(tx);
        assert_eq!(
            wait_for_ack(rx, &mut stop, Instant::now() + short).await,
            Err(AckFailure::Lost)
        );
        let (_held, rx) = oneshot::channel();
        assert_eq!(
            wait_for_ack(rx, &mut stop, Instant::now() + short).await,
            Err(AckFailure::Timeout)
        );
        let (tx, rx) = oneshot::channel();
        tx.send(()).unwrap();
        assert_eq!(
            wait_for_ack(rx, &mut stop, Instant::now()).await,
            Err(AckFailure::Timeout)
        );
        let (tx, rx) = oneshot::channel();
        tx.send(()).unwrap();
        stop_tx.send(true).unwrap();
        assert_eq!(
            wait_for_ack(rx, &mut stop, Instant::now() + short).await,
            Err(AckFailure::Closed)
        );
        let (stop_tx, mut stop) = watch::channel(false);
        let (tx, rx) = oneshot::channel();
        tx.send(()).unwrap();
        drop(stop_tx);
        assert_eq!(
            wait_for_ack(rx, &mut stop, Instant::now() + short).await,
            Err(AckFailure::Closed)
        );
    }
}

#[cfg(test)]
mod actual_product_owner {
    use super::product_continuation::{AwaitingProductDisclosure, CurrentDisclosure};
    use super::*;
    use pixh_core::{WorkspaceEpoch, WorkspaceId};
    use pixh_host::HostProfile;
    use pixh_project::{CurrentWorkspace, FIXTURE_PROJECT_TEXT, OwnedProductGrantFixture};
    use pixh_provider::{
        project_tool::Tool,
        registry::project_evidence::product_wire::ProductContinuationCandidate,
        registry::{ActivationCredential, ApprovedProfile},
        transport::{Endpoint, Timeouts},
    };
    use pixh_store::{
        HostCapabilities, ProfileState, TeamAction, TeamMemberProfileRequest,
        team_domain::{Command as TeamCommand, MemberKind, TaskKind},
    };
    use std::{
        fs, io,
        io::{Read, Write},
        net::TcpListener,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        thread,
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let parent = std::env::temp_dir().canonicalize().unwrap();
            loop {
                let path = parent.join(format!(
                    "pixh-c5-runtime-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::DirBuilder::new().mode(0o700).create(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(e) => panic!("owned test profile unavailable: {e}"),
                }
            }
        }
        fn profile(&self) -> HostProfile {
            HostProfile::open(&self.0).unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn create_product_actor(scratch: &Scratch) -> (CatalogActor, Scope, TaskId, u64) {
        let scope = Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Owned C5", 2)
            .unwrap();
        actor.select_workspace(1, Some(scope.workspace)).unwrap();
        actor.enable_team_catalog(2).unwrap();
        let member = actor
            .mutate_team(
                scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Synthetic seat".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap()
            .snapshot
            .members[0]
            .id;
        let task = actor
            .mutate_team(
                scope,
                3,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: "List an owned synthetic subdirectory".into(),
                    description: "Anonymous literal-loopback fixture, no user content".into(),
                    dependencies: vec![],
                },
            )
            .unwrap()
            .snapshot
            .tasks[0]
            .task
            .clone();
        let rev = actor
            .mutate_team(
                scope,
                4,
                TeamAction::Change(TeamCommand::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member),
                }),
            )
            .unwrap()
            .receipt
            .revision;
        actor.enable_team_execution(rev).unwrap();
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let preview = actor.preview_project_storage_migration(scope, rev).unwrap();
        assert_eq!(
            actor
                .commit_project_storage_migration(preview.approve_by_host())
                .unwrap()
                .schema_version,
            7
        );
        actor.shutdown().unwrap();
        let preview =
            CatalogActor::preview_project_initial_v7_open(scratch.profile(), scope, rev).unwrap();
        let actor = CatalogActor::open_project_initial_v7(preview.approve_by_host()).unwrap();
        actor.enable_team_catalog(rev).unwrap();
        actor.enable_team_execution(rev).unwrap();
        actor.enable_model_runtime(rev).unwrap();
        #[cfg(feature = "native-team-wave-rehearsal")]
        assert!(!actor.team_wave_supported(rev).unwrap());
        (actor, scope, task.id, rev)
    }

    fn no_request(listener: &TcpListener) {
        assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    }

    fn server(
        listener: TcpListener,
        expected: Vec<u8>,
        response: String,
    ) -> thread::JoinHandle<TcpListener> {
        thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(2))
                    }
                    other => panic!("actual C5 fixture expected one connection: {other:?}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut head = vec![];
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") {
                assert!(head.len() < 64 * 1024);
                socket.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let head = String::from_utf8(head).unwrap();
            assert!(head.starts_with("POST /custom/c5/chat HTTP/1.1\r\n"));
            assert!(!head.to_ascii_lowercase().contains("authorization:"));
            let length = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .unwrap()
                .1
                .trim()
                .parse::<usize>()
                .unwrap();
            assert_eq!(length, expected.len());
            let mut bytes = vec![0; length];
            socket.read_exact(&mut bytes).unwrap();
            assert_eq!(bytes, expected);
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",response.len()).unwrap();
            // Exercise actual fragmented transport, not a parser-only call.
            for fragment in response.as_bytes().chunks(9) {
                socket.write_all(fragment).unwrap();
            }
            drop(socket);
            no_request(&listener);
            listener
        })
    }

    fn tool_response(complete: bool) -> String {
        let delta = json!({"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"product-call","type":"function","function":{"name":"pixh_project_list","arguments":"{\"components\":[\"docs\"]}"}}]}}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
        format!(
            "data: {delta}\n\ndata: {finish}\n\n{}",
            if complete { "data: [DONE]\n\n" } else { "" }
        )
    }
    fn text_response() -> String {
        let delta = json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"Observed actual owned fixture listing."}}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
    }

    #[tokio::test]
    async fn real_product_actor_two_phase_independent_ack_and_exact_effects() {
        // Native decisions below are explicit trusted synthetic fixture
        // seams, not proof of a real OS dialog or installed app activation.
        for case in 0..16 {
            let scratch = Scratch::new();
            let (actor, scope, task, rev) = create_product_actor(&scratch);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let destination = format!("http://{}/custom/c5/chat", listener.local_addr().unwrap());
            let model = ModelId::new("actual-c5-model").unwrap();
            let created = actor
                .create_provider_profile(
                    0,
                    ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                        &destination,
                        model.as_str(),
                    )
                    .unwrap(),
                )
                .unwrap();
            let enabled = actor
                .set_provider_profile_state(
                    created.catalog_revision,
                    created.version,
                    ProfileState::Enabled,
                )
                .unwrap();
            let activated = actor
                .activate_provider_profile(enabled.catalog_revision, enabled.version)
                .unwrap();
            assert_eq!(activated.catalog_revision, enabled.catalog_revision + 1);
            let profile = profile_version(activated.version).unwrap();
            let registry = ProviderRegistry::from_persisted_activation(
                profile,
                ApprovedProfile::confirmed_by_host(
                    Endpoint::local_model_http(&destination).unwrap(),
                    model.clone(),
                    AuthenticationMode::Anonymous,
                ),
                ActivationCredential::from_native_input(None),
            )
            .unwrap();
            let metadata = actor
                .enabled_provider_metadata(activated.catalog_revision, activated.version)
                .unwrap();
            let authority = ProjectProviderAuthority::bind(
                &registry,
                activated.catalog_revision,
                activated.version,
                &metadata,
                ProfileSetupTransport::LocalLoopbackAnonymous,
            )
            .unwrap();
            let member = actor.read_team(scope, rev).unwrap().members[0].clone();
            let binding = actor
                .preview_team_member_profile(TeamMemberProfileRequest {
                    scope,
                    expected_revision: rev,
                    member: member.id,
                    member_revision: member.config_revision,
                    expected_binding_revision: None,
                    provider_catalog_revision: activated.catalog_revision,
                    profile: activated.version,
                })
                .unwrap();
            let (bound, _) = actor.bind_team_member_profile(binding).unwrap();
            let rev = bound.revision;
            let context = context_with_product_lookup(&actor, scope, task, rev);
            let initial = || {
                InitialProjectRequest::prepare(json!({"model":model.as_str(),"stream":true,"n":1,"messages":[{"role":"user","content":context.text}]}),context.digest).unwrap()
            };
            let challenge = registry
                .initial_project_tool_challenge(profile, model.clone(), initial())
                .unwrap();
            no_request(&listener);
            if case == 0 {
                // Explicitly decline before granting native consent.
                drop(challenge);
                assert!(actor.snapshot().unwrap().runs.is_empty());
                no_request(&listener);
                actor.shutdown().unwrap();
                continue;
            }
            let prepared = registry
                .confirm_initial_project_tool_by_host(challenge)
                .unwrap();
            let required = provider_requirement(
                &metadata,
                profile,
                &model,
                ProfileSetupTransport::LocalLoopbackAnonymous,
            )
            .unwrap();
            let expected = prepared.binding();
            let verified = registry
                .verify_native_project_initial_preparation(
                    &authority.provider,
                    &required,
                    prepared,
                    initial(),
                    expected,
                )
                .unwrap();
            let witness = verified.witness();
            let current = |revision| CurrentWorkspace {
                workspace_id: scope.workspace.get(),
                workspace_epoch: scope.epoch.get(),
                revision,
            };
            let grant = OwnedProductGrantFixture::new(current(rev)).unwrap();
            let observed = grant.observe(current(rev)).unwrap();
            let arm = actor
                .arm_project_initial_product(scope, task, rev, &observed, verified)
                .unwrap();
            assert_eq!(arm.queued_revision(), rev + 1);
            assert_eq!(arm.armed_revision(), rev + 2);
            let armed_revision = arm.armed_revision();
            let observed = grant.observe(current(armed_revision)).unwrap();
            let consumed = actor
                .consume_project_initial_product_arm(&observed, arm)
                .unwrap();
            let (pending, ack) = AwaitingProductInitial::new(consumed);
            assert_eq!(ack.revision(), armed_revision);
            let (stop_tx, mut stop) = watch::channel(false);
            if case == 1 {
                drop(ack);
                assert!(matches!(
                    pending.wait(&mut stop).await,
                    Err((_, AckFailure::Lost))
                ));
            } else {
                ack.acknowledge().unwrap();
                let accepted = pending.wait(&mut stop).await.ok().unwrap();
                if case == 2 {
                    // Same numeric scope and revision, independently acquired
                    // actual protected root. It must fail the exact slot.
                    let foreign = OwnedProductGrantFixture::new(current(rev)).unwrap();
                    let observation = foreign.observe(current(armed_revision)).unwrap();
                    assert!(
                        accepted
                            .verify_current(&actor, &registry, &authority, &observation, &stop)
                            .is_err()
                    );
                    foreign.finish().unwrap();
                } else if case == 3 {
                    let stale = grant.observe(current(rev)).unwrap();
                    assert!(
                        accepted
                            .verify_current(&actor, &registry, &authority, &stale, &stop)
                            .is_err()
                    );
                } else {
                    let ready = accepted
                        .verify_current(&actor, &registry, &authority, &observed, &stop)
                        .ok()
                        .unwrap();
                    let transport = Transport::new(Timeouts {
                        connect: Duration::from_secs(2),
                        idle: Duration::from_secs(3),
                        overall: Duration::from_secs(5),
                    })
                    .unwrap();
                    let cancel = Cancellation::new();
                    if case == 4 {
                        cancel.cancel();
                        assert!(ready.execute(&transport, &cancel, &mut stop).await.is_err());
                    } else {
                        let first_server = server(
                            listener.try_clone().unwrap(),
                            serde_json::to_vec(initial().request()).unwrap(),
                            tool_response(case != 6),
                        );
                        let result = ready
                            .execute(&transport, &cancel, &mut stop)
                            .await
                            .ok()
                            .unwrap();
                        assert_eq!(result.ticket.revision(), armed_revision);
                        actor
                            .check_project_initial_product_slot(&observed, &result.ticket)
                            .unwrap();
                        first_server.join().unwrap();
                        if case == 6 {
                            assert!(result.evidence.is_err());
                        } else {
                            let actual = result.evidence.unwrap();
                            assert!(actual.matches_preparation_witness(&witness));
                            assert_eq!(actual.call().tool(), Tool::ListDirectory);
                            assert_eq!(actual.call().components(), ["docs"]);
                            assert_eq!(actual.call().id(), "product-call");
                            let review = actor
                                .request_project_local_product(&observed, result.ticket, actual)
                                .unwrap();
                            assert_eq!(review.revision(), armed_revision + 1);
                            assert_eq!(review.call().id(), "product-call");
                            let requested_revision = review.revision();
                            let requested = grant.observe(current(requested_revision)).unwrap();
                            actor
                                .check_project_local_product_review(&requested, &review)
                                .unwrap();
                            if case == 5 {
                                let denied = actor
                                    .decide_project_local_product(
                                        &requested,
                                        review.deny_by_native(),
                                    )
                                    .unwrap();
                                assert!(
                                    matches!(denied,pixh_store::ProjectLocalProductDecisionOutcome::Denied{revision,..} if revision==requested_revision+1)
                                );
                            } else {
                                let decision = actor
                                    .decide_project_local_product(
                                        &requested,
                                        review.approve_by_native(),
                                    )
                                    .unwrap();
                                let pixh_store::ProjectLocalProductDecisionOutcome::Admitted(arm) =
                                    decision
                                else {
                                    panic!("expected actual local admission")
                                };
                                let admitted_revision = arm.revision();
                                assert_eq!(admitted_revision, requested_revision + 1);
                                let selected = current(admitted_revision);
                                let (held, access) = grant.grant_and_access(selected).unwrap();
                                if case == 13 {
                                    // The same actual worker cancellation signal
                                    // refuses local IO before consuming the arm.
                                    cancel.cancel();
                                    assert!(
                                        actor
                                            .execute_project_local_product_once(
                                                held, selected, access, *arm, &cancel
                                            )
                                            .is_err()
                                    );
                                } else {
                                    let local = actor
                                        .execute_project_local_product_once(
                                            held, selected, access, *arm, &cancel,
                                        )
                                        .unwrap();
                                    let reference = local.reference();
                                    let result = actor
                                        .record_project_local_result_product(
                                            held, selected, access, local,
                                        )
                                        .unwrap();
                                    assert_eq!(result.revision(), admitted_revision + 1);
                                    assert!(result.body() == reference);
                                    let result_revision = result.revision();
                                    let (ticket, actual, body, digests) =
                                        result.into_continuation_input();
                                    let expected_body=serde_json::to_vec(&json!({"kind":"directory","entries":[{"name":"fixture.txt","kind":"file","bytes":FIXTURE_PROJECT_TEXT.len()}],"excluded":0})).unwrap();
                                    assert_eq!(body, expected_body);
                                    assert_eq!(digests.output_sha256, reference.sha256);
                                    assert_eq!(body.len(), reference.bytes as usize);
                                    let candidate = ProductContinuationCandidate::derive(
                                        &registry,
                                        &authority.provider,
                                        &required,
                                        actual,
                                        &body,
                                        digests,
                                    )
                                    .unwrap();
                                    let witness = candidate.witness();
                                    let expected_wire =
                                        serde_json::to_vec(candidate.preparation().request())
                                            .unwrap();
                                    let selected = current(result_revision);
                                    let (held, access) = grant.grant_and_access(selected).unwrap();
                                    if case == 14 {
                                        // Cancel the same actual logical worker
                                        // after durable tag26, before preview.
                                        cancel.cancel();
                                        assert!(
                                            actor
                                                .preview_project_disclosure_product(
                                                    held, selected, access, ticket, candidate
                                                )
                                                .is_err()
                                        );
                                        assert_eq!(
                                            actor.snapshot().unwrap().revision,
                                            result_revision
                                        );
                                    } else {
                                        let disclosure = actor
                                            .preview_project_disclosure_product(
                                                held, selected, access, ticket, candidate,
                                            )
                                            .unwrap();
                                        assert_eq!(disclosure.view().revision, result_revision);
                                        assert_eq!(disclosure.view().destination, destination);
                                        assert_eq!(disclosure.view().model, model.as_str());
                                        assert!(disclosure.view().body == reference);
                                        let (admitted, local, disclosed) =
                                            disclosure.native_records();
                                        let (shown_call, shown_request, shown_body) =
                                            disclosure.native_payload().unwrap();
                                        assert_eq!(shown_body, body.as_slice());
                                        assert_eq!(
                                            shown_call.tool(),
                                            pixh_provider::project_tool::Tool::ListDirectory
                                        );
                                        assert_eq!(
                                            shown_request.request_sha256(),
                                            digests.request_sha256
                                        );
                                        assert_eq!(local.output, reference);
                                        assert_eq!(
                                            local.admission_sha256,
                                            admitted.admission_sha256()
                                        );
                                        assert_eq!(disclosed.output, reference);
                                        assert_eq!(
                                            disclosure.native_transport(),
                                            ProviderTransport::LocalLoopbackAnonymous
                                        );
                                        assert_eq!(
                                            disclosure.view().context_sha256,
                                            digests.context_sha256
                                        );
                                        assert_eq!(
                                            disclosure.view().request_sha256,
                                            digests.request_sha256
                                        );
                                        no_request(&listener);
                                        if case == 7 {
                                            let rejected = actor
                                                .decide_project_disclosure_product(
                                                    held,
                                                    selected,
                                                    access,
                                                    disclosure.deny_by_host(),
                                                )
                                                .unwrap();
                                            assert!(
                                                matches!(rejected,pixh_store::ProjectDisclosureProductStep::Denied(denied) if denied.revision==result_revision+1)
                                            );
                                        } else {
                                            let decision = actor
                                                .decide_project_disclosure_product(
                                                    held,
                                                    selected,
                                                    access,
                                                    disclosure.approve_by_host(),
                                                )
                                                .unwrap();
                                            let pixh_store::ProjectDisclosureProductStep::Armed(
                                                arm,
                                            ) = decision
                                            else {
                                                panic!("expected exact disclosure arm")
                                            };
                                            let disclosure_revision = arm.revision();
                                            assert_eq!(disclosure_revision, result_revision + 1);
                                            let selected = current(disclosure_revision);
                                            let (held, access) =
                                                grant.grant_and_access(selected).unwrap();
                                            let consumed = actor
                                                .consume_project_disclosure_product(
                                                    held, selected, access, *arm,
                                                )
                                                .unwrap();
                                            let (pending, ack) =
                                                AwaitingProductDisclosure::new(consumed);
                                            assert_eq!(ack.revision(), disclosure_revision);
                                            if case == 8 {
                                                drop(ack);
                                                let Err((refused, AckFailure::Lost)) =
                                                    pending.wait(&mut stop).await
                                                else {
                                                    panic!(
                                                        "expected lost independent disclosure ACK"
                                                    );
                                                };
                                                let terminal =
                                                    (*refused).settle_unpolled(&actor).unwrap();
                                                assert_eq!(
                                                    terminal.revision,
                                                    disclosure_revision + 1
                                                );
                                                assert!(matches!(terminal.status,
                                                    pixh_store::ProjectContinuationTerminalStatus::ClosedUnknown { .. }));
                                                no_request(&listener);
                                            } else {
                                                ack.acknowledge().unwrap();
                                                let accepted =
                                                    pending.wait(&mut stop).await.ok().unwrap();
                                                if case == 9 {
                                                    let foreign =
                                                        OwnedProductGrantFixture::new(current(rev))
                                                            .unwrap();
                                                    let (other, other_access) =
                                                        foreign.grant_and_access(selected).unwrap();
                                                    let current = CurrentDisclosure {
                                                        actor: &actor,
                                                        registry: &registry,
                                                        authority: &authority,
                                                        grant: other,
                                                        selected,
                                                        access: other_access,
                                                    };
                                                    assert!(
                                                        accepted
                                                            .verify_current(current, &stop)
                                                            .is_err()
                                                    );
                                                    foreign.finish().unwrap();
                                                } else if case == 10 {
                                                    let stale = current(result_revision);
                                                    let (held, access) =
                                                        grant.grant_and_access(stale).unwrap();
                                                    let current = CurrentDisclosure {
                                                        actor: &actor,
                                                        registry: &registry,
                                                        authority: &authority,
                                                        grant: held,
                                                        selected: stale,
                                                        access,
                                                    };
                                                    assert!(
                                                        accepted
                                                            .verify_current(current, &stop)
                                                            .is_err()
                                                    );
                                                } else {
                                                    let current = CurrentDisclosure {
                                                        actor: &actor,
                                                        registry: &registry,
                                                        authority: &authority,
                                                        grant: held,
                                                        selected,
                                                        access,
                                                    };
                                                    let ready = accepted
                                                        .verify_current(current, &stop)
                                                        .ok()
                                                        .unwrap();
                                                    if case == 15 {
                                                        // Original worker signal,
                                                        // already consumed tag27
                                                        // and actual positive ACK.
                                                        cancel.cancel();
                                                        // A fresh substitute transport signal cannot
                                                        // resurrect the actor-retained original slot.
                                                        let substitute = Cancellation::new();
                                                        assert!(
                                                            ready
                                                                .execute(
                                                                    &transport,
                                                                    &substitute,
                                                                    &mut stop
                                                                )
                                                                .await
                                                                .is_err()
                                                        );
                                                    } else {
                                                        let second = server(
                                                            listener.try_clone().unwrap(),
                                                            expected_wire,
                                                            if case == 11 {
                                                                text_response()
                                                            } else {
                                                                tool_response(true)
                                                            },
                                                        );
                                                        let result = ready
                                                            .execute(&transport, &cancel, &mut stop)
                                                            .await
                                                            .ok()
                                                            .unwrap();
                                                        assert_eq!(
                                                            result.ticket.revision(),
                                                            disclosure_revision
                                                        );
                                                        second.join().unwrap();
                                                        if case == 11 {
                                                            let receipt =
                                                                result.evidence.as_ref().unwrap();
                                                            assert!(
                                                                receipt.matches_witness(&witness)
                                                            );
                                                            assert_eq!(
                                                                receipt.body(),
                                                                "Observed actual owned fixture listing."
                                                            );
                                                            assert_eq!(
                                                                receipt
                                                                    .binding()
                                                                    .continuation
                                                                    .request_sha256,
                                                                digests.request_sha256
                                                            );
                                                            let terminal = result
                                                                .settle(
                                                                    &actor,
                                                                    Some((held, selected, access)),
                                                                )
                                                                .unwrap();
                                                            assert_eq!(
                                                                terminal.revision,
                                                                disclosure_revision + 1
                                                            );
                                                            let pixh_store::ProjectContinuationTerminalStatus::Completed{result_id,body}=terminal.status else{
                                                                panic!("expected durable actual continuation result");
                                                            };
                                                            assert!(result_id.get() > 0);
                                                            assert_eq!(body.bytes as usize,"Observed actual owned fixture listing.".len());
                                                            let expected_sha: [u8; 32] = [
                                                                0xd1, 0x9d, 0x66, 0xa9, 0xda, 0x74,
                                                                0x41, 0xea, 0x77, 0xd0, 0xb5, 0x34,
                                                                0x05, 0xc3, 0x24, 0x5c, 0x34, 0xd7,
                                                                0xad, 0x52, 0xa2, 0x01, 0xa9, 0x49,
                                                                0x1d, 0xf0, 0xe4, 0xfc, 0xc1, 0xa2,
                                                                0xb9, 0x51,
                                                            ];
                                                            assert_eq!(body.sha256, expected_sha);
                                                        } else {
                                                            let failure=result.evidence.as_ref().err().expect("actual second tool response must fail");
                                                            assert!(
                                                                failure.matches_witness(&witness)
                                                            );
                                                            let terminal = result
                                                                .settle(&actor, None)
                                                                .unwrap();
                                                            assert_eq!(
                                                                terminal.revision,
                                                                disclosure_revision + 1
                                                            );
                                                            assert!(matches!(terminal.status,pixh_store::ProjectContinuationTerminalStatus::ClosedUnknown{..}));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            drop(stop_tx);
            no_request(&listener);
            // Exact independent denials and actual terminal owner receipts
            // produce durable closed states. Other deliberately dropped
            // owner inputs remain uncertain; no reconstructed permit.
            let snapshot = actor.snapshot().unwrap();
            let expected_phase = if matches!(case, 5 | 7 | 8 | 11 | 12) {
                "closed"
            } else {
                "dispatch-uncertain"
            };
            assert!(snapshot.runs.iter().any(|run| run.phase == expected_phase));
            actor.shutdown().unwrap();
            grant.finish().unwrap();
        }
    }

    #[test]
    fn actual_worker_native_phases_serialize_and_never_replay() {
        use crate::profile_activation::activate_current_profile_worker_for_transport_with_purge;
        use crate::worker::WorkerError;
        use pixh_project::OwnedProductCustodyFixture;
        use pixh_provider::project_tool::{ContinuationPreparation, ParsedCall};
        use pixh_store::{
            ProjectContinuationTerminalStatus, ProjectProductStage, purge::PurgeSettings,
        };
        use std::sync::{Arc, RwLock};

        let timeout = Duration::from_secs(10);
        // Explicit synthetic native owner decisions only, not real OS GUI
        // proof. All admitted effects use genuine actual worker/actor/HTTP.
        for case in 0..7 {
            let mut reopen = None;
            let scratch = Scratch::new();
            let (actor, scope, task, revision) = create_product_actor(&scratch);
            let actor = Arc::new(actor);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let destination = format!("http://{}/custom/c5/chat", listener.local_addr().unwrap());
            let model = "actual-c5-model";
            let created = actor
                .create_provider_profile(
                    0,
                    ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                        &destination,
                        model,
                    )
                    .unwrap(),
                )
                .unwrap();
            let enabled = actor
                .set_provider_profile_state(
                    created.catalog_revision,
                    created.version,
                    ProfileState::Enabled,
                )
                .unwrap();
            // Additional real existing profiles with the very same route/model
            // but no member binding must never become eligible on reopen.
            let mut catalog_revision = enabled.catalog_revision;
            if case == 5 {
                let unbound = actor
                    .create_provider_profile(
                        catalog_revision,
                        ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                            &destination,
                            model,
                        )
                        .unwrap(),
                    )
                    .unwrap();
                let unbound_enabled = actor
                    .set_provider_profile_state(
                        unbound.catalog_revision,
                        unbound.version,
                        ProfileState::Enabled,
                    )
                    .unwrap();
                let disabled = actor
                    .create_provider_profile(
                        unbound_enabled.catalog_revision,
                        ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                            &destination,
                            model,
                        )
                        .unwrap(),
                    )
                    .unwrap();
                catalog_revision = disabled.catalog_revision;
            }
            assert!(
                actor
                    .project_reactivation_snapshot(revision)
                    .unwrap()
                    .is_none()
            );
            let worker = activate_current_profile_worker_for_transport_with_purge(
                actor.clone(),
                catalog_revision,
                enabled.version,
                ActivationCredential::from_native_input(None),
                Timeouts {
                    connect: Duration::from_secs(2),
                    idle: Duration::from_secs(3),
                    overall: Duration::from_secs(5),
                },
                Arc::new(RwLock::new(PurgeSettings::default())),
                ProfileSetupTransport::LocalLoopbackAnonymous,
            )
            .unwrap();
            let member = actor.read_team(scope, revision).unwrap().members[0].clone();
            let binding = actor
                .preview_team_member_profile(TeamMemberProfileRequest {
                    scope,
                    expected_revision: revision,
                    member: member.id,
                    member_revision: member.config_revision,
                    expected_binding_revision: None,
                    provider_catalog_revision: worker.catalog_revision(),
                    profile: ProviderVersion {
                        id: worker.profile_version().id().get(),
                        revision: worker.profile_version().revision(),
                    },
                })
                .unwrap();
            let (bound, _) = actor.bind_team_member_profile(binding).unwrap();
            let revision = bound.revision;
            let context = actor
                .project_product_context(scope, task, revision)
                .unwrap();
            let initial = InitialProjectRequest::prepare(
                json!({"model":model,"stream":true,"n":1,
                "messages":[{"role":"user","content":context.text}]}),
                context.digest,
            )
            .unwrap();
            let fixture = OwnedProductCustodyFixture::new(CurrentWorkspace {
                workspace_id: scope.workspace.get(),
                workspace_epoch: scope.epoch.get(),
                revision,
            })
            .unwrap();
            let handle = worker.handle();
            let operation = handle
                .start_project_product(scope, task, revision, fixture.begin_operation().unwrap())
                .unwrap();
            let Some(NativeProjectPhase::InitialConsent(prompt)) =
                operation.next_phase(timeout).unwrap()
            else {
                panic!("exact initial prompt missing");
            };
            assert_eq!(prompt.display().request_sha256, initial.request_sha256());
            assert_eq!(prompt.display().context_sha256, context.digest);
            assert_eq!(prompt.display().revision, revision);
            assert!(matches!(handle.profiles(), Err(WorkerError::Busy)));
            assert!(fixture.begin_operation().is_err());
            no_request(&listener);
            if case == 0 {
                prompt.deny_by_native().unwrap();
                assert!(matches!(
                    operation.wait(timeout).unwrap(),
                    NativeProjectOutcome::DeniedBeforeAdmission
                ));
                assert!(actor.snapshot().unwrap().runs.is_empty());
            } else if case == 1 {
                fixture.revoke();
                let _ = prompt.approve_by_native();
                assert!(operation.wait(timeout).is_err());
                assert!(actor.snapshot().unwrap().runs.is_empty());
            } else if case == 6 {
                operation.cancellation_handle().request_by_native();
                let _ = prompt.approve_by_native();
                assert!(matches!(
                    operation.wait(timeout).unwrap(),
                    NativeProjectOutcome::CancelledBeforeAdmission
                ));
                assert_eq!(actor.snapshot().unwrap().revision, revision);
                assert!(actor.snapshot().unwrap().runs.is_empty());
                assert!(
                    actor
                        .project_product_task_status(scope, task, revision)
                        .unwrap()
                        .is_none()
                );
                no_request(&listener);
                // Delivered completion released the exact lease and owner.
                // A subsequent fresh explicit attempt can obtain a new prompt.
                let fresh = handle
                    .start_project_product(
                        scope,
                        task,
                        revision,
                        fixture.begin_operation().unwrap(),
                    )
                    .unwrap();
                let Some(NativeProjectPhase::InitialConsent(prompt)) =
                    fresh.next_phase(timeout).unwrap()
                else {
                    panic!("fresh explicit native review missing");
                };
                prompt.deny_by_native().unwrap();
                assert!(matches!(
                    fresh.wait(timeout).unwrap(),
                    NativeProjectOutcome::DeniedBeforeAdmission
                ));
                no_request(&listener);
            } else {
                prompt.approve_by_native().unwrap();
                let Some(NativeProjectPhase::InitialAdmission(ack)) =
                    operation.next_phase(timeout).unwrap()
                else {
                    panic!("exact admission missing");
                };
                let key = ack.key();
                assert_eq!(
                    actor
                        .project_product_status(key, ack.revision())
                        .unwrap()
                        .stage,
                    ProjectProductStage::InitialArmedUnsettled
                );
                no_request(&listener);
                if case == 2 {
                    drop(ack);
                    assert!(operation.wait(timeout).is_err());
                } else {
                    let first = server(
                        listener.try_clone().unwrap(),
                        serde_json::to_vec(initial.request()).unwrap(),
                        tool_response(true),
                    );
                    ack.acknowledge_by_native().unwrap();
                    let Some(NativeProjectPhase::LocalConsent(prompt)) =
                        operation.next_phase(timeout).unwrap()
                    else {
                        panic!("exact local phase missing");
                    };
                    first.join().unwrap();
                    assert_eq!(prompt.challenge().key(), key);
                    assert_eq!(
                        actor
                            .project_product_status(key, prompt.challenge().revision())
                            .unwrap()
                            .stage,
                        ProjectProductStage::ToolRequestRecorded
                    );
                    no_request(&listener);
                    if case == 3 {
                        prompt.deny_by_native().unwrap();
                        assert!(
                            matches!(operation.wait(timeout).unwrap(), NativeProjectOutcome::ClosedUnknown { key: closed, .. } if closed == key)
                        );
                    } else {
                        prompt.approve_by_native().unwrap();
                        let Some(NativeProjectPhase::DisclosureConsent(prompt)) =
                            operation.next_phase(timeout).unwrap()
                        else {
                            panic!("exact disclosure phase missing");
                        };
                        let expected_body = serde_json::to_vec(&json!({"kind":"directory","entries":[{"name":"fixture.txt","kind":"file","bytes":FIXTURE_PROJECT_TEXT.len()}],"excluded":0})).unwrap();
                        let (call, prepared, body) = prompt.review().native_payload().unwrap();
                        assert_eq!(body, expected_body.as_slice());
                        let call_expected = ParsedCall::from_complete_fields(
                            "product-call".into(),
                            "pixh_project_list",
                            "{\"components\":[\"docs\"]}".into(),
                        )
                        .unwrap();
                        let expected = ContinuationPreparation::prepare(
                            &initial,
                            &call_expected,
                            body,
                            prompt.review().view().body.sha256,
                        )
                        .unwrap();
                        assert_eq!(call.request_sha256(), call_expected.request_sha256());
                        assert_eq!(expected.request(), prepared.request());
                        let expected_wire = serde_json::to_vec(expected.request()).unwrap();
                        assert_eq!(
                            actor
                                .project_product_status(key, prompt.review().view().revision)
                                .unwrap()
                                .stage,
                            ProjectProductStage::LocalResultRecorded
                        );
                        no_request(&listener);
                        if case == 4 {
                            prompt.deny_by_native().unwrap();
                            assert!(
                                matches!(operation.wait(timeout).unwrap(), NativeProjectOutcome::ClosedUnknown { key: closed, .. } if closed == key)
                            );
                        } else {
                            prompt.approve_by_native().unwrap();
                            let Some(NativeProjectPhase::ContinuationAdmission(ack)) =
                                operation.next_phase(timeout).unwrap()
                            else {
                                panic!("exact continuation admission missing");
                            };
                            assert_eq!(ack.key(), key);
                            assert_eq!(
                                actor
                                    .project_product_status(key, ack.revision())
                                    .unwrap()
                                    .stage,
                                ProjectProductStage::DisclosureArmed
                            );
                            no_request(&listener);
                            let second = server(
                                listener.try_clone().unwrap(),
                                expected_wire,
                                text_response(),
                            );
                            ack.acknowledge_by_native().unwrap();
                            let NativeProjectOutcome::Terminal(terminal) =
                                operation.wait(timeout).unwrap()
                            else {
                                panic!("actual terminal missing");
                            };
                            second.join().unwrap();
                            assert!(matches!(
                                terminal.status,
                                ProjectContinuationTerminalStatus::Completed { .. }
                            ));
                            assert_eq!(
                                actor
                                    .project_product_status(key, terminal.revision)
                                    .unwrap()
                                    .stage,
                                ProjectProductStage::Completed
                            );
                            let final_text = actor
                                .project_product_final_text(key, terminal.revision)
                                .unwrap();
                            assert_eq!(final_text.text, "Observed actual owned fixture listing.");
                            assert_eq!(final_text.key, key);
                            assert!(
                                actor
                                    .project_product_final_text(key, terminal.revision - 1)
                                    .is_err()
                            );
                            let result_id = final_text.result_id;
                            let stale_review = actor
                                .preview_project_result_review(
                                    scope,
                                    task,
                                    key,
                                    result_id,
                                    terminal.revision,
                                )
                                .unwrap();
                            assert_eq!(stale_review.view().text, final_text.text);
                            let created = actor.mutate_team(scope, terminal.revision, TeamAction::CreateTask {
                                kind: TaskKind::PlannedExecution,
                                title:"Independent follow-up".into(),
                                description:"Use only the newly accepted verified synthetic dependency".into(),
                                dependencies:vec![task],
                            }).unwrap();
                            let followup = created
                                .snapshot
                                .tasks
                                .iter()
                                .find(|row| row.task.title == "Independent follow-up")
                                .unwrap()
                                .task
                                .clone();
                            let assigned = actor
                                .mutate_team(
                                    scope,
                                    created.receipt.revision,
                                    TeamAction::Change(TeamCommand::Assign {
                                        task: followup.id,
                                        expected_assignment_revision: followup.assignment_revision,
                                        member: Some(member.id),
                                    }),
                                )
                                .unwrap();
                            let revision = assigned.receipt.revision;
                            assert!(
                                actor
                                    .commit_project_result_review(stale_review.accept_by_native())
                                    .is_err()
                            );
                            assert!(
                                actor
                                    .project_product_context(scope, followup.id, revision)
                                    .is_err()
                            );
                            let review = actor
                                .preview_project_result_review(
                                    scope, task, key, result_id, revision,
                                )
                                .unwrap();
                            let accepted = actor
                                .commit_project_result_review(review.accept_by_native())
                                .unwrap();
                            let revision = accepted.revision;
                            assert!(matches!(accepted.review, pixh_core::Review::Accepted(_)));
                            assert!(
                                actor
                                    .preview_project_result_review(
                                        scope, task, key, result_id, revision
                                    )
                                    .is_err()
                            );
                            assert!(matches!(
                                actor
                                    .project_product_task_status(scope, task, revision)
                                    .unwrap()
                                    .unwrap()
                                    .review,
                                pixh_core::Review::Accepted(_)
                            ));
                            assert!(
                                actor
                                    .project_product_task_status(scope, followup.id, revision)
                                    .unwrap()
                                    .is_none()
                            );
                            assert!(
                                actor
                                    .project_product_context(scope, task, revision)
                                    .is_err()
                            );
                            let context = actor
                                .project_product_context(scope, followup.id, revision)
                                .unwrap();
                            assert!(
                                context
                                    .text
                                    .contains("Observed actual owned fixture listing.")
                            );
                            let next_initial = InitialProjectRequest::prepare(
                                json!({"model":model,"stream":true,"n":1,
                                "messages":[{"role":"user","content":context.text}]}),
                                context.digest,
                            )
                            .unwrap();
                            let operation = handle
                                .start_project_product(
                                    scope,
                                    followup.id,
                                    revision,
                                    fixture.begin_operation().unwrap(),
                                )
                                .unwrap();
                            let Some(NativeProjectPhase::InitialConsent(prompt)) =
                                operation.next_phase(timeout).unwrap()
                            else {
                                panic!("new independent task prompt missing")
                            };
                            assert_eq!(
                                prompt.display().request_sha256,
                                next_initial.request_sha256()
                            );
                            no_request(&listener);
                            prompt.approve_by_native().unwrap();
                            let Some(NativeProjectPhase::InitialAdmission(ack)) =
                                operation.next_phase(timeout).unwrap()
                            else {
                                panic!("second task admission missing")
                            };
                            let next_key = ack.key();
                            assert_ne!(next_key, key);
                            let linked = actor
                                .project_product_task_status(scope, followup.id, ack.revision())
                                .unwrap()
                                .unwrap();
                            assert_eq!(linked.key, next_key);
                            no_request(&listener);
                            let next = server(
                                listener.try_clone().unwrap(),
                                serde_json::to_vec(next_initial.request()).unwrap(),
                                tool_response(true),
                            );
                            ack.acknowledge_by_native().unwrap();
                            let Some(NativeProjectPhase::LocalConsent(prompt)) =
                                operation.next_phase(timeout).unwrap()
                            else {
                                panic!("second task local prompt missing")
                            };
                            next.join().unwrap();
                            assert_eq!(prompt.challenge().key(), next_key);
                            prompt.deny_by_native().unwrap();
                            let NativeProjectOutcome::ClosedUnknown {
                                key: closed,
                                revision: closed_revision,
                            } = operation.wait(timeout).unwrap()
                            else {
                                panic!("second task terminal unknown missing")
                            };
                            assert_eq!(closed, next_key);
                            assert!(
                                actor
                                    .project_product_final_text(next_key, closed_revision)
                                    .is_err()
                            );
                            reopen = Some((key, result_id, closed_revision));
                        }
                    }
                }
            }
            no_request(&listener);
            worker.shutdown().unwrap();
            fixture.finish().unwrap();
            let final_revision = actor.snapshot().unwrap().revision;
            Arc::try_unwrap(actor).ok().unwrap().shutdown().unwrap();
            if case == 2 {
                // Lost actual tag31 admission ACK remains unresolved: no
                // compatible reopen and no reconstruction of a live permit.
                assert!(
                    CatalogActor::preview_project_initial_v7_open(
                        scratch.profile(),
                        scope,
                        final_revision
                    )
                    .is_err()
                );
                #[cfg(feature = "native-project-recovery")]
                {
                    use pixh_store::{ProjectRecoveryPreview, ProjectRecoveryStage};
                    let preview = ProjectRecoveryPreview::open(scratch.profile()).unwrap();
                    assert_eq!(preview.scope(), scope);
                    assert_eq!(preview.revision(), final_revision);
                    let [prior] = preview.candidates()[..] else {
                        panic!("exact startup prior project")
                    };
                    assert_eq!(prior.task, task);
                    assert_eq!(prior.stage, ProjectRecoveryStage::InitialArmedUnsettled);
                    assert!(prior.fence.is_some() && prior.remote_outcome_unknown());
                    let mut recovery = preview.open_after_native_review().unwrap();
                    assert!(
                        recovery
                            .preview_close(prior.key, task, final_revision - 1)
                            .is_err()
                    );
                    assert!(
                        recovery
                            .preview_close(
                                prior.key,
                                TaskId::new(task.get() + 1).unwrap(),
                                final_revision
                            )
                            .is_err()
                    );
                    let denied = recovery
                        .preview_close(prior.key, task, final_revision)
                        .unwrap()
                        .deny();
                    assert_eq!(denied, prior);
                    assert_eq!(recovery.candidates().unwrap(), vec![prior]);
                    let stale_duplicate = recovery
                        .preview_close(prior.key, task, final_revision)
                        .unwrap()
                        .approve_by_native();
                    let approved = recovery
                        .preview_close(prior.key, task, final_revision)
                        .unwrap()
                        .approve_by_native();
                    let receipt = recovery.commit_close(approved).unwrap();
                    assert_eq!(receipt.key, prior.key);
                    assert_eq!(receipt.fence, prior.fence);
                    assert_eq!(receipt.revision, final_revision + 1);
                    assert!(receipt.remote_outcome_unknown);
                    assert!(recovery.commit_close(stale_duplicate).is_err());
                    assert!(recovery.candidates().unwrap().is_empty());
                    no_request(&listener);
                    let revision = recovery.finish().unwrap();
                    let preview = CatalogActor::preview_project_initial_v7_open(
                        scratch.profile(),
                        scope,
                        revision,
                    )
                    .unwrap();
                    let reopened =
                        CatalogActor::open_project_initial_v7(preview.approve_by_host()).unwrap();
                    let status = reopened
                        .project_product_status(prior.key, revision)
                        .unwrap();
                    assert_eq!(status.stage, ProjectProductStage::ClosedUnknown);
                    assert!(status.result_id.is_none());
                    assert!(
                        reopened
                            .project_product_final_text(prior.key, revision)
                            .is_err()
                    );
                    assert!(
                        !reopened
                            .model_runtime_setup_state()
                            .unwrap()
                            .runtime_enabled
                    );
                    reopened.shutdown().unwrap();
                    no_request(&listener);
                }
            }
            if let Some((key, result_id, revision)) = reopen {
                assert_eq!(revision, final_revision);
                let preview = CatalogActor::preview_project_initial_v7_open(
                    scratch.profile(),
                    scope,
                    revision,
                )
                .unwrap();
                let reopened = Arc::new(
                    CatalogActor::open_project_initial_v7(preview.approve_by_host()).unwrap(),
                );
                let mode = reopened
                    .project_initial_product_mode_readback(scope, revision)
                    .unwrap();
                assert!(!mode.runtime_enabled && !mode.team_enabled && !mode.execution_enabled);
                let status = reopened.project_product_status(key, revision).unwrap();
                assert!(matches!(status.review, pixh_core::Review::Accepted(_)));
                let result = reopened.project_product_final_text(key, revision).unwrap();
                assert_eq!(result.result_id, result_id);
                assert_eq!(result.text, "Observed actual owned fixture listing.");
                reopened.enable_team_catalog(revision).unwrap();
                reopened.enable_team_execution(revision).unwrap();
                reopened.enable_model_runtime(revision).unwrap();
                // Reopen has no recovered credential or previous grant.
                // Metadata exists, but only a new explicit same-route
                // runtime activation and same-member/profile rebind are allowed.
                let provider_before = reopened.provider_snapshot().unwrap();
                assert_eq!(provider_before.profiles.len(), 3);
                let saved = provider_before.profiles[0].version;
                let unbound = provider_before.profiles[1].version;
                let disabled = provider_before.profiles[2].version;
                let exact = reopened
                    .project_reactivation_snapshot(revision)
                    .unwrap()
                    .unwrap();
                assert_eq!(exact.snapshot, provider_before);
                assert_eq!(exact.eligible, vec![saved]);
                assert!(
                    reopened
                        .project_reactivation_snapshot(revision - 1)
                        .is_err()
                );
                assert!(
                    reopened
                        .check_project_existing_reactivation(provider_before.revision, unbound)
                        .is_err()
                );
                assert!(
                    reopened
                        .check_project_existing_reactivation(provider_before.revision, disabled)
                        .is_err()
                );
                reopened
                    .check_project_existing_reactivation(provider_before.revision, saved)
                    .unwrap();
                assert!(
                    reopened
                        .check_project_existing_reactivation(provider_before.revision - 1, saved)
                        .is_err()
                );
                assert!(
                    reopened
                        .check_project_existing_reactivation(
                            provider_before.revision,
                            ProviderVersion {
                                id: saved.id + 1,
                                revision: saved.revision,
                            },
                        )
                        .is_err()
                );
                assert_eq!(reopened.provider_snapshot().unwrap(), provider_before);
                assert!(
                    reopened
                        .create_provider_profile(
                            provider_before.revision,
                            ApprovedProviderMetadata::confirmed_local_anonymous_by_host(
                                &destination,
                                "forbidden-new-profile"
                            )
                            .unwrap()
                        )
                        .is_err()
                );
                assert!(
                    reopened
                        .set_provider_profile_state(
                            provider_before.revision,
                            saved,
                            ProfileState::Disabled
                        )
                        .is_err()
                );
                assert_eq!(reopened.provider_snapshot().unwrap(), provider_before);
                no_request(&listener);
                let new_worker = activate_current_profile_worker_for_transport_with_purge(
                    reopened.clone(),
                    provider_before.revision,
                    saved,
                    ActivationCredential::from_native_input(None),
                    Timeouts {
                        connect: Duration::from_secs(2),
                        idle: Duration::from_secs(3),
                        overall: Duration::from_secs(5),
                    },
                    Arc::new(RwLock::new(PurgeSettings::default())),
                    ProfileSetupTransport::LocalLoopbackAnonymous,
                )
                .unwrap();
                let version = ProviderVersion {
                    id: new_worker.profile_version().id().get(),
                    revision: new_worker.profile_version().revision(),
                };
                assert_eq!(version.id, saved.id);
                assert_eq!(version.revision, saved.revision + 1);
                let old = reopened
                    .team_member_profiles(scope, revision)
                    .unwrap()
                    .into_iter()
                    .find(|binding| binding.member == member.id)
                    .unwrap();
                let mut request = TeamMemberProfileRequest {
                    scope,
                    expected_revision: revision,
                    member: old.member,
                    member_revision: old.member_revision,
                    expected_binding_revision: Some(old.binding_revision),
                    provider_catalog_revision: new_worker.catalog_revision(),
                    profile: old.profile,
                };
                assert!(reopened.preview_team_member_profile(request).is_err());
                request.profile = ProviderVersion {
                    id: version.id + 1,
                    revision: version.revision,
                };
                assert!(reopened.preview_team_member_profile(request).is_err());
                request.profile = version;
                let rebind = reopened.preview_team_member_profile(request).unwrap();
                let (bound, new_binding) = reopened.bind_team_member_profile(rebind).unwrap();
                assert_eq!(new_binding.profile, version);
                assert_eq!(new_binding.model, old.model);
                assert_eq!(new_binding.member, old.member);
                let created = reopened
                    .mutate_team(
                        scope,
                        bound.revision,
                        TeamAction::CreateTask {
                            kind: TaskKind::PlannedExecution,
                            title: "Fresh after reopen".into(),
                            description: "Independent request after explicit new activation".into(),
                            dependencies: vec![task],
                        },
                    )
                    .unwrap();
                let next = created
                    .snapshot
                    .tasks
                    .iter()
                    .find(|row| row.task.title == "Fresh after reopen")
                    .unwrap()
                    .task
                    .clone();
                let assigned = reopened
                    .mutate_team(
                        scope,
                        created.receipt.revision,
                        TeamAction::Change(TeamCommand::Assign {
                            task: next.id,
                            expected_assignment_revision: next.assignment_revision,
                            member: Some(member.id),
                        }),
                    )
                    .unwrap();
                let rev = assigned.receipt.revision;
                let context = reopened
                    .project_product_context(scope, next.id, rev)
                    .unwrap();
                let initial = InitialProjectRequest::prepare(
                    json!({"model":model,"stream":true,"n":1,
                    "messages":[{"role":"user","content":context.text}]}),
                    context.digest,
                )
                .unwrap();
                let fresh_grant = OwnedProductCustodyFixture::new(CurrentWorkspace {
                    workspace_id: scope.workspace.get(),
                    workspace_epoch: scope.epoch.get(),
                    revision: rev,
                })
                .unwrap();
                let op = new_worker
                    .handle()
                    .start_project_product(
                        scope,
                        next.id,
                        rev,
                        fresh_grant.begin_operation().unwrap(),
                    )
                    .unwrap();
                let Some(NativeProjectPhase::InitialConsent(prompt)) =
                    op.next_phase(timeout).unwrap()
                else {
                    panic!("fresh reopen consent missing")
                };
                no_request(&listener);
                prompt.approve_by_native().unwrap();
                let Some(NativeProjectPhase::InitialAdmission(ack)) =
                    op.next_phase(timeout).unwrap()
                else {
                    panic!("fresh reopen arm missing")
                };
                let new_key = ack.key();
                assert_ne!(new_key, key);
                let server = server(
                    listener.try_clone().unwrap(),
                    serde_json::to_vec(initial.request()).unwrap(),
                    tool_response(true),
                );
                no_request(&listener);
                ack.acknowledge_by_native().unwrap();
                let Some(NativeProjectPhase::LocalConsent(prompt)) =
                    op.next_phase(timeout).unwrap()
                else {
                    panic!("fresh reopen local review missing")
                };
                server.join().unwrap();
                prompt.deny_by_native().unwrap();
                assert!(
                    matches!(op.wait(timeout).unwrap(),NativeProjectOutcome::ClosedUnknown {key:closed,..} if closed==new_key)
                );
                new_worker.shutdown().unwrap();
                fresh_grant.finish().unwrap();
                Arc::try_unwrap(reopened).ok().unwrap().shutdown().unwrap();
                no_request(&listener);
            }
        }
    }

    fn context_with_product_lookup(
        actor: &CatalogActor,
        scope: Scope,
        task: TaskId,
        rev: u64,
    ) -> Context {
        crate::team_rehearsal::context_with_lookup(actor, scope, task, rev, |_| Ok(None)).unwrap()
    }
}
