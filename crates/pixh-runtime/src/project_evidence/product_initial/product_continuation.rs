//! Separate C5 disclosure owner, not an automatic follow-up. Actor retains
//! exact durable result/disclosure and issues one consumed arm. A second
//! independent positive ACK and fresh protected root/scope/provider check
//! gates the only private continuation effect. No third request or default
//! native command; actor settlement independently verifies actual receipt.
use super::*;
use pixh_project::{AccessRequest, CurrentWorkspace, ProjectGrant};
use pixh_provider::registry::project_evidence::product_wire::{
    ProductContinuationCandidate, ProductContinuationFailureReceipt, ProductContinuationReceipt,
};
use pixh_store::{
    ConsumedProjectDisclosureProductArm, ProjectContinuationTerminalReceipt,
    ProjectDisclosureProductTicket,
};

pub(super) struct AwaitingProductDisclosure {
    ticket: ProjectDisclosureProductTicket,
    candidate: ProductContinuationCandidate,
    acknowledged: oneshot::Receiver<()>,
    deadline: Instant,
}
pub(super) struct AcknowledgedProductDisclosure {
    ticket: ProjectDisclosureProductTicket,
    candidate: ProductContinuationCandidate,
}
pub(super) struct RefusedProductDisclosure {
    ticket: ProjectDisclosureProductTicket,
    candidate: ProductContinuationCandidate,
}
pub(super) struct ReadyProductDisclosure<'a> {
    ticket: ProjectDisclosureProductTicket,
    candidate: ProductContinuationCandidate,
    current: CurrentDisclosure<'a>,
}

impl AwaitingProductDisclosure {
    pub(super) fn new(consumed: ConsumedProjectDisclosureProductArm) -> (Self, ProductDispatchAck) {
        let (ticket, candidate) = consumed.into_dispatch();
        let (ack, acknowledged, deadline) =
            issue_ack(ticket.key(), ticket.fence(), ticket.revision());
        (
            Self {
                ticket,
                candidate,
                acknowledged,
                deadline,
            },
            ack,
        )
    }

    pub(super) async fn wait(
        self,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<AcknowledgedProductDisclosure, (Box<RefusedProductDisclosure>, AckFailure)> {
        let Self {
            ticket,
            candidate,
            acknowledged,
            deadline,
        } = self;
        match wait_for_ack(acknowledged, stop, deadline).await {
            Ok(()) => Ok(AcknowledgedProductDisclosure { ticket, candidate }),
            Err(reason) => Err((
                Box::new(RefusedProductDisclosure { ticket, candidate }),
                reason,
            )),
        }
    }
}

pub(super) struct CurrentDisclosure<'a> {
    pub(super) actor: &'a CatalogActor,
    pub(super) registry: &'a ProviderRegistry,
    pub(super) authority: &'a ProjectProviderAuthority,
    pub(super) grant: &'a ProjectGrant,
    pub(super) selected: CurrentWorkspace,
    pub(super) access: AccessRequest,
}
impl CurrentDisclosure<'_> {
    fn verify(
        &self,
        ticket: &ProjectDisclosureProductTicket,
        candidate: &ProductContinuationCandidate,
        stop: &watch::Receiver<bool>,
    ) -> Result<(ApprovedProviderMetadata, ProfileVersion, ModelId), RuntimeError> {
        if stopping(stop) {
            return Err(RuntimeError::Inactive);
        }
        self.actor.check_project_disclosure_product_dispatch(
            self.grant,
            self.selected,
            self.access,
            ticket,
        )?;
        let (metadata, profile, model) =
            current_product_provider(self.actor, self.registry, self.authority)?;
        let required = provider_requirement(&metadata, profile, &model, self.authority.transport)?;
        candidate
            .verify_current(self.registry, &self.authority.provider, &required)
            .map_err(|_| RuntimeError::BindingMismatch)?;
        // The actor rechecks the actual held root and exact durable result,
        // consumed live disclosure slot, provider row and TTL. Caller must
        // keep the native owner serialization across the effect.
        self.actor.check_project_disclosure_product_dispatch(
            self.grant,
            self.selected,
            self.access,
            ticket,
        )?;
        if stopping(stop) {
            return Err(RuntimeError::Inactive);
        }
        Ok((metadata, profile, model))
    }
}

impl AcknowledgedProductDisclosure {
    pub(super) fn verify_current<'a>(
        self,
        current: CurrentDisclosure<'a>,
        stop: &watch::Receiver<bool>,
    ) -> Result<ReadyProductDisclosure<'a>, (Box<RefusedProductDisclosure>, RuntimeError)> {
        match current.verify(&self.ticket, &self.candidate, stop) {
            Ok(_) => Ok(ReadyProductDisclosure {
                ticket: self.ticket,
                candidate: self.candidate,
                current,
            }),
            Err(error) => Err((
                Box::new(RefusedProductDisclosure {
                    ticket: self.ticket,
                    candidate: self.candidate,
                }),
                error,
            )),
        }
    }
}

pub(super) struct ProductContinuationTransportResult {
    pub(super) ticket: ProjectDisclosureProductTicket,
    pub(super) evidence: Result<ProductContinuationReceipt, ProductContinuationFailureReceipt>,
}

impl RefusedProductDisclosure {
    /// This owner still holds the exact move-only candidate. Its future
    /// was never polled, so close only the local continuation slot, never
    /// assert the earlier provider request was not attempted.
    pub(super) fn settle_unpolled(
        self,
        actor: &CatalogActor,
    ) -> Result<ProjectContinuationTerminalReceipt, RuntimeError> {
        Ok(actor.close_unpolled_project_continuation_product(self.ticket, self.candidate)?)
    }
}
impl ProductContinuationTransportResult {
    /// Called only once the actual second-leg future returned. Consume
    /// the unique actor ticket and actual provider-bound outcome.
    pub(super) fn settle(
        self,
        actor: &CatalogActor,
        grant: Option<(&ProjectGrant, CurrentWorkspace, AccessRequest)>,
    ) -> Result<ProjectContinuationTerminalReceipt, RuntimeError> {
        match self.evidence {
            Ok(receipt) => {
                Ok(actor.finish_project_continuation_product(grant, self.ticket, receipt)?)
            }
            Err(failure) => Ok(actor.fail_project_continuation_product(self.ticket, failure)?),
        }
    }
}

impl ReadyProductDisclosure<'_> {
    pub(super) async fn execute(
        self,
        transport: &Transport,
        cancellation: &Cancellation,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<ProductContinuationTransportResult, (Box<RefusedProductDisclosure>, RuntimeError)>
    {
        let Self {
            ticket,
            candidate,
            current,
        } = self;
        let checked = (|| {
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Inactive);
            }
            let result = current.verify(&ticket, &candidate, stop)?;
            if stopping(stop) || cancellation.is_cancelled() {
                return Err(RuntimeError::Inactive);
            }
            Ok(result)
        })();
        let (metadata, profile, model) = match checked {
            Ok(value) => value,
            Err(error) => {
                return Err((
                    Box::new(RefusedProductDisclosure { ticket, candidate }),
                    error,
                ));
            }
        };
        let required =
            match provider_requirement(&metadata, profile, &model, current.authority.transport) {
                Ok(required) => required,
                Err(error) => {
                    return Err((
                        Box::new(RefusedProductDisclosure { ticket, candidate }),
                        error,
                    ));
                }
            };
        let execution = current.registry.execute_product_continuation_substrate(
            &current.authority.provider,
            &required,
            candidate,
            transport,
            cancellation,
        );
        tokio::pin!(execution);
        // Stop wins before first poll, cancels the exact same in-flight
        // future afterwards, and waits its true terminal outcome. Never
        // retries, spawns a third request or fabricates closure from error.
        let evidence = tokio::select! {
            biased;
            _=stop.changed()=>{cancellation.cancel();execution.await},
            result=&mut execution=>result,
        };
        Ok(ProductContinuationTransportResult { ticket, evidence })
    }
}
