#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use pixh_host::HostProfile;
use serde::Serialize;
use std::{fs, io, path::Path};
use tauri::{Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

struct NativeHost {
    _profile: HostProfile,
}

#[derive(Serialize)]
struct Capabilities {
    runtime: bool,
    teams: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    schema: u32,
    revision: u64,
    workspaces: Vec<Workspace>,
    selected_workspace_id: Option<String>,
    runs: Vec<Run>,
    capabilities: Capabilities,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Workspace {
    id: String,
    workspace_epoch: String,
    title: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Run {
    id: String,
    workspace_id: String,
    workspace_epoch: String,
    phase: String,
    cancel_requested: bool,
    result_state: String,
}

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
        && matches!(url.path(), "/" | "/index.html")
        && url.query().is_none()
}

impl NativeHost {
    fn snapshot(&self) -> Snapshot {
        // The Rust host acquired a real local profile lock. Durable native
        // workspace store and runtime are not wired in this build; no records
        // or capabilities may be fabricated from browser-local prototype data.
        Snapshot {
            schema: 1,
            revision: 0,
            workspaces: Vec::new(),
            selected_workspace_id: None,
            runs: Vec::new(),
            capabilities: Capabilities {
                runtime: false,
                teams: false,
            },
        }
    }
}

#[tauri::command]
fn get_snapshot(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
) -> Result<Snapshot, &'static str> {
    if window.label() != "main" || !window.url().is_ok_and(|url| local_asset_url(&url)) {
        return Err("native request refused");
    }
    Ok(host.snapshot())
}

fn open_host(app_root: &Path) -> Result<NativeHost, io::Error> {
    // Only the OS application-local-data resolver supplies this directory.
    // Ensure its ordinary parent exists; the owned leaf is created and
    // checked by pixh-host itself, never by recursive public directory creation.
    let parent = app_root
        .parent()
        .ok_or_else(|| io::Error::other("application data root unavailable"))?;
    fs::create_dir_all(parent)
        .map_err(|_| io::Error::other("application data parent unavailable"))?;
    let profile = HostProfile::open(app_root).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(NativeHost { _profile: profile })
}

const BRIDGE: &str = r#"(() => {
    if (window.top !== window) return;
    const bridge = Object.freeze({
        invoke(command, payload) {
            if (command !== 'get_snapshot' || !payload || Object.keys(payload).length !== 0)
                return Promise.reject(new Error('native command unavailable'));
            const invoke = window.__TAURI__?.core?.invoke;
            if (typeof invoke !== 'function') return Promise.reject(new Error('native bridge unavailable'));
            return invoke(command, {});
        }
    });
    Object.defineProperty(window, 'pixhHost', {value: bridge, writable: false, configurable: false});
})();"#;

fn main() {
    let result = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_snapshot])
        .setup(|app| {
            let app_root = app.path().app_local_data_dir()?;
            let host = open_host(&app_root)?;
            // The lock lives in managed state for the life of the application.
            // No default window exists before this point.
            app.manage(host);
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("PIXH")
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
        eprintln!("PIXH could not start");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_embedded_main_asset_navigation_permitted() {
        for (url, windows) in [
            ("tauri://localhost/", false),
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
        ] {
            let url = tauri::Url::parse(url).unwrap();
            assert!(!local_asset_url_for(&url, true));
            assert!(!local_asset_url_for(&url, false));
        }
    }
}
