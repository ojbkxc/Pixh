//! Exact provider request identity shared by native model and future team
//! owners. A successful comparison never grants consent, admits a run, or
//! authenticates a renderer. PreparedExecution remains move-only.
#[cfg(any(test, feature = "native-team-execution-rehearsal"))]
use pixh_provider::registry::execution::PreparedExecution;
use pixh_provider::registry::{
    ModelId, ProfileVersion, ProviderRegistry, execution::CompletionEvidence,
};
use pixh_store::ModelSelection;

fn matches_identity(
    selection: &ModelSelection,
    expected_request_sha256: [u8; 32],
    version: ProfileVersion,
    model: &ModelId,
    context_sha256: [u8; 32],
    actual_request_sha256: [u8; 32],
) -> bool {
    version.id().get() == selection.profile_id
        && version.revision() == selection.profile_revision
        && model.as_str() == selection.model
        && context_sha256 == selection.context_sha256
        && actual_request_sha256 == expected_request_sha256
}

/// Candidate shared pre-arm check. Test-only until the actual team actor and
/// native worker are connected. Getters prove identity, not registry
/// incarnation or approval; that requires the live worker's own challenge.
#[cfg(any(test, feature = "native-team-execution-rehearsal"))]
pub(crate) fn matches_prepared(
    selection: &ModelSelection,
    expected_request_sha256: [u8; 32],
    prepared: &PreparedExecution,
) -> bool {
    matches_identity(
        selection,
        expected_request_sha256,
        prepared.profile_version(),
        prepared.model(),
        prepared.context_sha256(),
        prepared.request_sha256(),
    )
}

/// Only full provider-confirmed completion from the original registry and
/// exact request may progress to the owner's durable result gate. This
/// comparison does not verify run/fence or persist any result.
pub(crate) fn matches_completion(
    registry: &ProviderRegistry,
    selection: &ModelSelection,
    expected_request_sha256: [u8; 32],
    evidence: &CompletionEvidence,
) -> bool {
    evidence.belongs_to(registry)
        && matches_identity(
            selection,
            expected_request_sha256,
            evidence.profile_version(),
            evidence.model(),
            evidence.context_sha256(),
            evidence.request_sha256(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_provider::{
        profile::AuthenticationMode, registry::ApprovedProfile, transport::Endpoint,
    };
    use serde_json::json;
    use std::{io::ErrorKind, net::TcpListener};

    #[test]
    fn real_provider_challenge_matches_exact_preparation_without_dispatch() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut registry = ProviderRegistry::new();
        let summary = registry
            .create(ApprovedProfile::confirmed_by_host(
                Endpoint::loopback_http(&format!(
                    "http://{}/v1/chat/completions",
                    listener.local_addr().unwrap()
                ))
                .unwrap(),
                ModelId::new("fixture-model").unwrap(),
                AuthenticationMode::Anonymous,
            ))
            .unwrap();
        let context = [7; 32];
        let challenge=registry.dispatch_consent_challenge(summary.version,context,summary.model.clone(),
            json!({"model":"fixture-model","stream":true,"n":1,"messages":[{"role":"user","content":"Fixed local team fixture"}]})).unwrap();
        let (selection, request_hash) = {
            let view = registry.dispatch_consent_view(&challenge).unwrap();
            (
                ModelSelection {
                    profile_id: view.profile_version().id().get(),
                    profile_revision: view.profile_version().revision(),
                    model: view.model().as_str().to_owned(),
                    context_sha256: view.context_sha256(),
                },
                view.request_sha256(),
            )
        };
        assert_eq!(selection.profile_id, summary.version.id().get());
        assert_eq!(selection.profile_revision, summary.version.revision());
        assert_eq!(selection.context_sha256, context);
        assert!(matches!(listener.accept(),Err(e) if e.kind()==ErrorKind::WouldBlock));
        // Test-only affirmative decision seam: no OS dialog or dispatch.
        let prepared = registry.confirm_dispatch_by_host(challenge).unwrap();
        assert!(matches_prepared(&selection, request_hash, &prepared));
        assert_eq!(request_hash, prepared.request_sha256());
        for change in [
            (|s: &mut ModelSelection| s.profile_id += 1) as fn(&mut ModelSelection),
            |s: &mut ModelSelection| s.profile_revision += 1,
            |s: &mut ModelSelection| s.model = "wrong-model".into(),
            |s: &mut ModelSelection| s.context_sha256[0] ^= 1,
        ] {
            let mut wrong = selection.clone();
            change(&mut wrong);
            assert!(!matches_prepared(&wrong, request_hash, &prepared));
        }
        let mut wrong_hash = request_hash;
        wrong_hash[0] ^= 1;
        assert!(!matches_prepared(&selection, wrong_hash, &prepared));
        drop(prepared);
        assert!(matches!(listener.accept(),Err(e) if e.kind()==ErrorKind::WouldBlock));
    }
}
