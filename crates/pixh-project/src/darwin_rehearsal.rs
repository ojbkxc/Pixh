//! Shared non-default Darwin APFS read-only core and private fixture tests.
//! Ordinary ProjectGrant remains unsupported on macOS. This module exposes
//! a trusted native candidate/approval boundary only, with no IPC or picker.
//! Directory opens use single validated components and O_DIRECTORY.
//! File data can only come from a regular descriptor already held by the
//! trusted disposable fixture: Darwin has no reviewed O_PATH-style
//! type-atomic regular-file reopen here. No path-based byte-open is exposed.
use super::{
    AccessRequest, Binding, CurrentWorkspace, DirectoryListing, Entry, EntryKind, Error,
    MAX_LIST_ENTRIES, MAX_SCAN_ENTRIES, MAX_TEXT_BYTES, TextFile, valid_component,
    validate_relative,
};
use std::{
    ffi::{CString, OsStr},
    fs::{File, OpenOptions},
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    ptr::NonNull,
    sync::Arc,
};

const DIRECTORY_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

fn classify() -> Error {
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::ELOOP | libc::EXDEV) => Error::UnsafePath,
        Some(libc::ENOENT | libc::ESTALE) => Error::Changed,
        Some(libc::ENOTDIR) => Error::NotDirectory,
        _ => Error::Unavailable,
    }
}

fn component(value: &OsStr) -> Result<CString, Error> {
    if !value.to_str().is_some_and(valid_component) {
        return Err(Error::InvalidPath);
    }
    CString::new(value.as_bytes()).map_err(|_| Error::InvalidPath)
}

fn open_child_directory(parent: &File, name: &CString) -> Result<File, Error> {
    // SAFETY: a retained live directory fd and one validated NUL-terminated
    // component. O_DIRECTORY and O_NOFOLLOW refuse special files/symlinks.
    // The only multi-byte special component used internally is ".".
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(classify());
    }
    // SAFETY: openat returned a new owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    dev: libc::dev_t,
    ino: libc::ino_t,
    mode: libc::mode_t,
    uid: libc::uid_t,
    gid: libc::gid_t,
    links: libc::nlink_t,
    size: libc::off_t,
    modified: (i64, i64),
    changed: (i64, i64),
    birth: (i64, i64),
    generation: u32,
    flags: u32,
}

impl Stamp {
    fn read(raw: &libc::stat) -> Self {
        Self {
            dev: raw.st_dev,
            ino: raw.st_ino,
            mode: raw.st_mode,
            uid: raw.st_uid,
            gid: raw.st_gid,
            links: raw.st_nlink,
            size: raw.st_size,
            modified: (raw.st_mtime, raw.st_mtime_nsec),
            changed: (raw.st_ctime, raw.st_ctime_nsec),
            birth: (raw.st_birthtime, raw.st_birthtime_nsec),
            generation: raw.st_gen,
            flags: raw.st_flags,
        }
    }

    fn same_identity(self, other: Self) -> bool {
        self.dev == other.dev
            && self.ino == other.ino
            && self.mode == other.mode
            && self.uid == other.uid
            && self.gid == other.gid
            && self.birth == other.birth
            && self.generation == other.generation
    }

    fn directory(self) -> bool {
        self.mode & libc::S_IFMT == libc::S_IFDIR
    }

    fn regular(self) -> bool {
        self.mode & libc::S_IFMT == libc::S_IFREG && self.links == 1 && self.size >= 0
    }
}

fn stamp(file: &File) -> Result<Stamp, Error> {
    let mut raw = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: valid live descriptor and correctly typed writable stat storage;
    // the structure is only read when fstat succeeds.
    if unsafe { libc::fstat(file.as_raw_fd(), raw.as_mut_ptr()) } != 0 {
        return Err(classify());
    }
    // SAFETY: the successful stat call initialized the typed structure.
    let raw = unsafe { raw.assume_init() };
    Ok(Stamp::read(&raw))
}

fn stamp_at(fd: libc::c_int, name: &CString) -> Result<Stamp, Error> {
    let mut raw = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: retained live directory fd, single validated component, typed
    // writable storage. No symlink following; metadata only, no data open.
    if unsafe {
        libc::fstatat(
            fd,
            name.as_ptr(),
            raw.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(classify());
    }
    // SAFETY: the successful stat call initialized the typed structure.
    let raw = unsafe { raw.assume_init() };
    Ok(Stamp::read(&raw))
}

#[derive(Debug, PartialEq, Eq)]
struct LocalMount {
    mount_on: Vec<u8>,
    mount_from: Vec<u8>,
}

fn mount_field(field: &[libc::c_char]) -> Result<Vec<u8>, Error> {
    let end = field
        .iter()
        .position(|value| *value == 0)
        .ok_or(Error::Unavailable)?;
    if end == 0 {
        return Err(Error::Unavailable);
    }
    Ok(field[..end].iter().map(|&value| value as u8).collect())
}

fn local_mount(file: &File) -> Result<LocalMount, Error> {
    let mut raw = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: fstatfs writes a typed structure for the live descriptor.
    if unsafe { libc::fstatfs(file.as_raw_fd(), raw.as_mut_ptr()) } != 0 {
        return Err(classify());
    }
    // SAFETY: successful fstatfs initialized the structure.
    let raw = unsafe { raw.assume_init() };
    if raw.f_flags & libc::MNT_LOCAL as u32 == 0 || mount_field(&raw.f_fstypename)? != b"apfs" {
        return Err(Error::UnsupportedPlatform);
    }
    Ok(LocalMount {
        mount_on: mount_field(&raw.f_mntonname)?,
        mount_from: mount_field(&raw.f_mntfromname)?,
    })
}

// Trusted native OS-resolved absolute path (or an owned test fixture).
// Walk from "/" component by component, never following symlinks before
// acquiring the root. Crossing the APFS system/data volumes here is possible;
// below the selected account home/project root it is forbidden.
fn open_absolute_root(path: &Path) -> Result<(File, Vec<Stamp>), Error> {
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return Err(Error::InvalidPath);
    }
    let mut dir = OpenOptions::new()
        .read(true)
        .custom_flags(DIRECTORY_FLAGS)
        .open("/")
        .map_err(|_| classify())?;
    let mut exact = PathBuf::from("/");
    let mut chain = vec![stamp(&dir)?];
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(Error::InvalidPath);
        };
        let name_c = component(name)?;
        let before = stamp_at(dir.as_raw_fd(), &name_c)?;
        if !before.directory() {
            return Err(Error::UnsafePath);
        }
        let child = open_child_directory(&dir, &name_c)?;
        let after = stamp(&child)?;
        if before != after || stamp_at(dir.as_raw_fd(), &name_c)? != after {
            return Err(Error::Changed);
        }
        exact.push(name);
        chain.push(after);
        dir = child;
    }
    if exact.as_os_str() != path.as_os_str()
        || exact.as_os_str().as_bytes().len() > 4096
        || chain.len() < 3
    {
        return Err(Error::InvalidPath);
    }
    Ok((dir, chain))
}

// Native account policy, not an environment-derived or renderer authority.
// This first slice accepts the ordinary /Users/<account> APFS home and the
// default local Pixh application path only. No other volume, network home,
// symlinked layout, application data, or broad standard home root.
fn native_home() -> Result<(libc::uid_t, PathBuf), Error> {
    // SAFETY: getter calls have no pointer arguments.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 || uid != unsafe { libc::getuid() } {
        return Err(Error::UnsafePath);
    }
    let mut passwd = MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = [0u8; 16384];
    let mut result = std::ptr::null_mut();
    // SAFETY: typed passwd and bounded writable buffer live through the
    // call, and the returned string is checked against this exact buffer.
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            passwd.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result != passwd.as_mut_ptr() {
        return Err(Error::Unavailable);
    }
    // SAFETY: successful lookup returned the initialized caller structure.
    let passwd = unsafe { passwd.assume_init() };
    if passwd.pw_uid != uid {
        return Err(Error::UnsafePath);
    }
    let offset = (passwd.pw_dir as usize)
        .checked_sub(buffer.as_ptr() as usize)
        .ok_or(Error::Unavailable)?;
    let bytes = buffer.get(offset..).ok_or(Error::Unavailable)?;
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(Error::Unavailable)?;
    let home = PathBuf::from(OsStr::from_bytes(&bytes[..end]));
    let mut parts = home.components();
    if parts.next() != Some(Component::RootDir)
        || parts.next() != Some(Component::Normal(OsStr::new("Users")))
    {
        return Err(Error::UnsafePath);
    }
    let Some(Component::Normal(name)) = parts.next() else {
        return Err(Error::UnsafePath);
    };
    if parts.next().is_some()
        || !name.to_str().is_some_and(valid_component)
        || Path::new("/Users").join(name).as_os_str() != home.as_os_str()
    {
        return Err(Error::UnsafePath);
    }
    Ok((uid, home))
}

const PRIVATE_HOME_DIRS: &[&str] = &["Library", "Applications"];
const BROAD_HOME_DIRS: &[&str] = &[
    "Desktop",
    "Documents",
    "Downloads",
    "Movies",
    "Music",
    "Pictures",
    "Public",
];

fn protected_components(home: &Path, selected: &Path) -> Result<Vec<String>, Error> {
    let path = selected.strip_prefix(home).map_err(|_| Error::UnsafePath)?;
    let mut exact = home.to_owned();
    let mut components = Vec::new();
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Err(Error::UnsafePath);
        };
        let name = name.to_str().ok_or(Error::InvalidPath)?;
        if !valid_component(name) {
            return Err(Error::UnsafePath);
        }
        exact.push(name);
        components.push(name.to_owned());
    }
    if exact.as_os_str() != selected.as_os_str() || components.is_empty() {
        return Err(Error::UnsafePath);
    }
    validate_relative(&components, false)?;
    let first = &components[0];
    if PRIVATE_HOME_DIRS
        .iter()
        .any(|name| first.eq_ignore_ascii_case(name))
        || (components.len() == 1
            && BROAD_HOME_DIRS
                .iter()
                .any(|name| first.eq_ignore_ascii_case(name)))
    {
        return Err(Error::UnsafePath);
    }
    Ok(components)
}

/// Trusted OS policy for the non-default native Darwin core. Normal Mac
/// application startup does not instantiate it or expose a renderer grant.
pub struct DarwinProtectedRootPolicy {
    home_path: PathBuf,
    app_path: PathBuf,
    home: File,
    app: File,
    home_identity: Stamp,
    app_identity: Stamp,
    volume: LocalMount,
    uid: libc::uid_t,
}

impl DarwinProtectedRootPolicy {
    /// Kernel entropy only; no renderer or predictable fallback. Half the
    /// positive u64 range remains available for checked monotonic IDs.
    pub fn session_seed() -> Result<u64, Error> {
        let mut bytes = [0u8; 8];
        // SAFETY: caller-owned writable buffer within getentropy's bound.
        if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
            return Err(Error::Unavailable);
        }
        let seed = u64::from_ne_bytes(bytes) & (u64::MAX >> 1);
        if seed == 0 {
            return Err(Error::Unavailable);
        }
        Ok(seed)
    }

    pub fn available(&self) -> bool {
        self.check().is_ok()
    }

    /// Native host only, after its actual app-local profile exists. The
    /// account comes from getpwuid_r, not HOME or renderer input.
    pub fn current_user(app_root: &Path) -> Result<Self, Error> {
        let (uid, home) = native_home()?;
        Self::from_paths(home, app_root.to_owned(), uid)
    }

    // Tests inject only an owned scratch home, never a real user account.
    fn from_paths(home_path: PathBuf, app_path: PathBuf, uid: libc::uid_t) -> Result<Self, Error> {
        if uid == 0
            || app_path.as_os_str()
                != home_path
                    .join("Library/Application Support/com.ojbkxc.pixh")
                    .as_os_str()
        {
            return Err(Error::UnsafePath);
        }
        let (home, _) = open_absolute_root(&home_path)?;
        let (app, _) = open_absolute_root(&app_path)?;
        let home_identity = stamp(&home)?;
        let app_identity = stamp(&app)?;
        if !home_identity.directory()
            || !app_identity.directory()
            || home_identity.uid != uid
            || app_identity.uid != uid
            || home_identity.mode & 0o022 != 0
            || app_identity.mode & 0o022 != 0
            || app_identity.dev != home_identity.dev
        {
            return Err(Error::UnsafePath);
        }
        let volume = local_mount(&home)?;
        if local_mount(&app)? != volume {
            return Err(Error::UnsafePath);
        }
        let policy = Self {
            home_path,
            app_path,
            home,
            app,
            home_identity,
            app_identity,
            volume,
            uid,
        };
        policy.check()?;
        Ok(policy)
    }

    fn account_directory(&self, file: &File, value: Stamp) -> Result<(), Error> {
        if !value.directory()
            || value.uid != self.uid
            || value.mode & 0o022 != 0
            || value.dev != self.home_identity.dev
            || local_mount(file)? != self.volume
        {
            return Err(Error::UnsafePath);
        }
        Ok(())
    }

    fn check(&self) -> Result<(), Error> {
        let (home_now, _) = open_absolute_root(&self.home_path)?;
        let (app_now, _) = open_absolute_root(&self.app_path)?;
        for (held, current, identity) in [
            (&self.home, &home_now, self.home_identity),
            (&self.app, &app_now, self.app_identity),
        ] {
            let before = stamp(held)?;
            let now = stamp(current)?;
            self.account_directory(held, before)?;
            self.account_directory(current, now)?;
            if !identity.same_identity(before) || before != now {
                return Err(Error::Changed);
            }
        }
        Ok(())
    }

    // Compare actual first-level identities too: APFS may be case insensitive
    // or normalize a spelling, so the lexical protected names alone are not
    // a sufficient deny predicate. Never inspect contents of those folders.
    fn reject_protected_first(&self, selected: Stamp, entire_first: bool) -> Result<(), Error> {
        for protected in PRIVATE_HOME_DIRS
            .iter()
            .chain(BROAD_HOME_DIRS.iter().filter(|_| entire_first))
        {
            let name = component(OsStr::new(protected))?;
            match stamp_at(self.home.as_raw_fd(), &name) {
                Ok(value) if value.ino == selected.ino && value.dev == selected.dev => {
                    return Err(Error::UnsafePath);
                }
                Ok(_) | Err(Error::Changed) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn open_selection(&self, selected: &Path) -> Result<(File, Vec<Stamp>), Error> {
        let components = protected_components(&self.home_path, selected)?;
        self.check()?;
        let mut dir = open_child_directory(&self.home, &CString::new(".").expect("literal"))?;
        let home = stamp(&dir)?;
        if !self.home_identity.same_identity(home) {
            return Err(Error::Changed);
        }
        self.account_directory(&dir, home)?;
        for (index, value) in components.iter().enumerate() {
            let name = component(OsStr::new(value))?;
            let expected = stamp_at(dir.as_raw_fd(), &name)?;
            if !expected.directory() || expected.dev != self.home_identity.dev {
                return Err(Error::UnsafePath);
            }
            if index == 0 {
                self.reject_protected_first(expected, components.len() == 1)?;
            }
            let child = open_child_directory(&dir, &name)?;
            let actual = stamp(&child)?;
            self.account_directory(&child, actual)?;
            if expected != actual || stamp_at(dir.as_raw_fd(), &name)? != actual {
                return Err(Error::Changed);
            }
            dir = child;
        }
        // Verify the absolute pathname still resolves to the exact directory
        // already held beneath the account handle, not a stale rename/alias.
        let (absolute, identities) = open_absolute_root(selected)?;
        let selected_meta = stamp(&dir)?;
        if stamp(&absolute)? != selected_meta {
            return Err(Error::Changed);
        }
        self.account_directory(&absolute, selected_meta)?;
        self.check()?;
        Ok((dir, identities))
    }
}

/// Native folder selection is a candidate, not approval. No operations or
/// root pathname are exposed to a renderer. The trusted native host must
/// only construct it from a real local OS picker, show its separate human
/// approval, then revalidate the exact selected workspace before admission.
pub struct DarwinProjectCandidate {
    binding: Binding,
    selected: CurrentWorkspace,
    root: Root,
}

impl DarwinProjectCandidate {
    pub fn from_native_selection(
        grant_id: u64,
        selected: CurrentWorkspace,
        path: &Path,
        policy: Arc<DarwinProtectedRootPolicy>,
    ) -> Result<Self, Error> {
        let binding = Binding::new(grant_id, selected)?;
        let root = Root::open_protected(path, policy)?;
        Ok(Self {
            binding,
            selected,
            root,
        })
    }

    /// Trusted native host method only, after actual affirmative OS
    /// consent. This type has no renderer-supplied confirmation boolean.
    /// Drop the candidate on denial, scope change or unknown outcome.
    pub fn approve_after_native_confirmation(
        self,
        current: CurrentWorkspace,
    ) -> Result<DarwinProjectGrant, Error> {
        if current != self.selected {
            return Err(Error::ScopeMismatch);
        }
        self.root.check_root()?;
        Ok(DarwinProjectGrant {
            binding: self.binding,
            approved: current,
            root: self.root,
        })
    }
}

/// Non-default Mac read-only core. Path-based byte opening is deliberately
/// absent: Darwin has no reviewed Linux O_PATH-style type-atomic reopen.
/// A future trusted native file chooser can supply an already-held regular
/// descriptor for explicit preview; never open a racing renderer path here.
/// No storage, provider request, tool execution or default product IPC.
pub struct DarwinProjectGrant {
    binding: Binding,
    approved: CurrentWorkspace,
    root: Root,
}

impl DarwinProjectGrant {
    /// Native metadata-only receipt observation; performs no directory
    /// enumeration and reads no file content.
    pub fn revalidate(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
    ) -> Result<(), Error> {
        self.binding.check(selected, request)?;
        self.root.check_root()
    }

    pub fn list(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
        components: &[String],
    ) -> Result<DirectoryListing, Error> {
        self.binding.check(selected, request)?;
        self.root.list_with_observation(components, || {})
    }

    /// The descriptor must already be owned by the trusted local native
    /// host, never from a renderer number/path. Core independently binds
    /// the actual regular inode to the exact scoped path and rechecks after
    /// the bounded read. No ordinary Mac path-only read is offered.
    pub fn read_held_text(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
        components: &[String],
        held: &File,
    ) -> Result<TextFile, Error> {
        self.binding.check(selected, request)?;
        self.root.read_held_regular(components, held, || {})
    }
}

/// Native-only metadata receipt. No absolute path or file data; the ordinary
/// Mac metadata product intentionally has no file-content command.
#[derive(Debug, PartialEq, Eq)]
pub struct DarwinMetadataDescriptor {
    pub grant_id: u64,
    pub scope: CurrentWorkspace,
    pub display_name: String,
    pub can_read_text: bool,
}

/// A volatile, one-active-grant session. The actual native host serializes
/// access, supplies authoritative selected scope and checks closing/origin
/// before and after operations. No actor, persistence, renderer constructor,
/// or synthetic user choice is exposed. Owns the actual retained root FD.
pub struct DarwinMetadataSession {
    active: Option<DarwinProjectGrant>,
    pending: Option<u64>,
    next: Option<u64>,
}

impl DarwinMetadataSession {
    pub fn new() -> Result<Self, Error> {
        Ok(Self::from_seed(DarwinProtectedRootPolicy::session_seed()?))
    }

    fn from_seed(seed: u64) -> Self {
        Self {
            active: None,
            pending: None,
            next: Some(seed),
        }
    }

    pub fn reserve(&mut self) -> Result<u64, Error> {
        if self.pending.is_some() {
            return Err(Error::Unavailable);
        }
        let id = self.next.take().ok_or(Error::Unavailable)?;
        if id == 0 {
            return Err(Error::Unavailable);
        }
        self.next = id.checked_add(1);
        self.pending = Some(id);
        Ok(id)
    }

    /// Cancel only the exact pending native choice. The ID is not recycled
    /// and a previously approved active folder remains unchanged.
    pub fn abandon(&mut self, id: u64) -> Result<(), Error> {
        if self.pending != Some(id) {
            return Err(Error::ScopeMismatch);
        }
        self.pending = None;
        Ok(())
    }

    fn access(grant: &DarwinProjectGrant, scope: CurrentWorkspace) -> AccessRequest {
        AccessRequest {
            grant_id: grant.binding.grant_id,
            workspace_id: scope.workspace_id,
            workspace_epoch: scope.workspace_epoch,
            expected_revision: scope.revision,
        }
    }

    fn descriptor(
        grant: &DarwinProjectGrant,
        scope: CurrentWorkspace,
    ) -> Result<DarwinMetadataDescriptor, Error> {
        let name = grant
            .root
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| valid_component(name))
            .ok_or(Error::InvalidPath)?;
        Ok(DarwinMetadataDescriptor {
            grant_id: grant.binding.grant_id,
            scope,
            display_name: name.to_owned(),
            can_read_text: false,
        })
    }

    /// Install the actual native-confirmed, consumed grant only for the
    /// exact reservation and acquisition revision. The final native guard
    /// checks live authoritative scope/origin/closing after filesystem
    /// revalidation and before replacing the previous active descriptor.
    /// Failure consumes the reservation but preserves prior active ownership.
    pub fn install(
        &mut self,
        id: u64,
        grant: DarwinProjectGrant,
        scope: CurrentWorkspace,
        final_native_guard: impl FnOnce() -> Result<(), Error>,
    ) -> Result<DarwinMetadataDescriptor, Error> {
        self.abandon(id)?;
        if grant.binding.grant_id != id || grant.approved != scope {
            return Err(Error::ScopeMismatch);
        }
        grant.revalidate(scope, Self::access(&grant, scope))?;
        let descriptor = Self::descriptor(&grant, scope)?;
        final_native_guard()?;
        self.active = Some(grant);
        Ok(descriptor)
    }

    pub fn current(
        &self,
        scope: CurrentWorkspace,
    ) -> Result<Option<DarwinMetadataDescriptor>, Error> {
        let Some(grant) = self.active.as_ref().filter(|grant| {
            grant.binding.workspace_id == scope.workspace_id
                && grant.binding.workspace_epoch == scope.workspace_epoch
        }) else {
            return Ok(None);
        };
        grant.revalidate(scope, Self::access(grant, scope))?;
        Self::descriptor(grant, scope).map(Some)
    }

    fn active(
        &self,
        scope: CurrentWorkspace,
        request: AccessRequest,
    ) -> Result<&DarwinProjectGrant, Error> {
        let grant = self.active.as_ref().ok_or(Error::ScopeMismatch)?;
        grant.binding.check(scope, request)?;
        Ok(grant)
    }

    pub fn list(
        &self,
        scope: CurrentWorkspace,
        request: AccessRequest,
        components: &[String],
    ) -> Result<DirectoryListing, Error> {
        self.active(scope, request)?
            .list(scope, request, components)
    }

    /// Revoke actual retained descriptor without touching the folder: a
    /// rename/replacement never prevents revoking the original authority.
    pub fn revoke(
        &mut self,
        scope: CurrentWorkspace,
        request: AccessRequest,
        final_native_guard: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.active(scope, request)?;
        final_native_guard()?;
        drop(self.active.take());
        Ok(())
    }

    /// Drop the actual handle and permanently disable this volatile session.
    pub fn close(&mut self) {
        self.pending = None;
        self.next = None;
        drop(self.active.take());
    }
}

struct Root {
    path: PathBuf,
    retained: File,
    identities: Vec<Stamp>,
    volume: LocalMount,
    device: libc::dev_t,
    uid: libc::uid_t,
    policy: Option<Arc<DarwinProtectedRootPolicy>>,
}

impl Root {
    #[cfg(test)]
    fn open_fixture(path: &Path) -> Result<Self, Error> {
        // SAFETY: geteuid has no side effects or pointers.
        let uid = unsafe { libc::geteuid() };
        let (retained, identities) = open_absolute_root(path)?;
        let root = *identities.last().ok_or(Error::InvalidPath)?;
        if uid == 0 || root.uid != uid || root.mode & 0o077 != 0 {
            return Err(Error::UnsafePath);
        }
        let volume = local_mount(&retained)?;
        Ok(Self {
            path: path.to_owned(),
            retained,
            identities,
            volume,
            device: root.dev,
            uid,
            policy: None,
        })
    }

    fn open_protected(path: &Path, policy: Arc<DarwinProtectedRootPolicy>) -> Result<Self, Error> {
        let (retained, identities) = policy.open_selection(path)?;
        let root = *identities.last().ok_or(Error::InvalidPath)?;
        policy.account_directory(&retained, root)?;
        let volume = local_mount(&retained)?;
        Ok(Self {
            path: path.to_owned(),
            retained,
            identities,
            volume,
            device: root.dev,
            uid: policy.uid,
            policy: Some(policy),
        })
    }

    fn check_volume(&self, file: &File, observed: Stamp) -> Result<(), Error> {
        if observed.dev != self.device || observed.uid != self.uid || observed.mode & 0o022 != 0 {
            return Err(Error::UnsafePath);
        }
        if local_mount(file)? != self.volume {
            return Err(Error::UnsafePath);
        }
        Ok(())
    }

    fn check_root(&self) -> Result<(), Error> {
        let (current, chain) = match &self.policy {
            Some(policy) => policy.open_selection(&self.path)?,
            None => open_absolute_root(&self.path)?,
        };
        let retained = stamp(&self.retained)?;
        let expected = self.identities.last().ok_or(Error::InvalidPath)?;
        let resolved = stamp(&current)?;
        self.check_volume(&current, resolved)?;
        self.check_volume(&self.retained, retained)?;
        if !expected.same_identity(retained)
            || !retained.same_identity(resolved)
            || chain.len() != self.identities.len()
            || !chain
                .iter()
                .zip(&self.identities)
                .all(|(a, b)| a.same_identity(*b))
            || retained != resolved
        {
            return Err(Error::Changed);
        }
        Ok(())
    }

    // Open every directory against the previous retained directory, verifying
    // pre/post name metadata matches the actual fd; no user path is reopened
    // for file data. Full chain stamps are re-read after an operation.
    fn directory(&self, components: &[String]) -> Result<(File, Vec<Stamp>), Error> {
        validate_relative(components, true)?;
        self.check_root()?;
        let mut dir = open_child_directory(&self.retained, &CString::new(".").expect("literal"))?;
        let mut chain = vec![stamp(&dir)?];
        self.check_volume(&dir, chain[0])?;
        for value in components {
            let name = component(OsStr::new(value))?;
            let expected = stamp_at(dir.as_raw_fd(), &name)?;
            if !expected.directory() || expected.dev != self.device {
                return Err(Error::UnsafePath);
            }
            let child = open_child_directory(&dir, &name)?;
            let actual = stamp(&child)?;
            self.check_volume(&child, actual)?;
            if expected != actual || stamp_at(dir.as_raw_fd(), &name)? != actual {
                return Err(Error::Changed);
            }
            chain.push(actual);
            dir = child;
        }
        Ok((dir, chain))
    }

    fn verify_directory(
        &self,
        path: &[String],
        retained: &File,
        before: &[Stamp],
    ) -> Result<(), Error> {
        let (new, chain) = self.directory(path)?;
        if chain != before || stamp(retained)? != stamp(&new)? {
            return Err(Error::Changed);
        }
        Ok(())
    }

    fn list_with_observation(
        &self,
        path: &[String],
        after_read: impl FnOnce(),
    ) -> Result<DirectoryListing, Error> {
        let (dir, chain) = self.directory(path)?;
        let scan = open_child_directory(&dir, &CString::new(".").expect("literal"))?;
        if stamp(&scan)? != *chain.last().ok_or(Error::Changed)? {
            return Err(Error::Changed);
        }
        let cursor = Directory::new(scan)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut included = Vec::new();
        let mut excluded = 0;
        let mut scanned = 0;
        while let Some((raw, ino)) = cursor.next()? {
            if raw == b"." || raw == b".." {
                continue;
            }
            scanned += 1;
            if scanned > MAX_SCAN_ENTRIES {
                return Err(Error::TooManyEntries);
            }
            if !seen.insert(raw.clone()) {
                return Err(Error::Changed);
            }
            let Ok(name) = std::str::from_utf8(&raw) else {
                excluded += 1;
                continue;
            };
            if !valid_component(name) {
                excluded += 1;
                continue;
            }
            let name_c = component(OsStr::new(name))?;
            let current = stamp_at(dir.as_raw_fd(), &name_c)?;
            if ino != current.ino {
                return Err(Error::Changed);
            }
            if current.dev != self.device || current.uid != self.uid || current.mode & 0o022 != 0 {
                excluded += 1;
                continue;
            }
            let (kind, bytes) = if current.directory() {
                let child = open_child_directory(&dir, &name_c)?;
                if stamp(&child)? != current {
                    return Err(Error::Changed);
                }
                self.check_volume(&child, current)?;
                (EntryKind::Directory, None)
            } else if current.regular() {
                (
                    EntryKind::File,
                    Some(u64::try_from(current.size).map_err(|_| Error::Changed)?),
                )
            } else {
                excluded += 1;
                continue;
            };
            if included.len() == MAX_LIST_ENTRIES {
                return Err(Error::TooManyEntries);
            }
            included.push((
                Entry {
                    name: name.to_owned(),
                    kind,
                    bytes,
                },
                current,
            ));
        }
        after_read();
        self.verify_directory(path, &dir, &chain)?;
        for (entry, observed) in &included {
            if stamp_at(dir.as_raw_fd(), &component(OsStr::new(&entry.name))?)? != *observed {
                return Err(Error::Changed);
            }
        }
        self.verify_directory(path, &dir, &chain)?;
        let mut entries: Vec<_> = included.into_iter().map(|(entry, _)| entry).collect();
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(DirectoryListing { entries, excluded })
    }

    // PRIVATELY test reads from an already retained regular descriptor. The
    // trusted test fixture opens/writes this descriptor before calling us.
    // Do not turn this into a path-based production open: type-at-open is
    // still unproven for an arbitrary racing file on Darwin.
    fn read_held_regular(
        &self,
        path: &[String],
        held: &File,
        after_read: impl FnOnce(),
    ) -> Result<TextFile, Error> {
        validate_relative(path, false)?;
        let (leaf, parent) = path.split_last().ok_or(Error::InvalidPath)?;
        let name = component(OsStr::new(leaf))?;
        let (dir, chain) = self.directory(parent)?;
        let expected = stamp_at(dir.as_raw_fd(), &name)?;
        let actual = stamp(held)?;
        if !actual.regular() || !expected.regular() {
            return Err(Error::NotTextFile);
        }
        self.check_volume(held, actual)?;
        if expected != actual {
            return Err(Error::Changed);
        }
        let size = usize::try_from(actual.size).map_err(|_| Error::TooLarge)?;
        if size > MAX_TEXT_BYTES {
            return Err(Error::TooLarge);
        }
        let mut bytes = vec![0; size];
        held.read_exact_at(&mut bytes, 0)
            .map_err(|_| Error::Changed)?;
        let mut extra = [0_u8; 1];
        if held
            .read_at(&mut extra, size as u64)
            .map_err(|_| Error::Changed)?
            != 0
        {
            return Err(Error::Changed);
        }
        after_read();
        self.verify_directory(parent, &dir, &chain)?;
        if stamp(held)? != actual || stamp_at(dir.as_raw_fd(), &name)? != expected {
            return Err(Error::Changed);
        }
        self.check_volume(held, actual)?;
        self.verify_directory(parent, &dir, &chain)?;
        if bytes.contains(&0) {
            return Err(Error::NonText);
        }
        let text = String::from_utf8(bytes).map_err(|_| Error::NonText)?;
        Ok(TextFile { bytes: size, text })
    }
}

struct Directory(NonNull<libc::DIR>);

impl Directory {
    fn new(file: File) -> Result<Self, Error> {
        let fd = file.into_raw_fd();
        // SAFETY: descriptor ownership is transferred to fdopendir on success.
        let ptr = unsafe { libc::fdopendir(fd) };
        if let Some(ptr) = NonNull::new(ptr) {
            Ok(Self(ptr))
        } else {
            let error = classify();
            // SAFETY: failed fdopendir did not acquire the descriptor.
            unsafe { libc::close(fd) };
            Err(error)
        }
    }

    fn next(&self) -> Result<Option<(Vec<u8>, libc::ino_t)>, Error> {
        // SAFETY: owned DIR, single-thread use. Clear thread-local errno to
        // distinguish end-of-stream from error. Copy the entry before next call.
        unsafe {
            *libc::__error() = 0;
            let entry = libc::readdir(self.0.as_ptr());
            if entry.is_null() {
                return if *libc::__error() == 0 {
                    Ok(None)
                } else {
                    Err(classify())
                };
            }
            let len = usize::from((*entry).d_namlen);
            let record = usize::from((*entry).d_reclen);
            let offset = std::mem::offset_of!(libc::dirent, d_name);
            // Darwin dirent records can be shorter than the declared array.
            // Never construct a reference to the entire fixed-size struct.
            if len == 0 || len >= 1024 || record < offset + len + 1 {
                return Err(Error::Changed);
            }
            let ptr = std::ptr::addr_of!((*entry).d_name).cast::<u8>();
            let name = std::slice::from_raw_parts(ptr, len + 1);
            if name[len] != 0 || name[..len].contains(&0) {
                return Err(Error::Changed);
            }
            Ok(Some((name[..len].to_vec(), (*entry).d_ino)))
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        // SAFETY: unique owned DIR, closed exactly once.
        unsafe { libc::closedir(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::Write,
        os::unix::fs::{DirBuilderExt, symlink},
        sync::{
            Mutex, MutexGuard,
            atomic::{AtomicU64, Ordering},
        },
        time::{SystemTime, UNIX_EPOCH},
    };

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);
    // Every fixture shares a real temporary-parent directory. Production's
    // full pre/post ancestor stamps intentionally detect directory changes;
    // another test creating/removing its sibling can otherwise invalidate an
    // unrelated APFS operation. Serialize only fixture lifetime, not the
    // deliberate threaded in-fixture mutation proofs.
    static FIXTURE_SERIAL: Mutex<()> = Mutex::new(());

    fn reserve_fixture_id(sequence: &AtomicU64) -> Option<u64> {
        sequence
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .ok()
    }

    fn fixture_name(pid: u32, timestamp: u128) -> String {
        let sequence =
            reserve_fixture_id(&NEXT_FIXTURE).expect("private fixture sequence exhausted");
        format!("pixh-darwin-project-{pid}-{timestamp}-{sequence}")
    }

    struct Fixture {
        path: PathBuf,
        _serial: MutexGuard<'static, ()>,
    }
    impl Fixture {
        fn new() -> Self {
            let serial = FIXTURE_SERIAL.lock().expect("fixture lock poisoned");
            let path = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(fixture_name(
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos(),
                ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self {
                path,
                _serial: serial,
            }
        }
        fn directory(&self, name: &str) -> PathBuf {
            let path = self.path.join(name);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            path
        }
        fn regular(&self, name: &str, contents: &[u8]) -> File {
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.path.join(name))
                .unwrap();
            file.write_all(contents).unwrap();
            file.sync_all().unwrap();
            file
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Unique test fixture only; never cleaned by production code.
            fs::remove_dir_all(&self.path).unwrap();
        }
    }

    fn relative(value: &str) -> Vec<String> {
        value.split('/').map(str::to_owned).collect()
    }

    fn protected_fixture(fixture: &Fixture) -> (PathBuf, Arc<DarwinProtectedRootPolicy>) {
        let home = fixture.directory("home");
        fixture.directory("home/Library");
        fixture.directory("home/Library/Application Support");
        let app = fixture.directory("home/Library/Application Support/com.ojbkxc.pixh");
        fixture.directory("home/Projects");
        let selected = fixture.directory("home/Projects/sample");
        fixture.directory("home/Documents");
        fixture.directory("home/Applications");
        // SAFETY: current test account's uid, no real home lookup.
        let uid = unsafe { libc::geteuid() };
        let policy = Arc::new(DarwinProtectedRootPolicy::from_paths(home, app, uid).unwrap());
        (selected, policy)
    }

    fn selected(revision: u64) -> CurrentWorkspace {
        CurrentWorkspace {
            workspace_id: 1,
            workspace_epoch: 2,
            revision,
        }
    }

    fn scoped_request(revision: u64) -> AccessRequest {
        AccessRequest {
            grant_id: 41,
            workspace_id: 1,
            workspace_epoch: 2,
            expected_revision: revision,
        }
    }

    // Actual disposable APFS handles and exact test-only affirmation.
    // This verifies core state transitions, NOT a real picker or OS dialog.
    #[test]
    fn metadata_session_actual_grant_denial_stale_replacement_revoke_close() {
        let fixture = Fixture::new();
        let (path, policy) = protected_fixture(&fixture);
        let _held = fixture.regular("home/Projects/sample/note.txt", b"metadata only");
        let different = fixture.directory("home/Projects/other");
        let _other = fixture.regular("home/Projects/other/other.txt", b"other metadata");
        let make_grant = |id, scope, folder: &Path| {
            DarwinProjectCandidate::from_native_selection(id, scope, folder, policy.clone())
                .unwrap()
                .approve_after_native_confirmation(scope)
                .unwrap()
        };
        let mut session = DarwinMetadataSession::from_seed(41);
        let scope = selected(10);
        let first = session.reserve().unwrap();
        assert_eq!(first, 41);
        assert_eq!(session.reserve(), Err(Error::Unavailable));
        let receipt = session
            .install(first, make_grant(first, scope, &path), scope, || Ok(()))
            .unwrap();
        assert_eq!(receipt.display_name, "sample");
        assert!(!receipt.can_read_text);
        assert_eq!(receipt.scope, scope);
        assert_eq!(session.current(scope), Ok(Some(receipt)));
        let request = scoped_request(10);
        let listing = session.list(scope, request, &[]).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].name, "note.txt");
        assert_eq!(listing.entries[0].bytes, Some(13));
        assert_eq!(
            session.list(selected(11), request, &[]),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(
            session.current(CurrentWorkspace {
                workspace_epoch: 3,
                ..scope
            }),
            Ok(None)
        );

        // Picker canceled: no synthetic grant, no old descriptor change.
        let denied = session.reserve().unwrap();
        assert_eq!(denied, 42);
        session.abandon(denied).unwrap();
        assert_eq!(session.current(scope).unwrap().unwrap().grant_id, first);

        // Positive test-only choice becomes stale before local installation.
        let stale = session.reserve().unwrap();
        let stale_grant = make_grant(stale, scope, &different);
        assert_eq!(
            session.install(stale, stale_grant, scope, || Err(Error::ScopeMismatch)),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(session.current(scope).unwrap().unwrap().grant_id, first);
        let changed_revision = session.reserve().unwrap();
        assert_eq!(
            session.install(
                changed_revision,
                make_grant(changed_revision, scope, &different),
                selected(11),
                || panic!("stale grant advanced")
            ),
            Err(Error::ScopeMismatch)
        );

        // Only separately confirmed replacement displaces the old real FD.
        let replacement = session.reserve().unwrap();
        assert_eq!(replacement, 45);
        let receipt = session
            .install(
                replacement,
                make_grant(replacement, scope, &different),
                scope,
                || Ok(()),
            )
            .unwrap();
        assert_eq!(receipt.display_name, "other");
        assert_eq!(session.list(scope, request, &[]), Err(Error::ScopeMismatch));
        let exact = AccessRequest {
            grant_id: replacement,
            ..request
        };
        assert_eq!(
            session.list(scope, exact, &[]).unwrap().entries[0].name,
            "other.txt"
        );
        fs::rename(&different, fixture.path.join("home/Projects/former-other")).unwrap();
        fixture.directory("home/Projects/other");
        assert_eq!(session.current(scope), Err(Error::Changed));
        assert_eq!(session.list(scope, exact, &[]), Err(Error::Changed));
        // Moving root cannot prevent revoking actual retained authority.
        assert_eq!(
            session.revoke(scope, exact, || Err(Error::ScopeMismatch)),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(session.current(scope), Err(Error::Changed));
        session.revoke(scope, exact, || Ok(())).unwrap();
        assert_eq!(session.current(scope), Ok(None));
        assert_eq!(session.list(scope, exact, &[]), Err(Error::ScopeMismatch));
        let pending = session.reserve().unwrap();
        session.close();
        assert_eq!(session.abandon(pending), Err(Error::ScopeMismatch));
        assert_eq!(session.reserve(), Err(Error::Unavailable));
        assert_eq!(session.current(scope), Ok(None));
    }

    #[test]
    fn metadata_session_native_entropy_and_checked_id_exhaustion() {
        let mut kernel = DarwinMetadataSession::new().unwrap();
        let seed = kernel.reserve().unwrap();
        assert!((1..=(u64::MAX >> 1)).contains(&seed));
        kernel.close();
        assert_eq!(kernel.reserve(), Err(Error::Unavailable));
        let mut exhausted = DarwinMetadataSession::from_seed(u64::MAX - 1);
        assert_eq!(exhausted.reserve(), Ok(u64::MAX - 1));
        assert_eq!(exhausted.abandon(u64::MAX), Err(Error::ScopeMismatch));
        exhausted.abandon(u64::MAX - 1).unwrap();
        assert_eq!(exhausted.reserve(), Ok(u64::MAX));
        exhausted.abandon(u64::MAX).unwrap();
        assert_eq!(exhausted.reserve(), Err(Error::Unavailable));
    }

    #[test]
    fn protected_native_candidate_exact_scope_and_held_preview() {
        let fixture = Fixture::new();
        let (path, policy) = protected_fixture(&fixture);
        let held = fixture.regular("home/Projects/sample/note.txt", b"native fixture");
        let wrong = fixture.regular("home/Projects/sample/other.txt", b"other");
        let candidate =
            DarwinProjectCandidate::from_native_selection(41, selected(10), &path, policy.clone())
                .unwrap();
        // No renderer operation exists on Candidate. Native approval must
        // still read the same selected scope and revision.
        assert!(matches!(
            candidate.approve_after_native_confirmation(selected(11)),
            Err(Error::ScopeMismatch)
        ));
        let grant = DarwinProjectCandidate::from_native_selection(41, selected(10), &path, policy)
            .unwrap()
            .approve_after_native_confirmation(selected(10))
            .unwrap();
        assert_eq!(grant.revalidate(selected(10), scoped_request(10)), Ok(()));
        assert_eq!(
            grant.revalidate(selected(11), scoped_request(10)),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(
            grant
                .list(selected(10), scoped_request(10), &[])
                .unwrap()
                .entries
                .len(),
            2
        );
        assert_eq!(
            grant
                .read_held_text(
                    selected(11),
                    scoped_request(11),
                    &relative("note.txt"),
                    &held
                )
                .unwrap()
                .text,
            "native fixture"
        );
        assert_eq!(
            grant.read_held_text(
                selected(11),
                scoped_request(11),
                &relative("note.txt"),
                &wrong
            ),
            Err(Error::Changed)
        );
        assert_eq!(
            grant.list(selected(11), scoped_request(10), &[]),
            Err(Error::ScopeMismatch)
        );
        let mut foreign = scoped_request(11);
        foreign.workspace_epoch = 3;
        assert_eq!(
            grant.list(selected(11), foreign, &[]),
            Err(Error::ScopeMismatch)
        );
        let renamed = fixture.path.join("home/Projects/former");
        fs::rename(&path, &renamed).unwrap();
        fixture.directory("home/Projects/sample");
        assert_eq!(
            grant.list(selected(11), scoped_request(11), &[]),
            Err(Error::Changed)
        );
    }

    #[test]
    fn protected_candidate_refuses_broad_home_application_and_unsafe_roots() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let (path, policy) = protected_fixture(&fixture);
        let outside = fixture.directory("outside");
        let writable = fixture.directory("home/Projects/writable");
        fs::set_permissions(&writable, fs::Permissions::from_mode(0o777)).unwrap();
        symlink("sample", fixture.path.join("home/Projects/alias")).unwrap();
        for forbidden in [
            fixture.path.join("home"),
            fixture.path.join("home/Documents"),
            fixture.path.join("home/Library"),
            fixture
                .path
                .join("home/Library/Application Support/com.ojbkxc.pixh"),
            fixture.path.join("home/Applications"),
            fixture.path.join("home/Projects/alias"),
            outside,
            writable,
        ] {
            assert!(
                DarwinProjectCandidate::from_native_selection(
                    41,
                    selected(10),
                    &forbidden,
                    policy.clone(),
                )
                .is_err()
            );
        }
        // Retained candidate cannot be approved when its path moved between
        // selection and the human decision. Actual scratch files only.
        let candidate =
            DarwinProjectCandidate::from_native_selection(41, selected(10), &path, policy).unwrap();
        fs::rename(&path, fixture.path.join("home/Projects/former")).unwrap();
        fixture.directory("home/Projects/sample");
        assert!(matches!(
            candidate.approve_after_native_confirmation(selected(10)),
            Err(Error::Changed)
        ));
    }

    #[test]
    fn fixture_names_are_unique_at_identical_timestamp_and_refuse_counter_wrap() {
        let names = std::thread::scope(|scope| {
            (0..8)
                .map(|_| scope.spawn(|| fixture_name(123, 456)))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|join| join.join().unwrap())
                .collect::<std::collections::BTreeSet<_>>()
        });
        assert_eq!(names.len(), 8);
        assert!(
            names
                .iter()
                .all(|name| name.starts_with("pixh-darwin-project-123-456-"))
        );
        let saturated = AtomicU64::new(u64::MAX - 1);
        assert_eq!(reserve_fixture_id(&saturated), Some(u64::MAX - 1));
        assert_eq!(reserve_fixture_id(&saturated), None);
        assert_eq!(saturated.load(Ordering::Relaxed), u64::MAX);
    }

    #[test]
    fn fixture_lifetime_holds_parent_serialization_through_cleanup() {
        let fixture = Fixture::new();
        let old = fixture.path.clone();
        assert!(matches!(
            FIXTURE_SERIAL.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        drop(fixture);
        assert!(!old.exists());
        let next = Fixture::new();
        assert_ne!(next.path, old);
    }

    #[test]
    fn actual_apfs_list_and_held_regular_only() {
        let fixture = Fixture::new();
        fixture.directory("folder");
        let held = fixture.regular("note.txt", b"Pixh fixture");
        fixture.regular(".hidden", b"excluded");
        fixture.regular("hard.txt", b"linked");
        fs::hard_link(
            fixture.path.join("hard.txt"),
            fixture.path.join("alias.txt"),
        )
        .unwrap();
        symlink("note.txt", fixture.path.join("link.txt")).unwrap();
        symlink("folder", fixture.path.join("linkdir")).unwrap();
        let fifo = CString::new(fixture.path.join("fifo").as_os_str().as_bytes()).unwrap();
        // SAFETY: unique new path inside the owned fixture; no FIFO is opened.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let root = Root::open_fixture(&fixture.path).unwrap();
        let listing = root.list_with_observation(&[], || {}).unwrap();
        assert_eq!(
            listing
                .entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["folder", "note.txt"]
        );
        assert_eq!(listing.excluded, 6);
        assert_eq!(
            root.read_held_regular(&relative("note.txt"), &held, || {})
                .unwrap()
                .text,
            "Pixh fixture"
        );
        assert!(
            root.list_with_observation(&relative("linkdir"), || {})
                .is_err()
        );
        assert!(
            root.read_held_regular(&relative("link.txt"), &held, || {})
                .is_err()
        );
        assert!(
            root.read_held_regular(&relative("../note.txt"), &held, || {})
                .is_err()
        );
        assert!(
            root.read_held_regular(&relative("hard.txt"), &held, || {})
                .is_err()
        );
    }

    #[test]
    fn rejects_wrong_held_file_and_bounded_text() {
        let fixture = Fixture::new();
        let first = fixture.regular("first.txt", b"first");
        let other = fixture.regular("second.txt", b"second");
        let nontext = fixture.regular("binary.txt", b"\0");
        let large = fixture.regular("large.txt", &vec![b'x'; MAX_TEXT_BYTES + 1]);
        let root = Root::open_fixture(&fixture.path).unwrap();
        assert_eq!(
            root.read_held_regular(&relative("first.txt"), &other, || {}),
            Err(Error::Changed)
        );
        assert_eq!(
            root.read_held_regular(&relative("binary.txt"), &nontext, || {}),
            Err(Error::NonText)
        );
        assert_eq!(
            root.read_held_regular(&relative("large.txt"), &large, || {}),
            Err(Error::TooLarge)
        );
        assert!(
            root.read_held_regular(&relative("first.txt"), &first, || {})
                .is_ok()
        );
        // Pure guard check, not a claim of mounting or opening another volume.
        let mut foreign = stamp(&first).unwrap();
        foreign.dev = foreign.dev.wrapping_add(1);
        assert_eq!(root.check_volume(&first, foreign), Err(Error::UnsafePath));
    }

    #[test]
    fn rejects_replaced_root_and_child_and_concurrent_mutation() {
        let fixture = Fixture::new();
        let selected = fixture.directory("selected");
        let root = Root::open_fixture(&selected).unwrap();
        fs::rename(&selected, fixture.path.join("former")).unwrap();
        fixture.directory("selected");
        assert_eq!(root.list_with_observation(&[], || {}), Err(Error::Changed));
        let root = Root::open_fixture(&fixture.path).unwrap();
        fixture.directory("branch");
        let file = fixture.regular("branch/note.txt", b"old");
        let change = fixture.path.join("branch/note.txt");
        assert_eq!(
            root.read_held_regular(&relative("branch/note.txt"), &file, || {
                std::thread::spawn(move || fs::write(change, b"updated").unwrap())
                    .join()
                    .unwrap();
            }),
            Err(Error::Changed)
        );
        let branch = fixture.path.join("branch");
        let former = fixture.path.join("moved");
        assert_eq!(
            root.list_with_observation(&relative("branch"), || {
                std::thread::spawn(move || {
                    fs::rename(&branch, former).unwrap();
                    fs::DirBuilder::new().mode(0o700).create(&branch).unwrap();
                })
                .join()
                .unwrap();
            }),
            Err(Error::Changed)
        );
    }
}
