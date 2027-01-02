//! Native project IPC for explicit platform product candidates, not ordinary
//! startup or release. One actual volatile owner beside the existing catalog
//! lease; no second journal, renderer root path, automatic prompt or upload.
#[cfg(target_os = "linux")]
use crate::native_consent::ConsentText;
use crate::{
    host::NativeHost,
    native_consent::{self, NativeDecision},
    native_origin::allowed_main,
    project_host::{GrantRequest, HostError, PathRequest, ProjectHost, ScopeRequest},
};
use pixh_project::CurrentWorkspace;
#[cfg(target_os = "linux")]
use pixh_project::ProtectedRootPolicy;
#[cfg(target_os = "windows")]
use pixh_project::{WindowsPendingGrant, WindowsProjectsArea};
use serde::Serialize;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tauri::{
    State, WebviewWindow,
    ipc::{InvokeBody, Request},
};

const UNAVAILABLE: &str = "native project unavailable";
const REFUSED: &str = "native project request refused";

struct Session {
    project: ProjectHost,
    #[cfg(target_os = "linux")]
    policy: Arc<ProtectedRootPolicy>,
    #[cfg(target_os = "windows")]
    area: std::sync::Mutex<Option<WindowsProjectsArea>>,
}
#[derive(Clone)]
pub(crate) struct NativeProject(Option<Arc<Session>>);

#[cfg(feature = "native-project-worker-product")]
pub(crate) struct NativeProjectDriveResult {
    pub(crate) drained: bool,
    pub(crate) outcome: Result<pixh_runtime::project_evidence::NativeProjectOutcome, &'static str>,
}

impl NativeProject {
    pub(crate) fn open(app_root: &Path) -> Self {
        #[cfg(target_os = "linux")]
        let session = (|| {
            let policy = Arc::new(ProtectedRootPolicy::current_user(app_root).ok()?);
            let project = ProjectHost::new(ProtectedRootPolicy::session_seed().ok()?).ok()?;
            Some(Arc::new(Session { project, policy }))
        })();
        #[cfg(target_os = "windows")]
        let session = (|| {
            let area = WindowsProjectsArea::open_existing_app_local(app_root).ok()?;
            let project = ProjectHost::new(WindowsProjectsArea::session_seed().ok()?).ok()?;
            Some(Arc::new(Session {
                project,
                area: std::sync::Mutex::new(Some(area)),
            }))
        })();
        Self(session)
    }

    #[cfg(feature = "native-project-local-product")]
    pub(crate) fn owns_project(&self, candidate: &ProjectHost) -> bool {
        self.0
            .as_ref()
            .is_some_and(|owner| owner.project.is_open() && std::ptr::eq(&owner.project, candidate))
    }

    pub(crate) fn ready(&self) -> bool {
        self.0.as_ref().is_some_and(|session| {
            if !session.project.is_open() {
                return false;
            }
            #[cfg(target_os = "linux")]
            {
                session.policy.available()
            }
            #[cfg(target_os = "windows")]
            {
                session
                    .area
                    .try_lock()
                    .ok()
                    .is_some_and(|slot| slot.as_ref().is_some_and(WindowsProjectsArea::available))
            }
        })
    }

    fn owner(&self) -> Result<Arc<Session>, &'static str> {
        self.0
            .as_ref()
            .filter(|session| session.project.is_open())
            .cloned()
            .ok_or(UNAVAILABLE)
    }

    #[cfg(feature = "native-project-worker-product")]
    pub(crate) fn start_product_operation(
        &self,
        actor: &pixh_store::CatalogActor,
        window: &WebviewWindow,
        worker: &pixh_runtime::worker::NativeRuntimeHandle,
        scope: pixh_store::team_domain::Scope,
        task: pixh_store::team_domain::TaskId,
        expected: u64,
    ) -> Result<pixh_runtime::project_evidence::NativeProjectOperation, &'static str> {
        let owner = self.owner()?;
        crate::project_host::worker_product::start(
            &owner.project,
            actor,
            window,
            worker,
            scope,
            task,
            expected,
        )
        .map_err(public_error)
    }

    #[cfg(feature = "native-project-worker-product")]
    pub(crate) fn drive_product_operation(
        &self,
        actor: &pixh_store::CatalogActor,
        window: &WebviewWindow,
        scope: pixh_store::team_domain::Scope,
        task: pixh_store::team_domain::TaskId,
        expected: u64,
        operation: pixh_runtime::project_evidence::NativeProjectOperation,
    ) -> Result<NativeProjectDriveResult, &'static str> {
        let owner = self.owner()?;
        let result = crate::project_host::worker_product::drive(
            &owner.project,
            actor,
            window,
            scope,
            task,
            expected,
            operation,
        );
        Ok(NativeProjectDriveResult {
            drained: result.drained,
            outcome: result.outcome.map_err(public_error),
        })
    }

    #[cfg(feature = "native-project-worker-product")]
    pub(crate) fn has_product_grant(
        &self,
        actor: &pixh_store::CatalogActor,
        window: &WebviewWindow,
        scope: pixh_store::team_domain::Scope,
        expected: u64,
    ) -> bool {
        self.owner().is_ok_and(|owner| {
            crate::project_host::worker_product::has_grant(
                &owner.project,
                actor,
                window,
                scope,
                expected,
            )
        })
    }

    pub(crate) fn shutdown(&self) -> Result<(), &'static str> {
        if let Some(owner) = &self.0 {
            owner.project.shutdown().map_err(public_error)?;
            #[cfg(target_os = "windows")]
            drop(owner.area.lock().map_err(|_| UNAVAILABLE)?.take());
        }
        Ok(())
    }
}

fn public_error(error: HostError) -> &'static str {
    match error {
        HostError::Refused => REFUSED,
        HostError::ScopeChanged => "native project workspace changed; refresh",
        HostError::Busy => "native project busy",
        HostError::UnsupportedPlatform => "native project unavailable on this platform",
        HostError::UnsafePath => "native project path refused",
        HostError::Changed => "native project folder or file changed; refresh",
        HostError::TooLarge => "native project file too large",
        HostError::TooManyEntries => "native project directory too large",
        HostError::NonText => "native project file is not supported text",
        HostError::Unavailable => UNAVAILABLE,
    }
}

fn payload<'a>(request: &'a Request<'_>) -> Result<&'a Value, &'static str> {
    match request.body() {
        InvokeBody::Json(value) => Ok(value),
        _ => Err(REFUSED),
    }
}

fn snapshot(host: &NativeHost) -> Result<pixh_store::HostSnapshot, HostError> {
    host.snapshot().map_err(|_| HostError::Unavailable)
}

fn ensure_parent(window: &WebviewWindow) -> Result<(), &'static str> {
    if allowed_main(window) {
        Ok(())
    } else {
        Err(REFUSED)
    }
}

fn wait<T>(
    project: &ProjectHost,
    window: &WebviewWindow,
    rx: mpsc::Receiver<T>,
) -> Result<T, HostError> {
    // Only native spawn_blocking. Closing owner, stale origin, lost or late
    // callback refuses; native dialogue itself retains exclusive gate until
    // response/destroy, so no prompts can accumulate after timeout.
    let deadline = Instant::now() + Duration::from_secs(80);
    loop {
        if !project.is_open() || !allowed_main(window) || Instant::now() >= deadline {
            return Err(HostError::Unavailable);
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(value) if project.is_open() && allowed_main(window) && Instant::now() < deadline => {
                return Ok(value);
            }
            Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(HostError::Unavailable);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(target_os = "linux")]
fn select_folder(
    project: &ProjectHost,
    window: &WebviewWindow,
) -> Result<Option<PathBuf>, HostError> {
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::request_project_folder(
        window,
        allowed_main,
        Box::new(move |result| {
            let _ = tx.send(result);
        }),
    );
    wait(project, window, rx)?.map_err(|_| HostError::Unavailable)
}
#[cfg(target_os = "linux")]
fn approve_folder(
    project: &ProjectHost,
    window: &WebviewWindow,
    path: &Path,
    scope: CurrentWorkspace,
) -> Result<bool, HostError> {
    let text = ConsentText::project_read_only(path, scope).ok_or(HostError::Refused)?;
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::request_dialog(
        window,
        text,
        allowed_main,
        Box::new(move |decision| {
            let _ = tx.send(decision);
        }),
    );
    match wait(project, window, rx)? {
        NativeDecision::Approved => Ok(true),
        NativeDecision::Denied => Ok(false),
        NativeDecision::Unavailable => Err(HostError::Unavailable),
    }
}
#[cfg(target_os = "windows")]
fn select_owned_folder(
    project: &ProjectHost,
    window: &WebviewWindow,
    path: &Path,
) -> Result<Option<PathBuf>, HostError> {
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::windows_project::request_folder(
        window,
        path.to_path_buf(),
        allowed_main,
        Box::new(move |result| {
            let _ = tx.send(result);
        }),
    );
    wait(project, window, rx)?.map_err(HostError::from)
}

#[cfg(target_os = "windows")]
fn approve_owned_folder(
    project: &ProjectHost,
    window: &WebviewWindow,
    pending: &WindowsPendingGrant,
    scope: CurrentWorkspace,
) -> Result<bool, HostError> {
    pending.revalidate_for_native_consent(scope)?;
    let text = native_consent::windows_project::consent_text(pending.display_path(), scope)
        .ok_or(HostError::Refused)?;
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::request_dialog(
        window,
        text,
        allowed_main,
        Box::new(move |decision| {
            let _ = tx.send(decision);
        }),
    );
    match wait(project, window, rx)? {
        NativeDecision::Approved => Ok(true),
        NativeDecision::Denied => Ok(false),
        NativeDecision::Unavailable => Err(HostError::Unavailable),
    }
}

fn response<T: Serialize>(window: &WebviewWindow, value: T) -> Result<Value, &'static str> {
    ensure_parent(window)?;
    serde_json::to_value(value).map_err(|_| UNAVAILABLE)
}

#[tauri::command]
pub(crate) async fn choose_project_root(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    project: State<'_, NativeProject>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    ensure_parent(&window)?;
    // Borrowed raw JSON body handles all fields including extra keys; never
    // deserialize only named arguments and silently accept renderer records.
    let request = ScopeRequest::decode(payload(&request)?).map_err(public_error)?;
    let owner = project.owner()?;
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        let result = owner
            .project
            .choose_protected(
                request,
                || snapshot(&host),
                owner.policy.clone(),
                || select_folder(&owner.project, &window),
                |path, current| approve_folder(&owner.project, &window, path, current),
            )
            .map_err(public_error)?;
        #[cfg(target_os = "windows")]
        let result = {
            let area = owner.area.try_lock().map_err(|_| "native project busy")?;
            let area = area.as_ref().ok_or(UNAVAILABLE)?;
            owner
                .project
                .choose_windows_owned(
                    request,
                    || snapshot(&host),
                    area,
                    |path| select_owned_folder(&owner.project, &window, path),
                    |pending, current| {
                        approve_owned_folder(&owner.project, &window, pending, current)
                    },
                )
                .map_err(public_error)?
        };
        response(&window, result)
    })
    .await
    .map_err(|_| "native project selection outcome unknown; refresh")?
}

macro_rules! project_command {
    ($command:ident, $kind:ty, $method:ident, $unknown:literal) => {
        #[tauri::command]
        pub(crate) async fn $command(
            window: WebviewWindow,
            host: State<'_, NativeHost>,
            project: State<'_, NativeProject>,
            request: Request<'_>,
        ) -> Result<Value, &'static str> {
            ensure_parent(&window)?;
            let request = <$kind>::decode(payload(&request)?).map_err(public_error)?;
            let owner = project.owner()?;
            let host = host.inner().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let result = owner
                    .project
                    .$method(request, || snapshot(&host))
                    .map_err(public_error)?;
                response(&window, result)
            })
            .await
            .map_err(|_| $unknown)?
        }
    };
}
project_command!(
    get_project_grant,
    ScopeRequest,
    current,
    "native project state unavailable"
);
project_command!(
    list_project_directory,
    PathRequest,
    list,
    "native project directory unavailable"
);
project_command!(
    read_project_text,
    PathRequest,
    read,
    "native project text unavailable"
);
project_command!(
    revoke_project_grant,
    GrantRequest,
    revoke,
    "native project revoke outcome unknown; refresh"
);

#[cfg(all(
    test,
    target_os = "windows",
    feature = "native-windows-project-product"
))]
mod windows_tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    #[test]
    fn existing_owned_area_is_not_implicitly_provisioned() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let scratch = loop {
            let candidate = temp.join(format!(
                "pixh-win-area-host-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("synthetic fixture unavailable: {error}"),
            }
        };
        let app = scratch.join("com.ojbkxc.pixh");
        fs::create_dir(&app).unwrap();
        let owner = NativeProject::open(&app);
        assert!(!owner.ready());
        assert!(owner.owner().is_err());
        assert!(!app.join("projects").exists());
        assert!(owner.shutdown().is_ok());
        drop(owner);
        fs::remove_dir_all(&scratch).unwrap();
    }
}
