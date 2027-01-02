//! Platform-neutral host custody, deliberately no provider, WebView or network.
//! The trusted native shell supplies its OS-resolved application-local root.
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, TryLockError};
use std::io;
use std::path::{Component, Path, PathBuf};

pub mod credentials;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const PROFILE: &str = "profile-v1";
const LOCK: &str = "host.lock";

#[derive(Debug)]
pub enum HostError {
    UnsafeProfile,
    Occupied,
    Io(io::Error),
}
impl From<io::Error> for HostError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // No OS path or token included in frontend/error output.
        f.write_str(match self {
            Self::UnsafeProfile => "unsafe application profile",
            Self::Occupied => "application profile already in use",
            Self::Io(_) => "application profile unavailable",
        })
    }
}
impl std::error::Error for HostError {}

fn linked(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT: also reject junctions.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    false
}
fn check_dir(meta: &Metadata) -> Result<(), HostError> {
    if linked(meta) || !meta.is_dir() {
        return Err(HostError::UnsafeProfile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(HostError::UnsafeProfile);
        }
    }
    Ok(())
}
fn private_dir_builder() -> DirBuilder {
    let builder = DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder
}

fn prepare_directory(path: &Path) -> Result<(), HostError> {
    match private_dir_builder().create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    check_dir(&fs::symlink_metadata(path)?)
}

fn check_lock(meta: &Metadata) -> Result<(), HostError> {
    if linked(meta) || !meta.is_file() {
        return Err(HostError::UnsafeProfile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return Err(HostError::UnsafeProfile);
        }
    }
    Ok(())
}

/// Holds the real OS exclusive lock for its entire lifetime. Never removes
/// the lock file: replacing its inode can defeat an existing lock.
/// This is protection against accidental application overlap and existing
/// unsafe paths, not an adversarial same-user filesystem sandbox.
#[derive(Debug)]
pub struct HostProfile {
    root: PathBuf,
    _lock: File,
}
impl Drop for HostProfile {
    fn drop(&mut self) {
        // On Unix, a forked child or duplicated descriptor may temporarily
        // keep the open file description alive even when this handle closes.
        // End the successful lease explicitly before closing our handle.
        // A failed unlock still closes the owned handle; never remove the lock.
        let _ = self._lock.unlock();
    }
}
impl HostProfile {
    /// 'app_root' is from the native shell's OS app-local-data resolver,
    /// with an existing trusted parent; never an IPC or project-directory input.
    pub fn open(app_root: &Path) -> Result<Self, HostError> {
        Self::open_mode(app_root, true)
    }

    /// Existing maintenance profile only. No directory or lock-file
    /// creation even when an expected leaf has disappeared.
    pub fn open_existing(app_root: &Path) -> Result<Self, HostError> {
        Self::open_mode(app_root, false)
    }

    fn open_mode(app_root: &Path, create: bool) -> Result<Self, HostError> {
        if !app_root.is_absolute()
            || app_root
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err(HostError::UnsafeProfile);
        }
        let root = app_root.join(PROFILE);
        if create {
            prepare_directory(app_root)?;
            prepare_directory(&root)?;
        } else {
            check_dir(&fs::symlink_metadata(app_root)?)?;
            check_dir(&fs::symlink_metadata(&root)?)?;
        }
        let lock_path = root.join(LOCK);
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(true)
            .create(create)
            .truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_FLAG_OPEN_REPARSE_POINT (do not follow lock links).
            options.custom_flags(0x0020_0000);
        }
        match fs::symlink_metadata(&lock_path) {
            Ok(meta) => check_lock(&meta)?,
            Err(e) if create && e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let lock = options.open(&lock_path)?;
        let metadata = lock.metadata()?;
        check_lock(&metadata)?;
        let path_metadata = fs::symlink_metadata(&lock_path)?;
        check_lock(&path_metadata)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.ino() != path_metadata.ino() || metadata.dev() != path_metadata.dev() {
                return Err(HostError::UnsafeProfile);
            }
        }
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(HostError::Occupied),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        Ok(Self { root, _lock: lock })
    }

    /// For in-process storage adapters only; not an IPC method.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn existing_profile_never_creates_missing_root_or_lock_and_retains_lease() {
        let scratch = Scratch::new();
        let app = scratch.0.join("existing-only");
        assert!(HostProfile::open_existing(&app).is_err());
        assert!(!app.exists());
        private_dir_builder().create(&app).unwrap();
        assert!(HostProfile::open_existing(&app).is_err());
        assert!(!app.join(PROFILE).exists());
        private_dir_builder().create(app.join(PROFILE)).unwrap();
        let lock = app.join(PROFILE).join(LOCK);
        assert!(HostProfile::open_existing(&app).is_err());
        assert!(!lock.exists());
        let lease = HostProfile::open(&app).unwrap();
        assert!(matches!(
            HostProfile::open_existing(&app),
            Err(HostError::Occupied)
        ));
        drop(lease);
        let existing = HostProfile::open_existing(&app).unwrap();
        assert!(matches!(HostProfile::open(&app), Err(HostError::Occupied)));
        drop(existing);
        assert!(lock.is_file());
    }

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "pixh-host-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            // Never adopt or delete a directory not created by this test.
            private_dir_builder().create(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn exclusive_and_reopen_preserve_bytes() {
        let s = Scratch::new();
        let path = s.0.join("app");
        let a = HostProfile::open(&path).unwrap();
        fs::write(a.root().join("sentinel"), b"owned").unwrap();
        assert!(matches!(HostProfile::open(&path), Err(HostError::Occupied)));
        drop(a);
        let a = HostProfile::open(&path).unwrap();
        assert_eq!(fs::read(a.root().join("sentinel")).unwrap(), b"owned");
    }

    #[test]
    fn owner_drop_releases_even_if_description_is_duplicated() {
        let s = Scratch::new();
        let root = s.0.join("app");
        let owner = HostProfile::open(&root).unwrap();
        // A duplicate models the shared file description that can briefly
        // exist across fork/exec. Drop the owner while the duplicate remains.
        let duplicate = owner._lock.try_clone().unwrap();
        assert!(matches!(HostProfile::open(&root), Err(HostError::Occupied)));
        drop(owner);
        let next = HostProfile::open(&root).unwrap();
        drop(duplicate);
        assert!(matches!(HostProfile::open(&root), Err(HostError::Occupied)));
        drop(next);
    }

    #[test]
    fn process_lock_fixture() {
        let Some(root) = std::env::var_os("PIXH_HOST_TEST_CHILD_ROOT") else {
            return;
        };
        let _profile = HostProfile::open(Path::new(&root)).unwrap();
        fs::write(Path::new(&root).join("child-ready"), b"ready").unwrap();
        std::thread::park();
    }

    #[test]
    fn killed_process_releases_without_removing_lock() {
        use std::time::{Duration, Instant};
        let s = Scratch::new();
        let root = s.0.join("app");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::process_lock_fixture"])
            .env("PIXH_HOST_TEST_CHILD_ROOT", &root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !root.join("child-ready").exists() && Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let was_locked = root.join("child-ready").exists()
            && matches!(HostProfile::open(&root), Err(HostError::Occupied));
        let _ = child.kill();
        child.wait().unwrap();
        assert!(was_locked);
        let before = fs::symlink_metadata(root.join(PROFILE).join(LOCK)).unwrap();
        let profile = HostProfile::open(&root).unwrap();
        let after = fs::symlink_metadata(profile.root().join(LOCK)).unwrap();
        assert_eq!(before.len(), after.len());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
        }
    }

    #[test]
    fn rejects_relative_and_non_directory() {
        assert!(matches!(
            HostProfile::open(Path::new("relative")),
            Err(HostError::UnsafeProfile)
        ));
        let s = Scratch::new();
        fs::write(s.0.join("file"), b"untouched").unwrap();
        assert!(matches!(
            HostProfile::open(&s.0.join("file")),
            Err(HostError::UnsafeProfile)
        ));
        assert_eq!(fs::read(s.0.join("file")).unwrap(), b"untouched");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_in_owned_boundary() {
        use std::os::unix::fs::symlink;
        let s = Scratch::new();
        let root = s.0.join("app");
        symlink(&s.0, &root).unwrap();
        assert!(matches!(
            HostProfile::open(&root),
            Err(HostError::UnsafeProfile)
        ));
        fs::remove_file(&root).unwrap();
        prepare_directory(&root).unwrap();
        symlink(&s.0, root.join(PROFILE)).unwrap();
        assert!(matches!(
            HostProfile::open(&root),
            Err(HostError::UnsafeProfile)
        ));
        fs::remove_file(root.join(PROFILE)).unwrap();
        prepare_directory(&root.join(PROFILE)).unwrap();
        let target = s.0.join("untouched");
        fs::write(&target, b"untouched").unwrap();
        symlink(&target, root.join(PROFILE).join(LOCK)).unwrap();
        assert!(matches!(
            HostProfile::open(&root),
            Err(HostError::UnsafeProfile)
        ));
        assert_eq!(fs::read(target).unwrap(), b"untouched");
    }
}
