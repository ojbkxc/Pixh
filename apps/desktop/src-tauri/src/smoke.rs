//! Feature-only startup and UI/IPC rehearsal. No normal product profile or
//! durable model/runtime action is admitted in this executable.
use super::{BRIDGE, NativeHost, local_asset_url};
#[cfg(not(feature = "native-transcript-smoke"))]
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

#[cfg(not(feature = "native-transcript-smoke"))]
const ID: &str = "com.ojbkxc.pixh.native-smoke";
#[cfg(feature = "native-transcript-smoke")]
const ID: &str = "com.ojbkxc.pixh.transcript-smoke";
#[cfg(not(feature = "native-transcript-smoke"))]
const OBSERVER: &str = include_str!("smoke.js");
#[cfg(feature = "native-transcript-smoke")]
const OBSERVER: &str = include_str!("transcript-smoke.js");
#[cfg(not(feature = "native-transcript-smoke"))]
const ARG: &str = "--pixh-native-smoke";
#[cfg(feature = "native-transcript-smoke")]
const ARG: &str = "--pixh-native-transcript-smoke";
#[cfg(not(feature = "native-transcript-smoke"))]
const MARKER: &str = "PIXH_NATIVE_SMOKE_VERIFIED_V1";
#[cfg(feature = "native-transcript-smoke")]
const MARKER: &str = "PIXH_NATIVE_TRANSCRIPT_SMOKE_VERIFIED_V1";

#[derive(Default)]
pub(crate) struct SmokeState {
    snapshots: AtomicUsize,
    received: Arc<AtomicBool>,
}

impl SmokeState {
    pub(crate) fn observe_snapshot(&self) {
        let count = self.snapshots.fetch_add(1, Ordering::Relaxed) + 1;
        if count == 1 {
            stage(8);
        }
        if count == 10 {
            stage(9);
        }
    }
}

// Fixed diagnostic codes only; no paths, content, native errors or URLs.
fn stage(code: u8) {
    eprintln!("PIXH_SMOKE_STAGE_{code}");
}
fn failure(code: u8) {
    eprintln!("PIXH_SMOKE_FAILURE_{code}");
}

// No raw URL or variable strings are printed. The following codes are
// fixed classes emitted only on rejected navigation/load, so CI can
// distinguish policy mismatch from a missing WebView callback.
fn classify_url(url: &tauri::Url) {
    stage(match url.scheme() {
        "tauri" => 42,
        "http" => 43,
        "https" => 44,
        _ => 45,
    });
    stage(match url.host_str() {
        Some("localhost") => 46,
        Some("tauri.localhost") => 47,
        _ => 48,
    });
    stage(match url.path() {
        "" => 49,
        "/" => 50,
        "/index.html" => 51,
        _ => 52,
    });
    if url.port().is_some() {
        stage(53);
    }
    if !url.username().is_empty() || url.password().is_some() {
        stage(54);
    }
    if url.query().is_some() {
        stage(55);
    }
}

// Stages 1–19 are native lifecycle; 40–57 navigation classes;
// 100–119 workspace observer;
// 120–139 transcript observer. Observer failure codes mirror the last
// reached observer stage. Diagnostic calls cannot settle the receipt.
#[cfg(not(feature = "native-transcript-smoke"))]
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

#[cfg(not(feature = "native-transcript-smoke"))]
fn verify_final(host: &NativeHost) -> bool {
    host.snapshot()
        .is_ok_and(|snapshot| exact_closed(&snapshot))
}

#[cfg(feature = "native-transcript-smoke")]
fn verify_final(host: &NativeHost) -> bool {
    const TEXT: &str = "  PIXH 原生记录 😀  ";
    let Ok(snapshot) = host.snapshot() else {
        return false;
    };
    if !(snapshot.schema == 1
        && snapshot.revision == 7
        && snapshot.selected_workspace_id.as_deref() == Some("1")
        && snapshot.workspaces.len() == 2
        && snapshot.workspaces[0].id == "1"
        && snapshot.workspaces[0].workspace_epoch == "1"
        && snapshot.workspaces[0].title == "本地工作区"
        && snapshot.workspaces[1].id == "2"
        && snapshot.workspaces[1].workspace_epoch == "2"
        && snapshot.workspaces[1].title == "CI transcript scope"
        && snapshot.runs.is_empty()
        && snapshot.capabilities.teams
        && !snapshot.capabilities.runtime)
    {
        return false;
    }
    let Ok(first) = host.read_transcript("1", "1", 7, 0, 1) else {
        return false;
    };
    let Ok(second) = host.read_transcript("1", "1", 7, 3, 1) else {
        return false;
    };
    let matches_row =
        |page: &pixh_store::TranscriptPage, id: &str, revision: u64, next: Option<u64>| {
            page.workspace_id == "1"
                && page.workspace_epoch == "1"
                && page.revision == 7
                && page.entries.len() == 1
                && page.entries[0].id == id
                && page.entries[0].revision == revision
                && page.entries[0].text == TEXT
                && page.entries[0].role == "user"
                && page.entries[0].reply_to.is_none()
                && page.next_after_revision == next
        };
    matches_row(&first, "3", 3, Some(3))
        && matches_row(&second, "4", 4, None)
        && host.read_transcript("2", "2", 7, 0, 1).is_err()
}

#[tauri::command]
fn report_native_smoke(
    window: WebviewWindow,
    state: State<'_, SmokeState>,
    host: State<'_, NativeHost>,
    observer_stage: Option<u8>,
    observer_failure: Option<u8>,
) -> Result<(), &'static str> {
    if window.label() != "main" || !window.url().is_ok_and(|url| local_asset_url(&url)) {
        failure(20);
        return Err("native smoke receipt refused");
    }
    if observer_stage.is_some() || observer_failure.is_some() {
        #[cfg(not(feature = "native-transcript-smoke"))]
        let allowed = 100..=111;
        #[cfg(feature = "native-transcript-smoke")]
        let allowed = 120..=132;
        return match (observer_stage, observer_failure) {
            (Some(code), None) if allowed.contains(&code) => {
                stage(code);
                Ok(())
            }
            (None, Some(code)) if allowed.contains(&code) => {
                failure(code);
                Ok(())
            }
            _ => Err("native smoke diagnostic refused"),
        };
    }
    stage(10);
    if !window.is_visible().unwrap_or(false) {
        failure(21);
        return Err("native smoke receipt refused");
    }
    if state.snapshots.load(Ordering::Relaxed) < 10 {
        failure(22);
        return Err("native smoke receipt refused");
    }
    if !verify_final(&host) {
        failure(23);
        return Err("native smoke receipt refused");
    }
    if state
        .received
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        failure(24);
        return Err("native smoke receipt refused");
    }
    stage(11);
    // The Windows Wry controller is actually closed when the window is
    // destroyed. RequestExit alone can stop the event loop before that
    // path; Tauri's exit cleanup merely hides Windows. The private
    // WebView data directory must not be removed until real destruction.
    #[cfg(windows)]
    {
        window.destroy().map_err(|_| {
            failure(70);
            "native smoke window destruction unavailable"
        })?;
        stage(70);
    }
    #[cfg(not(windows))]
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
    fn verify_identity(&self) -> io::Result<()> {
        let current = fs::symlink_metadata(&self.root).map_err(|e| {
            failure(72);
            e
        })?;
        if !ordinary(&current) {
            failure(73);
            return Err(io::Error::other("private smoke root changed"));
        }
        let canonical = self.root.canonicalize().map_err(|e| {
            failure(74);
            e
        })?;
        if canonical != self.root {
            failure(75);
            return Err(io::Error::other("private smoke root changed"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (current.dev(), current.ino()) != (self.identity.dev(), self.identity.ino()) {
                failure(76);
                return Err(io::Error::other("private smoke root changed"));
            }
        }
        #[cfg(windows)]
        {
            // Creation time detects accidental replacement using stable
            // Windows metadata, without claiming hostile-user containment.
            use std::os::windows::fs::MetadataExt;
            if current.creation_time() != self.identity.creation_time() {
                failure(76);
                return Err(io::Error::other("private smoke root changed"));
            }
        }
        #[cfg(not(any(unix, windows)))]
        let _ = &self.identity;
        Ok(())
    }

    fn finish(self) -> io::Result<()> {
        self.verify_identity()?;
        // Preserve the colleague's bounded, Windows-only post-exit retry:
        // the WebView2 process may release its private file handles shortly
        // after destruction. Revalidate the exact owned root (including
        // creation time) on every retry. Never treat removal errors as proof.
        #[cfg(windows)]
        {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                match fs::remove_dir_all(&self.root) {
                    Ok(()) => break,
                    Err(err)
                        if matches!(err.raw_os_error(), Some(5 | 32 | 33 | 145))
                            && std::time::Instant::now() < deadline =>
                    {
                        stage(83); // still waiting for a known transient cleanup error
                        let remaining =
                            deadline.saturating_duration_since(std::time::Instant::now());
                        std::thread::sleep(Duration::from_millis(250).min(remaining));
                        self.verify_identity()?;
                    }
                    Err(err) => {
                        failure(77);
                        match err.raw_os_error() {
                            Some(32 | 33) => failure(78), // sharing/lock violation
                            Some(5) => failure(79),       // access denied
                            Some(145) => failure(82),     // directory not empty
                            _ => {}
                        }
                        return Err(err);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        fs::remove_dir_all(&self.root).map_err(|e| {
            failure(77);
            e
        })?;
        match fs::symlink_metadata(&self.root) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(_) => {
                failure(80);
                Err(io::Error::other("private smoke cleanup incomplete"))
            }
            Err(e) => {
                failure(81);
                Err(e)
            }
        }
    }
}

fn rehearse() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != ARG {
        return Err(io::Error::other("private smoke command required").into());
    }
    stage(1);
    let context = tauri::generate_context!();
    if context.config().identifier != ID || context.config().bundle.active {
        return Err(io::Error::other("private smoke configuration refused").into());
    }
    stage(2);
    let scratch = Scratch::new()?;
    let root = scratch.root.clone();
    let private_app = root.join("application");
    let webview = root.join("webview");
    private_directory(&webview)?;
    let host = NativeHost::open(&private_app)?;
    stage(3);
    let owned_host = host.clone();
    let state = SmokeState::default();
    let receipt = Arc::clone(&state.received);
    let watch = Arc::new(Mutex::new(None));
    let watch_setup = Arc::clone(&watch);
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let builder = tauri::Builder::default().manage(host).manage(state);
    #[cfg(not(feature = "native-transcript-smoke"))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        super::get_snapshot,
        super::queue_run,
        super::request_cancel,
        super::create_workspace,
        super::select_workspace,
        report_native_smoke
    ]);
    #[cfg(feature = "native-transcript-smoke")]
    let builder = builder.invoke_handler(tauri::generate_handler![
        super::get_snapshot,
        super::queue_run,
        super::request_cancel,
        super::create_workspace,
        super::select_workspace,
        super::read_transcript,
        super::append_user_message,
        report_native_smoke
    ]);
    let app = builder
        .setup(move |app| {
            stage(4);
            // This never uses the production OS app-local-data resolver.
            // All supported desktop backends use incognito, with an explicit
            // private data directory where supported (Linux/Windows).
            let builder =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("PIXH Native Smoke")
                    .inner_size(1200.0, 800.0)
                    .use_https_scheme(false)
                    .on_navigation(|url| {
                        let allowed = local_asset_url(url);
                        if allowed {
                            stage(40);
                        } else {
                            stage(41);
                            classify_url(url);
                        }
                        allowed
                    })
                    .on_page_load(|_, event| {
                        let allowed = local_asset_url(event.url());
                        match event.event() {
                            tauri::webview::PageLoadEvent::Started => {
                                stage(56);
                                if allowed {
                                    stage(6);
                                }
                            }
                            tauri::webview::PageLoadEvent::Finished => {
                                stage(57);
                                if allowed {
                                    stage(7);
                                }
                            }
                        }
                        if !allowed {
                            classify_url(event.url());
                        }
                    })
                    .incognito(true)
                    .devtools(false)
                    .initialization_script(BRIDGE)
                    .initialization_script(OBSERVER);
            #[cfg(not(target_os = "macos"))]
            let builder = builder.data_directory(webview);
            #[cfg(target_os = "macos")]
            let _ = webview;
            builder.build()?;
            stage(5);
            let handle = app.handle().clone();
            let thread = std::thread::Builder::new()
                .name("pixh-smoke-watch".to_owned())
                .spawn(move || {
                    if stop_rx.recv_timeout(Duration::from_secs(40)).is_err() {
                        failure(25);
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
    #[cfg(windows)]
    let observed_destroy = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let destroy_flag = Arc::clone(&observed_destroy);
    let status = app.run_return(move |_, event| {
        #[cfg(windows)]
        if matches!(
            &event,
            tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. }
                if label == "main"
        ) {
            destroy_flag.store(true, Ordering::SeqCst);
            stage(71);
        }
        if matches!(event, tauri::RunEvent::Exit) {
            exit_flag.store(true, Ordering::SeqCst);
        }
    });
    stage(12);
    if status != 0 {
        failure(26);
    }
    if !observed_exit.load(Ordering::SeqCst) {
        failure(27);
    }
    if !receipt.load(Ordering::SeqCst) {
        failure(28);
    }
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
    stage(13);
    let verified =
        status == 0 && receipt.load(Ordering::SeqCst) && observed_exit.load(Ordering::SeqCst);
    #[cfg(windows)]
    let verified = {
        let destroyed = observed_destroy.load(Ordering::SeqCst);
        if !destroyed {
            failure(71);
        }
        verified && destroyed
    };
    // Verify the same closed durable row after stopping the sole live
    // catalog actor and opening the same private DB with a fresh lock.
    let released = owned_host.shutdown_smoke().is_ok();
    if released {
        stage(14);
    } else {
        failure(29);
    }
    let readback = if released {
        match NativeHost::open(&private_app) {
            Ok(reopened) => {
                stage(15);
                let exact = verify_final(&reopened);
                let shutdown = reopened.shutdown_smoke().is_ok();
                if exact {
                    stage(16);
                } else {
                    failure(30);
                }
                if shutdown {
                    stage(17);
                } else {
                    failure(31);
                }
                exact && shutdown
            }
            Err(_) => {
                failure(32);
                false
            }
        }
    } else {
        false
    };
    // Never delete the journal directory while the actor might still hold it.
    if !verified || !released || !readback {
        return Err(io::Error::other("native smoke proof incomplete").into());
    }
    scratch.finish()?;
    stage(18);
    println!("{MARKER}");
    Ok(())
}
pub(crate) fn run() {
    if rehearse().is_err() {
        failure(33);
        std::process::exit(2);
    }
}
