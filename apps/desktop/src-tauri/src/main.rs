#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod host;
#[cfg(feature = "native-smoke")]
mod smoke;
use host::NativeHost;
use tauri::{Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

fn local_asset_url(url: &tauri::Url) -> bool {
    local_asset_url_for(url, cfg!(windows))
}

fn local_asset_url_for(url: &tauri::Url, windows: bool) -> bool {
    // Tauri 2.12.1 custom protocol is http://tauri.localhost on Windows
    // when use_https_scheme is false, and tauri://localhost on macOS/Linux.
    // Never accept the other platform's origin or ordinary network hosts.
    let local_origin = if windows {
        matches!(
            (url.scheme(), url.host_str()),
            ("http", Some("tauri.localhost"))
        )
    } else {
        matches!((url.scheme(), url.host_str()), ("tauri", Some("localhost")))
    };
    local_origin
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        // Tauri ignores index.html when building its initial app URL.
        // url::Url preserves the empty path for the non-special tauri
        // scheme, whereas Windows' HTTP root parses as "/".
        && (matches!(url.path(), "/" | "/index.html") || (!windows && url.path().is_empty()))
        && url.query().is_none()
}

fn allowed_main(window: &WebviewWindow) -> bool {
    window.label() == "main" && window.url().is_ok_and(|url| local_asset_url(&url))
}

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

#[cfg(feature = "native-smoke")]
fn main() {
    smoke::run();
}

#[cfg(not(feature = "native-smoke"))]
fn main() {
    if std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--pixh-native-smoke" || arg == "--pixh-native-transcript-smoke")
    {
        std::process::exit(2);
    }
    let result = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            queue_run,
            request_cancel,
            create_workspace,
            select_workspace,
            read_transcript,
            append_user_message
        ])
        .setup(|app| {
            let app_root = app.path().app_local_data_dir()?;
            let host = NativeHost::open(&app_root)?;
            // The lock lives in managed state for the life of the application.
            // No default window exists before this point.
            app.manage(host);
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Pixh")
                .inner_size(1200.0, 800.0)
                .min_inner_size(320.0, 480.0)
                .use_https_scheme(false)
                .on_navigation(local_asset_url)
                .initialization_script(BRIDGE)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!());
    if result.is_err() {
        eprintln!("Pixh could not start");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_embedded_main_asset_navigation_permitted() {
        for (url, windows) in [
            ("tauri://localhost", false),
            ("tauri://localhost/", false),
            ("http://tauri.localhost", true),
            ("tauri://localhost/index.html", false),
            ("http://tauri.localhost/index.html#team", true),
        ] {
            let url = tauri::Url::parse(url).unwrap();
            assert!(local_asset_url_for(&url, windows));
            assert!(!local_asset_url_for(&url, !windows));
        }
        for url in [
            "https://example.com/",
            "https://tauri.localhost/",
            "http://127.0.0.1/",
            "http://tauri.localhost:1234/",
            "http://tauri.localhost/other",
            "http://tauri.localhost/?remote=1",
            "http://tauri.localhost.example.com/",
            "http://other@tauri.localhost/",
            "tauri://localhost?remote=1",
            "tauri://localhost:1234",
            "tauri://other@localhost",
            "tauri://localhost.example.com",
            "tauri://localhost/other",
            "tauri://otherhost",
        ] {
            let url = tauri::Url::parse(url).unwrap();
            assert!(!local_asset_url_for(&url, true));
            assert!(!local_asset_url_for(&url, false));
        }
    }
}
