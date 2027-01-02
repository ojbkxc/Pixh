//! Inactive v7 project arm, requested, and local admission codecs.
//! The only writers are disposable unit tests. Historical facts never
//! recreate a live provider/ProjectGrant, native approval or read permit.
use super::*;
use pixh_core::DispatchFence;
use pixh_provider::project_tool::ParsedCall;
use pixh_tool_broker::{
    durable::ProjectFact,
    project_protocol::{
        self as protocol, Admission, BodyRef, CallRecord, Context, Header, Origin, Requested,
        Stage, TurnIdentity,
    },
};
use project_queue::{HistoricalProjectMode, MODE_BYTES};

const ARM: u8 = 31;
const REQUESTED: u8 = 24;
const ADMIT: u8 = 25;
const ARM_BYTES: usize = 1 + 113 + MODE_BYTES;
const HEADER_BYTES: usize = 146;
const BODY_REF_BYTES: usize = 36;
const REQUEST_BYTES: usize = HEADER_BYTES + 32 + BODY_REF_BYTES;
const ADMIT_BYTES: usize = HEADER_BYTES + 32 + 48 + 32;
const MAX_CALL_BODY: usize = 64 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ArmRecord {
    pub(super) arm: team_dispatch::ArmRecord,
    pub(super) mode: HistoricalProjectMode,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CallBody {
    id: String,
    tool: String,
    raw_arguments: String,
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct RequestRecord {
    requested: Requested,
    bytes: Vec<u8>,
    body: BodyRef,
}

impl RequestRecord {
    fn parse(
        header: Header,
        bytes: Vec<u8>,
        wire: [u8; 32],
        body: BodyRef,
    ) -> Result<Self, StoreError> {
        if bytes.is_empty()
            || bytes.len() > MAX_CALL_BODY
            || BodyRef::from_bytes(&bytes).map_err(|_| StoreError::CorruptState)? != body
        {
            return Err(StoreError::CorruptState);
        }
        let value: CallBody =
            serde_json::from_slice(&bytes).map_err(|_| StoreError::CorruptState)?;
        if serde_json::to_vec(&value).map_err(|_| StoreError::CorruptState)? != bytes {
            return Err(StoreError::CorruptState);
        }
        let parsed = ParsedCall::from_complete_fields(value.id, &value.tool, value.raw_arguments)
            .map_err(|_| StoreError::CorruptState)?;
        let call = CallRecord::from_parsed(&parsed);
        if call.wire_sha256 != wire || wire == [0; 32] {
            return Err(StoreError::CorruptState);
        }
        Ok(Self {
            requested: Requested { header, call },
            bytes,
            body,
        })
    }
    #[cfg(test)]
    pub(super) fn from_call(header: Header, parsed: &ParsedCall) -> Result<Self, StoreError> {
        let bytes = serde_json::to_vec(&CallBody {
            id: parsed.id().to_owned(),
            tool: parsed.tool().name().to_owned(),
            raw_arguments: parsed.raw_arguments().to_owned(),
        })
        .map_err(|_| StoreError::InvalidInput)?;
        let body = BodyRef::from_bytes(&bytes).map_err(|_| StoreError::Bound)?;
        Self::parse(header, bytes, parsed.request_sha256(), body)
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(super) enum Write {
    Arm(ArmRecord),
    Requested(RequestRecord),
    Admit(Admission),
}
impl std::fmt::Debug for Write {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let variant = match self {
            Self::Arm(_) => "Arm",
            Self::Requested(_) => "Requested",
            Self::Admit(_) => "Admit",
        };
        f.debug_tuple("InactiveProjectStep")
            .field(&variant)
            .finish()
    }
}

fn digest(raw: &[u8], start: usize) -> Result<[u8; 32], StoreError> {
    let result: [u8; 32] = raw
        .get(start..start + 32)
        .ok_or(StoreError::CorruptState)?
        .try_into()
        .map_err(|_| StoreError::CorruptState)?;
    if result == [0; 32] {
        return Err(StoreError::CorruptState);
    }
    Ok(result)
}
fn revision(raw: &[u8], offset: usize) -> Result<u64, StoreError> {
    let value = u64_at(raw, offset)?;
    if !(1..=MAX_REV).contains(&value) {
        return Err(StoreError::CorruptState);
    }
    Ok(value)
}
fn nonzero(raw: &[u8], offset: usize) -> Result<u64, StoreError> {
    let value = u64_at(raw, offset)?;
    if value == 0 {
        return Err(StoreError::CorruptState);
    }
    Ok(value)
}

fn encode_header(tag: u8, header: Header, out: &mut Vec<u8>) {
    out.push(tag);
    let t = header.turn;
    for n in [
        header.expected_revision,
        t.key.workspace.get(),
        t.key.epoch.get(),
        t.key.run.get(),
        t.fence.get(),
    ] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    // Chat is deliberately unadmitted. Keep an invalid fixed-width form
    // for a malformed in-memory record; decode/propose both reject it.
    let (origin, task, member, binding_revision) = match t.origin {
        Origin::Team {
            task,
            member,
            binding_revision,
        } => (1, task, member, binding_revision),
        Origin::Chat { user_message } => (2, user_message, 0, 0),
    };
    out.push(origin);
    for n in [
        task,
        member,
        binding_revision,
        t.profile_id,
        t.profile_revision,
    ] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&t.selection_sha256);
    out.extend_from_slice(&t.initial_request_sha256);
}

fn decode_header(raw: &[u8]) -> Result<Header, StoreError> {
    if raw.len() < HEADER_BYTES || raw[41] != 1 {
        return Err(StoreError::CorruptState);
    }
    let expected_revision = revision(raw, 1)?;
    let binding_revision = revision(raw, 58)?;
    if binding_revision > expected_revision {
        return Err(StoreError::CorruptState);
    }
    Ok(Header {
        expected_revision,
        turn: TurnIdentity {
            key: RunKey {
                workspace: WorkspaceId::new(nonzero(raw, 9)?).ok_or(StoreError::CorruptState)?,
                epoch: WorkspaceEpoch::new(nonzero(raw, 17)?).ok_or(StoreError::CorruptState)?,
                run: RunId::new(nonzero(raw, 25)?).ok_or(StoreError::CorruptState)?,
            },
            fence: DispatchFence::from_persisted(nonzero(raw, 33)?)
                .ok_or(StoreError::CorruptState)?,
            origin: Origin::Team {
                task: nonzero(raw, 42)?,
                member: nonzero(raw, 50)?,
                binding_revision,
            },
            profile_id: nonzero(raw, 66)?,
            profile_revision: revision(raw, 74)?,
            selection_sha256: digest(raw, 82)?,
            initial_request_sha256: digest(raw, 114)?,
        },
    })
}

impl Write {
    pub(super) fn body_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Requested(r) => Some(&r.bytes),
            _ => None,
        }
    }
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Arm(record) => {
                out.push(ARM);
                record.arm.encode(out);
                record.mode.encode(out);
            }
            Self::Requested(r) => {
                encode_header(REQUESTED, r.requested.header, out);
                out.extend_from_slice(&r.requested.call.wire_sha256);
                out.extend_from_slice(&r.body.bytes.to_le_bytes());
                out.extend_from_slice(&r.body.sha256);
            }
            Self::Admit(a) => {
                encode_header(ADMIT, a.header, out);
                out.extend_from_slice(&a.call_sha256);
                out.extend_from_slice(&a.grant.grant_id.to_le_bytes());
                out.extend_from_slice(&a.grant.revision.to_le_bytes());
                out.extend_from_slice(&a.grant.scope_sha256);
                out.extend_from_slice(&a.review_sha256);
            }
        }
    }
    pub(super) fn decode(
        raw: &[u8],
        conn: &Connection,
        request: RequestId,
    ) -> Result<Self, StoreError> {
        let record = match raw.first().copied() {
            Some(ARM) if raw.len() == ARM_BYTES => {
                let end = 1 + 113;
                let arm = team_dispatch::ArmRecord::decode(&raw[1..end])?;
                let mode = HistoricalProjectMode::decode(&raw[end..])?;
                if !(1..=MAX_REV).contains(&arm.approval_revision)
                    || !(1..=MAX_REV).contains(&arm.workspace_revision)
                    || arm.selection_sha256 == [0; 32]
                    || arm.request_sha256 == [0; 32]
                    || mode.member_binding_revision > arm.approval_revision
                {
                    return Err(StoreError::CorruptState);
                }
                Self::Arm(ArmRecord { arm, mode })
            }
            Some(REQUESTED) if raw.len() == REQUEST_BYTES => {
                let header = decode_header(raw)?;
                let wire = digest(raw, HEADER_BYTES)?;
                let offset = HEADER_BYTES + 32;
                let length = u32::from_le_bytes(
                    raw[offset..offset + 4]
                        .try_into()
                        .map_err(|_| StoreError::CorruptState)?,
                );
                if length == 0
                    || usize::try_from(length).map_err(|_| StoreError::CorruptState)?
                        > MAX_CALL_BODY
                {
                    return Err(StoreError::CorruptState);
                }
                let body = BodyRef {
                    bytes: length,
                    sha256: digest(raw, offset + 4)?,
                };
                let bytes = transcript::read_body(conn, request, u64::from(length))?;
                Self::Requested(RequestRecord::parse(header, bytes, wire, body)?)
            }
            Some(ADMIT) if raw.len() == ADMIT_BYTES => {
                let header = decode_header(raw)?;
                let a = Admission {
                    header,
                    call_sha256: digest(raw, HEADER_BYTES)?,
                    grant: ProjectFact {
                        grant_id: nonzero(raw, HEADER_BYTES + 32)?,
                        revision: revision(raw, HEADER_BYTES + 40)?,
                        scope_sha256: digest(raw, HEADER_BYTES + 48)?,
                    },
                    review_sha256: digest(raw, HEADER_BYTES + 80)?,
                };
                if a.review_sha256 != a.expected_review_sha256() {
                    return Err(StoreError::CorruptState);
                }
                Self::Admit(a)
            }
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

fn apply_arm(state: &mut Catalog, record: &ArmRecord) -> Result<(), StoreError> {
    let arm = &record.arm;
    if state.selected != Some(arm.key.workspace) || state.revision != arm.approval_revision {
        return Err(StoreError::RevisionConflict);
    }
    let desk = state
        .desks
        .get_mut(&arm.key.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    let retained = desk
        .project_runs
        .get(&arm.key.run)
        .ok_or(StoreError::CapabilitiesDisabled)?;
    if retained.mode != record.mode
        || retained.armed_revision.is_some()
        || retained.ledger.stage() != Stage::Empty
    {
        return Err(StoreError::InvalidInput);
    }
    let binding = desk
        .team_runs
        .get(arm.task)
        .ok_or(StoreError::InvalidInput)?;
    if binding.key != arm.key {
        return Err(StoreError::InvalidInput);
    }
    project_queue::verify_prior_member(desk, binding, retained.mode)?;
    let (workspace, internal) =
        desk.team_runs
            .propose_arm(&desk.team, &desk.workspace, state.revision, arm)?;
    let Intent::Launch { key, fence } = internal else {
        return Err(StoreError::CorruptState);
    };
    let run = workspace.get(arm.key)?;
    if key != arm.key
        || run.key != key
        || run.fence != Some(fence)
        || run.phase != RunPhase::DispatchUncertain
        || run.cancel_requested
        || run.result_id.is_some()
    {
        return Err(StoreError::CorruptState);
    }
    // Reconstructed core state only. No intent leaves this function, even
    // on a fresh private transaction; a real dispatch permit is absent.
    desk.workspace = workspace;
    desk.project_runs
        .get_mut(&key.run)
        .ok_or(StoreError::CorruptState)?
        .armed_revision = Some(
        state
            .revision
            .checked_add(1)
            .filter(|r| *r <= MAX_REV)
            .ok_or(StoreError::Bound)?,
    );
    Ok(())
}

fn apply_protocol(
    state: &mut Catalog,
    header: Header,
    record: &protocol::Record,
) -> Result<(), StoreError> {
    let key = header.turn.key;
    if state.selected != Some(key.workspace) || state.revision != header.expected_revision {
        return Err(StoreError::RevisionConflict);
    }
    let Origin::Team { task, .. } = header.turn.origin else {
        return Err(StoreError::InvalidInput);
    };
    let task = pixh_team::TaskId::new(task).ok_or(StoreError::InvalidInput)?;
    let desk = state
        .desks
        .get_mut(&key.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    let retained = desk
        .project_runs
        .get(&key.run)
        .ok_or(StoreError::CapabilitiesDisabled)?;
    let binding = desk.team_runs.get(task).ok_or(StoreError::InvalidInput)?;
    if binding.key != key
        || retained
            .armed_revision
            .is_none_or(|r| r > state.revision || r <= binding.authorized_revision)
    {
        return Err(StoreError::InvalidInput);
    }
    project_queue::verify_prior_member(desk, binding, retained.mode)?;
    let run = desk.workspace.get(key)?;
    let fence = run.fence.ok_or(StoreError::InvalidInput)?;
    let turn = TurnIdentity {
        key: binding.key,
        fence,
        origin: Origin::Team {
            task: binding.task.task.get(),
            member: binding.task.member.get(),
            binding_revision: retained.mode.member_binding_revision,
        },
        profile_id: binding.selection.profile_id,
        profile_revision: binding.selection.profile_revision,
        selection_sha256: binding.selection.digest(),
        initial_request_sha256: binding.request_sha256,
    };
    // Grant originates only from earlier tag23, not from tag25's caller bytes.
    // This replay comparison cannot authorize any live operation.
    let ctx = Context {
        revision: state.revision,
        turn,
        run: *run,
        grant: Some(retained.mode.grant),
    };
    let next = retained
        .ledger
        .propose(ctx, record, None)
        .map_err(|_| StoreError::InvalidInput)?;
    desk.project_runs
        .get_mut(&key.run)
        .ok_or(StoreError::CorruptState)?
        .ledger = next;
    Ok(())
}

pub(super) fn apply(state: &mut Catalog, record: &Write) -> Result<(), StoreError> {
    match record {
        Write::Arm(a) => apply_arm(state, a),
        Write::Requested(r) => apply_protocol(
            state,
            r.requested.header,
            &protocol::Record::Requested(r.requested.clone()),
        ),
        Write::Admit(a) => apply_protocol(state, a.header, &protocol::Record::Admit(*a)),
    }
}
