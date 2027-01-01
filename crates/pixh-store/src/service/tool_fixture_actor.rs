//! Explicit private synthetic fixture actor only. No normal model/provider,
//! IPC or actual native consent. One existing leased actor and journal.
use super::*;
use crate::tool_fixture::{self, Write};
use pixh_tool_broker::{
    FixtureBroker, HostDecision, Outcome, Scope,
    durable::{Admission, End, ExecutionIdentity, OutputRef, Settlement},
    parse_complete_call,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntheticFixtureDecision {
    Approve,
    Deny,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolFixtureReadback {
    pub revision: u64,
    pub run: pixh_core::RunView,
    pub call_id: String,
    pub admission_sha256: [u8; 32],
    pub end: Option<End>,
    pub body: Option<Vec<u8>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum FixtureStop {
    None,
    #[cfg(test)]
    BeforeRead,
    #[cfg(test)]
    AfterRead,
}

impl HostService {
    fn fixture_authority(&self, auth: &HostAuthority) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        if self.capabilities.runtime || schema_version(&self.store.conn)? != TOOL_FIXTURE_VERSION {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }
    pub(super) fn enable_tool_fixture(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        decision: SyntheticFixtureDecision,
    ) -> Result<(), StoreError> {
        self.verify_authority(auth)?;
        if self.capabilities.runtime || decision != SyntheticFixtureDecision::Approve {
            return Err(StoreError::Unauthorized);
        }
        self.store
            .enable_catalog_schema(expected, OpenMode::ToolFixture)
    }
    fn commit_fixture(
        &mut self,
        expected: u64,
        write: Write,
        launch: bool,
    ) -> Result<CommitReceipt, StoreError> {
        let receipt =
            self.store
                .execute(None, expected, |_| Ok(Record::ToolFixture(write)), !launch)?;
        if receipt.disposition != Disposition::Committed
            || expected.checked_add(1) != Some(receipt.revision)
            || self.store.state.revision != receipt.revision
            || (launch != receipt.intent.is_some())
        {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(receipt)
    }
    pub(super) fn read_tool_fixture(
        &self,
        auth: &HostAuthority,
        expected: u64,
        key: RunKey,
        call_id: &str,
    ) -> Result<ToolFixtureReadback, StoreError> {
        self.fixture_authority(auth)?;
        if self.store.state.revision != expected || self.store.state.selected != Some(key.workspace)
        {
            return Err(StoreError::RevisionConflict);
        }
        let (d, b) = tool_fixture::binding(&self.store.state, key)?;
        let entry = b.ledger.entry(call_id).ok_or(StoreError::InvalidInput)?;
        let body = match entry.terminal {
            Some(End::Completed(r)) => {
                let id = *b
                    .settlement_requests
                    .get(call_id)
                    .ok_or(StoreError::CorruptState)?;
                let bytes = transcript::read_body(&self.store.conn, id, u64::from(r.bytes))?;
                if <[u8; 32]>::from(Sha256::digest(&bytes)) != r.sha256 {
                    return Err(StoreError::CorruptState);
                }
                Some(bytes)
            }
            Some(_) => {
                if !b.settlement_requests.contains_key(call_id) {
                    return Err(StoreError::CorruptState);
                }
                None
            }
            None => {
                if b.settlement_requests.contains_key(call_id) {
                    return Err(StoreError::CorruptState);
                }
                None
            }
        };
        Ok(ToolFixtureReadback {
            revision: expected,
            run: *d.workspace.get(key)?,
            call_id: call_id.into(),
            admission_sha256: entry.admission.admission_sha256(),
            end: entry.terminal,
            body,
        })
    }
    pub(super) fn run_tool_fixture(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        workspace: WorkspaceId,
        epoch: WorkspaceEpoch,
        call: &[u8],
        decision: SyntheticFixtureDecision,
    ) -> Result<ToolFixtureReadback, StoreError> {
        self.run_fixture_inner(
            auth,
            expected,
            (workspace, epoch),
            call,
            decision,
            FixtureStop::None,
        )
    }
    #[cfg(test)]
    pub(super) fn run_fixture_fault(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        w: WorkspaceId,
        e: WorkspaceEpoch,
        call: &[u8],
        after: bool,
    ) -> Result<ToolFixtureReadback, StoreError> {
        self.run_fixture_inner(
            auth,
            expected,
            (w, e),
            call,
            SyntheticFixtureDecision::Approve,
            if after {
                FixtureStop::AfterRead
            } else {
                FixtureStop::BeforeRead
            },
        )
    }
    fn run_fixture_inner(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        scope: (WorkspaceId, WorkspaceEpoch),
        call: &[u8],
        decision: SyntheticFixtureDecision,
        stop: FixtureStop,
    ) -> Result<ToolFixtureReadback, StoreError> {
        self.fixture_authority(auth)?;
        if decision != SyntheticFixtureDecision::Approve {
            return Err(StoreError::Unauthorized);
        }
        if !self.prior_tool_fixtures.is_empty() {
            return Err(StoreError::Unavailable);
        }
        // Parse before any state change. A fixture never executes arbitrary data.
        let parsed = parse_complete_call(call).map_err(|_| StoreError::InvalidInput)?;
        let call_id = parsed.id().to_owned();
        let field = parsed.field();
        let request_sha256 = parsed.request_sha256();
        let write = tool_fixture::arm_record(&self.store.state, scope.0, scope.1)?;
        let arm = self.commit_fixture(expected, write, true)?;
        let Some(Intent::Launch { key, fence }) = arm.intent else {
            return Err(StoreError::OutcomeUnknown);
        };
        let (d, b) = tool_fixture::binding(&self.store.state, key)?;
        let identity = b.identity;
        if identity.fence != fence
            || d.workspace.get(key)?.phase != RunPhase::DispatchUncertain
            || b.grant.is_some()
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let workspace_revision = d.workspace.revision();
        let predicted = arm.revision.checked_add(1).ok_or(StoreError::Bound)?;
        // Own actual bounded in-memory worker BEFORE confirming start, but
        // do not perform a field read until exact new admission commit.
        let fixture = tool_fixture::metadata()?;
        if fixture.digest() != identity.fixture_sha256 {
            return Err(StoreError::CorruptState);
        }
        let scope = Scope {
            key,
            fence,
            catalog_revision: predicted,
            project_revision: predicted,
        };
        let (mut broker, owner) =
            FixtureBroker::open(scope, fixture).map_err(|_| StoreError::InvalidInput)?;
        let trust = broker
            .grant_project(&owner, scope, HostDecision::Approve)
            .map_err(|_| StoreError::InvalidInput)?;
        let started = self.commit_fixture(
            arm.revision,
            Write::Started {
                identity,
                workspace_revision,
            },
            false,
        )?;
        let current = tool_fixture::context(&self.store.state, identity)?;
        let grant = current.grant.ok_or(StoreError::OutcomeUnknown)?;
        if started.revision != predicted
            || current.run.phase != RunPhase::Running
            || grant.revision != predicted
            || grant.grant_id != started.request_id.get()
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let (review, _cancel) = broker
            .stage(&owner, &trust, scope, parsed)
            .map_err(|_| StoreError::InvalidInput)?;
        if review.fixture_digest() != identity.fixture_sha256
            || review.request_sha256() != request_sha256
            || review.field() != field
            || review.call_id() != call_id
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let approval = owner
            .attest_fixture_decision(&review, HostDecision::Approve)
            .map_err(|_| StoreError::Unauthorized)?;
        let mut a = Admission {
            expected_revision: started.revision,
            identity: ExecutionIdentity::Fixture(identity),
            grant,
            call_id: call_id.clone(),
            field,
            request_sha256,
            review_sha256: [0; 32],
        };
        a.review_sha256 = a.expected_review_sha256();
        let admitted = self.commit_fixture(started.revision, Write::Admit(a.clone()), false)?;
        let (_, b) = tool_fixture::binding(&self.store.state, key)?;
        if b.ledger.unresolved().is_none_or(|e| e.admission != a)
            || broker.fixture_read_count(&owner) != Ok(0)
        {
            return Err(StoreError::OutcomeUnknown);
        }
        #[cfg(test)]
        if stop == FixtureStop::BeforeRead {
            return Err(StoreError::OutcomeUnknown);
        }
        // This is the only actual effect, a fixed immutable in-memory read.
        // No replay entry point can reconstruct broker or approval.
        let effect = broker
            .execute(&owner, &trust, scope, approval)
            .map_err(|_| StoreError::OutcomeUnknown)?;
        if effect.scope != scope
            || effect.call_id != call_id
            || effect.request_sha256 != request_sha256
            || effect.review_sha256 != review.review_sha256()
        {
            return Err(StoreError::OutcomeUnknown);
        }
        #[cfg(test)]
        if stop == FixtureStop::AfterRead {
            assert_eq!(broker.fixture_read_count(&owner), Ok(1));
            return Err(StoreError::OutcomeUnknown);
        }
        let _ = stop;
        let reads = broker
            .fixture_read_count(&owner)
            .map_err(|_| StoreError::OutcomeUnknown)?;
        let (end, body) = match effect.outcome {
            Outcome::Completed {
                actual_json,
                output_sha256,
            } if reads == 1 => {
                let bytes = u16::try_from(actual_json.len()).map_err(|_| StoreError::Bound)?;
                (
                    End::Completed(OutputRef {
                        bytes,
                        sha256: output_sha256,
                    }),
                    Some(actual_json),
                )
            }
            Outcome::NotAttempted(_) if reads == 0 => (End::NotAttempted, None),
            Outcome::OutcomeUnknown(_) => (End::Unknown, None),
            _ => return Err(StoreError::OutcomeUnknown),
        };
        let settlement = Settlement {
            expected_revision: admitted.revision,
            identity: ExecutionIdentity::Fixture(identity),
            call_id: call_id.clone(),
            admission_sha256: a.admission_sha256(),
            end,
        };
        let settled = self.commit_fixture(
            admitted.revision,
            Write::Settle {
                settlement,
                body: body.clone(),
            },
            false,
        )?;
        let read = self.read_tool_fixture(auth, settled.revision, key, &call_id)?;
        if read.end != Some(end)
            || read.body != body
            || read.admission_sha256 != a.admission_sha256()
        {
            return Err(StoreError::OutcomeUnknown);
        }
        let (d, b) = tool_fixture::binding(&self.store.state, key)?;
        if b.settlement_requests.get(&call_id) != Some(&settled.request_id) {
            return Err(StoreError::OutcomeUnknown);
        }
        let workspace_revision = d.workspace.revision();
        let closed = self.commit_fixture(
            settled.revision,
            Write::Close {
                identity,
                workspace_revision,
            },
            false,
        )?;
        let result = self.read_tool_fixture(auth, closed.revision, key, &call_id)?;
        if result.run.phase != RunPhase::Closed
            || result.end != Some(end)
            || result.body != body
            || result.run.result_id.is_some()
        {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(result)
    }
    /// Cold prior-only synthetic recovery. Never execute or reconstruct an
    /// owner. The old effect may have occurred, so only Unknown is recorded.
    pub(super) fn recover_tool_fixture(
        &mut self,
        auth: &HostAuthority,
        expected: u64,
        key: RunKey,
        decision: SyntheticFixtureDecision,
    ) -> Result<u64, StoreError> {
        self.fixture_authority(auth)?;
        if decision != SyntheticFixtureDecision::Approve {
            return Err(StoreError::Unauthorized);
        }
        if self.store.state.revision != expected || self.store.state.selected != Some(key.workspace)
        {
            return Err(StoreError::RevisionConflict);
        }
        let prior = self
            .prior_tool_fixtures
            .get(&key)
            .ok_or(StoreError::InvalidInput)?;
        let (_, current) = tool_fixture::binding(&self.store.state, key)?;
        if current != prior {
            return Err(StoreError::RevisionConflict);
        }
        let identity = current.identity;
        let pending = current.ledger.unresolved().map(|e| e.admission.clone());
        let mut revision = expected;
        if let Some(a) = pending {
            let settlement = Settlement {
                expected_revision: revision,
                identity: ExecutionIdentity::Fixture(identity),
                call_id: a.call_id.clone(),
                admission_sha256: a.admission_sha256(),
                end: End::Unknown,
            };
            revision = self
                .commit_fixture(
                    revision,
                    Write::Settle {
                        settlement,
                        body: None,
                    },
                    false,
                )?
                .revision;
            let read = self.read_tool_fixture(auth, revision, key, &a.call_id)?;
            if read.end != Some(End::Unknown) || read.body.is_some() {
                return Err(StoreError::OutcomeUnknown);
            }
        }
        let (d, b) = tool_fixture::binding(&self.store.state, key)?;
        if b.ledger.unresolved().is_some() {
            return Err(StoreError::OutcomeUnknown);
        }
        let workspace_revision = d.workspace.revision();
        let closed = self.commit_fixture(
            revision,
            Write::Close {
                identity,
                workspace_revision,
            },
            false,
        )?;
        if tool_fixture::binding(&self.store.state, key)?
            .0
            .workspace
            .get(key)?
            .phase
            != RunPhase::Closed
        {
            return Err(StoreError::OutcomeUnknown);
        }
        self.prior_tool_fixtures.remove(&key);
        Ok(closed.revision)
    }
}
