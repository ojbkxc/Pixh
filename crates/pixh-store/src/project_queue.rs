//! Inactive v7 project mode: one durable historical fact bound to the
//! existing team queue. No live grant, consent, arm, tool IO or provider
//! authority can be recovered from this record. Only disposable unit tests
//! can migrate a catalog to the new codec in this phase.
use super::*;
use pixh_tool_broker::durable::ProjectFact;

const TAG: u8 = 23;
const MODE_BYTES: usize = 8 + 8 + 8 + 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct HistoricalProjectMode {
    pub(super) member_binding_revision: u64,
    pub(super) grant: ProjectFact,
}

impl HistoricalProjectMode {
    fn validate(self) -> Result<(), StoreError> {
        if !(1..=MAX_REV).contains(&self.member_binding_revision)
            || self.grant.grant_id == 0
            || !(1..=MAX_REV).contains(&self.grant.revision)
            || self.grant.scope_sha256 == [0; 32]
        {
            return Err(StoreError::InvalidInput);
        }
        Ok(())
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
        for n in [
            self.mode.member_binding_revision,
            self.mode.grant.grant_id,
            self.mode.grant.revision,
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&self.mode.grant.scope_sha256);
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
            mode: HistoricalProjectMode {
                member_binding_revision: u64_at(raw, end)?,
                grant: ProjectFact {
                    grant_id: u64_at(raw, end + 8)?,
                    revision: u64_at(raw, end + 16)?,
                    scope_sha256: raw[end + 24..]
                        .try_into()
                        .map_err(|_| StoreError::CorruptState)?,
                },
            },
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
        || previous.binding_revision != write.mode.member_binding_revision
        || previous.profile.id != b.selection.profile_id
        || previous.profile.revision != b.selection.profile_revision
        || previous.model != b.selection.model
        || desk.project_runs.contains_key(&b.key.run)
    {
        return Err(StoreError::InvalidInput);
    }
    state.apply_team_queue(&write.queue)?;
    let desk = state
        .desks
        .get_mut(&b.key.workspace)
        .ok_or(StoreError::CorruptState)?;
    if desk.project_runs.insert(b.key.run, write.mode).is_some() {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}
