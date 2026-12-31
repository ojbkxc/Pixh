//! Feature-only startup and UI/IPC rehearsal. No normal product profile or
//! durable model/runtime action is admitted in this executable.
use super::{BRIDGE, NativeHost, local_asset_url};
use pixh_store::HostSnapshot;
use std::{
    fs::{self, DirBuilder, Metadata},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use tauri::{Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const ID: &str = "com.ojbkxc.pixh.native-smoke";
const OBSERVER: &str = include_str!("smoke.js");

#[derive(Default)]
pub(crate) struct SmokeState {
    snapshots: AtomicUsize,
    received: Arc<AtomicBool>,
}

impl SmokeState {
    pub(crate) fn observe_snapshot(&self) {
        self.snapshots.fetch_add(1, Ordering::Relaxed);
    }
}

fn exact_closed(s: &HostSnapshot) -> bool {
    s.schema == 1
        && s.revision == 6
        && s.selected_workspace_id.as_deref() == Some("2")
        && s.workspaces.len() == 2
        && s.workspaces[0].id == "1"
        && s.workspaces[0].workspace_epoch == "1"
        && s.workspaces[0].title == "本地工作区"
        && s.workspaces[1].id == "2"
        && s.workspaces[1].workspace_epoch == "2"
        && s.workspaces[1].title == "CI smoke workspace"
        && s.runs.len() == 1
        && s.runs[0].id == "1"
        && s.runs[0].workspace_id == "2"
        && s.runs[0].workspace_epoch == "2"
        && s.runs[0].phase == "closed"
        && s.runs[0].cancel_requested
        && s.runs[0].result_state == "none"
        && !s.capabilities.runtime
        && s.capabilities.teams
}

#[tauri::command]
fn report_native_smoke(
    window: WebviewWindow,
    state: State<'_, SmokeState>,
    host: State<'_, NativeHost>,
) -> Result<(), &'static str> {
    if window.label() != "main"
        || !window.url().is_ok_and(|url| local_asset_url(&url))
        || !window.is_visible().unwrap_or(false)
        || state.snapshots.load(Ordering::Relaxed) < 10
        || !host
            .snapshot()
            .is_ok_and(|snapshot| exact_closed(&snapshot))
        || state
            .received
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
    {
        return Err("native smoke receipt refused");
    }
    window.app_handle().exit(0);
    Ok(())
}

// Exclusive temporary directory, never adopt an existing path. Validate
// same directory on cleanup; protects against accidental substitution,
// not a claim of hostile same-user filesystem containment.
struct Scratch {
    root: PathBuf,
    identity: Metadata,
}
fn ordinary(meta: &Metadata) -> bool {
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}
fn private_directory(path: &Path) -> io::Result<()> {
    let builder = DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path)
}
impl Scratch {
    fn new() -> io::Result<Self> {
        let parent = std::env::temp_dir().canonicalize()?;
        for n in 0..100 {
            let root = parent.join(format!("pixh-native-smoke-{}-{n}", std::process::id()));
            match private_directory(&root) {
                Ok(()) => {
                    let identity = fs::symlink_metadata(&root)?;
                    if ordinary(&identity) {
                        return Ok(Self { root, identity });
                    }
                    return Err(io::Error::other("private smoke root refused"));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("private smoke root unavailable"))
    }
    fn finish(self) -> io::Result<()> {
        let current = fs::symlink_metadata(&self.root)?;
        if !ordinary(&current) || self.root.canonicalize()? != self.root {
            return Err(io::Error::other("private smoke root changed"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (current.dev(), current.ino()) != (self.identity.dev(), self.identity.ino()) {
                return Err(io::Error::other("private smoke root changed"));
            }
        }
        #[cfg(not(unix))]
        let _ = self.identity;
        fs::remove_dir_all(&self.root)?;
        if self.root.exists() {
            return Err(io::Error::other("private smoke cleanup incomplete"));
        }
        Ok(())
    }
}

fn rehearse() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != "--pixh-native-smoke" {
        return Err(io::Error::other("private smoke command required").into());
    }
    let context = tauri::generate_context!();
    if context.config().identifier != ID || context.config().bundle.active {
        return Err(io::Error::other("private smoke configuration refused").into());
    }
    let scratch = Scratch::new()?;
    let root = scratch.root.clone();
    let private_app = root.join("application");
    let webview = root.join("webview");
    private_directory(&webview)?;
    let host = NativeHost::open(&private_app)?;
    let owned_host = host.clone();
    let state = SmokeState::default();
    let receipt = Arc::clone(&state.received);
    let watch = Arc::new(Mutex::new(None));
    let watch_setup = Arc::clone(&watch);
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let app = tauri::Builder::default()
        .manage(host)
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            super::get_snapshot,
            super::queue_run,
            super::request_cancel,
            super::create_workspace,
            super::select_workspace,
            report_native_smoke
        ])
        .setup(move |app| {
            // This never uses the production OS app-local-data resolver.
            // All supported desktop backends use incognito, with an explicit
            // private data directory where supported (Linux/Windows).
            let builder =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("PIXH Native Smoke")
                    .inner_size(1200.0, 800.0)
                    .use_https_scheme(false)
                    .on_navigation(local_asset_url)
                    .incognito(true)
                    .devtools(false)
                    .initialization_script(BRIDGE)
                    .initialization_script(OBSERVER);
            #[cfg(not(target_os = "macos"))]
            let builder = builder.data_directory(webview);
            #[cfg(target_os = "macos")]
            let _ = webview;
            builder.build()?;
            let handle = app.handle().clone();
            let thread = std::thread::Builder::new()
                .name("pixh-smoke-watch".to_owned())
                .spawn(move || {
                    if stop_rx.recv_timeout(Duration::from_secs(40)).is_err() {
                        handle.exit(2);
                    }
                })?;
            *watch_setup
                .lock()
                .map_err(|_| io::Error::other("native smoke watchdog unavailable"))? = Some(thread);
            Ok(())
        })
        .build(context)?;
    let observed_exit = Arc::new(AtomicBool::new(false));
    let exit_flag = Arc::clone(&observed_exit);
    let status = app.run_return(move |_, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            exit_flag.store(true, Ordering::SeqCst);
        }
    });
    let _ = stop_tx.send(());
    if let Some(thread) = watch
        .lock()
        .map_err(|_| io::Error::other("native smoke watchdog unavailable"))?
        .take()
    {
        thread
            .join()
            .map_err(|_| io::Error::other("native smoke watchdog failed"))?;
    }
    let verified =
        status == 0 && receipt.load(Ordering::SeqCst) && observed_exit.load(Ordering::SeqCst);
    // Verify the same closed durable row after stopping the sole live
    // catalog actor and opening the same private DB with a fresh lock.
    let released = owned_host.shutdown_smoke().is_ok();
    let readback = if released {
        match NativeHost::open(&private_app) {
            Ok(reopened) => {
                let exact = reopened
                    .snapshot()
                    .is_ok_and(|snapshot| exact_closed(&snapshot));
                let shutdown = reopened.shutdown_smoke().is_ok();
                exact && shutdown
            }
            Err(_) => false,
        }
    } else {
        false
    };
    // Never delete the journal directory while the actor might still hold it.
    if !verified || !released || !readback {
        return Err(io::Error::other("native smoke proof incomplete").into());
    }
    scratch.finish()?;
    println!("PIXH_NATIVE_SMOKE_VERIFIED_V1");
    Ok(())
}
pub(crate) fn run() {
    if rehearse().is_err() {
        eprintln!("PIXH_NATIVE_SMOKE_FAILED");
        std::process::exit(2);
    }
}
