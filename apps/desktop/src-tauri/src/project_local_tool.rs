//! Inactive native local tool boundary. The real actor must first return a
//! unique committed admission bound to this native session. No constructor
//! from historical journal, provider text, renderer DTO or consent boolean.
use super::{HostError, MAX_REVISION, ProjectHost, ScopeKey, VerifiedLiveProjectGrant};
use pixh_core::RunPhase;
use pixh_project::{DirectoryListing, EntryKind as ProjectEntryKind, TextFile};
use pixh_provider::project_tool::{MAX_PROJECT_TOOL_OUTPUT_BYTES, ParsedCall, Tool};
use pixh_store::{
    CatalogActor,
    team_domain::{Scope, TaskId},
};
use pixh_tool_broker::project_protocol::{
    Admission, DirectoryEntry, EntryKind, Header, LocalResult, Origin, OutputBody,
};

/// No public or crate-level constructor. Future native actor admission
/// wiring must create this private type only from a genuinely committed
/// one-shot receipt, after actual human approval, not a replayed Admission.
/// Do not expose this module through IPC or use it to enable the product.
#[allow(dead_code)]
struct AdmittedLocalTool {
    admission: Admission,
    call: ParsedCall,
}

#[allow(dead_code)]
struct ActualLocalResult {
    record: LocalResult,
    bytes: Vec<u8>,
}

#[allow(dead_code)]
impl ActualLocalResult {
    fn into_parts(self) -> (LocalResult, Vec<u8>) {
        (self.record, self.bytes)
    }
}

// Current global revision must be the exact successful local admission
// transition's revision; a prior-session or ambiguous admission cannot be
// reconstructed here. Expected revision is the tag25 pre-state CAS.
#[allow(dead_code)]
fn validate_admission(
    grant: &VerifiedLiveProjectGrant<'_>,
    admitted: &AdmittedLocalTool,
) -> Result<(), HostError> {
    let a = admitted.admission;
    let t = a.header.turn;
    if a.header.expected_revision.checked_add(1) != Some(grant.scope.revision)
        || grant.scope.revision > MAX_REVISION
        || t.key.workspace.get() != grant.scope.workspace_id
        || t.key.epoch.get() != grant.scope.workspace_epoch
        || a.call_sha256 != admitted.call.request_sha256()
        || a.review_sha256 != a.expected_review_sha256()
        || a.grant.grant_id != grant.grant_id
        || a.grant.revision != grant.acquired_revision
        || a.grant.scope_sha256 != grant.scope_sha256
    {
        return Err(HostError::ScopeChanged);
    }
    Ok(())
}

// Re-read the real, same native-owned actor. These checks are additional
// live identity/fence checks, never evidence that tag25 committed.
#[allow(dead_code)]
fn current(
    actor: &CatalogActor,
    grant: &VerifiedLiveProjectGrant<'_>,
    admitted: &AdmittedLocalTool,
) -> Result<(), HostError> {
    validate_admission(grant, admitted)?;
    let t = admitted.admission.header.turn;
    let Origin::Team {
        task,
        member,
        binding_revision,
    } = t.origin
    else {
        return Err(HostError::Refused);
    };
    let scope = Scope {
        workspace: t.key.workspace,
        epoch: t.key.epoch,
    };
    let task = TaskId::new(task).ok_or(HostError::Refused)?;
    let key = ScopeKey {
        workspace_id: grant.scope.workspace_id,
        workspace_epoch: grant.scope.workspace_epoch,
        expected_revision: grant.scope.revision,
    };
    let mut snapshot = || actor.snapshot().map_err(|_| HostError::Unavailable);
    let selected = grant.host.current_scope(key, &mut snapshot)?;
    let readback = actor
        .read_team_execution(scope, selected.revision, task)
        .map_err(|_| HostError::ScopeChanged)?
        .ok_or(HostError::Refused)?;
    if readback.revision != selected.revision
        || readback.run.key != t.key
        || readback.run.fence != Some(t.fence)
        || readback.run.phase != RunPhase::DispatchUncertain
        || readback.run.cancel_requested
        || readback.run.result_id.is_some()
        || readback.result.is_some()
        || readback.termination.is_some()
        || readback.binding.key != t.key
        || readback.binding.task.scope != scope
        || readback.binding.task.task != task
        || readback.binding.task.member.get() != member
        || readback.binding.selection.profile_id != t.profile_id
        || readback.binding.selection.profile_revision != t.profile_revision
        || readback.binding.selection_sha256() != t.selection_sha256
        || readback.binding.request_sha256 != t.initial_request_sha256
    {
        return Err(HostError::ScopeChanged);
    }
    let configured = actor
        .team_member_profiles(scope, selected.revision)
        .map_err(|_| HostError::ScopeChanged)?
        .into_iter()
        .find(|row| row.member.get() == member)
        .ok_or(HostError::Refused)?;
    if configured.binding_revision != binding_revision
        || configured.scope != scope
        || configured.member_revision != readback.binding.task.member_revision
        || configured.profile.id != t.profile_id
        || configured.profile.revision != t.profile_revision
        || configured.model != readback.binding.selection.model
    {
        return Err(HostError::ScopeChanged);
    }
    let active = ProjectHost::active(&grant.session, grant.grant_id, selected)?;
    let held = active
        .handle
        .observe_live_protected_scope(selected, active.access(selected))?;
    if active.acquired_revision != Some(grant.acquired_revision)
        || held.acquired_revision() != grant.acquired_revision
        || held.scope_sha256() != grant.scope_sha256
        || held.grant_id() != grant.grant_id
        || held.current_scope() != selected
    {
        return Err(HostError::ScopeChanged);
    }
    // Full selected path revalidation too. Metadata observation alone is
    // intentionally insufficient for any operation.
    active.handle.revalidate_native_candidate()?;
    grant.host.current_scope(key, &mut snapshot)?;
    grant.host.ensure_open()?;
    Ok(())
}

#[allow(dead_code)]
fn read_body(text: TextFile) -> Result<OutputBody, HostError> {
    Ok(OutputBody::Text {
        bytes: u32::try_from(text.bytes).map_err(|_| HostError::TooLarge)?,
        text: text.text,
    })
}

#[allow(dead_code)]
fn list_body(list: DirectoryListing) -> Result<OutputBody, HostError> {
    Ok(OutputBody::Directory {
        entries: list
            .entries
            .into_iter()
            .map(|entry| DirectoryEntry {
                name: entry.name,
                kind: match entry.kind {
                    ProjectEntryKind::Directory => EntryKind::Directory,
                    ProjectEntryKind::File => EntryKind::File,
                },
                bytes: entry.bytes,
            })
            .collect(),
        excluded: u32::try_from(list.excluded).map_err(|_| HostError::TooManyEntries)?,
    })
}

#[allow(dead_code)]
fn result(
    admission: Admission,
    tool: Tool,
    revision: u64,
    body: OutputBody,
) -> Result<ActualLocalResult, HostError> {
    let (bytes, output) = body.encode(tool).map_err(|_| HostError::TooLarge)?;
    Ok(ActualLocalResult {
        record: LocalResult {
            header: Header {
                expected_revision: revision,
                turn: admission.header.turn,
            },
            admission_sha256: admission.admission_sha256(),
            output,
        },
        bytes,
    })
}

/// Consumes both the live guard and the (not currently constructible)
/// one-shot committed admission. Any failure after actual IO discards all
/// bytes; no retry or disclosure. Future durable writer must commit the
/// exact result using its own CAS and never reconstruct this token.
#[allow(dead_code)]
fn execute_once(
    grant: VerifiedLiveProjectGrant<'_>,
    admitted: AdmittedLocalTool,
    actor: &CatalogActor,
) -> Result<ActualLocalResult, HostError> {
    current(actor, &grant, &admitted)?;
    let active = ProjectHost::active(&grant.session, grant.grant_id, grant.scope)?;
    let request = active.access(grant.scope);
    let tool = admitted.call.tool();
    let components = admitted.call.components();
    let body = match tool {
        Tool::ReadText => read_body(active.handle.read_text_bounded(
            grant.scope,
            request,
            components,
            MAX_PROJECT_TOOL_OUTPUT_BYTES,
        )?)?,
        Tool::ListDirectory => list_body(active.handle.list(grant.scope, request, components)?)?,
    };
    let evidence = result(admitted.admission, tool, grant.scope.revision, body)?;
    current(actor, &grant, &admitted)?;
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{DispatchFence, RunId, RunKey, WorkspaceEpoch, WorkspaceId};
    use pixh_tool_broker::{
        durable::ProjectFact,
        project_protocol::{BodyRef, TurnIdentity},
    };

    #[test]
    fn canonical_local_result_binding_is_not_an_admission_or_disclosure() {
        // Pure record encoding fixture only; no effective actor token or
        // real grant is manufactured by this test.
        let turn = TurnIdentity {
            key: RunKey {
                workspace: WorkspaceId::new(4).unwrap(),
                epoch: WorkspaceEpoch::new(7).unwrap(),
                run: RunId::new(1).unwrap(),
            },
            fence: DispatchFence::from_persisted(2).unwrap(),
            origin: Origin::Team {
                task: 3,
                member: 5,
                binding_revision: 6,
            },
            profile_id: 8,
            profile_revision: 9,
            selection_sha256: [10; 32],
            initial_request_sha256: [11; 32],
        };
        let call = ParsedCall::from_complete_fields(
            "fixture-call".into(),
            Tool::ReadText.name(),
            r#"{"components":["small.txt"]}"#.into(),
        )
        .unwrap();
        let mut admission = Admission {
            header: Header {
                expected_revision: 13,
                turn,
            },
            call_sha256: call.request_sha256(),
            grant: ProjectFact {
                grant_id: 12,
                revision: 7,
                scope_sha256: [12; 32],
            },
            review_sha256: [0; 32],
        };
        admission.review_sha256 = admission.expected_review_sha256();
        let (record, bytes) = result(
            admission,
            Tool::ReadText,
            14,
            read_body(TextFile {
                bytes: 7,
                text: "fixture".into(),
            })
            .unwrap(),
        )
        .unwrap()
        .into_parts();
        assert_eq!(record.header.turn, turn);
        assert_eq!(record.header.expected_revision, 14);
        assert_eq!(record.admission_sha256, admission.admission_sha256());
        assert_eq!(bytes, br#"{"bytes":7,"kind":"text","text":"fixture"}"#);
        assert_eq!(record.output, BodyRef::from_bytes(&bytes).unwrap());
        assert!(
            result(
                admission,
                Tool::ListDirectory,
                14,
                read_body(TextFile {
                    bytes: 7,
                    text: "fixture".into()
                })
                .unwrap()
            )
            .is_err()
        );
        assert!(
            result(
                admission,
                Tool::ReadText,
                14,
                read_body(TextFile {
                    bytes: MAX_PROJECT_TOOL_OUTPUT_BYTES,
                    text: "x".repeat(MAX_PROJECT_TOOL_OUTPUT_BYTES),
                })
                .unwrap()
            )
            .is_err()
        );
    }
}
