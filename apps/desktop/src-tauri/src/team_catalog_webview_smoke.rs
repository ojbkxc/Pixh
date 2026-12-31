//! Actual embedded workbench UI/IPC proof against the isolated v4 catalog.
//! Separate binary/identity/ACL; no normal startup, provider or user profile.
use crate::{
    native_origin::{allowed_main, local_asset_url},
    rehearsal_custody::private_directory,
    team_catalog::Error,
    team_catalog_webview_fixture::{Fixture, verify_reopen},
};
use serde_json::{Value, json};
use std::{
    io,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use tauri::{Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const ID: &str = "com.ojbkxc.pixh.team-catalog-smoke";
pub(crate) const ARG: &str = "--pixh-native-team-catalog-smoke";
pub(crate) const MARKER: &str = "PIXH_NATIVE_TEAM_CATALOG_SMOKE_VERIFIED_V1";
const OBSERVER: &str = include_str!("team-catalog-smoke.js");
fn refused() -> io::Error {
    io::Error::other("private team catalog proof refused")
}
pub(crate) fn stage(code: u8) {
    eprintln!("PIXH_TEAM_CATALOG_SMOKE_STAGE_{code}")
}
pub(crate) fn fail(code: u8) {
    eprintln!("PIXH_TEAM_CATALOG_SMOKE_FAILURE_{code}")
}

#[derive(Clone)]
struct RehearsalState {
    owned: Arc<Mutex<Option<Fixture>>>,
    received: Arc<AtomicBool>,
}
impl RehearsalState {
    fn with<T>(&self, f: impl FnOnce(&mut Fixture) -> Result<T, Error>) -> Result<T, &'static str> {
        let mut owned = self.owned.lock().map_err(|_| "team proof refused")?;
        f(owned.as_mut().ok_or("team proof refused")?).map_err(|_| "team proof refused")
    }
    fn take(&self) -> io::Result<Fixture> {
        self.owned
            .lock()
            .map_err(|_| refused())?
            .take()
            .ok_or_else(refused)
    }
}
#[tauri::command]
async fn get_snapshot(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err("team proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.with(|session| session.snapshot()))
        .await
        .map_err(|_| "team proof refused")?
}
#[tauri::command]
async fn get_team_catalog_capabilities(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err("team proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.with(|session| session.invoke("get_team_catalog_capabilities", json!({})))
    })
    .await
    .map_err(|_| "team proof refused")?
}
#[tauri::command]
async fn read_team_catalog(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err("team proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move||state.with(|session|session.invoke("read_team_catalog",json!({"workspaceId":workspace_id,"workspaceEpoch":workspace_epoch,"expectedRevision":expected_revision})))).await.map_err(|_|"team proof refused")?
}
#[tauri::command]
async fn edit_team_catalog(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
    scope: Value,
    edit: Value,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err("team proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.with(|session| {
            session.invoke("edit_team_catalog", json!({ "scope":scope,"edit":edit }))
        })
    })
    .await
    .map_err(|_| "team proof refused")?
}
#[tauri::command]
fn team_catalog_smoke_diagnostic(
    window: WebviewWindow,
    code: u8,
    failed: bool,
) -> Result<(), &'static str> {
    if !allowed_main(&window) || !(100..=111).contains(&code) {
        return Err("team proof refused");
    }
    if failed {
        fail(code)
    } else {
        stage(code)
    }
    Ok(())
}
#[tauri::command]
async fn team_catalog_smoke_finish(
    window: WebviewWindow,
    state: State<'_, RehearsalState>,
) -> Result<(), &'static str> {
    if !allowed_main(&window) || !window.is_visible().unwrap_or(false) {
        return Err("team proof refused");
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.with(|session| session.verify())?;
        state
            .received
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| "team proof refused")?;
        Ok::<(), &'static str>(())
    })
    .await
    .map_err(|_| "team proof refused")??;
    stage(8);
    #[cfg(windows)]
    window
        .destroy()
        .map_err(|_| "team proof window destruction refused")?;
    #[cfg(not(windows))]
    window.app_handle().exit(0);
    Ok(())
}
pub(crate) fn rehearse(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let context = tauri::generate_context!();
    if context.config().identifier != ID || context.config().bundle.active {
        return Err(refused().into());
    }
    let private_app = root.join("application");
    let webview = root.join("webview");
    private_directory(&webview)?;
    let state = RehearsalState {
        owned: Arc::new(Mutex::new(Some(
            Fixture::open(&private_app).map_err(|_| refused())?,
        ))),
        received: Arc::new(AtomicBool::new(false)),
    };
    let custody = state.clone();
    let receipt = state.received.clone();
    stage(1);
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let watch = Arc::new(Mutex::new(None));
    let setup_watch = watch.clone();
    let app = tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_team_catalog_capabilities,
            read_team_catalog,
            edit_team_catalog,
            team_catalog_smoke_diagnostic,
            team_catalog_smoke_finish
        ])
        .setup(move |app| {
            let builder =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("Pixh Team Catalog Smoke")
                    .inner_size(1200.0, 800.0)
                    .use_https_scheme(false)
                    .on_navigation(local_asset_url)
                    .incognito(true)
                    .devtools(false)
                    .initialization_script(OBSERVER);
            #[cfg(not(target_os = "macos"))]
            let builder = builder.data_directory(webview);
            #[cfg(target_os = "macos")]
            let _ = webview;
            builder.build()?;
            stage(2);
            let handle = app.handle().clone();
            let task = thread::Builder::new()
                .name("pixh-team-catalog-watch".into())
                .spawn(move || {
                    if stop_rx.recv_timeout(Duration::from_secs(60)).is_err() {
                        fail(25);
                        handle.exit(2)
                    }
                })?;
            *setup_watch.lock().map_err(|_| refused())? = Some(task);
            Ok(())
        })
        .build(context)?;
    let observed_exit = Arc::new(AtomicBool::new(false));
    let exit = observed_exit.clone();
    #[cfg(windows)]
    let observed_destroy = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let destroy = observed_destroy.clone();
    let status=app.run_return(move|_,event|{
        #[cfg(windows)]
        if matches!(&event,tauri::RunEvent::WindowEvent{label,event:tauri::WindowEvent::Destroyed,..} if label=="main"){destroy.store(true,Ordering::SeqCst)}
        if matches!(event,tauri::RunEvent::Exit){exit.store(true,Ordering::SeqCst)}
    });
    let _ = stop_tx.send(());
    if let Some(task) = watch.lock().map_err(|_| refused())?.take() {
        task.join().map_err(|_| refused())?
    }
    let verified =
        status == 0 && receipt.load(Ordering::SeqCst) && observed_exit.load(Ordering::SeqCst);
    #[cfg(windows)]
    let verified = verified && observed_destroy.load(Ordering::SeqCst);
    // Revoke even retained Tauri managed state before releasing sole actor.
    let session = custody.take()?;
    session.shutdown().map_err(|_| refused())?;
    stage(9);
    if !verified {
        return Err(refused().into());
    }
    verify_reopen(&private_app).map_err(|_| refused())?;
    stage(10);
    Ok(())
}
