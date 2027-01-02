//! Private macOS APFS descriptor rehearsal, not a production grant.
//! Directory opens use single validated components and O_DIRECTORY.
//! File data can only come from a regular descriptor already held by the
//! trusted disposable fixture: Darwin has no reviewed O_PATH-style
//! type-atomic regular-file reopen here. No path-based byte-open is exposed.
use super::{
    DirectoryListing, Entry, EntryKind, Error, MAX_LIST_ENTRIES, MAX_SCAN_ENTRIES, MAX_TEXT_BYTES,
    TextFile, valid_component, validate_relative,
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

// This accepts only a canonical path from the owned test fixture, not a
// user/renderer path. Walk from "/" component by component, never following
// symlinks even before acquiring the root. Crossing the APFS system/data
// volumes here is possible; below the chosen root it is forbidden.
fn open_fixture_root(path: &Path) -> Result<(File, Vec<Stamp>), Error> {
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

struct Root {
    path: PathBuf,
    retained: File,
    identities: Vec<Stamp>,
    volume: LocalMount,
    device: libc::dev_t,
    uid: libc::uid_t,
}

impl Root {
    fn open_fixture(path: &Path) -> Result<Self, Error> {
        // SAFETY: geteuid has no side effects or pointers.
        let uid = unsafe { libc::geteuid() };
        let (retained, identities) = open_fixture_root(path)?;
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
        let (current, chain) = open_fixture_root(&self.path)?;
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

mod tests {
    use super::*;
    use std::{
        fs,
        io::Write,
        os::unix::fs::{DirBuilderExt, symlink},
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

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

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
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
            Self(path)
        }
        fn directory(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            path
        }
        fn regular(&self, name: &str, contents: &[u8]) -> File {
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.0.join(name))
                .unwrap();
            file.write_all(contents).unwrap();
            file.sync_all().unwrap();
            file
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Unique test fixture only; never cleaned by production code.
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn relative(value: &str) -> Vec<String> {
        value.split('/').map(str::to_owned).collect()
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
    fn actual_apfs_list_and_held_regular_only() {
        let fixture = Fixture::new();
        fixture.directory("folder");
        let held = fixture.regular("note.txt", b"Pixh fixture");
        fixture.regular(".hidden", b"excluded");
        fixture.regular("hard.txt", b"linked");
        fs::hard_link(fixture.0.join("hard.txt"), fixture.0.join("alias.txt")).unwrap();
        symlink("note.txt", fixture.0.join("link.txt")).unwrap();
        symlink("folder", fixture.0.join("linkdir")).unwrap();
        let fifo = CString::new(fixture.0.join("fifo").as_os_str().as_bytes()).unwrap();
        // SAFETY: unique new path inside the owned fixture; no FIFO is opened.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let root = Root::open_fixture(&fixture.0).unwrap();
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
        let root = Root::open_fixture(&fixture.0).unwrap();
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
        fs::rename(&selected, fixture.0.join("former")).unwrap();
        fixture.directory("selected");
        assert_eq!(root.list_with_observation(&[], || {}), Err(Error::Changed));
        let root = Root::open_fixture(&fixture.0).unwrap();
        fixture.directory("branch");
        let file = fixture.regular("branch/note.txt", b"old");
        let change = fixture.0.join("branch/note.txt");
        assert_eq!(
            root.read_held_regular(&relative("branch/note.txt"), &file, || {
                std::thread::spawn(move || fs::write(change, b"updated").unwrap())
                    .join()
                    .unwrap();
            }),
            Err(Error::Changed)
        );
        let branch = fixture.0.join("branch");
        let former = fixture.0.join("moved");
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
