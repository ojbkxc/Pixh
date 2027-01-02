//! Inactive v7 project arm, requested, admission, output, disclosure, terminal and review codecs.
//! The only writers are disposable unit tests. Historical facts never
//! recreate a live provider/ProjectGrant, native approval or read permit.
use super::*;
use pixh_core::{DispatchFence, ResultId, Review, ReviewId};
use pixh_provider::project_tool::{
    MAX_PROJECT_TOOL_OUTPUT_BYTES, ParsedCall, Tool, continuation_context_digest,
};
use pixh_tool_broker::{
    durable::ProjectFact,
    project_protocol::{
        self as protocol, Admission, BodyRef, CallRecord, Close, CloseReason, Context, Disclosure,
        Finish, Header, LocalResult, Origin, OutputBody, Requested, Stage, Terminal, TurnIdentity,
    },
};
use project_queue::{HistoricalProjectMode, MODE_BYTES};

const ARM: u8 = 31;
const REQUESTED: u8 = 24;
const ADMIT: u8 = 25;
const LOCAL_RESULT: u8 = 26;
const DISCLOSURE_ARM: u8 = 27;
const FINISH: u8 = 28;
const CLOSE: u8 = 29;
const REVIEW: u8 = 32;
const ARM_BYTES: usize = 1 + 113 + MODE_BYTES;
pub(super) const HEADER_BYTES: usize = 146;
const BODY_REF_BYTES: usize = 36;
const REQUEST_BYTES: usize = HEADER_BYTES + 32 + BODY_REF_BYTES;
const ADMIT_BYTES: usize = HEADER_BYTES + 32 + 48 + 32;
const LOCAL_RESULT_BYTES: usize = HEADER_BYTES + 32 + BODY_REF_BYTES;
const DISCLOSURE_BYTES: usize = HEADER_BYTES + 32 + BODY_REF_BYTES + 32 * 3;
const FINISH_BYTES: usize = HEADER_BYTES + 32 + BODY_REF_BYTES;
const CLOSE_BYTES: usize = HEADER_BYTES + 1;
const REVIEW_BYTES: usize = HEADER_BYTES + 8 + BODY_REF_BYTES + 32 + 1;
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
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
        all(target_os = "linux", feature = "project-storage-project-initial")
    ))]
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
pub(super) struct ResultRecord {
    result: LocalResult,
    bytes: Vec<u8>,
}
impl ResultRecord {
    fn parse(result: LocalResult, bytes: Vec<u8>) -> Result<Self, StoreError> {
        if bytes.is_empty()
            || bytes.len() > MAX_PROJECT_TOOL_OUTPUT_BYTES
            || BodyRef::from_bytes(&bytes).map_err(|_| StoreError::CorruptState)? != result.output
        {
            return Err(StoreError::CorruptState);
        }
        let output: OutputBody =
            serde_json::from_slice(&bytes).map_err(|_| StoreError::CorruptState)?;
        // Decode only the typed canonical grammar. The prior historical call
        // is separately checked by Ledger::propose; this is not tool authority.
        let tool = match &output {
            OutputBody::Text { .. } => Tool::ReadText,
            OutputBody::Directory { .. } => Tool::ListDirectory,
        };
        let (canonical, reference) = output.encode(tool).map_err(|_| StoreError::CorruptState)?;
        if canonical != bytes || reference != result.output {
            return Err(StoreError::CorruptState);
        }
        Ok(Self { result, bytes })
    }
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"),
        all(target_os = "linux", feature = "project-storage-project-initial")
    ))]
    pub(super) fn from_output(
        header: Header,
        admission_sha256: [u8; 32],
        tool: Tool,
        output: &OutputBody,
    ) -> Result<Self, StoreError> {
        let (bytes, reference) = output.encode(tool).map_err(|_| StoreError::InvalidInput)?;
        Self::parse(
            LocalResult {
                header,
                admission_sha256,
                output: reference,
            },
            bytes,
        )
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct FinishRecord {
    finish: Finish,
    text: String,
}
impl FinishRecord {
    fn parse(finish: Finish, bytes: Vec<u8>) -> Result<Self, StoreError> {
        if bytes.is_empty()
            || bytes.len() > MAX_REPLY_BODY_BYTES
            || BodyRef::from_bytes(&bytes).map_err(|_| StoreError::CorruptState)?
                != finish.final_body
        {
            return Err(StoreError::CorruptState);
        }
        let text = String::from_utf8(bytes).map_err(|_| StoreError::CorruptState)?;
        if text.trim().is_empty() || text.contains('\0') {
            return Err(StoreError::CorruptState);
        }
        Ok(Self { finish, text })
    }
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"),
        all(target_os = "linux", feature = "project-storage-project-initial")
    ))]
    pub(super) fn from_text(
        header: Header,
        disclosure_sha256: [u8; 32],
        text: &str,
    ) -> Result<Self, StoreError> {
        let final_body = BodyRef::from_bytes(text.as_bytes()).map_err(|_| StoreError::Bound)?;
        Self::parse(
            Finish {
                header,
                disclosure_sha256,
                final_body,
            },
            text.as_bytes().to_vec(),
        )
    }
}

// Reserve 2 (cancel observed), 6 (grant revocation observed), and 9
// (exact prior lease recovery) until their independently retained facts exist.
// A close constructor and its digest do not prove remote/no-effect status.
fn close_code(reason: CloseReason) -> Option<u8> {
    match reason {
        CloseReason::DeniedBeforeAdmission => Some(1),
        CloseReason::LocalNotAttempted => Some(3),
        CloseReason::LocalOutcomeUnknown => Some(4),
        CloseReason::DisclosureDenied => Some(5),
        CloseReason::ContinuationNotAttempted => Some(7),
        CloseReason::ContinuationOutcomeUnknown => Some(8),
        CloseReason::CancelledBeforeAdmission
        | CloseReason::GrantRevokedBeforeDisclosure
        | CloseReason::PriorUnknown
        | CloseReason::ObservedStopUnknown => None,
    }
}
fn decode_close(code: u8) -> Result<CloseReason, StoreError> {
    match code {
        1 => Ok(CloseReason::DeniedBeforeAdmission),
        3 => Ok(CloseReason::LocalNotAttempted),
        4 => Ok(CloseReason::LocalOutcomeUnknown),
        5 => Ok(CloseReason::DisclosureDenied),
        7 => Ok(CloseReason::ContinuationNotAttempted),
        8 => Ok(CloseReason::ContinuationOutcomeUnknown),
        _ => Err(StoreError::CorruptState),
    }
}

/// Historical result review only. The actor's future trusted native decision
/// must bind all these facts; the fixture record is not evidence of consent.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct ReviewRecord {
    pub(super) header: Header,
    pub(super) result: ResultId,
    pub(super) final_body: BodyRef,
    pub(super) disclosure_sha256: [u8; 32],
    pub(super) accept: bool,
}

#[derive(Clone, Eq, PartialEq)]
pub(super) enum Write {
    Arm(ArmRecord),
    Requested(RequestRecord),
    Admit(Admission),
    LocalResult(ResultRecord),
    DisclosureArm(Disclosure),
    Finish(FinishRecord),
    Close(Close),
    Review(ReviewRecord),
}
impl std::fmt::Debug for Write {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let variant = match self {
            Self::Arm(_) => "Arm",
            Self::Requested(_) => "Requested",
            Self::Admit(_) => "Admit",
            Self::LocalResult(_) => "LocalResult",
            Self::DisclosureArm(_) => "DisclosureArm",
            Self::Finish(_) => "Finish",
            Self::Close(_) => "Close",
            Self::Review(_) => "Review",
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
fn encode_body_ref(reference: BodyRef, out: &mut Vec<u8>) {
    out.extend_from_slice(&reference.bytes.to_le_bytes());
    out.extend_from_slice(&reference.sha256);
}
fn decode_body_ref(raw: &[u8], offset: usize, max: usize) -> Result<BodyRef, StoreError> {
    let length = u32::from_le_bytes(
        raw.get(offset..offset + 4)
            .ok_or(StoreError::CorruptState)?
            .try_into()
            .map_err(|_| StoreError::CorruptState)?,
    );
    if length == 0 || usize::try_from(length).map_err(|_| StoreError::CorruptState)? > max {
        return Err(StoreError::CorruptState);
    }
    Ok(BodyRef {
        bytes: length,
        sha256: digest(raw, offset + 4)?,
    })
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

pub(super) fn encode_header(tag: u8, header: Header, out: &mut Vec<u8>) {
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

pub(super) fn decode_header(raw: &[u8]) -> Result<Header, StoreError> {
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
            Self::LocalResult(r) => Some(&r.bytes),
            Self::Finish(r) => Some(r.text.as_bytes()),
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
                encode_body_ref(r.body, out);
            }
            Self::Admit(a) => {
                encode_header(ADMIT, a.header, out);
                out.extend_from_slice(&a.call_sha256);
                out.extend_from_slice(&a.grant.grant_id.to_le_bytes());
                out.extend_from_slice(&a.grant.revision.to_le_bytes());
                out.extend_from_slice(&a.grant.scope_sha256);
                out.extend_from_slice(&a.review_sha256);
            }
            Self::LocalResult(r) => {
                encode_header(LOCAL_RESULT, r.result.header, out);
                out.extend_from_slice(&r.result.admission_sha256);
                encode_body_ref(r.result.output, out);
            }
            Self::DisclosureArm(d) => {
                encode_header(DISCLOSURE_ARM, d.header, out);
                out.extend_from_slice(&d.admission_sha256);
                encode_body_ref(d.output, out);
                out.extend_from_slice(&d.continuation_context_sha256);
                out.extend_from_slice(&d.continuation_request_sha256);
                out.extend_from_slice(&d.review_sha256);
            }
            Self::Finish(r) => {
                encode_header(FINISH, r.finish.header, out);
                out.extend_from_slice(&r.finish.disclosure_sha256);
                encode_body_ref(r.finish.final_body, out);
            }
            Self::Close(c) => {
                encode_header(CLOSE, c.header, out);
                out.push(close_code(c.reason).unwrap_or(0));
            }
            Self::Review(r) => {
                encode_header(REVIEW, r.header, out);
                out.extend_from_slice(&r.result.get().to_le_bytes());
                encode_body_ref(r.final_body, out);
                out.extend_from_slice(&r.disclosure_sha256);
                out.push(u8::from(r.accept));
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
                let body = decode_body_ref(raw, HEADER_BYTES + 32, MAX_CALL_BODY)?;
                let bytes = transcript::read_body(conn, request, u64::from(body.bytes))?;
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
            Some(LOCAL_RESULT) if raw.len() == LOCAL_RESULT_BYTES => {
                let header = decode_header(raw)?;
                let admission_sha256 = digest(raw, HEADER_BYTES)?;
                let output =
                    decode_body_ref(raw, HEADER_BYTES + 32, MAX_PROJECT_TOOL_OUTPUT_BYTES)?;
                let bytes = transcript::read_body(conn, request, u64::from(output.bytes))?;
                Self::LocalResult(ResultRecord::parse(
                    LocalResult {
                        header,
                        admission_sha256,
                        output,
                    },
                    bytes,
                )?)
            }
            Some(DISCLOSURE_ARM) if raw.len() == DISCLOSURE_BYTES => {
                let header = decode_header(raw)?;
                let offset = HEADER_BYTES + 32;
                let output = decode_body_ref(raw, offset, MAX_PROJECT_TOOL_OUTPUT_BYTES)?;
                let offset = offset + BODY_REF_BYTES;
                let d = Disclosure {
                    header,
                    admission_sha256: digest(raw, HEADER_BYTES)?,
                    output,
                    continuation_context_sha256: digest(raw, offset)?,
                    continuation_request_sha256: digest(raw, offset + 32)?,
                    review_sha256: digest(raw, offset + 64)?,
                };
                if d.review_sha256 != d.expected_review_sha256()
                    || d.continuation_request_sha256 == d.header.turn.initial_request_sha256
                {
                    return Err(StoreError::CorruptState);
                }
                Self::DisclosureArm(d)
            }
            Some(FINISH) if raw.len() == FINISH_BYTES => {
                let header = decode_header(raw)?;
                let disclosure_sha256 = digest(raw, HEADER_BYTES)?;
                let final_body = decode_body_ref(raw, HEADER_BYTES + 32, MAX_REPLY_BODY_BYTES)?;
                let bytes = transcript::read_body(conn, request, u64::from(final_body.bytes))?;
                Self::Finish(FinishRecord::parse(
                    Finish {
                        header,
                        disclosure_sha256,
                        final_body,
                    },
                    bytes,
                )?)
            }
            Some(CLOSE) if raw.len() == CLOSE_BYTES => Self::Close(Close {
                header: decode_header(raw)?,
                reason: decode_close(raw[HEADER_BYTES])?,
            }),
            Some(REVIEW) if raw.len() == REVIEW_BYTES => {
                let header = decode_header(raw)?;
                let result =
                    ResultId::new(nonzero(raw, HEADER_BYTES)?).ok_or(StoreError::CorruptState)?;
                let final_body = decode_body_ref(raw, HEADER_BYTES + 8, MAX_REPLY_BODY_BYTES)?;
                let disclosure_sha256 = digest(raw, HEADER_BYTES + 8 + BODY_REF_BYTES)?;
                let accept = match raw[REVIEW_BYTES - 1] {
                    0 => false,
                    1 => true,
                    _ => return Err(StoreError::CorruptState),
                };
                Self::Review(ReviewRecord {
                    header,
                    result,
                    final_body,
                    disclosure_sha256,
                    accept,
                })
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
        || retained.cancel_revision.is_some()
        || retained.revocation_revision.is_some()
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

pub(super) fn historical_turn(
    binding: &team_dispatch::Binding,
    fence: DispatchFence,
    mode: HistoricalProjectMode,
) -> TurnIdentity {
    TurnIdentity {
        key: binding.key,
        fence,
        origin: Origin::Team {
            task: binding.task.task.get(),
            member: binding.task.member.get(),
            binding_revision: mode.member_binding_revision,
        },
        profile_id: binding.selection.profile_id,
        profile_revision: binding.selection.profile_revision,
        selection_sha256: binding.selection.digest(),
        initial_request_sha256: binding.request_sha256,
    }
}

fn apply_review(
    state: &mut Catalog,
    request: RequestId,
    review: &ReviewRecord,
) -> Result<(), StoreError> {
    let header = review.header;
    let key = header.turn.key;
    if state.selected != Some(key.workspace) || state.revision != header.expected_revision {
        return Err(StoreError::RevisionConflict);
    }
    let Origin::Team { task, .. } = header.turn.origin else {
        return Err(StoreError::InvalidInput);
    };
    if state
        .desks
        .values()
        .any(|d| d.workspace.list().any(|r| r.phase != RunPhase::Closed))
    {
        return Err(StoreError::CapabilitiesDisabled);
    }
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
    let before = desk
        .team_runs
        .read_execution(&desk.workspace, state.revision, task)?
        .ok_or(StoreError::CorruptState)?;
    let fence = before.run.fence.ok_or(StoreError::InvalidInput)?;
    let turn = historical_turn(binding, fence, retained.mode);
    // Historical review does not acquire a current provider, credential or
    // grant. The exact earlier project turn and retained final body must
    // agree with the immutable parent result; a later profile may change.
    if binding.key != key
        || header.turn != turn
        || retained.ledger.turn() != Some(turn)
        || retained.ledger.terminal() != Some(Terminal::Completed(review.final_body))
        || retained
            .ledger
            .disclosure()
            .is_none_or(|d| d.disclosure_sha256() != review.disclosure_sha256)
        || retained.local_result_request.is_none()
        || retained
            .armed_revision
            .is_none_or(|r| r > state.revision || r <= binding.authorized_revision)
        || before.run.phase != RunPhase::Closed
        || before.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
        || before.run.cancel_requested
        || before.run.review != Review::Unreviewed
        || before.run.result_id != Some(review.result)
        || before.termination.is_some()
    {
        return Err(StoreError::InvalidInput);
    }
    let result = before.result.as_ref().ok_or(StoreError::CorruptState)?;
    if result.id != review.result
        || BodyRef::from_bytes(result.body.as_bytes()).map_err(|_| StoreError::CorruptState)?
            != review.final_body
    {
        return Err(StoreError::InvalidInput);
    }
    let target = team_dispatch::FencedTarget::from_binding(binding, fence);
    let expected_reviewer = ReviewId::new(request.get()).ok_or(StoreError::CorruptState)?;
    let decision = if review.accept {
        Review::Accepted(expected_reviewer)
    } else {
        Review::Rejected(expected_reviewer)
    };
    // Existing fenced parent review, same one Catalog clone and request.
    // The terminal ledger/body remain unchanged, no new body/intent.
    desk.team_runs.settle(
        &mut desk.workspace,
        request,
        &team_dispatch::Settlement::Review {
            target,
            result: review.result,
            accept: review.accept,
        },
    )?;
    let after = desk
        .team_runs
        .read_execution(&desk.workspace, state.revision, task)?
        .ok_or(StoreError::CorruptState)?;
    let mut expected_run = before.run;
    expected_run.review = decision;
    if before.workspace_revision.checked_add(1) != Some(after.workspace_revision)
        || after.run != expected_run
        || after.binding != before.binding
        || after.result != before.result
        || after.termination != before.termination
    {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}

fn apply_protocol(
    state: &mut Catalog,
    request: RequestId,
    header: Header,
    record: &protocol::Record,
    body: Option<&[u8]>,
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
    // A dedicated stop observation freezes progression, including generic
    // closes and late completion. Only exact stop/prior recovery can settle.
    if run.cancel_requested
        || retained.cancel_revision.is_some()
        || retained.revocation_revision.is_some()
    {
        return Err(StoreError::CapabilitiesDisabled);
    }
    let fence = run.fence.ok_or(StoreError::InvalidInput)?;
    let turn = historical_turn(binding, fence, retained.mode);
    // Grant originates only from earlier tag23, not from tag25's caller bytes.
    // This replay comparison cannot authorize any live operation.
    let ctx = Context {
        revision: state.revision,
        turn,
        run: *run,
        grant: Some(retained.mode.grant),
    };
    let local_result = matches!(record, protocol::Record::LocalResult(_));
    if local_result && retained.local_result_request.is_some() {
        return Err(StoreError::InvalidInput);
    }
    if let protocol::Record::DisclosureArm(d) = record {
        // The exact prior local-result row was admitted with its body bytes.
        // Context is rederived from earlier facts, not from caller review SHA.
        let output = retained.ledger.output().ok_or(StoreError::InvalidInput)?;
        let call = retained.ledger.call().ok_or(StoreError::InvalidInput)?;
        let expected_context = continuation_context_digest(
            binding.selection.context_sha256,
            binding.request_sha256,
            call.wire_sha256,
            output.sha256,
        );
        if retained.local_result_request.is_none()
            || d.continuation_context_sha256 != expected_context
        {
            return Err(StoreError::InvalidInput);
        }
        // Request SHA is only a historical assertion until the exact initial
        // immutable request and continuation bytes are independently rebuilt.
        // No native disclosure or dispatch permit is returned here.
    }
    if let protocol::Record::Close(c) = record
        && close_code(c.reason).is_none()
    {
        return Err(StoreError::CapabilitiesDisabled);
    }
    let terminal = matches!(
        record,
        protocol::Record::Finish(_) | protocol::Record::Close(_)
    );
    if terminal && retained.ledger.output().is_some() != retained.local_result_request.is_some() {
        return Err(StoreError::CorruptState);
    }
    let next = retained
        .ledger
        .propose(ctx, record, body)
        .map_err(|_| StoreError::InvalidInput)?;
    if terminal {
        // Both transitions update the cloned Catalog proposal. The same
        // global journal request identifies the body and actual parent result;
        // no separate settlement record or intent can escape.
        let target = team_dispatch::FencedTarget::from_binding(binding, fence);
        let settlement = match record {
            protocol::Record::Finish(f) => {
                if next.terminal() != Some(Terminal::Completed(f.final_body)) {
                    return Err(StoreError::CorruptState);
                }
                let text = std::str::from_utf8(body.ok_or(StoreError::CorruptState)?)
                    .map_err(|_| StoreError::CorruptState)?;
                team_dispatch::Settlement::Complete {
                    target,
                    body: text.to_owned(),
                }
            }
            protocol::Record::Close(c) => {
                if next.terminal() != Some(Terminal::Closed(c.reason)) {
                    return Err(StoreError::CorruptState);
                }
                // An initial provider tool response already exists in this
                // history. Local/continuation NotAttempted is never proof
                // that the initial request had no remote effect.
                team_dispatch::Settlement::End {
                    target,
                    reason: ModelEndReason::RemoteOutcomeUnknown,
                }
            }
            _ => return Err(StoreError::CorruptState),
        };
        desk.team_runs
            .settle(&mut desk.workspace, request, &settlement)?;
        let read = desk
            .team_runs
            .read_execution(&desk.workspace, state.revision, task)?
            .ok_or(StoreError::CorruptState)?;
        if read.run.key != key
            || read.run.fence != Some(fence)
            || read.run.phase != RunPhase::Closed
            || read.run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
            || read.run.review != pixh_core::Review::Unreviewed
        {
            return Err(StoreError::CorruptState);
        }
        match settlement {
            team_dispatch::Settlement::Complete { body, .. } => {
                let id = pixh_core::ResultId::new(request.get()).ok_or(StoreError::CorruptState)?;
                if read.run.result_id != Some(id)
                    || read.termination.is_some()
                    || read.result.is_none_or(|r| r.id != id || r.body != body)
                {
                    return Err(StoreError::CorruptState);
                }
            }
            team_dispatch::Settlement::End { .. } => {
                if read.run.result_id.is_some()
                    || read.result.is_some()
                    || read.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
                {
                    return Err(StoreError::CorruptState);
                }
            }
            _ => return Err(StoreError::CorruptState),
        }
    }
    let retained = desk
        .project_runs
        .get_mut(&key.run)
        .ok_or(StoreError::CorruptState)?;
    retained.ledger = next;
    if local_result {
        retained.local_result_request = Some(request);
    }
    Ok(())
}

pub(super) fn apply(
    state: &mut Catalog,
    request: RequestId,
    record: &Write,
) -> Result<(), StoreError> {
    match record {
        Write::Arm(a) => apply_arm(state, a),
        Write::Requested(r) => apply_protocol(
            state,
            request,
            r.requested.header,
            &protocol::Record::Requested(r.requested.clone()),
            None,
        ),
        Write::Admit(a) => {
            apply_protocol(state, request, a.header, &protocol::Record::Admit(*a), None)
        }
        Write::LocalResult(r) => apply_protocol(
            state,
            request,
            r.result.header,
            &protocol::Record::LocalResult(r.result),
            Some(&r.bytes),
        ),
        Write::DisclosureArm(d) => apply_protocol(
            state,
            request,
            d.header,
            &protocol::Record::DisclosureArm(*d),
            None,
        ),
        Write::Finish(r) => apply_protocol(
            state,
            request,
            r.finish.header,
            &protocol::Record::Finish(r.finish),
            Some(r.text.as_bytes()),
        ),
        Write::Close(c) => {
            apply_protocol(state, request, c.header, &protocol::Record::Close(*c), None)
        }
        Write::Review(r) => apply_review(state, request, r),
    }
}
