//! Product local-result and independent disclosure admission. No raw result
//! ingress, renderer command, external request, tool IO or replay here.
//! The preceding product-local module alone mints actual protected IO proof.
use super::*;
#[path = "project_initial_product_terminal.rs"]
pub(super) mod terminal;
use pixh_provider::registry::project_evidence::product_wire::{
    ProductContinuationCandidate, ProductContinuationDigests, ProductContinuationWitness,
};
use pixh_tool_broker::project_protocol::{
    BodyRef, Close, CloseReason, Disclosure, Header, Stage, Terminal,
};
pub use terminal::{ProjectContinuationTerminalReceipt, ProjectContinuationTerminalStatus};

#[derive(Clone, Copy, Eq, PartialEq)]
enum DisclosureStage {
    Ready,
    Review,
    Armed,
    Consumed,
}

pub(in crate::service) struct LiveProductDisclosure {
    slot: Arc<()>,
    request: RequestId,
    record: Disclosure,
    stage: DisclosureStage,
    witness: Option<ProductContinuationWitness>,
    destination: String,
    model: String,
    tool: Tool,
    components: Vec<String>,
    deadline: Instant,
    // Retain the actual local owner signal, never a caller replacement.
    cancel: pixh_provider::transport::Cancellation,
}

pub struct ProjectDisclosurePreparationTicket {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
}
impl ProjectDisclosurePreparationTicket {
    pub fn key(&self) -> RunKey {
        self.key
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// Actual local result is durable before any continuation preparation.
/// Only the trusted native worker receives the exact canonical bytes and
/// original verified initial evidence. This is not a disclosure permit.
pub struct ProjectLocalResultReady {
    ticket: ProjectDisclosurePreparationTicket,
    evidence: VerifiedInitialToolRequest,
    bytes: Vec<u8>,
    digests: ProductContinuationDigests,
    body: BodyRef,
    request: RequestId,
}
impl ProjectLocalResultReady {
    pub fn key(&self) -> RunKey {
        self.ticket.key
    }
    pub fn revision(&self) -> u64 {
        self.ticket.revision
    }
    pub fn result_request(&self) -> RequestId {
        self.request
    }
    pub fn body(&self) -> BodyRef {
        self.body
    }
    pub fn into_continuation_input(
        self,
    ) -> (
        ProjectDisclosurePreparationTicket,
        VerifiedInitialToolRequest,
        Vec<u8>,
        ProductContinuationDigests,
    ) {
        (self.ticket, self.evidence, self.bytes, self.digests)
    }
}

/// Native-only immutable review, no Debug, Clone or renderer serialization.
/// Relative path only; no grant root or credentials.
pub struct ProjectDisclosureReviewView {
    pub scope: Scope,
    pub key: RunKey,
    pub fence: pixh_core::DispatchFence,
    pub revision: u64,
    pub body: BodyRef,
    pub context_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
    pub destination: String,
    pub model: String,
    pub tool: Tool,
    pub components: Vec<String>,
}
pub struct ProjectDisclosureProductReview {
    ticket: ProjectDisclosurePreparationTicket,
    candidate: ProductContinuationCandidate,
    view: ProjectDisclosureReviewView,
    admission: Admission,
    local_result: pixh_tool_broker::project_protocol::LocalResult,
    disclosure: Disclosure,
    transport: ProviderTransport,
}
pub struct ProjectDisclosureProductDecision {
    review: ProjectDisclosureProductReview,
    approved: bool,
}
impl ProjectDisclosureProductReview {
    pub fn view(&self) -> &ProjectDisclosureReviewView {
        &self.view
    }
    /// Native-only read-only presentation of the verified durable records
    /// and exact immutable wire payload. These facts confer no approval.
    pub fn native_records(
        &self,
    ) -> (
        Admission,
        pixh_tool_broker::project_protocol::LocalResult,
        Disclosure,
    ) {
        (self.admission, self.local_result, self.disclosure)
    }
    pub fn native_payload(
        &self,
    ) -> Option<(
        &ParsedCall,
        &pixh_provider::project_tool::ContinuationPreparation,
        &[u8],
    )> {
        Some((
            self.candidate.call(),
            self.candidate.preparation(),
            self.candidate.canonical_tool_result()?,
        ))
    }
    pub fn native_transport(&self) -> ProviderTransport {
        self.transport
    }
    /// Trusted native owner only after the separate affirmative disclosure
    /// decision about the exact local result and provider destination.
    pub fn approve_by_host(self) -> ProjectDisclosureProductDecision {
        ProjectDisclosureProductDecision {
            review: self,
            approved: true,
        }
    }
    pub fn deny_by_host(self) -> ProjectDisclosureProductDecision {
        ProjectDisclosureProductDecision {
            review: self,
            approved: false,
        }
    }
}
pub enum ProjectDisclosureProductStep {
    Denied(ProjectDisclosureDenied),
    Armed(Box<FreshProjectDisclosureProductArm>),
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ProjectDisclosureDenied {
    pub key: RunKey,
    pub revision: u64,
    pub termination: ModelEndReason,
}
pub struct FreshProjectDisclosureProductArm {
    ticket: ProjectDisclosurePreparationTicket,
    revision: u64,
    candidate: ProductContinuationCandidate,
}
impl FreshProjectDisclosureProductArm {
    pub fn key(&self) -> RunKey {
        self.ticket.key
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}
pub struct ProjectDisclosureProductTicket {
    actor: Arc<()>,
    slot: Arc<()>,
    key: RunKey,
    fence: pixh_core::DispatchFence,
    revision: u64,
}
impl ProjectDisclosureProductTicket {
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
pub struct ConsumedProjectDisclosureProductArm {
    ticket: ProjectDisclosureProductTicket,
    candidate: ProductContinuationCandidate,
}
impl ConsumedProjectDisclosureProductArm {
    /// Actual future worker must obtain its separate positive bounded ACK
    /// before converting this consumed actor value into provider transport.
    /// Product wire remains sealed; no dispatch is implemented here.
    pub fn into_dispatch(self) -> (ProjectDisclosureProductTicket, ProductContinuationCandidate) {
        (self.ticket, self.candidate)
    }
}

pub(in crate::service) enum ProductResultMessage {
    Terminal(Box<terminal::ProductTerminalMessage>),
    Record(
        ProductInitialGrant,
        Box<ActualProjectLocalReadResult>,
        SyncSender<Result<ProjectLocalResultReady, StoreError>>,
    ),
    Preview(
        ProductInitialGrant,
        ProjectDisclosurePreparationTicket,
        Box<ProductContinuationCandidate>,
        SyncSender<Result<ProjectDisclosureProductReview, StoreError>>,
    ),
    Decide(
        ProductInitialGrant,
        Box<ProjectDisclosureProductDecision>,
        SyncSender<Result<ProjectDisclosureProductStep, StoreError>>,
    ),
    Consume(
        ProductInitialGrant,
        Box<FreshProjectDisclosureProductArm>,
        SyncSender<Result<ConsumedProjectDisclosureProductArm, StoreError>>,
    ),
    Check(
        ProductInitialGrant,
        ProjectDisclosureProductTicket,
        SyncSender<Result<(), StoreError>>,
    ),
}

impl HostService {
    pub(in crate::service) fn product_result_message(
        &mut self,
        auth: &HostAuthority,
        msg: ProductResultMessage,
    ) {
        match msg {
            ProductResultMessage::Terminal(message) => {
                self.product_terminal_message(auth, *message)
            }
            ProductResultMessage::Record(grant, result, reply) => {
                let _ = reply.send(self.record_product_local_result(auth, grant, *result));
            }
            ProductResultMessage::Preview(grant, ticket, candidate, reply) => {
                let _ =
                    reply.send(self.preview_product_disclosure(auth, grant, ticket, *candidate));
            }
            ProductResultMessage::Decide(grant, decision, reply) => {
                let _ = reply.send(self.decide_product_disclosure(auth, grant, *decision));
            }
            ProductResultMessage::Consume(grant, arm, reply) => {
                let _ = reply.send(self.consume_product_disclosure(auth, grant, *arm));
            }
            ProductResultMessage::Check(grant, ticket, reply) => {
                let _ = reply.send(self.check_consumed_product_disclosure(auth, grant, &ticket));
            }
        }
    }

    /// This readback is durable state comparison, not a fresh grant. Every
    /// pre-operation caller separately compares the actual held observation.
    fn exact_product_result_stage<'a>(
        &'a self,
        auth: &HostAuthority,
        key: RunKey,
        fence: pixh_core::DispatchFence,
        revision: u64,
        stage: Stage,
    ) -> Result<
        (
            &'a LiveProductInitial,
            &'a project_queue::ProjectState,
            Admission,
            ApprovedProviderMetadata,
        ),
        StoreError,
    > {
        let live = self
            .live_project_initial_product
            .as_ref()
            .ok_or(StoreError::Unauthorized)?;
        if live.binding.key != key || live.fence != fence {
            return Err(StoreError::Unauthorized);
        }
        let metadata = self.check_product_stage_details(auth, live, revision, stage)?;
        let desk = self
            .store
            .state
            .desks
            .get(&key.workspace)
            .ok_or(StoreError::CorruptState)?;
        let project = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::CorruptState)?;
        let turn = project_steps::historical_turn(&live.binding, fence, live.mode);
        let admission = project.ledger.admission().ok_or(StoreError::CorruptState)?;
        if project.ledger.turn() != Some(turn)
            || admission.header.turn != turn
            || admission.grant != live.mode.grant
            || project
                .ledger
                .last_revision()
                .and_then(|r| r.checked_add(1))
                != Some(revision)
        {
            return Err(StoreError::RequestConflict);
        }
        Ok((live, project, admission, metadata))
    }

    fn record_product_local_result(
        &mut self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        result: ActualProjectLocalReadResult,
    ) -> Result<ProjectLocalResultReady, StoreError> {
        let t = &result.ticket;
        let key = t.key;
        let fence = t.fence;
        let revision = t.revision;
        let (live, project, admission, _) =
            self.exact_product_result_stage(auth, key, fence, revision, Stage::Admitted)?;
        let local = live.local.as_ref().ok_or(StoreError::Unauthorized)?;
        if !Arc::ptr_eq(&t.actor, &self.identity)
            || !Arc::ptr_eq(&t.slot, &local.slot)
            || !grant.matches(live.binding.task.scope, revision, live.mode.grant)
            || !local.consumed
            || local.admitted_revision != Some(revision)
            || local.admission != Some(admission)
            || result.admission != admission
            || project.local_result_request.is_some()
            || live.disclosure.is_some()
            || result.tool != local.evidence.call().tool()
            || local.evidence.call().request_sha256() != admission.call_sha256
            || !local.evidence.matches_preparation_witness(&live.witness)
        {
            return Err(StoreError::Unauthorized);
        }
        let record = Record::ProjectStep(project_steps::Write::LocalResult(
            project_steps::ResultRecord::from_output(
                Header {
                    expected_revision: revision,
                    turn: admission.header.turn,
                },
                admission.admission_sha256(),
                result.tool,
                &result.output,
            )?,
        ));
        let expected_bytes = record
            .body_bytes()
            .ok_or(StoreError::CorruptState)?
            .to_vec();
        if BodyRef::from_bytes(&expected_bytes).map_err(|_| StoreError::Bound)? != result.reference
        {
            return Err(StoreError::RequestConflict);
        }
        let receipt = self.store.execute(None, revision, |_| Ok(record), true)?;
        let verified: Result<_, StoreError> = (|| {
            let (live, project, admitted, metadata) = self.exact_product_result_stage(
                auth,
                key,
                fence,
                receipt.revision,
                Stage::LocalReady,
            )?;
            if receipt.disposition != Disposition::Committed
                || receipt.intent.is_some()
                || revision.checked_add(1) != Some(receipt.revision)
                || admitted != admission
                || project.ledger.output() != Some(result.reference)
                || project.local_result_request != Some(receipt.request_id)
                || project.ledger.disclosure().is_some()
            {
                return Err(StoreError::CorruptState);
            }
            let bytes = transcript::read_body(
                &self.store.conn,
                receipt.request_id,
                u64::from(result.reference.bytes),
            )?;
            if bytes != expected_bytes {
                return Err(StoreError::CorruptState);
            }
            let local = live.local.as_ref().ok_or(StoreError::CorruptState)?;
            // Actor derives exact new digests from retained original request
            // and actual readback bytes, never from a caller hash assertion.
            let prepared = local
                .evidence
                .derive_continuation_comparison(&bytes, result.reference.sha256)
                .map_err(|_| StoreError::RequestConflict)?;
            let disclosure = Disclosure::for_prepared(
                Header {
                    expected_revision: receipt.revision,
                    turn: admission.header.turn,
                },
                admission,
                result.reference,
                &prepared,
            )
            .map_err(|_| StoreError::RequestConflict)?;
            Ok((
                bytes,
                disclosure,
                metadata.destination().to_owned(),
                metadata.model().to_owned(),
                local.evidence.call().components().to_vec(),
            ))
        })();
        let (bytes, disclosure, destination, model, components) = verified.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })?;
        let live = self
            .live_project_initial_product
            .as_mut()
            .ok_or(StoreError::OutcomeUnknown)?;
        let local = live.local.take().ok_or(StoreError::OutcomeUnknown)?;
        let slot = Arc::new(());
        live.disclosure = Some(LiveProductDisclosure {
            slot: slot.clone(),
            request: receipt.request_id,
            record: disclosure,
            stage: DisclosureStage::Ready,
            witness: None,
            destination,
            model,
            tool: result.tool,
            components,
            deadline: Instant::now() + REVIEW_MAX_AGE,
            cancel: result.cancel,
        });
        let digests = ProductContinuationDigests {
            output_sha256: result.reference.sha256,
            context_sha256: disclosure.continuation_context_sha256,
            request_sha256: disclosure.continuation_request_sha256,
        };
        Ok(ProjectLocalResultReady {
            ticket: ProjectDisclosurePreparationTicket {
                actor: self.identity.clone(),
                slot,
                key,
                fence,
                revision: receipt.revision,
            },
            evidence: local.evidence,
            bytes,
            digests,
            body: result.reference,
            request: receipt.request_id,
        })
    }

    fn check_disclosure_candidate<'a>(
        &'a self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        ticket: &ProjectDisclosurePreparationTicket,
        candidate: &ProductContinuationCandidate,
        revision: u64,
        stage: DisclosureStage,
    ) -> Result<&'a LiveProductDisclosure, StoreError> {
        let ledger_stage = if matches!(stage, DisclosureStage::Ready | DisclosureStage::Review) {
            Stage::LocalReady
        } else {
            Stage::DisclosureArmed
        };
        let (initial, project, admission, metadata) = self.exact_product_result_stage(
            auth,
            ticket.key,
            ticket.fence,
            revision,
            ledger_stage,
        )?;
        let live = initial
            .disclosure
            .as_ref()
            .ok_or(StoreError::Unauthorized)?;
        let binding = candidate.binding();
        let record = live.record;
        if !Arc::ptr_eq(&ticket.actor, &self.identity)
            || !Arc::ptr_eq(&ticket.slot, &live.slot)
            || ticket.revision != record.header.expected_revision
            || live.stage != stage
            || !grant.matches(initial.binding.task.scope, revision, initial.mode.grant)
            || project.local_result_request != Some(live.request)
            || project.ledger.output() != Some(record.output)
            || record.admission_sha256 != admission.admission_sha256()
            || (if ledger_stage == Stage::DisclosureArmed {
                project.ledger.disclosure() != Some(record)
            } else {
                project.ledger.disclosure().is_some()
            })
            || !candidate.matches_initial(&initial.witness)
            || binding.call_sha256 != admission.call_sha256
            || binding.continuation.output_sha256 != record.output.sha256
            || binding.continuation.context_sha256 != record.continuation_context_sha256
            || binding.continuation.request_sha256 != record.continuation_request_sha256
            || metadata.destination() != live.destination
            || metadata.model() != live.model
        {
            return Err(StoreError::Unauthorized);
        }
        if stage != DisclosureStage::Ready
            && !live
                .witness
                .as_ref()
                .is_some_and(|w| candidate.matches_witness(w))
        {
            return Err(StoreError::Unauthorized);
        }
        if Disclosure::for_prepared(
            record.header,
            admission,
            record.output,
            candidate.preparation(),
        )
        .map_err(|_| StoreError::RequestConflict)?
            != record
        {
            return Err(StoreError::RequestConflict);
        }
        let bytes = transcript::read_body(
            &self.store.conn,
            live.request,
            u64::from(record.output.bytes),
        )?;
        if BodyRef::from_bytes(&bytes).map_err(|_| StoreError::CorruptState)? != record.output {
            return Err(StoreError::CorruptState);
        }
        // Review and subsequent dispatch are of the actual local-result
        // bytes, not just equality of separately supplied scalar hashes.
        if candidate.canonical_tool_result() != Some(bytes.as_slice()) {
            return Err(StoreError::RequestConflict);
        }
        Ok(live)
    }

    fn preview_product_disclosure(
        &mut self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        ticket: ProjectDisclosurePreparationTicket,
        candidate: ProductContinuationCandidate,
    ) -> Result<ProjectDisclosureProductReview, StoreError> {
        let live = self.check_disclosure_candidate(
            auth,
            grant,
            &ticket,
            &candidate,
            ticket.revision,
            DisclosureStage::Ready,
        )?;
        if Instant::now() >= live.deadline || live.cancel.is_cancelled() {
            return Err(StoreError::Unavailable);
        }
        let disclosure = live.record;
        let (_, project, admission, metadata) = self.exact_product_result_stage(
            auth,
            ticket.key,
            ticket.fence,
            ticket.revision,
            Stage::LocalReady,
        )?;
        let local_result = pixh_tool_broker::project_protocol::LocalResult {
            header: Header {
                expected_revision: project
                    .ledger
                    .last_revision()
                    .ok_or(StoreError::CorruptState)?,
                turn: admission.header.turn,
            },
            admission_sha256: admission.admission_sha256(),
            output: disclosure.output,
        };
        let transport = metadata.transport_eligibility();
        if transport == ProviderTransport::Unavailable {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let view = ProjectDisclosureReviewView {
            scope: grant.scope,
            key: ticket.key,
            fence: ticket.fence,
            revision: ticket.revision,
            body: live.record.output,
            context_sha256: live.record.continuation_context_sha256,
            request_sha256: live.record.continuation_request_sha256,
            destination: live.destination.clone(),
            model: live.model.clone(),
            tool: live.tool,
            components: live.components.clone(),
        };
        let live = self
            .live_project_initial_product
            .as_mut()
            .and_then(|run| run.disclosure.as_mut())
            .ok_or(StoreError::CorruptState)?;
        live.witness = Some(candidate.witness());
        live.stage = DisclosureStage::Review;
        live.deadline = Instant::now() + REVIEW_MAX_AGE;
        Ok(ProjectDisclosureProductReview {
            ticket,
            candidate,
            view,
            admission,
            local_result,
            disclosure,
            transport,
        })
    }

    fn decide_product_disclosure(
        &mut self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        decision: ProjectDisclosureProductDecision,
    ) -> Result<ProjectDisclosureProductStep, StoreError> {
        let ProjectDisclosureProductReview {
            ticket, candidate, ..
        } = decision.review;
        let live = self.check_disclosure_candidate(
            auth,
            grant,
            &ticket,
            &candidate,
            ticket.revision,
            DisclosureStage::Review,
        )?;
        if decision.approved && (Instant::now() >= live.deadline || live.cancel.is_cancelled()) {
            return Err(StoreError::Unavailable);
        }
        let record = live.record;
        let result_request = live.request;
        let key = ticket.key;
        let fence = ticket.fence;
        let revision = ticket.revision;
        let write = if decision.approved {
            project_steps::Write::DisclosureArm(record)
        } else {
            project_steps::Write::Close(Close {
                header: record.header,
                reason: CloseReason::DisclosureDenied,
            })
        };
        let receipt =
            self.store
                .execute(None, revision, |_| Ok(Record::ProjectStep(write)), true)?;
        let verified: Result<(), StoreError> = (|| {
            if receipt.disposition != Disposition::Committed
                || receipt.intent.is_some()
                || revision.checked_add(1) != Some(receipt.revision)
            {
                return Err(StoreError::CorruptState);
            }
            if decision.approved {
                let (_, project, _, _) = self.exact_product_result_stage(
                    auth,
                    key,
                    fence,
                    receipt.revision,
                    Stage::DisclosureArmed,
                )?;
                if project.ledger.disclosure() != Some(record)
                    || project.local_result_request != Some(result_request)
                    || project.ledger.output() != Some(record.output)
                {
                    return Err(StoreError::CorruptState);
                }
            } else {
                let initial = self
                    .live_project_initial_product
                    .as_ref()
                    .ok_or(StoreError::CorruptState)?;
                let desk = self
                    .store
                    .state
                    .desks
                    .get(&key.workspace)
                    .ok_or(StoreError::CorruptState)?;
                let project = desk
                    .project_runs
                    .get(&key.run)
                    .ok_or(StoreError::CorruptState)?;
                let after = desk
                    .team_runs
                    .read_execution(&desk.workspace, receipt.revision, initial.binding.task.task)?
                    .ok_or(StoreError::CorruptState)?;
                if project.ledger.terminal()
                    != Some(Terminal::Closed(CloseReason::DisclosureDenied))
                    || project.local_result_request != Some(result_request)
                    || project.ledger.output() != Some(record.output)
                    || after.binding != initial.binding
                    || after.run.phase != RunPhase::Closed
                    || after.run.fence != Some(fence)
                    || after.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
                    || after.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
                    || after.result.is_some()
                    || after.run.result_id.is_some()
                {
                    return Err(StoreError::CorruptState);
                }
            }
            let bytes = transcript::read_body(
                &self.store.conn,
                result_request,
                u64::from(record.output.bytes),
            )?;
            if BodyRef::from_bytes(&bytes).map_err(|_| StoreError::CorruptState)? != record.output {
                return Err(StoreError::CorruptState);
            }
            let (durable, head) = reconstruct(&self.store.conn)?;
            if durable != self.store.state || head != self.store.head {
                return Err(StoreError::CorruptState);
            }
            Ok(())
        })();
        verified.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })?;
        if !decision.approved {
            self.live_project_initial_product = None;
            return Ok(ProjectDisclosureProductStep::Denied(
                ProjectDisclosureDenied {
                    key,
                    revision: receipt.revision,
                    termination: ModelEndReason::RemoteOutcomeUnknown,
                },
            ));
        }
        let live = self
            .live_project_initial_product
            .as_mut()
            .and_then(|run| run.disclosure.as_mut())
            .ok_or(StoreError::OutcomeUnknown)?;
        live.stage = DisclosureStage::Armed;
        if live.cancel.is_cancelled() {
            // The tag27 commit may have won. Do not return an arm or
            // authorize a continuation; later recovery must reconcile.
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(ProjectDisclosureProductStep::Armed(Box::new(
            FreshProjectDisclosureProductArm {
                ticket,
                revision: receipt.revision,
                candidate,
            },
        )))
    }

    fn consume_product_disclosure(
        &mut self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        arm: FreshProjectDisclosureProductArm,
    ) -> Result<ConsumedProjectDisclosureProductArm, StoreError> {
        let checked = self.check_disclosure_candidate(
            auth,
            grant,
            &arm.ticket,
            &arm.candidate,
            arm.revision,
            DisclosureStage::Armed,
        )?;
        if Instant::now() >= checked.deadline || checked.cancel.is_cancelled() {
            return Err(StoreError::Unavailable);
        }
        let live = self
            .live_project_initial_product
            .as_mut()
            .and_then(|run| run.disclosure.as_mut())
            .ok_or(StoreError::CorruptState)?;
        live.stage = DisclosureStage::Consumed;
        if live.cancel.is_cancelled() {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(ConsumedProjectDisclosureProductArm {
            ticket: ProjectDisclosureProductTicket {
                actor: arm.ticket.actor,
                slot: arm.ticket.slot,
                key: arm.ticket.key,
                fence: arm.ticket.fence,
                revision: arm.revision,
            },
            candidate: arm.candidate,
        })
    }
    fn check_consumed_product_disclosure(
        &self,
        auth: &HostAuthority,
        grant: ProductInitialGrant,
        ticket: &ProjectDisclosureProductTicket,
    ) -> Result<(), StoreError> {
        let (initial, project, _, metadata) = self.exact_product_result_stage(
            auth,
            ticket.key,
            ticket.fence,
            ticket.revision,
            Stage::DisclosureArmed,
        )?;
        let live = initial
            .disclosure
            .as_ref()
            .ok_or(StoreError::Unauthorized)?;
        if !Arc::ptr_eq(&ticket.actor, &self.identity)
            || !Arc::ptr_eq(&ticket.slot, &live.slot)
            || live.stage != DisclosureStage::Consumed
            || Instant::now() >= live.deadline
            || live.cancel.is_cancelled()
            || live.witness.is_none()
            || !grant.matches(
                initial.binding.task.scope,
                ticket.revision,
                initial.mode.grant,
            )
            || live.record.header.expected_revision.checked_add(1) != Some(ticket.revision)
            || project.local_result_request != Some(live.request)
            || project.ledger.disclosure() != Some(live.record)
            || project.ledger.output() != Some(live.record.output)
            || metadata.destination() != live.destination
            || metadata.model() != live.model
        {
            return Err(StoreError::Unauthorized);
        }
        let bytes = transcript::read_body(
            &self.store.conn,
            live.request,
            u64::from(live.record.output.bytes),
        )?;
        if BodyRef::from_bytes(&bytes).map_err(|_| StoreError::CorruptState)? != live.record.output
        {
            return Err(StoreError::CorruptState);
        }
        Ok(())
    }
}

fn result_grant(
    grant: &pixh_project::ProjectGrant,
    selected: pixh_project::CurrentWorkspace,
    access: pixh_project::AccessRequest,
) -> Result<ProductInitialGrant, StoreError> {
    grant
        .revalidate_native_candidate()
        .map_err(|_| StoreError::UnsafeStore)?;
    let observed = grant
        .observe_live_protected_scope(selected, access)
        .map_err(|_| StoreError::UnsafeStore)?;
    ProductInitialGrant::capture(&observed)
}
impl CatalogActor {
    pub fn record_project_local_result_product(
        &self,
        grant: &pixh_project::ProjectGrant,
        selected: pixh_project::CurrentWorkspace,
        access: pixh_project::AccessRequest,
        result: ActualProjectLocalReadResult,
    ) -> Result<ProjectLocalResultReady, StoreError> {
        let fact = result_grant(grant, selected, access)?;
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Result(Box::new(
                ProductResultMessage::Record(fact, Box::new(result), tx),
            )))),
        )))?;
        let ready = receive(rx)?;
        grant
            .revalidate_native_candidate()
            .map_err(|_| StoreError::OutcomeUnknown)?;
        Ok(ready)
    }
    pub fn preview_project_disclosure_product(
        &self,
        grant: &pixh_project::ProjectGrant,
        selected: pixh_project::CurrentWorkspace,
        access: pixh_project::AccessRequest,
        ticket: ProjectDisclosurePreparationTicket,
        candidate: ProductContinuationCandidate,
    ) -> Result<ProjectDisclosureProductReview, StoreError> {
        let fact = result_grant(grant, selected, access)?;
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Result(Box::new(
                ProductResultMessage::Preview(fact, ticket, Box::new(candidate), tx),
            )))),
        )))?;
        let review = receive(rx)?;
        grant
            .revalidate_native_candidate()
            .map_err(|_| StoreError::Unavailable)?;
        Ok(review)
    }
    pub fn decide_project_disclosure_product(
        &self,
        grant: &pixh_project::ProjectGrant,
        selected: pixh_project::CurrentWorkspace,
        access: pixh_project::AccessRequest,
        decision: ProjectDisclosureProductDecision,
    ) -> Result<ProjectDisclosureProductStep, StoreError> {
        let fact = result_grant(grant, selected, access)?;
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Result(Box::new(
                ProductResultMessage::Decide(fact, Box::new(decision), tx),
            )))),
        )))?;
        let step = receive(rx)?;
        if matches!(&step, ProjectDisclosureProductStep::Armed(_)) {
            grant
                .revalidate_native_candidate()
                .map_err(|_| StoreError::OutcomeUnknown)?;
        }
        Ok(step)
    }
    pub fn consume_project_disclosure_product(
        &self,
        grant: &pixh_project::ProjectGrant,
        selected: pixh_project::CurrentWorkspace,
        access: pixh_project::AccessRequest,
        arm: FreshProjectDisclosureProductArm,
    ) -> Result<ConsumedProjectDisclosureProductArm, StoreError> {
        let fact = result_grant(grant, selected, access)?;
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Result(Box::new(
                ProductResultMessage::Consume(fact, Box::new(arm), tx),
            )))),
        )))?;
        let consumed = receive(rx)?;
        grant
            .revalidate_native_candidate()
            .map_err(|_| StoreError::OutcomeUnknown)?;
        Ok(consumed)
    }
    /// Actual future transport owner revalidates this exact consumed ticket
    /// and held grant. This does not replace the provider witness or ACK.
    pub fn check_project_disclosure_product_dispatch(
        &self,
        grant: &pixh_project::ProjectGrant,
        selected: pixh_project::CurrentWorkspace,
        access: pixh_project::AccessRequest,
        ticket: &ProjectDisclosureProductTicket,
    ) -> Result<(), StoreError> {
        let fact = result_grant(grant, selected, access)?;
        let check = ProjectDisclosureProductTicket {
            actor: ticket.actor.clone(),
            slot: ticket.slot.clone(),
            key: ticket.key,
            fence: ticket.fence,
            revision: ticket.revision,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Result(Box::new(
                ProductResultMessage::Check(fact, check, tx),
            )))),
        )))?;
        receive(rx)?;
        grant
            .revalidate_native_candidate()
            .map_err(|_| StoreError::UnsafeStore)
    }
}
