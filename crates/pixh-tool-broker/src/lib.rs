//! Original fixture-only tool broker. No filesystem, process, network,
//! renderer IPC, provider integration or durable admission. The owner is a
//! trusted Rust caller, not a substitute for actual native human consent.
//! Production effectful tools must not use this in-memory receipt as a
//! durable authorization or reconstructed dispatch authority.
pub mod durable;
#[cfg(feature = "project-tool-protocol")]
pub mod project_protocol;
pub mod workspace_tools;

use pixh_core::{DispatchFence, RunKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const TOOL_NAME: &str = "fixture_metadata";
pub const MAX_CALL_BYTES: usize = 4096;
pub const MAX_ARGUMENT_BYTES: usize = 512;
pub const MAX_OUTPUT_BYTES: usize = 2048;
pub const MAX_CALLS_PER_SESSION: usize = 128;
const MAX_REVISION: u64 = 9_007_199_254_740_991;
const REVIEW_TTL: Duration = Duration::from_secs(30);
const EXECUTION_BUDGET: Duration = Duration::from_millis(100);
const SCHEMA: &str = r#"{"type":"object","properties":{"field":{"type":"string","enum":["name","summary","record_count"]}},"required":["field"],"additionalProperties":false}"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolDescriptor {
    pub name: &'static str,
    pub input_schema: &'static str,
    pub read_only: bool,
    pub max_output_bytes: usize,
}

pub fn known_tools() -> &'static [ToolDescriptor] {
    &[ToolDescriptor {
        name: TOOL_NAME,
        input_schema: SCHEMA,
        read_only: true,
        max_output_bytes: MAX_OUTPUT_BYTES,
    }]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidCall,
    UnknownTool,
    InvalidArguments,
    InvalidFixture,
    InvalidScope,
    Unauthorized,
    UntrustedProject,
    StaleScope,
    Replay,
    Capacity,
    Busy,
    NoPending,
    ReviewMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Name,
    Summary,
    RecordCount,
}
impl Field {
    fn wire(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Summary => "summary",
            Self::RecordCount => "record_count",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCall {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    function: WireFunction,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFunction {
    name: String,
    arguments: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    field: Field,
}

/// One complete provider-style call object. Not a streaming delta parser.
/// Exact wire bytes, including arguments string, are SHA-256 bound.
pub struct ParsedCall {
    id: String,
    field: Field,
    request_sha256: [u8; 32],
}
impl ParsedCall {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn field(&self) -> Field {
        self.field
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
}

fn opaque_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn parse_complete_call(bytes: &[u8]) -> Result<ParsedCall, Error> {
    if bytes.is_empty() || bytes.len() > MAX_CALL_BYTES {
        return Err(Error::InvalidCall);
    }
    // Derived struct deserialization rejects duplicate and unknown members;
    // do not first parse into a Value that could collapse duplicate keys.
    let wire: WireCall = serde_json::from_slice(bytes).map_err(|_| Error::InvalidCall)?;
    if wire.kind != "function" || !opaque_id(&wire.id) {
        return Err(Error::InvalidCall);
    }
    if wire.function.name != TOOL_NAME {
        return Err(Error::UnknownTool);
    }
    if wire.function.arguments.is_empty() || wire.function.arguments.len() > MAX_ARGUMENT_BYTES {
        return Err(Error::InvalidArguments);
    }
    let args: Arguments =
        serde_json::from_str(&wire.function.arguments).map_err(|_| Error::InvalidArguments)?;
    Ok(ParsedCall {
        id: wire.id,
        field: args.field,
        request_sha256: Sha256::digest(bytes).into(),
    })
}

/// Scope is obtained by the future native host from the existing durable
/// run/fence/catalog revision and a separate project grant revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub key: RunKey,
    pub fence: DispatchFence,
    pub catalog_revision: u64,
    pub project_revision: u64,
}
impl Scope {
    fn valid(self) -> bool {
        (1..=MAX_REVISION).contains(&self.catalog_revision)
            && (1..=MAX_REVISION).contains(&self.project_revision)
    }
}

/// Actual in-memory fixture data; no path or OS/file handle. The tool
/// reads exactly one validated field from these immutable bytes.
pub struct FixtureMetadata {
    name: String,
    summary: String,
    record_count: u32,
}
impl FixtureMetadata {
    pub fn new(name: String, summary: String, record_count: u32) -> Result<Self, Error> {
        fn valid(value: &str, limit: usize) -> bool {
            !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
        }
        if !valid(&name, 128) || !valid(&summary, 1024) || record_count > 1_000_000 {
            return Err(Error::InvalidFixture);
        }
        let fixture = Self {
            name,
            summary,
            record_count,
        };
        // Validate the encoded upper bound, not just raw UTF-8 length:
        // quotes and backslashes grow when escaped in JSON.
        for field in [Field::Name, Field::Summary, Field::RecordCount] {
            fixture.read(field)?;
        }
        Ok(fixture)
    }

    /// Public immutable fixture identity, not a grant or effect receipt.
    pub fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"PIXH/fixture-metadata/v1\0");
        frame(&mut hash, self.name.as_bytes());
        frame(&mut hash, self.summary.as_bytes());
        hash.update(self.record_count.to_le_bytes());
        hash.finalize().into()
    }

    fn read(&self, field: Field) -> Result<Vec<u8>, Error> {
        let value = match field {
            Field::Name => serde_json::json!({"field":"name","value":self.name}),
            Field::Summary => serde_json::json!({"field":"summary","value":self.summary}),
            Field::RecordCount => {
                serde_json::json!({"field":"record_count","value":self.record_count})
            }
        };
        let encoded = serde_json::to_vec(&value).map_err(|_| Error::InvalidFixture)?;
        if encoded.len() > MAX_OUTPUT_BYTES {
            return Err(Error::InvalidFixture);
        }
        Ok(encoded)
    }
}

fn frame(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn review_digest(
    scope: Scope,
    generation: u64,
    fixture_digest: &[u8; 32],
    call: &ParsedCall,
) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"PIXH/private-tool-review/v1\0");
    for n in [
        scope.key.workspace.get(),
        scope.key.epoch.get(),
        scope.key.run.get(),
        scope.fence.get(),
        scope.catalog_revision,
        scope.project_revision,
        generation,
    ] {
        hash.update(n.to_le_bytes());
    }
    hash.update(fixture_digest);
    frame(&mut hash, TOOL_NAME.as_bytes());
    frame(&mut hash, call.id.as_bytes());
    frame(&mut hash, call.field.wire().as_bytes());
    hash.update(call.request_sha256);
    hash.finalize().into()
}

/// Native human decision is attested by the trusted fixture owner. This
/// crate does not provide real OS consent or validate a user identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostDecision {
    Approve,
    Deny,
}

/// Non-serializable, non-clone trusted owner minted only with a private
/// fixture broker. Production must retain this custody in native code.
pub struct FixtureOwner {
    identity: Arc<()>,
}

/// Exact project/run grant in one broker generation. Non-clone,
/// non-serializable; cannot be forged by parsing a model/renderer message.
pub struct ProjectGrant {
    identity: Arc<()>,
    scope: Scope,
    generation: u64,
    fixture_digest: [u8; 32],
}

/// Bounded review display: no arbitrary command, path, secret or raw input.
pub struct ReviewView {
    identity: Arc<()>,
    scope: Scope,
    call_id: String,
    field: Field,
    request_sha256: [u8; 32],
    review_sha256: [u8; 32],
    fixture_digest: [u8; 32],
    generation: u64,
}
impl ReviewView {
    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn call_id(&self) -> &str {
        &self.call_id
    }
    pub fn tool(&self) -> &'static str {
        TOOL_NAME
    }
    pub fn field(&self) -> Field {
        self.field
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
    pub fn review_sha256(&self) -> [u8; 32] {
        self.review_sha256
    }
    pub fn fixture_digest(&self) -> [u8; 32] {
        self.fixture_digest
    }
}

/// One-shot, move-only approval, bound to exact staged review and owner.
/// Only a trusted in-process host may attest a real user decision; current
/// fixture tests use synthetic decisions and make no user-consent claim.
pub struct CallApproval {
    identity: Arc<()>,
    scope: Scope,
    call_id: String,
    review_sha256: [u8; 32],
    generation: u64,
    decision: HostDecision,
}
impl FixtureOwner {
    pub fn attest_fixture_decision(
        &self,
        view: &ReviewView,
        decision: HostDecision,
    ) -> Result<CallApproval, Error> {
        if !Arc::ptr_eq(&self.identity, &view.identity) {
            return Err(Error::Unauthorized);
        }
        Ok(CallApproval {
            identity: Arc::clone(&self.identity),
            scope: view.scope,
            call_id: view.call_id.clone(),
            review_sha256: view.review_sha256,
            generation: view.generation,
            decision,
        })
    }
}

/// Trusted cancellation handle for exactly one staged call. It grants no
/// authorization or execution. Can latch from another thread.
pub struct CancelHandle {
    flag: Arc<AtomicBool>,
}
impl CancelHandle {
    pub fn request_cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }
}

struct Pending {
    call: ParsedCall,
    review_sha256: [u8; 32],
    generation: u64,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoEffectReason {
    Denied,
    Cancelled,
    Expired,
    StaleScope,
    Revoked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownReason {
    CancelledAfterStart,
    DeadlineAfterStart,
    LocalReadFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallState {
    Staged,
    Started,
    Completed,
    NotAttempted(NoEffectReason),
    OutcomeUnknown(UnknownReason),
}
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed {
        actual_json: Vec<u8>,
        output_sha256: [u8; 32],
    },
    NotAttempted(NoEffectReason),
    OutcomeUnknown(UnknownReason),
}
#[derive(Debug, PartialEq, Eq)]
pub struct Receipt {
    pub scope: Scope,
    pub call_id: String,
    pub request_sha256: [u8; 32],
    pub review_sha256: [u8; 32],
    pub outcome: Outcome,
}

/// Single private fixture owner. State is deliberately in-memory only;
/// restart cannot prove non-effect or authorize re-execution. Durable
/// production tool admission must be integrated with pixh-store first.
pub struct FixtureBroker {
    identity: Arc<()>,
    scope: Scope,
    fixture: FixtureMetadata,
    fixture_digest: [u8; 32],
    generation: u64,
    trusted: bool,
    pending: Option<Pending>,
    seen: BTreeMap<String, CallState>,
    executed: usize,
}
impl FixtureBroker {
    pub fn open(scope: Scope, fixture: FixtureMetadata) -> Result<(Self, FixtureOwner), Error> {
        if !scope.valid() {
            return Err(Error::InvalidScope);
        }
        let identity = Arc::new(());
        let fixture_digest = fixture.digest();
        Ok((
            Self {
                identity: Arc::clone(&identity),
                scope,
                fixture,
                fixture_digest,
                generation: 0,
                trusted: false,
                pending: None,
                seen: BTreeMap::new(),
                executed: 0,
            },
            FixtureOwner { identity },
        ))
    }

    fn owner(&self, owner: &FixtureOwner) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.identity, &owner.identity) {
            Err(Error::Unauthorized)
        } else {
            Ok(())
        }
    }

    /// Explicit fresh project-trust grant. No implicit trust because a
    /// project is local, blank, selected or previously opened. The scope
    /// also pins this fixture run and fence (deliberately narrower than a
    /// future persistent project grant).
    pub fn grant_project(
        &mut self,
        owner: &FixtureOwner,
        current: Scope,
        decision: HostDecision,
    ) -> Result<ProjectGrant, Error> {
        self.owner(owner)?;
        if current != self.scope || !current.valid() {
            return Err(Error::StaleScope);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if decision != HostDecision::Approve {
            self.trusted = false;
            return Err(Error::UntrustedProject);
        }
        self.generation = self.generation.checked_add(1).ok_or(Error::Capacity)?;
        self.trusted = true;
        Ok(ProjectGrant {
            identity: Arc::clone(&self.identity),
            scope: self.scope,
            generation: self.generation,
            fixture_digest: self.fixture_digest,
        })
    }

    pub fn revoke_project(&mut self, owner: &FixtureOwner) -> Result<(), Error> {
        self.owner(owner)?;
        self.trusted = false;
        Ok(())
    }

    fn grant_matches(&self, grant: &ProjectGrant) -> bool {
        self.trusted
            && Arc::ptr_eq(&self.identity, &grant.identity)
            && grant.scope == self.scope
            && grant.generation == self.generation
            && grant.fixture_digest == self.fixture_digest
    }

    pub fn state(&self, owner: &FixtureOwner, call_id: &str) -> Result<Option<CallState>, Error> {
        self.owner(owner)?;
        Ok(self.seen.get(call_id).copied())
    }

    /// Actual fixture field-read attempts; not a provider or OS action count.
    pub fn fixture_read_count(&self, owner: &FixtureOwner) -> Result<usize, Error> {
        self.owner(owner)?;
        Ok(self.executed)
    }

    pub fn stage(
        &mut self,
        owner: &FixtureOwner,
        grant: &ProjectGrant,
        current: Scope,
        call: ParsedCall,
    ) -> Result<(ReviewView, CancelHandle), Error> {
        self.stage_at(owner, grant, current, call, Instant::now())
    }

    fn stage_at(
        &mut self,
        owner: &FixtureOwner,
        grant: &ProjectGrant,
        current: Scope,
        call: ParsedCall,
        now: Instant,
    ) -> Result<(ReviewView, CancelHandle), Error> {
        self.owner(owner)?;
        if current != self.scope {
            return Err(Error::StaleScope);
        }
        if !self.grant_matches(grant) {
            return Err(Error::UntrustedProject);
        }
        if self.seen.contains_key(&call.id) {
            return Err(Error::Replay);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if self.seen.len() >= MAX_CALLS_PER_SESSION {
            return Err(Error::Capacity);
        }
        let deadline = now.checked_add(REVIEW_TTL).ok_or(Error::Capacity)?;
        let review_sha256 = review_digest(self.scope, self.generation, &self.fixture_digest, &call);
        let view = ReviewView {
            identity: Arc::clone(&self.identity),
            scope: self.scope,
            call_id: call.id.clone(),
            field: call.field,
            request_sha256: call.request_sha256,
            review_sha256,
            fixture_digest: self.fixture_digest,
            generation: self.generation,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.seen.insert(call.id.clone(), CallState::Staged);
        self.pending = Some(Pending {
            call,
            review_sha256,
            generation: self.generation,
            deadline,
            cancel: Arc::clone(&cancel),
        });
        Ok((view, CancelHandle { flag: cancel }))
    }

    /// Explicit abandonment of a review without any effect. Consumes the
    /// exact staged call ID; late approval is refused, never reconstructed.
    pub fn abandon(&mut self, owner: &FixtureOwner, view: &ReviewView) -> Result<Receipt, Error> {
        self.owner(owner)?;
        let pending = self.pending.as_ref().ok_or(Error::NoPending)?;
        if !Arc::ptr_eq(&self.identity, &view.identity)
            || pending.call.id != view.call_id
            || pending.review_sha256 != view.review_sha256
        {
            return Err(Error::ReviewMismatch);
        }
        let pending = self.pending.take().ok_or(Error::NoPending)?;
        Ok(self.terminal(pending, Outcome::NotAttempted(NoEffectReason::Cancelled)))
    }

    pub fn execute(
        &mut self,
        owner: &FixtureOwner,
        grant: &ProjectGrant,
        current: Scope,
        approval: CallApproval,
    ) -> Result<Receipt, Error> {
        self.execute_inner(owner, grant, current, approval, Instant::now, || {})
    }

    fn execute_inner(
        &mut self,
        owner: &FixtureOwner,
        grant: &ProjectGrant,
        current: Scope,
        approval: CallApproval,
        mut now: impl FnMut() -> Instant,
        after_read: impl FnOnce(),
    ) -> Result<Receipt, Error> {
        self.owner(owner)?;
        let pending = self.pending.as_ref().ok_or(Error::NoPending)?;
        if !Arc::ptr_eq(&self.identity, &approval.identity)
            || approval.scope != self.scope
            || approval.call_id != pending.call.id
            || approval.review_sha256 != pending.review_sha256
            || approval.generation != pending.generation
        {
            return Err(Error::ReviewMismatch);
        }
        let pending = self.pending.take().ok_or(Error::NoPending)?;
        let no_effect = if current != self.scope {
            Some(NoEffectReason::StaleScope)
        } else if !self.grant_matches(grant) || pending.generation != self.generation {
            Some(NoEffectReason::Revoked)
        } else if pending.cancel.load(Ordering::Acquire) {
            Some(NoEffectReason::Cancelled)
        } else if now() >= pending.deadline {
            Some(NoEffectReason::Expired)
        } else if approval.decision != HostDecision::Approve {
            Some(NoEffectReason::Denied)
        } else {
            None
        };
        if let Some(reason) = no_effect {
            return Ok(self.terminal(pending, Outcome::NotAttempted(reason)));
        }
        let started = now();
        let Some(deadline) = started.checked_add(EXECUTION_BUDGET) else {
            return Ok(self.terminal(pending, Outcome::NotAttempted(NoEffectReason::Expired)));
        };
        // A late cancellation observed before the actual read is no effect.
        if pending.cancel.load(Ordering::Acquire) {
            return Ok(self.terminal(pending, Outcome::NotAttempted(NoEffectReason::Cancelled)));
        }
        if started >= pending.deadline {
            return Ok(self.terminal(pending, Outcome::NotAttempted(NoEffectReason::Expired)));
        }
        self.seen
            .insert(pending.call.id.clone(), CallState::Started);
        // Constant bounded in-memory operation, no arbitrary callback or
        // blocking external tool. Production timeouts need a real isolated
        // worker supervisor; this synchronous fixture cannot grant that.
        self.executed += 1;
        let read = self.fixture.read(pending.call.field);
        after_read();
        let outcome = if pending.cancel.load(Ordering::Acquire) {
            Outcome::OutcomeUnknown(UnknownReason::CancelledAfterStart)
        } else if now() >= deadline {
            Outcome::OutcomeUnknown(UnknownReason::DeadlineAfterStart)
        } else {
            match read {
                Ok(actual_json) => Outcome::Completed {
                    output_sha256: Sha256::digest(&actual_json).into(),
                    actual_json,
                },
                Err(_) => Outcome::OutcomeUnknown(UnknownReason::LocalReadFailure),
            }
        };
        Ok(self.terminal(pending, outcome))
    }

    fn terminal(&mut self, pending: Pending, outcome: Outcome) -> Receipt {
        let state = match &outcome {
            Outcome::Completed { .. } => CallState::Completed,
            Outcome::NotAttempted(reason) => CallState::NotAttempted(*reason),
            Outcome::OutcomeUnknown(reason) => CallState::OutcomeUnknown(*reason),
        };
        self.seen.insert(pending.call.id.clone(), state);
        Receipt {
            scope: self.scope,
            call_id: pending.call.id,
            request_sha256: pending.call.request_sha256,
            review_sha256: pending.review_sha256,
            outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{RunId, WorkspaceEpoch, WorkspaceId};

    fn scope() -> Scope {
        Scope {
            key: RunKey {
                workspace: WorkspaceId::new(1).unwrap(),
                epoch: WorkspaceEpoch::new(2).unwrap(),
                run: RunId::new(3).unwrap(),
            },
            fence: DispatchFence::from_persisted(4).unwrap(),
            catalog_revision: 5,
            project_revision: 6,
        }
    }

    fn fixture() -> (FixtureBroker, FixtureOwner) {
        FixtureBroker::open(
            scope(),
            FixtureMetadata::new("fixture 名称".into(), "真实 fixture metadata".into(), 17)
                .unwrap(),
        )
        .unwrap()
    }

    fn call(id: &str, field: &str) -> ParsedCall {
        let arguments = serde_json::json!({"field":field}).to_string();
        let wire = serde_json::json!({"id":id,"type":"function","function":{"name":TOOL_NAME,"arguments":arguments}});
        parse_complete_call(&serde_json::to_vec(&wire).unwrap()).unwrap()
    }

    fn grant(broker: &mut FixtureBroker, owner: &FixtureOwner) -> ProjectGrant {
        broker
            .grant_project(owner, scope(), HostDecision::Approve)
            .unwrap()
    }

    #[test]
    fn exact_parser_refuses_unknown_duplicate_partial_and_oversize() {
        let valid=br#"{"id":"call-1","type":"function","function":{"name":"fixture_metadata","arguments":"{\"field\":\"name\"}"}}"#;
        let p = parse_complete_call(valid).unwrap();
        assert_eq!(p.id(), "call-1");
        assert_eq!(p.field(), Field::Name);
        assert_eq!(p.request_sha256(), <[u8; 32]>::from(Sha256::digest(valid)));
        for bad in [
            r#"{"id":"a","id":"b","type":"function","function":{"name":"fixture_metadata","arguments":"{\"field\":\"name\"}"}}"#,
            r#"{"id":"a","type":"function","function":{"name":"fixture_metadata","name":"fixture_metadata","arguments":"{\"field\":\"name\"}"}}"#,
            r#"{"id":"a","type":"function","function":{"name":"fixture_metadata","arguments":"{\"field\":\"name\",\"field\":\"summary\"}"}}"#,
            r#"{"id":"a","type":"function","function":{"name":"fixture_metadata","arguments":"{\"field\":\"name\",\"path\":\"ignored\"}"}}"#,
            r#"{"id":"a","type":"function","function":{"name":"fixture_metadata","arguments":"{\"field\":\"unknown\"}"}}"#,
            r#"{"id":"a","type":"function","function":{"name":"other","arguments":"{\"field\":\"name\"}"}}"#,
            r#"{"id":"a","type":"function","function":{"name":"fixture_metadata","arguments":{"field":"name"}}}"#,
            r#"{"id":"bad/id","type":"function","function":{"name":"fixture_metadata","arguments":"{\"field\":\"name\"}"}}"#,
            r#"{"id":"a","type":"function","function":{"name":"fixture_metadata","arguments":"{}"}}"#,
            r#"{"id":"a","type":"function","function":{"name":"fixture_metadata""#,
            r#"{"id":"a","type":"function","function":{"name":"fixture_metadata","arguments":"{\"field\":\"name\"}"},"extra":true}"#,
        ] {
            assert!(
                parse_complete_call(bad.as_bytes()).is_err(),
                "accepted invalid wire"
            );
        }
        let long = vec![b' '; MAX_CALL_BYTES + 1];
        assert!(parse_complete_call(&long).is_err());
        let long_arg = serde_json::json!({"id":"a","type":"function","function":{"name":TOOL_NAME,"arguments":" ".repeat(MAX_ARGUMENT_BYTES+1)}});
        assert!(matches!(
            parse_complete_call(&serde_json::to_vec(&long_arg).unwrap()),
            Err(Error::InvalidArguments)
        ));
        assert_eq!(known_tools().len(), 1);
        assert!(known_tools()[0].read_only);
    }

    #[test]
    fn fixture_rejects_escaping_that_exceeds_output_limit() {
        assert!(matches!(
            FixtureMetadata::new("fixture".into(), "\\".repeat(1024), 0),
            Err(Error::InvalidFixture)
        ));
        assert!(FixtureMetadata::new("fixture".into(), "x".repeat(1024), 0).is_ok());
    }

    #[test]
    fn actual_fixture_read_and_receipt_are_bound_and_never_replayed() {
        let (mut broker, owner) = fixture();
        let trust = grant(&mut broker, &owner);
        let p = call("once", "summary");
        let input = p.request_sha256();
        let (review, _cancel) = broker.stage(&owner, &trust, scope(), p).unwrap();
        assert_eq!(review.scope(), scope());
        assert_eq!(review.tool(), TOOL_NAME);
        assert_eq!(review.request_sha256(), input);
        let approval = owner
            .attest_fixture_decision(&review, HostDecision::Approve)
            .unwrap();
        let replay_approval = owner
            .attest_fixture_decision(&review, HostDecision::Approve)
            .unwrap();
        assert_eq!(broker.fixture_read_count(&owner), Ok(0));
        let receipt = broker.execute(&owner, &trust, scope(), approval).unwrap();
        assert_eq!(receipt.review_sha256, review.review_sha256());
        assert_eq!(receipt.request_sha256, input);
        let Outcome::Completed {
            actual_json,
            output_sha256,
        } = receipt.outcome
        else {
            panic!("actual read missing");
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&actual_json).unwrap(),
            serde_json::json!({"field":"summary","value":"真实 fixture metadata"})
        );
        assert_eq!(
            output_sha256,
            <[u8; 32]>::from(Sha256::digest(&actual_json))
        );
        assert_eq!(broker.fixture_read_count(&owner), Ok(1));
        assert!(matches!(
            broker.execute(&owner, &trust, scope(), replay_approval),
            Err(Error::NoPending)
        ));
        assert!(matches!(
            broker.stage(&owner, &trust, scope(), call("once", "name")),
            Err(Error::Replay)
        ));
        assert_eq!(broker.state(&owner, "once"), Ok(Some(CallState::Completed)));
        assert_eq!(broker.fixture_read_count(&owner), Ok(1));
    }

    #[test]
    fn explicit_trust_denial_cross_owner_and_stale_scope_never_read() {
        let (mut b, o) = fixture();
        let (_foreign, other) = fixture();
        assert!(matches!(
            b.grant_project(&o, scope(), HostDecision::Deny),
            Err(Error::UntrustedProject)
        ));
        assert!(matches!(
            b.grant_project(&other, scope(), HostDecision::Approve),
            Err(Error::Unauthorized)
        ));
        let stale = Scope {
            catalog_revision: 7,
            ..scope()
        };
        assert!(matches!(
            b.grant_project(&o, stale, HostDecision::Approve),
            Err(Error::StaleScope)
        ));
        let g = grant(&mut b, &o);
        let (v, _) = b.stage(&o, &g, scope(), call("stale", "name")).unwrap();
        assert!(matches!(
            other.attest_fixture_decision(&v, HostDecision::Approve),
            Err(Error::Unauthorized)
        ));
        let a = o
            .attest_fixture_decision(&v, HostDecision::Approve)
            .unwrap();
        assert_eq!(
            b.execute(&o, &g, stale, a).unwrap().outcome,
            Outcome::NotAttempted(NoEffectReason::StaleScope)
        );
        assert_eq!(b.fixture_read_count(&o), Ok(0));
        let (v, _) = b.stage(&o, &g, scope(), call("revoked", "name")).unwrap();
        let a = o
            .attest_fixture_decision(&v, HostDecision::Approve)
            .unwrap();
        b.revoke_project(&o).unwrap();
        assert_eq!(
            b.execute(&o, &g, scope(), a).unwrap().outcome,
            Outcome::NotAttempted(NoEffectReason::Revoked)
        );
        assert!(matches!(
            b.stage(&o, &g, scope(), call("again", "name")),
            Err(Error::UntrustedProject)
        ));
        let new = grant(&mut b, &o);
        assert!(matches!(
            b.stage(&o, &new, scope(), call("revoked", "name")),
            Err(Error::Replay)
        ));
        assert_eq!(b.fixture_read_count(&o), Ok(0));
    }

    #[test]
    fn deny_expire_abandon_and_cancel_before_read_are_terminal_no_effect() {
        let (mut b, o) = fixture();
        let g = grant(&mut b, &o);
        let (v, _) = b.stage(&o, &g, scope(), call("deny", "name")).unwrap();
        let a = o.attest_fixture_decision(&v, HostDecision::Deny).unwrap();
        assert_eq!(
            b.execute(&o, &g, scope(), a).unwrap().outcome,
            Outcome::NotAttempted(NoEffectReason::Denied)
        );
        let (v, c) = b.stage(&o, &g, scope(), call("cancel", "name")).unwrap();
        let a = o
            .attest_fixture_decision(&v, HostDecision::Approve)
            .unwrap();
        c.request_cancel();
        assert_eq!(
            b.execute(&o, &g, scope(), a).unwrap().outcome,
            Outcome::NotAttempted(NoEffectReason::Cancelled)
        );
        let (v, _) = b.stage(&o, &g, scope(), call("abandon", "name")).unwrap();
        let a = o
            .attest_fixture_decision(&v, HostDecision::Approve)
            .unwrap();
        assert_eq!(
            b.abandon(&o, &v).unwrap().outcome,
            Outcome::NotAttempted(NoEffectReason::Cancelled)
        );
        assert!(matches!(
            b.execute(&o, &g, scope(), a),
            Err(Error::NoPending)
        ));
        let then = Instant::now();
        let (v, _) = b
            .stage_at(&o, &g, scope(), call("expire", "name"), then)
            .unwrap();
        let a = o
            .attest_fixture_decision(&v, HostDecision::Approve)
            .unwrap();
        let expired = then + REVIEW_TTL;
        assert_eq!(
            b.execute_inner(&o, &g, scope(), a, || expired, || {})
                .unwrap()
                .outcome,
            Outcome::NotAttempted(NoEffectReason::Expired)
        );
        for id in ["deny", "cancel", "abandon", "expire"] {
            assert!(matches!(
                b.stage(&o, &g, scope(), call(id, "summary")),
                Err(Error::Replay)
            ));
        }
        assert_eq!(b.fixture_read_count(&o), Ok(0));
    }

    #[test]
    fn after_read_cancel_and_timeout_do_not_publish_result_or_retry() {
        let (mut b, o) = fixture();
        let g = grant(&mut b, &o);
        let then = Instant::now();
        let (v, c) = b
            .stage_at(&o, &g, scope(), call("after-cancel", "record_count"), then)
            .unwrap();
        let a = o
            .attest_fixture_decision(&v, HostDecision::Approve)
            .unwrap();
        assert_eq!(
            b.execute_inner(&o, &g, scope(), a, || then, || c.request_cancel())
                .unwrap()
                .outcome,
            Outcome::OutcomeUnknown(UnknownReason::CancelledAfterStart)
        );
        let (v, _) = b
            .stage_at(&o, &g, scope(), call("after-timeout", "record_count"), then)
            .unwrap();
        let a = o
            .attest_fixture_decision(&v, HostDecision::Approve)
            .unwrap();
        let mut ticks = [then, then, then + EXECUTION_BUDGET].into_iter();
        assert_eq!(
            b.execute_inner(&o, &g, scope(), a, || ticks.next().unwrap(), || {})
                .unwrap()
                .outcome,
            Outcome::OutcomeUnknown(UnknownReason::DeadlineAfterStart)
        );
        for id in ["after-cancel", "after-timeout"] {
            assert!(matches!(
                b.stage(&o, &g, scope(), call(id, "record_count")),
                Err(Error::Replay)
            ));
        }
        assert_eq!(b.fixture_read_count(&o), Ok(2));
    }

    #[test]
    fn bounded_requests_and_mismatched_approval_do_not_run_wrong_call() {
        let (mut b, o) = fixture();
        let g = grant(&mut b, &o);
        let (mut foreign, other) = fixture();
        let foreign_grant = grant(&mut foreign, &other);
        let (v, _) = b.stage(&o, &g, scope(), call("one", "name")).unwrap();
        assert!(matches!(
            b.stage(&o, &g, scope(), call("two", "name")),
            Err(Error::Busy)
        ));
        let (fv, _) = foreign
            .stage(&other, &foreign_grant, scope(), call("one", "name"))
            .unwrap();
        let fa = other
            .attest_fixture_decision(&fv, HostDecision::Approve)
            .unwrap();
        assert!(matches!(
            b.execute(&o, &g, scope(), fa),
            Err(Error::ReviewMismatch)
        ));
        assert_eq!(b.fixture_read_count(&o), Ok(0));
        b.abandon(&o, &v).unwrap();
        for i in 1..MAX_CALLS_PER_SESSION {
            let (v, _) = b
                .stage(&o, &g, scope(), call(&format!("c{i}"), "name"))
                .unwrap();
            b.abandon(&o, &v).unwrap();
        }
        assert!(matches!(
            b.stage(&o, &g, scope(), call("new", "name")),
            Err(Error::Capacity)
        ));
        assert_eq!(b.fixture_read_count(&o), Ok(0));
    }
}
