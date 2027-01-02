//! Linux-only handle-relative containment. Every path operation uses openat2
//! resolution against an owned directory descriptor, with NO_XDEV for project
//! descendants (including bind mounts), no magiclinks and no symlinks.
use super::{
    DirectoryListing, Entry, EntryKind, Error, MAX_LIST_ENTRIES, MAX_PATH_BYTES,
    MAX_PATH_COMPONENTS, MAX_SCAN_ENTRIES, MAX_TEXT_BYTES, TextFile,
    search::{MAX_SEARCH_FILES, SearchMatch, SearchQuery, SearchReport, find_matches_in_text},
    valid_component,
};
use std::{
    ffi::CString,
    fs::{File, Metadata},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
    ptr::NonNull,
};

#[cfg(all(test, feature = "live-grant-observation"))]
std::thread_local! {
    static DATA_OPEN_ATTEMPTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "private-linux-project-read-fixture")]
pub(super) mod owned_read_fixture;

const NO_XDEV: u64 = 0x01;
const NO_MAGICLINKS: u64 = 0x02;
const NO_SYMLINKS: u64 = 0x04;
const BENEATH: u64 = 0x08;
const ROOT_RESOLVE: u64 = BENEATH | NO_MAGICLINKS | NO_SYMLINKS;
const CHILD_RESOLVE: u64 = ROOT_RESOLVE | NO_XDEV;
const PATH_FLAGS: i32 = libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW;
const DIR_FLAGS: i32 = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW;

// Linux UAPI <linux/openat2.h>, three aligned u64 fields. Only mode=0,
// no creation/write flags. Kernel must support these exact resolution flags.
#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

fn classify(error: io::Error) -> Error {
    match error.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP) => Error::UnsupportedPlatform,
        Some(libc::EXDEV | libc::ELOOP) => Error::UnsafePath,
        Some(libc::ENOENT | libc::ESTALE | libc::EAGAIN) => Error::Changed,
        Some(libc::ENOTDIR) => Error::NotDirectory,
        _ => Error::Unavailable,
    }
}

fn open_relative(dir: &File, path: &CString, flags: i32, resolve: u64) -> Result<File, Error> {
    open_relative_fd(dir.as_raw_fd(), path, flags, resolve)
}

fn open_relative_fd(dir: i32, path: &CString, flags: i32, resolve: u64) -> Result<File, Error> {
    let how = OpenHow {
        flags: flags as u64,
        mode: 0,
        resolve,
    };
    // SAFETY: live owned directory fd; path has no interior NUL; the UAPI
    // structure is immutable and has the exact ABI size. Success is a fresh
    // owned descriptor, not a borrowed descriptor or caller-controlled path.
    let result = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir,
            path.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if result < 0 {
        return Err(classify(io::Error::last_os_error()));
    }
    let fd = i32::try_from(result).map_err(|_| Error::Unavailable)?;
    // SAFETY: successful openat2 returns ownership of the fresh file descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn relative_name(components: &[String]) -> Result<CString, Error> {
    let value = if components.is_empty() {
        ".".into()
    } else {
        components.join("/")
    };
    CString::new(value).map_err(|_| Error::InvalidPath)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    nlink: u64,
    len: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}

impl Stamp {
    fn from(metadata: &Metadata) -> Self {
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            mode: metadata.mode(),
            uid: metadata.uid(),
            gid: metadata.gid(),
            nlink: metadata.nlink(),
            len: metadata.len(),
            mtime: metadata.mtime(),
            mtime_ns: metadata.mtime_nsec(),
            ctime: metadata.ctime(),
            ctime_ns: metadata.ctime_nsec(),
        }
    }

    fn same_identity(self, other: Self) -> bool {
        self.dev == other.dev
            && self.ino == other.ino
            && self.mode == other.mode
            && self.uid == other.uid
            && self.gid == other.gid
    }
}

fn metadata(file: &File) -> Result<Metadata, Error> {
    file.metadata().map_err(classify)
}

/// The native picker authorizes the actual chosen volume; cross-volume
/// traversal is allowed only while opening that chosen root itself, never
/// below it. Reject lexical ambiguity and symlinks in any root component.
fn root_relative(path: &Path) -> Result<CString, Error> {
    let mut exact = PathBuf::from("/");
    let mut relative = PathBuf::new();
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return Err(Error::InvalidPath);
    }
    let mut count = 0;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(Error::InvalidPath);
        };
        let utf8 = name.to_str().ok_or(Error::InvalidPath)?;
        if !valid_component(utf8) {
            return Err(Error::InvalidPath);
        }
        if count == 0
            && matches!(
                utf8,
                "proc" | "sys" | "dev" | "run" | "etc" | "boot" | "root"
            )
        {
            return Err(Error::UnsafePath);
        }
        count += 1;
        exact.push(name);
        relative.push(name);
    }
    if count < 2
        || exact.as_os_str() != path.as_os_str()
        || exact.as_os_str().as_bytes().len() > 4096
    {
        return Err(Error::InvalidPath);
    }
    CString::new(relative.as_os_str().as_bytes()).map_err(|_| Error::InvalidPath)
}

fn open_root(path: &Path) -> Result<File, Error> {
    let relative = root_relative(path)?;
    let filesystem = File::open("/").map_err(classify)?;
    let root = open_relative(
        &filesystem,
        &relative,
        PATH_FLAGS | libc::O_DIRECTORY,
        ROOT_RESOLVE,
    )?;
    if !metadata(&root)?.is_dir() {
        return Err(Error::NotDirectory);
    }
    Ok(root)
}

/// Native current-account policy for the first ordinary Linux chooser.
/// No environment-supplied home, mount aliases, broad home/system roots,
/// custom application profile locations, or group/world-writable projects.
/// A production host must retain this policy and never use the unrestricted
/// fixture-oriented ProjectGrant constructor for renderer-accessible grants.
pub struct ProtectedRootPolicy {
    anchor: File,
    anchor_path: PathBuf,
    home: PathBuf,
    app: PathBuf,
    home_id: Stamp,
    app_id: Stamp,
    uid: u32,
}

fn trusted_relative(anchor: &Path, path: &Path) -> Result<CString, Error> {
    let tail = path.strip_prefix(anchor).map_err(|_| Error::UnsafePath)?;
    let mut exact = anchor.to_owned();
    let mut relative = PathBuf::new();
    for component in tail.components() {
        let Component::Normal(name) = component else {
            return Err(Error::UnsafePath);
        };
        exact.push(name);
        relative.push(name);
    }
    if relative.as_os_str().is_empty()
        || exact.as_os_str() != path.as_os_str()
        || relative.as_os_str().as_bytes().len() > 4096
    {
        return Err(Error::UnsafePath);
    }
    CString::new(relative.as_os_str().as_bytes()).map_err(|_| Error::UnsafePath)
}

fn owned_directory(file: &File, uid: u32) -> Result<Stamp, Error> {
    let meta = metadata(file)?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
        return Err(Error::UnsafePath);
    }
    Ok(Stamp::from(&meta))
}

fn passwd_home() -> Result<(u32, PathBuf), Error> {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 || uid != unsafe { libc::getuid() } {
        return Err(Error::UnsafePath);
    }
    let mut passwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = [0u8; 16384];
    let mut result = std::ptr::null_mut();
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
    let passwd = unsafe { passwd.assume_init() };
    if passwd.pw_uid != uid {
        return Err(Error::UnsafePath);
    }
    // getpwuid_r returns strings in caller storage. Check the actual offset
    // and terminating byte before constructing a path from bounded bytes.
    let offset = (passwd.pw_dir as usize)
        .checked_sub(buffer.as_ptr() as usize)
        .ok_or(Error::Unavailable)?;
    let bytes = buffer.get(offset..).ok_or(Error::Unavailable)?;
    let end = bytes
        .iter()
        .position(|b| *b == 0)
        .ok_or(Error::Unavailable)?;
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(&bytes[..end]));
    let mut components = path.components();
    if components.next() != Some(Component::RootDir)
        || components.next() != Some(Component::Normal(std::ffi::OsStr::new("home")))
    {
        return Err(Error::UnsafePath);
    }
    let Some(Component::Normal(name)) = components.next() else {
        return Err(Error::UnsafePath);
    };
    if components.next().is_some()
        || !name.to_str().is_some_and(valid_component)
        || Path::new("/home").join(name).as_os_str() != path.as_os_str()
    {
        return Err(Error::UnsafePath);
    }
    Ok((uid, path))
}

impl ProtectedRootPolicy {
    /// Native kernel RNG for volatile grant IDs. Failure is unavailable; no
    /// environment-derived, predictable or renderer-provided fallback.
    pub fn session_seed() -> Result<u64, Error> {
        let mut bytes = [0u8; 8];
        let count = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
        if count != bytes.len() as isize {
            return Err(Error::Unavailable);
        }
        let seed = u64::from_ne_bytes(bytes) & (u64::MAX >> 1);
        if seed == 0 {
            return Err(Error::Unavailable);
        }
        Ok(seed)
    }

    pub fn available(&self) -> bool {
        self.check_profile().is_ok()
    }

    /// Construct only after the actual native HostProfile exists. Strict
    /// default-profile layout is intentional; XDG custom profiles, symlinked
    /// home/mounts and nonstandard layouts are unavailable in this first slice.
    pub fn current_user(app_root: &Path) -> Result<Self, Error> {
        let (uid, home) = passwd_home()?;
        let anchor = File::open("/").map_err(classify)?;
        let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::fstatfs(anchor.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
            return Err(Error::Unavailable);
        }
        let filesystem = unsafe { filesystem.assume_init() };
        // First slice covers ordinary local ext2/3/4, XFS and Btrfs only.
        // Network, userspace, overlay and unknown root filesystem types fail
        // closed; no claim of bounded local IO on an unverified root mount.
        if !matches!(filesystem.f_type as u64, 0xef53 | 0x58465342 | 0x9123683e) {
            return Err(Error::UnsupportedPlatform);
        }
        Self::from_paths(anchor, PathBuf::from("/"), home, app_root.to_owned(), uid)
    }

    // Private so the ordinary host cannot pass arbitrary home/anchor paths.
    // Tests use only their newly created owned scratch hierarchy.
    fn from_paths(
        anchor: File,
        anchor_path: PathBuf,
        home: PathBuf,
        app: PathBuf,
        uid: u32,
    ) -> Result<Self, Error> {
        if app.as_os_str() != home.join(".local/share/com.ojbkxc.pixh").as_os_str() {
            return Err(Error::UnsafePath);
        }
        let h = open_relative(
            &anchor,
            &trusted_relative(&anchor_path, &home)?,
            PATH_FLAGS | libc::O_DIRECTORY,
            CHILD_RESOLVE,
        )?;
        let home_id = owned_directory(&h, uid)?;
        let mut p = home.clone();
        let mut app_id = home_id;
        for part in [".local", "share", "com.ojbkxc.pixh"] {
            p.push(part);
            let handle = open_relative(
                &anchor,
                &trusted_relative(&anchor_path, &p)?,
                PATH_FLAGS | libc::O_DIRECTORY,
                CHILD_RESOLVE,
            )?;
            app_id = owned_directory(&handle, uid)?;
        }
        let policy = Self {
            anchor,
            anchor_path,
            home,
            app,
            home_id,
            app_id,
            uid,
        };
        policy.check_profile()?;
        Ok(policy)
    }

    fn open_exact(&self, path: &Path) -> Result<File, Error> {
        open_relative(
            &self.anchor,
            &trusted_relative(&self.anchor_path, path)?,
            PATH_FLAGS | libc::O_DIRECTORY,
            CHILD_RESOLVE,
        )
    }

    fn check_profile(&self) -> Result<(), Error> {
        let home = self.open_exact(&self.home)?;
        if !self
            .home_id
            .same_identity(owned_directory(&home, self.uid)?)
        {
            return Err(Error::Changed);
        }
        for prefix in [self.home.join(".local"), self.home.join(".local/share")] {
            owned_directory(&self.open_exact(&prefix)?, self.uid)?;
        }
        let app = self.open_exact(&self.app)?;
        if !self.app_id.same_identity(owned_directory(&app, self.uid)?) {
            return Err(Error::Changed);
        }
        Ok(())
    }

    fn open_selected(&self, path: &Path) -> Result<File, Error> {
        self.check_profile()?;
        let tail = path
            .strip_prefix(&self.home)
            .map_err(|_| Error::UnsafePath)?;
        if path.starts_with(&self.app) || self.app.starts_with(path) {
            return Err(Error::UnsafePath);
        }
        let mut exact = self.home.clone();
        let mut latest = None;
        for (i, component) in tail.components().enumerate() {
            let Component::Normal(name) = component else {
                return Err(Error::UnsafePath);
            };
            if i >= super::MAX_PATH_COMPONENTS || !name.to_str().is_some_and(valid_component) {
                return Err(Error::UnsafePath);
            }
            exact.push(name);
            let handle = self.open_exact(&exact)?;
            let id = owned_directory(&handle, self.uid)?;
            if id.same_identity(self.home_id) || id.same_identity(self.app_id) {
                return Err(Error::UnsafePath);
            }
            latest = Some(handle);
        }
        if exact.as_os_str() != path.as_os_str() {
            return Err(Error::UnsafePath);
        }
        let owned = latest.ok_or(Error::UnsafePath)?;
        self.check_profile()?;
        Ok(owned)
    }
}

pub(super) struct Root {
    selected_path: PathBuf,
    owned: File,
    identity: Stamp,
    policy: Option<std::sync::Arc<ProtectedRootPolicy>>,
}

impl Root {
    pub(super) fn open(path: &Path) -> Result<Self, Error> {
        let owned = open_root(path)?;
        let identity = Stamp::from(&metadata(&owned)?);
        let result = Self {
            selected_path: path.to_owned(),
            owned,
            identity,
            policy: None,
        };
        result.check_root()?;
        Ok(result)
    }

    pub(super) fn open_protected(
        path: &Path,
        policy: std::sync::Arc<ProtectedRootPolicy>,
    ) -> Result<Self, Error> {
        let owned = policy.open_selected(path)?;
        let identity = Stamp::from(&metadata(&owned)?);
        let root = Self {
            selected_path: path.to_owned(),
            owned,
            identity,
            policy: Some(policy),
        };
        root.check_root()?;
        Ok(root)
    }

    pub(super) fn check_root(&self) -> Result<(), Error> {
        let current = match &self.policy {
            Some(policy) => policy.open_selected(&self.selected_path),
            None => open_root(&self.selected_path),
        }
        .map_err(|error| {
            if error == Error::UnsupportedPlatform {
                error
            } else {
                Error::Changed
            }
        })?;
        if !self
            .identity
            .same_identity(Stamp::from(&metadata(&self.owned)?))
            || !self
                .identity
                .same_identity(Stamp::from(&metadata(&current)?))
        {
            return Err(Error::Changed);
        }
        Ok(())
    }

    /// Metadata-only verification of the held protected O_PATH directory
    /// descriptor. This intentionally does not reopen the selected path or
    /// read any directory/file content. Rename remains possible; full
    /// check_root is still mandatory for any real native IO.
    #[cfg(feature = "live-grant-observation")]
    pub(super) fn live_protected_identity(&self) -> Result<[u8; 28], Error> {
        let policy = self.policy.as_ref().ok_or(Error::UnsafePath)?;
        let observed = metadata(&self.owned)?;
        let actual = Stamp::from(&observed);
        if !observed.is_dir()
            || actual.nlink == 0
            || actual.uid != policy.uid
            || actual.mode & 0o022 != 0
            || !self.identity.same_identity(actual)
        {
            return Err(Error::Changed);
        }
        let mut identity = [0; 28];
        identity[..8].copy_from_slice(&actual.dev.to_le_bytes());
        identity[8..16].copy_from_slice(&actual.ino.to_le_bytes());
        identity[16..20].copy_from_slice(&actual.mode.to_le_bytes());
        identity[20..24].copy_from_slice(&actual.uid.to_le_bytes());
        identity[24..].copy_from_slice(&actual.gid.to_le_bytes());
        Ok(identity)
    }

    fn path_handle(&self, relative: &CString) -> Result<File, Error> {
        open_relative(&self.owned, relative, PATH_FLAGS, CHILD_RESOLVE)
    }

    fn verify_same_path(&self, relative: &CString, stamp: Stamp) -> Result<(), Error> {
        self.check_root()?;
        let current = self.path_handle(relative).map_err(|error| {
            if error == Error::UnsupportedPlatform {
                error
            } else {
                Error::Changed
            }
        })?;
        if Stamp::from(&metadata(&current)?) != stamp {
            return Err(Error::Changed);
        }
        self.check_root()
    }

    pub(super) fn list(&self, components: &[String]) -> Result<DirectoryListing, Error> {
        self.check_root()?;
        let relative = relative_name(components)?;
        let target = self.path_handle(&relative)?;
        let target_meta = metadata(&target)?;
        if target_meta.file_type().is_symlink() {
            return Err(Error::UnsafePath);
        }
        if !target_meta.is_dir() {
            return Err(Error::NotDirectory);
        }
        let stamp = Stamp::from(&target_meta);
        let directory = open_relative(&self.owned, &relative, DIR_FLAGS, CHILD_RESOLVE)?;
        if Stamp::from(&metadata(&directory)?) != stamp {
            return Err(Error::Changed);
        }
        let mut cursor = Directory::new(directory)?;
        let mut entries = Vec::new();
        let mut excluded = 0;
        let mut scanned = 0;
        while let Some(name) = cursor.next_name()? {
            if name == b"." || name == b".." {
                continue;
            }
            scanned += 1;
            if scanned > MAX_SCAN_ENTRIES {
                return Err(Error::TooManyEntries);
            }
            let Ok(name) = std::str::from_utf8(&name) else {
                excluded += 1;
                continue;
            };
            if !valid_component(name) {
                excluded += 1;
                continue;
            }
            // No symlink/mount following even to inspect an entry. O_PATH
            // avoids opening special files for data or triggering devices.
            let relative_entry = CString::new(name).map_err(|_| Error::InvalidPath)?;
            let child = match cursor.open_child(&relative_entry) {
                Ok(child) => child,
                Err(Error::UnsafePath) => {
                    excluded += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let child_meta = metadata(&child)?;
            let (kind, bytes) = if child_meta.is_dir() {
                (EntryKind::Directory, None)
            } else if child_meta.is_file() && child_meta.nlink() == 1 {
                (EntryKind::File, Some(child_meta.len()))
            } else {
                excluded += 1;
                continue;
            };
            if entries.len() == MAX_LIST_ENTRIES {
                // Never present an incomplete listing as complete. A later
                // paginated protocol may use explicit snapshot/cursor evidence.
                return Err(Error::TooManyEntries);
            }
            entries.push(Entry {
                name: name.to_owned(),
                kind,
                bytes,
            });
        }
        if Stamp::from(&metadata(&target)?) != stamp {
            return Err(Error::Changed);
        }
        self.verify_same_path(&relative, stamp)?;
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(DirectoryListing { entries, excluded })
    }

    pub(super) fn read_text(&self, components: &[String]) -> Result<TextFile, Error> {
        self.read_text_bounded(components, MAX_TEXT_BYTES)
    }

    pub(super) fn read_text_bounded(
        &self,
        components: &[String],
        max_bytes: usize,
    ) -> Result<TextFile, Error> {
        self.read_text_bounded_with_identity(components, max_bytes, None)
    }

    // Callers that previously inspected a file (private fixture or bounded
    // search) can require its exact original stamp at the actual data-open
    // boundary. Ordinary reads retain their existing path/root policy.
    fn read_text_bounded_with_identity(
        &self,
        components: &[String],
        max_bytes: usize,
        expected_stamp: Option<Stamp>,
    ) -> Result<TextFile, Error> {
        if max_bytes == 0 || max_bytes > MAX_TEXT_BYTES {
            return Err(Error::TooLarge);
        }
        self.check_root()?;
        let relative = relative_name(components)?;
        let target = self.path_handle(&relative)?;
        let target_meta = metadata(&target)?;
        if target_meta.file_type().is_symlink() {
            return Err(Error::UnsafePath);
        }
        if !target_meta.is_file() {
            return Err(Error::NotTextFile);
        }
        if target_meta.nlink() != 1 {
            return Err(Error::UnsafePath);
        }
        let stamp = Stamp::from(&target_meta);
        if expected_stamp.is_some_and(|expected| expected != stamp) {
            return Err(Error::Changed);
        }
        if target_meta.len() > max_bytes as u64 {
            return Err(Error::TooLarge);
        }
        // Read exactly the O_PATH-verified regular inode, not a mutable path.
        // /proc/self/fd is a kernel magiclink for this retained own descriptor;
        // no project/renderer string enters this trusted reopening path.
        #[cfg(all(test, feature = "live-grant-observation"))]
        DATA_OPEN_ATTEMPTS.with(|n| n.set(n.get() + 1));
        let file = reopen_regular(&target)?;
        if Stamp::from(&metadata(&file)?) != stamp {
            return Err(Error::Changed);
        }
        let mut bytes = Vec::with_capacity(stamp.len as usize);
        (&file)
            .take(max_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(classify)?;
        if bytes.len() > max_bytes {
            return Err(Error::TooLarge);
        }
        if bytes.len() as u64 != stamp.len
            || Stamp::from(&metadata(&file)?) != stamp
            || Stamp::from(&metadata(&target)?) != stamp
        {
            return Err(Error::Changed);
        }
        self.verify_same_path(&relative, stamp)?;
        if bytes.contains(&0) {
            return Err(Error::NonText);
        }
        let len = bytes.len();
        let text = String::from_utf8(bytes).map_err(|_| Error::NonText)?;
        Ok(TextFile { bytes: len, text })
    }

    pub(super) fn search_text(
        &self,
        root_components: &[String],
        query: &SearchQuery,
    ) -> Result<SearchReport, Error> {
        self.check_root()?;
        let relative = relative_name(root_components)?;
        let target = self.path_handle(&relative)?;
        let target_meta = metadata(&target)?;
        if target_meta.file_type().is_symlink() {
            return Err(Error::UnsafePath);
        }
        if !target_meta.is_dir() {
            return Err(Error::NotDirectory);
        }
        let stamp = Stamp::from(&target_meta);
        let directory = open_relative(&self.owned, &relative, DIR_FLAGS, CHILD_RESOLVE)?;
        if Stamp::from(&metadata(&directory)?) != stamp {
            return Err(Error::Changed);
        }
        let mut state = SearchState {
            query,
            matches: Vec::new(),
            files_scanned: 0,
            entries_scanned: 0,
            truncated: false,
            excluded: 0,
        };
        let mut current_components = root_components.to_vec();
        search_dir(self, directory, &mut current_components, 0, &mut state)?;
        if Stamp::from(&metadata(&target)?) != stamp {
            return Err(Error::Changed);
        }
        self.verify_same_path(&relative, stamp)?;
        Ok(SearchReport {
            matches: state.matches,
            files_scanned: state.files_scanned,
            truncated: state.truncated,
            excluded: state.excluded,
        })
    }
}

fn search_dir(
    root: &Root,
    directory: File,
    current_components: &mut Vec<String>,
    depth: usize,
    state: &mut SearchState<'_>,
) -> Result<(), Error> {
    // A held nested descriptor may have been moved outside the selected
    // root even though the outer root stamp itself has not changed. Verify
    // the complete current relative path before traversing and again on
    // every successful return (including a truncated result).
    let relative = relative_name(current_components)?;
    let stamp = Stamp::from(&metadata(&directory)?);
    root.verify_same_path(&relative, stamp)?;
    search_dir_inner(root, directory, current_components, depth, state)?;
    root.verify_same_path(&relative, stamp)
}

fn search_dir_inner(
    root: &Root,
    directory: File,
    current_components: &mut Vec<String>,
    depth: usize,
    state: &mut SearchState<'_>,
) -> Result<(), Error> {
    let mut cursor = Directory::new(directory)?;
    let mut names = Vec::new();
    while let Some(name) = cursor.next_name()? {
        if name == b"." || name == b".." {
            continue;
        }
        // Charge every raw non-dot directory entry globally, including
        // directories, excluded names, symlinks and unreadable entries.
        // A tree with no eligible regular files cannot evade this budget.
        if state.entries_scanned >= MAX_SCAN_ENTRIES {
            state.truncated = true;
            break;
        }
        state.entries_scanned += 1;
        names.push(name);
    }
    names.sort_unstable();

    for raw_name in names {
        if state.truncated {
            return Ok(());
        }
        let Ok(name) = std::str::from_utf8(&raw_name) else {
            state.excluded += 1;
            continue;
        };
        if !valid_component(name) {
            state.excluded += 1;
            continue;
        }
        if !within_path_bounds(current_components, name) {
            state.excluded += 1;
            continue;
        }
        let Ok(relative_entry) = CString::new(name) else {
            state.excluded += 1;
            continue;
        };
        let child = match cursor.open_child(&relative_entry) {
            Ok(child) => child,
            Err(Error::UnsafePath) => {
                state.excluded += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let child_meta = metadata(&child)?;
        // Cross-device mounts (including bind mounts) are rejected by
        // `openat2(CHILD_RESOLVE)` via `NO_XDEV` above, matching `list()`.
        // Do not compare child `st_dev` against root `st_dev` because on
        // overlayfs regular files report the upper-layer device id.
        if child_meta.file_type().is_symlink() {
            state.excluded += 1;
            continue;
        }
        let child_stamp = Stamp::from(&child_meta);
        if child_meta.is_dir() {
            if depth >= state.query.max_depth {
                continue;
            }
            // SAFETY: dirfd borrows the live owned DIR descriptor for this
            // open_relative_fd call; it does not transfer ownership.
            let raw_dirfd = unsafe { libc::dirfd(cursor.dir.as_ptr()) };
            if raw_dirfd < 0 {
                return Err(Error::Unavailable);
            }
            let sub_dir =
                match open_relative_fd(raw_dirfd, &relative_entry, DIR_FLAGS, CHILD_RESOLVE) {
                    Ok(dir) => dir,
                    Err(Error::UnsafePath) => {
                        state.excluded += 1;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
            if Stamp::from(&metadata(&sub_dir)?) != child_stamp {
                return Err(Error::Changed);
            }
            current_components.push(name.to_owned());
            let res = search_dir(root, sub_dir, current_components, depth + 1, state);
            current_components.pop();
            res?;
        } else if child_meta.is_file() {
            if child_meta.nlink() != 1 || child_meta.len() > MAX_TEXT_BYTES as u64 {
                state.excluded += 1;
                continue;
            }
            if state.files_scanned >= MAX_SEARCH_FILES {
                state.truncated = true;
                return Ok(());
            }
            state.files_scanned += 1;
            current_components.push(name.to_owned());
            // Reuse the existing handle-relative read kernel. It verifies
            // the complete grant-relative path and original inspected stamp
            // before data open, then the held inode, read length and full
            // path after IO. A moved/replaced nested parent therefore
            // cannot contribute any returned bytes or search excerpts.
            let read = root.read_text_bounded_with_identity(
                current_components,
                MAX_TEXT_BYTES,
                Some(child_stamp),
            );
            let outcome = match read {
                Ok(text) => {
                    find_matches_in_text(
                        current_components,
                        &text.text,
                        state.query,
                        &mut state.matches,
                        &mut state.truncated,
                    );
                    Ok(())
                }
                Err(Error::NonText) => {
                    state.excluded += 1;
                    Ok(())
                }
                // Initial metadata already excluded oversized files. A
                // later size/identity/path failure is not a safe skip.
                Err(error) => Err(error),
            };
            current_components.pop();
            outcome?;
        } else {
            state.excluded += 1;
        }
    }
    Ok(())
}

struct SearchState<'a> {
    query: &'a SearchQuery,
    matches: Vec<SearchMatch>,
    files_scanned: usize,
    entries_scanned: usize,
    truncated: bool,
    excluded: usize,
}

fn within_path_bounds(parent: &[String], child: &str) -> bool {
    let next_len = parent.len().saturating_add(1);
    if next_len > MAX_PATH_COMPONENTS {
        return false;
    }
    let bytes = parent
        .iter()
        .try_fold(0usize, |acc, part| acc.checked_add(part.len()))
        .and_then(|acc| acc.checked_add(child.len()))
        .and_then(|acc| acc.checked_add(next_len.saturating_sub(1)));
    bytes.is_some_and(|total| total <= MAX_PATH_BYTES)
}

// The procfs directory is fixed native infrastructure, never a project
// path. Verify its filesystem type before using the numeric owned fd link.
fn reopen_regular(target: &File) -> Result<File, Error> {
    const PROC_SUPER_MAGIC: libc::c_long = 0x9fa0;
    let proc = File::open("/proc/self/fd").map_err(classify)?;
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: fstatfs writes only to the correctly sized output structure
    // using a live owned procfs directory handle.
    if unsafe { libc::fstatfs(proc.as_raw_fd(), fs.as_mut_ptr()) } != 0 {
        return Err(classify(io::Error::last_os_error()));
    }
    // SAFETY: fstatfs returned success and initialized the output structure.
    if unsafe { fs.assume_init() }.f_type != PROC_SUPER_MAGIC {
        return Err(Error::UnsafePath);
    }
    let name = CString::new(target.as_raw_fd().to_string()).map_err(|_| Error::Unavailable)?;
    // SAFETY: the only followed magiclink is generated from the still-open
    // owned regular O_PATH descriptor, inside verified own procfs fd dir.
    // No arbitrary path, credential, environment, or renderer bytes enter.
    let fd = unsafe {
        libc::openat(
            proc.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(classify(io::Error::last_os_error()));
    }
    // SAFETY: successful openat returns a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

struct Directory {
    dir: NonNull<libc::DIR>,
}

impl Directory {
    fn new(file: File) -> Result<Self, Error> {
        let fd = file.into_raw_fd();
        // SAFETY: transfer this owned directory descriptor to libc. On
        // failure fdopendir does not consume it, so close exactly once.
        let dir = unsafe { libc::fdopendir(fd) };
        if let Some(dir) = NonNull::new(dir) {
            Ok(Self { dir })
        } else {
            let error = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            Err(classify(error))
        }
    }

    fn next_name(&mut self) -> Result<Option<Vec<u8>>, Error> {
        // SAFETY: this cursor exclusively owns DIR, is used synchronously, and
        // is never shared with another thread. Clear errno to distinguish EOF
        // from a real traversal error. POSIX returns a NUL-terminated d_name;
        // copy only from its bounded struct array before the next call.
        unsafe {
            *libc::__errno_location() = 0;
            let entry = libc::readdir(self.dir.as_ptr());
            if entry.is_null() {
                let errno = *libc::__errno_location();
                return if errno == 0 {
                    Ok(None)
                } else {
                    Err(classify(io::Error::from_raw_os_error(errno)))
                };
            }
            let name = &(*entry).d_name;
            let end = name
                .iter()
                .position(|v| *v == 0)
                .ok_or(Error::Unavailable)?;
            Ok(Some(name[..end].iter().map(|v| *v as u8).collect()))
        }
    }

    fn open_child(&self, child: &CString) -> Result<File, Error> {
        // SAFETY: dirfd borrows the already-owned DIR descriptor. It is not
        // transferred; openat2 creates only a fresh O_PATH child descriptor.
        let raw = unsafe { libc::dirfd(self.dir.as_ptr()) };
        if raw < 0 {
            return Err(Error::Unavailable);
        }
        open_relative_fd(raw, child, PATH_FLAGS, CHILD_RESOLVE)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        // SAFETY: unique owned non-null DIR, closedir consumes its fd exactly once.
        unsafe { libc::closedir(self.dir.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn actual_revalidation_never_accepts_a_replaced_leaf_or_parent() {
        let path = std::env::temp_dir().join(format!(
            "pixh-project-handle-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        let child = scratch.0.join("child");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("data.txt"), "original").unwrap();
        let root = Root::open(&scratch.0).unwrap();
        let relative = relative_name(&["child".into(), "data.txt".into()]).unwrap();
        let initial = root.path_handle(&relative).unwrap();
        let stamp = Stamp::from(&metadata(&initial).unwrap());
        fs::rename(child.join("data.txt"), child.join("moved.txt")).unwrap();
        fs::write(child.join("data.txt"), "replacement").unwrap();
        assert_eq!(root.verify_same_path(&relative, stamp), Err(Error::Changed));
        let replacement = root.path_handle(&relative).unwrap();
        let stamp = Stamp::from(&metadata(&replacement).unwrap());
        fs::rename(&child, scratch.0.join("moved-child")).unwrap();
        fs::create_dir(&child).unwrap();
        fs::write(child.join("data.txt"), "replacement").unwrap();
        assert_eq!(root.verify_same_path(&relative, stamp), Err(Error::Changed));
    }

    #[test]
    fn search_refuses_moved_nested_descriptor_before_reading_content() {
        let path = std::env::temp_dir().join(format!(
            "pixh-search-nested-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        let project = scratch.0.join("project");
        let child = project.join("parent/child");
        fs::create_dir_all(&child).unwrap();
        fs::write(child.join("data.txt"), "original").unwrap();
        let root = Root::open(&project).unwrap();
        let root_stamp = Stamp::from(&metadata(&root.owned).unwrap());
        let mut components = vec!["parent".into(), "child".into()];
        let relative = relative_name(&components).unwrap();
        let directory = open_relative(&root.owned, &relative, DIR_FLAGS, CHILD_RESOLVE).unwrap();
        let mut file_components = components.clone();
        file_components.push("data.txt".into());
        let file_relative = relative_name(&file_components).unwrap();
        let held_file = root.path_handle(&file_relative).unwrap();
        let expected_file = Stamp::from(&metadata(&held_file).unwrap());

        // Neither operation changes the outer project directory entry set.
        // The formerly owned nested descriptor is now outside the grant.
        fs::rename(&child, scratch.0.join("moved")).unwrap();
        fs::create_dir(&child).unwrap();
        fs::write(child.join("data.txt"), "replacement").unwrap();
        assert_eq!(Stamp::from(&metadata(&root.owned).unwrap()), root_stamp);
        let query = SearchQuery {
            pattern: "original".into(),
            case_sensitive: true,
            max_matches: 2,
            max_depth: 2,
        };
        let mut state = SearchState {
            query: &query,
            matches: Vec::new(),
            files_scanned: 0,
            entries_scanned: 0,
            truncated: false,
            excluded: 0,
        };
        #[cfg(feature = "live-grant-observation")]
        let attempts = DATA_OPEN_ATTEMPTS.with(|n| n.get());
        assert_eq!(
            search_dir(&root, directory, &mut components, 1, &mut state),
            Err(Error::Changed)
        );
        assert!(state.matches.is_empty());
        assert_eq!(state.files_scanned, 0);
        assert!(matches!(
            root.read_text_bounded_with_identity(
                &file_components,
                MAX_TEXT_BYTES,
                Some(expected_file)
            ),
            Err(Error::Changed)
        ));
        #[cfg(feature = "live-grant-observation")]
        DATA_OPEN_ATTEMPTS.with(|n| assert_eq!(n.get(), attempts));
    }

    #[test]
    fn search_budget_counts_raw_entries_across_recursive_directories() {
        let path = std::env::temp_dir().join(format!(
            "pixh-search-global-budget-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        fs::create_dir_all(scratch.0.join("a/empty")).unwrap();
        fs::create_dir(scratch.0.join("b")).unwrap();
        fs::write(scratch.0.join("b/data.txt"), "hit").unwrap();
        let root = Root::open(&scratch.0).unwrap();
        let query = SearchQuery {
            pattern: "hit".into(),
            case_sensitive: true,
            max_matches: 2,
            max_depth: 0,
        };
        // Seed exactly one remaining raw-entry unit rather than creating
        // thousands of unnecessary fixture files. Even a directory entry
        // with no eligible file consumes that last unit.
        let mut state = SearchState {
            query: &query,
            matches: Vec::new(),
            files_scanned: 0,
            entries_scanned: MAX_SCAN_ENTRIES - 1,
            truncated: false,
            excluded: 0,
        };
        for name in ["a", "b"] {
            let mut components = vec![name.to_owned()];
            let relative = relative_name(&components).unwrap();
            let dir = open_relative(&root.owned, &relative, DIR_FLAGS, CHILD_RESOLVE).unwrap();
            search_dir(&root, dir, &mut components, 0, &mut state).unwrap();
        }
        assert_eq!(state.entries_scanned, MAX_SCAN_ENTRIES);
        assert!(state.truncated);
        assert_eq!(state.files_scanned, 0);
        assert!(state.matches.is_empty());
    }

    #[test]
    fn protected_native_candidate_rejects_broad_alias_and_replacement() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let path = std::env::temp_dir().join(format!(
            "pixh-protected-policy-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        let home = scratch.0.join("home/user");
        let app = home.join(".local/share/com.ojbkxc.pixh");
        let project = home.join("projects/work");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("note.txt"), "original").unwrap();
        fs::create_dir(home.join("other")).unwrap();
        symlink(&app, home.join("alias")).unwrap();
        let uid = unsafe { libc::geteuid() };
        let policy = std::sync::Arc::new(
            ProtectedRootPolicy::from_paths(
                File::open(&scratch.0).unwrap(),
                scratch.0.clone(),
                home.clone(),
                app.clone(),
                uid,
            )
            .unwrap(),
        );
        for bad in [
            &scratch.0,
            &home,
            &app,
            &home.join(".local"),
            &home.join("alias"),
        ] {
            assert!(Root::open_protected(bad, policy.clone()).is_err());
        }
        fs::set_permissions(home.join("other"), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(Root::open_protected(&home.join("other"), policy.clone()).is_err());
        let root = Root::open_protected(&project, policy.clone()).unwrap();
        assert_eq!(
            root.read_text(&["note.txt".into()]).unwrap().text,
            "original"
        );
        // Actual candidate handle exists before the native affirmative phase.
        fs::rename(&project, home.join("projects/moved")).unwrap();
        fs::create_dir(&project).unwrap();
        assert_eq!(root.check_root(), Err(Error::Changed));
        let next = Root::open_protected(&project, policy.clone()).unwrap();
        fs::rename(&app, home.join(".local/share/moved")).unwrap();
        fs::create_dir(&app).unwrap();
        assert_eq!(next.check_root(), Err(Error::Changed));
        // Non-default profile and arbitrary home roots cannot use production
        // current_user; only this private fixture constructor accepts anchor.
        assert!(
            ProtectedRootPolicy::from_paths(
                File::open(&scratch.0).unwrap(),
                scratch.0.clone(),
                home.clone(),
                home.join("other"),
                uid
            )
            .is_err()
        );
    }
    #[cfg(feature = "live-grant-observation")]
    #[test]
    fn one_real_protected_grant_custody_revokes_independently_of_worker_borrow() {
        use crate::{AccessRequest, CurrentWorkspace, ProjectGrant, ProjectGrantCustody};
        let path = std::env::temp_dir().join(format!(
            "pixh-project-custody-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        let home = scratch.0.join("home/user");
        let app = home.join(".local/share/com.ojbkxc.pixh");
        let project = home.join("projects/work");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("fixture.txt"), b"owned fixture").unwrap();
        let policy = std::sync::Arc::new(
            ProtectedRootPolicy::from_paths(
                File::open(&scratch.0).unwrap(),
                scratch.0.clone(),
                home,
                app,
                unsafe { libc::geteuid() },
            )
            .unwrap(),
        );
        let selected = CurrentWorkspace {
            workspace_id: 4,
            workspace_epoch: 7,
            revision: 12,
        };
        let access = AccessRequest {
            grant_id: 9,
            workspace_id: 4,
            workspace_epoch: 7,
            expected_revision: 12,
        };
        let unprotected = ProjectGrant::from_native_selection(9, selected, &project).unwrap();
        assert!(
            ProjectGrantCustody::from_approved_native_grant(unprotected, selected, access).is_err()
        );
        let grant =
            ProjectGrant::from_protected_native_candidate(9, selected, &project, policy).unwrap();
        let owner =
            ProjectGrantCustody::from_approved_native_grant(grant, selected, access).unwrap();
        let first = owner.begin_operation().unwrap();
        assert!(owner.operation_active());
        assert!(owner.begin_operation().is_err());
        assert!(
            first
                .observe(CurrentWorkspace {
                    workspace_epoch: 8,
                    ..selected
                })
                .is_err()
        );
        let current = CurrentWorkspace {
            revision: 13,
            ..selected
        };
        assert_eq!(first.observe(current).unwrap().acquired_revision(), 12);
        drop(first);
        assert!(!owner.operation_active());
        let operation = owner.begin_operation().unwrap();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let signal = cancelled.clone();
        operation
            .register_revocation_cancel(move || signal.store(true, Ordering::Release))
            .unwrap();
        assert!(
            operation
                .register_revocation_cancel(|| panic!("duplicate registered"))
                .is_err()
        );
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let observed = operation.observe(current).unwrap();
            assert_eq!(observed.grant_id(), 9);
            // Hold a real immutable observation across independent revoke.
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            assert!(operation.is_revoked());
            assert_eq!(observed.current_scope(), current);
            assert!(operation.require_live().is_err());
            assert!(operation.grant_and_access(current).is_err());
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        owner.revoke();
        assert!(cancelled.load(Ordering::Acquire));
        assert!(owner.is_revoked());
        assert!(owner.begin_operation().is_err());
        release_tx.send(()).unwrap();
        thread.join().unwrap();
        assert!(!owner.operation_active());
        assert!(owner.begin_operation().is_err());
    }

    #[cfg(feature = "live-grant-observation")]
    #[test]
    fn held_protected_root_observation_is_not_path_or_operation_permission() {
        use crate::{AccessRequest, CurrentWorkspace, ProjectGrant};
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!(
            "pixh-project-live-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        let home = scratch.0.join("home/user");
        let app = home.join(".local/share/com.ojbkxc.pixh");
        let project = home.join("projects/work");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&project).unwrap();
        let policy = std::sync::Arc::new(
            ProtectedRootPolicy::from_paths(
                File::open(&scratch.0).unwrap(),
                scratch.0.clone(),
                home.clone(),
                app,
                unsafe { libc::geteuid() },
            )
            .unwrap(),
        );
        let acquired = CurrentWorkspace {
            workspace_id: 4,
            workspace_epoch: 7,
            revision: 12,
        };
        let request = AccessRequest {
            grant_id: 9,
            workspace_id: 4,
            workspace_epoch: 7,
            expected_revision: 12,
        };
        let grant =
            ProjectGrant::from_protected_native_candidate(9, acquired, &project, policy).unwrap();
        let observation = grant
            .observe_live_protected_scope(acquired, request)
            .unwrap();
        assert_eq!(observation.current_scope(), acquired);
        assert_eq!(observation.acquired_revision(), 12);
        assert_eq!(observation.grant_id(), 9);
        let digest = observation.scope_sha256();
        assert_ne!(digest, [0; 32]);
        let current = CurrentWorkspace {
            revision: 13,
            ..acquired
        };
        let current_request = AccessRequest {
            expected_revision: 13,
            ..request
        };
        assert_eq!(
            grant
                .observe_live_protected_scope(current, current_request)
                .unwrap()
                .scope_sha256(),
            digest
        );
        assert!(matches!(
            grant.observe_live_protected_scope(current, request),
            Err(Error::ScopeMismatch)
        ));
        assert!(matches!(
            grant.observe_live_protected_scope(
                current,
                AccessRequest {
                    grant_id: 10,
                    ..current_request
                }
            ),
            Err(Error::ScopeMismatch)
        ));
        assert!(matches!(
            grant.observe_live_protected_scope(
                CurrentWorkspace {
                    workspace_epoch: 8,
                    ..current
                },
                current_request
            ),
            Err(Error::ScopeMismatch)
        ));
        fs::write(project.join("small.txt"), "fixture").unwrap();
        fs::write(project.join("oversize.txt"), vec![b'x'; 65537]).unwrap();
        let previous = DATA_OPEN_ATTEMPTS.with(|n| n.get());
        assert_eq!(
            grant.read_text_bounded(current, request, &["small.txt".into()], 65536,),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(
            grant.read_text_bounded(current, current_request, &["oversize.txt".into()], 65536,),
            Err(Error::TooLarge)
        );
        assert_eq!(DATA_OPEN_ATTEMPTS.with(|n| n.get()), previous);
        assert_eq!(
            grant
                .read_text_bounded(current, current_request, &["small.txt".into()], 65536,)
                .unwrap(),
            TextFile {
                bytes: 7,
                text: "fixture".into()
            }
        );
        assert_eq!(DATA_OPEN_ATTEMPTS.with(|n| n.get()), previous + 1);
        let entries = grant.list(current, current_request, &[]).unwrap();
        assert_eq!(entries.entries.len(), 2);
        assert_eq!(entries.entries[0].name, "oversize.txt");
        assert_eq!(entries.entries[1].name, "small.txt");
        fs::remove_file(project.join("small.txt")).unwrap();
        fs::remove_file(project.join("oversize.txt")).unwrap();
        let unprotected = ProjectGrant::from_native_selection(9, acquired, &project).unwrap();
        assert!(matches!(
            unprotected.observe_live_protected_scope(acquired, request),
            Err(Error::UnsafePath)
        ));
        let original_mode = fs::metadata(&project).unwrap().permissions().mode();
        fs::set_permissions(&project, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(
            grant.observe_live_protected_scope(current, current_request),
            Err(Error::Changed)
        ));
        fs::set_permissions(&project, fs::Permissions::from_mode(original_mode)).unwrap();

        // A rename does not change the held FD identity. This observation
        // is not the separate path revalidation required for actual IO.
        let moved = home.join("projects/moved");
        fs::rename(&project, &moved).unwrap();
        fs::create_dir(&project).unwrap();
        assert_eq!(
            grant
                .observe_live_protected_scope(current, current_request)
                .unwrap()
                .scope_sha256(),
            digest
        );
        assert_eq!(grant.revalidate_native_candidate(), Err(Error::Changed));
        // The stale root cannot even open a regular data descriptor.
        fs::write(moved.join("small.txt"), "fixture").unwrap();
        fs::write(project.join("small.txt"), "replacement").unwrap();
        let previous = DATA_OPEN_ATTEMPTS.with(|n| n.get());
        assert_eq!(
            grant.read_text_bounded(current, current_request, &["small.txt".into()], 65536),
            Err(Error::Changed)
        );
        assert_eq!(DATA_OPEN_ATTEMPTS.with(|n| n.get()), previous);
        fs::remove_file(moved.join("small.txt")).unwrap();
        fs::remove_dir(&moved).unwrap();
        assert!(matches!(
            grant.observe_live_protected_scope(current, current_request),
            Err(Error::Changed)
        ));
    }
}
