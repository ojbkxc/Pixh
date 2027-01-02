#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod host;
#[cfg(feature = "native-model-runtime")]
mod model_host;
#[cfg(feature = "native-model-runtime")]
mod native_consent;
mod native_origin;
#[cfg(feature = "native-smoke")]
mod rehearsal_custody;
#[cfg(feature = "native-smoke")]
mod smoke;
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
    let result = tauri::async_runtime::spawn_blocking(move || host.snapshot_wire())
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
                command === 'get_provider_profiles' ? [] :
                command === 'get_purge_settings' ? [] :
                command === 'set_purge_settings' ? ['settings'] :
                command === 'preview_purge_settings' ? ['settings','text'] :
                command === 'enable_model_runtime' ? ['expectedRevision'] :
                command === 'create_provider_profile' ? ['expectedCatalogRevision','endpoint','model','mode','credential'] :
                command === 'activate_provider_profile' ? ['expectedCatalogRevision','profileId','profileRevision','credential'] :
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

#[cfg(feature = "native-smoke")]
fn main() {
    smoke::run();
}

#[cfg(not(feature = "native-smoke"))]
fn main() {
    // The private team WebView feature belongs only to its distinct binary.
    // Never open even an isolated app-local normal profile from this binary.
    if cfg!(feature = "native-team-webview-smoke") {
        std::process::exit(2);
    }
    if std::env::args_os().skip(1).any(|arg| {
        arg == "--pixh-native-smoke"
            || arg == "--pixh-native-transcript-smoke"
            || arg == "--pixh-native-runtime-smoke"
            || arg == "--pixh-native-team-catalog-smoke"
    }) {
        std::process::exit(2);
    }
    let builder = tauri::Builder::default();
    #[cfg(feature = "native-model-runtime")]
    let builder = builder.invoke_handler(tauri::generate_handler![
        get_snapshot,
        queue_run,
        request_cancel,
        create_workspace,
        select_workspace,
        read_transcript,
        append_user_message,
        model_host::get_provider_profiles,
        model_host::get_purge_settings,
        model_host::set_purge_settings,
        model_host::preview_purge_settings,
        model_host::enable_model_runtime,
        model_host::create_provider_profile,
        model_host::activate_provider_profile,
        model_host::send_model_message,
        model_host::read_model_run_status,
        model_host::cancel_model_run,
        model_host::prior_model_recovery_candidates,
        model_host::close_prior_model_run
    ]);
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
        app.manage(host);
        #[cfg(feature = "native-model-runtime")]
        let script = model_bridge();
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
            let status = app.run_return(move |handle, event| {
                if matches!(event, tauri::RunEvent::Ready)
                    && let Some(host) = handle.try_state::<NativeHost>()
                    && let Ok(mut slot) = ready_owner.lock()
                {
                    *slot = Some(host.model.clone());
                }
            });
            // Run-loop has ended; no UI thread is held during worker/actor join.
            // Missing Ready/custody is failure, not a synthetic clean shutdown.
            let retained = owner.lock().ok().and_then(|mut slot| slot.take());
            let closed = retained.is_some_and(|owner| owner.shutdown().is_ok());
            if status != 0 || !closed {
                eprintln!("Pixh model runtime shutdown not confirmed");
                std::process::exit(1);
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
