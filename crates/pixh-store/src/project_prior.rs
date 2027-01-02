//! Inactive v7 prior-lease recovery records. Replay checks preceding
//! historical state only; it cannot authenticate a startup cohort or grant.
//! Only a private test actor currently captures and reconciles a cohort.
use super::*;
use pixh_core::{ClosedBy, Review};
use pixh_tool_broker::project_protocol::{
    self as protocol, Close, CloseReason, Context, Header, Stage, Terminal,
};
use project_queue::ProjectState;
use project_steps::{HEADER_BYTES, decode_header, encode_header, historical_turn};

const ARMED: u8 = 30;
const QUEUED: u8 = 33;
const CANCEL: u8 = 34;
const REVOKE: u8 = 35;
const OBSERVED_STOP: u8 = 36;
const ARMED_BYTES: usize = HEADER_BYTES + 1 + 32;
const QUEUED_BYTES: usize = 1 + 6 * 8 + 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PriorStage {
    Queued,
    ArmedEmpty,
    Requested,
    Admitted,
    LocalReady,
    DisclosureArmed,
}
impl PriorStage {
    fn code(self) -> u8 {
        match self {
            Self::Queued => 0,
            Self::ArmedEmpty => 1,
            Self::Requested => 2,
            Self::Admitted => 3,
            Self::LocalReady => 4,
            Self::DisclosureArmed => 5,
        }
    }
    fn armed(code: u8) -> Result<Self, StoreError> {
        match code {
            1 => Ok(Self::ArmedEmpty),
            2 => Ok(Self::Requested),
            3 => Ok(Self::Admitted),
            4 => Ok(Self::LocalReady),
            5 => Ok(Self::DisclosureArmed),
            _ => Err(StoreError::CorruptState),
        }
    }
}

/// Internal capture. Raw call/task/result fields are never returned in
/// candidate DTOs. Exact equality includes the complete private ledger.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Captured {
    binding: team_dispatch::Binding,
    run: pixh_core::RunView,
    project: ProjectState,
    stage: PriorStage,
}

#[cfg(any(
    test,
    all(target_os = "linux", feature = "project-storage-project-recovery")
))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Candidate {
    pub(super) scope: pixh_team::Scope,
    pub(super) task: pixh_team::TaskId,
    pub(super) key: RunKey,
    pub(super) stage: PriorStage,
    #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
    pub(super) fence: Option<pixh_core::DispatchFence>,
    pub(super) cancel_requested: bool,
    pub(super) grant_revoked: bool,
    pub(super) revision: u64,
}

fn check_digest(raw: &[u8]) -> Result<[u8; 32], StoreError> {
    let value: [u8; 32] = raw.try_into().map_err(|_| StoreError::CorruptState)?;
    if value == [0; 32] {
        return Err(StoreError::CorruptState);
    }
    Ok(value)
}
fn safe_rev(n: u64) -> Result<u64, StoreError> {
    if n == 0 || n > MAX_REV {
        return Err(StoreError::CorruptState);
    }
    Ok(n)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct QueueClose {
    expected_revision: u64,
    workspace_revision: u64,
    key: RunKey,
    task: pixh_team::TaskId,
    checkpoint: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ArmedClose {
    header: Header,
    stage: PriorStage,
    checkpoint: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Write {
    Queue(QueueClose),
    Armed(ArmedClose),
    CancelQueue(QueueClose),
    CancelArmed(ArmedClose),
    RevokeQueue(QueueClose),
    RevokeArmed(ArmedClose),
    ObservedStop(ArmedClose),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Observation {
    Cancel,
    Revoke,
}

impl Write {
    fn observation(self) -> Option<Observation> {
        match self {
            Self::CancelQueue(_) | Self::CancelArmed(_) => Some(Observation::Cancel),
            Self::RevokeQueue(_) | Self::RevokeArmed(_) => Some(Observation::Revoke),
            _ => None,
        }
    }
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::CancelQueue(q) | Self::RevokeQueue(q) => {
                out.push(if matches!(self, Self::CancelQueue(_)) {
                    CANCEL
                } else {
                    REVOKE
                });
                Self::Queue(*q).encode(out);
            }
            Self::CancelArmed(a) | Self::RevokeArmed(a) | Self::ObservedStop(a) => {
                out.push(match self {
                    Self::CancelArmed(_) => CANCEL,
                    Self::RevokeArmed(_) => REVOKE,
                    _ => OBSERVED_STOP,
                });
                Self::Armed(*a).encode(out);
            }
            Self::Queue(q) => {
                out.push(QUEUED);
                for n in [
                    q.expected_revision,
                    q.workspace_revision,
                    q.key.workspace.get(),
                    q.key.epoch.get(),
                    q.key.run.get(),
                    q.task.get(),
                ] {
                    out.extend_from_slice(&n.to_le_bytes());
                }
                out.extend_from_slice(&q.checkpoint);
            }
            Self::Armed(a) => {
                encode_header(ARMED, a.header, out);
                out.push(a.stage.code());
                out.extend_from_slice(&a.checkpoint);
            }
        }
    }
    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        let record = match raw.first().copied() {
            // New control records explicitly nest the old canonical target
            // tag. Length alone cannot distinguish a truncated armed prefix.
            Some(tag @ (CANCEL | REVOKE | OBSERVED_STOP))
                if matches!(raw.get(1).copied(), Some(QUEUED | ARMED)) =>
            {
                match (tag, Self::decode(&raw[1..])?) {
                    (CANCEL, Self::Queue(q)) => Self::CancelQueue(q),
                    (REVOKE, Self::Queue(q)) => Self::RevokeQueue(q),
                    (CANCEL, Self::Armed(a)) => Self::CancelArmed(a),
                    (REVOKE, Self::Armed(a)) => Self::RevokeArmed(a),
                    (OBSERVED_STOP, Self::Armed(a)) => Self::ObservedStop(a),
                    _ => return Err(StoreError::CorruptState),
                }
            }
            Some(QUEUED) if raw.len() == QUEUED_BYTES => Self::Queue(QueueClose {
                expected_revision: safe_rev(u64_at(raw, 1)?)?,
                workspace_revision: safe_rev(u64_at(raw, 9)?)?,
                key: RunKey {
                    workspace: WorkspaceId::new(u64_at(raw, 17)?)
                        .ok_or(StoreError::CorruptState)?,
                    epoch: WorkspaceEpoch::new(u64_at(raw, 25)?).ok_or(StoreError::CorruptState)?,
                    run: RunId::new(u64_at(raw, 33)?).ok_or(StoreError::CorruptState)?,
                },
                task: pixh_team::TaskId::new(u64_at(raw, 41)?).ok_or(StoreError::CorruptState)?,
                checkpoint: check_digest(&raw[49..])?,
            }),
            Some(ARMED) if raw.len() == ARMED_BYTES => Self::Armed(ArmedClose {
                header: decode_header(raw)?,
                stage: PriorStage::armed(raw[HEADER_BYTES])?,
                checkpoint: check_digest(&raw[HEADER_BYTES + 1..])?,
            }),
            _ => return Err(StoreError::CorruptState),
        };
        let mut canonical = Vec::new();
        record.encode(&mut canonical);
        if canonical != raw {
            return Err(StoreError::CorruptState);
        }
        Ok(record)
    }
}

/// Re-read exact state, never obtain a fresh live grant or create a call.
pub(super) fn capture_current(
    state: &Catalog,
    key: RunKey,
) -> Result<Option<Captured>, StoreError> {
    let desk = state
        .desks
        .get(&key.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    let project = desk
        .project_runs
        .get(&key.run)
        .ok_or(StoreError::InvalidInput)?;
    let binding = desk
        .team_runs
        .bindings()
        .find(|b| b.key == key)
        .ok_or(StoreError::CorruptState)?;
    let read = desk
        .team_runs
        .read_execution(&desk.workspace, state.revision, binding.task.task)?
        .ok_or(StoreError::CorruptState)?;
    let run = read.run;
    if run.phase == RunPhase::Closed {
        return Ok(None);
    }
    if &read.binding != binding
        || binding.task.scope.workspace != key.workspace
        || binding.task.scope.epoch != key.epoch
        || run.key != key
        || run.result_id.is_some()
        || read.result.is_some()
        || read.termination.is_some()
        || run.review != Review::Unreviewed
        || run.cancel_requested
            != (project.cancel_revision.is_some() || project.revocation_revision.is_some())
        || [project.cancel_revision, project.revocation_revision]
            .into_iter()
            .flatten()
            .any(|r| r <= binding.authorized_revision || r > state.revision)
        || (project.cancel_revision.is_some()
            && project.cancel_revision == project.revocation_revision)
        || run.closed_by.is_some()
        || project.ledger.terminal().is_some()
        || project.local_result_request.is_some() != project.ledger.output().is_some()
    {
        return Err(StoreError::CorruptState);
    }
    project
        .mode
        .validate()
        .map_err(|_| StoreError::CorruptState)?;
    let stage = match run.phase {
        RunPhase::Queued => {
            if run.fence.is_some()
                || run.cancel_requested
                || project.armed_revision.is_some()
                || project.ledger.stage() != Stage::Empty
                || project.ledger.turn().is_some()
                || project.ledger.last_revision().is_some()
            {
                return Err(StoreError::CorruptState);
            }
            PriorStage::Queued
        }
        RunPhase::DispatchUncertain => {
            let fence = run.fence.ok_or(StoreError::CorruptState)?;
            let armed = project.armed_revision.ok_or(StoreError::CorruptState)?;
            if armed <= binding.authorized_revision
                || armed > state.revision
                || [project.cancel_revision, project.revocation_revision]
                    .into_iter()
                    .flatten()
                    .any(|r| {
                        r <= armed || project.ledger.last_revision().is_some_and(|last| r <= last)
                    })
            {
                return Err(StoreError::CorruptState);
            }
            let turn = historical_turn(binding, fence, project.mode);
            match project.ledger.stage() {
                Stage::Empty => {
                    if project.ledger.turn().is_some() || project.ledger.last_revision().is_some() {
                        return Err(StoreError::CorruptState);
                    }
                    PriorStage::ArmedEmpty
                }
                stage => {
                    if project.ledger.turn() != Some(turn)
                        || project
                            .ledger
                            .last_revision()
                            .is_none_or(|r| r < armed || r >= state.revision)
                    {
                        return Err(StoreError::CorruptState);
                    }
                    match stage {
                        Stage::Requested => PriorStage::Requested,
                        Stage::Admitted => PriorStage::Admitted,
                        Stage::LocalReady => PriorStage::LocalReady,
                        Stage::DisclosureArmed => PriorStage::DisclosureArmed,
                        _ => return Err(StoreError::CorruptState),
                    }
                }
            }
        }
        _ => return Err(StoreError::CorruptState),
    };
    Ok(Some(Captured {
        binding: binding.clone(),
        run,
        project: project.clone(),
        stage,
    }))
}

fn hash_optional(hasher: &mut Sha256, digest: Option<[u8; 32]>) {
    match digest {
        Some(d) => {
            hasher.update([1]);
            hasher.update(d);
        }
        None => hasher.update([0]),
    }
}
impl Captured {
    fn checkpoint(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"PIXH/project-prior-checkpoint/v1\0");
        let b = &self.binding;
        for n in [
            b.key.workspace.get(),
            b.key.epoch.get(),
            b.key.run.get(),
            b.task.task.get(),
            b.task.task_revision,
            b.task.assignment_revision,
            b.task.dependency_revision,
            b.task.member.get(),
            b.task.member_revision,
            b.authorized_revision,
            self.run.fence.map_or(0, |f| f.get()),
            self.project.armed_revision.unwrap_or(0),
            self.project.ledger.last_revision().unwrap_or(0),
            self.project.local_result_request.map_or(0, RequestId::get),
        ] {
            h.update(n.to_le_bytes());
        }
        h.update(b.selection.digest());
        h.update(b.request_sha256);
        let mut mode = Vec::new();
        self.project.mode.encode(&mut mode);
        h.update(mode);
        h.update([self.stage.code()]);
        hash_optional(&mut h, self.project.ledger.call().map(|c| c.wire_sha256));
        hash_optional(
            &mut h,
            self.project
                .ledger
                .admission()
                .map(|a| a.admission_sha256()),
        );
        if let Some(output) = self.project.ledger.output() {
            h.update([1]);
            h.update(output.bytes.to_le_bytes());
            h.update(output.sha256);
        } else {
            h.update([0]);
        }
        hash_optional(
            &mut h,
            self.project
                .ledger
                .disclosure()
                .map(|d| d.disclosure_sha256()),
        );
        // Preserve the original unlatched tag30/33 checkpoint bytes. New
        // histories commit exact separate observations and the core latch.
        if self.run.cancel_requested {
            h.update(b"PIXH/project-stop-observations/v1\0");
            h.update(self.project.cancel_revision.unwrap_or(0).to_le_bytes());
            h.update(self.project.revocation_revision.unwrap_or(0).to_le_bytes());
        }
        h.finalize().into()
    }
    fn header(&self, expected: u64) -> Result<Header, StoreError> {
        let fence = self.run.fence.ok_or(StoreError::InvalidInput)?;
        Ok(Header {
            expected_revision: expected,
            turn: historical_turn(&self.binding, fence, self.project.mode),
        })
    }
    fn closed_ledger(&self, expected: u64, observed: bool) -> Result<protocol::Ledger, StoreError> {
        if self.stage == PriorStage::Queued {
            return Ok(self.project.ledger.clone());
        }
        let header = self.header(expected)?;
        let ctx = Context {
            revision: expected,
            turn: header.turn,
            run: self.run,
            grant: Some(self.project.mode.grant),
        };
        if observed {
            self.project.ledger.close_after_observed_stop(ctx, header)
        } else if self.stage == PriorStage::ArmedEmpty {
            self.project
                .ledger
                .close_prior_before_requested(ctx, header)
        } else {
            self.project.ledger.propose(
                ctx,
                &protocol::Record::Close(Close {
                    header,
                    reason: CloseReason::PriorUnknown,
                }),
                None,
            )
        }
        .map_err(|_| StoreError::InvalidInput)
    }
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "project-storage-project-recovery")
    ))]
    pub(super) fn verify_closed(&self, state: &Catalog, expected: u64) -> Result<(), StoreError> {
        self.verify_closed_with(state, expected, false)
    }
    fn verify_closed_with(
        &self,
        state: &Catalog,
        expected: u64,
        observed: bool,
    ) -> Result<(), StoreError> {
        let key = self.binding.key;
        let desk = state
            .desks
            .get(&key.workspace)
            .ok_or(StoreError::CorruptState)?;
        let project = desk
            .project_runs
            .get(&key.run)
            .ok_or(StoreError::CorruptState)?;
        let read = desk
            .team_runs
            .read_execution(&desk.workspace, state.revision, self.binding.task.task)?
            .ok_or(StoreError::CorruptState)?;
        let queued = self.stage == PriorStage::Queued;
        if read.binding != self.binding
            || read.run.key != key
            || read.run.phase != RunPhase::Closed
            || read.result.is_some()
            || read.run.result_id.is_some()
            || read.run.review != Review::Unreviewed
            || read.run.fence != self.run.fence
            || project.mode != self.project.mode
            || project.armed_revision != self.project.armed_revision
            || project.local_result_request != self.project.local_result_request
            || project.cancel_revision != self.project.cancel_revision
            || project.revocation_revision != self.project.revocation_revision
            || project.ledger != self.closed_ledger(expected, observed)?
            || if queued {
                !read.run.cancel_requested
                    || read.termination.is_some()
                    || read.run.closed_by != Some(ClosedBy::CancelledBeforeDispatch)
            } else {
                read.run.cancel_requested != self.run.cancel_requested
                    || read.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
                    || read.run.closed_by != Some(ClosedBy::ConfirmedExit)
                    || project.ledger.terminal()
                        != Some(Terminal::Closed(if observed {
                            CloseReason::ObservedStopUnknown
                        } else {
                            CloseReason::PriorUnknown
                        }))
            }
        {
            return Err(StoreError::CorruptState);
        }
        Ok(())
    }
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "project-storage-project-recovery")
    ))]
    pub(super) fn candidate(&self, revision: u64) -> Candidate {
        Candidate {
            scope: self.binding.task.scope,
            task: self.binding.task.task,
            key: self.binding.key,
            stage: self.stage,
            #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
            fence: self.run.fence,
            cancel_requested: self.run.cancel_requested,
            grant_revoked: self.project.revocation_revision.is_some(),
            revision,
        }
    }
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    pub(super) fn observation_record(
        &self,
        state: &Catalog,
        kind: Observation,
    ) -> Result<Write, StoreError> {
        Ok(match (kind, self.record(state)?) {
            (Observation::Cancel, Write::Queue(q)) => Write::CancelQueue(q),
            (Observation::Cancel, Write::Armed(a)) => Write::CancelArmed(a),
            (Observation::Revoke, Write::Queue(q)) => Write::RevokeQueue(q),
            (Observation::Revoke, Write::Armed(a)) => Write::RevokeArmed(a),
            _ => return Err(StoreError::CorruptState),
        })
    }
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal")
    ))]
    pub(super) fn observed_stop_record(&self, state: &Catalog) -> Result<Write, StoreError> {
        match self.record(state)? {
            Write::Armed(a) if self.run.cancel_requested => Ok(Write::ObservedStop(a)),
            _ => Err(StoreError::InvalidInput),
        }
    }
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
        all(target_os = "linux", feature = "project-storage-project-recovery")
    ))]
    pub(super) fn record(&self, state: &Catalog) -> Result<Write, StoreError> {
        let expected = state.revision;
        if state.selected != Some(self.binding.key.workspace)
            || capture_current(state, self.binding.key)?.as_ref() != Some(self)
        {
            return Err(StoreError::InvalidInput);
        }
        let checkpoint = self.checkpoint();
        if self.stage == PriorStage::Queued {
            Ok(Write::Queue(QueueClose {
                expected_revision: expected,
                workspace_revision: state.desks[&self.binding.key.workspace]
                    .workspace
                    .revision(),
                key: self.binding.key,
                task: self.binding.task.task,
                checkpoint,
            }))
        } else {
            Ok(Write::Armed(ArmedClose {
                header: self.header(expected)?,
                stage: self.stage,
                checkpoint,
            }))
        }
    }
}

#[cfg(any(
    test,
    all(target_os = "linux", feature = "project-storage-project-recovery")
))]
pub(super) fn capture_startup(state: &Catalog) -> Result<BTreeMap<RunKey, Captured>, StoreError> {
    let mut cohort = BTreeMap::new();
    for desk in state.desks.values() {
        for run in desk.project_runs.keys() {
            let key = desk.workspace.key(*run);
            if let Some(captured) = capture_current(state, key)?
                && cohort.insert(key, captured).is_some()
            {
                return Err(StoreError::CorruptState);
            }
        }
    }
    Ok(cohort)
}

pub(super) fn apply(
    state: &mut Catalog,
    request: RequestId,
    write: &Write,
) -> Result<(), StoreError> {
    let (key, expected, checkpoint) = match write {
        Write::Queue(q) | Write::CancelQueue(q) | Write::RevokeQueue(q) => {
            (q.key, q.expected_revision, q.checkpoint)
        }
        Write::Armed(a)
        | Write::CancelArmed(a)
        | Write::RevokeArmed(a)
        | Write::ObservedStop(a) => (a.header.turn.key, a.header.expected_revision, a.checkpoint),
    };
    if state.revision != expected || state.selected != Some(key.workspace) {
        return Err(StoreError::RevisionConflict);
    }
    let prior = capture_current(state, key)?.ok_or(StoreError::InvalidInput)?;
    if prior.checkpoint() != checkpoint {
        return Err(StoreError::InvalidInput);
    }
    let observed = matches!(write, Write::ObservedStop(_));
    if let Some(kind) = write.observation() {
        return apply_observation(state, &prior, write, expected, kind);
    }
    match write {
        Write::Queue(q) => {
            if prior.stage != PriorStage::Queued || prior.binding.task.task != q.task {
                return Err(StoreError::InvalidInput);
            }
            let (changed, intent) =
                state.apply_core(q.workspace_revision, Command::RequestCancel(key))?;
            if !changed || intent.is_some() {
                return Err(StoreError::CorruptState);
            }
        }
        Write::Armed(a) | Write::ObservedStop(a) => {
            if (observed && !prior.run.cancel_requested)
                || prior.stage == PriorStage::Queued
                || prior.stage != a.stage
                || prior.header(expected)? != a.header
            {
                return Err(StoreError::InvalidInput);
            }
            let next = prior.closed_ledger(expected, observed)?;
            let target =
                team_dispatch::FencedTarget::from_binding(&prior.binding, a.header.turn.fence);
            let desk = state
                .desks
                .get_mut(&key.workspace)
                .ok_or(StoreError::CorruptState)?;
            desk.team_runs.settle(
                &mut desk.workspace,
                request,
                &team_dispatch::Settlement::End {
                    target,
                    reason: ModelEndReason::RemoteOutcomeUnknown,
                },
            )?;
            desk.project_runs
                .get_mut(&key.run)
                .ok_or(StoreError::CorruptState)?
                .ledger = next;
        }
        _ => return Err(StoreError::CorruptState),
    }
    prior.verify_closed_with(state, expected, observed)
}

// These records are test-only ingress / historical replay. A future native
// owner must authenticate distinct stop/revocation and exit observations.
// A recorded grant never proves current authority or actual revocation.
fn apply_observation(
    state: &mut Catalog,
    prior: &Captured,
    write: &Write,
    expected: u64,
    kind: Observation,
) -> Result<(), StoreError> {
    let key = prior.binding.key;
    let desk = state
        .desks
        .get(&key.workspace)
        .ok_or(StoreError::CorruptState)?;
    let workspace_revision = desk.workspace.revision();
    match write {
        Write::CancelQueue(q) | Write::RevokeQueue(q)
            if prior.stage == PriorStage::Queued
                && q.task == prior.binding.task.task
                && q.workspace_revision == workspace_revision => {}
        Write::CancelArmed(a) | Write::RevokeArmed(a)
            if prior.stage != PriorStage::Queued
                && a.stage == prior.stage
                && a.header == prior.header(expected)? => {}
        _ => return Err(StoreError::InvalidInput),
    }
    let already = match kind {
        Observation::Cancel => prior.project.cancel_revision,
        Observation::Revoke => prior.project.revocation_revision,
    };
    if already.is_some() {
        return Err(StoreError::InvalidInput);
    }
    let committed = expected
        .checked_add(1)
        .filter(|r| *r <= MAX_REV)
        .ok_or(StoreError::Bound)?;
    if !prior.run.cancel_requested {
        let (changed, intent) =
            state.apply_core(workspace_revision, Command::RequestCancel(key))?;
        if !changed || intent.is_some() {
            return Err(StoreError::CorruptState);
        }
    }
    let desk = state
        .desks
        .get_mut(&key.workspace)
        .ok_or(StoreError::CorruptState)?;
    let mut run = prior.run;
    run.cancel_requested = true;
    if prior.stage == PriorStage::Queued {
        run.phase = RunPhase::Closed;
        run.closed_by = Some(ClosedBy::CancelledBeforeDispatch);
    }
    let read = desk
        .team_runs
        .read_execution(&desk.workspace, expected, prior.binding.task.task)?
        .ok_or(StoreError::CorruptState)?;
    if read.run != run
        || read.binding != prior.binding
        || read.result.is_some()
        || read.termination.is_some()
    {
        return Err(StoreError::CorruptState);
    }
    let retained = desk
        .project_runs
        .get_mut(&key.run)
        .ok_or(StoreError::CorruptState)?;
    if *retained != prior.project {
        return Err(StoreError::CorruptState);
    }
    match kind {
        Observation::Cancel => retained.cancel_revision = Some(committed),
        Observation::Revoke => retained.revocation_revision = Some(committed),
    }
    Ok(())
}
