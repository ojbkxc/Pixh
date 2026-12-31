//! PIXH's original pure workspace execution contract.
//! No file, network, provider, process, model or UI authority lives here.
//! A host must authenticate facts and atomically persist a transition BEFORE
//! acting on its intent. Historical replay never returns an intent.
use std::collections::BTreeMap;
use std::num::NonZeroU64;

const MAX_PARALLEL: usize = 64;
const MAX_RETAINED_RUNS: usize = 4096;
const MAX_REVISION: u64 = 9_007_199_254_740_991; // exact JSON integer
macro_rules! id_type {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(NonZeroU64);
        impl $name {
            pub fn new(value: u64) -> Option<Self> {
                NonZeroU64::new(value).map(Self)
            }
            pub fn get(self) -> u64 {
                self.0.get()
            }
        }
    };
}
id_type!(WorkspaceId);
id_type!(WorkspaceEpoch);
id_type!(RunId);
id_type!(ResultId);
id_type!(ReviewId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunKey {
    pub workspace: WorkspaceId,
    pub epoch: WorkspaceEpoch,
    pub run: RunId,
}

/// The fence is allocated by the aggregate at its first dispatch transition.
/// It is not a PID, session string or user authorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DispatchFence(NonZeroU64);
impl DispatchFence {
    /// Reconstructs a previously committed fence from durable host storage or
    /// host runtime confirmation; never mint from untrusted renderer input.
    pub fn from_persisted(value: u64) -> Option<Self> {
        NonZeroU64::new(value).map(Self)
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunPhase {
    Queued,
    DispatchUncertain,
    Running,
    Stopping,
    Closed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosedBy {
    CancelledBeforeDispatch,
    ConfirmedNoEffect,
    ConfirmedExit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Unreviewed,
    Accepted(ReviewId),
    Rejected(ReviewId),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunView {
    pub key: RunKey,
    pub phase: RunPhase,
    pub fence: Option<DispatchFence>,
    pub cancel_requested: bool,
    pub closed_by: Option<ClosedBy>,
    pub result_id: Option<ResultId>,
    pub review: Review,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Queue(RunKey),
    ArmDispatch(RunKey),
    ConfirmStarted {
        key: RunKey,
        fence: DispatchFence,
    },
    /// Authenticated host proof that the fenced dispatch caused no external
    /// effect. Loss of acknowledgement or timeout is not this evidence.
    ConfirmNoEffect {
        key: RunKey,
        fence: DispatchFence,
    },
    RequestCancel(RunKey),
    /// Authenticated host proof of quiescence of this exact fenced run.
    ConfirmExit {
        key: RunKey,
        fence: DispatchFence,
    },
    RecordResult {
        key: RunKey,
        fence: DispatchFence,
        result: ResultId,
    },
    ReviewResult {
        key: RunKey,
        result: ResultId,
        reviewer: ReviewId,
        accept: bool,
    },
}
impl Command {
    pub fn key(self) -> RunKey {
        match self {
            Self::Queue(key) | Self::ArmDispatch(key) | Self::RequestCancel(key) => key,
            Self::ConfirmStarted { key, .. }
            | Self::ConfirmNoEffect { key, .. }
            | Self::ConfirmExit { key, .. }
            | Self::RecordResult { key, .. }
            | Self::ReviewResult { key, .. } => key,
        }
    }
}

/// These are data describing a proposed effect; never executable handles.
/// The transactional host can dispatch one only after durable commit, while
/// the current workspace identity and admitted live fence still match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Launch { key: RunKey, fence: DispatchFence },
    Stop { key: RunKey, fence: DispatchFence },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidCapacity,
    RevisionConflict,
    RevisionExhausted,
    ScopeMismatch,
    RunIdAlreadyUsed,
    UnknownRun,
    AtCapacity,
    RetentionBound,
    WrongFence,
    InvalidPhase,
    ResultConflict,
    ReviewConflict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    id: WorkspaceId,
    epoch: WorkspaceEpoch,
    capacity: usize,
    revision: u64,
    runs: BTreeMap<RunId, RunView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposedTransition {
    next: Workspace,
    changed: bool,
    intent: Option<Intent>,
}
impl ProposedTransition {
    pub fn next(&self) -> &Workspace {
        &self.next
    }
    pub fn changed(&self) -> bool {
        self.changed
    }
    /// A pure proposal, NOT an acknowledgement of durability or launch.
    pub fn intent(&self) -> Option<Intent> {
        self.intent
    }
    pub fn into_next(self) -> Workspace {
        self.next
    }
}

impl Workspace {
    pub fn new(id: WorkspaceId, epoch: WorkspaceEpoch, capacity: usize) -> Result<Self, Error> {
        if !(1..=MAX_PARALLEL).contains(&capacity) {
            return Err(Error::InvalidCapacity);
        }
        Ok(Self {
            id,
            epoch,
            capacity,
            revision: 0,
            runs: BTreeMap::new(),
        })
    }
    pub fn id(&self) -> WorkspaceId {
        self.id
    }
    pub fn epoch(&self) -> WorkspaceEpoch {
        self.epoch
    }
    pub fn key(&self, run: RunId) -> RunKey {
        RunKey {
            workspace: self.id,
            epoch: self.epoch,
            run,
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn capacity(&self) -> usize {
        self.capacity
    }
    pub fn occupied(&self) -> usize {
        self.runs
            .values()
            .filter(|r| r.phase != RunPhase::Closed)
            .count()
    }
    pub fn list(&self) -> impl Iterator<Item = &RunView> {
        self.runs.values()
    }
    pub fn get(&self, key: RunKey) -> Result<&RunView, Error> {
        self.check_scope(key)?;
        self.runs.get(&key.run).ok_or(Error::UnknownRun)
    }
    fn check_scope(&self, key: RunKey) -> Result<(), Error> {
        if key.workspace != self.id || key.epoch != self.epoch {
            return Err(Error::ScopeMismatch);
        }
        Ok(())
    }
    fn next_revision(&self) -> Result<u64, Error> {
        self.revision
            .checked_add(1)
            .filter(|r| *r <= MAX_REVISION)
            .ok_or(Error::RevisionExhausted)
    }

    /// Computes a new state, leaving self unchanged on every code path.
    /// Actor must persist expected_revision + command + next revision before
    /// emitting any returned Intent. A failed or ambiguous commit emits none.
    pub fn propose(
        &self,
        expected_revision: u64,
        command: Command,
    ) -> Result<ProposedTransition, Error> {
        if expected_revision != self.revision {
            return Err(Error::RevisionConflict);
        }
        let key = command.key();
        self.check_scope(key)?;
        let mut next = self.clone();
        let mut intent = None;
        if let Command::Queue(_) = command {
            if next.runs.contains_key(&key.run) {
                return Err(Error::RunIdAlreadyUsed);
            }
            if next.occupied() >= next.capacity {
                return Err(Error::AtCapacity);
            }
            if next.runs.len() >= MAX_RETAINED_RUNS {
                return Err(Error::RetentionBound);
            }
            next.runs.insert(
                key.run,
                RunView {
                    key,
                    phase: RunPhase::Queued,
                    fence: None,
                    cancel_requested: false,
                    closed_by: None,
                    result_id: None,
                    review: Review::Unreviewed,
                },
            );
        } else {
            let current = next.runs.get_mut(&key.run).ok_or(Error::UnknownRun)?;
            // Fence equality is checked even on idempotent acknowledgements.
            let check = |actual: Option<DispatchFence>, supplied| {
                if actual == Some(supplied) {
                    Ok(())
                } else {
                    Err(Error::WrongFence)
                }
            };
            match command {
                Command::Queue(_) => unreachable!(),
                Command::ArmDispatch(_) => match current.phase {
                    RunPhase::Queued if !current.cancel_requested => {
                        let fence = DispatchFence(
                            NonZeroU64::new(self.next_revision()?)
                                .ok_or(Error::RevisionExhausted)?,
                        );
                        current.fence = Some(fence);
                        current.phase = RunPhase::DispatchUncertain;
                        intent = Some(Intent::Launch { key, fence });
                    }
                    RunPhase::DispatchUncertain => {} // never re-issue Launch
                    _ => return Err(Error::InvalidPhase),
                },
                Command::ConfirmStarted { fence, .. } => {
                    check(current.fence, fence)?;
                    match current.phase {
                        RunPhase::DispatchUncertain if current.cancel_requested => {
                            current.phase = RunPhase::Stopping;
                            intent = Some(Intent::Stop { key, fence });
                        }
                        RunPhase::DispatchUncertain => current.phase = RunPhase::Running,
                        RunPhase::Running | RunPhase::Stopping => {}
                        _ => return Err(Error::InvalidPhase),
                    }
                }
                Command::ConfirmNoEffect { fence, .. } => {
                    check(current.fence, fence)?;
                    match current.phase {
                        RunPhase::DispatchUncertain => {
                            current.phase = RunPhase::Closed;
                            current.closed_by = Some(ClosedBy::ConfirmedNoEffect);
                        }
                        RunPhase::Closed
                            if current.closed_by == Some(ClosedBy::ConfirmedNoEffect) => {}
                        _ => return Err(Error::InvalidPhase),
                    }
                }
                Command::RequestCancel(_) => match current.phase {
                    RunPhase::Queued => {
                        current.cancel_requested = true;
                        current.phase = RunPhase::Closed;
                        current.closed_by = Some(ClosedBy::CancelledBeforeDispatch);
                    }
                    RunPhase::DispatchUncertain => current.cancel_requested = true,
                    RunPhase::Running => {
                        let fence = current.fence.ok_or(Error::WrongFence)?;
                        current.cancel_requested = true;
                        current.phase = RunPhase::Stopping;
                        intent = Some(Intent::Stop { key, fence });
                    }
                    RunPhase::Stopping | RunPhase::Closed => {}
                },
                Command::ConfirmExit { fence, .. } => {
                    check(current.fence, fence)?;
                    match current.phase {
                        RunPhase::DispatchUncertain | RunPhase::Running | RunPhase::Stopping => {
                            current.phase = RunPhase::Closed;
                            current.closed_by = Some(ClosedBy::ConfirmedExit);
                        }
                        RunPhase::Closed if current.closed_by == Some(ClosedBy::ConfirmedExit) => {}
                        _ => return Err(Error::InvalidPhase),
                    }
                }
                Command::RecordResult { fence, result, .. } => {
                    check(current.fence, fence)?;
                    if !(matches!(current.phase, RunPhase::Running | RunPhase::Stopping)
                        || (current.phase == RunPhase::Closed
                            && current.closed_by == Some(ClosedBy::ConfirmedExit)))
                    {
                        return Err(Error::InvalidPhase);
                    }
                    match current.result_id {
                        None => current.result_id = Some(result),
                        Some(existing) if existing == result => {}
                        _ => return Err(Error::ResultConflict),
                    }
                }
                Command::ReviewResult {
                    result,
                    reviewer,
                    accept,
                    ..
                } => {
                    if current.phase != RunPhase::Closed || current.result_id != Some(result) {
                        return Err(Error::InvalidPhase);
                    }
                    let proposed = if accept {
                        Review::Accepted(reviewer)
                    } else {
                        Review::Rejected(reviewer)
                    };
                    match current.review {
                        Review::Unreviewed => current.review = proposed,
                        existing if existing == proposed => {}
                        _ => return Err(Error::ReviewConflict),
                    }
                }
            }
        }
        let changed = next.runs != self.runs;
        if changed {
            next.revision = self.next_revision()?;
        } else {
            debug_assert!(intent.is_none());
        }
        Ok(ProposedTransition {
            next,
            changed,
            intent,
        })
    }

    /// Replay a previously committed command by exact prior revision. No
    /// launch/stop intent is returned from historical reconstruction.
    pub fn replay(&self, expected_revision: u64, committed: Command) -> Result<Self, Error> {
        let proposal = self.propose(expected_revision, committed)?;
        if !proposal.changed() {
            // Journal stores only state-changing events; exact no-op retries
            // belong in a separate receipt/idempotency table.
            return Err(Error::InvalidPhase);
        }
        Ok(proposal.into_next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn desk(cap: usize) -> Workspace {
        Workspace::new(
            WorkspaceId::new(10).unwrap(),
            WorkspaceEpoch::new(1).unwrap(),
            cap,
        )
        .unwrap()
    }
    fn k(w: &Workspace, n: u64) -> RunKey {
        w.key(RunId::new(n).unwrap())
    }
    fn apply(w: &mut Workspace, command: Command) -> Option<Intent> {
        let p = w.propose(w.revision(), command).unwrap();
        let intent = p.intent();
        *w = p.into_next();
        intent
    }
    fn arm(w: &mut Workspace, key: RunKey) -> DispatchFence {
        apply(w, Command::Queue(key));
        let Some(Intent::Launch { key: actual, fence }) = apply(w, Command::ArmDispatch(key))
        else {
            panic!("missing dispatch intent");
        };
        assert_eq!(actual, key);
        fence
    }

    #[test]
    fn durable_proposal_does_not_mutate_source_and_replay_never_issues_effect() {
        let w = desk(1);
        let key = k(&w, 1);
        let q = w.propose(0, Command::Queue(key)).unwrap();
        assert_eq!(w.revision(), 0);
        assert_eq!(q.next().revision(), 1);
        assert_eq!(q.intent(), None);
        let queued = q.into_next();
        let p = queued.propose(1, Command::ArmDispatch(key)).unwrap();
        assert!(matches!(p.intent(), Some(Intent::Launch { .. })));
        assert_eq!(queued.get(key).unwrap().phase, RunPhase::Queued);
        assert_eq!(
            queued.replay(1, Command::ArmDispatch(key)).unwrap(),
            *p.next()
        );
        assert_eq!(
            p.next().propose(1, Command::ArmDispatch(key)),
            Err(Error::RevisionConflict)
        );
        let retry = p.next().propose(2, Command::ArmDispatch(key)).unwrap();
        assert!(!retry.changed());
        assert_eq!(retry.intent(), None);
    }

    #[test]
    fn queued_cancel_closes_without_launch_and_id_cannot_be_reused() {
        let mut w = desk(1);
        let key = k(&w, 1);
        assert_eq!(apply(&mut w, Command::Queue(key)), None);
        assert_eq!(apply(&mut w, Command::RequestCancel(key)), None);
        assert_eq!(w.occupied(), 0);
        assert_eq!(
            w.get(key).unwrap().closed_by,
            Some(ClosedBy::CancelledBeforeDispatch)
        );
        assert_eq!(
            w.propose(w.revision(), Command::ArmDispatch(key)),
            Err(Error::InvalidPhase)
        );
        assert_eq!(
            w.propose(w.revision(), Command::Queue(key)),
            Err(Error::RunIdAlreadyUsed)
        );
    }

    #[test]
    fn cancellation_between_intent_and_start_retains_slot_and_stops_exact_live_fence_once() {
        let mut w = desk(1);
        let key = k(&w, 1);
        let fence = arm(&mut w, key);
        assert_eq!(apply(&mut w, Command::RequestCancel(key)), None);
        assert!(w.get(key).unwrap().cancel_requested);
        assert_eq!(w.get(key).unwrap().phase, RunPhase::DispatchUncertain);
        assert_eq!(
            w.propose(w.revision(), Command::Queue(k(&w, 2))),
            Err(Error::AtCapacity)
        );
        assert_eq!(
            apply(&mut w, Command::ConfirmStarted { key, fence }),
            Some(Intent::Stop { key, fence })
        );
        assert_eq!(apply(&mut w, Command::ConfirmStarted { key, fence }), None);
        assert_eq!(apply(&mut w, Command::RequestCancel(key)), None);
        assert_eq!(w.occupied(), 1);
        assert_eq!(apply(&mut w, Command::ConfirmExit { key, fence }), None);
        assert_eq!(w.occupied(), 0);
        assert_eq!(w.get(key).unwrap().closed_by, Some(ClosedBy::ConfirmedExit));
    }

    #[test]
    fn ambiguous_dispatch_cannot_be_retried_or_freed_without_fenced_proof() {
        let mut w = desk(1);
        let key = k(&w, 1);
        let fence = arm(&mut w, key);
        assert_eq!(apply(&mut w, Command::ArmDispatch(key)), None);
        let wrong = DispatchFence(NonZeroU64::new(fence.get() + 1).unwrap());
        assert_eq!(
            w.propose(w.revision(), Command::ConfirmNoEffect { key, fence: wrong }),
            Err(Error::WrongFence)
        );
        assert_eq!(w.occupied(), 1);
        apply(&mut w, Command::ConfirmNoEffect { key, fence });
        assert_eq!(w.occupied(), 0);
        assert_eq!(
            w.propose(w.revision(), Command::ConfirmStarted { key, fence }),
            Err(Error::InvalidPhase)
        );
        assert_eq!(apply(&mut w, Command::ConfirmNoEffect { key, fence }), None);
    }

    #[test]
    fn result_does_not_free_slot_or_imply_review_even_after_cancel() {
        let mut w = desk(1);
        let key = k(&w, 1);
        let fence = arm(&mut w, key);
        apply(&mut w, Command::ConfirmStarted { key, fence });
        let result = ResultId::new(1).unwrap();
        let reviewer = ReviewId::new(8).unwrap();
        apply(&mut w, Command::RecordResult { key, fence, result });
        assert_eq!(w.get(key).unwrap().review, Review::Unreviewed);
        assert_eq!(w.occupied(), 1);
        let review = Command::ReviewResult {
            key,
            result,
            reviewer,
            accept: true,
        };
        assert_eq!(w.propose(w.revision(), review), Err(Error::InvalidPhase));
        assert_eq!(
            apply(&mut w, Command::RequestCancel(key)),
            Some(Intent::Stop { key, fence })
        );
        apply(&mut w, Command::ConfirmExit { key, fence });
        assert_eq!(w.get(key).unwrap().review, Review::Unreviewed);
        apply(&mut w, review);
        assert_eq!(w.get(key).unwrap().review, Review::Accepted(reviewer));
        let rev = w.revision();
        apply(&mut w, review);
        assert_eq!(w.revision(), rev);
        assert_eq!(
            w.propose(
                rev,
                Command::ReviewResult {
                    key,
                    result,
                    reviewer,
                    accept: false
                }
            ),
            Err(Error::ReviewConflict)
        );
    }

    #[test]
    fn epoch_workspace_and_fence_mismatch_never_mutate_scope() {
        let mut w = desk(2);
        let a = k(&w, 1);
        let b = k(&w, 2);
        let fa = arm(&mut w, a);
        let fb = arm(&mut w, b);
        let foreign = RunKey {
            epoch: WorkspaceEpoch::new(2).unwrap(),
            ..a
        };
        let before = w.clone();
        assert_eq!(
            w.propose(w.revision(), Command::RequestCancel(foreign)),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(
            w.propose(w.revision(), Command::ConfirmStarted { key: a, fence: fb }),
            Err(Error::WrongFence)
        );
        assert_eq!(w, before);
        apply(&mut w, Command::ConfirmExit { key: a, fence: fa });
        assert_eq!(w.occupied(), 1);
        assert_eq!(w.get(b).unwrap().phase, RunPhase::DispatchUncertain);
    }

    #[test]
    fn late_result_after_real_exit_is_unreviewed_and_conflicting_result_refuses() {
        let mut w = desk(1);
        let key = k(&w, 1);
        let fence = arm(&mut w, key);
        apply(&mut w, Command::RequestCancel(key));
        apply(&mut w, Command::ConfirmExit { key, fence });
        let result = ResultId::new(9).unwrap();
        apply(&mut w, Command::RecordResult { key, fence, result });
        assert_eq!(w.get(key).unwrap().review, Review::Unreviewed);
        assert_eq!(
            w.propose(
                w.revision(),
                Command::RecordResult {
                    key,
                    fence,
                    result: ResultId::new(10).unwrap()
                }
            ),
            Err(Error::ResultConflict)
        );
    }

    #[test]
    fn rejects_zero_ids_invalid_capacity_and_revision_overflow() {
        assert!(RunId::new(0).is_none());
        assert_eq!(
            Workspace::new(
                WorkspaceId::new(1).unwrap(),
                WorkspaceEpoch::new(1).unwrap(),
                0
            ),
            Err(Error::InvalidCapacity)
        );
        assert_eq!(
            Workspace::new(
                WorkspaceId::new(1).unwrap(),
                WorkspaceEpoch::new(1).unwrap(),
                65
            ),
            Err(Error::InvalidCapacity)
        );
        let mut w = desk(1);
        w.revision = MAX_REVISION;
        assert_eq!(
            w.propose(MAX_REVISION, Command::Queue(k(&w, 1))),
            Err(Error::RevisionExhausted)
        );
        assert_eq!(w.list().count(), 0);
    }
}
