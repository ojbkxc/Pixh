//! Pure product project-tool journal projection. No database, file access,
//! network, native decision, provider invocation, permit or dispatch intent.
//! Future CatalogActor must verify live evidence and commit this proposal
//! atomically with its existing run before any effect. Replay is state only.
use super::durable::ProjectFact;
use pixh_core::{DispatchFence, RunKey, RunPhase, RunView};
use pixh_provider::project_tool::{
    MAX_PROJECT_TOOL_OUTPUT_BYTES, MAX_TOOL_ARGUMENT_BYTES, ParsedCall, Tool,
    valid_relative_component,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_REVISION: u64 = 9_007_199_254_740_991;
const MAX_FINAL_BYTES: usize = 262_144;
const MAX_LIST_ENTRIES: usize = 256;
const MAX_SCAN_ENTRIES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Origin {
    Team {
        task: u64,
        member: u64,
        binding_revision: u64,
    },
    // Reserved. Legacy model bindings lack the exact initial prepared HTTP
    // request hash; this pure product phase deliberately refuses chat.
    Chat {
        user_message: u64,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TurnIdentity {
    pub key: RunKey,
    pub fence: DispatchFence,
    pub origin: Origin,
    pub profile_id: u64,
    pub profile_revision: u64,
    pub selection_sha256: [u8; 32],
    pub initial_request_sha256: [u8; 32],
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Context {
    // Actual pre-record global CAS, selected run, current immutable binding
    // and current volatile grant fact derived by trusted native actor.
    // No renderer/model-provided Context is ever authority.
    pub revision: u64,
    pub turn: TurnIdentity,
    pub run: RunView,
    pub grant: Option<ProjectFact>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    pub expected_revision: u64,
    pub turn: TurnIdentity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Invalid,
    Stale,
    Scope,
    UnsupportedOrigin,
    Stage,
    Closed,
    Grant,
    Review,
    Body,
    Bound,
}
fn revision(n: u64) -> bool {
    (1..=MAX_REVISION).contains(&n)
}
fn digest(value: [u8; 32]) -> bool {
    value != [0; 32]
}
fn valid_grant(f: ProjectFact) -> bool {
    f.grant_id != 0 && revision(f.revision) && digest(f.scope_sha256)
}
impl TurnIdentity {
    fn verify(self) -> Result<(), Error> {
        if self.profile_id == 0
            || !revision(self.profile_revision)
            || !digest(self.selection_sha256)
            || !digest(self.initial_request_sha256)
        {
            return Err(Error::Invalid);
        }
        match self.origin {
            Origin::Team {
                task,
                member,
                binding_revision,
            } if task != 0 && member != 0 && revision(binding_revision) => Ok(()),
            Origin::Team { .. } => Err(Error::Invalid),
            Origin::Chat { .. } => Err(Error::UnsupportedOrigin),
        }
    }
    fn hash(self, h: &mut Sha256) {
        for n in [
            self.key.workspace.get(),
            self.key.epoch.get(),
            self.key.run.get(),
            self.fence.get(),
            self.profile_id,
            self.profile_revision,
        ] {
            h.update(n.to_le_bytes());
        }
        match self.origin {
            Origin::Team {
                task,
                member,
                binding_revision,
            } => {
                h.update([1]);
                for n in [task, member, binding_revision] {
                    h.update(n.to_le_bytes());
                }
            }
            Origin::Chat { user_message } => {
                h.update([2]);
                h.update(user_message.to_le_bytes());
            }
        }
        h.update(self.selection_sha256);
        h.update(self.initial_request_sha256);
    }
}
impl Header {
    fn check(self, ctx: Context, allow_cancel: bool) -> Result<(), Error> {
        if !revision(ctx.revision) || self.expected_revision != ctx.revision {
            return Err(Error::Stale);
        }
        self.turn.verify()?;
        if matches!(self.turn.origin,Origin::Team{binding_revision,..} if binding_revision>ctx.revision)
        {
            return Err(Error::Stale);
        }
        if self.turn != ctx.turn
            || ctx.run.key != self.turn.key
            || ctx.run.fence != Some(self.turn.fence)
            || ctx.run.phase != RunPhase::DispatchUncertain
            || ctx.run.result_id.is_some()
            || (!allow_cancel && ctx.run.cancel_requested)
        {
            return Err(Error::Scope);
        }
        Ok(())
    }
    fn hash(self, h: &mut Sha256) {
        h.update(self.expected_revision.to_le_bytes());
        self.turn.hash(h);
    }
}
fn hash_grant(h: &mut Sha256, g: ProjectFact) {
    h.update(g.grant_id.to_le_bytes());
    h.update(g.revision.to_le_bytes());
    h.update(g.scope_sha256);
}

/// Exact historical wire call. Clone only for pure replay projection; no
/// Debug/Serialize of untrusted paths/arguments. A trusted native owner
/// must supply actual provider evidence, not construct authority from this.
#[derive(Clone, Eq, PartialEq)]
pub struct CallRecord {
    pub id: String,
    pub tool: Tool,
    pub raw_arguments: String,
    pub wire_sha256: [u8; 32],
}
impl CallRecord {
    pub fn from_parsed(call: &ParsedCall) -> Self {
        Self {
            id: call.id().to_owned(),
            tool: call.tool(),
            raw_arguments: call.raw_arguments().to_owned(),
            wire_sha256: call.request_sha256(),
        }
    }
    pub fn parsed(&self) -> Result<ParsedCall, Error> {
        if self.raw_arguments.len() > MAX_TOOL_ARGUMENT_BYTES {
            return Err(Error::Bound);
        }
        let parsed = ParsedCall::from_complete_fields(
            self.id.clone(),
            self.tool.name(),
            self.raw_arguments.clone(),
        )
        .map_err(|_| Error::Invalid)?;
        if parsed.request_sha256() != self.wire_sha256 {
            return Err(Error::Invalid);
        }
        Ok(parsed)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BodyRef {
    pub bytes: u32,
    pub sha256: [u8; 32],
}
impl BodyRef {
    pub fn from_bytes(body: &[u8]) -> Result<Self, Error> {
        if body.is_empty() || body.len() > MAX_FINAL_BYTES {
            return Err(Error::Bound);
        }
        Ok(Self {
            bytes: u32::try_from(body.len()).map_err(|_| Error::Bound)?,
            sha256: Sha256::digest(body).into(),
        })
    }
    fn verify(self, body: Option<&[u8]>, max: usize) -> Result<&[u8], Error> {
        let body = body.ok_or(Error::Body)?;
        if body.is_empty()
            || body.len() > max
            || usize::try_from(self.bytes).ok() != Some(body.len())
            || <[u8; 32]>::from(Sha256::digest(body)) != self.sha256
            || !digest(self.sha256)
        {
            return Err(Error::Body);
        }
        Ok(body)
    }
    fn hash(self, h: &mut Sha256) {
        h.update(self.bytes.to_le_bytes());
        h.update(self.sha256);
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Directory,
    File,
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryEntry {
    pub name: String,
    pub kind: EntryKind,
    pub bytes: Option<u64>,
}

/// Canonical local result grammar only. This type does not attest actual
/// kernel-contained IO. Future native adapter must return unique live
/// evidence from its admitted permit, not accept renderer/model bytes.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OutputBody {
    Text {
        bytes: u32,
        text: String,
    },
    Directory {
        entries: Vec<DirectoryEntry>,
        excluded: u32,
    },
}
impl OutputBody {
    fn valid_for(&self, tool: Tool) -> bool {
        match (self, tool) {
            (Self::Text { bytes, text }, Tool::ReadText) => {
                usize::try_from(*bytes).ok() == Some(text.len())
                    && !text.contains('\0')
                    && text.len() <= MAX_PROJECT_TOOL_OUTPUT_BYTES
            }
            (Self::Directory { entries, excluded }, Tool::ListDirectory) => {
                entries.len() <= MAX_LIST_ENTRIES
                    && usize::try_from(*excluded)
                        .ok()
                        .and_then(|n| n.checked_add(entries.len()))
                        .is_some_and(|n| n <= MAX_SCAN_ENTRIES)
                    && entries.windows(2).all(|rows| rows[0].name < rows[1].name)
                    && entries.iter().all(|row| {
                        valid_relative_component(&row.name)
                            && match row.kind {
                                EntryKind::Directory => row.bytes.is_none(),
                                EntryKind::File => row.bytes.is_some_and(|n| n <= MAX_REVISION),
                            }
                    })
            }
            _ => false,
        }
    }
    pub fn encode(&self, tool: Tool) -> Result<(Vec<u8>, BodyRef), Error> {
        if !self.valid_for(tool) {
            return Err(Error::Body);
        }
        // Enforce the exact canonical sorted JSON object representation.
        // Keep the operation bounded even for escaped text/path bytes.
        let value = serde_json::to_value(self).map_err(|_| Error::Body)?;
        let body = serde_json::to_vec(&value).map_err(|_| Error::Body)?;
        if body.len() > MAX_PROJECT_TOOL_OUTPUT_BYTES {
            return Err(Error::Bound);
        }
        let reference = BodyRef::from_bytes(&body)?;
        Ok((body, reference))
    }
    fn verify(tool: Tool, reference: BodyRef, body: Option<&[u8]>) -> Result<(), Error> {
        let body = reference.verify(body, MAX_PROJECT_TOOL_OUTPUT_BYTES)?;
        let decoded: Self = serde_json::from_slice(body).map_err(|_| Error::Body)?;
        let (canonical, verified) = decoded.encode(tool)?;
        if canonical != body || verified != reference {
            return Err(Error::Body);
        }
        Ok(())
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Requested {
    pub header: Header,
    pub call: CallRecord,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Admission {
    pub header: Header,
    pub call_sha256: [u8; 32],
    pub grant: ProjectFact,
    pub review_sha256: [u8; 32],
}
impl Admission {
    pub fn expected_review_sha256(self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"PIXH/product-project-tool-local-review/v1\0");
        self.header.hash(&mut h);
        h.update(self.call_sha256);
        hash_grant(&mut h, self.grant);
        h.finalize().into()
    }
    pub fn admission_sha256(self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"PIXH/product-project-tool-local-admission/v1\0");
        h.update(self.expected_review_sha256());
        h.update(self.review_sha256);
        h.finalize().into()
    }
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct LocalResult {
    pub header: Header,
    pub admission_sha256: [u8; 32],
    pub output: BodyRef,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Disclosure {
    pub header: Header,
    pub admission_sha256: [u8; 32],
    pub output: BodyRef,
    pub continuation_context_sha256: [u8; 32],
    pub continuation_request_sha256: [u8; 32],
    pub review_sha256: [u8; 32],
}
impl Disclosure {
    /// Pure candidate derived from the exact immutable provider continuation
    /// preparation. A later actual native consent binds this review digest;
    /// this constructor itself performs no approval or transport.
    pub fn for_prepared(
        header: Header,
        admission: Admission,
        output: BodyRef,
        prepared: &pixh_provider::project_tool::ContinuationPreparation,
    ) -> Result<Self, Error> {
        if header.turn != admission.header.turn
            || prepared.initial_request_sha256() != header.turn.initial_request_sha256
            || prepared.call_sha256() != admission.call_sha256
            || prepared.output_sha256() != output.sha256
        {
            return Err(Error::Scope);
        }
        let mut value = Self {
            header,
            admission_sha256: admission.admission_sha256(),
            output,
            continuation_context_sha256: prepared.context_sha256(),
            continuation_request_sha256: prepared.request_sha256(),
            review_sha256: [0; 32],
        };
        value.review_sha256 = value.expected_review_sha256();
        Ok(value)
    }
    pub fn expected_review_sha256(self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"PIXH/product-project-tool-disclosure-review/v1\0");
        self.header.hash(&mut h);
        h.update(self.admission_sha256);
        self.output.hash(&mut h);
        h.update(self.continuation_context_sha256);
        h.update(self.continuation_request_sha256);
        h.finalize().into()
    }
    pub fn disclosure_sha256(self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"PIXH/product-project-tool-disclosure-admission/v1\0");
        h.update(self.expected_review_sha256());
        h.update(self.review_sha256);
        h.finalize().into()
    }
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Finish {
    pub header: Header,
    pub disclosure_sha256: [u8; 32],
    pub final_body: BodyRef,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseReason {
    DeniedBeforeAdmission,
    CancelledBeforeAdmission,
    // Only actual unique live owner may prove no local read occurred.
    LocalNotAttempted,
    LocalOutcomeUnknown,
    DisclosureDenied,
    GrantRevokedBeforeDisclosure,
    // This refers to the second POST only, never the known initial turn.
    ContinuationNotAttempted,
    ContinuationOutcomeUnknown,
    // Future exact startup cohort + separate host approval only; no replay
    // permit. The pure projection cannot authenticate that live host fact.
    PriorUnknown,
    // A separately recorded stop observation followed by exact owner stop
    // confirmation. It says nothing about prior remote effects.
    ObservedStopUnknown,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Close {
    pub header: Header,
    pub reason: CloseReason,
}
#[derive(Clone, Eq, PartialEq)]
pub enum Record {
    Requested(Requested),
    Admit(Admission),
    LocalResult(LocalResult),
    DisclosureArm(Disclosure),
    Finish(Finish),
    Close(Close),
}
impl Record {
    fn header(&self) -> Header {
        match self {
            Self::Requested(r) => r.header,
            Self::Admit(r) => r.header,
            Self::LocalResult(r) => r.header,
            Self::DisclosureArm(r) => r.header,
            Self::Finish(r) => r.header,
            Self::Close(r) => r.header,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Empty,
    Requested,
    Admitted,
    LocalReady,
    DisclosureArmed,
    Terminal,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Terminal {
    Completed(BodyRef),
    Closed(CloseReason),
}

/// One retained tool operation for an already admitted run. All fields are
/// private and created only by pure proposal/replay. No external effect,
/// native decision token, tool-read permit or provider continuation permit.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct Ledger {
    turn: Option<TurnIdentity>,
    call: Option<CallRecord>,
    admission: Option<Admission>,
    output: Option<BodyRef>,
    disclosure: Option<Disclosure>,
    terminal: Option<Terminal>,
    last_revision: Option<u64>,
}
impl Ledger {
    pub fn stage(&self) -> Stage {
        if self.terminal.is_some() {
            Stage::Terminal
        } else if self.disclosure.is_some() {
            Stage::DisclosureArmed
        } else if self.output.is_some() {
            Stage::LocalReady
        } else if self.admission.is_some() {
            Stage::Admitted
        } else if self.call.is_some() {
            Stage::Requested
        } else {
            Stage::Empty
        }
    }
    pub fn call(&self) -> Option<&CallRecord> {
        self.call.as_ref()
    }
    pub fn admission(&self) -> Option<Admission> {
        self.admission
    }
    pub fn output(&self) -> Option<BodyRef> {
        self.output
    }
    pub fn disclosure(&self) -> Option<Disclosure> {
        self.disclosure
    }
    pub fn terminal(&self) -> Option<Terminal> {
        self.terminal
    }
    pub fn turn(&self) -> Option<TurnIdentity> {
        self.turn
    }
    /// Historical journal proposal revision only; not a live lease proof.
    pub fn last_revision(&self) -> Option<u64> {
        self.last_revision
    }

    /// Dedicated prior-session closure before a tool response was recorded.
    /// The existing core arm is already ambiguous: no fabricated Requested
    /// fact and never a no-effect claim. Only a future exact startup cohort
    /// owner may authorize this proposal; no live evidence/permit here.
    pub fn close_prior_before_requested(
        &self,
        ctx: Context,
        header: Header,
    ) -> Result<Self, Error> {
        header.check(ctx, true)?;
        if self.stage() != Stage::Empty
            || self.turn.is_some()
            || self.last_revision.is_some()
            || self.call.is_some()
            || self.admission.is_some()
            || self.output.is_some()
            || self.disclosure.is_some()
            || self.terminal.is_some()
        {
            return Err(Error::Stage);
        }
        let mut next = self.clone();
        next.turn = Some(header.turn);
        next.terminal = Some(Terminal::Closed(CloseReason::PriorUnknown));
        next.last_revision = Some(ctx.revision);
        Ok(next)
    }

    /// Historical owner-stop closure after a durable cancel or revocation
    /// latch. The store must separately authenticate the observation chain;
    /// a core cancel flag cannot prove live worker exit or no remote effect.
    pub fn close_after_observed_stop(&self, ctx: Context, header: Header) -> Result<Self, Error> {
        header.check(ctx, true)?;
        if !ctx.run.cancel_requested || self.stage() == Stage::Terminal {
            return Err(Error::Stage);
        }
        let mut next = if self.stage() == Stage::Empty {
            self.close_prior_before_requested(ctx, header)?
        } else {
            if self.turn != Some(header.turn)
                || self.last_revision.is_none_or(|r| ctx.revision <= r)
            {
                return Err(Error::Stale);
            }
            self.clone()
        };
        next.terminal = Some(Terminal::Closed(CloseReason::ObservedStopUnknown));
        next.last_revision = Some(ctx.revision);
        Ok(next)
    }

    /// Same validator for actual future transaction and replay; source stays
    /// unchanged, proposal creates no authority. Actor must commit body,
    /// parent run and ledger together where required.
    pub fn propose(
        &self,
        ctx: Context,
        record: &Record,
        body: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let header = record.header();
        header.check(ctx, matches!(record, Record::Close(_)))?;
        if self.stage() == Stage::Terminal {
            return Err(Error::Closed);
        }
        if self.turn.is_some_and(|turn| turn != header.turn) {
            return Err(Error::Scope);
        }
        if self.last_revision.is_some_and(|r| ctx.revision <= r) {
            return Err(Error::Stale);
        }
        let mut next = self.clone();
        match record {
            Record::Requested(r) => {
                if self.stage() != Stage::Empty {
                    return Err(Error::Stage);
                }
                if body.is_some() {
                    return Err(Error::Body);
                }
                r.call.parsed()?;
                next.turn = Some(header.turn);
                next.call = Some(r.call.clone());
            }
            Record::Admit(r) => {
                if self.stage() != Stage::Requested {
                    return Err(Error::Stage);
                }
                if body.is_some() {
                    return Err(Error::Body);
                }
                let call = self.call.as_ref().ok_or(Error::Stage)?;
                if r.call_sha256 != call.wire_sha256 {
                    return Err(Error::Scope);
                }
                if !valid_grant(r.grant) || ctx.grant != Some(r.grant) {
                    return Err(Error::Grant);
                }
                if r.review_sha256 != r.expected_review_sha256() {
                    return Err(Error::Review);
                }
                next.admission = Some(*r);
            }
            Record::LocalResult(r) => {
                if self.stage() != Stage::Admitted {
                    return Err(Error::Stage);
                }
                let admission = self.admission.ok_or(Error::Stage)?;
                if r.admission_sha256 != admission.admission_sha256() {
                    return Err(Error::Scope);
                }
                if ctx.grant != Some(admission.grant) {
                    return Err(Error::Grant);
                }
                OutputBody::verify(self.call.as_ref().ok_or(Error::Stage)?.tool, r.output, body)?;
                next.output = Some(r.output);
            }
            Record::DisclosureArm(r) => {
                if self.stage() != Stage::LocalReady {
                    return Err(Error::Stage);
                }
                if body.is_some() {
                    return Err(Error::Body);
                }
                let admission = self.admission.ok_or(Error::Stage)?;
                if r.admission_sha256 != admission.admission_sha256()
                    || Some(r.output) != self.output
                    || !digest(r.continuation_context_sha256)
                    || !digest(r.continuation_request_sha256)
                    || r.continuation_request_sha256 == header.turn.initial_request_sha256
                {
                    return Err(Error::Scope);
                }
                if ctx.grant != Some(admission.grant) {
                    return Err(Error::Grant);
                }
                if r.review_sha256 != r.expected_review_sha256() {
                    return Err(Error::Review);
                }
                next.disclosure = Some(*r);
            }
            Record::Finish(r) => {
                if self.stage() != Stage::DisclosureArmed {
                    return Err(Error::Stage);
                }
                let disclosure = self.disclosure.ok_or(Error::Stage)?;
                if r.disclosure_sha256 != disclosure.disclosure_sha256() {
                    return Err(Error::Scope);
                }
                let bytes = r.final_body.verify(body, MAX_FINAL_BYTES)?;
                let text = std::str::from_utf8(bytes).map_err(|_| Error::Body)?;
                if text.trim().is_empty() || text.contains('\0') {
                    return Err(Error::Body);
                }
                // Actual final provider CompletionEvidence is authenticated
                // by actor ingress, not inferred from this hash/record.
                next.terminal = Some(Terminal::Completed(r.final_body));
            }
            Record::Close(r) => {
                if body.is_some() {
                    return Err(Error::Body);
                }
                let permitted = match r.reason {
                    CloseReason::DeniedBeforeAdmission => self.stage() == Stage::Requested,
                    CloseReason::CancelledBeforeAdmission => {
                        self.stage() == Stage::Requested && ctx.run.cancel_requested
                    }
                    CloseReason::LocalNotAttempted | CloseReason::LocalOutcomeUnknown => {
                        self.stage() == Stage::Admitted
                    }
                    CloseReason::DisclosureDenied => self.stage() == Stage::LocalReady,
                    CloseReason::GrantRevokedBeforeDisclosure => {
                        self.stage() == Stage::LocalReady
                            && self.admission.is_some_and(|a| ctx.grant != Some(a.grant))
                    }
                    CloseReason::ContinuationNotAttempted
                    | CloseReason::ContinuationOutcomeUnknown => {
                        self.stage() == Stage::DisclosureArmed
                    }
                    CloseReason::PriorUnknown => self.stage() != Stage::Empty,
                    CloseReason::ObservedStopUnknown => false,
                };
                if !permitted {
                    return Err(Error::Stage);
                }
                next.terminal = Some(Terminal::Closed(r.reason));
            }
        }
        next.last_revision = Some(ctx.revision);
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{Review, RunId, WorkspaceEpoch, WorkspaceId};
    use pixh_provider::project_tool::{ContinuationPreparation, InitialProjectRequest};
    use serde_json::json;

    fn initial() -> InitialProjectRequest {
        InitialProjectRequest::prepare(
            json!({"model":"fixture","stream":true,"n":1,
            "messages":[{"role":"user","content":"fixed synthetic task"}]}),
            [1; 32],
        )
        .unwrap()
    }
    fn context(initial: &InitialProjectRequest) -> Context {
        let key = RunKey {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(2).unwrap(),
            run: RunId::new(3).unwrap(),
        };
        let fence = DispatchFence::from_persisted(4).unwrap();
        let turn = TurnIdentity {
            key,
            fence,
            origin: Origin::Team {
                task: 7,
                member: 8,
                binding_revision: 3,
            },
            profile_id: 9,
            profile_revision: 2,
            selection_sha256: [2; 32],
            initial_request_sha256: initial.request_sha256(),
        };
        Context {
            revision: 10,
            turn,
            run: RunView {
                key,
                phase: RunPhase::DispatchUncertain,
                fence: Some(fence),
                cancel_requested: false,
                closed_by: None,
                result_id: None,
                review: Review::Unreviewed,
            },
            grant: Some(ProjectFact {
                grant_id: 17,
                revision: 1,
                scope_sha256: [3; 32],
            }),
        }
    }
    fn header(ctx: Context) -> Header {
        Header {
            expected_revision: ctx.revision,
            turn: ctx.turn,
        }
    }
    fn call() -> ParsedCall {
        ParsedCall::from_complete_fields(
            "fixture_call".into(),
            Tool::ReadText.name(),
            "{ \"components\": [\"docs\", \"fixture.txt\"] }".into(),
        )
        .unwrap()
    }
    fn requested(ctx: Context) -> Record {
        Record::Requested(Requested {
            header: header(ctx),
            call: CallRecord::from_parsed(&call()),
        })
    }
    fn admission(ctx: Context, call_sha256: [u8; 32]) -> Admission {
        let mut value = Admission {
            header: header(ctx),
            call_sha256,
            grant: ctx.grant.unwrap(),
            review_sha256: [0; 32],
        };
        value.review_sha256 = value.expected_review_sha256();
        value
    }
    fn advance(ctx: &mut Context) {
        ctx.revision += 1;
    }
    fn start(initial: &InitialProjectRequest) -> (Context, Ledger, Admission) {
        let mut ctx = context(initial);
        let requested = Ledger::default()
            .propose(ctx, &requested(ctx), None)
            .unwrap();
        advance(&mut ctx);
        let admission = admission(ctx, requested.call().unwrap().wire_sha256);
        let admitted = requested
            .propose(ctx, &Record::Admit(admission), None)
            .unwrap();
        advance(&mut ctx);
        (ctx, admitted, admission)
    }
    fn local_output() -> (Vec<u8>, BodyRef) {
        OutputBody::Text {
            bytes: 5,
            text: "hello".into(),
        }
        .encode(Tool::ReadText)
        .unwrap()
    }
    fn ready(initial: &InitialProjectRequest) -> (Context, Ledger, Admission, Vec<u8>, BodyRef) {
        let (mut ctx, admitted, admission) = start(initial);
        let (body, output) = local_output();
        let result = LocalResult {
            header: header(ctx),
            admission_sha256: admission.admission_sha256(),
            output,
        };
        let ready = admitted
            .propose(ctx, &Record::LocalResult(result), Some(&body))
            .unwrap();
        advance(&mut ctx);
        (ctx, ready, admission, body, output)
    }
    fn close(ctx: Context, ledger: &Ledger, reason: CloseReason) -> Result<Ledger, Error> {
        ledger.propose(
            ctx,
            &Record::Close(Close {
                header: header(ctx),
                reason,
            }),
            None,
        )
    }

    #[test]
    fn prior_before_request_closes_only_exact_armed_empty_without_fabricating_call() {
        let initial = initial();
        let ctx = context(&initial);
        let empty = Ledger::default();
        let done = empty
            .close_prior_before_requested(ctx, header(ctx))
            .unwrap();
        assert_eq!(empty.stage(), Stage::Empty);
        assert_eq!(done.stage(), Stage::Terminal);
        assert_eq!(
            done.terminal(),
            Some(Terminal::Closed(CloseReason::PriorUnknown))
        );
        assert_eq!(done.turn(), Some(ctx.turn));
        assert_eq!(done.last_revision(), Some(ctx.revision));
        assert!(done.call().is_none() && done.admission().is_none() && done.output().is_none());
        assert!(done.close_prior_before_requested(ctx, header(ctx)).is_err());
        let already = empty.propose(ctx, &requested(ctx), None).unwrap();
        assert!(
            already
                .close_prior_before_requested(ctx, header(ctx))
                .is_err()
        );
        let mut queued = ctx;
        queued.run.phase = RunPhase::Queued;
        queued.run.fence = None;
        assert!(
            empty
                .close_prior_before_requested(queued, header(ctx))
                .is_err()
        );
        let mut stale = ctx;
        stale.revision += 1;
        assert!(
            empty
                .close_prior_before_requested(stale, header(ctx))
                .is_err()
        );
        let mut wrong = ctx;
        wrong.run.fence = DispatchFence::from_persisted(5);
        assert!(
            empty
                .close_prior_before_requested(wrong, header(ctx))
                .is_err()
        );
    }

    #[test]
    fn observed_stop_requires_exact_core_latch_and_never_fabricates_requested() {
        let initial = initial();
        let mut ctx = context(&initial);
        let empty = Ledger::default();
        assert!(empty.close_after_observed_stop(ctx, header(ctx)).is_err());
        let requested = empty.propose(ctx, &requested(ctx), None).unwrap();
        advance(&mut ctx);
        assert!(
            requested
                .close_after_observed_stop(ctx, header(ctx))
                .is_err()
        );
        ctx.run.cancel_requested = true;
        for prior in [&empty, &requested] {
            let closed = prior.close_after_observed_stop(ctx, header(ctx)).unwrap();
            assert_eq!(
                closed.terminal(),
                Some(Terminal::Closed(CloseReason::ObservedStopUnknown))
            );
            assert!(closed.call() == prior.call());
            assert!(closed.admission() == prior.admission());
            assert_eq!(closed.output(), prior.output());
            assert!(closed.close_after_observed_stop(ctx, header(ctx)).is_err());
            assert!(
                prior
                    .propose(
                        ctx,
                        &Record::Close(Close {
                            header: header(ctx),
                            reason: CloseReason::ObservedStopUnknown
                        }),
                        None
                    )
                    .is_err()
            );
            let mut foreign = ctx;
            foreign.run.fence = DispatchFence::from_persisted(99);
            assert!(
                prior
                    .close_after_observed_stop(foreign, header(ctx))
                    .is_err()
            );
        }
        let prior = empty
            .close_prior_before_requested(ctx, header(ctx))
            .unwrap();
        assert_eq!(
            prior.terminal(),
            Some(Terminal::Closed(CloseReason::PriorUnknown))
        );
        assert!(prior.call().is_none());
    }

    #[test]
    fn pure_exact_one_tool_and_continuation_projection_never_returns_effect() {
        let initial = initial();
        let mut ctx = context(&initial);
        let empty = Ledger::default();
        let record = requested(ctx);
        let requested = empty.propose(ctx, &record, None).unwrap();
        assert_eq!(empty.stage(), Stage::Empty);
        assert_eq!(requested.stage(), Stage::Requested);
        assert!(requested.admission().is_none() && requested.output().is_none());
        assert!(requested.propose(ctx, &record, None).is_err());
        assert_eq!(
            empty
                .propose(ctx, &record, None)
                .unwrap()
                .call()
                .unwrap()
                .wire_sha256,
            requested.call().unwrap().wire_sha256
        );

        advance(&mut ctx);
        let admission = admission(ctx, requested.call().unwrap().wire_sha256);
        let admitted = requested
            .propose(ctx, &Record::Admit(admission), None)
            .unwrap();
        assert_eq!(admitted.stage(), Stage::Admitted);
        assert!(admitted.output().is_none() && admitted.disclosure().is_none());
        advance(&mut ctx);
        let (body, output) = local_output();
        let result = LocalResult {
            header: header(ctx),
            admission_sha256: admission.admission_sha256(),
            output,
        };
        let ready = admitted
            .propose(ctx, &Record::LocalResult(result), Some(&body))
            .unwrap();
        assert_eq!(ready.stage(), Stage::LocalReady);
        assert_eq!(ready.output(), Some(output));
        assert!(ready.terminal().is_none() && ready.disclosure().is_none());

        advance(&mut ctx);
        let parsed = ready.call().unwrap().parsed().unwrap();
        let prepared =
            ContinuationPreparation::prepare(&initial, &parsed, &body, output.sha256).unwrap();
        let disclosure =
            Disclosure::for_prepared(header(ctx), admission, output, &prepared).unwrap();
        let armed = ready
            .propose(ctx, &Record::DisclosureArm(disclosure), None)
            .unwrap();
        assert_eq!(armed.stage(), Stage::DisclosureArmed);
        assert_eq!(
            disclosure.continuation_request_sha256,
            prepared.request_sha256()
        );
        assert!(armed.terminal().is_none());
        advance(&mut ctx);
        let final_text = b"actual synthetic final answer";
        let final_body = BodyRef::from_bytes(final_text).unwrap();
        let finish = Finish {
            header: header(ctx),
            disclosure_sha256: disclosure.disclosure_sha256(),
            final_body,
        };
        let done = armed
            .propose(ctx, &Record::Finish(finish), Some(final_text))
            .unwrap();
        assert_eq!(done.stage(), Stage::Terminal);
        assert_eq!(done.terminal(), Some(Terminal::Completed(final_body)));
        assert_eq!(done.output(), Some(output));
        assert_eq!(
            done.propose(ctx, &Record::Finish(finish), Some(final_text))
                .err(),
            Some(Error::Closed)
        );
        advance(&mut ctx);
        assert_eq!(
            done.propose(
                ctx,
                &Record::Requested(Requested {
                    header: header(ctx),
                    call: CallRecord::from_parsed(&call())
                }),
                None
            )
            .err(),
            Some(Error::Closed)
        );
        // Pure replay equality, no returned intent or execution permit.
        assert!(
            armed
                .propose(
                    Context {
                        revision: finish.header.expected_revision,
                        ..ctx
                    },
                    &Record::Finish(finish),
                    Some(final_text)
                )
                .unwrap()
                == done
        );
    }

    #[test]
    fn refuses_stale_foreign_run_grant_forged_review_and_unsupported_chat() {
        let initial = initial();
        let mut ctx = context(&initial);
        let request = requested(ctx);
        assert_eq!(
            Ledger::default()
                .propose(
                    Context {
                        revision: 11,
                        ..ctx
                    },
                    &request,
                    None
                )
                .err(),
            Some(Error::Stale)
        );
        let mut wrong = ctx;
        wrong.run.fence = DispatchFence::from_persisted(5);
        assert_eq!(
            Ledger::default().propose(wrong, &request, None).err(),
            Some(Error::Scope)
        );
        wrong = ctx;
        wrong.run.phase = RunPhase::Running;
        assert_eq!(
            Ledger::default().propose(wrong, &request, None).err(),
            Some(Error::Scope)
        );
        wrong = ctx;
        wrong.run.cancel_requested = true;
        assert_eq!(
            Ledger::default().propose(wrong, &request, None).err(),
            Some(Error::Scope)
        );
        wrong = ctx;
        wrong.turn.origin = Origin::Chat { user_message: 4 };
        assert_eq!(
            Ledger::default()
                .propose(wrong, &requested(wrong), None)
                .err(),
            Some(Error::UnsupportedOrigin)
        );
        let mut invalid = CallRecord::from_parsed(&call());
        invalid.raw_arguments = "{\"components\":[\"other.txt\"]}".into();
        assert_eq!(
            Ledger::default()
                .propose(
                    ctx,
                    &Record::Requested(Requested {
                        header: header(ctx),
                        call: invalid
                    }),
                    None
                )
                .err(),
            Some(Error::Invalid)
        );
        let requested = Ledger::default().propose(ctx, &request, None).unwrap();
        advance(&mut ctx);
        let admission = admission(ctx, requested.call().unwrap().wire_sha256);
        assert_eq!(
            requested
                .propose(
                    Context { grant: None, ..ctx },
                    &Record::Admit(admission),
                    None
                )
                .err(),
            Some(Error::Grant)
        );
        let mut foreign = ctx.grant.unwrap();
        foreign.grant_id += 1;
        assert_eq!(
            requested
                .propose(
                    Context {
                        grant: Some(foreign),
                        ..ctx
                    },
                    &Record::Admit(admission),
                    None
                )
                .err(),
            Some(Error::Grant)
        );
        let mut forged = admission;
        forged.review_sha256 = [9; 32];
        assert_eq!(
            requested.propose(ctx, &Record::Admit(forged), None).err(),
            Some(Error::Review)
        );
        let mut forged = admission;
        forged.call_sha256 = [7; 32];
        forged.review_sha256 = forged.expected_review_sha256();
        assert_eq!(
            requested.propose(ctx, &Record::Admit(forged), None).err(),
            Some(Error::Scope)
        );
        assert!(
            requested
                .propose(ctx, &Record::Admit(admission), Some(b"not allowed"))
                .is_err()
        );
    }

    #[test]
    fn refuses_bad_local_body_duplicate_disclosure_and_unbound_preparation() {
        let initial = initial();
        let (mut ctx, admitted, admission) = start(&initial);
        let (body, output) = local_output();
        let result = LocalResult {
            header: header(ctx),
            admission_sha256: admission.admission_sha256(),
            output,
        };
        assert_eq!(
            admitted
                .propose(ctx, &Record::LocalResult(result), None)
                .err(),
            Some(Error::Body)
        );
        assert_eq!(
            admitted
                .propose(
                    Context { grant: None, ..ctx },
                    &Record::LocalResult(result),
                    Some(&body)
                )
                .err(),
            Some(Error::Grant)
        );
        assert_eq!(
            admitted
                .propose(ctx, &Record::LocalResult(result), Some(b"forged"))
                .err(),
            Some(Error::Body)
        );
        for malformed in [
            b"{\"kind\":\"text\",\"bytes\":9,\"text\":\"hello\"}".as_slice(),
            b"{\"bytes\":5,\"kind\":\"text\",\"text\":\"hello\",\"text\":\"other\"}",
            b"{\"entries\":[],\"excluded\":0,\"kind\":\"directory\"}",
        ] {
            let reference = BodyRef::from_bytes(malformed).unwrap();
            assert!(
                admitted
                    .propose(
                        ctx,
                        &Record::LocalResult(LocalResult {
                            output: reference,
                            ..result
                        }),
                        Some(malformed)
                    )
                    .is_err()
            );
        }
        let ready = admitted
            .propose(ctx, &Record::LocalResult(result), Some(&body))
            .unwrap();
        advance(&mut ctx);
        let prepared =
            ContinuationPreparation::prepare(&initial, &call(), &body, output.sha256).unwrap();
        let disclosure =
            Disclosure::for_prepared(header(ctx), admission, output, &prepared).unwrap();
        let other_call = ParsedCall::from_complete_fields(
            "other".into(),
            Tool::ReadText.name(),
            call().raw_arguments().to_owned(),
        )
        .unwrap();
        let wrong =
            ContinuationPreparation::prepare(&initial, &other_call, &body, output.sha256).unwrap();
        assert!(Disclosure::for_prepared(header(ctx), admission, output, &wrong).is_err());
        let mut forged = disclosure;
        forged.review_sha256 = [8; 32];
        assert_eq!(
            ready
                .propose(ctx, &Record::DisclosureArm(forged), None)
                .err(),
            Some(Error::Review)
        );
        assert_eq!(
            ready
                .propose(
                    Context { grant: None, ..ctx },
                    &Record::DisclosureArm(disclosure),
                    None
                )
                .err(),
            Some(Error::Grant)
        );
        let armed = ready
            .propose(ctx, &Record::DisclosureArm(disclosure), None)
            .unwrap();
        advance(&mut ctx);
        assert_eq!(
            armed
                .propose(
                    ctx,
                    &Record::DisclosureArm(Disclosure {
                        header: header(ctx),
                        ..disclosure
                    }),
                    None
                )
                .err(),
            Some(Error::Stage)
        );
        let body_ref = BodyRef::from_bytes(b"result").unwrap();
        let finish = Finish {
            header: header(ctx),
            disclosure_sha256: [9; 32],
            final_body: body_ref,
        };
        assert_eq!(
            armed
                .propose(ctx, &Record::Finish(finish), Some(b"result"))
                .err(),
            Some(Error::Scope)
        );
        let mut actual = finish;
        actual.disclosure_sha256 = disclosure.disclosure_sha256();
        let mut cancelled = ctx;
        cancelled.run.cancel_requested = true;
        assert_eq!(
            armed
                .propose(cancelled, &Record::Finish(actual), Some(b"result"))
                .err(),
            Some(Error::Scope)
        );
    }

    #[test]
    fn explicit_non_success_and_prior_closure_never_reauthorize() {
        let initial = initial();
        let mut ctx = context(&initial);
        let requested = Ledger::default()
            .propose(ctx, &requested(ctx), None)
            .unwrap();
        advance(&mut ctx);
        let denied = close(ctx, &requested, CloseReason::DeniedBeforeAdmission).unwrap();
        assert_eq!(
            denied.terminal(),
            Some(Terminal::Closed(CloseReason::DeniedBeforeAdmission))
        );
        assert!(denied.output().is_none());
        assert!(close(ctx, &denied, CloseReason::PriorUnknown).is_err());
        assert!(close(ctx, &requested, CloseReason::CancelledBeforeAdmission).is_err());
        let mut cancelled = ctx;
        cancelled.run.cancel_requested = true;
        assert!(close(cancelled, &requested, CloseReason::CancelledBeforeAdmission).is_ok());
        let admission = admission(ctx, requested.call().unwrap().wire_sha256);
        let admitted = requested
            .propose(ctx, &Record::Admit(admission), None)
            .unwrap();
        advance(&mut ctx);
        for reason in [
            CloseReason::LocalNotAttempted,
            CloseReason::LocalOutcomeUnknown,
            CloseReason::PriorUnknown,
        ] {
            let closed = close(ctx, &admitted, reason).unwrap();
            assert_eq!(closed.terminal(), Some(Terminal::Closed(reason)));
            assert!(closed.output().is_none());
            assert!(
                closed
                    .propose(ctx, &Record::Admit(admission), None)
                    .is_err()
            );
        }
        let (ctx, ready, admission, body, output) = ready(&initial);
        let denied = close(ctx, &ready, CloseReason::DisclosureDenied).unwrap();
        assert_eq!(denied.output(), Some(output));
        assert!(denied.disclosure().is_none());
        assert!(close(ctx, &ready, CloseReason::GrantRevokedBeforeDisclosure).is_err());
        let revoked = close(
            Context { grant: None, ..ctx },
            &ready,
            CloseReason::GrantRevokedBeforeDisclosure,
        )
        .unwrap();
        assert_eq!(
            revoked.terminal(),
            Some(Terminal::Closed(CloseReason::GrantRevokedBeforeDisclosure))
        );
        let prepared =
            ContinuationPreparation::prepare(&initial, &call(), &body, output.sha256).unwrap();
        let disclosure =
            Disclosure::for_prepared(header(ctx), admission, output, &prepared).unwrap();
        let armed = ready
            .propose(ctx, &Record::DisclosureArm(disclosure), None)
            .unwrap();
        let next = Context {
            revision: ctx.revision + 1,
            ..ctx
        };
        for reason in [
            CloseReason::ContinuationNotAttempted,
            CloseReason::ContinuationOutcomeUnknown,
            CloseReason::PriorUnknown,
        ] {
            let closed = close(next, &armed, reason).unwrap();
            assert_eq!(closed.terminal(), Some(Terminal::Closed(reason)));
            assert_eq!(closed.output(), Some(output));
        }
    }

    #[test]
    fn bounded_canonical_project_listing_rejects_alias_and_shape() {
        let entry = DirectoryEntry {
            name: "fixture.txt".into(),
            kind: EntryKind::File,
            bytes: Some(5),
        };
        let list = OutputBody::Directory {
            entries: vec![entry.clone()],
            excluded: 0,
        };
        let (body, reference) = list.encode(Tool::ListDirectory).unwrap();
        OutputBody::verify(Tool::ListDirectory, reference, Some(&body)).unwrap();
        assert!(list.encode(Tool::ReadText).is_err());
        let bad = OutputBody::Directory {
            entries: vec![entry.clone(), entry.clone()],
            excluded: 0,
        };
        assert!(bad.encode(Tool::ListDirectory).is_err());
        let mut wrong = entry.clone();
        wrong.name = "../escape".into();
        assert!(
            OutputBody::Directory {
                entries: vec![wrong],
                excluded: 0
            }
            .encode(Tool::ListDirectory)
            .is_err()
        );
        let mut wrong = entry;
        wrong.kind = EntryKind::Directory;
        assert!(
            OutputBody::Directory {
                entries: vec![wrong],
                excluded: 0
            }
            .encode(Tool::ListDirectory)
            .is_err()
        );
        let text = OutputBody::Text {
            bytes: MAX_PROJECT_TOOL_OUTPUT_BYTES as u32,
            text: "x".repeat(MAX_PROJECT_TOOL_OUTPUT_BYTES),
        };
        assert!(text.encode(Tool::ReadText).is_err());
    }
}
