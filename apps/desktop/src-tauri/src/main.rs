#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod host;
#[cfg(any(
    test,
    all(
        target_os = "macos",
        feature = "native-model-runtime",
        not(feature = "native-smoke")
    )
))]
mod macos_menu;
#[cfg(any(
    test,
    all(
        target_os = "macos",
        feature = "native-model-runtime",
        not(feature = "native-smoke")
    )
))]
mod macos_renderer;
#[cfg(feature = "native-model-runtime")]
mod model_host;
#[cfg(feature = "native-model-runtime")]
mod native_consent;
#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
mod native_lsp;
mod native_origin;
#[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
mod native_plugins;
#[cfg(any(
    all(feature = "native-project-product", target_os = "linux"),
    all(feature = "native-windows-project-product", target_os = "windows")
))]
mod native_project;
#[cfg(all(feature = "native-macos-project-metadata", target_os = "macos"))]
#[path = "native_macos_project_ipc.rs"]
mod native_project;
#[cfg(all(
    target_os = "linux",
    feature = "native-project-recovery",
    not(feature = "native-smoke")
))]
mod native_recovery_startup;
#[cfg(any(
    all(feature = "native-project-product", target_os = "linux"),
    all(feature = "native-windows-project-product", target_os = "windows")
))]
mod project_host;
#[cfg(feature = "native-smoke")]
mod rehearsal_custody;
#[cfg(feature = "native-smoke")]
mod smoke;
#[cfg(feature = "native-team-product")]
mod team_catalog;
use host::NativeHost;
use native_origin::{allowed_main, local_asset_url};
use tauri::{Manager, State, WebviewWindow};
#[cfg(not(feature = "native-smoke"))]
use tauri::{WebviewUrl, WebviewWindowBuilder};

#[tauri::command]
async fn get_snapshot(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
) -> Result<serde_json::Value, &'static str> {
    if !allowed_main(&window) {
        #[cfg(feature = "native-smoke")]
        eprintln!("PIXH_SMOKE_FAILURE_34");
        return Err("native request refused");
    }
    let host = host.inner().clone();
    #[cfg(any(
        all(feature = "native-project-product", target_os = "linux"),
        all(feature = "native-windows-project-product", target_os = "windows"),
        all(feature = "native-macos-project-metadata", target_os = "macos")
    ))]
    let project = window
        .try_state::<native_project::NativeProject>()
        .map(|state| state.inner().clone());
    let result = tauri::async_runtime::spawn_blocking(move || {
        let snapshot = host.snapshot_wire()?;
        #[cfg(any(
            all(feature = "native-project-product", target_os = "linux"),
            all(feature = "native-windows-project-product", target_os = "windows"),
            all(feature = "native-macos-project-metadata", target_os = "macos")
        ))]
        {
            let mut snapshot = snapshot;
            let project_ready = project.is_some_and(|owner| owner.ready());
            if project_ready {
                let caps = snapshot
                    .get_mut("capabilities")
                    .and_then(serde_json::Value::as_object_mut)
                    .ok_or("native project unavailable")?;
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                caps.insert("projectReadOnly".into(), true.into());
                #[cfg(all(feature = "native-windows-project-product", target_os = "windows"))]
                caps.insert("projectOwnedArea".into(), true.into());
                #[cfg(target_os = "macos")]
                caps.insert("projectMetadata".into(), true.into());
            }
            #[cfg(all(target_os = "linux", feature = "native-compatible-v7-project-startup"))]
            if !project_ready {
                // The actor may have opened C5 storage while this native
                // OS protected project policy is unavailable. Never expose
                // an executable C5 capability without the actual owner.
                let caps = snapshot
                    .get_mut("capabilities")
                    .and_then(serde_json::Value::as_object_mut)
                    .ok_or("native project unavailable")?;
                for key in [
                    "projectTaskExecution",
                    "projectTaskSetupAllowed",
                    "projectTaskRunIdle",
                    "projectTaskMutationBlocked",
                    "projectTaskReactivationAllowed",
                ] {
                    caps.remove(key);
                }
            }
            Ok(snapshot)
        }
        #[cfg(not(any(
            all(feature = "native-project-product", target_os = "linux"),
            all(feature = "native-windows-project-product", target_os = "windows"),
            all(feature = "native-macos-project-metadata", target_os = "macos")
        )))]
        Ok(snapshot)
    })
    .await
    .map_err(|_| {
        #[cfg(feature = "native-smoke")]
        eprintln!("PIXH_SMOKE_FAILURE_35");
        "native journal unavailable"
    })?;
    #[cfg(feature = "native-smoke")]
    if result.is_ok() {
        window.state::<smoke::SmokeState>().observe_snapshot();
    } else {
        eprintln!("PIXH_SMOKE_FAILURE_35");
    }
    result
}

#[tauri::command]
async fn queue_run(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
) -> Result<(), &'static str> {
    if !allowed_main(&window) {
        return Err("native request refused");
    }
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        host.queue(&workspace_id, &workspace_epoch, expected_revision)
    })
    .await
    .map_err(|_| "native queue outcome unknown")?
}

#[tauri::command]
async fn request_cancel(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    workspace_id: String,
    workspace_epoch: String,
    run_id: String,
    expected_revision: u64,
) -> Result<(), &'static str> {
    if !allowed_main(&window) {
        return Err("native request refused");
    }
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        host.cancel(&workspace_id, &workspace_epoch, &run_id, expected_revision)
    })
    .await
    .map_err(|_| "native cancellation outcome unknown")?
}

#[tauri::command]
async fn create_workspace(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    title: String,
    expected_revision: u64,
) -> Result<(), &'static str> {
    if !allowed_main(&window) {
        return Err("native request refused");
    }
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || host.create_workspace(&title, expected_revision))
        .await
        .map_err(|_| "native workspace outcome unknown")?
}

#[tauri::command]
async fn select_workspace(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
) -> Result<(), &'static str> {
    if !allowed_main(&window) {
        return Err("native request refused");
    }
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        host.select_workspace(&workspace_id, &workspace_epoch, expected_revision)
    })
    .await
    .map_err(|_| "native workspace selection outcome unknown")?
}

#[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
#[tauri::command]
async fn read_transcript(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    after_revision: u64,
    limit: usize,
) -> Result<pixh_store::TranscriptPage, &'static str> {
    if !allowed_main(&window) {
        return Err("native request refused");
    }
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        host.read_transcript(
            &workspace_id,
            &workspace_epoch,
            expected_revision,
            after_revision,
            limit,
        )
    })
    .await
    .map_err(|_| "native transcript unavailable")?
}
#[cfg(feature = "native-model-runtime")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TranscriptWindowPayload {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    before_revision: Option<u64>,
    limit: usize,
}

#[cfg(feature = "native-model-runtime")]
#[tauri::command]
async fn read_transcript_window(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: tauri::ipc::Request<'_>,
) -> Result<pixh_store::TranscriptWindow, &'static str> {
    if !allowed_main(&window) {
        return Err("native request refused");
    }
    let tauri::ipc::InvokeBody::Json(value) = request.body() else {
        return Err("native transcript cursor refused");
    };
    let object = value
        .as_object()
        .ok_or("native transcript cursor refused")?;
    let keys = [
        "workspaceId",
        "workspaceEpoch",
        "expectedRevision",
        "beforeRevision",
        "limit",
    ];
    if object.len() != keys.len() || keys.iter().any(|key| !object.contains_key(*key)) {
        return Err("native transcript cursor refused");
    }
    let payload: TranscriptWindowPayload =
        serde_json::from_value(value.clone()).map_err(|_| "native transcript cursor refused")?;
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        host.read_transcript_window(
            &payload.workspace_id,
            &payload.workspace_epoch,
            payload.expected_revision,
            payload.before_revision,
            payload.limit,
        )
    })
    .await
    .map_err(|_| "native transcript unavailable")?
}

#[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
#[tauri::command]
async fn append_user_message(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    text: String,
) -> Result<host::AppendMessageReceipt, &'static str> {
    if !allowed_main(&window) {
        return Err("native request refused");
    }
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        host.append_user_message(&workspace_id, &workspace_epoch, expected_revision, &text)
    })
    .await
    .map_err(|_| "native message outcome unknown; refresh state")?
}

const BRIDGE: &str = r#"(() => {
    if (window.top !== window) return;
    const bridge = Object.freeze({
        invoke(command, payload) {
            const keys = command === 'get_snapshot' ? [] :
                command === 'queue_run' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'request_cancel' ? ['workspaceId','workspaceEpoch','runId','expectedRevision'] :
                command === 'create_workspace' ? ['title','expectedRevision'] :
                command === 'select_workspace' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'read_transcript' ? ['workspaceId','workspaceEpoch','expectedRevision','afterRevision','limit'] :
                command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] : null;
            if (!keys || !payload || Object.keys(payload).length !== keys.length ||
                !keys.every(key => Object.hasOwn(payload, key)))
                return Promise.reject(new Error('native command unavailable'));
            const invoke = window.__TAURI__?.core?.invoke;
            if (typeof invoke !== 'function') return Promise.reject(new Error('native bridge unavailable'));
            return invoke(command, payload);
        }
    });
    Object.defineProperty(window, 'pixhHost', {value: bridge, writable: false, configurable: false});
})();"#;

#[cfg(feature = "native-model-runtime")]
fn model_bridge() -> String {
    const TAIL: &str = "command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] : null;";
    let replacement = r#"command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] :
                command === 'read_transcript_window' ? ['workspaceId','workspaceEpoch','expectedRevision','beforeRevision','limit'] :
                command === 'get_provider_profiles' ? [] :
                command === 'pi_session_request' ? ['link','action','expected','text'] :
                command === 'list_provider_models' ? ['expectedCatalogRevision','endpoint','listing','transport','credential'] :
                command === 'get_purge_settings' ? [] :
                command === 'set_purge_settings' ? ['settings'] :
                command === 'preview_purge_settings' ? ['settings','text'] :
                command === 'enable_model_runtime' ? ['expectedRevision'] :
                command === 'create_provider_profile' ? ['expectedCatalogRevision','endpoint','model','mode','credential', ...(payload && Object.hasOwn(payload, 'transport') && ['public-https','local-loopback-anonymous'].includes(payload.transport) ? ['transport'] : [])] :
                command === 'activate_provider_profile' ? ['expectedCatalogRevision','profileId','profileRevision','credential', ...(payload && Object.hasOwn(payload, 'transport') && ['public-https','local-loopback-anonymous'].includes(payload.transport) ? ['transport'] : [])] :
                command === 'forget_provider_credential' ? ['expectedCatalogRevision','profileId','profileRevision'] :
                command === 'set_provider_profile_state' ? ['expectedCatalogRevision','profileId','profileRevision','state'] :
                command === 'send_model_message' ? ['workspaceId','workspaceEpoch','userMessageId','expectedRevision','profileId','profileRevision'] :
                command === 'read_model_run_status' ? ['workspaceId','workspaceEpoch','userMessageId','expectedRevision'] :
                command === 'cancel_model_run' ? ['workspaceId','workspaceEpoch','runId','expectedRevision'] :
                command === 'prior_model_recovery_candidates' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'close_prior_model_run' ? ['workspaceId','workspaceEpoch','expectedRevision','runId','userMessageId'] : null;"#;
    assert_eq!(
        BRIDGE.matches(TAIL).count(),
        1,
        "model bridge anchor changed"
    );
    BRIDGE.replace(TAIL, replacement)
}

#[cfg(feature = "native-anthropic-model-runtime")]
fn model_protocol_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let replacement = r#" :
                command === 'get_protocol_model_setup' ? [] :
                command === 'migrate_protocol_model_storage' ? ['expectedRevision'] :
                command === 'enable_protocol_model_runtime' ? ['expectedRevision'] :
                command === 'get_protocol_provider_profiles' ? ['expectedRevision'] :
                command === 'migrate_protocol_provider_profiles' ? ['expectedRevision','expectedCatalogRevision'] :
                command === 'create_protocol_provider_profile' ? ['expectedRevision','expectedCatalogRevision','destination','model'] :
                command === 'set_protocol_provider_state' ? ['expectedRevision','expectedCatalogRevision','profileId','profileRevision','state'] :
                command === 'activate_protocol_provider_profile' ? ['expectedRevision','expectedCatalogRevision','profileId','profileRevision','credential'] :
                command === 'disconnect_protocol_provider_profile' ? ['expectedRevision','expectedCatalogRevision','profileId','profileRevision'] :
                command === 'send_protocol_model_message' ? ['expectedRevision','expectedCatalogRevision','profileId','profileRevision','workspaceId','workspaceEpoch','userMessageId','maxTokens'] :
                command === 'read_protocol_model_run_status' ? ['expectedRevision','workspaceId','workspaceEpoch','userMessageId'] :
                command === 'cancel_protocol_model_run' ? ['expectedRevision','workspaceId','workspaceEpoch','runId'] :
                command === 'close_prior_protocol_model_run' ? ['expectedRevision','workspaceId','workspaceEpoch','userMessageId','runId'] : null;"#;
    assert_eq!(
        script.matches(TAIL).count(),
        1,
        "protocol model bridge anchor changed"
    );
    script.replace(TAIL, replacement)
}

#[cfg(feature = "native-model-discovery")]
fn model_discovery_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let discovery_replacement = r#" :
                command === 'discover_provider_models' ? ['expectedCatalogRevision','profileId','profileRevision','destination'] : null;"#;
    assert_eq!(
        script.matches(TAIL).count(),
        1,
        "model discovery bridge anchor changed"
    );
    script.replace(TAIL, discovery_replacement)
}

#[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
fn lsp_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let replacement = r#" :
                command === 'get_native_lsp_status' ? [] :
                command === 'start_native_lsp' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'choose_native_lsp_document' || command === 'stop_native_lsp' ? ['sessionId','workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'query_native_lsp_hover' ? ['sessionId','workspaceId','workspaceEpoch','expectedRevision','line','character'] : null;"#;
    assert_eq!(script.matches(TAIL).count(), 1, "LSP bridge anchor changed");
    script.replace(TAIL, replacement)
}
#[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
fn plugin_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let replacement = r#" :
                command === 'get_plugin_inventory' ? [] :
                command === 'open_plugin_management' ? [] :
                command === 'import_plugin_offer' ? ['sessionId','sourceId'] :
                command === 'review_plugin_change' ? ['sessionId','requestId','revision','stateSha256','action','pluginId','expectedPreviousPackSha256','proposedNextPackSha256'] :
                command === 'close_plugin_management' ? ['sessionId'] : null;"#;
    assert_eq!(
        script.matches(TAIL).count(),
        1,
        "plugin bridge anchor changed"
    );
    script.replace(TAIL, replacement)
}

#[cfg(feature = "native-team-product")]
fn team_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let team_replacement = r#" :
                command === 'get_team_catalog_setup' ? [] :
                command === 'enable_team_catalog' ? ['expectedRevision'] :
                command === 'get_team_catalog_capabilities' ? [] :
                command === 'read_team_catalog' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'edit_team_catalog' ? ['scope','edit'] : null;"#;
    assert_eq!(
        script.matches(TAIL).count(),
        1,
        "team bridge anchor changed"
    );
    script.replace(TAIL, team_replacement)
}

#[cfg(feature = "native-team-execution-product")]
fn team_execution_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let execution_replacement = r#" :
                command === 'get_team_execution_setup' ? [] :
                command === 'enable_team_execution_setup' ? ['expectedRevision'] :
                command === 'read_team_member_profiles' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'bind_team_member_profile' ? ['workspaceId','workspaceEpoch','expectedRevision','memberId','memberRevision','expectedBindingRevision','expectedProviderCatalogRevision','profileId','profileRevision'] :
                command === 'send_team_task' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId','bindingRevision'] :
                command === 'read_team_execution' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId'] :
                command === 'cancel_team_task' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId','runId'] :
                command === 'review_team_result' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId','runId','resultId','accept'] :
                command === 'prior_team_candidates' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'reconcile_prior_team' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId','runId'] : null;"#;
    assert_eq!(
        script.matches(TAIL).count(),
        1,
        "team execution bridge anchor changed"
    );
    script.replace(TAIL, execution_replacement)
}
#[cfg(feature = "native-team-wave-product")]
fn team_wave_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let replacement = r#" :
                command === 'send_team_wave' ? ['workspaceId','workspaceEpoch','expectedRevision','tasks'] :
                command === 'read_team_wave' ? ['workspaceId','workspaceEpoch','expectedRevision','taskIds'] : null;"#;
    assert_eq!(
        script.matches(TAIL).count(),
        1,
        "team wave bridge anchor changed"
    );
    script.replace(TAIL, replacement)
}

#[cfg(any(
    all(feature = "native-project-product", target_os = "linux"),
    all(feature = "native-windows-project-product", target_os = "windows"),
    all(feature = "native-macos-project-metadata", target_os = "macos")
))]
fn project_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let replacement = r#" :
                command === 'choose_project_root' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'get_project_grant' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'list_project_directory' ? ['workspaceId','workspaceEpoch','expectedRevision','grantId','components'] :
                command === 'read_project_text' ? ['workspaceId','workspaceEpoch','expectedRevision','grantId','components'] :
                command === 'revoke_project_grant' ? ['workspaceId','workspaceEpoch','expectedRevision','grantId'] : null;"#;
    assert_eq!(
        script.matches(TAIL).count(),
        1,
        "project bridge anchor changed"
    );
    #[cfg(all(feature = "native-macos-project-metadata", target_os = "macos"))]
    let replacement = replacement.replace(
        "                command === 'read_project_text' ? ['workspaceId','workspaceEpoch','expectedRevision','grantId','components'] :\n",
        "",
    );
    #[cfg(all(feature = "native-macos-project-metadata", target_os = "macos"))]
    let replacement = replacement.as_str();
    script.replace(TAIL, replacement)
}

#[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
fn project_worker_bridge(script: String) -> String {
    const TAIL: &str = " : null;";
    let replacement = r#" :
                command === 'get_project_task_setup' ? ['workspaceId','workspaceEpoch','expectedRevision'] :
                command === 'send_project_task' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId'] :
                command === 'cancel_project_task' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId'] :
                command === 'read_project_task_status' ? ['workspaceId','workspaceEpoch','expectedRevision','runId'] :
                command === 'read_project_task_result' ? ['workspaceId','workspaceEpoch','expectedRevision','runId'] :
                command === 'read_project_task_link' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId'] :
                command === 'review_project_task_result' ? ['workspaceId','workspaceEpoch','expectedRevision','taskId','runId','resultId','decision'] : null;"#;
    assert_eq!(
        script.matches(TAIL).count(),
        1,
        "project worker bridge anchor changed"
    );
    script.replace(TAIL, replacement)
}

#[cfg(feature = "native-smoke")]
fn main() {
    smoke::run();
}

#[cfg(not(feature = "native-smoke"))]
fn project_recovery_argument(args: &[std::ffi::OsString]) -> Result<bool, ()> {
    // Reserve the entire maintenance argument family, including suffixes,
    // assignments, truncated variants and non-Unicode suffix bytes. Only
    // the exact sole argument is accepted; no lookalike starts normal UI.
    if args.len() == 1 && args[0] == "--recover-project-history" {
        return Ok(true);
    }
    if args
        .iter()
        .any(|arg| arg.as_encoded_bytes().starts_with(b"--recover-project"))
    {
        return Err(());
    }
    Ok(false)
}

#[cfg(all(test, not(feature = "native-smoke")))]
#[test]
fn project_recovery_startup_argument_is_exact_and_exclusive() {
    use std::ffi::OsString;
    assert_eq!(project_recovery_argument(&[]), Ok(false));
    assert_eq!(
        project_recovery_argument(&[OsString::from("--recover-project-history")]),
        Ok(true)
    );
    for malformed in [
        "--recover-project-history-extra",
        "--recover-project-history=anything",
        "--recover-project",
        "--recover-project-histor",
    ] {
        assert_eq!(
            project_recovery_argument(&[OsString::from(malformed)]),
            Err(())
        );
    }
    assert_eq!(
        project_recovery_argument(&[
            OsString::from("--recover-project-history"),
            OsString::from("--recover-project-history")
        ]),
        Err(())
    );
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut malformed = b"--recover-project-history".to_vec();
        malformed.push(0xff);
        assert_eq!(
            project_recovery_argument(&[OsString::from_vec(malformed)]),
            Err(())
        );
    }
    assert_eq!(
        project_recovery_argument(&[
            OsString::from("--recover-project-history"),
            OsString::from("path")
        ]),
        Err(())
    );
}

#[cfg(not(feature = "native-smoke"))]
fn main() {
    // The private team WebView feature belongs only to its distinct binary.
    // Never open even an isolated app-local normal profile from this binary.
    if cfg!(any(
        feature = "native-team-webview-smoke",
        feature = "native-macos-quit-rehearsal"
    )) {
        std::process::exit(2);
    }
    if std::env::args_os().skip(1).any(|arg| {
        arg == "--pixh-native-smoke"
            || arg == "--pixh-native-transcript-smoke"
            || arg == "--pixh-native-runtime-smoke"
            || arg == "--pixh-native-team-catalog-smoke"
            || arg == "--pixh-native-macos-quit-rehearsal"
    }) {
        std::process::exit(2);
    }
    // Reserve the exact maintenance argument even in ordinary builds:
    // never turn a refused recovery invocation into an ordinary startup.
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match project_recovery_argument(&args) {
        Ok(true) => {
            #[cfg(all(target_os = "linux", feature = "native-project-recovery"))]
            native_recovery_startup::run_entry(tauri::generate_context!());
            #[cfg(not(all(target_os = "linux", feature = "native-project-recovery")))]
            std::process::exit(2);
        }
        Err(()) => std::process::exit(2),
        Ok(false) => {}
    }
    let builder = tauri::Builder::default();
    #[cfg(all(target_os = "macos", feature = "native-model-runtime"))]
    let builder = macos_menu::configure(builder);
    #[cfg(all(target_os = "macos", feature = "native-model-runtime"))]
    let builder = macos_renderer::configure(builder);
    #[cfg(feature = "native-model-runtime")]
    macro_rules! model_native_handlers {
        ($($extra:path),*) => {
            tauri::generate_handler![
        get_snapshot,
        queue_run,
        request_cancel,
        create_workspace,
        select_workspace,
        read_transcript,
        append_user_message,
        read_transcript_window,
        model_host::get_provider_profiles,
        model_host::pi_session_request,
        model_host::list_provider_models,
        model_host::get_purge_settings,
        model_host::set_purge_settings,
        model_host::preview_purge_settings,
        model_host::enable_model_runtime,
        model_host::create_provider_profile,
        model_host::activate_provider_profile,
        model_host::forget_provider_credential,
        model_host::set_provider_profile_state,
        model_host::send_model_message,
        model_host::read_model_run_status,
        model_host::cancel_model_run,
        model_host::prior_model_recovery_candidates,
        model_host::close_prior_model_run, $($extra),*]
        };
    }
    #[cfg(all(
        feature = "native-model-runtime",
        not(feature = "native-team-product"),
        not(feature = "native-model-discovery"),
        not(feature = "native-plugin-management"),
        not(feature = "native-lsp-reviewed-host"),
        not(feature = "native-anthropic-model-runtime")
    ))]
    let builder = builder.invoke_handler(model_native_handlers!());
    #[cfg(feature = "native-anthropic-model-runtime")]
    let builder = builder.invoke_handler(model_native_handlers!(
        model_host::protocol_host::get_protocol_model_setup,
        model_host::protocol_host::migrate_protocol_model_storage,
        model_host::protocol_host::enable_protocol_model_runtime,
        model_host::protocol_host::get_protocol_provider_profiles,
        model_host::protocol_host::migrate_protocol_provider_profiles,
        model_host::protocol_host::create_protocol_provider_profile,
        model_host::protocol_host::set_protocol_provider_state,
        model_host::protocol_host::activate_protocol_provider_profile,
        model_host::protocol_host::disconnect_protocol_provider_profile,
        model_host::protocol_host::send_protocol_model_message,
        model_host::protocol_host::read_protocol_model_run_status,
        model_host::protocol_host::cancel_protocol_model_run,
        model_host::protocol_host::close_prior_protocol_model_run
    ));
    #[cfg(all(
        feature = "native-model-discovery",
        not(feature = "native-workspace-combined")
    ))]
    let builder = builder.invoke_handler(model_native_handlers!(
        model_host::discovery::discover_provider_models
    ));
    #[cfg(all(
        feature = "native-plugin-management",
        target_os = "linux",
        not(feature = "native-workspace-combined")
    ))]
    let builder = builder.invoke_handler(model_native_handlers!(
        native_plugins::get_plugin_inventory,
        native_plugins::open_plugin_management,
        native_plugins::import_plugin_offer,
        native_plugins::review_plugin_change,
        native_plugins::close_plugin_management
    ));
    #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
    let builder = builder.invoke_handler(model_native_handlers!(
        native_lsp::get_native_lsp_status,
        native_lsp::start_native_lsp,
        native_lsp::choose_native_lsp_document,
        native_lsp::query_native_lsp_hover,
        native_lsp::stop_native_lsp
    ));
    #[cfg(feature = "native-team-product")]
    macro_rules! team_native_handlers {
        ($($extra:path),*) => {
            model_native_handlers!(
                model_host::team_host::get_team_catalog_setup,
                model_host::team_host::enable_team_catalog,
                model_host::team_host::get_team_catalog_capabilities,
                model_host::team_host::read_team_catalog,
                model_host::team_host::edit_team_catalog $(,$extra)*
            )
        };
    }
    #[cfg(all(
        feature = "native-team-product",
        not(feature = "native-team-execution-product")
    ))]
    let builder = builder.invoke_handler(team_native_handlers!());
    #[cfg(feature = "native-team-execution-product")]
    macro_rules! execution_native_handlers {
        ($($extra:path),*) => {
            team_native_handlers!(
                model_host::team_execution_host::get_team_execution_setup,
                model_host::team_execution_host::enable_team_execution_setup,
                model_host::team_execution_host::read_team_member_profiles,
                model_host::team_execution_host::bind_team_member_profile,
                model_host::team_execution_host::send_team_task,
                model_host::team_execution_host::read_team_execution,
                model_host::team_execution_host::cancel_team_task,
                model_host::team_execution_host::review_team_result,
                model_host::team_execution_host::prior_team_candidates,
                model_host::team_execution_host::reconcile_prior_team $(,$extra)*
            )
        };
    }
    #[cfg(all(
        feature = "native-team-execution-product",
        not(feature = "native-project-product"),
        not(feature = "native-windows-project-product"),
        not(feature = "native-macos-project-metadata"),
        not(feature = "native-team-wave-product")
    ))]
    let builder = builder.invoke_handler(execution_native_handlers!());
    #[cfg(all(
        feature = "native-team-wave-product",
        not(feature = "native-workspace-combined")
    ))]
    let builder = builder.invoke_handler(execution_native_handlers!(
        model_host::team_execution_host::team_wave_host::send_team_wave,
        model_host::team_execution_host::team_wave_host::read_team_wave
    ));
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    let builder = builder.invoke_handler(execution_native_handlers!(
        native_project::choose_project_root,
        native_project::get_project_grant,
        native_project::list_project_directory,
        native_project::read_project_text,
        native_project::revoke_project_grant,
        model_host::project_worker_host::get_project_task_setup,
        model_host::project_worker_host::send_project_task,
        model_host::project_worker_host::cancel_project_task,
        model_host::project_worker_host::read_project_task_status,
        model_host::project_worker_host::read_project_task_result,
        model_host::project_worker_host::read_project_task_link,
        model_host::project_worker_host::review_project_task_result
    ));
    #[cfg(all(
        not(feature = "native-project-worker-product"),
        not(feature = "native-workspace-combined"),
        any(
            all(feature = "native-project-product", target_os = "linux"),
            all(feature = "native-windows-project-product", target_os = "windows")
        )
    ))]
    let builder = builder.invoke_handler(execution_native_handlers!(
        native_project::choose_project_root,
        native_project::get_project_grant,
        native_project::list_project_directory,
        native_project::read_project_text,
        native_project::revoke_project_grant
    ));
    #[cfg(all(
        feature = "native-macos-project-metadata",
        target_os = "macos",
        not(feature = "native-workspace-combined")
    ))]
    let builder = builder.invoke_handler(execution_native_handlers!(
        native_project::choose_project_root,
        native_project::get_project_grant,
        native_project::list_project_directory,
        native_project::revoke_project_grant
    ));
    // One exact handler for a reviewed combined platform. Never install a
    // second handler after an isolated model, plugin, wave or project arm.
    #[cfg(feature = "native-workspace-combined")]
    macro_rules! workspace_native_handlers {
        ($($extra:path),*) => {
            execution_native_handlers!(
                model_host::discovery::discover_provider_models,
                model_host::team_execution_host::team_wave_host::send_team_wave,
                model_host::team_execution_host::team_wave_host::read_team_wave $(,$extra)*
            )
        };
    }
    #[cfg(all(feature = "native-workspace-linux", target_os = "linux"))]
    let builder = builder.invoke_handler(workspace_native_handlers!(
        native_plugins::get_plugin_inventory,
        native_plugins::open_plugin_management,
        native_plugins::import_plugin_offer,
        native_plugins::review_plugin_change,
        native_plugins::close_plugin_management,
        native_project::choose_project_root,
        native_project::get_project_grant,
        native_project::list_project_directory,
        native_project::read_project_text,
        native_project::revoke_project_grant
    ));
    #[cfg(all(feature = "native-workspace-windows", target_os = "windows"))]
    let builder = builder.invoke_handler(workspace_native_handlers!(
        native_project::choose_project_root,
        native_project::get_project_grant,
        native_project::list_project_directory,
        native_project::read_project_text,
        native_project::revoke_project_grant
    ));
    #[cfg(all(feature = "native-workspace-macos", target_os = "macos"))]
    let builder = builder.invoke_handler(workspace_native_handlers!(
        native_project::choose_project_root,
        native_project::get_project_grant,
        native_project::list_project_directory,
        native_project::revoke_project_grant
    ));
    #[cfg(not(feature = "native-model-runtime"))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        get_snapshot,
        queue_run,
        request_cancel,
        create_workspace,
        select_workspace,
        read_transcript,
        append_user_message
    ]);
    let builder = builder.setup(|app| {
        let app_root = app.path().app_local_data_dir()?;
        let host = NativeHost::open(&app_root)?;
        // The lock lives in managed state for the life of the application.
        // No default window exists before this point.
        #[cfg(all(feature = "native-macos-project-metadata", target_os = "macos"))]
        app.manage(native_project::NativeProject::open(host.clone(), &app_root));
        app.manage(host);
        #[cfg(any(
            all(feature = "native-project-product", target_os = "linux"),
            all(feature = "native-windows-project-product", target_os = "windows")
        ))]
        app.manage(native_project::NativeProject::open(&app_root));
        #[cfg(feature = "native-model-runtime")]
        let script = model_bridge();
        #[cfg(feature = "native-anthropic-model-runtime")]
        let script = model_protocol_bridge(script);
        #[cfg(feature = "native-model-discovery")]
        let script = model_discovery_bridge(script);
        #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
        let script = plugin_bridge(script);
        #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
        let script = lsp_bridge(script);
        #[cfg(feature = "native-team-product")]
        let script = team_bridge(script);
        #[cfg(feature = "native-team-execution-product")]
        let script = team_execution_bridge(script);
        #[cfg(feature = "native-team-wave-product")]
        let script = team_wave_bridge(script);
        #[cfg(any(
            all(feature = "native-project-product", target_os = "linux"),
            all(feature = "native-windows-project-product", target_os = "windows"),
            all(feature = "native-macos-project-metadata", target_os = "macos")
        ))]
        let script = project_bridge(script);
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        let script = project_worker_bridge(script);
        #[cfg(not(feature = "native-model-runtime"))]
        let script = BRIDGE;
        WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
            .title("Pixh")
            .inner_size(1200.0, 800.0)
            .min_inner_size(320.0, 480.0)
            .use_https_scheme(false)
            .on_navigation(local_asset_url)
            .initialization_script(script)
            .build()?;
        Ok(())
    });
    #[cfg(not(feature = "native-model-runtime"))]
    let result = builder.run(tauri::generate_context!());
    #[cfg(feature = "native-model-runtime")]
    let result = match builder.build(tauri::generate_context!()) {
        Ok(app) => {
            // Tauri 2.12.1 runs Builder::setup on Ready, not during build().
            // Capture the real managed owner only after setup has completed;
            // lookup before run_return would panic before window creation.
            let owner = std::sync::Arc::new(std::sync::Mutex::new(None));
            let ready_owner = owner.clone();
            #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
            let lsp_owner = std::sync::Arc::new(std::sync::Mutex::new(None));
            #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
            let ready_lsp = lsp_owner.clone();
            #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
            let plugin_owner = std::sync::Arc::new(std::sync::Mutex::new(None));
            #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
            let ready_plugins = plugin_owner.clone();
            #[cfg(any(
                all(feature = "native-project-product", target_os = "linux"),
                all(feature = "native-windows-project-product", target_os = "windows"),
                all(feature = "native-macos-project-metadata", target_os = "macos")
            ))]
            let project_owner = std::sync::Arc::new(std::sync::Mutex::new(None));
            #[cfg(any(
                all(feature = "native-project-product", target_os = "linux"),
                all(feature = "native-windows-project-product", target_os = "windows"),
                all(feature = "native-macos-project-metadata", target_os = "macos")
            ))]
            let ready_project = project_owner.clone();
            let status = app.run_return(move |handle, event| {
                if matches!(event, tauri::RunEvent::Ready)
                    && let Some(host) = handle.try_state::<NativeHost>()
                    && let Ok(mut slot) = ready_owner.lock()
                {
                    *slot = Some(host.model.clone());
                }
                #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
                if matches!(event, tauri::RunEvent::Ready)
                    && let Some(host) = handle.try_state::<NativeHost>()
                    && let Ok(mut slot) = ready_lsp.lock()
                {
                    *slot = Some(host.lsp.clone());
                }
                #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
                if matches!(event, tauri::RunEvent::ExitRequested { .. })
                    && let Some(host) = handle.try_state::<NativeHost>()
                {
                    host.lsp.begin_shutdown();
                }
                #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
                if matches!(event, tauri::RunEvent::Ready)
                    && let Some(host) = handle.try_state::<NativeHost>()
                    && let Ok(mut slot) = ready_plugins.lock()
                {
                    *slot = Some(host.plugins.clone());
                }
                #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
                if matches!(event, tauri::RunEvent::ExitRequested { .. })
                    && let Some(host) = handle.try_state::<NativeHost>()
                {
                    host.plugins.begin_shutdown();
                }
                #[cfg(any(
                    all(feature = "native-project-product", target_os = "linux"),
                    all(feature = "native-windows-project-product", target_os = "windows"),
                    all(feature = "native-macos-project-metadata", target_os = "macos")
                ))]
                if matches!(event, tauri::RunEvent::Ready)
                    && let Some(project) = handle.try_state::<native_project::NativeProject>()
                    && let Ok(mut slot) = ready_project.lock()
                {
                    *slot = Some(project.inner().clone());
                }
            });
            // Run-loop has ended; no UI thread is held during worker/actor join.
            // Missing Ready/custody is failure, not a synthetic clean shutdown.
            #[cfg(any(
                all(feature = "native-project-product", target_os = "linux"),
                all(feature = "native-windows-project-product", target_os = "windows"),
                all(feature = "native-macos-project-metadata", target_os = "macos")
            ))]
            let project_closed = project_owner
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
                .is_some_and(|owner| owner.shutdown().is_ok());
            #[cfg(not(any(
                all(feature = "native-project-product", target_os = "linux"),
                all(feature = "native-windows-project-product", target_os = "windows"),
                all(feature = "native-macos-project-metadata", target_os = "macos")
            )))]
            let project_closed = true;
            #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
            let plugins_closed = plugin_owner
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
                .is_some_and(|owner| owner.shutdown().is_ok());
            #[cfg(not(all(feature = "native-plugin-management", target_os = "linux")))]
            let plugins_closed = true;
            #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
            let lsp_closed = lsp_owner
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
                .is_some_and(|owner| owner.shutdown().is_ok());
            #[cfg(not(all(feature = "native-lsp-reviewed-host", target_os = "linux")))]
            let lsp_closed = true;
            let retained = owner.lock().ok().and_then(|mut slot| slot.take());
            let closed = retained.is_some_and(|owner| owner.shutdown().is_ok())
                && project_closed
                && plugins_closed
                && lsp_closed;
            if !closed {
                eprintln!("Pixh model runtime shutdown not confirmed");
                std::process::exit(1);
            }
            if status != 0 {
                std::process::exit(status);
            }
            Ok(())
        }
        Err(error) => Err(error),
    };
    if result.is_err() {
        eprintln!("Pixh could not start");
        std::process::exit(1);
    }
}
