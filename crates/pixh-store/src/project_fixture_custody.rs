//! Linux private fixture custody. No caller profile path, no production
//! lease, no recursive deletion. A failed cleanup leaves only its own
//! isolated scratch for inspection and never reports successful teardown.
use super::*;
use std::{
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const ROOT_PARENT: &str = "/tmp";
const PROFILE: &str = "profile-v1";
const LOCK: &str = "host.lock";

// The profile descriptor and outer root descriptor are retained independently
// of path names. This is controlled fixture custody, not a sandbox against
// a hostile same-UID process that can mutate every namespace.
struct DirectoryIdentity {
    path: PathBuf,
    file: fs::File,
    device: u64,
    inode: u64,
    uid: u32,
}
impl DirectoryIdentity {
    fn capture(path: PathBuf) -> Result<Self, StoreError> {
        let m = fs::symlink_metadata(&path)?;
        if !m.is_dir() || m.file_type().is_symlink() || m.mode() & 0o777 != 0o700 {
            return Err(StoreError::UnsafeStore);
        }
        let file = fs::File::open(&path)?;
        let identity = Self {
            path,
            file,
            device: m.dev(),
            inode: m.ino(),
            uid: m.uid(),
        };
        identity.check()?;
        Ok(identity)
    }
    fn check(&self) -> Result<(), StoreError> {
        for m in [self.file.metadata()?, fs::symlink_metadata(&self.path)?] {
            if !m.is_dir()
                || m.file_type().is_symlink()
                || m.mode() & 0o777 != 0o700
                || m.dev() != self.device
                || m.ino() != self.inode
                || m.uid() != self.uid
            {
                return Err(StoreError::UnsafeStore);
            }
        }
        Ok(())
    }
}

pub(super) struct FixtureCustody {
    root: DirectoryIdentity,
    profile: DirectoryIdentity,
    destination: String,
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    local_read: bool,
}
impl FixtureCustody {
    /// Root is generated internally, never supplied by runtime/renderer.
    pub(super) fn create(destination: &str) -> Result<(Arc<Self>, HostProfile), StoreError> {
        Self::create_mode(destination, false)
    }
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    pub(super) fn create_local_read(
        destination: &str,
    ) -> Result<(Arc<Self>, HostProfile), StoreError> {
        Self::create_mode(destination, true)
    }
    fn create_mode(
        destination: &str,
        local_read: bool,
    ) -> Result<(Arc<Self>, HostProfile), StoreError> {
        #[cfg(not(feature = "project-local-read-e2e-rehearsal"))]
        let _ = local_read;
        let parent = Path::new(ROOT_PARENT);
        let m = fs::symlink_metadata(parent)?;
        if !m.is_dir()
            || m.file_type().is_symlink()
            || (m.mode() & 0o022 != 0 && m.mode() & 0o1000 == 0)
            || parent.canonicalize()? != parent
        {
            return Err(StoreError::UnsafeStore);
        }
        let mut selected = None;
        for _ in 0..64 {
            let candidate = parent.join(format!(
                "pixh-project-initial-e2e-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            match builder.create(&candidate) {
                Ok(()) => {
                    selected = Some(candidate);
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        let root = DirectoryIdentity::capture(selected.ok_or(StoreError::Unavailable)?)?;
        if fs::read_dir(&root.path)?.next().is_some() {
            return Err(StoreError::UnsafeStore);
        }
        let profile = HostProfile::open(&root.path).map_err(|_| StoreError::UnsafeStore)?;
        let identity = DirectoryIdentity::capture(root.path.join(PROFILE))?;
        if identity.uid != root.uid
            || identity.device != root.device
            || profile.root() != identity.path
        {
            return Err(StoreError::UnsafeStore);
        }
        let custody = Arc::new(Self {
            root,
            profile: identity,
            destination: destination.to_owned(),
            #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
            local_read,
        });
        custody.check(profile.root())?;
        Ok((custody, profile))
    }
    pub(super) fn check(&self, profile: &Path) -> Result<(), StoreError> {
        self.root.check()?;
        self.profile.check()?;
        if profile != self.profile.path || self.profile.path != self.root.path.join(PROFILE) {
            return Err(StoreError::UnsafeStore);
        }
        Ok(())
    }
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    pub(super) fn local_read(&self) -> bool {
        self.local_read
    }
    pub(super) fn destination(&self) -> &str {
        &self.destination
    }
    pub(super) fn path_for_owner(&self) -> &Path {
        &self.profile.path
    }

    /// Explicitly after same actor and worker joined. Unknown entry, link,
    /// root replacement, or owned profile mismatch refuses before removal.
    pub(super) fn cleanup(&self, complete: bool) -> Result<(), StoreError> {
        self.check(&self.profile.path)?;
        let root_entries = fs::read_dir(&self.root.path)?.collect::<Result<Vec<_>, _>>()?;
        if root_entries.len() != 1 || root_entries[0].file_name() != PROFILE {
            return Err(StoreError::UnsafeStore);
        }
        let names = [
            LOCK,
            DB,
            PRE_TEAM_V2_BACKUP,
            PRE_TEAM_QUEUE_V4_BACKUP,
            PRE_PROJECT_TOOL_V5_BACKUP,
            "provider-profiles-v1.sqlite3",
        ];
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.profile.path)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().ok_or(StoreError::UnsafeStore)?;
            if !names.contains(&name) {
                return Err(StoreError::UnsafeStore);
            }
            let path = entry.path();
            let m = fs::symlink_metadata(&path)?;
            if !m.is_file()
                || m.file_type().is_symlink()
                || m.nlink() != 1
                || m.mode() & 0o077 != 0
                || m.dev() != self.profile.device
                || m.uid() != self.profile.uid
            {
                return Err(StoreError::UnsafeStore);
            }
            entries.push((path, m.dev(), m.ino()));
        }
        if complete && entries.len() != names.len() {
            return Err(StoreError::UnsafeStore);
        }
        // Validate the complete expected inventory before touching any file.
        for (path, dev, ino) in &entries {
            self.check(&self.profile.path)?;
            let m = fs::symlink_metadata(path)?;
            if !m.is_file()
                || m.file_type().is_symlink()
                || m.nlink() != 1
                || m.dev() != *dev
                || m.ino() != *ino
                || m.uid() != self.profile.uid
                || m.mode() & 0o077 != 0
            {
                return Err(StoreError::UnsafeStore);
            }
        }
        for (path, dev, ino) in entries {
            self.check(&self.profile.path)?;
            let m = fs::symlink_metadata(&path)?;
            if !m.is_file()
                || m.file_type().is_symlink()
                || m.nlink() != 1
                || m.dev() != dev
                || m.ino() != ino
                || m.uid() != self.profile.uid
                || m.mode() & 0o077 != 0
            {
                return Err(StoreError::UnsafeStore);
            }
            fs::remove_file(path)?;
        }
        self.check(&self.profile.path)?;
        fs::remove_dir(&self.profile.path)?;
        self.root.check()?;
        fs::remove_dir(&self.root.path)?;
        match fs::symlink_metadata(&self.root.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            _ => Err(StoreError::UnsafeStore),
        }
    }

    #[cfg(test)]
    pub(super) fn path(&self) -> &Path {
        &self.profile.path
    }
}
