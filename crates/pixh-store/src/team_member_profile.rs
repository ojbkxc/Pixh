//! Native-only durable member/provider binding. No provider request,
//! credential, task dispatch, scheduler or renderer authority.
use super::*;
use pixh_team::{MemberId, MemberKind, Scope};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TeamMemberProfileBinding {
    pub scope: Scope,
    pub member: MemberId,
    pub member_revision: u64,
    pub binding_revision: u64,
    pub provider_catalog_revision: u64,
    pub profile: ProviderVersion,
    pub model: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Write {
    pub(super) expected_binding_revision: Option<u64>,
    pub(super) binding: TeamMemberProfileBinding,
}
impl Write {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        let b = &self.binding;
        out.push(17);
        for n in [
            b.scope.workspace.get(),
            b.scope.epoch.get(),
            b.member.get(),
            b.member_revision,
            self.expected_binding_revision.unwrap_or(0),
            b.binding_revision,
            b.provider_catalog_revision,
            b.profile.id,
            b.profile.revision,
            b.model.len() as u64,
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(b.model.as_bytes());
    }
    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        const FIXED: usize = 81;
        if raw.first() != Some(&17) || raw.len() <= FIXED || raw.len() > FIXED + 256 {
            return Err(StoreError::CorruptState);
        }
        let n = |i: usize| u64_at(raw, 1 + i * 8);
        if usize::try_from(n(9)?).ok() != Some(raw.len() - FIXED) {
            return Err(StoreError::CorruptState);
        }
        let prior = n(4)?;
        let write = Self {
            expected_binding_revision: (prior != 0).then_some(prior),
            binding: TeamMemberProfileBinding {
                scope: Scope {
                    workspace: WorkspaceId::new(n(0)?).ok_or(StoreError::CorruptState)?,
                    epoch: WorkspaceEpoch::new(n(1)?).ok_or(StoreError::CorruptState)?,
                },
                member: MemberId::new(n(2)?).ok_or(StoreError::CorruptState)?,
                member_revision: n(3)?,
                binding_revision: n(5)?,
                provider_catalog_revision: n(6)?,
                profile: ProviderVersion {
                    id: n(7)?,
                    revision: n(8)?,
                },
                model: std::str::from_utf8(&raw[FIXED..])
                    .map_err(|_| StoreError::CorruptState)?
                    .to_owned(),
            },
        };
        write.validate().map_err(|_| StoreError::CorruptState)?;
        Ok(write)
    }
    fn validate(&self) -> Result<(), StoreError> {
        let b = &self.binding;
        if b.member_revision == 0
            || b.binding_revision == 0
            || b.binding_revision > MAX_REV
            || b.provider_catalog_revision == 0
            || b.provider_catalog_revision > MAX_REV
            || self
                .expected_binding_revision
                .is_some_and(|r| r == 0 || r >= b.binding_revision)
        {
            return Err(StoreError::InvalidInput);
        }
        ModelSelection {
            profile_id: b.profile.id,
            profile_revision: b.profile.revision,
            model: b.model.clone(),
            context_sha256: [0; 32],
        }
        .validate()
    }
}

pub(super) fn apply(state: &mut Catalog, write: &Write) -> Result<(), StoreError> {
    write.validate()?;
    let b = &write.binding;
    if state.selected != Some(b.scope.workspace)
        || state.revision.checked_add(1) != Some(b.binding_revision)
    {
        return Err(StoreError::RevisionConflict);
    }
    if state
        .desks
        .values()
        .any(|d| d.workspace.list().any(|r| r.phase != RunPhase::Closed))
    {
        return Err(StoreError::Core(CoreError::InvalidPhase));
    }
    let desk = state
        .desks
        .get_mut(&b.scope.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    let snapshot = desk
        .team
        .read(b.scope, state.revision, state.revision)
        .map_err(team::domain_error)?;
    let member = snapshot
        .members
        .iter()
        .find(|m| m.id == b.member)
        .ok_or(StoreError::InvalidInput)?;
    if member.kind != MemberKind::AgentSeat || member.config_revision != b.member_revision {
        return Err(StoreError::InvalidInput);
    }
    if desk
        .member_profiles
        .get(&b.member)
        .map(|r| r.binding_revision)
        != write.expected_binding_revision
    {
        return Err(StoreError::RevisionConflict);
    }
    if desk.member_profiles.get(&b.member).is_some_and(|r| {
        r.member_revision == b.member_revision
            && r.provider_catalog_revision == b.provider_catalog_revision
            && r.profile == b.profile
            && r.model == b.model
    }) {
        return Err(StoreError::RequestConflict);
    }
    desk.member_profiles.insert(b.member, b.clone());
    Ok(())
}

pub(super) fn read(
    state: &Catalog,
    scope: Scope,
    expected: u64,
) -> Result<Vec<TeamMemberProfileBinding>, StoreError> {
    if state.revision != expected || state.selected != Some(scope.workspace) {
        return Err(StoreError::RevisionConflict);
    }
    let desk = state
        .desks
        .get(&scope.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    if desk.workspace.epoch() != scope.epoch {
        return Err(StoreError::InvalidInput);
    }
    Ok(desk.member_profiles.values().cloned().collect())
}
