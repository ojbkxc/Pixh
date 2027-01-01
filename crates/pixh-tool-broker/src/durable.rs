//! Draft durable tool event contract for the existing sole catalog actor.
//! This is a pure validator/projection, NOT storage, consent or execution.
//! No method here returns a dispatch intent or proves a database commit.
//! See durable protocol integration note before assigning any journal tag.
use super::{
    Field, MAX_CALLS_PER_SESSION, MAX_OUTPUT_BYTES, MAX_REVISION, TOOL_NAME, frame, opaque_id,
};
use pixh_core::{DispatchFence, RunKey, RunPhase, RunView};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Supplied only from authoritative Catalog/model binding, not renderer/model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelIdentity {
    pub key: RunKey,
    pub fence: DispatchFence,
    pub user_message: u64,
    pub selection_sha256: [u8; 32],
}

/// A private isolated fixture has no model provider or fabricated user
/// transcript binding. Its identity is scoped to the real local core run
/// and the immutable nonsecret fixture digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixtureIdentity {
    pub key: RunKey,
    pub fence: DispatchFence,
    pub fixture_sha256: [u8; 32],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionIdentity {
    Model(ModelIdentity),
    Fixture(FixtureIdentity),
}
impl ExecutionIdentity {
    pub fn key(self) -> RunKey {
        match self {
            Self::Model(m) => m.key,
            Self::Fixture(f) => f.key,
        }
    }
    pub fn fence(self) -> DispatchFence {
        match self {
            Self::Model(m) => m.fence,
            Self::Fixture(f) => f.fence,
        }
    }
    fn valid(self) -> bool {
        match self {
            Self::Model(m) => m.user_message != 0 && valid_digest(m.selection_sha256),
            Self::Fixture(f) => valid_digest(f.fixture_sha256),
        }
    }
}

/// Future project grant authority has to supply this exact committed fact.
/// It is not a bearer capability or proof just because a struct exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectFact {
    pub grant_id: u64,
    pub revision: u64,
    pub scope_sha256: [u8; 32],
}

/// Historical pre-state for replay or actual same-transaction pre-state for
/// proposal. Current grant may be absent/revoked; never reconstruct from event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Context {
    pub revision: u64,
    pub run: RunView,
    pub identity: ExecutionIdentity,
    pub grant: Option<ProjectFact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    pub expected_revision: u64,
    pub identity: ExecutionIdentity,
    pub grant: ProjectFact,
    pub call_id: String,
    pub field: Field,
    /// Exact complete wire object digest from strict parser.
    pub request_sha256: [u8; 32],
    /// Native review must display this exact binding before commit.
    pub review_sha256: [u8; 32],
}

/// Known fixture tool only. The result body is stored separately and must be
/// verified by the same SQL transaction and replay, never by caller hash alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputRef {
    pub bytes: u16,
    pub sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Completed(OutputRef),
    /// Live native owner positively proves this exact admitted preparation
    /// never crossed effect boundary. NOT an inference from crash/timeout.
    NotAttempted,
    /// No result published. Does not assert the effect was absent or stopped.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settlement {
    pub expected_revision: u64,
    pub identity: ExecutionIdentity,
    pub call_id: String,
    pub admission_sha256: [u8; 32],
    pub end: End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    Admit(Admission),
    Settle(Settlement),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    Invalid,
    Stale,
    Scope,
    Grant,
    Review,
    Busy,
    Duplicate,
    Capacity,
    Missing,
    AlreadySettled,
    UnknownOutcome,
    Body,
}

fn valid_revision(n: u64) -> bool {
    (1..=MAX_REVISION).contains(&n)
}
fn valid_digest(d: [u8; 32]) -> bool {
    d != [0; 32]
}
fn valid_grant(g: ProjectFact) -> bool {
    g.grant_id != 0 && valid_revision(g.revision) && valid_digest(g.scope_sha256)
}
fn identity_match(ctx: Context, identity: ExecutionIdentity) -> bool {
    ctx.identity == identity
        && ctx.run.key == identity.key()
        && ctx.run.fence == Some(identity.fence())
}

impl Admission {
    /// Domain separated, canonical bounded digest. Approval attestation is
    /// separate live host custody; a digest alone never authorizes execution.
    pub fn expected_review_sha256(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"PIXH/durable-fixture-tool-review/v2\0");
        for n in [
            self.expected_revision,
            self.identity.key().workspace.get(),
            self.identity.key().epoch.get(),
            self.identity.key().run.get(),
            self.identity.fence().get(),
            self.grant.grant_id,
            self.grant.revision,
        ] {
            h.update(n.to_le_bytes());
        }
        match self.identity {
            ExecutionIdentity::Model(m) => {
                h.update([1]);
                h.update(m.user_message.to_le_bytes());
                h.update(m.selection_sha256);
            }
            ExecutionIdentity::Fixture(f) => {
                h.update([2]);
                h.update(f.fixture_sha256);
            }
        }
        h.update(self.grant.scope_sha256);
        frame(&mut h, TOOL_NAME.as_bytes());
        frame(&mut h, self.call_id.as_bytes());
        frame(&mut h, self.field.wire().as_bytes());
        h.update(self.request_sha256);
        h.finalize().into()
    }
    /// Identity of admitted call, bound to the exact reviewed record. This
    /// digest is not a live execution token and must never be restored as one.
    pub fn admission_sha256(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"PIXH/durable-fixture-tool-admission/v2\0");
        h.update(self.expected_review_sha256());
        h.update(self.review_sha256);
        h.finalize().into()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputBody {
    field: Field,
    value: serde_json::Value,
}

/// Validate body type, bounded exact bytes, and canonical fixture encoding.
/// This does not prove origin. Trusted live custody still must return actual
/// output from the unique admitted tool, not a renderer-provided result.
fn validate_body(
    field: Field,
    reference: OutputRef,
    body: Option<&[u8]>,
) -> Result<(), ProtocolError> {
    let body = body.ok_or(ProtocolError::Body)?;
    if body.is_empty()
        || body.len() > MAX_OUTPUT_BYTES
        || usize::from(reference.bytes) != body.len()
        || <[u8; 32]>::from(Sha256::digest(body)) != reference.sha256
    {
        return Err(ProtocolError::Body);
    }
    let decoded: OutputBody = serde_json::from_slice(body).map_err(|_| ProtocolError::Body)?;
    if decoded.field != field {
        return Err(ProtocolError::Body);
    }
    let valid = match field {
        Field::Name | Field::Summary => decoded.value.as_str().is_some_and(|s| {
            !s.is_empty()
                && !s.chars().any(char::is_control)
                && s.len() <= if field == Field::Name { 128 } else { 1024 }
        }),
        Field::RecordCount => decoded.value.as_u64().is_some_and(|n| n <= 1_000_000),
    };
    let canonical =
        serde_json::to_vec(&serde_json::json!({"field":field.wire(),"value":decoded.value}))
            .map_err(|_| ProtocolError::Body)?;
    if !valid || body != canonical {
        return Err(ProtocolError::Body);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub admission: Admission,
    pub terminal: Option<End>,
}

/// One ledger for an existing authoritative run. The future Desk owns it;
/// no additional DB, thread, run-phase machine, or independent revision.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    entries: BTreeMap<String, Entry>,
}
impl Ledger {
    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.get(id)
    }
    pub fn unresolved(&self) -> Option<&Entry> {
        self.entries.values().find(|e| e.terminal.is_none())
    }

    /// Validate a record against the exact historical/current catalog state,
    /// producing a NEW pure projection. Neither replay nor duplicate records
    /// return authority. CatalogStore must commit this candidate atomically
    /// with global CAS and request journal row before replacing live state.
    pub fn propose(
        &self,
        ctx: Context,
        record: &Record,
        body: Option<&[u8]>,
    ) -> Result<Self, ProtocolError> {
        if !valid_revision(ctx.revision)
            || !ctx.identity.valid()
            || !identity_match(ctx, ctx.identity)
        {
            return Err(ProtocolError::Scope);
        }
        let mut next = self.clone();
        match record {
            Record::Admit(a) => {
                if a.expected_revision != ctx.revision {
                    return Err(ProtocolError::Stale);
                }
                if !identity_match(ctx, a.identity)
                    || ctx.run.phase != RunPhase::Running
                    || ctx.run.cancel_requested
                    || ctx.run.result_id.is_some()
                {
                    return Err(ProtocolError::Scope);
                }
                if !valid_grant(a.grant) || ctx.grant != Some(a.grant) {
                    return Err(ProtocolError::Grant);
                }
                if !opaque_id(&a.call_id) || !valid_digest(a.request_sha256) || body.is_some() {
                    return Err(ProtocolError::Invalid);
                }
                if a.review_sha256 != a.expected_review_sha256() {
                    return Err(ProtocolError::Review);
                }
                if next.entries.contains_key(&a.call_id) {
                    return Err(ProtocolError::Duplicate);
                }
                if next.unresolved().is_some() {
                    return Err(ProtocolError::Busy);
                }
                // An unknown effect seals this run against further tool
                // admissions, even if a provider generates a new call ID.
                // Only a separately authorized new run may proceed.
                if next
                    .entries
                    .values()
                    .any(|e| e.terminal == Some(End::Unknown))
                {
                    return Err(ProtocolError::UnknownOutcome);
                }
                if next.entries.len() >= MAX_CALLS_PER_SESSION {
                    return Err(ProtocolError::Capacity);
                }
                // This per-run projection must never be reused for another run.
                if next
                    .entries
                    .values()
                    .any(|e| e.admission.identity != a.identity)
                {
                    return Err(ProtocolError::Scope);
                }
                next.entries.insert(
                    a.call_id.clone(),
                    Entry {
                        admission: a.clone(),
                        terminal: None,
                    },
                );
            }
            Record::Settle(s) => {
                if s.expected_revision != ctx.revision {
                    return Err(ProtocolError::Stale);
                }
                let e = next
                    .entries
                    .get_mut(&s.call_id)
                    .ok_or(ProtocolError::Missing)?;
                if e.terminal.is_some() {
                    return Err(ProtocolError::AlreadySettled);
                }
                if !identity_match(ctx, s.identity)
                    || e.admission.identity != s.identity
                    || e.admission.admission_sha256() != s.admission_sha256
                {
                    return Err(ProtocolError::Scope);
                }
                match s.end {
                    End::Completed(r) => {
                        if ctx.run.phase != RunPhase::Running
                            || ctx.run.cancel_requested
                            || ctx.run.result_id.is_some()
                        {
                            return Err(ProtocolError::Scope);
                        }
                        if ctx.grant != Some(e.admission.grant) {
                            return Err(ProtocolError::Grant);
                        }
                        validate_body(e.admission.field, r, body)?;
                    }
                    End::NotAttempted | End::Unknown => {
                        // Revoke/cancel/late unrelated CAS may not strand a
                        // terminal entry. Exact same model/fence still needed.
                        if body.is_some() {
                            return Err(ProtocolError::Body);
                        }
                        // A real live owner is required for NotAttempted at
                        // the actor's non-replay entry point; this pure replay
                        // cannot authenticate historical host facts.
                    }
                }
                e.terminal = Some(s.end);
            }
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{Review, RunId, WorkspaceEpoch, WorkspaceId};
    fn context() -> Context {
        let model = ModelIdentity {
            key: RunKey {
                workspace: WorkspaceId::new(1).unwrap(),
                epoch: WorkspaceEpoch::new(2).unwrap(),
                run: RunId::new(3).unwrap(),
            },
            fence: DispatchFence::from_persisted(4).unwrap(),
            user_message: 5,
            selection_sha256: [6; 32],
        };
        Context {
            revision: 7,
            identity: ExecutionIdentity::Model(model),
            run: RunView {
                key: model.key,
                phase: RunPhase::Running,
                fence: Some(model.fence),
                cancel_requested: false,
                closed_by: None,
                result_id: None,
                review: Review::Unreviewed,
            },
            grant: Some(ProjectFact {
                grant_id: 8,
                revision: 9,
                scope_sha256: [10; 32],
            }),
        }
    }
    fn admission(ctx: Context, id: &str) -> Admission {
        let mut a = Admission {
            expected_revision: ctx.revision,
            identity: ctx.identity,
            grant: ctx.grant.unwrap(),
            call_id: id.into(),
            field: Field::Summary,
            request_sha256: [11; 32],
            review_sha256: [0; 32],
        };
        a.review_sha256 = a.expected_review_sha256();
        a
    }
    fn settlement(ctx: Context, a: &Admission, end: End) -> Settlement {
        Settlement {
            expected_revision: ctx.revision,
            identity: a.identity,
            call_id: a.call_id.clone(),
            admission_sha256: a.admission_sha256(),
            end,
        }
    }
    #[test]
    fn admitted_projection_requires_exact_scope_grant_revision_and_review() {
        let ctx = context();
        let a = admission(ctx, "t1");
        let base = Ledger::default();
        assert_eq!(
            base.propose(
                Context { revision: 8, ..ctx },
                &Record::Admit(a.clone()),
                None
            ),
            Err(ProtocolError::Stale)
        );
        assert_eq!(
            base.propose(
                Context { grant: None, ..ctx },
                &Record::Admit(a.clone()),
                None
            ),
            Err(ProtocolError::Grant)
        );
        let mut changed = a.clone();
        changed.field = Field::Name;
        assert_eq!(
            base.propose(ctx, &Record::Admit(changed), None),
            Err(ProtocolError::Review)
        );
        let mut cancelled = ctx;
        cancelled.run.cancel_requested = true;
        assert_eq!(
            base.propose(cancelled, &Record::Admit(a.clone()), None),
            Err(ProtocolError::Scope)
        );
        let next = base.propose(ctx, &Record::Admit(a.clone()), None).unwrap();
        assert!(base.entry("t1").is_none());
        assert_eq!(next.unresolved().unwrap().admission, a);
        assert_eq!(
            next.propose(ctx, &Record::Admit(a.clone()), None),
            Err(ProtocolError::Duplicate)
        );
        assert_eq!(
            next.propose(ctx, &Record::Admit(admission(ctx, "t2")), None),
            Err(ProtocolError::Busy)
        );
    }
    #[test]
    fn same_binding_exact_body_only_terminal_then_new_call() {
        let ctx = context();
        let a = admission(ctx, "t1");
        let next = Ledger::default()
            .propose(ctx, &Record::Admit(a.clone()), None)
            .unwrap();
        let later = Context { revision: 9, ..ctx }; // unrelated revisions may advance
        let bytes = br#"{"field":"summary","value":"fixture"}"#;
        let out = End::Completed(OutputRef {
            bytes: bytes.len() as u16,
            sha256: Sha256::digest(bytes).into(),
        });
        let s = settlement(later, &a, out);
        assert_eq!(
            next.propose(ctx, &Record::Settle(s.clone()), Some(bytes)),
            Err(ProtocolError::Stale)
        );
        assert_eq!(
            next.propose(later, &Record::Settle(s.clone()), None),
            Err(ProtocolError::Body)
        );
        assert_eq!(
            next.propose(later, &Record::Settle(s.clone()), Some(b"wrong")),
            Err(ProtocolError::Body)
        );
        assert_eq!(
            next.propose(
                Context {
                    grant: None,
                    ..later
                },
                &Record::Settle(s.clone()),
                Some(bytes)
            ),
            Err(ProtocolError::Grant)
        );
        let done = next
            .propose(later, &Record::Settle(s.clone()), Some(bytes))
            .unwrap();
        assert_eq!(done.entry("t1").unwrap().terminal, Some(out));
        assert!(done.unresolved().is_none());
        assert_eq!(
            done.propose(later, &Record::Settle(s), Some(bytes)),
            Err(ProtocolError::AlreadySettled)
        );
        assert!(
            done.propose(later, &Record::Admit(admission(later, "t2")), None)
                .is_ok()
        );
    }
    #[test]
    fn prior_unresolved_unknown_without_result_or_second_execution() {
        let ctx = context();
        let a = admission(ctx, "prior");
        let persisted = Record::Admit(a.clone());
        let replay = Ledger::default().propose(ctx, &persisted, None).unwrap();
        let mut later = Context {
            revision: 10,
            grant: None,
            ..ctx
        };
        later.run.cancel_requested = true;
        let unknown = settlement(later, &a, End::Unknown);
        let mut wrong = unknown.clone();
        if let ExecutionIdentity::Model(ref mut model) = wrong.identity {
            model.fence = DispatchFence::from_persisted(99).unwrap();
        }
        assert_eq!(
            replay.propose(later, &Record::Settle(wrong), None),
            Err(ProtocolError::Scope)
        );
        let done = replay
            .propose(later, &Record::Settle(unknown), None)
            .unwrap();
        assert_eq!(done.entry("prior").unwrap().terminal, Some(End::Unknown));
        assert_eq!(
            done.propose(ctx, &persisted, None),
            Err(ProtocolError::Duplicate)
        );
        // A newly generated provider call ID does not bypass an unknown
        // effect in the same run, even with the original valid grant again.
        let restored = Context {
            revision: 11,
            ..ctx
        };
        assert_eq!(
            done.propose(restored, &Record::Admit(admission(restored, "next")), None),
            Err(ProtocolError::UnknownOutcome)
        );
    }
    #[test]
    fn semantic_and_canonical_output_validation_does_not_accept_hash_alone() {
        for body in [
            br#"{"field":"summary","value":17}"#.as_slice(),
            br#"{"field":"name","value":"fixture"}"#,
            br#"{"field":"summary","value":"a","value":"b"}"#,
            br#"{ "field":"summary","value":"fixture"}"#,
        ] {
            let r = OutputRef {
                bytes: body.len() as u16,
                sha256: Sha256::digest(body).into(),
            };
            assert_eq!(
                validate_body(Field::Summary, r, Some(body)),
                Err(ProtocolError::Body)
            );
        }
    }
}
