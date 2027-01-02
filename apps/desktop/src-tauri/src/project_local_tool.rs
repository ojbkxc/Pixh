//! Inactive native local tool boundary. The real actor must first return a
//! unique committed admission bound to this native session. No constructor
//! from historical journal, provider text, renderer DTO or consent boolean.
use super::{HostError, MAX_REVISION, ProjectHost, ScopeKey, VerifiedLiveProjectGrant};
use crate::native_consent::{ConsentText, project_tool_presentation};
use pixh_core::RunPhase;
use pixh_project::{CurrentWorkspace, DirectoryListing, EntryKind as ProjectEntryKind, TextFile};
use pixh_provider::{
    project_tool::{MAX_PROJECT_TOOL_OUTPUT_BYTES, ParsedCall, Tool},
    registry::project_evidence::{
        InitialBinding, InitialPreparationWitness, VerifiedInitialToolRequest,
    },
};
use pixh_store::{
    CatalogActor, ModelSelection,
    team_domain::{Scope, TaskId},
};
use pixh_tool_broker::{
    durable::ProjectFact,
    project_protocol::{
        Admission, DirectoryEntry, EntryKind, Header, LocalResult, Origin, OutputBody,
    },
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

/// Candidate comparison is strictly separated from committed local IO.
/// Neither stage can produce a durable admission receipt.
#[allow(dead_code)]
#[derive(Clone, Copy)]
enum ComparisonStage {
    BeforeAdmission,
    AfterCommittedAdmission,
}

#[allow(dead_code)]
fn compare_grant(
    selected: CurrentWorkspace,
    fact: ProjectFact,
    admission: Admission,
    call: &ParsedCall,
    stage: ComparisonStage,
) -> Result<(), HostError> {
    let turn = admission.header.turn;
    let expected = match stage {
        ComparisonStage::BeforeAdmission => Some(admission.header.expected_revision),
        ComparisonStage::AfterCommittedAdmission => {
            admission.header.expected_revision.checked_add(1)
        }
    };
    if expected != Some(selected.revision)
        || !(1..=MAX_REVISION).contains(&selected.revision)
        || !(1..=MAX_REVISION).contains(&admission.header.expected_revision)
        || turn.key.workspace.get() != selected.workspace_id
        || turn.key.epoch.get() != selected.workspace_epoch
        || fact.grant_id == 0
        || !(1..=admission.header.expected_revision).contains(&fact.revision)
        || fact.scope_sha256 == [0; 32]
        || admission.call_sha256 == [0; 32]
        || admission.call_sha256 != call.request_sha256()
        || admission.review_sha256 == [0; 32]
        || admission.review_sha256 != admission.expected_review_sha256()
        || admission.grant != fact
    {
        return Err(HostError::ScopeChanged);
    }
    Ok(())
}

#[allow(dead_code)]
fn grant_fact(grant: &VerifiedLiveProjectGrant<'_>) -> ProjectFact {
    ProjectFact {
        grant_id: grant.grant_id,
        revision: grant.acquired_revision,
        scope_sha256: grant.scope_sha256,
    }
}

#[allow(dead_code)]
fn initial_binding_matches(
    initial: &InitialBinding,
    selection: &ModelSelection,
    exact_request_sha256: [u8; 32],
) -> bool {
    exact_request_sha256 != [0; 32]
        && initial.request_sha256 == exact_request_sha256
        && initial.context_sha256 != [0; 32]
        && initial.context_sha256 == selection.context_sha256
        && initial.profile.id().get() == selection.profile_id
        && initial.profile.revision() == selection.profile_revision
        && initial.model.as_str() == selection.model
}

// Same actor, same grant and exact selected revision at BOTH stages; this
// checks actual live identity but never asserts a Requested or tag25 commit.
#[allow(dead_code)]
fn current_for(
    actor: &CatalogActor,
    grant: &VerifiedLiveProjectGrant<'_>,
    admission: Admission,
    call: &ParsedCall,
    stage: ComparisonStage,
) -> Result<ModelSelection, HostError> {
    compare_grant(grant.scope, grant_fact(grant), admission, call, stage)?;
    let t = admission.header.turn;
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
    Ok(readback.binding.selection)
}

#[allow(dead_code)]
fn current(
    actor: &CatalogActor,
    grant: &VerifiedLiveProjectGrant<'_>,
    admitted: &AdmittedLocalTool,
) -> Result<(), HostError> {
    current_for(
        actor,
        grant,
        admitted.admission,
        &admitted.call,
        ComparisonStage::AfterCommittedAdmission,
    )
    .map(|_| ())
}

/// Move-only native comparison for an upcoming C5 actor-issued Requested
/// challenge. The real live ProjectGrant guard and provider evidence remain
/// retained; scalar hashes cannot replace their ownership. No serialization,
/// clone, approval, tag25 write, local file operation or disclosure.
///
/// IMPORTANT: C4b ordinary v7 compatibility cannot commit Requested/tag25.
/// This type intentionally exposes only revalidation and potential display,
/// not a native decision API. The future C5 native owner must separately
/// require its actual fresh actor challenge and exact worker incarnation;
/// only that owner may then display consent and construct a committed
/// AdmittedLocalTool from the unique positive actor permit. Never display
/// this plan merely because a caller constructed an Admission candidate.
#[allow(dead_code)]
pub(crate) struct PendingLocalReadReview<'a> {
    actor: &'a CatalogActor,
    grant: VerifiedLiveProjectGrant<'a>,
    evidence: VerifiedInitialToolRequest,
    witness: &'a InitialPreparationWitness,
    admission: Admission,
}

#[allow(dead_code)]
impl<'a> PendingLocalReadReview<'a> {
    pub(crate) fn prepare(
        actor: &'a CatalogActor,
        grant: VerifiedLiveProjectGrant<'a>,
        evidence: VerifiedInitialToolRequest,
        witness: &'a InitialPreparationWitness,
        admission: Admission,
    ) -> Result<Self, HostError> {
        let plan = Self {
            actor,
            grant,
            evidence,
            witness,
            admission,
        };
        plan.revalidate()?;
        Ok(plan)
    }

    /// The eventual trusted native owner calls before AND after the OS
    /// dialog, while the same grant/actor/evidence remain held. Caller still
    /// owes the unique live C5 Requested challenge; this is not approval.
    pub(crate) fn revalidate(&self) -> Result<(), HostError> {
        if !self.evidence.matches_preparation_witness(self.witness) {
            return Err(HostError::ScopeChanged);
        }
        let binding = self.evidence.binding();
        let selection = current_for(
            self.actor,
            &self.grant,
            self.admission,
            self.evidence.call(),
            ComparisonStage::BeforeAdmission,
        )?;
        if !initial_binding_matches(
            &binding,
            &selection,
            self.admission.header.turn.initial_request_sha256,
        ) {
            return Err(HostError::ScopeChanged);
        }
        Ok(())
    }

    /// Presentation only. No native dialog is invoked here. Once C5 can
    /// verify the actual same-actor Requested challenge, its trusted owner
    /// can use this exact prompt in the existing native consent adapter.
    pub(crate) fn presentation(&self) -> Result<ConsentText, HostError> {
        self.revalidate()?;
        project_tool_presentation::local(self.grant.scope, self.admission, self.evidence.call())
            .ok_or(HostError::Refused)
    }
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
    fn candidate_scope_comparison_never_equals_committed_admission() {
        use pixh_provider::registry::{ModelId, ProfileId, ProfileVersion};
        let call = ParsedCall::from_complete_fields(
            "fixture-call".into(),
            Tool::ReadText.name(),
            r#"{"components":["doc.txt"]}"#.into(),
        )
        .unwrap();
        // Synthetic scalar comparison only: no actor, retained provider
        // evidence, grant, approval or AdmittedLocalTool is constructed.
        let selected = CurrentWorkspace {
            workspace_id: 4,
            workspace_epoch: 7,
            revision: 13,
        };
        let fact = ProjectFact {
            grant_id: 12,
            revision: 7,
            scope_sha256: [12; 32],
        };
        let mut admission = Admission {
            header: Header {
                expected_revision: 13,
                turn: TurnIdentity {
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
                },
            },
            call_sha256: call.request_sha256(),
            grant: fact,
            review_sha256: [0; 32],
        };
        admission.review_sha256 = admission.expected_review_sha256();
        let before = ComparisonStage::BeforeAdmission;
        let after = ComparisonStage::AfterCommittedAdmission;
        let committed = CurrentWorkspace {
            revision: 14,
            ..selected
        };
        assert_eq!(
            compare_grant(selected, fact, admission, &call, before),
            Ok(())
        );
        assert_eq!(
            compare_grant(selected, fact, admission, &call, after),
            Err(HostError::ScopeChanged)
        );
        assert_eq!(
            compare_grant(committed, fact, admission, &call, before),
            Err(HostError::ScopeChanged)
        );
        // Scalar post-state comparator acceptance is NOT a minted permit.
        assert_eq!(
            compare_grant(committed, fact, admission, &call, after),
            Ok(())
        );
        for wrong in [
            CurrentWorkspace {
                revision: 12,
                ..selected
            },
            CurrentWorkspace {
                workspace_id: 5,
                ..selected
            },
            CurrentWorkspace {
                workspace_epoch: 8,
                ..selected
            },
        ] {
            assert_eq!(
                compare_grant(wrong, fact, admission, &call, before),
                Err(HostError::ScopeChanged)
            );
        }
        for wrong in [
            ProjectFact {
                grant_id: 13,
                ..fact
            },
            ProjectFact {
                revision: 8,
                ..fact
            },
            ProjectFact {
                scope_sha256: [2; 32],
                ..fact
            },
        ] {
            assert_eq!(
                compare_grant(selected, wrong, admission, &call, before),
                Err(HostError::ScopeChanged)
            );
        }
        let different_wire = ParsedCall::from_complete_fields(
            "fixture-call".into(),
            Tool::ReadText.name(),
            r#"{ "components": ["doc.txt"] }"#.into(),
        )
        .unwrap();
        assert_eq!(
            compare_grant(selected, fact, admission, &different_wire, before),
            Err(HostError::ScopeChanged)
        );
        let mut wrong_review = admission;
        wrong_review.review_sha256 = [3; 32];
        assert_eq!(
            compare_grant(selected, fact, wrong_review, &call, before),
            Err(HostError::ScopeChanged)
        );

        let selection = ModelSelection {
            profile_id: 8,
            profile_revision: 9,
            model: "fixture".into(),
            context_sha256: [5; 32],
        };
        let initial = InitialBinding {
            profile: ProfileVersion::new(ProfileId::from_raw(8).unwrap(), 9).unwrap(),
            model: ModelId::new("fixture").unwrap(),
            context_sha256: [5; 32],
            request_sha256: [11; 32],
        };
        assert!(initial_binding_matches(&initial, &selection, [11; 32]));
        assert!(!initial_binding_matches(&initial, &selection, [12; 32]));
        for wrong in [
            ModelSelection {
                profile_id: 7,
                ..selection.clone()
            },
            ModelSelection {
                profile_revision: 10,
                ..selection.clone()
            },
            ModelSelection {
                model: "other".into(),
                ..selection.clone()
            },
            ModelSelection {
                context_sha256: [6; 32],
                ..selection.clone()
            },
        ] {
            assert!(!initial_binding_matches(&initial, &wrong, [11; 32]));
        }
    }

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
