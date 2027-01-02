//! Trusted-native ELF LSP review and single-session owner. Not an OS sandbox:
//! the approved executable can use the user's filesystem/network privileges.
//! No shell command dispatch, ambient environment, renderer path/arguments or automatic launch.
//! This module is not an IPC authority; desktop must provide real OS consent.
use crate::positions::{byte_offset, Position};
use crate::stdio_host::{HostError, LspClient};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::{
    fd::{AsRawFd, FromRawFd},
    unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
};
use std::path::Path;
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

const MAX_EXECUTABLE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ARGUMENTS: usize = 16;
const MAX_ARGUMENT_BYTES: usize = 4096;
const MAX_DOCUMENT_BYTES: usize = 64 * 1024;
const REVIEW_TTL: Duration = Duration::from_secs(90);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Exact native-owned project selection identity. These numbers are comparison
/// facts only; caller must retain and revalidate its independent native root selection. This is not a ProjectGrant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub workspace_id: u64,
    pub workspace_epoch: u64,
    pub revision: u64,
    pub root_selection_id: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeDecision {
    Approve,
    Deny,
    Unavailable,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidSelection,
    UnsupportedExecutable,
    FileChanged,
    Denied,
    Stale,
    Busy,
    Closed,
    Cancelled,
    Unavailable,
    InvalidDocument,
    InvalidResult,
    Transport(HostError),
}
impl From<HostError> for Error {
    fn from(error: HostError) -> Self {
        if error == HostError::Cancelled {
            Self::Cancelled
        } else {
            Self::Transport(error)
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewView {
    pub scope: Scope,
    pub executable: String,
    pub project_root: String,
    pub args: Vec<String>,
    pub executable_bytes: u64,
    pub executable_sha256: [u8; 32],
}

/// A single real executable snapshot and held project directory. Non-cloneable,
/// no deserialization, only constructed through native-selected filesystem paths.
pub struct Selection {
    view: ReviewView,
    original: File,
    stamp: Metadata,
    executable: File,
    root: File,
    expires: Instant,
}

fn plain(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn selected_path(path: &Path) -> Result<String, Error> {
    let display = path.to_str().ok_or(Error::InvalidSelection)?;
    if !path.is_absolute()
        || !plain(display, 4096)
        || fs::canonicalize(path).map_err(|_| Error::InvalidSelection)? != path
    {
        return Err(Error::InvalidSelection);
    }
    Ok(display.to_owned())
}
fn same_node(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.mode() == b.mode()
        && a.uid() == b.uid()
        && a.gid() == b.gid()
}
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    same_node(a, b)
        && a.size() == b.size()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
fn fd_path(file: &File) -> String {
    format!("/proc/self/fd/{}", file.as_raw_fd())
}
fn digest_snapshot(source: &mut File, stamp: &Metadata) -> Result<(File, [u8; 32]), Error> {
    // An immutable sealed memory snapshot prevents a pathname swap or same
    // inode edit after review from changing the executable bytes we launch.
    // No executable is downloaded or written to the project.
    let fd = unsafe {
        libc::memfd_create(
            c"pixh-reviewed-lsp".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err(Error::Unavailable);
    }
    // SAFETY: newly returned exclusive owned descriptor.
    let mut snapshot = unsafe { File::from_raw_fd(fd) };
    let mut digest = Sha256::new();
    let mut prefix = [0u8; 4];
    source
        .read_exact(&mut prefix)
        .map_err(|_| Error::FileChanged)?;
    if &prefix != b"\x7fELF" {
        return Err(Error::UnsupportedExecutable);
    }
    source
        .seek(SeekFrom::Start(0))
        .map_err(|_| Error::FileChanged)?;
    let mut chunk = [0u8; 64 * 1024];
    let mut count = 0u64;
    loop {
        let n = source.read(&mut chunk).map_err(|_| Error::FileChanged)?;
        if n == 0 {
            break;
        }
        count = count.checked_add(n as u64).ok_or(Error::InvalidSelection)?;
        if count > MAX_EXECUTABLE_BYTES || count > stamp.size() {
            return Err(Error::FileChanged);
        }
        digest.update(&chunk[..n]);
        snapshot
            .write_all(&chunk[..n])
            .map_err(|_| Error::Unavailable)?;
    }
    if count != stamp.size()
        || !same_file(stamp, &source.metadata().map_err(|_| Error::FileChanged)?)
    {
        return Err(Error::FileChanged);
    }
    // SAFETY: private owned descriptor; remove all write permission and seal
    // contents and size before exposing any review/launch capability.
    if unsafe { libc::fchmod(fd, 0o500) } != 0
        || unsafe {
            libc::fcntl(
                fd,
                libc::F_ADD_SEALS,
                libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL,
            )
        } != 0
    {
        return Err(Error::Unavailable);
    }
    // Keep only a readonly descriptor to the sealed object at execution.
    let readonly = File::open(fd_path(&snapshot)).map_err(|_| Error::Unavailable)?;
    drop(snapshot);
    Ok((readonly, digest.finalize().into()))
}
impl Selection {
    /// Only trusted native file/root selection may call this. Args are exact
    /// reviewed argv values, never interpreted by a shell. No env values.
    pub fn from_native_selection(
        executable: &Path,
        root: &Path,
        args: Vec<String>,
        scope: Scope,
    ) -> Result<Self, Error> {
        if scope.workspace_id == 0
            || scope.workspace_epoch == 0
            || scope.root_selection_id == 0
            || args.len() > MAX_ARGUMENTS
            || args.iter().any(|a| !plain(a, MAX_ARGUMENT_BYTES))
            || args.iter().map(String::len).sum::<usize>() > MAX_ARGUMENT_BYTES
        {
            return Err(Error::InvalidSelection);
        }
        let exe = selected_path(executable)?;
        let root_display = selected_path(root)?;
        let name = executable
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::InvalidSelection)?;
        if matches!(
            name,
            "sh" | "bash"
                | "dash"
                | "zsh"
                | "fish"
                | "ksh"
                | "busybox"
                | "env"
                | "sudo"
                | "su"
                | "pkexec"
        ) {
            return Err(Error::UnsupportedExecutable);
        }
        // Inspect an O_PATH descriptor before opening anything for read;
        // selected FIFOs/devices/symlinks must never be opened as executable data.
        let original_path = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(executable)
            .map_err(|_| Error::InvalidSelection)?;
        let stamp = original_path
            .metadata()
            .map_err(|_| Error::InvalidSelection)?;
        if !stamp.is_file()
            || stamp.mode() & 0o111 == 0
            || stamp.mode() & 0o6000 != 0
            || stamp.size() < 4
            || stamp.size() > MAX_EXECUTABLE_BYTES
        {
            return Err(Error::UnsupportedExecutable);
        }
        let mut original =
            File::open(fd_path(&original_path)).map_err(|_| Error::InvalidSelection)?;
        if !same_file(
            &stamp,
            &original.metadata().map_err(|_| Error::FileChanged)?,
        ) {
            return Err(Error::FileChanged);
        }
        let root_handle = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root)
            .map_err(|_| Error::InvalidSelection)?;
        let (snapshot, sha) = digest_snapshot(&mut original, &stamp)?;
        let selection = Self {
            view: ReviewView {
                scope,
                executable: exe,
                project_root: root_display,
                args,
                executable_bytes: stamp.size(),
                executable_sha256: sha,
            },
            original,
            stamp,
            executable: snapshot,
            root: root_handle,
            expires: Instant::now() + REVIEW_TTL,
        };
        selection.revalidate()?;
        Ok(selection)
    }
    pub fn view(&self) -> &ReviewView {
        &self.view
    }
    fn revalidate(&self) -> Result<(), Error> {
        let source_path = Path::new(&self.view.executable);
        let root_path = Path::new(&self.view.project_root);
        selected_path(source_path).map_err(|_| Error::FileChanged)?;
        selected_path(root_path).map_err(|_| Error::FileChanged)?;
        if !same_file(
            &self.stamp,
            &self.original.metadata().map_err(|_| Error::FileChanged)?,
        ) || !same_file(
            &self.stamp,
            &fs::symlink_metadata(source_path).map_err(|_| Error::FileChanged)?,
        ) || !same_node(
            &self.root.metadata().map_err(|_| Error::FileChanged)?,
            &fs::symlink_metadata(root_path).map_err(|_| Error::FileChanged)?,
        ) {
            return Err(Error::FileChanged);
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
/// Exact human-readable document disclosure facts; body never appears in
/// the review projection or a renderer-callable command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentView {
    pub relative: String,
    pub language: String,
    pub bytes: usize,
    pub sha256: [u8; 32],
}
pub struct DocumentReview {
    view: DocumentView,
    file: File,
    stamp: Metadata,
    text: String,
    incarnation: Arc<()>,
    expires: Instant,
}
impl DocumentReview {
    pub fn view(&self) -> &DocumentView {
        &self.view
    }
}
fn open_document_at(root: &File, path: &Path) -> Result<File, Error> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|p| matches!(p, std::path::Component::Normal(_)))
    {
        return Err(Error::InvalidDocument);
    }
    let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::InvalidDocument)?;
    // Linux openat2 ABI: actual held root, no traversal/symlink/magic link/
    // mount crossing. Old kernels/unsupported policies refuse, never fallback.
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    const RESOLVE_NO_XDEV: u64 = 0x01;
    const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
    const RESOLVE_NO_SYMLINKS: u64 = 0x04;
    const RESOLVE_BENEATH: u64 = 0x08;
    let how = OpenHow {
        flags: (libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64,
        mode: 0,
        resolve: RESOLVE_NO_XDEV | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH,
    };
    // SAFETY: live owned directory FD, NUL-terminated path and exact Linux
    // open_how structure. No process-global cwd mutation.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            name.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(Error::InvalidDocument);
    }
    // SAFETY: exclusive new descriptor returned by successful syscall.
    let path_handle = unsafe { File::from_raw_fd(fd as libc::c_int) };
    let stamp = path_handle.metadata().map_err(|_| Error::InvalidDocument)?;
    if !stamp.is_file() {
        return Err(Error::InvalidDocument);
    }
    let actual = File::open(fd_path(&path_handle)).map_err(|_| Error::InvalidDocument)?;
    if !same_file(&stamp, &actual.metadata().map_err(|_| Error::FileChanged)?) {
        return Err(Error::FileChanged);
    }
    Ok(actual)
}
struct ActiveDocument {
    review: DocumentReview,
    uri: String,
}
impl ActiveDocument {
    fn revalidate(&self, root: &File) -> Result<(), Error> {
        let current = open_document_at(root, Path::new(&self.review.view.relative))?;
        if !same_file(
            &self.review.stamp,
            &current.metadata().map_err(|_| Error::FileChanged)?,
        ) || !same_file(
            &self.review.stamp,
            &self
                .review
                .file
                .metadata()
                .map_err(|_| Error::FileChanged)?,
        ) {
            return Err(Error::FileChanged);
        }
        Ok(())
    }
}
/// One actual owned LSP process. No renderer raw request or environment path.
pub struct Session {
    selected: Selection,
    client: LspClient,
    cancel: Cancellation,
    document: Option<ActiveDocument>,
    hover_supported: bool,
    incarnation: Arc<()>,
}
fn file_uri(path: &Path) -> Result<String, Error> {
    let path = path.to_str().ok_or(Error::InvalidDocument)?;
    let mut uri = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(char::from(b));
        } else {
            use std::fmt::Write as _;
            write!(&mut uri, "%{b:02X}").map_err(|_| Error::InvalidDocument)?;
        }
    }
    Ok(uri)
}
impl Session {
    /// Consumes the exact selected snapshot and genuine native decision.
    /// Source/root identity and current native scope must match once more.
    /// The caller retains the same cancellation for the complete session.
    pub fn start(
        selection: Selection,
        decision: NativeDecision,
        current: Scope,
        cancel: Cancellation,
    ) -> Result<Self, Error> {
        if decision != NativeDecision::Approve {
            return Err(Error::Denied);
        }
        if selection.view.scope != current || Instant::now() > selection.expires {
            return Err(Error::Stale);
        }
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        selection.revalidate()?;
        let mut command = Command::new(fd_path(&selection.executable));
        command
            .arg0(&selection.view.executable)
            .args(&selection.view.args)
            .current_dir(fd_path(&selection.root))
            .env_clear();
        // SAFETY: async-signal-safe syscall only, no allocation or shared
        // state. This prevents new privileges; it does not sandbox access.
        unsafe {
            command.pre_exec(|| {
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // Only stdio may survive exec. Includes any ambient native
                // descriptors not originally created CLOEXEC; unsupported
                // kernels fail closed. Existing exec-status pipe stays usable
                // until exec, when the kernel closes it.
                if libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut client =
            LspClient::spawn_command(command, REQUEST_TIMEOUT, Some(cancel.0.clone()))?;
        if selection.revalidate().is_err() || cancel.is_cancelled() {
            client.cancel_and_reap()?;
            return Err(if cancel.is_cancelled() {
                Error::Cancelled
            } else {
                Error::Stale
            });
        }
        let root_uri = file_uri(Path::new(&selection.view.project_root))?;
        let initialized=client.initialize(&json!({"processId":std::process::id(),"rootUri":root_uri,"capabilities":{"general":{"positionEncodings":["utf-16"]}}}));
        let init = match initialized {
            Ok(value) => value,
            Err(error) => {
                client.cancel_and_reap()?;
                return Err(error.into());
            }
        };
        let capabilities = serde_json::value::to_raw_value(&init)
            .ok()
            .and_then(|raw| crate::query::QueryCapabilities::parse(&raw).ok());
        let Some(capabilities) = capabilities else {
            client.cancel_and_reap()?;
            return Err(Error::InvalidResult);
        };
        let hover_supported = capabilities.supports(crate::query::QueryKind::Hover);
        if let Err(error) = client.send_initialized() {
            client.cancel_and_reap()?;
            return Err(error.into());
        }
        if cancel.is_cancelled() {
            client.cancel_and_reap()?;
            return Err(Error::Cancelled);
        }
        Ok(Self {
            selected: selection,
            client,
            cancel,
            document: None,
            incarnation: Arc::new(()),
            hover_supported,
        })
    }
    fn check(&mut self, scope: Scope) -> Result<(), Error> {
        if self.cancel.is_cancelled() {
            self.client.cancel_and_reap()?;
            return Err(Error::Cancelled);
        }
        if scope != self.selected.view.scope || self.selected.revalidate().is_err() {
            self.client.cancel_and_reap()?;
            return Err(Error::Stale);
        }
        if !self.client.is_alive() {
            self.client.cancel_and_reap()?;
            return Err(Error::Closed);
        }
        Ok(())
    }
    pub fn hover_supported(&self) -> bool {
        self.hover_supported
    }
    pub fn is_live(&mut self, scope: Scope) -> Result<bool, Error> {
        self.check(scope)?;
        Ok(true)
    }
    /// Native file selection only. Capture actual bounded UTF-8 bytes under
    /// the same held root. No renderer-selected path, symlink, mount crossing,
    /// arbitrary content, or generic ProjectGrant export.
    pub fn review_document(
        &mut self,
        scope: Scope,
        relative: &Path,
        language: &str,
    ) -> Result<DocumentReview, Error> {
        self.check(scope)?;
        if self.document.is_some() || !plain(language, 64) {
            return Err(Error::InvalidDocument);
        }
        let relative_string = relative
            .to_str()
            .filter(|s| plain(s, 1024))
            .ok_or(Error::InvalidDocument)?;
        let mut file = open_document_at(&self.selected.root, relative)?;
        let stamp = file.metadata().map_err(|_| Error::InvalidDocument)?;
        if !stamp.is_file() || stamp.size() > MAX_DOCUMENT_BYTES as u64 {
            return Err(Error::InvalidDocument);
        }
        let mut body = Vec::new();
        (&mut file)
            .take(MAX_DOCUMENT_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|_| Error::InvalidDocument)?;
        if body.len() > MAX_DOCUMENT_BYTES
            || body.len() as u64 != stamp.size()
            || !same_file(&stamp, &file.metadata().map_err(|_| Error::FileChanged)?)
        {
            return Err(Error::FileChanged);
        }
        let hash = Sha256::digest(&body).into();
        let text = String::from_utf8(body).map_err(|_| Error::InvalidDocument)?;
        Ok(DocumentReview {
            view: DocumentView {
                relative: relative_string.to_owned(),
                language: language.to_owned(),
                bytes: text.len(),
                sha256: hash,
            },
            file,
            stamp,
            text,
            incarnation: self.incarnation.clone(),
            expires: Instant::now() + REVIEW_TTL,
        })
    }
    /// Consume the exact document review and its separate native decision.
    /// No didOpen on denial, stale pathname/metadata or foreign session.
    pub fn open_reviewed_document(
        &mut self,
        scope: Scope,
        review: DocumentReview,
        decision: NativeDecision,
    ) -> Result<(), Error> {
        self.check(scope)?;
        if decision != NativeDecision::Approve {
            return Err(Error::Denied);
        }
        if self.document.is_some()
            || !Arc::ptr_eq(&self.incarnation, &review.incarnation)
            || Instant::now() > review.expires
        {
            return Err(Error::Stale);
        }
        let relative = Path::new(&review.view.relative);
        let current = open_document_at(&self.selected.root, relative)?;
        if !same_file(
            &review.stamp,
            &current.metadata().map_err(|_| Error::FileChanged)?,
        ) || !same_file(
            &review.stamp,
            &review.file.metadata().map_err(|_| Error::FileChanged)?,
        ) {
            return Err(Error::FileChanged);
        }
        let uri = file_uri(&Path::new(&self.selected.view.project_root).join(relative))?;
        self.client
            .did_open(&uri, &review.view.language, 1, &review.text)?;
        self.document = Some(ActiveDocument { review, uri });
        Ok(())
    }
    /// One bounded read-only hover query for the actual reviewed open doc.
    /// Server result is literal text, never executable HTML/navigation.
    pub fn hover(&mut self, scope: Scope, position: Position) -> Result<Option<String>, Error> {
        self.check(scope)?;
        if !self.hover_supported {
            return Err(Error::Unavailable);
        }
        let document = self.document.as_ref().ok_or(Error::InvalidDocument)?;
        document.revalidate(&self.selected.root)?;
        let uri = &document.uri;
        let text = &document.review.text;
        let encoding = self
            .client
            .negotiated_encoding()
            .ok_or(Error::InvalidDocument)?;
        byte_offset(text, position, encoding).map_err(|_| Error::InvalidDocument)?;
        let value=self.client.request("textDocument/hover",Some(&json!({"textDocument":{"uri":uri},"position":{"line":position.line,"character":position.character}})))?;
        self.check(scope)?;
        let document = self.document.as_ref().ok_or(Error::InvalidDocument)?;
        document.revalidate(&self.selected.root)?;
        if value.is_null() {
            return Ok(None);
        }
        let raw = serde_json::value::to_raw_value(&value).map_err(|_| Error::InvalidResult)?;
        let result = crate::query::parse_hover_text(&raw).map_err(|_| Error::InvalidResult)?;
        // Same content contract as the pure LSP query path. The exact opened
        // document is retained locally, so any optional range must be valid in
        // that document. We return only literal text (no navigation/markup).
        if let Some(range) = result.range {
            let text = &document.review.text;
            let start =
                byte_offset(text, range.start, encoding).map_err(|_| Error::InvalidResult)?;
            let end = byte_offset(text, range.end, encoding).map_err(|_| Error::InvalidResult)?;
            if end < start {
                return Err(Error::InvalidResult);
            }
        }
        Ok(Some(result.text))
    }
    pub fn stop(mut self) -> Result<(), Error> {
        self.cancel.cancel();
        self.client.cancel_and_reap()?;
        Ok(())
    }
    pub fn close(mut self) -> Result<(), Error> {
        let status = self.client.shutdown_and_exit()?;
        if !status.success() {
            return Err(Error::Closed);
        }
        Ok(())
    }
}
