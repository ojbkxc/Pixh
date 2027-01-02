//! Exact product Requested, native local approval, one admitted protected
//! read. This is not a renderer interface or provider disclosure authority.
use super::*;
use pixh_project::{AccessRequest, CurrentWorkspace, EntryKind as ProjectEntryKind, ProjectGrant};
use pixh_provider::project_tool::{MAX_PROJECT_TOOL_OUTPUT_BYTES, ParsedCall, Tool};
use pixh_provider::registry::project_evidence::VerifiedInitialToolRequest;
use pixh_provider::transport::Cancellation;
use pixh_tool_broker::project_protocol::{
    Admission, BodyRef, CallRecord, Close, CloseReason, DirectoryEntry, EntryKind, Header,
    OutputBody, Terminal,
};
use std::time::{Duration, Instant};
#[path = "project_initial_product_result.rs"]
pub(super) mod result;
pub use result::{
    ConsumedProjectDisclosureProductArm, FreshProjectDisclosureProductArm,
    ProjectContinuationTerminalReceipt, ProjectContinuationTerminalStatus, ProjectDisclosureDenied,
    ProjectDisclosurePreparationTicket, ProjectDisclosureProductDecision,
    ProjectDisclosureProductReview, ProjectDisclosureProductStep, ProjectDisclosureProductTicket,
    ProjectDisclosureReviewView, ProjectLocalResultReady,
};

const REVIEW_MAX_AGE: Duration = Duration::from_secs(90);

fn require_local_not_cancelled(cancel: &Cancellation) -> Result<(), StoreError> {
    if cancel.is_cancelled() {
        Err(StoreError::Unavailable)
    } else {
        Ok(())
    }
}

pub(super) struct ProductLocalState {
    slot: Arc<()>,
    requested_revision: u64,
    deadline: Instant,
    evidence: VerifiedInitialToolRequest,
    admission: Option<Admission>,
    admitted_revision: Option<u64>,
    consumed: bool,
}

/// This bounded request was actually committed by the same live actor. The
/// call/candidate accessors are presentation only, not permission to read.
pub struct ProjectLocalProductChallenge {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
    admission: Admission,
    call: ParsedCall,
}
pub struct ProjectLocalProductDecision {
    challenge: ProjectLocalProductChallenge,
    approved: bool,
}
impl ProjectLocalProductChallenge {
    pub fn key(&self) -> RunKey {
        self.key
    }
    pub fn fence(&self) -> pixh_core::DispatchFence {
        self.fence
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn admission(&self) -> Admission {
        self.admission
    }
    pub fn call(&self) -> &ParsedCall {
        &self.call
    }
    /// Native owner only, after actual separate OS approval for THIS held
    /// challenge. No renderer command or serialized approval boolean.
    pub fn approve_by_native(self) -> ProjectLocalProductDecision {
        ProjectLocalProductDecision {
            challenge: self,
            approved: true,
        }
    }
    pub fn deny_by_native(self) -> ProjectLocalProductDecision {
        ProjectLocalProductDecision {
            challenge: self,
            approved: false,
        }
    }
}
pub enum ProjectLocalProductDecisionOutcome {
    Denied { key: RunKey, revision: u64 },
    Admitted(Box<FreshProjectLocalReadArm>),
}

/// Unique fresh positive tag25 receipt; no public reconstruction or parts
/// accessor. Only execute_project_local_product_once consumes this arm.
pub struct FreshProjectLocalReadArm {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
    admission: Admission,
}
impl FreshProjectLocalReadArm {
    pub fn key(&self) -> RunKey {
        self.key
    }
    pub fn fence(&self) -> pixh_core::DispatchFence {
        self.fence
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

pub(in crate::service) struct ProjectLocalReadTicket {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
}
pub(in crate::service) struct ConsumedProjectLocalReadArm {
    ticket: ProjectLocalReadTicket,
    admission: Admission,
    call: ParsedCall,
}
/// Only the actual bounded ProjectGrant operation below can construct this
/// move-only value. No public constructor from scalar facts, text, listing,
/// renderer data or caller-supplied canonical bytes. Next tag26 consumes it.
pub struct ActualProjectLocalReadResult {
    ticket: ProjectLocalReadTicket,
    #[allow(dead_code)] // Next durable result module consumes these fields.
    admission: Admission,
    #[allow(dead_code)]
    output: OutputBody,
    reference: BodyRef,
    #[allow(dead_code)]
    tool: Tool,
    cancel: pixh_provider::transport::Cancellation,
}
impl ActualProjectLocalReadResult {
    pub fn key(&self) -> RunKey {
        self.ticket.key
    }
    pub fn fence(&self) -> pixh_core::DispatchFence {
        self.ticket.fence
    }
    pub fn revision(&self) -> u64 {
        self.ticket.revision
    }
    pub fn reference(&self) -> BodyRef {
        self.reference
    }
}

pub(in crate::service) enum ProductLocalMessage {
    Result(Box<result::ProductResultMessage>),
    Request {
        grant: ProductInitialGrant,
        ticket: ProjectInitialProductTicket,
        evidence: Box<VerifiedInitialToolRequest>,
        reply: SyncSender<Result<ProjectLocalProductChallenge, StoreError>>,
    },
    CheckReview {
        grant: ProductInitialGrant,
        check: Box<ReviewCheck>,
        reply: SyncSender<Result<(), StoreError>>,
    },
    Decide {
        grant: ProductInitialGrant,
        decision: Box<ProjectLocalProductDecision>,
        reply: SyncSender<Result<ProjectLocalProductDecisionOutcome, StoreError>>,
    },
    Consume {
        grant: ProductInitialGrant,
        arm: Box<FreshProjectLocalReadArm>,
        cancel: Cancellation,
        reply: SyncSender<Result<ConsumedProjectLocalReadArm, StoreError>>,
    },
    CheckRead {
        grant: ProductInitialGrant,
        ticket: ProjectLocalReadTicket,
        cancel: Cancellation,
        reply: SyncSender<Result<(), StoreError>>,
    },
}
pub(in crate::service) struct ReviewCheck {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
    admission: Admission,
    call: CallRecord,
}
impl ProjectLocalProductChallenge {
    fn check(&self) -> ReviewCheck {
        ReviewCheck {
            actor: self.actor.clone(),
            slot: self.slot.clone(),
            key: self.key,
            fence: self.fence,
            revision: self.revision,
            admission: self.admission,
            call: CallRecord::from_parsed(&self.call),
        }
    }
}
impl ProjectLocalReadTicket {
    fn check(&self) -> Self {
        Self {
            actor: self.actor.clone(),
            slot: self.slot.clone(),
            key: self.key,
            fence: self.fence,
            revision: self.revision,
        }
    }
}
fn local_candidate(live: &LiveProductInitial, revision: u64, call_sha256: [u8; 32]) -> Admission {
    let mut admission = Admission {
        header: Header {
            expected_revision: revision,
            turn: project_steps::historical_turn(&live.binding, live.fence, live.mode),
        },
        call_sha256,
        grant: live.mode.grant,
        review_sha256: [0; 32],
    };
    admission.review_sha256 = admission.expected_review_sha256();
    admission
}

impl HostService {
    pub(super) fn product_local_message(
        &mut self,
        auth: &HostAuthority,
        message: ProductLocalMessage,
    ) {
        match message {
            ProductLocalMessage::Result(message) => self.product_result_message(auth, *message),
            ProductLocalMessage::Request {
                grant,
                ticket,
                evidence,
                reply,
            } => {
                let _ = reply.send(self.request_product_local(auth, grant, ticket, *evidence));
            }
            ProductLocalMessage::CheckReview {
                grant,
                check,
                reply,
            } => {
                let _ = reply.send(self.check_product_local_review(auth, grant, &check, true));
            }
            ProductLocalMessage::Decide {
                grant,
                decision,
                reply,
            } => {
                let _ = reply.send(self.decide_product_local(auth, grant, *decision));
            }
            ProductLocalMessage::Consume {
                grant,
                arm,
                cancel,
                reply,
            } => {
                let _ = reply.send(self.consume_product_local_read(auth, grant, *arm, &cancel));
            }
            ProductLocalMessage::CheckRead {
                grant,
                ticket,
                cancel,
                reply,
            } => {
                let _ = reply.send(self.check_product_local_read(auth, grant, &ticket, &cancel));
            }
        }
    }

    fn exact_product_local_stage(
        &self,
        auth: &HostAuthority,
        live: &LiveProductInitial,
        revision: u64,
        stage: Stage,
    ) -> Result<(), StoreError> {
        self.check_product_stage(auth, live, revision, stage)?;
        let local = live.local.as_ref().ok_or(StoreError::CorruptState)?;
        let desk = &self.store.state.desks[&live.binding.key.workspace];
        let project = &desk.project_runs[&live.binding.key.run];
        if !local.evidence.matches_preparation_witness(&live.witness)
            || project.ledger.call() != Some(&CallRecord::from_parsed(local.evidence.call()))
            || project.ledger.admission() != local.admission
            || project.ledger.output().is_some()
            || project.ledger.disclosure().is_some()
        {
            return Err(StoreError::RequestConflict);
        }
        Ok(())
    }

    fn request_product_local(
        &mut self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        ticket: ProjectInitialProductTicket,
        evidence: VerifiedInitialToolRequest,
    ) -> Result<ProjectLocalProductChallenge, StoreError> {
        let check = ProjectInitialProductCheck {
            actor: ticket.actor,
            slot: ticket.slot,
            key: ticket.key,
            fence: ticket.fence,
            revision: ticket.revision,
        };
        self.check_product_initial(auth, grant, &check)?;
        let live = self
            .live_project_initial_product
            .as_ref()
            .ok_or(StoreError::CorruptState)?;
        if live.local.is_some() || !evidence.matches_preparation_witness(&live.witness) {
            return Err(StoreError::RequestConflict);
        }
        let call = CallRecord::from_parsed(evidence.call());
        let parsed = call.parsed().map_err(|_| StoreError::InvalidInput)?;
        let write = project_steps::RequestRecord::from_call(
            Header {
                expected_revision: live.revision,
                turn: project_steps::historical_turn(&live.binding, live.fence, live.mode),
            },
            &parsed,
        )?;
        let mut live = self
            .live_project_initial_product
            .take()
            .ok_or(StoreError::CorruptState)?;
        let result = (|| {
            let receipt = self.store.execute(
                None,
                live.revision,
                |_| Ok(Record::ProjectStep(project_steps::Write::Requested(write))),
                true,
            )?;
            if !fresh_receipt(receipt, live.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            let slot = Arc::new(());
            let admission = local_candidate(&live, receipt.revision, call.wire_sha256);
            let challenge = ProjectLocalProductChallenge {
                actor: self.identity.clone(),
                slot: slot.clone(),
                key: live.binding.key,
                fence: live.fence,
                revision: receipt.revision,
                admission,
                call: parsed,
            };
            live.local = Some(ProductLocalState {
                slot,
                requested_revision: receipt.revision,
                deadline: Instant::now() + REVIEW_MAX_AGE,
                evidence,
                admission: None,
                admitted_revision: None,
                consumed: false,
            });
            self.exact_product_local_stage(auth, &live, receipt.revision, Stage::Requested)?;
            Ok(challenge)
        })();
        match result {
            Ok(challenge) => {
                self.live_project_initial_product = Some(live);
                Ok(challenge)
            }
            Err(_) => {
                self.store.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }

    fn check_product_local_review(
        &self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        check: &ReviewCheck,
        require_fresh: bool,
    ) -> Result<(), StoreError> {
        let live = self
            .live_project_initial_product
            .as_ref()
            .ok_or(StoreError::Unauthorized)?;
        let local = live.local.as_ref().ok_or(StoreError::Unauthorized)?;
        if !Arc::ptr_eq(&self.identity, &check.actor)
            || !Arc::ptr_eq(&local.slot, &check.slot)
            || live.binding.key != check.key
            || live.fence != check.fence
            || local.requested_revision != check.revision
            || local.admission.is_some()
            || local.admitted_revision.is_some()
            || local.consumed
            || (require_fresh && Instant::now() >= local.deadline)
            || !grant.matches(live.binding.task.scope, check.revision, live.mode.grant)
            || check.call != CallRecord::from_parsed(local.evidence.call())
            || check.admission != local_candidate(live, check.revision, check.call.wire_sha256)
        {
            return Err(StoreError::RequestConflict);
        }
        self.exact_product_local_stage(auth, live, check.revision, Stage::Requested)
    }

    fn decide_product_local(
        &mut self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        decision: ProjectLocalProductDecision,
    ) -> Result<ProjectLocalProductDecisionOutcome, StoreError> {
        let check = decision.challenge.check();
        self.check_product_local_review(auth, grant, &check, decision.approved)?;
        let mut live = self
            .live_project_initial_product
            .take()
            .ok_or(StoreError::CorruptState)?;
        let result = (|| {
            if !decision.approved {
                let reason = CloseReason::DeniedBeforeAdmission;
                let receipt = self.store.execute(
                    None,
                    check.revision,
                    |_| {
                        Ok(Record::ProjectStep(project_steps::Write::Close(Close {
                            header: check.admission.header,
                            reason,
                        })))
                    },
                    true,
                )?;
                if !fresh_receipt(receipt, check.revision) {
                    return Err(StoreError::OutcomeUnknown);
                }
                let state = &self.store.state;
                let desk = &state.desks[&check.key.workspace];
                let read = desk
                    .team_runs
                    .read_execution(&desk.workspace, receipt.revision, live.binding.task.task)?
                    .ok_or(StoreError::CorruptState)?;
                let retained = &desk.project_runs[&check.key.run];
                if state.revision != receipt.revision
                    || self.store.head.revision != receipt.revision
                    || read.binding != live.binding
                    || read.run.key != check.key
                    || read.run.fence != Some(check.fence)
                    || read.run.phase != RunPhase::Closed
                    || read.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
                    || read.run.cancel_requested
                    || read.result.is_some()
                    || read.run.result_id.is_some()
                    || read.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
                    || retained.mode != live.mode
                    || retained.armed_revision != Some(live.revision)
                    || retained.ledger.terminal() != Some(Terminal::Closed(reason))
                    || retained.ledger.call() != Some(&check.call)
                    || retained.ledger.admission().is_some()
                    || retained.local_result_request.is_some()
                {
                    return Err(StoreError::OutcomeUnknown);
                }
                let (durable, head) = reconstruct(&self.store.conn)?;
                if durable != *state || head != self.store.head {
                    return Err(StoreError::OutcomeUnknown);
                }
                return Ok(ProjectLocalProductDecisionOutcome::Denied {
                    key: check.key,
                    revision: receipt.revision,
                });
            }
            let receipt = self.store.execute(
                None,
                check.revision,
                |_| {
                    Ok(Record::ProjectStep(project_steps::Write::Admit(
                        check.admission,
                    )))
                },
                true,
            )?;
            if !fresh_receipt(receipt, check.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            let local = live.local.as_mut().ok_or(StoreError::CorruptState)?;
            local.admission = Some(check.admission);
            local.admitted_revision = Some(receipt.revision);
            self.exact_product_local_stage(auth, &live, receipt.revision, Stage::Admitted)?;
            Ok(ProjectLocalProductDecisionOutcome::Admitted(Box::new(
                FreshProjectLocalReadArm {
                    actor: self.identity.clone(),
                    slot: check.slot,
                    key: check.key,
                    fence: check.fence,
                    revision: receipt.revision,
                    admission: check.admission,
                },
            )))
        })();
        match result {
            Ok(outcome) => {
                if matches!(&outcome, ProjectLocalProductDecisionOutcome::Admitted(_)) {
                    self.live_project_initial_product = Some(live);
                }
                Ok(outcome)
            }
            Err(_) => {
                self.store.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }

    fn consume_product_local_read(
        &mut self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        arm: FreshProjectLocalReadArm,
        cancel: &Cancellation,
    ) -> Result<ConsumedProjectLocalReadArm, StoreError> {
        require_local_not_cancelled(cancel)?;
        let live = self
            .live_project_initial_product
            .as_ref()
            .ok_or(StoreError::Unauthorized)?;
        let local = live.local.as_ref().ok_or(StoreError::Unauthorized)?;
        if !Arc::ptr_eq(&self.identity, &arm.actor)
            || !Arc::ptr_eq(&local.slot, &arm.slot)
            || live.binding.key != arm.key
            || live.fence != arm.fence
            || local.admitted_revision != Some(arm.revision)
            || local.admission != Some(arm.admission)
            || local.consumed
            || Instant::now() >= local.deadline
            || !grant.matches(live.binding.task.scope, arm.revision, live.mode.grant)
        {
            return Err(StoreError::RequestConflict);
        }
        self.exact_product_local_stage(auth, live, arm.revision, Stage::Admitted)?;
        let call = CallRecord::from_parsed(local.evidence.call())
            .parsed()
            .map_err(|_| StoreError::CorruptState)?;
        // Do not consume even a valid positive arm if the real owner has
        // already cancelled while the actor was checking durable custody.
        require_local_not_cancelled(cancel)?;
        self.live_project_initial_product
            .as_mut()
            .and_then(|live| live.local.as_mut())
            .ok_or(StoreError::CorruptState)?
            .consumed = true;
        Ok(ConsumedProjectLocalReadArm {
            ticket: ProjectLocalReadTicket {
                actor: arm.actor,
                slot: arm.slot,
                key: arm.key,
                fence: arm.fence,
                revision: arm.revision,
            },
            admission: arm.admission,
            call,
        })
    }
    fn check_product_local_read(
        &self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        ticket: &ProjectLocalReadTicket,
        cancel: &Cancellation,
    ) -> Result<(), StoreError> {
        require_local_not_cancelled(cancel)?;
        let live = self
            .live_project_initial_product
            .as_ref()
            .ok_or(StoreError::Unauthorized)?;
        let local = live.local.as_ref().ok_or(StoreError::Unauthorized)?;
        if !Arc::ptr_eq(&self.identity, &ticket.actor)
            || !Arc::ptr_eq(&local.slot, &ticket.slot)
            || live.binding.key != ticket.key
            || live.fence != ticket.fence
            || local.admitted_revision != Some(ticket.revision)
            || local.admission.is_none()
            || !local.consumed
            || Instant::now() >= local.deadline
            || !grant.matches(live.binding.task.scope, ticket.revision, live.mode.grant)
        {
            return Err(StoreError::RequestConflict);
        }
        self.exact_product_local_stage(auth, live, ticket.revision, Stage::Admitted)?;
        require_local_not_cancelled(cancel)
    }
}

impl CatalogActor {
    /// Native owner with same real held grant and actual verified provider
    /// tool response. No provider text or parsed call can substitute evidence.
    pub fn request_project_local_product(
        &self,
        grant: &LiveGrantObservation<'_>,
        ticket: ProjectInitialProductTicket,
        evidence: VerifiedInitialToolRequest,
    ) -> Result<ProjectLocalProductChallenge, StoreError> {
        let grant = ProductInitialGrant::capture(grant)?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Request {
                grant,
                ticket,
                evidence: Box::new(evidence),
                reply,
            })),
        )))?;
        receive(rx)
    }
    pub fn check_project_local_product_review(
        &self,
        grant: &LiveGrantObservation<'_>,
        challenge: &ProjectLocalProductChallenge,
    ) -> Result<(), StoreError> {
        let grant = ProductInitialGrant::capture(grant)?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::CheckReview {
                grant,
                check: Box::new(challenge.check()),
                reply,
            })),
        )))?;
        receive(rx)
    }
    pub fn decide_project_local_product(
        &self,
        grant: &LiveGrantObservation<'_>,
        decision: ProjectLocalProductDecision,
    ) -> Result<ProjectLocalProductDecisionOutcome, StoreError> {
        let grant = ProductInitialGrant::capture(grant)?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Decide {
                grant,
                decision: Box::new(decision),
                reply,
            })),
        )))?;
        receive(rx)
    }
    fn check_product_read_receipt(
        &self,
        grant: &ProjectGrant,
        selected: CurrentWorkspace,
        access: AccessRequest,
        ticket: &ProjectLocalReadTicket,
        cancel: &Cancellation,
    ) -> Result<(), StoreError> {
        require_local_not_cancelled(cancel)?;
        // Protected handle + chosen path identity, before AND after actual IO.
        grant
            .revalidate_native_candidate()
            .map_err(|_| StoreError::UnsafeStore)?;
        let observed = grant
            .observe_live_protected_scope(selected, access)
            .map_err(|_| StoreError::UnsafeStore)?;
        let grant = ProductInitialGrant::capture(&observed)?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::CheckRead {
                grant,
                ticket: ticket.check(),
                cancel: cancel.clone(),
                reply,
            })),
        )))?;
        receive(rx)
    }
    /// Native owner must hold the actual active protected ProjectGrant guard
    /// through this call. Only the genuine descriptor-relative operation can
    /// produce ActualProjectLocalReadResult. A stale, missing, lost or expired
    /// receipt never authorizes local IO; after the arm is consumed, any
    /// error is conservatively unknown and cannot be retried/reconstructed.
    pub fn execute_project_local_product_once(
        &self,
        grant: &ProjectGrant,
        selected: CurrentWorkspace,
        access: AccessRequest,
        arm: FreshProjectLocalReadArm,
        cancel: &Cancellation,
    ) -> Result<ActualProjectLocalReadResult, StoreError> {
        // This is the retained signal for this logical worker run, not a
        // fresh substitute signal. A pre-cancelled call never touches the
        // protected root and drops its sole move-only arm without IO.
        require_local_not_cancelled(cancel)?;
        grant
            .revalidate_native_candidate()
            .map_err(|_| StoreError::UnsafeStore)?;
        let observed = grant
            .observe_live_protected_scope(selected, access)
            .map_err(|_| StoreError::UnsafeStore)?;
        let fact = ProductInitialGrant::capture(&observed)?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Consume {
                grant: fact,
                arm: Box::new(arm),
                cancel: cancel.clone(),
                reply,
            })),
        )))?;
        let admitted = receive(rx)?;
        let result = (|| {
            require_local_not_cancelled(cancel)?;
            self.check_product_read_receipt(grant, selected, access, &admitted.ticket, cancel)?;
            let tool = admitted.call.tool();
            let components = admitted.call.components();
            // Bounded synchronous kernel operations are not interruptible.
            // Check as close as possible to the sole actual IO call, then
            // discard all bytes if cancellation races that operation.
            require_local_not_cancelled(cancel)?;
            let output = match tool {
                Tool::ReadText => {
                    let text = grant
                        .read_text_bounded(
                            selected,
                            access,
                            components,
                            MAX_PROJECT_TOOL_OUTPUT_BYTES,
                        )
                        .map_err(|_| StoreError::UnsafeStore)?;
                    OutputBody::Text {
                        bytes: u32::try_from(text.bytes).map_err(|_| StoreError::Bound)?,
                        text: text.text,
                    }
                }
                Tool::ListDirectory => {
                    let list = grant
                        .list(selected, access, components)
                        .map_err(|_| StoreError::UnsafeStore)?;
                    OutputBody::Directory {
                        entries: list
                            .entries
                            .into_iter()
                            .map(|entry| DirectoryEntry {
                                name: entry.name,
                                kind: match entry.kind {
                                    ProjectEntryKind::Directory => EntryKind::Directory,
                                    ProjectEntryKind::File => EntryKind::File,
                                },
                                bytes: entry.bytes,
                            })
                            .collect(),
                        excluded: u32::try_from(list.excluded).map_err(|_| StoreError::Bound)?,
                    }
                }
            };
            require_local_not_cancelled(cancel)?;
            let (_, reference) = output.encode(tool).map_err(|_| StoreError::Bound)?;
            self.check_product_read_receipt(grant, selected, access, &admitted.ticket, cancel)?;
            require_local_not_cancelled(cancel)?;
            Ok(ActualProjectLocalReadResult {
                ticket: admitted.ticket,
                admission: admitted.admission,
                output,
                reference,
                tool,
                cancel: cancel.clone(),
            })
        })();
        result.map_err(|_: StoreError| StoreError::OutcomeUnknown)
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    #[test]
    fn product_local_preflight_refuses_same_logical_cancel_signal() {
        let cancel = Cancellation::new();
        let actor_signal = cancel.clone();
        assert!(require_local_not_cancelled(&cancel).is_ok());
        assert!(require_local_not_cancelled(&actor_signal).is_ok());
        cancel.cancel();
        assert!(matches!(
            require_local_not_cancelled(&cancel),
            Err(StoreError::Unavailable)
        ));
        assert!(matches!(
            require_local_not_cancelled(&actor_signal),
            Err(StoreError::Unavailable)
        ));
        assert!(require_local_not_cancelled(&Cancellation::new()).is_ok());
    }
}
