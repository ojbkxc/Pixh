//! Product continuation terminal owner. No transport, project read, native
//! approval, generic settlement or reconstructed historical authority here.
use super::*;
use pixh_provider::registry::project_evidence::product_wire::{
    ProductContinuationBinding, ProductContinuationFailureReceipt, ProductContinuationReceipt,
};

/// Actual same-actor terminal receipt, not provider dispatch authority.
/// The final text remains in the existing durable result body, not a debug
/// field or caller-authored result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectContinuationTerminalStatus {
    Completed {
        result_id: pixh_core::ResultId,
        body: BodyRef,
    },
    ClosedUnknown {
        reason: CloseReason,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectContinuationTerminalReceipt {
    pub key: RunKey,
    pub fence: pixh_core::DispatchFence,
    pub revision: u64,
    pub status: ProjectContinuationTerminalStatus,
}

pub(in crate::service) enum ProductTerminalMessage {
    Finish {
        grant: Option<ProductInitialGrant>,
        ticket: ProjectDisclosureProductTicket,
        receipt: Box<ProductContinuationReceipt>,
        reply: SyncSender<Result<ProjectContinuationTerminalReceipt, StoreError>>,
    },
    Failure {
        ticket: ProjectDisclosureProductTicket,
        failure: Box<ProductContinuationFailureReceipt>,
        reply: SyncSender<Result<ProjectContinuationTerminalReceipt, StoreError>>,
    },
    Unpolled {
        ticket: ProjectDisclosureProductTicket,
        candidate: Box<ProductContinuationCandidate>,
        reply: SyncSender<Result<ProjectContinuationTerminalReceipt, StoreError>>,
    },
}

struct TerminalFacts {
    binding: TeamExecutionBinding,
    mode: project_queue::HistoricalProjectMode,
    armed_revision: u64,
    local_request: RequestId,
    disclosure: Disclosure,
}
enum TerminalWrite {
    Finish { text: String, body: BodyRef },
    Unknown(CloseReason),
}

impl HostService {
    pub(super) fn product_terminal_message(
        &mut self,
        auth: &HostAuthority,
        msg: ProductTerminalMessage,
    ) {
        match msg {
            ProductTerminalMessage::Finish {
                grant,
                ticket,
                receipt,
                reply,
            } => {
                let _ = reply.send(self.finish_product_continuation(auth, grant, ticket, *receipt));
            }
            ProductTerminalMessage::Failure {
                ticket,
                failure,
                reply,
            } => {
                let _ = reply.send(self.fail_product_continuation(auth, ticket, *failure));
            }
            ProductTerminalMessage::Unpolled {
                ticket,
                candidate,
                reply,
            } => {
                let _ =
                    reply.send(self.close_unpolled_product_continuation(auth, ticket, *candidate));
            }
        }
    }

    /// Terminal readback is deliberately different from the pre-POST grant
    /// check: it may record Unknown after cancellation, revocation or TTL
    /// expiry without authorizing additional filesystem/network effects.
    /// It still requires this exact consumed live actor slot and durable
    /// disclosure, never just a historical record.
    fn terminal_context<'a>(
        &'a self,
        auth: &HostAuthority,
        ticket: &ProjectDisclosureProductTicket,
        binding: &ProductContinuationBinding,
        matches_witness: impl FnOnce(&ProductContinuationWitness) -> bool,
    ) -> Result<(&'a LiveProductInitial, &'a LiveProductDisclosure), StoreError> {
        let (initial, project, admission, metadata) = self.exact_product_result_stage(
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
        let record = live.record;
        let select = &initial.binding.selection;
        if !Arc::ptr_eq(&self.identity, &ticket.actor)
            || !Arc::ptr_eq(&live.slot, &ticket.slot)
            || live.stage != DisclosureStage::Consumed
            || record.header.expected_revision.checked_add(1) != Some(ticket.revision)
            || project.local_result_request != Some(live.request)
            || project.ledger.output() != Some(record.output)
            || project.ledger.disclosure() != Some(record)
            || record.admission_sha256 != admission.admission_sha256()
            || binding.initial.profile.id().get() != select.profile_id
            || binding.initial.profile.revision() != select.profile_revision
            || binding.initial.model.as_str() != select.model
            || binding.initial.context_sha256 != select.context_sha256
            || binding.initial.request_sha256 != initial.binding.request_sha256
            || binding.call_sha256 != admission.call_sha256
            || binding.continuation.output_sha256 != record.output.sha256
            || binding.continuation.context_sha256 != record.continuation_context_sha256
            || binding.continuation.request_sha256 != record.continuation_request_sha256
            || metadata.destination() != live.destination
            || metadata.model() != live.model
        {
            return Err(StoreError::Unauthorized);
        }
        let witness = live.witness.as_ref().ok_or(StoreError::Unauthorized)?;
        if !matches_witness(witness) {
            return Err(StoreError::Unauthorized);
        }
        let bytes = transcript::read_body(
            &self.store.conn,
            live.request,
            u64::from(record.output.bytes),
        )?;
        if BodyRef::from_bytes(&bytes).map_err(|_| StoreError::CorruptState)? != record.output {
            return Err(StoreError::CorruptState);
        }
        Ok((initial, live))
    }

    fn finish_product_continuation(
        &mut self,
        auth: &HostAuthority,
        grant: Option<ProductInitialGrant>,
        ticket: ProjectDisclosureProductTicket,
        receipt: ProductContinuationReceipt,
    ) -> Result<ProjectContinuationTerminalReceipt, StoreError> {
        let (initial, live) = self.terminal_context(auth, &ticket, receipt.binding(), |w| {
            receipt.matches_witness(w)
        })?;
        // A received strict completion is not successful local settlement
        // after cancellation or loss of the same actual live grant. Close
        // conservatively instead of retaining/displaying late response text.
        let accepted = grant.is_some_and(|grant| {
            grant.matches(
                initial.binding.task.scope,
                ticket.revision,
                initial.mode.grant,
            )
        }) && !live.cancel.is_cancelled();
        let write = if accepted {
            let text = receipt.into_body();
            // Strict provider completion already bounded the response. An
            // invalid local representation is still Unknown, never success.
            match BodyRef::from_bytes(text.as_bytes()) {
                Ok(body)
                    if !text.trim().is_empty()
                        && !text.contains('\0')
                        && text.len() <= MAX_REPLY_BODY_BYTES =>
                {
                    TerminalWrite::Finish { text, body }
                }
                _ => TerminalWrite::Unknown(CloseReason::ContinuationOutcomeUnknown),
            }
        } else {
            TerminalWrite::Unknown(CloseReason::ContinuationOutcomeUnknown)
        };
        self.commit_product_terminal(auth, ticket, write)
    }
    fn fail_product_continuation(
        &mut self,
        auth: &HostAuthority,
        ticket: ProjectDisclosureProductTicket,
        failure: ProductContinuationFailureReceipt,
    ) -> Result<ProjectContinuationTerminalReceipt, StoreError> {
        self.terminal_context(auth, &ticket, failure.binding(), |w| {
            failure.matches_witness(w)
        })?;
        // The public diagnostic enum alone cannot create this path. Even
        // a bound comparison/transport failure is not proof the first
        // provider request had no effect, so overall termination is Unknown.
        self.commit_product_terminal(
            auth,
            ticket,
            TerminalWrite::Unknown(CloseReason::ContinuationOutcomeUnknown),
        )
    }
    fn close_unpolled_product_continuation(
        &mut self,
        auth: &HostAuthority,
        ticket: ProjectDisclosureProductTicket,
        candidate: ProductContinuationCandidate,
    ) -> Result<ProjectContinuationTerminalReceipt, StoreError> {
        self.terminal_context(auth, &ticket, candidate.binding(), |w| {
            candidate.matches_witness(w)
        })?;
        // The unique actual candidate remains owned/unpolled. Consume it;
        // no subsequent substrate invocation can use this same candidate.
        drop(candidate);
        self.commit_product_terminal(
            auth,
            ticket,
            TerminalWrite::Unknown(CloseReason::ContinuationNotAttempted),
        )
    }
    fn commit_product_terminal(
        &mut self,
        auth: &HostAuthority,
        ticket: ProjectDisclosureProductTicket,
        mut write: TerminalWrite,
    ) -> Result<ProjectContinuationTerminalReceipt, StoreError> {
        // Called only after exact opaque evidence comparison above, within
        // this same serialized actor message. Repeat durable readback and
        // original retained cancellation check at the commit boundary.
        let (initial, _, _, _) = self.exact_product_result_stage(
            auth,
            ticket.key,
            ticket.fence,
            ticket.revision,
            Stage::DisclosureArmed,
        )?;
        let live = initial
            .disclosure
            .as_ref()
            .ok_or(StoreError::CorruptState)?;
        if matches!(&write, TerminalWrite::Finish { .. }) && live.cancel.is_cancelled() {
            write = TerminalWrite::Unknown(CloseReason::ContinuationOutcomeUnknown);
        }
        let facts = TerminalFacts {
            binding: initial.binding.clone(),
            mode: initial.mode,
            armed_revision: initial.revision,
            local_request: live.request,
            disclosure: live.record,
        };
        let header = Header {
            expected_revision: ticket.revision,
            turn: facts.disclosure.header.turn,
        };
        let record = match &write {
            TerminalWrite::Finish { text, .. } => {
                project_steps::Write::Finish(project_steps::FinishRecord::from_text(
                    header,
                    facts.disclosure.disclosure_sha256(),
                    text,
                )?)
            }
            TerminalWrite::Unknown(reason) => project_steps::Write::Close(Close {
                header,
                reason: *reason,
            }),
        };
        let receipt = self.store.execute(
            None,
            ticket.revision,
            |_| Ok(Record::ProjectStep(record)),
            true,
        )?;
        let verified = (|| {
            if !fresh_receipt(receipt, ticket.revision) {
                return Err(StoreError::OutcomeUnknown);
            }
            let state = &self.store.state;
            if state.selected != Some(ticket.key.workspace)
                || state.revision != receipt.revision
                || self.store.head.revision != receipt.revision
            {
                return Err(StoreError::CorruptState);
            }
            let desk = state
                .desks
                .get(&ticket.key.workspace)
                .ok_or(StoreError::CorruptState)?;
            let project = desk
                .project_runs
                .get(&ticket.key.run)
                .ok_or(StoreError::CorruptState)?;
            let read = desk
                .team_runs
                .read_execution(&desk.workspace, receipt.revision, facts.binding.task.task)?
                .ok_or(StoreError::CorruptState)?;
            if read.binding != facts.binding
                || read.run.key != ticket.key
                || read.run.fence != Some(ticket.fence)
                || read.run.phase != RunPhase::Closed
                || read.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
                || read.run.review != pixh_core::Review::Unreviewed
                || read.run.cancel_requested
                || project.mode != facts.mode
                || project.armed_revision != Some(facts.armed_revision)
                || project.local_result_request != Some(facts.local_request)
                || project.ledger.output() != Some(facts.disclosure.output)
                || project.ledger.disclosure() != Some(facts.disclosure)
                || project.cancel_revision.is_some()
                || project.revocation_revision.is_some()
            {
                return Err(StoreError::CorruptState);
            }
            let status = match &write {
                TerminalWrite::Finish { text, body } => {
                    let id = pixh_core::ResultId::new(receipt.request_id.get())
                        .ok_or(StoreError::CorruptState)?;
                    if project.ledger.terminal() != Some(Terminal::Completed(*body))
                        || read.run.result_id != Some(id)
                        || read.termination.is_some()
                        || read
                            .result
                            .as_ref()
                            .is_none_or(|r| r.id != id || r.body != *text)
                    {
                        return Err(StoreError::CorruptState);
                    }
                    let bytes = transcript::read_body(
                        &self.store.conn,
                        receipt.request_id,
                        u64::from(body.bytes),
                    )?;
                    if bytes != text.as_bytes()
                        || BodyRef::from_bytes(&bytes).map_err(|_| StoreError::CorruptState)?
                            != *body
                    {
                        return Err(StoreError::CorruptState);
                    }
                    ProjectContinuationTerminalStatus::Completed {
                        result_id: id,
                        body: *body,
                    }
                }
                TerminalWrite::Unknown(reason) => {
                    if project.ledger.terminal() != Some(Terminal::Closed(*reason))
                        || read.run.result_id.is_some()
                        || read.result.is_some()
                        || read.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
                    {
                        return Err(StoreError::CorruptState);
                    }
                    ProjectContinuationTerminalStatus::ClosedUnknown { reason: *reason }
                }
            };
            let (durable, head) = reconstruct(&self.store.conn)?;
            if durable != *state || head != self.store.head {
                return Err(StoreError::CorruptState);
            }
            Ok(ProjectContinuationTerminalReceipt {
                key: ticket.key,
                fence: ticket.fence,
                revision: receipt.revision,
                status,
            })
        })();
        match verified {
            Ok(terminal) => {
                // Consume the only live slot only after positive durable
                // terminal receipt. No historic permit can be recovered.
                self.live_project_initial_product = None;
                Ok(terminal)
            }
            Err(_) => {
                self.store.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }
}
impl CatalogActor {
    fn send_product_continuation_terminal(
        &self,
        message: ProductTerminalMessage,
    ) -> Result<(), StoreError> {
        self.send(Message::ProjectInitialProduct(Box::new(
            ProductInitialMessage::Local(Box::new(ProductLocalMessage::Result(Box::new(
                ProductResultMessage::Terminal(Box::new(message)),
            )))),
        )))
    }
    /// Actual bound receipt after the one continuation future finished.
    /// Missing, stale or changed grant downgrades to durable Unknown,
    /// never authorizes filesystem IO or disclosure. Native owner holds
    /// the same actual grant if it is still available.
    pub fn finish_project_continuation_product(
        &self,
        grant: Option<(
            &pixh_project::ProjectGrant,
            pixh_project::CurrentWorkspace,
            pixh_project::AccessRequest,
        )>,
        ticket: ProjectDisclosureProductTicket,
        receipt: ProductContinuationReceipt,
    ) -> Result<ProjectContinuationTerminalReceipt, StoreError> {
        let held = grant.map(|(grant, _, _)| grant);
        let grant =
            grant.and_then(|(grant, selected, access)| result_grant(grant, selected, access).ok());
        let (reply, rx) = mpsc::sync_channel(1);
        self.send_product_continuation_terminal(ProductTerminalMessage::Finish {
            grant,
            ticket,
            receipt: Box::new(receipt),
            reply,
        })?;
        let terminal = receive(rx)?;
        if matches!(
            terminal.status,
            ProjectContinuationTerminalStatus::Completed { .. }
        ) {
            held.ok_or(StoreError::OutcomeUnknown)?
                .revalidate_native_candidate()
                .map_err(|_| StoreError::OutcomeUnknown)?;
        }
        Ok(terminal)
    }
    /// Actual substrate-minted failure for the exact retained consumed
    /// witness; no caller-authored error, current grant or extra effect.
    pub fn fail_project_continuation_product(
        &self,
        ticket: ProjectDisclosureProductTicket,
        failure: ProductContinuationFailureReceipt,
    ) -> Result<ProjectContinuationTerminalReceipt, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send_product_continuation_terminal(ProductTerminalMessage::Failure {
            ticket,
            failure: Box::new(failure),
            reply,
        })?;
        receive(rx)
    }
    /// Exact consumed actor ticket and actual still-unpolled move-only
    /// candidate returned by private runtime owner after refusal/lost ACK.
    /// This can close only the local history, never claim first POST safe.
    pub fn close_unpolled_project_continuation_product(
        &self,
        ticket: ProjectDisclosureProductTicket,
        candidate: ProductContinuationCandidate,
    ) -> Result<ProjectContinuationTerminalReceipt, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send_product_continuation_terminal(ProductTerminalMessage::Unpolled {
            ticket,
            candidate: Box::new(candidate),
            reply,
        })?;
        receive(rx)
    }
}
