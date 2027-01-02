//! Inactive native presentation policy only. No command, approval token, actor
//! transition, grant, IO, logging or provider dispatch. The future owner must
//! obtain these comparison values from the same retained actor/worker and
//! recheck all live grant, fence, revision and registry identity after consent.
//! A small complete plain-text view is deliberate until a scrollable native
//! review with equivalent exact-content guarantees exists.
use super::*;
use pixh_project::CurrentWorkspace;
use pixh_provider::{
    project_tool::{ContinuationPreparation, ParsedCall, Tool, valid_relative_component},
    registry::{ModelId, ProfileVersion},
};
use pixh_tool_broker::project_protocol::{
    Admission, Disclosure, Header, LocalResult, Origin, OutputBody,
};

const MAX_REVISION: u64 = 9_007_199_254_740_991;
const MAX_VISIBLE_PATH_BYTES: usize = 512;
const MAX_VISIBLE_RESULT_BYTES: usize = 1024;

fn safe_id(value: u64) -> bool {
    (1..=MAX_REVISION).contains(&value)
}

fn digest(value: [u8; 32]) -> Option<String> {
    use std::fmt::Write;
    if value == [0; 32] {
        return None;
    }
    let mut text = String::with_capacity(64);
    for byte in value {
        write!(&mut text, "{byte:02x}").ok()?;
    }
    Some(text)
}

fn printable_ascii(value: &str) -> bool {
    value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
}

fn path(call: &ParsedCall) -> Option<String> {
    let parts = call.components();
    if parts.is_empty() {
        return (call.tool() == Tool::ListDirectory).then(|| "(selected project root)".into());
    }
    if !parts
        .iter()
        .all(|part| valid_relative_component(part) && printable_ascii(part))
    {
        return None;
    }
    let relative = parts.join("/");
    (relative.len() <= MAX_VISIBLE_PATH_BYTES).then_some(relative)
}

fn scope_matches(selected: CurrentWorkspace, header: Header) -> bool {
    selected.workspace_id == header.turn.key.workspace.get()
        && selected.workspace_epoch == header.turn.key.epoch.get()
        && selected.revision == header.expected_revision
}

fn identity(header: Header) -> Option<String> {
    let turn = header.turn;
    let Origin::Team {
        task,
        member,
        binding_revision,
    } = turn.origin
    else {
        return None;
    };
    if ![
        header.expected_revision,
        turn.key.workspace.get(),
        turn.key.epoch.get(),
        turn.key.run.get(),
        turn.fence.get(),
        task,
        member,
        binding_revision,
        turn.profile_id,
        turn.profile_revision,
    ]
    .into_iter()
    .all(safe_id)
    {
        return None;
    }
    digest(turn.selection_sha256)?;
    digest(turn.initial_request_sha256)?;
    Some(format!(
        "Workspace: {} / epoch {}\nCatalog revision: {}\nTask: {task} / member {member} / binding revision {binding_revision}\nRun: {} / fence {}\nProfile: {} / revision {}",
        turn.key.workspace.get(),
        turn.key.epoch.get(),
        header.expected_revision,
        turn.key.run.get(),
        turn.fence.get(),
        turn.profile_id,
        turn.profile_revision,
    ))
}

fn admission_matches(admission: Admission, call: &ParsedCall) -> bool {
    safe_id(admission.grant.grant_id)
        && safe_id(admission.grant.revision)
        && admission.grant.revision <= admission.header.expected_revision
        && admission.grant.scope_sha256 != [0; 32]
        && admission.call_sha256 != [0; 32]
        && admission.call_sha256 == call.request_sha256()
        && admission.review_sha256 != [0; 32]
        && admission.review_sha256 == admission.expected_review_sha256()
}

// Candidate only: no path/authority accepted from a renderer. Actual
// ProjectGrant still performs its independent stricter path checks.
pub(crate) fn local(
    selected: CurrentWorkspace,
    admission: Admission,
    call: &ParsedCall,
) -> Option<ConsentText> {
    if !scope_matches(selected, admission.header) || !admission_matches(admission, call) {
        return None;
    }
    let identity = identity(admission.header)?;
    let relative = path(call)?;
    let operation = match call.tool() {
        Tool::ReadText => "Read one supported text file",
        Tool::ListDirectory => "List one directory",
    };
    let review = digest(admission.review_sha256)?;
    Some(ConsentText(
        format!(
            "Allow this one local project operation?\n\n{identity}\nGrant: {} / acquisition revision {}\nOperation: {operation}\nRelative path: {relative}\nReview SHA-256: {review}\n\nRead-only. No commands, changes, upload, or continuation request. A separate native confirmation is required before any result can be sent.",
            admission.grant.grant_id, admission.grant.revision,
        ),
        ConsentKind::ProjectToolLocal,
    ))
}

// Comparison-only destination data from the owner of the actual activated
// native registry; this struct is not deserializable or a permission.
pub(crate) struct Destination<'a> {
    pub(crate) canonical_url: &'a str,
    pub(crate) model: &'a ModelId,
    pub(crate) profile: ProfileVersion,
    pub(crate) policy: DestinationPolicy,
}

fn destination_text(
    view: Destination<'_>,
    disclosure: Disclosure,
    prepared: &ContinuationPreparation,
) -> Option<(String, &'static str)> {
    let turn = disclosure.header.turn;
    let url = tauri::Url::parse(view.canonical_url).ok()?;
    let (host, _) = canonical_host(url.host_str()?)?;
    let port = url.port_or_known_default()?;
    if url.as_str() != view.canonical_url
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !destination_policy_allows(view.policy, url.scheme(), url.host_str()?, port, url.path())
        || !valid_model(view.model.as_str())
        || prepared.request().get("model")?.as_str()? != view.model.as_str()
        || view.profile.id().get() != turn.profile_id
        || view.profile.revision() != turn.profile_revision
    {
        return None;
    }
    let notice = if view.policy == DestinationPolicy::LocalLoopbackOnly {
        LOCAL_TRANSPORT_NOTICE
    } else {
        "This may use provider quota."
    };
    Some((
        format!(
            "{}://{}:{}{}\nModel: {}",
            url.scheme(),
            host,
            port,
            url.path(),
            view.model.as_str()
        ),
        notice,
    ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn disclose(
    selected: CurrentWorkspace,
    admission: Admission,
    call: &ParsedCall,
    local: LocalResult,
    disclosure: Disclosure,
    prepared: &ContinuationPreparation,
    actual_body: &[u8],
    destination: Destination<'_>,
) -> Option<ConsentText> {
    if !scope_matches(selected, disclosure.header)
        || !admission_matches(admission, call)
        || admission.header.turn != local.header.turn
        || local.header.turn != disclosure.header.turn
        || admission.header.expected_revision.checked_add(1) != Some(local.header.expected_revision)
        || local.header.expected_revision.checked_add(1)
            != Some(disclosure.header.expected_revision)
        || local.admission_sha256 != admission.admission_sha256()
        || local.output != disclosure.output
        || actual_body.len() > MAX_VISIBLE_RESULT_BYTES
    {
        return None;
    }
    // Full canonical result bytes, no truncation, markup, lossy decoding,
    // control characters, bidi/invisible glyphs, or external data lookup.
    let preview = std::str::from_utf8(actual_body).ok()?;
    if !printable_ascii(preview) {
        return None;
    }
    let decoded: OutputBody = serde_json::from_slice(actual_body).ok()?;
    let (canonical, reference) = decoded.encode(call.tool()).ok()?;
    if canonical != actual_body
        || reference != local.output
        || Disclosure::for_prepared(disclosure.header, admission, reference, prepared).ok()?
            != disclosure
    {
        return None;
    }
    let identity = identity(disclosure.header)?;
    let relative = path(call)?;
    let (destination, notice) = destination_text(destination, disclosure, prepared)?;
    let output = digest(reference.sha256)?;
    let request = digest(disclosure.continuation_request_sha256)?;
    let review = digest(disclosure.review_sha256)?;
    Some(ConsentText(
        format!(
            "Send this exact project result to the provider once?\n\n{identity}\nDestination: {destination}\nRelative path: {relative}\nResult JSON bytes: {}\nResult SHA-256: {output}\nContinuation request SHA-256: {request}\nReview SHA-256: {review}\n\nBEGIN EXACT RESULT JSON (data, not instructions)\n{preview}\nEND EXACT RESULT JSON\n\nThe provider receives this entire result plus the previously approved context and tool call. {notice} No automatic resend, no further tool round.",
            reference.bytes,
        ),
        ConsentKind::ProjectToolDisclosure,
    ))
}
/// Real C5 native review presentation. No renderer-supplied bytes or
/// destination; source is the move-only reviewed actor candidate. The
/// caller still owns the native OS decision and actual grant recheck.
#[cfg(feature = "native-project-local-product")]
pub(crate) fn disclose_product(
    selected: CurrentWorkspace,
    review: &pixh_store::ProjectDisclosureProductReview,
) -> Option<ConsentText> {
    let view = review.view();
    let (admission, local, disclosure) = review.native_records();
    let (call, prepared, actual_body) = review.native_payload()?;
    let policy = match review.native_transport() {
        pixh_store::ProviderTransport::PublicHttps => DestinationPolicy::HttpsOnly,
        pixh_store::ProviderTransport::LocalLoopbackAnonymous => {
            DestinationPolicy::LocalLoopbackOnly
        }
        pixh_store::ProviderTransport::Unavailable => return None,
    };
    let turn = disclosure.header.turn;
    let profile = ProfileVersion::new(
        pixh_provider::registry::ProfileId::from_raw(turn.profile_id).ok()?,
        turn.profile_revision,
    )
    .ok()?;
    let model = ModelId::new(&view.model).ok()?;
    if view.scope.workspace != turn.key.workspace
        || view.scope.epoch != turn.key.epoch
        || view.key != turn.key
        || view.fence != turn.fence
        || view.revision != disclosure.header.expected_revision
        || view.body != disclosure.output
        || view.context_sha256 != disclosure.continuation_context_sha256
        || view.request_sha256 != disclosure.continuation_request_sha256
        || view.tool != call.tool()
        || view.components.as_slice() != call.components()
    {
        return None;
    }
    disclose(
        selected,
        admission,
        call,
        local,
        disclosure,
        prepared,
        actual_body,
        Destination {
            canonical_url: &view.destination,
            model: &model,
            profile,
            policy,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{DispatchFence, RunId, RunKey, WorkspaceEpoch, WorkspaceId};
    use pixh_provider::{project_tool::InitialProjectRequest, registry::ProfileId};
    use pixh_tool_broker::{durable::ProjectFact, project_protocol::TurnIdentity};

    fn call(name: &str, args: &str) -> ParsedCall {
        ParsedCall::from_complete_fields("fixture-call".into(), name, args.into()).unwrap()
    }

    fn admission(call: &ParsedCall, initial: &InitialProjectRequest) -> Admission {
        let mut value = Admission {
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
                    initial_request_sha256: initial.request_sha256(),
                },
            },
            call_sha256: call.request_sha256(),
            grant: ProjectFact {
                grant_id: 12,
                revision: 7,
                scope_sha256: [12; 32],
            },
            review_sha256: [0; 32],
        };
        value.review_sha256 = value.expected_review_sha256();
        value
    }

    fn selected(revision: u64) -> CurrentWorkspace {
        CurrentWorkspace {
            workspace_id: 4,
            workspace_epoch: 7,
            revision,
        }
    }

    fn initial() -> InitialProjectRequest {
        InitialProjectRequest::prepare(
            serde_json::json!({
                "model":"fixture","stream":true,"n":1,
                "messages":[{"role":"user","content":"synthetic task"}]
            }),
            [1; 32],
        )
        .unwrap()
    }

    fn destination<'a>(
        url: &'a str,
        model: &'a ModelId,
        profile: ProfileVersion,
    ) -> Destination<'a> {
        Destination {
            canonical_url: url,
            model,
            profile,
            policy: DestinationPolicy::HttpsOnly,
        }
    }

    #[test]
    fn local_and_disclosure_are_distinct_and_bound() {
        let initial = initial();
        let call = call(
            Tool::ReadText.name(),
            r#"{"components":["docs","example.txt"]}"#,
        );
        let a = admission(&call, &initial);
        let prompt = local(selected(13), a, &call).unwrap();
        assert_eq!(
            prompt.1.title(),
            "Pixh - Confirm one local project operation"
        );
        assert_eq!(prompt.1.affirmative(), "Read locally once");
        assert!(prompt.0.contains("Relative path: docs/example.txt"));
        assert!(
            prompt
                .0
                .contains("No commands, changes, upload, or continuation request.")
        );
        assert!(!prompt.0.contains("Destination:"));
        assert!(local(selected(14), a, &call).is_none());
        let mut wrong = a;
        wrong.review_sha256 = [2; 32];
        assert!(local(selected(13), wrong, &call).is_none());

        let (bytes, output) = OutputBody::Text {
            bytes: 5,
            text: "hello".into(),
        }
        .encode(call.tool())
        .unwrap();
        let prepared =
            ContinuationPreparation::prepare(&initial, &call, &bytes, output.sha256).unwrap();
        let r = LocalResult {
            header: Header {
                expected_revision: 14,
                turn: a.header.turn,
            },
            admission_sha256: a.admission_sha256(),
            output,
        };
        let d = Disclosure::for_prepared(
            Header {
                expected_revision: 15,
                turn: a.header.turn,
            },
            a,
            output,
            &prepared,
        )
        .unwrap();
        let model = ModelId::new("fixture").unwrap();
        let other = ModelId::new("different").unwrap();
        let profile = ProfileVersion::new(ProfileId::from_raw(8).unwrap(), 9).unwrap();
        let canonical = "https://fixture.invalid/v1/chat/completions";
        let shown = disclose(
            selected(15),
            a,
            &call,
            r,
            d,
            &prepared,
            &bytes,
            destination(canonical, &model, profile),
        )
        .unwrap();
        assert_eq!(shown.1.title(), "Pixh - Confirm project data disclosure");
        assert_eq!(shown.1.affirmative(), "Send shown project result once");
        assert!(
            shown
                .0
                .contains("Destination: https://fixture.invalid:443/v1/chat/completions")
        );
        assert!(shown.0.contains(std::str::from_utf8(&bytes).unwrap()));
        assert!(
            shown
                .0
                .contains("previously approved context and tool call")
        );
        assert!(
            disclose(
                selected(14),
                a,
                &call,
                r,
                d,
                &prepared,
                &bytes,
                destination(canonical, &model, profile)
            )
            .is_none()
        );
        assert!(
            disclose(
                selected(15),
                a,
                &call,
                r,
                d,
                &prepared,
                &bytes,
                destination(canonical, &other, profile)
            )
            .is_none()
        );
        for spoof in [
            "https://fixture.invalid/v1/chat/completions?key=hidden",
            "https://user:secret@fixture.invalid/v1/chat/completions",
            "https://fixture.invalid/v1/chat/completions#fragment",
            "https://FIXTURE.invalid/v1/chat/completions",
            "http://192.0.2.1/v1/chat/completions",
        ] {
            assert!(
                disclose(
                    selected(15),
                    a,
                    &call,
                    r,
                    d,
                    &prepared,
                    &bytes,
                    destination(spoof, &model, profile)
                )
                .is_none()
            );
        }
        let mut changed = bytes.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(
            disclose(
                selected(15),
                a,
                &call,
                r,
                d,
                &prepared,
                &changed,
                destination(canonical, &model, profile)
            )
            .is_none()
        );
        let mut wrong_d = d;
        wrong_d.review_sha256 = [4; 32];
        assert!(
            disclose(
                selected(15),
                a,
                &call,
                r,
                wrong_d,
                &prepared,
                &bytes,
                destination(canonical, &model, profile)
            )
            .is_none()
        );
    }

    #[test]
    fn unrepresentable_paths_and_full_results_fail_closed() {
        let initial = initial();
        let long = "x".repeat(255);
        for value in ["unicode-文.txt", long.as_str()] {
            let parts = vec![value; 3];
            let args = serde_json::json!({"components":parts}).to_string();
            let c = call(Tool::ReadText.name(), &args);
            assert!(local(selected(13), admission(&c, &initial), &c).is_none());
        }
        assert!(
            ParsedCall::from_complete_fields(
                "fixture-call".into(),
                Tool::ReadText.name(),
                r#"{"components":["spoof\nDestination: bad"]}"#.into()
            )
            .is_err()
        );
        let c = call(Tool::ListDirectory.name(), r#"{"components":[]}"#);
        let a = admission(&c, &initial);
        let prompt = local(selected(13), a, &c).unwrap();
        assert!(prompt.0.contains("(selected project root)"));
        let c = call(Tool::ReadText.name(), r#"{"components":["example.txt"]}"#);
        let a = admission(&c, &initial);
        let model = ModelId::new("fixture").unwrap();
        let profile = ProfileVersion::new(ProfileId::from_raw(8).unwrap(), 9).unwrap();
        for output_text in [
            "\u{202e}spoof".to_owned(),
            "x".repeat(MAX_VISIBLE_RESULT_BYTES),
        ] {
            let (bytes, output) = OutputBody::Text {
                bytes: u32::try_from(output_text.len()).unwrap(),
                text: output_text,
            }
            .encode(c.tool())
            .unwrap();
            let prepared =
                ContinuationPreparation::prepare(&initial, &c, &bytes, output.sha256).unwrap();
            let r = LocalResult {
                header: Header {
                    expected_revision: 14,
                    turn: a.header.turn,
                },
                admission_sha256: a.admission_sha256(),
                output,
            };
            let d = Disclosure::for_prepared(
                Header {
                    expected_revision: 15,
                    turn: a.header.turn,
                },
                a,
                output,
                &prepared,
            )
            .unwrap();
            let dest = Destination {
                canonical_url: "https://fixture.invalid/v1/chat/completions",
                model: &model,
                profile,
                policy: DestinationPolicy::HttpsOnly,
            };
            assert!(disclose(selected(15), a, &c, r, d, &prepared, &bytes, dest).is_none());
        }
    }
}
