//! Explicit Linux native plugin management. Trusted app-profile owner,
//! native file chooser and OS confirmation only. No default trust,
//! renderer path/approval, network, plugin execution or automatic retry.
use crate::{
    host::NativeHost,
    native_consent::{self, ConsentText, NativeDecision, PluginFileKind},
    native_origin::allowed_main,
};
use plugin_manager::{
    MAX_OFFER_BYTES, ManagerError, REVIEW_LIFETIME,
    native_management::{
        MAX_TRUST_DESCRIPTOR_BYTES, NativeManagementRequest, NativeManagementSession,
        NativeOfferRequest, NativeOwnerDecision, NativeTrustReview, decode_native_session_request,
    },
};
use serde::Serialize;
use serde_json::Value;
use std::{
    ffi::CString,
    fs::{self, File, Metadata, OpenOptions},
    io::Read,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tauri::{
    State, WebviewWindow,
    ipc::{InvokeBody, Request},
};

const UNAVAILABLE: &str = "native plugin management unavailable";
const REFUSED: &str = "native plugin request refused";
const SESSION_CLOSED: &str = "native plugin session not opened";
const ROOT_NAME: &str = "plugin-catalog-v1";
const PICKER_WAIT: Duration = Duration::from_secs(80);

struct Inner {
    profile_root: PathBuf,
    profile: File,
    session: Mutex<Option<NativeManagementSession>>,
    busy: AtomicBool,
    closing: AtomicBool,
}
#[derive(Clone)]
pub(crate) struct NativePlugins(Option<Arc<Inner>>);

impl NativePlugins {
    /// The exact root came from the already-held HostProfile in NativeHost,
    /// not app/renderer data. Retain an ordinary owned directory descriptor;
    /// no second catalog database or grant to another root.
    pub(crate) fn new(profile_root: &Path) -> Self {
        let owner = (|| {
            let profile = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(profile_root)
                .ok()?;
            let root = Arc::new(Inner {
                profile_root: profile_root.to_owned(),
                profile,
                session: Mutex::new(None),
                busy: AtomicBool::new(false),
                closing: AtomicBool::new(false),
            });
            root.verify_profile().ok()?;
            Some(root)
        })();
        Self(owner)
    }

    pub(crate) fn ready(&self) -> bool {
        self.0.as_ref().is_some_and(|owner| {
            owner.verify_profile().is_ok() && !owner.closing.load(Ordering::Acquire)
        })
    }

    fn owner(&self) -> Result<Arc<Inner>, &'static str> {
        self.0
            .as_ref()
            .filter(|owner| !owner.closing.load(Ordering::Acquire))
            .cloned()
            .ok_or(UNAVAILABLE)
    }

    pub(crate) fn begin_shutdown(&self) {
        if let Some(owner) = &self.0 {
            owner.closing.store(true, Ordering::Release);
        }
    }

    pub(crate) fn shutdown(&self) -> Result<(), &'static str> {
        if let Some(owner) = &self.0 {
            owner.closing.store(true, Ordering::Release);
            let mut session = owner.session.lock().map_err(|_| UNAVAILABLE)?;
            if let Some(mut active) = session.take() {
                active.revoke();
            }
        }
        Ok(())
    }
}

fn same_node(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}
fn ordinary_uid() -> Result<u32, &'static str> {
    // SAFETY: process real/effective UID queries take no parameters.
    let (real, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
    if real == effective && effective != 0 {
        Ok(effective)
    } else {
        Err(REFUSED)
    }
}
impl Inner {
    fn verify_profile(&self) -> Result<(), &'static str> {
        let held = self.profile.metadata().map_err(|_| UNAVAILABLE)?;
        let named = fs::symlink_metadata(&self.profile_root).map_err(|_| UNAVAILABLE)?;
        let uid = ordinary_uid()?;
        if !held.is_dir()
            || !named.is_dir()
            || held.uid() != uid
            || named.uid() != uid
            || held.mode() & 0o7777 != 0o700
            || named.mode() & 0o7777 != 0o700
            || !same_node(&held, &named)
        {
            return Err(REFUSED);
        }
        Ok(())
    }

    fn create_store_root(&self) -> Result<PathBuf, &'static str> {
        self.verify_profile()?;
        let name = CString::new(ROOT_NAME).map_err(|_| REFUSED)?;
        // SAFETY: fixed name relative to the retained actual profile fd;
        // never create any renderer-selected path or follow a leaf symlink.
        let rc = unsafe { libc::mkdirat(self.profile.as_raw_fd(), name.as_ptr(), 0o700) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
            return Err(UNAVAILABLE);
        }
        self.verify_profile()?;
        let path = self.profile_root.join(ROOT_NAME);
        let held = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
            .map_err(|_| REFUSED)?;
        let meta = held.metadata().map_err(|_| REFUSED)?;
        if !meta.is_dir() || meta.uid() != ordinary_uid()? || meta.mode() & 0o7777 != 0o700 {
            return Err(REFUSED);
        }
        Ok(path)
    }

    fn begin(&self, window: &WebviewWindow) -> Result<Busy<'_>, &'static str> {
        self.check(window)?;
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "native plugin management busy")?;
        Ok(Busy(self))
    }
    fn check(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        if self.closing.load(Ordering::Acquire) || !allowed_main(window) {
            return Err(REFUSED);
        }
        self.verify_profile()
    }

    fn with_session<T>(
        &self,
        window: &WebviewWindow,
        f: impl FnOnce(&mut NativeManagementSession) -> Result<T, ManagerError>,
    ) -> Result<T, &'static str> {
        self.check(window)?;
        let mut slot = self.session.lock().map_err(|_| UNAVAILABLE)?;
        self.check(window)?;
        let session = slot.as_mut().ok_or(SESSION_CLOSED)?;
        f(session).map_err(public_error)
    }
}
struct Busy<'a>(&'a Inner);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

fn public_error(e: ManagerError) -> &'static str {
    match e {
        ManagerError::InvalidRequest | ManagerError::Unauthorized => REFUSED,
        ManagerError::Conflict => "native plugin state changed; refresh",
        ManagerError::Expired => "native plugin review expired; refresh",
        ManagerError::Denied => "native plugin review denied",
        ManagerError::Busy => "native plugin management busy",
        ManagerError::Unverified => "native plugin package or trust unverified",
        ManagerError::CapacityExceeded => "native plugin capacity exceeded",
        ManagerError::RecoveryRequired => "native plugin recovery required; management refused",
        ManagerError::UnsupportedPlatform => {
            "native plugin management unsupported on this platform"
        }
        ManagerError::UnknownOutcome => "native plugin change outcome unknown; refresh",
        ManagerError::Unavailable => UNAVAILABLE,
    }
}
fn payload<'a>(request: &'a Request<'_>) -> Result<&'a Value, &'static str> {
    match request.body() {
        InvokeBody::Json(value) => Ok(value),
        _ => Err(REFUSED),
    }
}
fn empty(request: &Request<'_>) -> Result<(), &'static str> {
    if payload(request)?
        .as_object()
        .is_some_and(|value| value.is_empty())
    {
        Ok(())
    } else {
        Err(REFUSED)
    }
}
fn response<T: Serialize>(
    owner: &Inner,
    window: &WebviewWindow,
    value: T,
) -> Result<Value, &'static str> {
    owner.check(window)?;
    serde_json::to_value(value).map_err(|_| UNAVAILABLE)
}
fn wait<T>(
    owner: &Inner,
    window: &WebviewWindow,
    rx: mpsc::Receiver<T>,
    timeout: Duration,
) -> Result<T, &'static str> {
    let deadline = Instant::now() + timeout;
    loop {
        owner.check(window)?;
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(UNAVAILABLE);
        };
        match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
            Ok(value) => {
                owner.check(window)?;
                if Instant::now() >= deadline {
                    return Err(UNAVAILABLE);
                }
                return Ok(value);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(UNAVAILABLE),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}
fn select_file(
    owner: &Inner,
    window: &WebviewWindow,
    kind: PluginFileKind,
) -> Result<PathBuf, &'static str> {
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::request_plugin_file(
        window,
        kind,
        allowed_main,
        Box::new(move |result| {
            let _ = tx.send(result);
        }),
    );
    wait(owner, window, rx, PICKER_WAIT)?
        .map_err(|_| UNAVAILABLE)?
        .ok_or("native plugin file selection canceled")
}
fn approve(
    owner: &Inner,
    window: &WebviewWindow,
    text: ConsentText,
    timeout: Duration,
) -> NativeOwnerDecision {
    let (tx, rx) = mpsc::sync_channel(1);
    native_consent::request_dialog(
        window,
        text,
        allowed_main,
        Box::new(move |decision| {
            let _ = tx.send(decision);
        }),
    );
    match wait(owner, window, rx, timeout) {
        Ok(NativeDecision::Approved) => NativeOwnerDecision::Approve,
        Ok(NativeDecision::Denied) => NativeOwnerDecision::Deny,
        _ => NativeOwnerDecision::Unavailable,
    }
}
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    same_node(a, b)
        && a.is_file()
        && b.is_file()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
/// Only a native-selected local file is read, once, bounded. No renderer
/// filename, directory recursion or FIFO/symlink opening. Actual immutable
/// bytes retained for subsequent signature/trust review.
fn read_selected(path: &Path, limit: usize) -> Result<Vec<u8>, &'static str> {
    if !path.is_absolute() {
        return Err(REFUSED);
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| REFUSED)?;
    let before = file.metadata().map_err(|_| REFUSED)?;
    let named = fs::symlink_metadata(path).map_err(|_| REFUSED)?;
    if !same_file(&before, &named) || before.len() == 0 || before.len() > limit as u64 {
        return Err(REFUSED);
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| UNAVAILABLE)?;
    let after = file.metadata().map_err(|_| REFUSED)?;
    let named = fs::symlink_metadata(path).map_err(|_| REFUSED)?;
    if !same_file(&before, &after)
        || !same_file(&after, &named)
        || bytes.len() as u64 != before.len()
        || bytes.len() > limit
    {
        return Err(REFUSED);
    }
    Ok(bytes)
}

#[tauri::command]
pub(crate) async fn get_plugin_inventory(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err(REFUSED);
    }
    empty(&request)?;
    let owner = host.plugins.owner()?;
    tauri::async_runtime::spawn_blocking(move || {
        let value = owner.with_session(&window, |session| session.inventory())?;
        response(&owner, &window, value)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) async fn open_plugin_management(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err(REFUSED);
    }
    empty(&request)?;
    let owner = host.plugins.owner()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _busy = owner.begin(&window)?;
        if owner.session.lock().map_err(|_| UNAVAILABLE)?.is_some() {
            return Err("native plugin session already opened");
        }
        let selected = select_file(&owner, &window, PluginFileKind::TrustDescriptor)?;
        let bytes = read_selected(&selected, MAX_TRUST_DESCRIPTOR_BYTES)?;
        let review = NativeTrustReview::from_selected_descriptor(&bytes).map_err(public_error)?;
        let text = ConsentText::plugin_trust(&review).ok_or(REFUSED)?;
        let decision = approve(&owner, &window, text, PICKER_WAIT);
        if decision != NativeOwnerDecision::Approve {
            return Err("native plugin trust not approved");
        }
        owner.check(&window)?;
        let mut slot = owner.session.lock().map_err(|_| UNAVAILABLE)?;
        owner.check(&window)?;
        if slot.is_some() {
            return Err(REFUSED);
        }
        let root = owner.create_store_root()?;
        let session = NativeManagementSession::open_reviewed(&root, review, decision)
            .map_err(public_error)?;
        let value = session.inventory().map_err(public_error)?;
        *slot = Some(session);
        response(&owner, &window, value)
    })
    .await
    .map_err(|_| "native plugin session outcome unknown; refresh")?
}

#[tauri::command]
pub(crate) async fn import_plugin_offer(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err(REFUSED);
    }
    let request = NativeOfferRequest::decode(payload(&request)?).map_err(public_error)?;
    let owner = host.plugins.owner()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _busy = owner.begin(&window)?;
        owner.with_session(&window, |session| session.check_offer_request(&request))?;
        let selected = select_file(&owner, &window, PluginFileKind::SignedOffer)?;
        let bytes = read_selected(&selected, MAX_OFFER_BYTES)?;
        let value = owner.with_session(&window, |session| {
            session.import_selected_offer(request, &bytes)
        })?;
        response(&owner, &window, value)
    })
    .await
    .map_err(|_| "native plugin offer outcome unknown; refresh")?
}

#[tauri::command]
pub(crate) async fn review_plugin_change(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err(REFUSED);
    }
    let request = NativeManagementRequest::decode(payload(&request)?).map_err(public_error)?;
    let owner = host.plugins.owner()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _busy = owner.begin(&window)?;
        let review = owner.with_session(&window, |session| session.stage(request))?;
        let decision = match ConsentText::plugin_change(review.view()) {
            Some(text) => approve(&owner, &window, text, REVIEW_LIFETIME),
            None => NativeOwnerDecision::Unavailable,
        };
        // Lost/stale window/closing never advances an approved operation.
        // Manager independently checks exact review/stamp/TTL at apply.
        let value =
            owner.with_session(&window, |session| session.finish_reviewed(review, decision))?;
        response(&owner, &window, value)
    })
    .await
    .map_err(|_| "native plugin change outcome unknown; refresh")?
}

#[tauri::command]
pub(crate) async fn close_plugin_management(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    if !allowed_main(&window) {
        return Err(REFUSED);
    }
    let session_id = decode_native_session_request(payload(&request)?).map_err(public_error)?;
    let owner = host.plugins.owner()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _busy = owner.begin(&window)?;
        let mut slot = owner.session.lock().map_err(|_| UNAVAILABLE)?;
        owner.check(&window)?;
        if slot.as_ref().map(NativeManagementSession::session_id) != Some(session_id.as_str()) {
            return Err(REFUSED);
        }
        if let Some(mut session) = slot.take() {
            session.revoke();
        }
        response(
            &owner,
            &window,
            serde_json::json!({"managementOnly":true,"sessionClosed":true}),
        )
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
