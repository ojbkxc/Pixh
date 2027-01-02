//! Historical result review on the sole actual C5 actor. This is a fresh
//! local native decision about a verified terminal result, not permission
//! to recover the old grant, registry, provider request, or tool operation.
use super::*;
use pixh_core::{DispatchFence, Review, RunPhase};
use pixh_team::{Scope, TaskId};
use pixh_tool_broker::project_protocol::{BodyRef, Header, Terminal};

pub struct ProjectResultReviewView {
    pub scope: Scope,
    pub task: TaskId,
    pub key: RunKey,
    pub fence: DispatchFence,
    pub revision: u64,
    pub result_id: ResultId,
    pub body: BodyRef,
    pub text: String,
}
pub struct ProjectResultReviewPreview {
    actor: Arc<()>,
    record: project_steps::ReviewRecord,
    view: ProjectResultReviewView,
}
pub struct ProjectResultReviewDecision {
    preview: ProjectResultReviewPreview,
    accept: bool,
}
impl ProjectResultReviewPreview {
    pub fn view(&self) -> &ProjectResultReviewView {
        &self.view
    }

    /// Trusted native owner after actual affirmative OS review of this
    /// exact completed result. No renderer-supplied approval boolean.
    pub fn accept_by_native(self) -> ProjectResultReviewDecision {
        ProjectResultReviewDecision {
            preview: self,
            accept: true,
        }
    }
    pub fn reject_by_native(self) -> ProjectResultReviewDecision {
        ProjectResultReviewDecision {
            preview: self,
            accept: false,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectResultReviewReceipt {
    pub key: RunKey,
    pub result_id: ResultId,
    pub revision: u64,
    pub review: Review,
}

impl HostService {
    pub(super) fn preview_project_result_review(
        &self,
        auth: &HostAuthority,
        scope: Scope,
        task: TaskId,
        key: RunKey,
        result: ResultId,
        expected: u64,
    ) -> Result<ProjectResultReviewPreview, StoreError> {
        self.verify_authority(auth)?;
        self.store.available()?;
        if !self.store.compatible_v7_project_initial()
            || !self.store.state.project_initial_run_idle()
            || self.live_project_initial_product.is_some()
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if key.workspace != scope.workspace || key.epoch != scope.epoch {
            return Err(StoreError::InvalidInput);
        }
        let state = &self.store.state;
        let text = self.read_project_product_final_text(auth, key, expected)?;
        if text.result_id != result {
            return Err(StoreError::RevisionConflict);
        }
        let desk = state
            .desks
            .get(&scope.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        let binding = desk.team_runs.get(task).ok_or(StoreError::InvalidInput)?;
        let project = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::InvalidInput)?;
        let run = desk.workspace.get(key)?;
        let fence = run.fence.ok_or(StoreError::CorruptState)?;
        let turn = project_steps::historical_turn(binding, fence, project.mode);
        let Some(Terminal::Completed(body)) = project.ledger.terminal() else {
            return Err(StoreError::CapabilitiesDisabled);
        };
        let disclosure = project
            .ledger
            .disclosure()
            .ok_or(StoreError::CorruptState)?;
        if binding.key != key
            || binding.task.scope != scope
            || run.phase != RunPhase::Closed
            || run.review != Review::Unreviewed
            || run.cancel_requested
            || project.ledger.turn() != Some(turn)
            || disclosure.header.turn != turn
            || BodyRef::from_bytes(text.text.as_bytes()).map_err(|_| StoreError::CorruptState)?
                != body
        {
            return Err(StoreError::RequestConflict);
        }
        Ok(ProjectResultReviewPreview {
            actor: self.identity.clone(),
            record: project_steps::ReviewRecord {
                header: Header {
                    expected_revision: expected,
                    turn,
                },
                result,
                final_body: body,
                disclosure_sha256: disclosure.disclosure_sha256(),
                // This is presentation only; the consumed actual native
                // decision supplies the final reject/accept value.
                accept: false,
            },
            view: ProjectResultReviewView {
                scope,
                task,
                key,
                fence,
                revision: expected,
                result_id: result,
                body,
                text: text.text,
            },
        })
    }

    pub(super) fn commit_project_result_review(
        &mut self,
        auth: &HostAuthority,
        decision: ProjectResultReviewDecision,
    ) -> Result<ProjectResultReviewReceipt, StoreError> {
        let preview = decision.preview;
        if !Arc::ptr_eq(&preview.actor, &self.identity) {
            return Err(StoreError::Unauthorized);
        }
        let view = preview.view;
        let current = self.preview_project_result_review(
            auth,
            view.scope,
            view.task,
            view.key,
            view.result_id,
            view.revision,
        )?;
        if current.record != preview.record || current.view.text != view.text {
            return Err(StoreError::RevisionConflict);
        }
        let mut record = current.record;
        record.accept = decision.accept;
        let receipt = self.store.execute(
            None,
            view.revision,
            |_| Ok(Record::ProjectStep(project_steps::Write::Review(record))),
            true,
        )?;
        let verified = (|| {
            if receipt.disposition != Disposition::Committed
                || receipt.intent.is_some()
                || view.revision.checked_add(1) != Some(receipt.revision)
            {
                return Err(StoreError::CorruptState);
            }
            let review_id =
                ReviewId::new(receipt.request_id.get()).ok_or(StoreError::CorruptState)?;
            let review = if decision.accept {
                Review::Accepted(review_id)
            } else {
                Review::Rejected(review_id)
            };
            let desk = self
                .store
                .state
                .desks
                .get(&view.scope.workspace)
                .ok_or(StoreError::CorruptState)?;
            let run = desk.workspace.get(view.key)?;
            if run.review != review
                || run.result_id != Some(view.result_id)
                || run.fence != Some(view.fence)
            {
                return Err(StoreError::CorruptState);
            }
            let final_text =
                self.read_project_product_final_text(auth, view.key, receipt.revision)?;
            if final_text.result_id != view.result_id || final_text.text != view.text {
                return Err(StoreError::CorruptState);
            }
            let (state, head) = reconstruct(&self.store.conn)?;
            if state != self.store.state || head != self.store.head {
                return Err(StoreError::CorruptState);
            }
            Ok(ProjectResultReviewReceipt {
                key: view.key,
                result_id: view.result_id,
                revision: receipt.revision,
                review,
            })
        })();
        verified.map_err(|_| {
            self.store.poisoned = true;
            StoreError::OutcomeUnknown
        })
    }
}
impl CatalogActor {
    pub fn preview_project_result_review(
        &self,
        scope: Scope,
        task: TaskId,
        key: RunKey,
        result: ResultId,
        expected: u64,
    ) -> Result<ProjectResultReviewPreview, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectResultReviewPreview(
            scope, task, key, result, expected, reply,
        ))?;
        receive(rx)
    }
    pub fn commit_project_result_review(
        &self,
        decision: ProjectResultReviewDecision,
    ) -> Result<ProjectResultReviewReceipt, StoreError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Message::ProjectResultReviewCommit(
            Box::new(decision),
            reply,
        ))?;
        receive(rx)
    }
}
