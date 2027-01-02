//! Inactive v7 project mode: one durable historical fact bound to the
//! existing team queue. No live grant, consent, arm, tool IO or provider
//! authority can be recovered from this record. Only disposable unit tests
//! can migrate a catalog to the new codec in this phase.
use super::*;
use pixh_tool_broker::{durable::ProjectFact, project_protocol::Ledger};

const TAG: u8 = 23;
pub(super) const MODE_BYTES: usize = 8 + 8 + 8 + 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct HistoricalProjectMode {
    pub(super) member_binding_revision: u64,
    pub(super) grant: ProjectFact,
}

impl HistoricalProjectMode {
    pub(super) fn validate(self) -> Result<(), StoreError> {
        if !(1..=MAX_REV).contains(&self.member_binding_revision)
            || self.grant.grant_id == 0
            || !(1..=MAX_REV).contains(&self.grant.revision)
            || self.grant.scope_sha256 == [0; 32]
        {
            return Err(StoreError::InvalidInput);
        }
        Ok(())
    }
    pub(super) fn encode(self, out: &mut Vec<u8>) {
        for n in [
            self.member_binding_revision,
            self.grant.grant_id,
            self.grant.revision,
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&self.grant.scope_sha256);
    }
    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        if raw.len() != MODE_BYTES {
            return Err(StoreError::CorruptState);
        }
        let mode = Self {
            member_binding_revision: u64_at(raw, 0)?,
            grant: ProjectFact {
                grant_id: u64_at(raw, 8)?,
                revision: u64_at(raw, 16)?,
                scope_sha256: raw[24..].try_into().map_err(|_| StoreError::CorruptState)?,
            },
        };
        mode.validate().map_err(|_| StoreError::CorruptState)?;
        Ok(mode)
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct ProjectState {
    pub(super) mode: HistoricalProjectMode,
    pub(super) armed_revision: Option<u64>,
    pub(super) ledger: Ledger,
    pub(super) local_result_request: Option<RequestId>,
    // Historical observations only: neither grants execution or proves a stop.
    pub(super) cancel_revision: Option<u64>,
    pub(super) revocation_revision: Option<u64>,
}
impl std::fmt::Debug for ProjectState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectState")
            .field("armed_revision", &self.armed_revision)
            .field("stage", &self.ledger.stage())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct QueueRecord {
    pub(super) queue: team_dispatch::QueueRecord,
    pub(super) mode: HistoricalProjectMode,
}

impl QueueRecord {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.push(TAG);
        // Keep the original variable-length tag10 codec exact. The trailing
        // fixed mode bytes cannot be interpreted as part of the model name.
        self.queue.encode(out);
        self.mode.encode(out);
    }

    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        if raw.first() != Some(&TAG) || raw.len() > MAX_RECORD {
            return Err(StoreError::CorruptState);
        }
        let end = raw
            .len()
            .checked_sub(MODE_BYTES)
            .filter(|n| *n > 1)
            .ok_or(StoreError::CorruptState)?;
        let result = Self {
            queue: team_dispatch::QueueRecord::decode(&raw[1..end])?,
            mode: HistoricalProjectMode::decode(&raw[end..])?,
        };
        result.validate().map_err(|_| StoreError::CorruptState)?;
        let mut canonical = Vec::new();
        result.encode(&mut canonical);
        if canonical != raw {
            return Err(StoreError::CorruptState);
        }
        Ok(result)
    }

    fn validate(&self) -> Result<(), StoreError> {
        self.mode.validate()?;
        let binding = &self.queue.binding;
        if binding.request_sha256 == [0; 32]
            || binding.selection.context_sha256 == [0; 32]
            || self.mode.member_binding_revision > binding.authorized_revision
        {
            return Err(StoreError::InvalidInput);
        }
        binding.selection.validate()
    }
}

pub(super) fn apply(state: &mut Catalog, write: &QueueRecord) -> Result<(), StoreError> {
    write.validate()?;
    let b = &write.queue.binding;
    let desk = state
        .desks
        .get(&b.key.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    verify_prior_member(desk, b, write.mode)?;
    if desk.project_runs.contains_key(&b.key.run) {
        return Err(StoreError::InvalidInput);
    }
    state.apply_team_queue(&write.queue)?;
    let desk = state
        .desks
        .get_mut(&b.key.workspace)
        .ok_or(StoreError::CorruptState)?;
    if desk
        .project_runs
        .insert(
            b.key.run,
            ProjectState {
                mode: write.mode,
                armed_revision: None,
                ledger: Ledger::default(),
                local_result_request: None,
                cancel_revision: None,
                revocation_revision: None,
            },
        )
        .is_some()
    {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}

pub(super) fn verify_prior_member(
    desk: &Desk,
    b: &team_dispatch::Binding,
    mode: HistoricalProjectMode,
) -> Result<(), StoreError> {
    mode.validate()?;
    let previous = desk
        .member_profiles
        .get(&b.task.member)
        .ok_or(StoreError::InvalidInput)?;
    // Check only facts already in the earlier journal. Never seed replay
    // authority from the record being applied. A future live ingress also
    // must independently verify the actual endpoint, auth and grant handle.
    if previous.scope != b.task.scope
        || previous.member != b.task.member
        || previous.member_revision != b.task.member_revision
        || previous.binding_revision != mode.member_binding_revision
        || previous.profile.id != b.selection.profile_id
        || previous.profile.revision != b.selection.profile_revision
        || previous.model != b.selection.model
    {
        return Err(StoreError::InvalidInput);
    }
    Ok(())
}
