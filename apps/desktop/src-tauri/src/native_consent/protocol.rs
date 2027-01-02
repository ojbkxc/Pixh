//! Actual native-only Anthropic consent text from the retained actor/worker
//! proofs. No renderer-supplied approval, key, or editable display fields.
use super::{ConsentKind, ConsentText};
use pixh_provider::registry::protocol::ProfileDraft;
use pixh_store::{
    ProfileState, ProtocolActorChangePreview, ProtocolActorMigrationPreview,
    ProtocolActorOperation, ProtocolModelMigrationPreview, ProtocolModelRecoveryPreview,
    ProtocolModelSetupState, ProtocolModelStorage, ProviderCredentialPolicy, ProviderProtocol,
};
const SAFE_REV: u64 = 9_007_199_254_740_991;
fn digest(value: [u8; 32]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn valid_rev(value: u64) -> bool {
    value <= SAFE_REV
}
fn route(destination: &str, model: &str) -> bool {
    ProfileDraft::https(
        ProviderProtocol::AnthropicMessages,
        destination,
        model,
        ProviderCredentialPolicy::FreshAnthropicApiKey,
    )
    .is_ok()
}
impl ConsentText {
    pub(crate) fn protocol_storage(preview: &ProtocolModelMigrationPreview) -> Option<Self> {
        valid_rev(preview.revision()).then(|| Self(format!(
            "Upgrade this entire local conversation catalog to the explicit Anthropic Messages storage mode?\n\nCatalog revision: {}\nJournal SHA-256: {}\nStorage schema: v3 -> v8\n\nPixh will create and verify a private backup. Existing messages remain local. Older ordinary builds cannot open v8; Team and project-tool storage are not migrated by this operation. This only changes local storage, and ends any old session model permission. It does not enable a provider, save a key, send a request, or approve later requests.",
            preview.revision(),digest(preview.journal_sha256())
        ),ConsentKind::Setup))
    }
    pub(crate) fn protocol_enable(state: ProtocolModelSetupState) -> Option<Self> {
        (state.storage == ProtocolModelStorage::ProtocolV8 && !state.runtime_enabled
            && state.unresolved_runs == 0 && valid_rev(state.revision)).then(|| Self(format!(
            "Enable Anthropic Messages model configuration for this Pixh session?\n\nVerified existing v8 storage, catalog revision: {}\nYour conversations stay local. This will not migrate storage, send a request, or retain an API key across restart. Every provider activation and every send must be separately approved.",state.revision
        ),ConsentKind::Enable))
    }
    pub(crate) fn protocol_metadata_migration(
        preview: &ProtocolActorMigrationPreview,
    ) -> Option<Self> {
        (valid_rev(preview.global_revision()) && valid_rev(preview.provider_revision())).then(|| Self(format!(
            "Upgrade the local provider metadata catalog to explicitly record protocol and credential policy?\n\nConversation revision: {}\nProvider revision: {}\nExisting profiles: {}\nMetadata SHA-256: {}\n\nPixh will create and verify a private backup. Only provider metadata will be migrated; no credentials, activation, provider request or automatic fallback is approved.",
            preview.global_revision(),preview.provider_revision(),preview.profile_count(),digest(preview.before_sha256())
        ),ConsentKind::Setup))
    }
    pub(crate) fn protocol_create(
        destination: &str,
        model: &str,
        revision: u64,
        provider_revision: u64,
    ) -> Option<Self> {
        (valid_rev(revision) && valid_rev(provider_revision) && route(destination,model)).then(|| Self(format!(
            "Save this disabled Anthropic Messages provider configuration?\n\nDestination: {destination}\nModel: {model}\nAuthentication: fresh API key, in memory only during a separately approved activation.\nConversation revision: {revision}\nProvider revision: {provider_revision}\n\nNo provider request, key storage or automatic activation.",
        ),ConsentKind::Setup))
    }
    pub(crate) fn protocol_profile_change(preview: &ProtocolActorChangePreview) -> Option<Self> {
        let meta = preview.metadata();
        let summary = meta.summary();
        if summary.protocol != ProviderProtocol::AnthropicMessages
            || summary.credential_policy != ProviderCredentialPolicy::FreshAnthropicApiKey
            || !valid_rev(preview.global_revision())
            || !valid_rev(meta.catalog_revision())
            || summary.version.id == 0
            || summary.version.revision == 0
            || !valid_rev(summary.version.revision)
            || !route(meta.destination(), &summary.model)
        {
            return None;
        }
        let operation = match preview.operation() {
            ProtocolActorOperation::ChangeState(ProfileState::Enabled) => {
                "Enable this saved Anthropic provider metadata?"
            }
            ProtocolActorOperation::ChangeState(ProfileState::Disabled) => {
                "Disable this saved Anthropic provider metadata?"
            }
            ProtocolActorOperation::ChangeState(ProfileState::Removed) => {
                "Remove this saved Anthropic provider metadata?"
            }
            ProtocolActorOperation::ActivateGeneration => {
                "Activate this exact Anthropic provider for the current session using the fresh API key you entered?"
            }
        };
        Some(Self(
            format!(
                "{operation}\n\nDestination: {}\nProtocol: Anthropic Messages\nModel: {}\nProfile: {} (revision {})\nConversation revision: {}\nProvider catalog revision: {}\n\nThe key is memory-only and will not be displayed or saved. No model request is sent by this operation. Any later send requires separate native approval.",
                meta.destination(),
                summary.model,
                summary.version.id,
                summary.version.revision,
                preview.global_revision(),
                meta.catalog_revision()
            ),
            ConsentKind::Setup,
        ))
    }
    pub(crate) fn protocol_disconnect(meta: &pixh_store::ProtocolProviderMetadata) -> Option<Self> {
        let row = meta.summary();
        if row.protocol != ProviderProtocol::AnthropicMessages
            || row.credential_policy != ProviderCredentialPolicy::FreshAnthropicApiKey
            || row.version.id == 0
            || row.version.revision == 0
            || !valid_rev(row.version.revision)
            || !valid_rev(meta.catalog_revision())
            || !route(meta.destination(), &row.model)
        {
            return None;
        }
        Some(Self(
            format!(
                "Disconnect this exact idle Anthropic provider for the current session?\n\nDestination: {}\nModel: {}\nProfile: {} (revision {})\nProvider catalog revision: {}\n\nPixh will stop and join its worker and discard the in-memory key. Saved metadata remains. No remote request, remote cancellation, or future activation is authorized.",
                meta.destination(),
                row.model,
                row.version.id,
                row.version.revision,
                meta.catalog_revision()
            ),
            ConsentKind::Disconnect,
        ))
    }
    pub(crate) fn protocol_send(
        view: &pixh_runtime::worker::ProtocolConsentDisplay,
    ) -> Option<Self> {
        let r = view.request;
        if view.protocol != ProviderProtocol::AnthropicMessages
            || view.credential_policy != ProviderCredentialPolicy::FreshAnthropicApiKey
            || !route(&view.destination, &view.model)
            || !valid_rev(r.expected_revision)
            || !valid_rev(r.provider_catalog_revision)
            || r.provider.id == 0
            || r.provider.revision == 0
            || !valid_rev(r.provider.revision)
            || !(1..=1024).contains(&view.message_count)
            || !(1..=1024 * 1024).contains(&view.content_bytes)
            || r.max_tokens == 0
        {
            return None;
        }
        Some(Self(
            format!(
                "Send this selected conversation context to the Anthropic Messages provider once?\n\nDestination: {}\nProtocol: Anthropic Messages\nModel: {}\nProfile: {} (revision {})\nProvider catalog revision: {}\nWorkspace: {} / epoch {}\nUser message: {} / catalog revision {}\nContext: {} messages, {} content bytes\nMax output tokens: {}\nRequest SHA-256: {}\nConsent SHA-256: {}\n\nThis may use provider quota. No automatic resend, alternate protocol or fallback.",
                view.destination,
                view.model,
                r.provider.id,
                r.provider.revision,
                r.provider_catalog_revision,
                r.scope.workspace.get(),
                r.scope.epoch.get(),
                r.user_message.get(),
                r.expected_revision,
                view.message_count,
                view.content_bytes,
                r.max_tokens,
                digest(view.request_sha256),
                digest(view.consent_sha256)
            ),
            ConsentKind::Send,
        ))
    }
    pub(crate) fn protocol_recovery(preview: &ProtocolModelRecoveryPreview) -> Option<Self> {
        let read = preview.readback();
        let b = &read.model.binding;
        if !valid_rev(read.model.revision)
            || read.model.run.phase != pixh_core::RunPhase::DispatchUncertain
            || read.model.run.result_id.is_some()
        {
            return None;
        }
        Some(Self(
            format!(
                "End this prior Anthropic task in the local catalog with remote outcome unknown?\n\nWorkspace: {} / epoch {}\nUser message: {}\nRun: {}\nCatalog revision: {}\n\nThe provider may already have executed or charged for this request. This does not stop a remote request, recover its reply, refund quota, or authorize a resend.",
                b.key.workspace.get(),
                b.key.epoch.get(),
                b.user_message.get(),
                b.key.run.get(),
                read.model.revision
            ),
            ConsentKind::Recovery,
        ))
    }
}

#[test]
fn protocol_native_consent_text_refuses_wrong_mode_and_names_actual_protocol() {
    use pixh_core::{WorkspaceEpoch, WorkspaceId};
    use pixh_runtime::worker::{ProtocolConsentDisplay, ProtocolConsentRequest};
    use pixh_store::{ProviderVersion, RequestId, TranscriptScope};
    // Compile-check exact typed preview entrypoints in the standalone
    // policy target, which cannot obtain a user's real OS confirmation.
    let _storage = ConsentText::protocol_storage;
    let _metadata = ConsentText::protocol_metadata_migration;
    let _change = ConsentText::protocol_profile_change;
    let _disconnect = ConsentText::protocol_disconnect;
    let _recovery = ConsentText::protocol_recovery;
    let state = ProtocolModelSetupState {
        revision: 3,
        storage: ProtocolModelStorage::ProtocolV8,
        runtime_enabled: false,
        unresolved_runs: 0,
    };
    assert!(
        ConsentText::protocol_enable(state)
            .unwrap()
            .0
            .contains("Every provider activation and every send")
    );
    assert!(
        ConsentText::protocol_enable(ProtocolModelSetupState {
            unresolved_runs: 1,
            ..state
        })
        .is_none()
    );
    assert!(
        ConsentText::protocol_create("http://127.0.0.1:1/v1/messages", "fixture", 3, 0).is_none()
    );
    assert!(
        ConsentText::protocol_create(
            "https://example.invalid/v1/chat/completions",
            "fixture",
            3,
            0
        )
        .is_none()
    );
    assert!(
        ConsentText::protocol_create("https://example.invalid/v1/messages", "fixture", 3, 0)
            .unwrap()
            .0
            .contains("disabled")
    );
    let mut view = ProtocolConsentDisplay {
        request: ProtocolConsentRequest {
            scope: TranscriptScope {
                workspace: WorkspaceId::new(1).unwrap(),
                epoch: WorkspaceEpoch::new(2).unwrap(),
            },
            user_message: RequestId::new(3).unwrap(),
            expected_revision: 3,
            provider_catalog_revision: 4,
            provider: ProviderVersion { id: 1, revision: 2 },
            max_tokens: 128,
        },
        destination: "https://example.invalid/v1/messages".into(),
        model: "fixture".into(),
        protocol: ProviderProtocol::AnthropicMessages,
        credential_policy: ProviderCredentialPolicy::FreshAnthropicApiKey,
        context_sha256: [1; 32],
        request_sha256: [2; 32],
        consent_sha256: [3; 32],
        message_count: 1,
        content_bytes: 6,
    };
    let text = ConsentText::protocol_send(&view).unwrap();
    assert!(text.0.contains("Protocol: Anthropic Messages"));
    assert!(text.0.contains("Max output tokens: 128"));
    assert!(!text.0.contains("OpenAI"));
    view.destination = "https://example.invalid/v1/chat/completions".into();
    assert!(ConsentText::protocol_send(&view).is_none());
}
