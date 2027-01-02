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
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    continuation: bool,
}
// A separate read-only connection checks the durable v7 chain before the
// only writer joins, and from a fresh connection after it has joined.
// Retaining the original file descriptor prevents inode reuse from being
// mistaken for the same fixture. This remains controlled same-UID custody.
#[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
pub(super) struct TerminalReopenProof {
    db: fs::File,
    state: Catalog,
    head: Head,
    revision: u64,
    terminal_tag: u8,
}

impl FixtureCustody {
    /// Root is generated internally, never supplied by runtime/renderer.
    pub(super) fn create(destination: &str) -> Result<(Arc<Self>, HostProfile), StoreError> {
        Self::create_mode(destination, false, false)
    }
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    pub(super) fn create_local_read(
        destination: &str,
    ) -> Result<(Arc<Self>, HostProfile), StoreError> {
        Self::create_mode(destination, true, false)
    }
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub(super) fn create_continuation(
        destination: &str,
    ) -> Result<(Arc<Self>, HostProfile), StoreError> {
        Self::create_mode(destination, true, true)
    }
    fn create_mode(
        destination: &str,
        local_read: bool,
        continuation: bool,
    ) -> Result<(Arc<Self>, HostProfile), StoreError> {
        #[cfg(not(feature = "project-local-read-e2e-rehearsal"))]
        let _ = local_read;
        #[cfg(not(feature = "project-continuation-e2e-rehearsal"))]
        let _ = continuation;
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
            #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
            continuation,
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
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub(super) fn continuation(&self) -> bool {
        self.continuation
    }
    pub(super) fn destination(&self) -> &str {
        &self.destination
    }
    pub(super) fn path_for_owner(&self) -> &Path {
        &self.profile.path
    }

    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    fn check_closed_catalog_file(&self, db: &fs::File) -> Result<(), StoreError> {
        self.check(&self.profile.path)?;
        let path = self.profile.path.join(DB);
        check_file(&path, false)?;
        // A read-only proof must never recover even a rollback journal.
        check_sidecars(&self.profile.path)?;
        if check_file(&self.profile.path.join(format!("{DB}-journal")), true)? {
            return Err(StoreError::UnsafeStore);
        }
        let held = db.metadata()?;
        let named = fs::symlink_metadata(&path)?;
        for m in [&held, &named] {
            if !m.is_file()
                || m.file_type().is_symlink()
                || m.nlink() != 1
                || m.mode() & 0o077 != 0
                || m.dev() != self.profile.device
                || m.uid() != self.profile.uid
                || m.ino() != held.ino()
            {
                return Err(StoreError::UnsafeStore);
            }
        }
        Ok(())
    }

    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    fn read_terminal_catalog(
        &self,
        db: &fs::File,
        revision: u64,
        terminal_tag: u8,
    ) -> Result<(Catalog, Head), StoreError> {
        if !self.continuation() || !matches!(terminal_tag, 28 | 29) {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.check_closed_catalog_file(db)?;
        let conn = Connection::open_with_flags(
            self.profile.path.join(DB),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        if !conn.is_readonly(rusqlite::DatabaseName::Main)? {
            return Err(StoreError::UnsafeStore);
        }
        // Connection-local settings only. No setup(), migration, recovery,
        // actor reopen, replay, or journal-mode change is permitted.
        conn.pragma_update(None, "query_only", "ON")?;
        conn.pragma_update(None, "trusted_schema", "OFF")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.execute_batch("BEGIN DEFERRED TRANSACTION")?;
        let app: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        if app != APP_ID
            || schema_version(&conn)? != PRODUCT_TOOL_VERSION
            || !mode.eq_ignore_ascii_case("delete")
        {
            return Err(StoreError::UnsupportedSchema);
        }
        verify_schema(&conn, PRODUCT_TOOL_VERSION)?;
        check_health(&conn)?;
        // The existing strict decoder validates every chain digest, body
        // reference/byte payload, transition, and canonical reconstructed
        // result. It discards historical operation intents unconditionally.
        let (state, head) = reconstruct(&conn)?;
        let (committed, changed, payload): (i64, i64, Vec<u8>) = conn.query_row(
            "SELECT committed_revision,changed,payload FROM request_journal WHERE seq=?1",
            [sql_int(head.entries)?],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if head.revision != revision
            || state.revision != revision
            || unsigned(committed)? != revision
            || changed != 1
            || payload.first().copied() != Some(terminal_tag)
        {
            return Err(StoreError::CorruptState);
        }
        conn.execute_batch("ROLLBACK")?;
        conn.close().map_err(|(_, error)| error)?;
        self.check_closed_catalog_file(db)?;
        Ok((state, head))
    }

    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub(super) fn capture_terminal_reopen(
        &self,
        revision: u64,
        terminal_tag: u8,
    ) -> Result<TerminalReopenProof, StoreError> {
        self.check(&self.profile.path)?;
        check_file(&self.profile.path.join(DB), false)?;
        let db = fs::File::open(self.profile.path.join(DB))?;
        let (state, head) = self.read_terminal_catalog(&db, revision, terminal_tag)?;
        Ok(TerminalReopenProof {
            db,
            state,
            head,
            revision,
            terminal_tag,
        })
    }

    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    pub(super) fn verify_terminal_reopen(
        &self,
        proof: TerminalReopenProof,
    ) -> Result<(), StoreError> {
        let (state, head) =
            self.read_terminal_catalog(&proof.db, proof.revision, proof.terminal_tag)?;
        if state != proof.state || head != proof.head {
            return Err(StoreError::CorruptState);
        }
        Ok(())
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
