//! Native-only consent dialog adapter. Compiled by dedicated policy tests and
//! the explicit native-model-runtime product feature. No ordinary default
//! activation. The native caller retains the exact pending operation and
//! revalidates it after the decision; no renderer authorization token.
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::WebviewWindow;
#[cfg(feature = "native-anthropic-model-runtime")]
#[path = "native_consent/protocol.rs"]
mod protocol;
#[cfg(all(target_os = "linux", feature = "native-compatible-v7-startup"))]
#[path = "native_consent/startup_v7.rs"]
mod startup_v7;
#[cfg(all(target_os = "linux", feature = "native-compatible-v7-startup"))]
pub(crate) use startup_v7::open_startup_catalog;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeDecision {
    Approved,
    Denied,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DestinationPolicy {
    HttpsOnly,
    LocalLoopbackOnly,
    #[cfg(test)]
    SyntheticLoopback,
}

// Only native code builds this view from the actual pending worker prompt.
// It is not a wire DTO and has no deserializer or renderer command.
pub(crate) struct ConsentDisplay<'a> {
    pub(crate) workspace_id: u64,
    pub(crate) workspace_epoch: u64,
    pub(crate) user_message_id: u64,
    pub(crate) revision: u64,
    pub(crate) profile_id: &'a str,
    pub(crate) profile_revision: u64,
    pub(crate) scheme: &'a str,
    pub(crate) host: &'a str,
    pub(crate) port: u16,
    pub(crate) path: &'a str,
    pub(crate) model: &'a str,
    pub(crate) message_count: usize,
    pub(crate) content_bytes: usize,
}

/// Native comparison data. The migration-only caller must obtain the exact
/// scope from the retained actor preview and recheck after the OS decision.
/// Not a wire DTO or approval token.
#[cfg(any(
    test,
    all(feature = "native-project-storage-migration", target_os = "linux")
))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProjectStorageScope {
    pub(crate) workspace_id: u64,
    pub(crate) workspace_epoch: u64,
    pub(crate) revision: u64,
}

#[derive(Clone, Copy)]
enum ConsentKind {
    Send,
    #[cfg(any(
        test,
        all(feature = "native-project-storage-migration", target_os = "linux")
    ))]
    ProjectStorageMigration,
    #[cfg(feature = "native-model-runtime")]
    Listing,
    #[cfg(feature = "native-model-runtime")]
    Setup,
    #[cfg(feature = "native-model-runtime")]
    Enable,
    #[cfg(feature = "native-model-runtime")]
    Recovery,
    #[cfg(feature = "native-model-runtime")]
    Disconnect,
    #[cfg(feature = "native-model-runtime")]
    ProfileState,
    #[cfg(feature = "native-model-discovery")]
    ModelsProbe,
    #[cfg(feature = "native-team-product")]
    TeamEnable,
    #[cfg(feature = "native-team-execution-product")]
    TeamExecutionSetup,
    #[cfg(feature = "native-team-execution-product")]
    TeamMemberProfile,
    #[cfg(feature = "native-team-execution-product")]
    TeamTaskSend,
    #[cfg(feature = "native-team-wave-product")]
    TeamWaveSend,
    #[cfg(feature = "native-team-execution-product")]
    TeamResultReview,
    #[cfg(feature = "native-team-execution-product")]
    TeamPriorClose,
    #[cfg(any(
        all(feature = "native-project-product", target_os = "linux"),
        all(
            target_os = "macos",
            any(
                feature = "native-macos-project-metadata",
                all(test, feature = "native-macos-project-chooser-rehearsal")
            )
        ),
        all(
            test,
            target_os = "windows",
            feature = "native-windows-project-chooser-rehearsal"
        ),
        all(target_os = "windows", feature = "native-windows-project-product")
    ))]
    ProjectReadOnly,
    #[cfg(all(feature = "native-project-local-tool-boundary", target_os = "linux"))]
    ProjectToolLocal,
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    ProjectToolInitial,
    #[cfg(all(feature = "native-project-local-tool-boundary", target_os = "linux"))]
    ProjectToolDisclosure,
    #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
    PluginTrust,
    #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
    PluginChange,
    #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
    LspStart,
    #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
    LspDocument,
}

// Explicit nondefault metadata product or private compile/test rehearsal.
// The latter never registers a command or opens a real native picker.
#[cfg(all(
    target_os = "macos",
    any(
        feature = "native-macos-project-metadata",
        all(test, feature = "native-macos-project-chooser-rehearsal")
    )
))]
#[path = "native_macos_project.rs"]
pub(crate) mod macos_project;

// Candidate-only Windows owner. No registered command/capability.
#[cfg(all(
    target_os = "windows",
    any(
        all(test, feature = "native-windows-project-chooser-rehearsal"),
        feature = "native-windows-project-product"
    )
))]
#[path = "native_windows_project.rs"]
pub(crate) mod windows_project;

pub(crate) struct ConsentText(String, ConsentKind);
impl ConsentKind {
    fn title(self) -> &'static str {
        match self {
            Self::Send => "Pixh - Confirm provider request",
            #[cfg(any(
                test,
                all(feature = "native-project-storage-migration", target_os = "linux")
            ))]
            Self::ProjectStorageMigration => "Pixh - Upgrade local project storage",
            #[cfg(feature = "native-model-runtime")]
            Self::Listing => "Pixh - List provider models",
            #[cfg(feature = "native-model-runtime")]
            Self::Setup => "Pixh - Confirm provider configuration",
            #[cfg(feature = "native-model-runtime")]
            Self::Enable => "Pixh - Enable model runtime",
            #[cfg(feature = "native-model-runtime")]
            Self::Recovery => "Pixh - End prior local model task",
            #[cfg(feature = "native-model-runtime")]
            Self::Disconnect => "Pixh - Disconnect provider",
            #[cfg(feature = "native-model-runtime")]
            Self::ProfileState => "Pixh - Change provider configuration",
            #[cfg(feature = "native-model-discovery")]
            Self::ModelsProbe => "Pixh - Confirm model list request",
            #[cfg(feature = "native-team-product")]
            Self::TeamEnable => "Pixh - Enable native team catalog",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamExecutionSetup => "Pixh - Enable team execution storage",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamMemberProfile => "Pixh - Bind team member model",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamTaskSend => "Pixh - Confirm team task request",
            #[cfg(feature = "native-team-wave-product")]
            Self::TeamWaveSend => "Pixh - Confirm team task batch",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamResultReview => "Pixh - Review team task result",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamPriorClose => "Pixh - End prior local team task",
            #[cfg(any(
                all(feature = "native-project-product", target_os = "linux"),
                all(
                    target_os = "macos",
                    any(
                        feature = "native-macos-project-metadata",
                        all(test, feature = "native-macos-project-chooser-rehearsal")
                    )
                ),
                all(
                    test,
                    target_os = "windows",
                    feature = "native-windows-project-chooser-rehearsal"
                ),
                all(target_os = "windows", feature = "native-windows-project-product")
            ))]
            Self::ProjectReadOnly => "Pixh - Allow local project reading",
            #[cfg(all(feature = "native-project-local-tool-boundary", target_os = "linux"))]
            Self::ProjectToolLocal => "Pixh - Confirm one local project operation",
            #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
            Self::ProjectToolInitial => "Pixh - Confirm project task initial request",
            #[cfg(all(feature = "native-project-local-tool-boundary", target_os = "linux"))]
            Self::ProjectToolDisclosure => "Pixh - Confirm project data disclosure",
            #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
            Self::PluginTrust => "Pixh - Review plugin signing sources",
            #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
            Self::PluginChange => "Pixh - Confirm plugin catalog change",
            #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
            Self::LspStart => "Pixh - Review trusted language server",
            #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
            Self::LspDocument => "Pixh - Confirm document disclosure",
        }
    }
    #[cfg(not(windows))]
    fn affirmative(self) -> &'static str {
        match self {
            Self::Send => "Send once",
            #[cfg(any(
                test,
                all(feature = "native-project-storage-migration", target_os = "linux")
            ))]
            Self::ProjectStorageMigration => "Upgrade local storage",
            #[cfg(feature = "native-model-runtime")]
            Self::Listing => "Request list once",
            #[cfg(feature = "native-model-runtime")]
            Self::Setup => "Confirm setup",
            #[cfg(feature = "native-model-runtime")]
            Self::Enable => "Enable for this session",
            #[cfg(feature = "native-model-runtime")]
            Self::Recovery => "End local task",
            #[cfg(feature = "native-model-runtime")]
            Self::Disconnect => "Disconnect",
            #[cfg(feature = "native-model-runtime")]
            Self::ProfileState => "Confirm change",
            #[cfg(feature = "native-model-discovery")]
            Self::ModelsProbe => "Request model list once",
            #[cfg(feature = "native-team-product")]
            Self::TeamEnable => "Enable local team catalog",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamExecutionSetup => "Enable local execution setup",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamMemberProfile => "Bind member model",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamTaskSend => "Send task once",
            #[cfg(feature = "native-team-wave-product")]
            Self::TeamWaveSend => "Send batch once",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamResultReview => "Confirm review",
            #[cfg(feature = "native-team-execution-product")]
            Self::TeamPriorClose => "End local task",
            #[cfg(any(
                all(feature = "native-project-product", target_os = "linux"),
                all(
                    target_os = "macos",
                    any(
                        feature = "native-macos-project-metadata",
                        all(test, feature = "native-macos-project-chooser-rehearsal")
                    )
                )
            ))]
            Self::ProjectReadOnly => "Allow read-only access",
            #[cfg(all(feature = "native-project-local-tool-boundary", target_os = "linux"))]
            Self::ProjectToolLocal => "Read locally once",
            #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
            Self::ProjectToolInitial => "Send initial task once",
            #[cfg(all(feature = "native-project-local-tool-boundary", target_os = "linux"))]
            Self::ProjectToolDisclosure => "Send shown project result once",
            #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
            Self::PluginTrust => "Trust shown keys for this session",
            #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
            Self::PluginChange => "Apply reviewed change",
            #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
            Self::LspStart => "Launch shown executable",
            #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
            Self::LspDocument => "Send shown document once",
        }
    }
}

fn ascii_token(value: &str, max: usize, allowed: impl Fn(u8) -> bool) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || allowed(byte))
}

fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && ascii_token(path, 512, |b| {
            matches!(
                b,
                b'/' | b'-'
                    | b'_'
                    | b'.'
                    | b'~'
                    | b'%'
                    | b':'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
            )
        })
}
fn valid_model(model: &str) -> bool {
    ascii_token(model, 128, |b| {
        matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'@' | b'+')
    })
}
fn canonical_host(host: &str) -> Option<(String, bool)> {
    let literal = if host.starts_with('[') && host.ends_with(']') {
        host.get(1..host.len() - 1)?
    } else {
        host
    };
    if let Ok(ip) = literal.parse::<IpAddr>() {
        return Some(match ip {
            IpAddr::V4(v4) if host == v4.to_string() => {
                (host.to_owned(), v4 == Ipv4Addr::LOCALHOST)
            }
            IpAddr::V6(v6) if literal == v6.to_string() => {
                (format!("[{v6}]"), v6 == Ipv6Addr::LOCALHOST)
            }
            _ => return None,
        });
    }
    if host.len() > 253
        || host.is_empty()
        || !host.split('.').all(|label| {
            ascii_token(label, 63, |b| b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
        || host.bytes().any(|b| b.is_ascii_uppercase())
    {
        return None;
    }
    Some((host.to_owned(), false))
}

// Local transport policy comes from the exact activated native worker,
// not renderer text. These checks duplicate the visible route boundary;
// the provider keeps independent canonical admission and no-proxy HTTP.
fn destination_policy_allows(
    policy: DestinationPolicy,
    scheme: &str,
    host: &str,
    port: u16,
    path: &str,
) -> bool {
    if port == 0 || !valid_path(path) {
        return false;
    }
    match policy {
        DestinationPolicy::HttpsOnly => scheme == "https",
        DestinationPolicy::LocalLoopbackOnly => {
            scheme == "http" && matches!(host, "127.0.0.1" | "[::1]") && port != 80 && path != "/"
        }
        #[cfg(test)]
        DestinationPolicy::SyntheticLoopback => {
            scheme == "https"
                || (scheme == "http" && canonical_host(host).is_some_and(|(_, local)| local))
        }
    }
}
const LOCAL_TRANSPORT_NOTICE: &str = "Local service on this computer. HTTP is not encrypted. No API key is sent. The local service could forward data elsewhere.";

#[cfg(all(feature = "native-project-local-tool-boundary", target_os = "linux"))]
#[allow(dead_code)]
#[path = "project_tool_presentation.rs"]
pub(crate) mod project_tool_presentation;

#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
fn lsp_safe_label(value: &str) -> bool {
    !value.is_empty()&&value.len()<=4096&&!value.chars().any(|c|c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
}
#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
fn lsp_sha(hash: [u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}
impl ConsentText {
    /// Pure confirmation text for an eventual explicit catalog-wide v5→v7
    /// storage migration. Never show or commit it without the separately
    /// verified inactive native session and exact fresh actor readback.
    /// Pure text constructor cannot activate storage, a grant or a worker.
    #[cfg(any(
        test,
        all(feature = "native-project-storage-migration", target_os = "linux")
    ))]
    fn project_storage_migration(
        selected: ProjectStorageScope,
        expected: ProjectStorageScope,
        schema_version: i64,
    ) -> Option<Self> {
        if selected != expected
            || selected.workspace_id == 0
            || selected.workspace_epoch == 0
            || !(1..=9_007_199_254_740_991).contains(&selected.revision)
            || schema_version != 5
        {
            return None;
        }
        Some(Self(
            format!(
                "Upgrade the local catalog for project-tool records?\n\nWorkspace: {} / epoch {}\nCatalog revision: {}\nStorage schema: v5 -> v7\n\nPixh will create and verify a private backup before upgrading the entire local catalog. Existing conversations and team records remain local. Older builds without v7 support will refuse to open this profile.\n\nThis only upgrades storage. It does not grant folder access, read project files, enable model runtime or team execution, start an agent, send requests, or approve any future operation. Separate native approvals are required.",
                selected.workspace_id, selected.workspace_epoch, selected.revision,
            ),
            ConsentKind::ProjectStorageMigration,
        ))
    }

    /// Native migration bridge only. The preview itself remains held by the
    /// same ModelHost; this view neither consumes it nor creates approval.
    #[cfg(all(feature = "native-project-storage-migration", target_os = "linux"))]
    pub(crate) fn project_storage_migration_preview(
        preview: &pixh_store::ProjectStorageMigrationPreview,
        expected: pixh_team::Scope,
        revision: u64,
    ) -> Option<Self> {
        let view = preview.view();
        if view.scope != expected || view.revision != revision || view.to_schema != 7 {
            return None;
        }
        Self::project_storage_migration(
            ProjectStorageScope {
                workspace_id: view.scope.workspace.get(),
                workspace_epoch: view.scope.epoch.get(),
                revision: view.revision,
            },
            ProjectStorageScope {
                workspace_id: expected.workspace.get(),
                workspace_epoch: expected.epoch.get(),
                revision,
            },
            view.from_schema,
        )
    }

    #[cfg(all(feature = "native-project-product", target_os = "linux"))]
    pub(crate) fn project_read_only(
        path: &std::path::Path,
        selected: pixh_project::CurrentWorkspace,
    ) -> Option<Self> {
        let path = path.to_str()?;
        if !path.starts_with('/') || path.len() > 4096 || path.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
            || selected.workspace_id == 0 || selected.workspace_epoch == 0
            || selected.revision > 9_007_199_254_740_991 { return None; }
        Some(Self(
            format!(
                "Allow Pixh to list and read supported local text files in the selected folder?\n\nFolder: {path}\nWorkspace: {} (epoch {}, revision {})\n\nRead-only for this workspace and session. No file changes, commands, background indexing, or upload to a model. Revoke the folder access or close Pixh to end the grant.",
                selected.workspace_id, selected.workspace_epoch, selected.revision
            ),
            ConsentKind::ProjectReadOnly,
        ))
    }

    #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
    pub(crate) fn plugin_trust(
        review: &plugin_manager::native_management::NativeTrustReview,
    ) -> Option<Self> {
        use std::fmt::Write;
        let mut text =
            "Trust the following local plugin signing sources for this session only?\n\n"
                .to_owned();
        for row in review.sources() {
            writeln!(
                &mut text,
                "Source: {}\nSigner: {}\nPublic key SHA-256: {}",
                row.source_id.as_str(),
                row.signer_id.as_str(),
                row.signer_key_sha256.as_str()
            )
            .ok()?;
            for plugin in &row.plugin_ids {
                writeln!(&mut text, "  Allowed plugin: {}", plugin.as_str()).ok()?;
            }
            text.push('\n');
        }
        writeln!(&mut text,"Reviewed descriptor SHA-256: {}\n\nThis authorizes only verification of locally selected signed packages. The key's identity is yours to verify. Nothing is installed, downloaded or executed. Each catalog change requires another native review. Trust is not silently restored after closing Pixh.",review.descriptor_sha256().as_str()).ok()?;
        // Never truncate the set of sources or allowed plugin IDs.
        (text.len() <= 4096).then_some(Self(text, ConsentKind::PluginTrust))
    }

    #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
    pub(crate) fn plugin_change(review: &plugin_manager::ReviewView) -> Option<Self> {
        use std::fmt::Write;
        if !review.detail.management_only
            || review.detail.ttl_ms != plugin_manager::REVIEW_LIFETIME.as_millis() as u64
        {
            return None;
        }
        let d = &review.detail;
        let mut text = format!(
            "Apply this reviewed local plugin catalog change?\n\nAction: {:?}\nPlugin: {}\n",
            d.action,
            d.plugin_id.as_str()
        );
        for (label, meta) in [("Before", d.before.as_ref()), ("After", d.after.as_ref())] {
            if let Some(meta) = meta {
                writeln!(&mut text,"\n{label}: {} ({:?})\nSource: {}\nSigner: {}\nSigner key SHA-256: {}\nPackage SHA-256: {}",
                    meta.version.as_str(),meta.state,meta.source_id.as_str(),meta.signer_id.as_str(),meta.signer_key_sha256.as_str(),meta.pack_sha256.as_str()).ok()?;
            } else {
                writeln!(&mut text, "\n{label}: none").ok()?;
            }
        }
        let diff = &d.capability_diff;
        writeln!(&mut text,"\nAdded required: {:?}\nRemoved required: {:?}\nAdded optional: {:?}\nRemoved optional: {:?}\n\nReview SHA-256: {}\n\nOnly this catalog change is approved. The package remains inactive, disabled, or is removed as shown; no plugin code runs and nothing is downloaded. Cancel makes no change.",
            diff.added_required,diff.removed_required,diff.added_optional,diff.removed_optional,review.review_sha256.as_str()).ok()?;
        (text.len() <= 4096).then_some(Self(text, ConsentKind::PluginChange))
    }

    #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
    pub(crate) fn lsp_start(view: &language_service::reviewed_host::ReviewView) -> Option<Self> {
        if !lsp_safe_label(&view.executable)
            || !lsp_safe_label(&view.project_root)
            || !view.executable.starts_with('/')
            || !view.project_root.starts_with('/')
            || view.scope.workspace_id == 0
            || view.scope.workspace_epoch == 0
            || view.scope.root_selection_id == 0
            || view.executable_bytes < 4
            || view.executable_bytes > 64 * 1024 * 1024
        {
            return None;
        }
        let args = match view.args.as_slice() {
            [] => "(no arguments)",
            [arg] if arg == "--stdio" => "--stdio",
            _ => return None,
        };
        let text = format!(
            "Launch this exact trusted language-server executable?\n\nExecutable: {}\nExecutable bytes: {}\nExecutable SHA-256: {}\nArguments: {}\nWorking folder: {}\nWorkspace: {} (epoch {}, revision {})\n\nPixh clears the inherited environment and does not inject application credentials. It is NOT sandboxed: it has your ordinary filesystem and network permissions and may launch child processes. Only launch software you trust. Pixh will not run a shell command or automatically restart this server. Each document disclosure requires a separate native review.",
            view.executable,
            view.executable_bytes,
            lsp_sha(view.executable_sha256),
            args,
            view.project_root,
            view.scope.workspace_id,
            view.scope.workspace_epoch,
            view.scope.revision
        );
        (text.len() <= 4096).then_some(Self(text, ConsentKind::LspStart))
    }
    #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
    pub(crate) fn lsp_document(
        view: &language_service::reviewed_host::DocumentView,
    ) -> Option<Self> {
        if !lsp_safe_label(&view.relative)
            || !lsp_safe_label(&view.language)
            || view.bytes > 64 * 1024
            || !std::path::Path::new(&view.relative)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        let text = format!(
            "Send the exact locally selected document bytes to the currently running trusted language server?\n\nDocument: {}\nLanguage: {}\nUTF-8 bytes: {}\nSHA-256: {}\n\nThe selected process may retain or forward data using your ordinary permissions. Pixh does not upload the document itself or grant further document disclosure. Cancel sends nothing.",
            view.relative,
            view.language,
            view.bytes,
            lsp_sha(view.sha256)
        );
        (text.len() <= 4096).then_some(Self(text, ConsentKind::LspDocument))
    }

    // Refuse an unrepresentable destination rather than silently shorten it.
    // Values must already have been canonicalized by the trusted registry.
    pub(crate) fn from_display(
        view: ConsentDisplay<'_>,
        policy: DestinationPolicy,
    ) -> Option<Self> {
        let (host, _) = canonical_host(view.host)?;
        if !destination_policy_allows(policy, view.scheme, view.host, view.port, view.path)
            || !valid_model(view.model)
            || !ascii_token(view.profile_id, 128, |b| matches!(b, b'-' | b'_' | b'.'))
            || view.workspace_id == 0
            || view.workspace_epoch == 0
            || view.user_message_id == 0
            || view.profile_revision == 0
            || !(1..=1024).contains(&view.message_count)
            || !(1..=1024 * 1024).contains(&view.content_bytes)
        {
            return None;
        }
        let notice = if policy == DestinationPolicy::LocalLoopbackOnly {
            LOCAL_TRANSPORT_NOTICE
        } else {
            "This may use provider quota."
        };
        Some(Self(
            format!(
                "Send the selected conversation context to this provider once?\n\nDestination: {}://{}:{}{}\nProtocol: OpenAI Chat Completions\nModel: {}\nProfile: {} (revision {})\nWorkspace: {} / epoch {}\nUser message: {} / catalog revision {}\nContext: {} messages, {} content bytes\n\n{notice} No automatic resend.",
                view.scheme,
                host,
                view.port,
                view.path,
                view.model,
                view.profile_id,
                view.profile_revision,
                view.workspace_id,
                view.workspace_epoch,
                view.user_message_id,
                view.revision,
                view.message_count,
                view.content_bytes,
            ),
            ConsentKind::Send,
        ))
    }
    #[cfg(feature = "native-model-runtime")]
    pub(crate) fn listing(
        query: &pixh_provider::registry::model_listing::ModelListing,
    ) -> Option<Self> {
        let (scheme, host, port, path) = query.destination();
        let (display_host, _) = canonical_host(host)?;
        let policy = match scheme {
            "https" => DestinationPolicy::HttpsOnly,
            "http" if !query.uses_bearer() => DestinationPolicy::LocalLoopbackOnly,
            _ => return None,
        };
        if !destination_policy_allows(policy, scheme, host, port, path) {
            return None;
        }
        let auth = if query.uses_bearer() {
            "Bearer API key entered for this request"
        } else {
            "Anonymous"
        };
        Some(Self(
            format!(
                "Request available models once?\nGET {scheme}://{display_host}:{port}{path}\nAuthentication: {auth}\nNo messages or project files will be sent. No configuration will be saved or activated."
            ),
            ConsentKind::Listing,
        ))
    }
    #[cfg(feature = "native-model-runtime")]
    pub(crate) fn setup(
        destination: pixh_provider::registry::ProfileSetupDisplay<'_>,
        activate_existing: bool,
    ) -> Option<Self> {
        use pixh_provider::{profile::AuthenticationMode, registry::ProfileSetupTransport};
        let (host, _) = canonical_host(destination.host())?;
        let model = destination.model();
        let port = destination.port();
        let scheme = destination.scheme();
        let policy = match destination.transport() {
            ProfileSetupTransport::PublicHttps => DestinationPolicy::HttpsOnly,
            ProfileSetupTransport::LocalLoopbackAnonymous
                if destination.mode() == AuthenticationMode::Anonymous =>
            {
                DestinationPolicy::LocalLoopbackOnly
            }
            _ => return None,
        };
        if !destination_policy_allows(policy, scheme, destination.host(), port, destination.path())
            || !valid_model(model)
        {
            return None;
        }
        let operation = if activate_existing {
            "Activate this saved provider configuration?"
        } else {
            "Save and activate this provider configuration?"
        };
        let auth =
            if destination.mode() == pixh_provider::profile::AuthenticationMode::BearerRequired {
                "Bearer credential in memory only; not saved."
            } else {
                "Anonymous; no credential."
            };
        let local_notice = if policy == DestinationPolicy::LocalLoopbackOnly {
            format!("\n\n{LOCAL_TRANSPORT_NOTICE}")
        } else {
            String::new()
        };
        Some(Self(
            format!(
                "{operation}\n\nDestination: {scheme}://{host}:{port}{}\nProtocol: OpenAI Chat Completions\nModel: {model}\nAuthentication: {auth}{local_notice}\n\nNo model request will be sent by setup. A separate native approval is required before sending conversation context.",
                destination.path()
            ),
            ConsentKind::Setup,
        ))
    }
    #[cfg(feature = "native-model-runtime")]
    pub(crate) fn enable(body_storage: bool, revision: u64) -> Self {
        let migration = if body_storage {
            "The database already supports long messages; no upgrade is required."
        } else {
            "Pixh will verify a private backup and explicitly upgrade the local catalog to support long messages."
        };
        Self(
            format!(
                "Enable model configuration for this Pixh session?\n\nCatalog revision: {revision}\n{migration}\nExisting conversations remain local. This does not send a model request or grant future external requests. Enabling must be repeated after restart."
            ),
            ConsentKind::Enable,
        )
    }
    #[cfg(feature = "native-model-discovery")]
    pub(crate) fn models_probe(view: &pixh_runtime::worker::ModelsProbeDisplay) -> Option<Self> {
        use pixh_provider::profile::CredentialStatus;
        let displayable = |url: &str| {
            !url.is_empty()
                && url.len() <= 2048
                && url.bytes().all(|b| b.is_ascii_graphic())
                && (url.starts_with("https://")
                    || url.starts_with("http://127.0.0.1:")
                    || url.starts_with("http://[::1]:"))
        };
        if view.credential_status != CredentialStatus::Anonymous
            || view.catalog_revision > 9_007_199_254_740_991
            || view.profile.revision() > 9_007_199_254_740_991
            || !displayable(&view.profile_destination)
            || !displayable(&view.probe_destination)
        {
            return None;
        }
        Some(Self(
            format!(
                "Request a model list once from this anonymous active provider?\n\nSaved provider destination: {}\nGET model list destination: {}\nProfile: {} / revision {}\nProvider catalog revision: {}\n\nNo API key, conversation, project file or model message will be sent. This request does not change the saved model or enable another configuration. The endpoint may record this request. No automatic retry.",
                view.profile_destination,
                view.probe_destination,
                view.profile.id().get(),
                view.profile.revision(),
                view.catalog_revision
            ),
            ConsentKind::ModelsProbe,
        ))
    }
    #[cfg(feature = "native-model-runtime")]
    pub(crate) fn disconnect(
        profile: u64,
        revision: u64,
        catalog_revision: u64,
        model: &str,
    ) -> Option<Self> {
        if profile == 0 || revision == 0 || !valid_model(model) {
            return None;
        }
        Some(Self(
            format!(
                "Disconnect this active provider?\n\nProfile: {profile} / revision {revision}\nProvider catalog revision: {catalog_revision}\nModel: {model}\n\nPixh will end the idle local provider session and forget its in-memory credential. Saved provider configuration and conversations remain. No request is sent or retried; reconnecting requires fresh native approval and credential input if required."
            ),
            ConsentKind::Disconnect,
        ))
    }
    #[cfg(feature = "native-team-product")]
    pub(crate) fn enable_team(body_storage: bool, team_storage: bool, revision: u64) -> Self {
        let migration = if team_storage {
            "The existing team catalog can be reopened for this session without a schema upgrade."
        } else if body_storage {
            "Pixh will create and verify a private backup, then upgrade the local catalog for team records."
        } else {
            "Pixh will create and verify a private backup, then upgrade the local catalog for long messages and team records."
        };
        Self(
            format!(
                "Enable local team catalog for this Pixh session?\n\nCatalog revision: {revision}\n{migration}\nExisting conversations remain local. This does not enable model runtime, launch an agent, execute a task, or contact an external provider. Enabling must be repeated after restart."
            ),
            ConsentKind::TeamEnable,
        )
    }
    #[cfg(feature = "native-team-execution-product")]
    pub(crate) fn enable_team_execution(storage: bool, revision: u64) -> Self {
        let migration = if storage {
            "The profile already supports team execution records. No schema upgrade is required."
        } else {
            "Pixh will create and verify a private backup of the existing v4 catalog, then explicitly upgrade it to v5. Older builds that do not support v5 will refuse to open this profile."
        };
        Self(
            format!(
                "Enable local team execution setup for this session?\n\nCatalog revision: {revision}\n{migration}\nThis only enables local member/model configuration. It does not activate a provider, start an agent, execute a task, or send a request. Setup must be repeated after restart."
            ),
            ConsentKind::TeamExecutionSetup,
        )
    }
    #[cfg(feature = "native-team-execution-product")]
    pub(crate) fn bind_team_member_profile(
        preview: &pixh_store::TeamMemberProfilePreview,
    ) -> Option<Self> {
        use pixh_provider::transport::Endpoint;
        use pixh_store::ProviderTransport;
        let (admitted, notice) = match preview.transport {
            ProviderTransport::PublicHttps => (Endpoint::https(&preview.destination), ""),
            ProviderTransport::LocalLoopbackAnonymous => (
                Endpoint::local_model_http(&preview.destination),
                LOCAL_TRANSPORT_NOTICE,
            ),
            ProviderTransport::Unavailable => return None,
        };
        if preview.member_name.trim().is_empty()
            || preview.member_name.encode_utf16().count() > 80
            || preview.member_name.chars().any(char::is_control)
            || !valid_model(&preview.model)
            || preview.destination.len() > 4096
            || admitted.is_err()
        {
            return None;
        }
        let notice = if notice.is_empty() {
            String::new()
        } else {
            format!("\n\n{notice}")
        };
        Some(Self(
            format!(
                "Bind this saved model configuration to a team member?\n\nMember: {} / id {} / revision {}\nProfile: {} / revision {}\nModel: {}\nDestination: {}{notice}\n\nThis only saves the exact local assignment. No credential is copied, model request sent, or agent started. Future execution requires a separate native approval.",
                preview.member_name,
                preview.request.member.get(),
                preview.request.member_revision,
                preview.request.profile.id,
                preview.request.profile.revision,
                preview.model,
                preview.destination
            ),
            ConsentKind::TeamMemberProfile,
        ))
    }

    #[cfg(feature = "native-team-execution-product")]
    pub(crate) fn team_task_send(
        view: &pixh_runtime::team_product::TeamConsentDisplay,
        policy: DestinationPolicy,
    ) -> Option<Self> {
        let (host, _) = canonical_host(&view.host)?;
        let valid_label = |value: &str| {
            !value.trim().is_empty()
                && value.encode_utf16().count() <= 160
                && !value.chars().any(char::is_control)
        };
        if !destination_policy_allows(policy, &view.scheme, &view.host, view.port, &view.path)
            || !valid_model(&view.model)
            || !valid_label(&view.task_title)
            || !valid_label(&view.member_name)
            || !(1..=1024 * 1024).contains(&view.content_bytes)
        {
            return None;
        }
        let notice = if policy == DestinationPolicy::LocalLoopbackOnly {
            LOCAL_TRANSPORT_NOTICE
        } else {
            "This may use provider quota."
        };
        Some(Self(
            format!(
                "Send this selected team task to its assigned model once?\n\nTask: {} / id {}\nAssigned member: {} / id {}\nDestination: {}://{}:{}{}\nProtocol: OpenAI Chat Completions\nModel: {}\nProfile: {} / revision {}\nWorkspace: {} / epoch {}\nContext: task description, member role and {} dependency records; {} content bytes\n\nOnly this exact prepared request is approved. {notice} No automatic resend or tool execution.",
                view.task_title,
                view.request.task.get(),
                view.member_name,
                view.member_id.get(),
                view.scheme,
                host,
                view.port,
                view.path,
                view.model,
                view.profile.id().get(),
                view.profile.revision(),
                view.request.scope.workspace.get(),
                view.request.scope.epoch.get(),
                view.dependency_count,
                view.content_bytes,
            ),
            ConsentKind::TeamTaskSend,
        ))
    }
    #[cfg(feature = "native-team-wave-product")]
    pub(crate) fn team_wave_send(
        views: &[pixh_runtime::team_product::TeamConsentDisplay],
        policy: DestinationPolicy,
    ) -> Option<Self> {
        use std::{collections::BTreeSet, fmt::Write as _};
        let first = views.first()?;
        if views.len() > 6 {
            return None;
        }
        let (host, _) = canonical_host(&first.host)?;
        let mut seen = BTreeSet::new();
        let mut rows = String::new();
        let mut total = 0usize;
        let unsafe_label = |s: &str| {
            s.chars().any(|c|matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
        };
        for view in views {
            // Reuse the same exact single-task native destination and label
            // validation rather than widening any transport policy.
            Self::team_task_send(view, policy)?;
            if view.request.scope != first.request.scope
                || view.request.expected_revision != first.request.expected_revision
                || view.profile != first.profile
                || view.scheme != first.scheme
                || view.host != first.host
                || view.port != first.port
                || view.path != first.path
                || view.model != first.model
                || !seen.insert(view.request.task)
                || unsafe_label(&view.task_title)
                || unsafe_label(&view.member_name)
            {
                return None;
            }
            total = total.checked_add(view.content_bytes)?;
            writeln!(
                rows,
                "Task {}: {} / member {}: {} / {} dependency records / {} content bytes",
                view.request.task.get(),
                view.task_title,
                view.member_id.get(),
                view.member_name,
                view.dependency_count,
                view.content_bytes
            )
            .ok()?;
        }
        if total > 6 * 1024 * 1024 {
            return None;
        }
        let notice = if policy == DestinationPolicy::LocalLoopbackOnly {
            LOCAL_TRANSPORT_NOTICE
        } else {
            "This may use provider quota."
        };
        let body = format!(
            "Send these {} selected team tasks once, in parallel?\n\nDestination: {}://{}:{}{}\nProtocol: OpenAI Chat Completions\nModel: {}\nProfile: {} / revision {}\nWorkspace: {} / epoch {} / revision {}\n\n{}\nTotal context: {} content bytes. Each request includes its own task description, assigned member role and accepted dependency records.\n\nApprove only this exact batch. {notice} No automatic resend, follow-up task or tool execution.",
            views.len(),
            first.scheme,
            host,
            first.port,
            first.path,
            first.model,
            first.profile.id().get(),
            first.profile.revision(),
            first.request.scope.workspace.get(),
            first.request.scope.epoch.get(),
            first.request.expected_revision,
            rows,
            total
        );
        if body.encode_utf16().count() > 8192 {
            return None;
        }
        Some(Self(body, ConsentKind::TeamWaveSend))
    }

    #[cfg(feature = "native-team-execution-product")]
    pub(crate) fn team_result_review(
        task: u64,
        run: u64,
        result: u64,
        body_bytes: usize,
        accept: bool,
    ) -> Self {
        let decision = if accept { "accept" } else { "reject" };
        let consequence = if accept {
            "This accepted result may satisfy declared task dependencies."
        } else {
            "This result does not satisfy task dependencies."
        };
        Self(
            format!(
                "Confirm the human review decision: {decision}?\n\nTask: {task}\nRun: {run}\nResult: {result}\nResult body: {body_bytes} bytes\n\n{consequence} No model request or new result will be created."
            ),
            ConsentKind::TeamResultReview,
        )
    }
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    pub(crate) fn project_result_review(
        view: &pixh_store::ProjectResultReviewView,
        accept: bool,
    ) -> Option<Self> {
        use std::fmt::Write;
        if pixh_tool_broker::project_protocol::BodyRef::from_bytes(view.text.as_bytes()).ok()
            != Some(view.body)
            || view.key.workspace != view.scope.workspace
            || view.key.epoch != view.scope.epoch
        {
            return None;
        }
        let mut digest = String::with_capacity(64);
        for byte in view.body.sha256 {
            write!(&mut digest, "{byte:02x}").ok()?;
        }
        let decision = if accept { "accept" } else { "reject" };
        let consequence = if accept {
            "This exact accepted final result may be included in a later declared dependency request after separate native consent."
        } else {
            "This result does not satisfy declared task dependencies."
        };
        Some(Self(
            format!(
                "Confirm the human project result review: {decision}?\n\nWorkspace: {} / epoch {} / revision {}\nTask: {}\nRun: {} / fence {}\nResult: {}\nStored final response: {} bytes\nSHA-256: {digest}\n\nReview the complete result in Pixh first. {consequence} No local project data is read or sent, and no model request is made by this review.",
                view.scope.workspace.get(),
                view.scope.epoch.get(),
                view.revision,
                view.task.get(),
                view.key.run.get(),
                view.fence.get(),
                view.result_id.get(),
                view.body.bytes
            ),
            ConsentKind::TeamResultReview,
        ))
    }
    #[cfg(feature = "native-team-execution-product")]
    pub(crate) fn team_prior_close(task: u64, run: u64, armed: bool) -> Self {
        let consequence = if armed {
            "The remote outcome is unknown. Pixh cannot confirm remote cancellation, success, or quota."
        } else {
            "The task was never armed for dispatch."
        };
        Self(
            format!(
                "End this prior local team task?\n\nTask: {task}\nRun: {run}\n\n{consequence}\nPixh will close the local slot only. It will not resend this task."
            ),
            ConsentKind::TeamPriorClose,
        )
    }
    #[cfg(feature = "native-model-runtime")]
    pub(crate) fn provider_state(
        row: &pixh_store::ProviderSummary,
        next: pixh_store::ProfileState,
        catalog_revision: u64,
        active_worker: bool,
    ) -> Option<Self> {
        use pixh_store::ProfileState;
        if row.version.id == 0
            || row.version.revision == 0
            || !valid_model(&row.model)
            || row.state == ProfileState::Removed
            || row.state == next
        {
            return None;
        }
        let name = |state| match state {
            ProfileState::Enabled => "enabled",
            ProfileState::Disabled => "disabled",
            ProfileState::Removed => "removed",
        };
        let worker = if active_worker {
            "The current model session will be stopped and its in-memory credential forgotten. Activate a configuration explicitly again to send."
        } else {
            "There is no active model session."
        };
        let removal = if next == ProfileState::Removed {
            "Removal is irreversible for this configuration. The saved destination is cleared; historic records and backups are not erased. Create a new configuration to replace it."
        } else {
            "This only changes local configuration state, not activation."
        };
        Some(Self(
            format!(
                "Change this saved provider configuration?\n\nProfile: {} / revision {}\nModel: {}\nProvider catalog revision: {}\nState: {} -> {}\n\n{removal}\n{worker}\nNo model request will be sent.",
                row.version.id,
                row.version.revision,
                row.model,
                catalog_revision,
                name(row.state),
                name(next)
            ),
            ConsentKind::ProfileState,
        ))
    }
    #[cfg(feature = "native-model-runtime")]
    pub(crate) fn recovery(workspace: u64, epoch: u64, run: u64, user: u64, revision: u64) -> Self {
        Self(
            format!(
                "End only the local record of this prior model task?\n\nWorkspace: {workspace} / epoch {epoch}\nRun: {run} / user message {user} / catalog revision {revision}\n\nThe remote provider may have received or executed the request and may have charged usage. Its outcome is unknown. This closes only the prior local task, preserves the original user message, does not cancel a remote request, claim a refund, or resend anything."
            ),
            ConsentKind::Recovery,
        )
    }
}

type Completion<T = NativeDecision> = Box<dyn FnOnce(T) + Send + 'static>;
type ParentValidator = fn(&WebviewWindow) -> bool;

static DIALOG_OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct DecisionSink<T = NativeDecision>(Arc<Mutex<Option<Completion<T>>>>);
impl<T> DecisionSink<T> {
    fn new(callback: Completion<T>) -> Self {
        Self(Arc::new(Mutex::new(Some(callback))))
    }
    fn resolve(&self, decision: T) {
        // No callback while holding the mutex. Poisoned state is never affirmative.
        let callback = self.0.lock().ok().and_then(|mut slot| slot.take());
        if let Some(callback) = callback {
            callback(decision);
        }
    }
}

fn parent_ready(window: &WebviewWindow, validate_parent: ParentValidator) -> bool {
    window.label() == "main"
        && validate_parent(window)
        && window.is_visible().unwrap_or(false)
        && window.is_focused().unwrap_or(false)
}

// Schedule on the native UI thread. The callback must only deliver a result
// to the owning native task/channel, not block or invoke the model itself.
// Revalidate window and pending prompt (scope, revision, profile, expiry,
// context digest) on receipt; any failure or dropped receipt is denial.
// Only the trusted feature-only model owner invokes this adapter after
// validating a local IPC request; no IPC directly returns native approval.
pub(crate) fn request_dialog(
    window: &WebviewWindow,
    text: ConsentText,
    validate_parent: ParentValidator,
    callback: Completion,
) {
    if DIALOG_OPEN
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        callback(NativeDecision::Unavailable);
        return;
    }
    let sink = DecisionSink::new(Box::new(move |decision| {
        DIALOG_OPEN.store(false, Ordering::Release);
        callback(decision);
    }));
    let parent = window.clone();
    let completion = sink.clone();
    if window
        .run_on_main_thread(move || {
            if !parent_ready(&parent, validate_parent) {
                completion.resolve(NativeDecision::Unavailable);
                return;
            }
            show_platform(&parent, text, completion);
        })
        .is_err()
    {
        sink.resolve(NativeDecision::Unavailable);
    }
}

/// Real GTK folder picker on the native UI thread. Choosing is NOT approval.
/// Shares the one-native-dialog-at-a-time gate with provider/team and plugin consent.
#[cfg(all(feature = "native-project-product", target_os = "linux"))]
pub(crate) fn request_project_folder(
    window: &WebviewWindow,
    validate_parent: ParentValidator,
    callback: Completion<Result<Option<std::path::PathBuf>, &'static str>>,
) {
    request_local_selection(
        window,
        validate_parent,
        callback,
        "Pixh - Choose a local project folder",
        "Choose folder",
        true,
        "native project picker unavailable",
    );
}

#[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
#[derive(Clone, Copy)]
pub(crate) enum PluginFileKind {
    TrustDescriptor,
    SignedOffer,
}
#[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
impl PluginFileKind {
    fn presentation(self) -> (&'static str, &'static str) {
        match self {
            Self::TrustDescriptor => (
                "Pixh - Select a public plugin trust descriptor",
                "Review trust descriptor",
            ),
            Self::SignedOffer => (
                "Pixh - Select a local signed plugin bundle",
                "Review signed bundle",
            ),
        }
    }
}
#[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
pub(crate) fn request_plugin_file(
    window: &WebviewWindow,
    kind: PluginFileKind,
    validate_parent: ParentValidator,
    callback: Completion<Result<Option<std::path::PathBuf>, &'static str>>,
) {
    let (title, accept) = kind.presentation();
    request_local_selection(
        window,
        validate_parent,
        callback,
        title,
        accept,
        false,
        "native plugin picker unavailable",
    );
}

#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
#[derive(Clone, Copy)]
pub(crate) enum LspFileKind {
    Executable,
    ProjectRoot,
    Document,
}
#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
impl LspFileKind {
    fn presentation(self) -> (&'static str, &'static str, bool) {
        match self {
            Self::Executable => (
                "Pixh - Select trusted language server executable",
                "Select executable",
                false,
            ),
            Self::ProjectRoot => (
                "Pixh - Select language server working folder",
                "Select folder",
                true,
            ),
            Self::Document => (
                "Pixh - Select one language server document",
                "Review document",
                false,
            ),
        }
    }
}
#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
pub(crate) fn request_lsp_file(
    window: &WebviewWindow,
    kind: LspFileKind,
    validate_parent: ParentValidator,
    callback: Completion<Result<Option<std::path::PathBuf>, &'static str>>,
) {
    let (title, affirmative, folder) = kind.presentation();
    request_local_selection(
        window,
        validate_parent,
        callback,
        title,
        affirmative,
        folder,
        "native LSP picker unavailable",
    );
}

#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LspArguments {
    None,
    Stdio,
}
#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
fn lsp_arg_result(response: gtk::ResponseType) -> Option<LspArguments> {
    match response {
        gtk::ResponseType::No => Some(LspArguments::None),
        gtk::ResponseType::Yes => Some(LspArguments::Stdio),
        _ => None,
    }
}
#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
pub(crate) fn request_lsp_arguments(
    window: &WebviewWindow,
    validate_parent: ParentValidator,
    callback: Completion<Option<LspArguments>>,
) {
    use gtk::{Dialog, DialogFlags, ResponseType, prelude::*};
    if DIALOG_OPEN
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        callback(None);
        return;
    }
    let sink = DecisionSink::new(Box::new(move |result| {
        DIALOG_OPEN.store(false, Ordering::Release);
        callback(result);
    }));
    let parent = window.clone();
    let completion = sink.clone();
    if window
        .run_on_main_thread(move || {
            if !parent_ready(&parent, validate_parent) {
                completion.resolve(None);
                return;
            }
            let Ok(native_parent) = parent.gtk_window() else {
                completion.resolve(None);
                return;
            };
            let dialog = Dialog::with_buttons(
                Some("Pixh - Select exact language server arguments"),
                Some(&native_parent),
                DialogFlags::MODAL,
                &[
                    ("Cancel", ResponseType::Cancel),
                    ("No arguments", ResponseType::No),
                    ("Use --stdio", ResponseType::Yes),
                ],
            );
            dialog.set_destroy_with_parent(true);
            dialog.set_default_response(ResponseType::Cancel);
            let response_sink = completion.clone();
            dialog.connect_response(move |dialog, response| {
                let result = lsp_arg_result(response);
                dialog.hide();
                response_sink.resolve(result);
                dialog.close();
            });
            dialog.connect_destroy(move |_| completion.resolve(None));
            dialog.show_all();
        })
        .is_err()
    {
        sink.resolve(None);
    }
}

#[cfg(all(
    target_os = "linux",
    any(
        feature = "native-project-product",
        feature = "native-plugin-management",
        feature = "native-lsp-reviewed-host"
    )
))]
fn request_local_selection(
    window: &WebviewWindow,
    validate_parent: ParentValidator,
    callback: Completion<Result<Option<std::path::PathBuf>, &'static str>>,
    title: &'static str,
    affirmative: &'static str,
    folder: bool,
    unavailable: &'static str,
) {
    use gtk::{FileChooserAction, FileChooserDialog, ResponseType, prelude::*};
    let action = if folder {
        FileChooserAction::SelectFolder
    } else {
        FileChooserAction::Open
    };
    if DIALOG_OPEN
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        callback(Err(unavailable));
        return;
    }
    let sink = DecisionSink::new(Box::new(move |result| {
        DIALOG_OPEN.store(false, Ordering::Release);
        callback(result);
    }));
    let parent = window.clone();
    let completion = sink.clone();
    if window
        .run_on_main_thread(move || {
            if !parent_ready(&parent, validate_parent) {
                completion.resolve(Err(unavailable));
                return;
            }
            let Ok(native_parent) = parent.gtk_window() else {
                completion.resolve(Err(unavailable));
                return;
            };
            let dialog = FileChooserDialog::with_buttons(
                Some(title),
                Some(&native_parent),
                action,
                &[
                    ("Cancel", ResponseType::Cancel),
                    (affirmative, ResponseType::Accept),
                ],
            );
            dialog.set_modal(true);
            dialog.set_destroy_with_parent(true);
            dialog.set_local_only(true);
            dialog.set_select_multiple(false);
            dialog.set_create_folders(false);
            dialog.set_show_hidden(false);
            dialog.set_default_response(ResponseType::Cancel);
            let response_sink = completion.clone();
            dialog.connect_response(move |dialog, response| {
                // Literal native selection only; never a renderer filename,
                // URI, typed approval boolean or arbitrary IPC path.
                let result = if response == ResponseType::Accept {
                    dialog.filename().map(Some).ok_or(unavailable)
                } else {
                    Ok(None)
                };
                dialog.hide();
                response_sink.resolve(result);
                dialog.close();
            });
            dialog.connect_destroy(move |_| completion.resolve(Ok(None)));
            dialog.show_all();
        })
        .is_err()
    {
        sink.resolve(Err(unavailable));
    }
}

// These pure functions classify the exact platform affirmative result only.
#[cfg(any(windows, test))]
fn windows_result(value: i32) -> NativeDecision {
    match value {
        6 => NativeDecision::Approved,
        0 => NativeDecision::Unavailable,
        _ => NativeDecision::Denied,
    }
}
#[cfg(any(target_os = "macos", test))]
fn mac_result(value: isize) -> NativeDecision {
    if value == 1001 {
        NativeDecision::Approved
    } else {
        NativeDecision::Denied
    }
}

#[cfg(windows)]
fn show_platform(parent: &WebviewWindow, text: ConsentText, sink: DecisionSink) {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNOCANCEL, MessageBoxW,
        },
        core::PCWSTR,
    };
    let Ok(hwnd) = parent.hwnd() else {
        sink.resolve(NativeDecision::Unavailable);
        return;
    };
    if hwnd.0.is_null() {
        sink.resolve(NativeDecision::Unavailable);
        return;
    }
    let body: Vec<u16> = text.0.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = text.1.title().encode_utf16().chain([0]).collect();
    // SAFETY: the live Tauri parent yielded a HWND on this UI thread;
    // both immutable UTF-16 strings are NUL-terminated and live for the call.
    let reply = unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    sink.resolve(windows_result(reply.0));
}

#[cfg(target_os = "macos")]
fn show_platform(parent: &WebviewWindow, text: ConsentText, sink: DecisionSink) {
    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSAlertStyle, NSModalResponse, NSWindow};
    use objc2_foundation::NSString;
    let Some(mtm) = MainThreadMarker::new() else {
        sink.resolve(NativeDecision::Unavailable);
        return;
    };
    let Ok(raw) = parent.ns_window() else {
        sink.resolve(NativeDecision::Unavailable);
        return;
    };
    if raw.is_null() {
        sink.resolve(NativeDecision::Unavailable);
        return;
    }
    // SAFETY: Tauri returned its live NSWindow pointer; the parent is
    // retained for the call, and mtm proves this is the AppKit main thread.
    let native_parent = unsafe { &*raw.cast::<NSWindow>() };
    if native_parent.attachedSheet().is_some() {
        sink.resolve(NativeDecision::Unavailable);
        return;
    }
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str(text.1.title()));
    alert.setInformativeText(&NSString::from_str(&text.0));
    let cancel = alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let send = alert.addButtonWithTitle(&NSString::from_str(text.1.affirmative()));
    cancel.setKeyEquivalent(&NSString::from_str("\r"));
    send.setKeyEquivalent(&NSString::from_str(""));
    // Keep the NSAlert alive through the asynchronous sheet completion.
    let retained_alert = alert.clone();
    let done = RcBlock::new(move |reply: NSModalResponse| {
        let _keep_alive = &retained_alert;
        sink.resolve(mac_result(reply));
    });
    alert.beginSheetModalForWindow_completionHandler(native_parent, Some(&done));
}

#[cfg(target_os = "linux")]
fn show_platform(parent: &WebviewWindow, text: ConsentText, sink: DecisionSink) {
    use gtk::{ButtonsType, DialogFlags, MessageDialog, MessageType, ResponseType, prelude::*};
    let Ok(native_parent) = parent.gtk_window() else {
        sink.resolve(NativeDecision::Unavailable);
        return;
    };
    let dialog = MessageDialog::new(
        Some(&native_parent),
        DialogFlags::MODAL | DialogFlags::DESTROY_WITH_PARENT,
        MessageType::Warning,
        ButtonsType::None,
        &text.0,
    );
    dialog.set_title(text.1.title());
    dialog.add_button("Cancel", ResponseType::Cancel);
    dialog.add_button(text.1.affirmative(), ResponseType::Accept);
    dialog.set_default_response(ResponseType::Cancel);
    let resolution = sink.clone();
    dialog.connect_response(move |dialog, response| {
        dialog.hide();
        resolution.resolve(if response == ResponseType::Accept {
            NativeDecision::Approved
        } else {
            NativeDecision::Denied
        });
        dialog.close();
    });
    dialog.connect_destroy(move |_| sink.resolve(NativeDecision::Denied));
    dialog.show_all();
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn show_platform(_parent: &WebviewWindow, _text: ConsentText, sink: DecisionSink) {
    sink.resolve(NativeDecision::Unavailable);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    #[test]
    fn project_result_review_is_exact_local_terminal_body_identity() {
        use pixh_core::{DispatchFence, ResultId, RunId, RunKey, WorkspaceEpoch, WorkspaceId};
        use pixh_store::ProjectResultReviewView;
        use pixh_team::{Scope, TaskId};
        use pixh_tool_broker::project_protocol::BodyRef;
        let scope = Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(2).unwrap(),
        };
        let text = "synthetic final content; not native prompt text".to_owned();
        let mut view = ProjectResultReviewView {
            scope,
            task: TaskId::new(3).unwrap(),
            key: RunKey {
                workspace: scope.workspace,
                epoch: scope.epoch,
                run: RunId::new(4).unwrap(),
            },
            fence: DispatchFence::from_persisted(5).unwrap(),
            revision: 6,
            result_id: ResultId::new(7).unwrap(),
            body: BodyRef::from_bytes(text.as_bytes()).unwrap(),
            text,
        };
        let approved = ConsentText::project_result_review(&view, true).unwrap();
        assert!(approved.0.contains("accept"));
        assert!(approved.0.contains("Task: 3"));
        assert!(approved.0.contains("Run: 4 / fence 5"));
        assert!(approved.0.contains("Result: 7"));
        assert!(approved.0.contains("SHA-256:"));
        assert!(approved.0.contains("No local project data is read or sent"));
        assert!(!approved.0.contains(view.text.as_str()));
        assert_eq!(approved.1.affirmative(), "Confirm review");
        let rejected = ConsentText::project_result_review(&view, false).unwrap();
        assert!(rejected.0.contains("reject"));
        assert!(
            rejected
                .0
                .contains("does not satisfy declared task dependencies")
        );
        view.body.sha256[0] ^= 1;
        assert!(ConsentText::project_result_review(&view, true).is_none());
        view.body = BodyRef::from_bytes(view.text.as_bytes()).unwrap();
        view.key.epoch = WorkspaceEpoch::new(9).unwrap();
        assert!(ConsentText::project_result_review(&view, true).is_none());
        assert_eq!(
            ConsentKind::ProjectToolInitial.title(),
            "Pixh - Confirm project task initial request"
        );
        assert_eq!(
            ConsentKind::ProjectToolInitial.affirmative(),
            "Send initial task once"
        );
    }
    #[cfg(feature = "native-model-discovery")]
    #[test]
    fn model_list_prompt_is_exact_anonymous_get_and_never_truncated() {
        use pixh_provider::{
            profile::{AuthenticationMode, CredentialStatus},
            registry::{ApprovedProfile, ModelId, ProviderRegistry},
            transport::Endpoint,
        };
        use pixh_runtime::worker::ModelsProbeDisplay;
        let mut registry = ProviderRegistry::new();
        let endpoint = "http://127.0.0.1:4446/chat/completions";
        let destination = "http://127.0.0.1:4446/models";
        let profile = registry
            .create(ApprovedProfile::confirmed_by_host(
                Endpoint::local_model_http(endpoint).unwrap(),
                ModelId::new("fixture-model").unwrap(),
                AuthenticationMode::Anonymous,
            ))
            .unwrap();
        let mut display = ModelsProbeDisplay {
            catalog_revision: 3,
            profile: profile.version,
            profile_destination: endpoint.into(),
            probe_destination: destination.into(),
            credential_status: CredentialStatus::Anonymous,
        };
        let prompt = ConsentText::models_probe(&display).unwrap();
        assert_eq!(prompt.1.title(), "Pixh - Confirm model list request");
        assert!(
            prompt
                .0
                .contains(&format!("Saved provider destination: {endpoint}"))
        );
        assert!(
            prompt
                .0
                .contains(&format!("GET model list destination: {destination}"))
        );
        assert!(
            prompt
                .0
                .contains("No API key, conversation, project file or model message will be sent")
        );
        display.credential_status = CredentialStatus::Ready;
        assert!(ConsentText::models_probe(&display).is_none());
        display.credential_status = CredentialStatus::Anonymous;
        display.probe_destination = format!("{destination}\ninduced display");
        assert!(ConsentText::models_probe(&display).is_none());
        display.probe_destination = "x".repeat(2049);
        assert!(ConsentText::models_probe(&display).is_none());
    }
    #[test]
    fn project_storage_migration_is_exact_local_storage_confirmation_only() {
        let selected = ProjectStorageScope {
            workspace_id: 7,
            workspace_epoch: 3,
            revision: 11,
        };
        let prompt = ConsentText::project_storage_migration(selected, selected, 5).unwrap();
        assert_eq!(prompt.1.title(), "Pixh - Upgrade local project storage");
        #[cfg(not(windows))]
        assert_eq!(prompt.1.affirmative(), "Upgrade local storage");
        assert_eq!(
            prompt.0,
            concat!(
                "Upgrade the local catalog for project-tool records?\n\n",
                "Workspace: 7 / epoch 3\nCatalog revision: 11\nStorage schema: v5 -> v7\n\n",
                "Pixh will create and verify a private backup before upgrading the entire local catalog. ",
                "Existing conversations and team records remain local. Older builds without v7 support will refuse to open this profile.\n\n",
                "This only upgrades storage. It does not grant folder access, read project files, enable model runtime or team execution, start an agent, send requests, or approve any future operation. Separate native approvals are required."
            )
        );
        // Neither credentials/destination nor a root path/selected file are
        // included; only numeric native identity and storage consequences.
        for hidden in [
            "Destination:",
            "Authorization:",
            "Folder:",
            "https://",
            "http://",
        ] {
            assert!(!prompt.0.contains(hidden));
        }
        for rejected_schema in [-1, 0, 2, 3, 4, 6, 7, 8] {
            assert!(
                ConsentText::project_storage_migration(selected, selected, rejected_schema)
                    .is_none()
            );
        }
        for wrong in [
            ProjectStorageScope {
                workspace_id: 8,
                ..selected
            },
            ProjectStorageScope {
                workspace_epoch: 4,
                ..selected
            },
            ProjectStorageScope {
                revision: 10,
                ..selected
            },
            ProjectStorageScope {
                revision: 12,
                ..selected
            },
        ] {
            assert!(ConsentText::project_storage_migration(selected, wrong, 5).is_none());
            assert!(ConsentText::project_storage_migration(wrong, selected, 5).is_none());
        }
        for invalid in [
            ProjectStorageScope {
                workspace_id: 0,
                ..selected
            },
            ProjectStorageScope {
                workspace_epoch: 0,
                ..selected
            },
            ProjectStorageScope {
                revision: 0,
                ..selected
            },
            ProjectStorageScope {
                revision: 9_007_199_254_740_992,
                ..selected
            },
        ] {
            assert!(ConsentText::project_storage_migration(invalid, invalid, 5).is_none());
        }
        let max = ProjectStorageScope {
            revision: 9_007_199_254_740_991,
            ..selected
        };
        assert!(ConsentText::project_storage_migration(max, max, 5).is_some());
    }
    #[cfg(all(feature = "native-project-storage-migration", target_os = "linux"))]
    #[test]
    fn project_storage_migration_preview_requires_exact_scope_and_revision() {
        use pixh_core::{WorkspaceEpoch, WorkspaceId};
        use pixh_host::HostProfile;
        use pixh_store::{CatalogActor, HostCapabilities};
        use pixh_team::Scope;
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let root = loop {
            let candidate = parent.join(format!(
                "pixh-consent-migration-preview-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            match builder.create(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("temp dir unavailable: {error}"),
            }
        };
        let result = std::panic::catch_unwind(|| {
            let profile = HostProfile::open(&root).unwrap();
            let actor = CatalogActor::open(profile, HostCapabilities::default()).unwrap();
            let scope = Scope {
                workspace: WorkspaceId::new(1).unwrap(),
                epoch: WorkspaceEpoch::new(1).unwrap(),
            };
            actor
                .create_workspace(0, scope.workspace, scope.epoch, "Preview", 2)
                .unwrap();
            actor.select_workspace(1, Some(scope.workspace)).unwrap();
            actor.enable_team_catalog(2).unwrap();
            actor.enable_team_execution(2).unwrap();
            actor.shutdown().unwrap();
            let profile = HostProfile::open(&root).unwrap();
            let actor = CatalogActor::open(
                profile,
                HostCapabilities {
                    teams: true,
                    runtime: false,
                },
            )
            .unwrap();
            let revision = 2;
            let preview = actor
                .preview_project_storage_migration(scope, revision)
                .unwrap();
            let expected_scope = ProjectStorageScope {
                workspace_id: scope.workspace.get(),
                workspace_epoch: scope.epoch.get(),
                revision,
            };
            let actual =
                ConsentText::project_storage_migration_preview(&preview, scope, revision).unwrap();
            let expected =
                ConsentText::project_storage_migration(expected_scope, expected_scope, 5).unwrap();
            assert_eq!(actual.0, expected.0);
            assert_eq!(actual.1.title(), expected.1.title());
            #[cfg(not(windows))]
            assert_eq!(actual.1.affirmative(), expected.1.affirmative());
            assert!(
                ConsentText::project_storage_migration_preview(&preview, scope, revision + 1)
                    .is_none()
            );
            let wrong_scope = Scope {
                epoch: WorkspaceEpoch::new(2).unwrap(),
                ..scope
            };
            assert!(
                ConsentText::project_storage_migration_preview(&preview, wrong_scope, revision)
                    .is_none()
            );
            preview.deny();
            actor.shutdown().unwrap();
        });
        let _ = std::fs::remove_dir_all(&root);
        result.unwrap();
    }
    #[cfg(feature = "native-team-wave-product")]
    #[test]
    fn exact_wave_policy_binds_six_unique_tasks_and_shared_native_destination() {
        use pixh_core::{WorkspaceEpoch, WorkspaceId};
        use pixh_provider::registry::{ProfileId, ProfileVersion};
        use pixh_runtime::team_product::{TeamConsentDisplay, TeamConsentRequest};
        use pixh_store::team_domain::{MemberId, Scope, TaskId};
        let make = |task: u64| TeamConsentDisplay {
            request: TeamConsentRequest {
                scope: Scope {
                    workspace: WorkspaceId::new(1).unwrap(),
                    epoch: WorkspaceEpoch::new(2).unwrap(),
                },
                task: TaskId::new(task).unwrap(),
                expected_revision: 9,
                binding_revision: 8,
            },
            member_id: MemberId::new(4).unwrap(),
            task_title: format!("Fixture task {task}"),
            member_name: "Fixture member".into(),
            dependency_count: 0,
            profile: ProfileVersion::new(ProfileId::from_raw(5).unwrap(), 6).unwrap(),
            scheme: "https".into(),
            host: "api.example.test".into(),
            port: 443,
            path: "/v1/chat/completions".into(),
            model: "fixture-model".into(),
            context_sha256: [1; 32],
            request_sha256: [2; 32],
            content_bytes: 160,
        };
        let mut views = (1..=6).map(make).collect::<Vec<_>>();
        let text = ConsentText::team_wave_send(&views, DestinationPolicy::HttpsOnly).unwrap();
        assert_eq!(text.1.title(), "Pixh - Confirm team task batch");
        #[cfg(not(windows))]
        assert_eq!(text.1.affirmative(), "Send batch once");
        assert!(text.0.contains("6 selected team tasks"));
        assert!(
            text.0
                .contains("https://api.example.test:443/v1/chat/completions")
        );
        assert!(text.0.contains("Task 6: Fixture task 6"));
        assert!(text.0.contains("960 content bytes"));
        assert!(text.0.contains("No automatic resend"));
        assert!(
            ConsentText::team_wave_send(&views, DestinationPolicy::LocalLoopbackOnly).is_none()
        );
        views[5].request.task = views[0].request.task;
        assert!(ConsentText::team_wave_send(&views, DestinationPolicy::HttpsOnly).is_none());
        views[5] = make(6);
        views[5].request.expected_revision = 10;
        assert!(ConsentText::team_wave_send(&views, DestinationPolicy::HttpsOnly).is_none());
        views[5] = make(6);
        views[5].host = "other.example.test".into();
        assert!(ConsentText::team_wave_send(&views, DestinationPolicy::HttpsOnly).is_none());
        views[5] = make(6);
        views[5].task_title = "Unsafe \u{202e} title".into();
        assert!(ConsentText::team_wave_send(&views, DestinationPolicy::HttpsOnly).is_none());
        views[5] = make(6);
        views.push(make(7));
        assert!(ConsentText::team_wave_send(&views, DestinationPolicy::HttpsOnly).is_none());
    }

    fn view() -> ConsentDisplay<'static> {
        ConsentDisplay {
            workspace_id: 1,
            workspace_epoch: 2,
            user_message_id: 3,
            revision: 4,
            profile_id: "profile-5",
            profile_revision: 6,
            scheme: "https",
            host: "api.example.test",
            port: 443,
            path: "/v1/chat%20completions",
            model: "some/model",
            message_count: 7,
            content_bytes: 8,
        }
    }
    #[cfg(feature = "native-model-runtime")]
    #[test]
    fn provider_state_change_is_local_and_discloses_session_retirement() {
        use pixh_store::{ProfileMode, ProfileState, ProviderSummary, ProviderVersion};

        let mut row = ProviderSummary {
            version: ProviderVersion { id: 7, revision: 3 },
            state: ProfileState::Enabled,
            mode: ProfileMode::BearerRequired,
            model: "fixture-model".into(),
            transport: pixh_store::ProviderTransport::PublicHttps,
        };
        let disable = ConsentText::provider_state(&row, ProfileState::Disabled, 11, true).unwrap();
        assert_eq!(disable.1.title(), "Pixh - Change provider configuration");
        #[cfg(not(windows))]
        assert_eq!(disable.1.affirmative(), "Confirm change");
        assert_eq!(
            disable.0,
            concat!(
                "Change this saved provider configuration?\n\n",
                "Profile: 7 / revision 3\nModel: fixture-model\n",
                "Provider catalog revision: 11\nState: enabled -> disabled\n\n",
                "This only changes local configuration state, not activation.\n",
                "The current model session will be stopped and its in-memory credential forgotten. Activate a configuration explicitly again to send.\n",
                "No model request will be sent."
            )
        );
        let removal = ConsentText::provider_state(&row, ProfileState::Removed, 11, true).unwrap();
        assert!(removal.0.contains("State: enabled -> removed"));
        assert!(removal.0.contains("Removal is irreversible"));
        assert!(removal.0.contains("saved destination is cleared"));
        assert!(
            removal
                .0
                .contains("historic records and backups are not erased")
        );
        assert!(removal.0.contains("in-memory credential forgotten"));
        assert!(removal.0.contains("No model request will be sent."));
        assert!(ConsentText::provider_state(&row, ProfileState::Enabled, 11, true).is_none());

        row.state = ProfileState::Disabled;
        let enable = ConsentText::provider_state(&row, ProfileState::Enabled, 12, false).unwrap();
        assert!(enable.0.contains("State: disabled -> enabled"));
        assert!(enable.0.contains("not activation"));
        assert!(enable.0.contains("There is no active model session."));
        assert!(enable.0.contains("No model request will be sent."));
        // The public summary has no endpoint or credential value. Only the
        // actual state/scope/model and consequences belong in this prompt.
        for body in [&disable.0, &removal.0, &enable.0] {
            assert!(!body.contains("Destination:"));
            assert!(!body.contains("https://"));
            assert!(!body.contains("Authorization:"));
            assert!(!body.contains("Bearer "));
        }

        row.state = ProfileState::Removed;
        assert!(ConsentText::provider_state(&row, ProfileState::Enabled, 12, false).is_none());
        row.state = ProfileState::Enabled;
        row.model = "fixture\nApprove".into();
        assert!(ConsentText::provider_state(&row, ProfileState::Disabled, 12, false).is_none());
        row.model = "fixture-model".into();
        row.version.id = 0;
        assert!(ConsentText::provider_state(&row, ProfileState::Disabled, 12, false).is_none());
        row.version.id = 7;
        row.version.revision = 0;
        assert!(ConsentText::provider_state(&row, ProfileState::Disabled, 12, false).is_none());
    }

    #[cfg(feature = "native-team-product")]
    #[test]
    fn team_enable_prompt_is_local_and_distinct_from_model_permission() {
        for (body, team, expected) in [
            (false, false, "long messages and team records"),
            (true, false, "local catalog for team records"),
            (true, true, "without a schema upgrade"),
        ] {
            let prompt = ConsentText::enable_team(body, team, 42);
            assert_eq!(prompt.1.title(), "Pixh - Enable native team catalog");
            assert!(prompt.0.contains("Catalog revision: 42"));
            assert!(prompt.0.contains(expected));
            assert!(prompt.0.contains("does not enable model runtime"));
            assert!(prompt.0.contains("or contact an external provider"));
        }
    }

    #[cfg(feature = "native-team-execution-product")]
    #[test]
    fn team_binding_dialog_requires_exact_actor_transport_classification() {
        use pixh_core::{WorkspaceEpoch, WorkspaceId};
        use pixh_store::{
            ProviderTransport, ProviderVersion, TeamMemberProfilePreview, TeamMemberProfileRequest,
            team_domain::{MemberId, Scope},
        };
        let mut preview = TeamMemberProfilePreview {
            request: TeamMemberProfileRequest {
                expected_revision: 4,
                scope: Scope {
                    workspace: WorkspaceId::new(1).unwrap(),
                    epoch: WorkspaceEpoch::new(1).unwrap(),
                },
                member: MemberId::new(1).unwrap(),
                member_revision: 1,
                expected_binding_revision: None,
                provider_catalog_revision: 2,
                profile: ProviderVersion { id: 1, revision: 2 },
            },
            member_name: "Fixture seat".into(),
            model: "fixture-model".into(),
            destination: "https://example.org/v1/chat/completions".into(),
            transport: ProviderTransport::PublicHttps,
        };
        let public = ConsentText::bind_team_member_profile(&preview).unwrap().0;
        assert!(public.contains(&preview.destination));
        assert!(!public.contains(LOCAL_TRANSPORT_NOTICE));
        preview.destination = "http://127.0.0.1:11434/v1/chat/completions".into();
        assert!(ConsentText::bind_team_member_profile(&preview).is_none());
        preview.transport = ProviderTransport::LocalLoopbackAnonymous;
        let local = ConsentText::bind_team_member_profile(&preview).unwrap().0;
        assert!(local.contains(LOCAL_TRANSPORT_NOTICE));
        assert!(!local.contains("https://"));
        assert!(local.contains("No credential is copied, model request sent"));
        for invalid in [
            "https://example.org/v1",
            "http://localhost:11434/v1",
            "http://127.0.0.2:11434/v1",
            "http://127.0.0.1:80/v1",
        ] {
            preview.destination = invalid.into();
            assert!(ConsentText::bind_team_member_profile(&preview).is_none());
        }
        preview.destination = "http://[::1]:11434/v1".into();
        assert!(ConsentText::bind_team_member_profile(&preview).is_some());
        preview.transport = ProviderTransport::Unavailable;
        assert!(ConsentText::bind_team_member_profile(&preview).is_none());
    }

    #[cfg(feature = "native-team-execution-product")]
    #[test]
    fn team_execution_dialogs_are_explicit_local_or_exact_destination_consent() {
        use pixh_core::{WorkspaceEpoch, WorkspaceId};
        use pixh_provider::registry::{ProfileId, ProfileVersion};
        use pixh_runtime::team_product::{TeamConsentDisplay, TeamConsentRequest};
        use pixh_store::team_domain::{MemberId, Scope, TaskId};

        for (storage, consequence) in [
            (false, "explicitly upgrade it to v5"),
            (true, "No schema upgrade is required"),
        ] {
            let setup = ConsentText::enable_team_execution(storage, 9);
            assert_eq!(setup.1.title(), "Pixh - Enable team execution storage");
            #[cfg(not(windows))]
            assert_eq!(setup.1.affirmative(), "Enable local execution setup");
            assert!(setup.0.contains("Catalog revision: 9"));
            assert!(setup.0.contains(consequence));
            assert!(setup.0.contains("does not activate a provider"));
            assert!(setup.0.contains("Setup must be repeated after restart"));
        }

        let mut view = TeamConsentDisplay {
            request: TeamConsentRequest {
                scope: Scope {
                    workspace: WorkspaceId::new(1).unwrap(),
                    epoch: WorkspaceEpoch::new(2).unwrap(),
                },
                task: TaskId::new(3).unwrap(),
                expected_revision: 9,
                binding_revision: 8,
            },
            member_id: MemberId::new(4).unwrap(),
            task_title: "Fixture task".into(),
            member_name: "Fixture member".into(),
            dependency_count: 2,
            profile: ProfileVersion::new(ProfileId::from_raw(5).unwrap(), 6).unwrap(),
            scheme: "https".into(),
            host: "api.example.test".into(),
            port: 443,
            path: "/v1/chat/completions".into(),
            model: "fixture-model".into(),
            context_sha256: [1; 32],
            request_sha256: [2; 32],
            content_bytes: 160,
        };
        let public = ConsentText::team_task_send(&view, DestinationPolicy::HttpsOnly).unwrap();
        assert_eq!(public.1.title(), "Pixh - Confirm team task request");
        #[cfg(not(windows))]
        assert_eq!(public.1.affirmative(), "Send task once");
        for expected in [
            "Task: Fixture task / id 3",
            "Assigned member: Fixture member / id 4",
            "Destination: https://api.example.test:443/v1/chat/completions",
            "Model: fixture-model",
            "Profile: 5 / revision 6",
            "Workspace: 1 / epoch 2",
            "2 dependency records; 160 content bytes",
            "No automatic resend or tool execution",
        ] {
            assert!(public.0.contains(expected));
        }
        assert!(!public.0.contains(LOCAL_TRANSPORT_NOTICE));
        assert!(ConsentText::team_task_send(&view, DestinationPolicy::LocalLoopbackOnly).is_none());
        view.scheme = "http".into();
        view.host = "127.0.0.1".into();
        view.port = 11434;
        assert!(ConsentText::team_task_send(&view, DestinationPolicy::HttpsOnly).is_none());
        let local =
            ConsentText::team_task_send(&view, DestinationPolicy::LocalLoopbackOnly).unwrap();
        assert!(
            local
                .0
                .contains("Destination: http://127.0.0.1:11434/v1/chat/completions")
        );
        assert!(local.0.contains(LOCAL_TRANSPORT_NOTICE));
        view.host = "localhost".into();
        assert!(ConsentText::team_task_send(&view, DestinationPolicy::LocalLoopbackOnly).is_none());
        view.host = "127.0.0.1".into();
        view.task_title = "Fixture\nInjected".into();
        assert!(ConsentText::team_task_send(&view, DestinationPolicy::LocalLoopbackOnly).is_none());

        for (accept, consequence) in [
            (true, "may satisfy declared task dependencies"),
            (false, "does not satisfy task dependencies"),
        ] {
            let review = ConsentText::team_result_review(3, 7, 8, 100, accept);
            assert_eq!(review.1.title(), "Pixh - Review team task result");
            #[cfg(not(windows))]
            assert_eq!(review.1.affirmative(), "Confirm review");
            assert!(review.0.contains("Task: 3\nRun: 7\nResult: 8"));
            assert!(review.0.contains(consequence));
            assert!(
                review
                    .0
                    .contains("No model request or new result will be created")
            );
        }
        for (armed, consequence) in [
            (true, "The remote outcome is unknown"),
            (false, "The task was never armed for dispatch"),
        ] {
            let prior = ConsentText::team_prior_close(3, 7, armed);
            assert_eq!(prior.1.title(), "Pixh - End prior local team task");
            #[cfg(not(windows))]
            assert_eq!(prior.1.affirmative(), "End local task");
            assert!(prior.0.contains("Task: 3\nRun: 7"));
            assert!(prior.0.contains(consequence));
            assert!(prior.0.contains("It will not resend this task"));
        }
    }

    #[test]
    fn exact_native_result_only() {
        for value in [-1, 1, 2, 3, 4, 5, 7, 1001] {
            assert_eq!(windows_result(value), NativeDecision::Denied);
        }
        assert_eq!(windows_result(0), NativeDecision::Unavailable);
        assert_eq!(windows_result(6), NativeDecision::Approved);
        for value in [-1, 0, 6, 1000, 1002] {
            assert_eq!(mac_result(value), NativeDecision::Denied);
        }
        assert_eq!(mac_result(1001), NativeDecision::Approved);
    }
    #[test]
    fn full_destination_and_scope_visible() {
        let body = ConsentText::from_display(view(), DestinationPolicy::HttpsOnly)
            .unwrap()
            .0;
        assert!(body.contains("https://api.example.test:443/v1/chat%20completions"));
        assert!(body.contains("Model: some/model"));
        assert!(body.contains("Workspace: 1 / epoch 2"));
        assert!(body.contains("User message: 3 / catalog revision 4"));
        assert!(body.contains("Context: 7 messages, 8 content bytes"));
        assert!(body.contains("Protocol: OpenAI Chat Completions"));
        // Protocol is fixed by the actual legacy worker, never inferred
        // from a provider's configurable route (even `/messages`).
        let mut different = view();
        different.path = "/v1/messages";
        let alternate = ConsentText::from_display(different, DestinationPolicy::HttpsOnly)
            .unwrap()
            .0;
        assert!(alternate.contains("Protocol: OpenAI Chat Completions"));
        assert!(!alternate.contains("Anthropic"));
    }
    #[test]
    fn rejects_display_injection_and_ambiguity() {
        for host in [
            "user@host",
            "evil.test\n",
            "[api.test]",
            "example..test",
            "evil.test:443",
            "foo\u{202e}bar.test",
        ] {
            let mut v = view();
            v.host = host;
            assert!(ConsentText::from_display(v, DestinationPolicy::HttpsOnly).is_none());
        }
        for path in [
            "/v1?secret=x",
            "/v1#secret",
            "/v1\nSend",
            "/v1\\evil",
            "/v1\0",
        ] {
            let mut v = view();
            v.path = path;
            assert!(ConsentText::from_display(v, DestinationPolicy::HttpsOnly).is_none());
        }
        let mut v = view();
        v.model = "safe\nCancel";
        assert!(ConsentText::from_display(v, DestinationPolicy::HttpsOnly).is_none());
        let mut v = view();
        v.content_bytes = 1024 * 1024 + 1;
        assert!(ConsentText::from_display(v, DestinationPolicy::HttpsOnly).is_none());
    }
    #[test]
    fn loopback_is_explicit_and_literal() {
        let mut v = view();
        v.host = "127.0.0.1";
        v.scheme = "http";
        assert!(ConsentText::from_display(v, DestinationPolicy::HttpsOnly).is_none());
        let mut v = view();
        v.host = "127.0.0.1";
        v.scheme = "http";
        assert!(ConsentText::from_display(v, DestinationPolicy::SyntheticLoopback).is_some());
        let mut v = view();
        v.host = "[::1]";
        v.scheme = "http";
        assert!(
            ConsentText::from_display(v, DestinationPolicy::SyntheticLoopback)
                .unwrap()
                .0
                .contains("http://[::1]:443/")
        );
        let mut v = view();
        v.host = "localhost";
        v.scheme = "http";
        assert!(ConsentText::from_display(v, DestinationPolicy::SyntheticLoopback).is_none());
    }
    #[test]
    fn real_local_consent_has_no_https_or_alias_fallback() {
        for host in ["127.0.0.1", "[::1]"] {
            let mut v = view();
            v.host = host;
            v.scheme = "http";
            v.port = 11434;
            let text = ConsentText::from_display(v, DestinationPolicy::LocalLoopbackOnly)
                .unwrap()
                .0;
            assert!(text.contains(&format!("http://{host}:11434/")));
            assert!(text.contains(LOCAL_TRANSPORT_NOTICE));
            assert!(!text.contains("https://"));
        }
        for host in [
            "localhost",
            "127.0.0.2",
            "127.1",
            "::1",
            "[::ffff:127.0.0.1]",
            "example.test",
        ] {
            let mut v = view();
            v.host = host;
            v.scheme = "http";
            v.port = 11434;
            assert!(ConsentText::from_display(v, DestinationPolicy::LocalLoopbackOnly).is_none());
        }
        for (scheme, port, path) in [
            ("https", 11434, "/v1"),
            ("http", 80, "/v1"),
            ("http", 11434, "/"),
        ] {
            let mut v = view();
            v.host = "127.0.0.1";
            v.scheme = scheme;
            v.port = port;
            v.path = path;
            assert!(ConsentText::from_display(v, DestinationPolicy::LocalLoopbackOnly).is_none());
        }
        #[cfg(feature = "native-model-runtime")]
        {
            use pixh_provider::registry::{ActivationCredential, ProfileSetupDraft};
            let draft = ProfileSetupDraft::local_anonymous_with_credential(
                "http://127.0.0.1:11434/v1/chat/completions",
                "fixture-model",
                ActivationCredential::from_native_input(None),
            )
            .unwrap();
            let text = ConsentText::setup(draft.display(), false).unwrap().0;
            assert!(text.contains(LOCAL_TRANSPORT_NOTICE));
            assert!(text.contains("Anonymous; no credential."));
            assert!(text.contains("No model request will be sent by setup."));
            assert!(!text.contains("https://"));
        }
    }
    #[test]
    fn terminal_callback_cannot_be_overwritten() {
        let (send, recv) = std::sync::mpsc::channel();
        let sink = DecisionSink::new(Box::new(move |value| send.send(value).unwrap()));
        let copy = sink.clone();
        sink.resolve(NativeDecision::Denied);
        copy.resolve(NativeDecision::Approved);
        assert_eq!(recv.recv().unwrap(), NativeDecision::Denied);
        assert!(recv.try_recv().is_err());
    }
    #[cfg(feature = "native-model-runtime")]
    #[test]
    fn listing_prompt_binds_destination_without_echoing_key() {
        use pixh_provider::registry::{
            ActivationCredential, ProfileSetupTransport, model_listing::ModelListing,
        };
        let query = ModelListing::review(
            "https://example.com/v1/chat/completions",
            "https://example.com/v1/models",
            ProfileSetupTransport::PublicHttps,
            ActivationCredential::from_native_input(Some("fixture-key".into())),
        )
        .unwrap();
        let prompt = ConsentText::listing(&query).unwrap();
        assert!(prompt.0.contains("GET https://example.com:443/v1/models"));
        assert!(prompt.0.contains("Bearer"));
        assert!(!prompt.0.contains("fixture-key"));
    }
    #[cfg(feature = "native-model-runtime")]
    #[test]
    fn setup_and_enable_are_distinct_local_prompts() {
        use pixh_provider::{profile::AuthenticationMode, registry::ProfileSetupDraft};
        let draft = ProfileSetupDraft::https(
            "https://example.com/v1/chat/completions",
            "fixture-model",
            AuthenticationMode::BearerRequired,
            Some("synthetic-fixture".into()),
        )
        .unwrap();
        let setup = ConsentText::setup(draft.display(), false).unwrap();
        assert_eq!(setup.1.title(), "Pixh - Confirm provider configuration");
        assert!(
            setup
                .0
                .contains("https://example.com:443/v1/chat/completions")
        );
        assert!(setup.0.contains("memory only"));
        assert!(setup.0.contains("Protocol: OpenAI Chat Completions"));
        assert!(!setup.0.contains("synthetic-fixture"));
        assert!(setup.0.contains("No model request"));
        for raw in [
            "http://127.0.0.1/test",
            "https://u:p@example.com/a",
            "https://example.com/a?x=y",
            "https://example.com/a#b",
        ] {
            assert!(
                ProfileSetupDraft::https(raw, "fixture-model", AuthenticationMode::Anonymous, None)
                    .is_err()
            );
        }
        let enable = ConsentText::enable(false, 8);
        assert_eq!(enable.1.title(), "Pixh - Enable model runtime");
        assert!(enable.0.contains("private backup"));
        assert!(enable.0.contains("Catalog revision: 8"));
        assert!(!enable.0.contains("Destination:"));
        assert!(ConsentText::enable(true, 8).0.contains("no upgrade"));
        let disconnect = ConsentText::disconnect(17, 3, 5, "fixture-model").unwrap();
        assert_eq!(disconnect.1.title(), "Pixh - Disconnect provider");
        assert!(disconnect.0.contains("forget its in-memory credential"));
        assert!(disconnect.0.contains("Saved provider configuration"));
        assert!(disconnect.0.contains("No request is sent or retried"));
        assert!(ConsentText::disconnect(0, 3, 5, "fixture-model").is_none());
        assert!(ConsentText::disconnect(17, 0, 5, "fixture-model").is_none());
        assert!(ConsentText::disconnect(17, 3, 5, "bad\nmodel").is_none());
        let recovery = ConsentText::recovery(1, 2, 3, 4, 5);
        assert_eq!(recovery.1.title(), "Pixh - End prior local model task");
        assert!(recovery.0.contains("Workspace: 1 / epoch 2"));
        assert!(
            recovery
                .0
                .contains("Run: 3 / user message 4 / catalog revision 5")
        );
        assert!(recovery.0.contains("may have charged usage"));
        assert!(recovery.0.contains("outcome is unknown"));
        assert!(recovery.0.contains("does not cancel a remote request"));
        assert!(!recovery.0.contains("Destination:"));
    }

    #[cfg(all(feature = "native-project-product", target_os = "linux"))]
    #[test]
    fn project_prompt_is_explicit_local_scope_and_distinct_from_model_consent() {
        use std::path::Path;
        let scope = pixh_project::CurrentWorkspace {
            workspace_id: 17,
            workspace_epoch: 3,
            revision: 22,
        };
        let prompt =
            ConsentText::project_read_only(Path::new("/home/fixture/项目/source"), scope).unwrap();
        assert_eq!(prompt.1.title(), "Pixh - Allow local project reading");
        assert_eq!(prompt.1.affirmative(), "Allow read-only access");
        assert!(prompt.0.contains("Folder: /home/fixture/项目/source"));
        assert!(prompt.0.contains("Workspace: 17 (epoch 3, revision 22)"));
        assert!(
            prompt
                .0
                .contains("Read-only for this workspace and session")
        );
        assert!(
            prompt
                .0
                .contains("No file changes, commands, background indexing, or upload to a model")
        );
        assert!(prompt.0.contains("Revoke the folder access or close Pixh"));
        for invalid in [
            "relative",
            "/home/fixture/a\nb",
            "/home/fixture/a\u{202e}b",
            "/home/fixture/a\u{0000}b",
        ] {
            assert!(ConsentText::project_read_only(Path::new(invalid), scope).is_none());
        }
        for invalid in [
            pixh_project::CurrentWorkspace {
                workspace_id: 0,
                ..scope
            },
            pixh_project::CurrentWorkspace {
                workspace_epoch: 0,
                ..scope
            },
            pixh_project::CurrentWorkspace {
                revision: 9_007_199_254_740_992,
                ..scope
            },
        ] {
            assert!(
                ConsentText::project_read_only(Path::new("/home/fixture/project"), invalid)
                    .is_none()
            );
        }
    }

    #[cfg(all(feature = "native-project-product", target_os = "linux"))]
    #[test]
    fn project_picker_receipt_is_one_shot_and_selection_is_not_approval() {
        type FolderCompletion = Completion<Result<Option<std::path::PathBuf>, &'static str>>;
        let _request: fn(&WebviewWindow, ParentValidator, FolderCompletion) =
            request_project_folder;
        let (tx, rx) = std::sync::mpsc::channel();
        let sink = DecisionSink::new(Box::new(move |value| tx.send(value).unwrap()));
        let duplicate = sink.clone();
        sink.resolve(Ok(None));
        duplicate.resolve(Ok(Some(std::path::PathBuf::from("/home/fixture/project"))));
        assert_eq!(
            rx.recv().unwrap(),
            Ok::<Option<std::path::PathBuf>, &'static str>(None)
        );
        assert!(rx.try_recv().is_err());
    }

    #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
    #[test]
    fn plugin_consent_presents_exact_trust_and_catalog_change_without_authority() {
        use plugin_manager::{
            CapabilityDiff, ManagerAction, MetadataSummary, ReviewDetail, ReviewView, Scope,
            native_management::NativeTrustReview,
        };
        use serde_json::{from_value, json};
        // RFC 8032 public test vector only, not a secret or installed trust.
        let descriptor = json!({"schemaVersion":1,"sources":[{
            "sourceId":"fixture_source","signerId":"fixture_signer",
            "publicKeyHex":"d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "pluginIds":["pixh.plugin.fixture"]
        }]});
        let trust =
            NativeTrustReview::from_selected_descriptor(&serde_json::to_vec(&descriptor).unwrap())
                .unwrap();
        let row = &trust.sources()[0];
        let prompt = ConsentText::plugin_trust(&trust).unwrap();
        assert_eq!(prompt.1.title(), "Pixh - Review plugin signing sources");
        assert_eq!(prompt.1.affirmative(), "Trust shown keys for this session");
        for exact in [
            format!("Source: {}", row.source_id.as_str()),
            format!("Signer: {}", row.signer_id.as_str()),
            format!("Public key SHA-256: {}", row.signer_key_sha256.as_str()),
            format!("  Allowed plugin: {}", row.plugin_ids[0].as_str()),
            format!(
                "Reviewed descriptor SHA-256: {}",
                trust.descriptor_sha256().as_str()
            ),
        ] {
            assert!(prompt.0.contains(&exact));
        }
        assert!(
            prompt
                .0
                .contains("Nothing is installed, downloaded or executed.")
        );
        assert!(prompt.0.contains("Trust is not silently restored"));
        // Oversize review must refuse, never truncate allowed identifiers.
        let oversized_sources=(0..8).map(|i|json!({
            "sourceId":format!("s{i}_{}", "x".repeat(60)),
            "signerId":format!("signer{i}_{}", "y".repeat(55)),
            "publicKeyHex":descriptor["sources"][0]["publicKeyHex"],
            "pluginIds":(0..4).map(|j|format!("pixh.plugin.p{i:02}{j:02}.{}", "z".repeat(46))).collect::<Vec<_>>()
        })).collect::<Vec<_>>();
        let oversized = json!({"schemaVersion":1,"sources":oversized_sources});
        let large =
            NativeTrustReview::from_selected_descriptor(&serde_json::to_vec(&oversized).unwrap())
                .unwrap();
        assert!(ConsentText::plugin_trust(&large).is_none());

        // A synthetic display DTO exercises presentation only. No manager
        // approval/commit is created here; the actual lifecycle is separately
        // tested by plugin-manager against signed packages.
        let meta = MetadataSummary {
            plugin_id: row.plugin_ids[0].clone(),
            kind: from_value(json!("core_wasm")).unwrap(),
            abi: from_value(json!("core1_v1")).unwrap(),
            version: from_value(json!("1.0.0")).unwrap(),
            source_id: row.source_id.clone(),
            signer_id: row.signer_id.clone(),
            signer_key_sha256: row.signer_key_sha256.clone(),
            state: from_value(json!("installed_inactive")).unwrap(),
            pack_sha256: from_value(json!("a".repeat(64))).unwrap(),
            manifest_sha256: from_value(json!("b".repeat(64))).unwrap(),
            payload_sha256: from_value(json!("c".repeat(64))).unwrap(),
            pack_bytes: 123,
            required_capabilities: from_value(json!(["redact_context"])).unwrap(),
            optional_capabilities: Vec::new(),
        };
        let mut review = ReviewView {
            detail: ReviewDetail {
                management_only: true,
                ttl_ms: plugin_manager::REVIEW_LIFETIME.as_millis() as u64,
                scope: Scope {
                    owner: "fixture".into(),
                    session: "fixture".into(),
                },
                request_id: "1".repeat(32),
                challenge: "2".repeat(32),
                action: ManagerAction::Install,
                plugin_id: meta.plugin_id.clone(),
                before_stamp: from_value(json!({"revision":0,"state_sha256":"d".repeat(64)}))
                    .unwrap(),
                expected_after_stamp: from_value(
                    json!({"revision":1,"state_sha256":"e".repeat(64)}),
                )
                .unwrap(),
                before: None,
                after: Some(meta),
                capability_diff: CapabilityDiff {
                    added_required: from_value(json!(["redact_context"])).unwrap(),
                    removed_required: Vec::new(),
                    added_optional: Vec::new(),
                    removed_optional: Vec::new(),
                },
            },
            review_sha256: from_value(json!("f".repeat(64))).unwrap(),
        };
        let change = ConsentText::plugin_change(&review).unwrap();
        assert_eq!(change.1.title(), "Pixh - Confirm plugin catalog change");
        assert_eq!(change.1.affirmative(), "Apply reviewed change");
        for exact in [
            "Action: Install",
            "Plugin: pixh.plugin.fixture",
            "Before: none",
            "After: 1.0.0 (Some(InstalledInactive))",
            "Source: fixture_source",
            "Signer: fixture_signer",
            "Added required: [RedactContext]",
            "no plugin code runs and nothing is downloaded",
            "Cancel makes no change",
        ] {
            assert!(change.0.contains(exact), "{exact}");
        }
        assert!(
            change
                .0
                .contains(&format!("Package SHA-256: {}", "a".repeat(64)))
        );
        assert!(
            change
                .0
                .contains(&format!("Review SHA-256: {}", "f".repeat(64)))
        );
        review.detail.management_only = false;
        assert!(ConsentText::plugin_change(&review).is_none());
        review.detail.management_only = true;
        review.detail.ttl_ms += 1;
        assert!(ConsentText::plugin_change(&review).is_none());
    }

    #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
    #[test]
    fn plugin_picker_modes_are_exact_and_receipt_is_one_shot() {
        // Like the project picker test, compile the production adapter type
        // without invoking an OS GUI on the unit-test process.
        type PluginCompletion = Completion<Result<Option<std::path::PathBuf>, &'static str>>;
        let _request: fn(&WebviewWindow, PluginFileKind, ParentValidator, PluginCompletion) =
            request_plugin_file;
        assert_eq!(
            PluginFileKind::TrustDescriptor.presentation(),
            (
                "Pixh - Select a public plugin trust descriptor",
                "Review trust descriptor"
            )
        );
        assert_eq!(
            PluginFileKind::SignedOffer.presentation(),
            (
                "Pixh - Select a local signed plugin bundle",
                "Review signed bundle"
            )
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let sink = DecisionSink::new(Box::new(move |value| tx.send(value).unwrap()));
        let duplicate = sink.clone();
        sink.resolve(Ok(None));
        duplicate.resolve(Ok(Some(std::path::PathBuf::from(
            "/home/fixture/plugin.piwp",
        ))));
        assert_eq!(
            rx.recv().unwrap(),
            Ok::<Option<std::path::PathBuf>, &'static str>(None)
        );
        assert!(rx.try_recv().is_err());
    }

    #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
    #[test]
    fn lsp_native_review_and_picker_policy_exact() {
        use language_service::reviewed_host::{DocumentView, ReviewView, Scope};
        let mut selected = ReviewView {
            scope: Scope {
                workspace_id: 1,
                workspace_epoch: 2,
                revision: 3,
                root_selection_id: 4,
            },
            executable: "/home/fixture/lsp".to_owned(),
            project_root: "/home/fixture/project".to_owned(),
            args: vec!["--stdio".to_owned()],
            executable_bytes: 123,
            executable_sha256: [0x12; 32],
        };
        let start = ConsentText::lsp_start(&selected).unwrap();
        assert_eq!(start.1.title(), "Pixh - Review trusted language server");
        assert_eq!(start.1.affirmative(), "Launch shown executable");
        assert!(start.0.contains("Arguments: --stdio"));
        assert!(start.0.contains("NOT sandboxed"));
        assert!(start.0.contains(&"12".repeat(32)));
        selected.args = vec!["--unsafe".to_owned()];
        assert!(ConsentText::lsp_start(&selected).is_none());
        selected.args = Vec::new();
        selected.executable = "/home/fixture/lsp\u{202e}".to_owned();
        assert!(ConsentText::lsp_start(&selected).is_none());
        let mut document = DocumentView {
            relative: "src/main.rs".to_owned(),
            language: "rust".to_owned(),
            bytes: 10,
            sha256: [0x34; 32],
        };
        let shown = ConsentText::lsp_document(&document).unwrap();
        assert_eq!(shown.1.affirmative(), "Send shown document once");
        assert!(shown.0.contains("Document: src/main.rs"));
        assert!(shown.0.contains(&"34".repeat(32)));
        document.relative = "../secret".to_owned();
        assert!(ConsentText::lsp_document(&document).is_none());
        type Pick = Completion<Result<Option<std::path::PathBuf>, &'static str>>;
        let _picker: fn(&WebviewWindow, LspFileKind, ParentValidator, Pick) = request_lsp_file;
        let _arg_ui: fn(&WebviewWindow, ParentValidator, Completion<Option<LspArguments>>) =
            request_lsp_arguments;
        assert!(!LspFileKind::Executable.presentation().2);
        assert!(LspFileKind::ProjectRoot.presentation().2);
        assert!(!LspFileKind::Document.presentation().2);
        assert_eq!(
            lsp_arg_result(gtk::ResponseType::Yes),
            Some(LspArguments::Stdio)
        );
        assert_eq!(
            lsp_arg_result(gtk::ResponseType::No),
            Some(LspArguments::None)
        );
        assert_eq!(lsp_arg_result(gtk::ResponseType::Cancel), None);
    }

    #[test]
    fn native_adapter_type_boundary_is_compiled_but_not_invoked() {
        let _request: fn(&WebviewWindow, ConsentText, ParentValidator, Completion) = request_dialog;
        assert!(!DIALOG_OPEN.load(Ordering::Acquire));
    }
}
