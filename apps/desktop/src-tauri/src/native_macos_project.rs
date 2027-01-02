//! Nondefault Mac metadata authority; only the exact feature overlay may register it.
//! A retained metadata owner allocates unique IDs, serializes
//! use/revocation and closes on owner shutdown. No renderer path is
//! accepted and NSOpenPanel URLs are not treated as open file descriptors.
use super::{
    Completion, ConsentKind, ConsentText, DIALOG_OPEN, DecisionSink, NativeDecision,
    ParentValidator, parent_ready, request_dialog,
};
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSModalResponse, NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSWindow,
};
use objc2_foundation::{NSString, NSURL};
pub(crate) use pixh_project::DarwinMetadataDescriptor as MetadataDescriptor;
use pixh_project::{
    AccessRequest, CurrentWorkspace, DarwinMetadataSession, DarwinProjectCandidate,
    DarwinProjectGrant, DarwinProtectedRootPolicy, DirectoryListing, Error, TextFile,
};
use pixh_store::HostSnapshot;
use std::{
    fs::File,
    path::{Path, PathBuf},
    ptr::NonNull,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tauri::WebviewWindow;

const MAX_REVISION: u64 = 9_007_199_254_740_991;
const DEADLINE: Duration = Duration::from_secs(80);

// NSURL itself supplies bounded filesystem representation. No standardize,
// resolve symlinks, security-scope escalation or path from an IPC argument.
fn local_folder(url: &NSURL) -> Result<PathBuf, Error> {
    if !url.isFileURL()
        || url.host().is_some_and(|host| host.length() != 0)
        || url.user().is_some()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::UnsafePath);
    }
    let mut buffer = [0u8; 4097];
    // SAFETY: bounded, live writable buffer; NSURL fills at most maxLength
    // bytes and returns false when the representation doesn't fit.
    let length = buffer.len();
    let pointer = NonNull::new(buffer.as_mut_ptr().cast()).ok_or(Error::Unavailable)?;
    if !unsafe { url.getFileSystemRepresentation_maxLength(pointer, length) } {
        return Err(Error::InvalidPath);
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(Error::InvalidPath)?;
    let path = std::str::from_utf8(&buffer[..end]).map_err(|_| Error::InvalidPath)?;
    if !path.starts_with('/') || path == "/" || path.chars().any(char::is_control) {
        return Err(Error::UnsafePath);
    }
    Ok(PathBuf::from(path))
}

fn request_folder(
    window: &WebviewWindow,
    validate_parent: ParentValidator,
    callback: Completion<Result<Option<PathBuf>, Error>>,
) {
    // Exactly the existing native model/team/dialog gate. Hold it through
    // actual completion, including if caller has already timed out.
    if DIALOG_OPEN
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        callback(Err(Error::Unavailable));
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
                completion.resolve(Err(Error::Unavailable));
                return;
            }
            let Some(mtm) = MainThreadMarker::new() else {
                completion.resolve(Err(Error::Unavailable));
                return;
            };
            let Ok(raw) = parent.ns_window() else {
                completion.resolve(Err(Error::Unavailable));
                return;
            };
            if raw.is_null() {
                completion.resolve(Err(Error::Unavailable));
                return;
            }
            // SAFETY: actual retained Tauri main window and AppKit main thread.
            let native = unsafe { &*raw.cast::<NSWindow>() };
            if native.attachedSheet().is_some() {
                completion.resolve(Err(Error::Unavailable));
                return;
            }
            let owner = raw as usize;
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setCanChooseDirectories(true);
            panel.setCanChooseFiles(false);
            panel.setAllowsMultipleSelection(false);
            panel.setResolvesAliases(false);
            panel.setCanCreateDirectories(false);
            panel.setShowsHiddenFiles(false);
            panel.setTreatsFilePackagesAsDirectories(false);
            panel.setPrompt(Some(&NSString::from_str("Choose folder")));
            panel.setMessage(Some(&NSString::from_str(
                "Choose a local project folder. This is not permission to read it.",
            )));
            let retained_panel = panel.clone();
            let done = RcBlock::new(move |reply: NSModalResponse| {
                // Apple explicitly requires orderOut before another alert.
                retained_panel.orderOut(None);
                let same_owner = parent.label() == "main"
                    && validate_parent(&parent)
                    && parent.ns_window().is_ok_and(|now| now as usize == owner);
                let result = if !same_owner {
                    Err(Error::Unavailable)
                } else if reply == NSModalResponseCancel {
                    Ok(None)
                } else if reply == NSModalResponseOK {
                    let urls = retained_panel.URLs();
                    if urls.count() == 1 {
                        local_folder(&urls.objectAtIndex(0)).map(Some)
                    } else {
                        Err(Error::InvalidPath)
                    }
                } else {
                    // Abort/unknown is not denial proof or approval.
                    Err(Error::Unavailable)
                };
                completion.resolve(result);
            });
            panel.beginSheetModalForWindow_completionHandler(native, &done);
        })
        .is_err()
    {
        sink.resolve(Err(Error::Unavailable));
    }
}

fn scope_matches(actual: &HostSnapshot, requested: CurrentWorkspace) -> Result<(), Error> {
    if requested.workspace_id == 0
        || requested.workspace_epoch == 0
        || requested.revision > MAX_REVISION
    {
        return Err(Error::InvalidScope);
    }
    let id = requested.workspace_id.to_string();
    let epoch = requested.workspace_epoch.to_string();
    if actual.schema != 1
        || actual.revision != requested.revision
        || actual.selected_workspace_id.as_deref() != Some(id.as_str())
    {
        return Err(Error::ScopeMismatch);
    }
    let mut rows = actual.workspaces.iter().filter(|row| row.id == id);
    if rows.next().is_none_or(|row| row.workspace_epoch != epoch) || rows.next().is_some() {
        return Err(Error::ScopeMismatch);
    }
    Ok(())
}

pub(crate) type ReadSnapshot = dyn Fn() -> Result<HostSnapshot, Error> + Send + Sync;

fn current(snapshot: &ReadSnapshot, expected: CurrentWorkspace) -> Result<(), Error> {
    scope_matches(&snapshot()?, expected)
}

fn wait<T>(
    receiver: mpsc::Receiver<T>,
    window: &WebviewWindow,
    validate_parent: ParentValidator,
    is_open: &impl Fn() -> bool,
) -> Result<T, Error> {
    let deadline = Instant::now() + DEADLINE;
    let ready = || is_open() && validate_parent(window) && Instant::now() < deadline;
    loop {
        if !ready() {
            return Err(Error::Unavailable);
        }
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(value) if ready() => return Ok(value),
            Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::Unavailable),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

fn consent_text(path: &Path, scope: CurrentWorkspace) -> Result<ConsentText, Error> {
    let path = path.to_str().ok_or(Error::InvalidPath)?;
    if !path.starts_with('/') || path.len() > 4096 || path.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')) {
        return Err(Error::InvalidPath);
    }
    Ok(ConsentText(
        format!(
            "Allow Pixh to list filenames and sizes in this selected local folder?\n\nFolder: {path}\nWorkspace: {} (epoch {}, revision {})\n\nMetadata-only for this workspace and session. File content preview is unavailable on this Mac. No file changes, command execution, background indexing or upload to a model. Revoke access or close Pixh to end the grant.",
            scope.workspace_id, scope.workspace_epoch, scope.revision
        ),
        ConsentKind::ProjectReadOnly,
    ))
}

// Only test compilation currently. Future native owner must call off main
// thread, retain actor and unique volatile grant, and reject closing state.
#[allow(dead_code)]
fn choose_confirmed_folder(
    snapshot: &ReadSnapshot,
    policy: Arc<DarwinProtectedRootPolicy>,
    window: &WebviewWindow,
    validate_parent: ParentValidator,
    is_open: impl Fn() -> bool,
    grant_id: u64,
    expected: CurrentWorkspace,
) -> Result<Option<DarwinProjectGrant>, Error> {
    if MainThreadMarker::new().is_some() || !is_open() || !validate_parent(window) || grant_id == 0
    {
        return Err(Error::Unavailable);
    }
    current(snapshot, expected)?;
    let (tx, rx) = mpsc::sync_channel(1);
    request_folder(
        window,
        validate_parent,
        Box::new(move |selection| {
            let _ = tx.send(selection);
        }),
    );
    let picked = wait(rx, window, validate_parent, &is_open)??;
    current(snapshot, expected)?;
    let Some(path) = picked else { return Ok(None) };
    // Actual root handle BEFORE confirmation, but no list/read granted yet.
    let candidate =
        DarwinProjectCandidate::from_native_selection(grant_id, expected, &path, policy)?;
    let text = consent_text(&path, expected)?;
    current(snapshot, expected)?;
    if !is_open() || !validate_parent(window) {
        return Err(Error::Unavailable);
    }
    let (tx, rx) = mpsc::sync_channel(1);
    request_dialog(
        window,
        text,
        validate_parent,
        Box::new(move |decision| {
            let _ = tx.send(decision);
        }),
    );
    let decision = wait(rx, window, validate_parent, &is_open)?;
    current(snapshot, expected)?;
    match decision {
        NativeDecision::Approved => {
            let grant = candidate.approve_after_native_confirmation(expected)?;
            current(snapshot, expected)?;
            if !is_open() || !validate_parent(window) {
                return Err(Error::Unavailable);
            }
            Ok(Some(grant))
        }
        NativeDecision::Denied => Ok(None),
        NativeDecision::Unavailable => Err(Error::Unavailable),
    }
}

fn expected(request: AccessRequest) -> CurrentWorkspace {
    CurrentWorkspace {
        workspace_id: request.workspace_id,
        workspace_epoch: request.workspace_epoch,
        revision: request.expected_revision,
    }
}

// NSOpenPanel only returns a URL. A future trusted native owner must
// separately approve and provide an already-held regular File. The metadata
// owner below does not call this function or authorize bytes. It never opens a
// path from a picker/renderer and never attempts to read a foreign inode.
#[allow(dead_code)]
pub(crate) fn read_confirmed_held_file(
    snapshot: &ReadSnapshot,
    grant: &DarwinProjectGrant,
    is_open: impl Fn() -> bool,
    request: AccessRequest,
    components: &[String],
    held: &File,
) -> Result<TextFile, Error> {
    if !is_open() {
        return Err(Error::Unavailable);
    }
    let scope = expected(request);
    current(snapshot, scope)?;
    let result = grant.read_held_text(scope, request, components, held)?;
    current(snapshot, scope)?;
    if !is_open() {
        return Err(Error::Unavailable);
    }
    Ok(result)
}

#[test]
fn exact_native_scope_and_consent_refuse_stale_or_invisible_destination() {
    use pixh_store::{HostCapabilities, SnapshotWorkspace};
    let scope = CurrentWorkspace {
        workspace_id: 1,
        workspace_epoch: 2,
        revision: 3,
    };
    let mut actual = HostSnapshot {
        schema: 1,
        revision: 3,
        selected_workspace_id: Some("1".into()),
        workspaces: vec![SnapshotWorkspace {
            id: "1".into(),
            workspace_epoch: "2".into(),
            title: "Fixture".into(),
        }],
        runs: vec![],
        capabilities: HostCapabilities::default(),
    };
    assert_eq!(scope_matches(&actual, scope), Ok(()));
    actual.revision = 4;
    assert_eq!(scope_matches(&actual, scope), Err(Error::ScopeMismatch));
    actual.revision = 3;
    actual.workspaces.push(actual.workspaces[0].clone());
    assert_eq!(scope_matches(&actual, scope), Err(Error::ScopeMismatch));
    assert!(consent_text(Path::new("/Users/fixture/Bad\u{202e}name"), scope).is_err());
    let text = consent_text(Path::new("/Users/fixture/Project"), scope).unwrap();
    assert!(
        text.0
            .contains("File content preview is unavailable on this Mac")
    );
    assert!(text.0.contains("Workspace: 1 (epoch 2, revision 3)"));
    assert!(!text.0.contains("automatic"));
}

// Native owner serializes the single core metadata session. Only this
// native adapter checks actual CatalogActor snapshots and owns real dialogs.
#[cfg_attr(not(feature = "native-macos-project-metadata"), allow(dead_code))]
pub(crate) struct MacMetadataOwner {
    snapshot: Arc<ReadSnapshot>,
    policy: Arc<DarwinProtectedRootPolicy>,
    session: Mutex<DarwinMetadataSession>,
    closing: AtomicBool,
}

#[cfg_attr(not(feature = "native-macos-project-metadata"), allow(dead_code))]
impl MacMetadataOwner {
    // Actual app-local profile, only when explicit candidate feature is
    // selected. Never call this during ordinary Mac startup.
    pub(crate) fn open(snapshot: Arc<ReadSnapshot>, app_root: &Path) -> Result<Self, Error> {
        let policy = Arc::new(DarwinProtectedRootPolicy::current_user(app_root)?);
        Ok(Self {
            snapshot,
            policy,
            session: Mutex::new(DarwinMetadataSession::new()?),
            closing: AtomicBool::new(false),
        })
    }

    fn is_open(&self) -> bool {
        !self.closing.load(Ordering::Acquire)
    }

    pub(crate) fn ready(&self) -> bool {
        self.is_open() && self.policy.available()
    }

    pub(crate) fn begin_shutdown(&self) {
        self.closing.store(true, Ordering::Release);
    }

    fn ensure_open(&self) -> Result<(), Error> {
        if self.is_open() {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, DarwinMetadataSession>, Error> {
        self.ensure_open()?;
        // Never wait on competing project operation or native prompt.
        let guard = self.session.try_lock().map_err(|_| Error::Unavailable)?;
        self.ensure_open()?;
        Ok(guard)
    }

    pub(crate) fn choose(
        &self,
        window: &WebviewWindow,
        validate_parent: ParentValidator,
        scope: CurrentWorkspace,
    ) -> Result<Option<MetadataDescriptor>, Error> {
        let mut session = self.lock()?;
        current(self.snapshot.as_ref(), scope)?;
        if !self.policy.available() {
            return Err(Error::Unavailable);
        }
        // IDs are never recycled even failed or denied choices.
        let id = session.reserve()?;
        let picked = choose_confirmed_folder(
            self.snapshot.as_ref(),
            self.policy.clone(),
            window,
            validate_parent,
            || self.is_open(),
            id,
            scope,
        );
        // Never leave a reusable pending authorization after a denied,
        // unavailable or stale selection. The core consumes the ID.
        let grant = match picked {
            Ok(Some(grant)) => grant,
            Ok(None) => {
                session.abandon(id)?;
                current(self.snapshot.as_ref(), scope)?;
                self.ensure_open()?;
                return Ok(None);
            }
            Err(error) => {
                session.abandon(id)?;
                return Err(error);
            }
        };
        let receipt = session.install(id, grant, scope, || {
            current(self.snapshot.as_ref(), scope)?;
            self.ensure_open()?;
            if !validate_parent(window) {
                return Err(Error::Unavailable);
            }
            Ok(())
        })?;
        Ok(Some(receipt))
    }

    pub(crate) fn current(
        &self,
        scope: CurrentWorkspace,
    ) -> Result<Option<MetadataDescriptor>, Error> {
        let session = self.lock()?;
        current(self.snapshot.as_ref(), scope)?;
        let receipt = session.current(scope)?;
        current(self.snapshot.as_ref(), scope)?;
        self.ensure_open()?;
        Ok(receipt)
    }

    pub(crate) fn list(
        &self,
        request: AccessRequest,
        components: &[String],
    ) -> Result<DirectoryListing, Error> {
        let session = self.lock()?;
        current(self.snapshot.as_ref(), expected(request))?;
        let result = session.list(expected(request), request, components)?;
        current(self.snapshot.as_ref(), expected(request))?;
        self.ensure_open()?;
        Ok(result)
    }

    // Intentionally no path-based or held-content operation in this owner.
    // Renderer must hide/disable file preview; an accidental caller can't
    // invoke a bytes reader. No model disclosure or provider request either.
    #[allow(dead_code)] // Explicit defensive refusal, never a registered command.
    pub(crate) fn read_text(
        &self,
        _request: AccessRequest,
        _components: &[String],
    ) -> Result<TextFile, Error> {
        Err(Error::UnsupportedPlatform)
    }

    pub(crate) fn revoke(&self, request: AccessRequest) -> Result<(), Error> {
        let mut session = self.lock()?;
        let scope = expected(request);
        current(self.snapshot.as_ref(), scope)?;
        session.revoke(scope, request, || {
            current(self.snapshot.as_ref(), scope)?;
            self.ensure_open()
        })?;
        current(self.snapshot.as_ref(), scope)?;
        self.ensure_open()
    }

    /// After the real native run loop has returned; never a UI callback.
    /// Closing prevents late affirmative choice or stale metadata publication.
    pub(crate) fn shutdown(&self) -> Result<(), Error> {
        self.begin_shutdown();
        // Called by actual run-loop owner only AFTER run_return. There is
        // no UI event loop to block; pending waits observe closing and exit.
        let mut guard = self.session.lock().map_err(|_| Error::Unavailable)?;
        guard.close();
        Ok(())
    }
}

// The standalone native-conformance target intentionally cannot open the
// production account's app root or drive NSOpenPanel. Compile-check the
// exact native owner entrypoints here, and exercise a real early refusal
// without creating an app root, obtaining a grant or invoking a dialog.
// Actual held-root/session fixtures live in pixh-project; this is not a
// functional native picker acceptance receipt.
#[cfg(all(test, feature = "native-macos-project-metadata"))]
#[test]
fn production_metadata_owner_contract_refuses_impossible_root_without_snapshot() {
    let _open: fn(Arc<ReadSnapshot>, &Path) -> Result<MacMetadataOwner, Error> =
        MacMetadataOwner::open;
    let _ready: fn(&MacMetadataOwner) -> bool = MacMetadataOwner::ready;
    let _close: fn(&MacMetadataOwner) = MacMetadataOwner::begin_shutdown;
    let _choose = MacMetadataOwner::choose;
    let _current = MacMetadataOwner::current;
    let _list = MacMetadataOwner::list;
    let _revoke = MacMetadataOwner::revoke;
    let _shutdown = MacMetadataOwner::shutdown;
    let snapshot: Arc<ReadSnapshot> = Arc::new(|| panic!("invalid root must not access snapshot"));
    assert!(MacMetadataOwner::open(snapshot, Path::new("/")).is_err());
}
