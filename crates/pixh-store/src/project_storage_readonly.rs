//! Explicit Linux v5/v7 read-only support. The caller transfers the
//! already exclusively leased HostProfile. No database creation, recovery
//! journal deletion, migration, provider metadata, execution or new writer.
//! This is not an adversarial same-UID filesystem sandbox.
use super::*;
use std::{os::unix::fs::MetadataExt, path::PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    device: u64,
    inode: u64,
    uid: u32,
    mode: u32,
    links: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Stamp {
    fn from(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            uid: meta.uid(),
            mode: meta.mode(),
            links: meta.nlink(),
            bytes: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}
// Read only the fixed SQLite header while the exclusive HostProfile is
// held. This is a routing hint, never a schema/backup authorization. Short
// or non-v7 files go through the existing ordinary open path and its full
// guards. A positive v7 hint must still pass full verified read-only custody.
#[cfg(feature = "project-storage-ordinary-team")]
pub(super) fn native_startup_v7_header(profile: &HostProfile) -> Result<bool, StoreError> {
    use std::io::Read as _;
    let path = profile.root().join(DB);
    if !check_file(&path, true)? {
        return Ok(false);
    }
    let node = HeldNode::open(path, false)?;
    let mut header = [0u8; 64];
    let result = (&node.handle).read_exact(&mut header);
    node.verify()?;
    match result {
        Ok(()) => Ok(&header[..16] == b"SQLite format 3\0"
            && i32::from_be_bytes(
                header[60..64]
                    .try_into()
                    .map_err(|_| StoreError::CorruptState)?,
            ) as i64
                == PRODUCT_TOOL_VERSION),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error.into()),
    }
}
struct HeldNode {
    path: PathBuf,
    handle: fs::File,
    stamp: Stamp,
    directory: bool,
}
impl HeldNode {
    fn stamp(path: &Path, directory: bool) -> Result<Stamp, StoreError> {
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink()
            || meta.mode() & 0o077 != 0
            || if directory {
                !meta.is_dir()
            } else {
                !meta.is_file() || meta.nlink() != 1 || meta.len() > MAX_DB_BYTES
            }
        {
            return Err(StoreError::UnsafeStore);
        }
        Ok(Stamp::from(&meta))
    }
    fn open(path: PathBuf, directory: bool) -> Result<Self, StoreError> {
        let stamp = Self::stamp(&path, directory)?;
        let handle = fs::File::open(&path)?;
        let node = Self {
            path,
            handle,
            stamp,
            directory,
        };
        node.verify()?;
        Ok(node)
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
    fn verify_identity(&self) -> Result<(), StoreError> {
        let stable = |stamp: Stamp| {
            (
                stamp.device,
                stamp.inode,
                stamp.uid,
                stamp.mode,
                stamp.links,
            )
        };
        if stable(Self::stamp(&self.path, self.directory)?) != stable(self.stamp)
            || stable(Stamp::from(&self.handle.metadata()?)) != stable(self.stamp)
        {
            return Err(StoreError::UnsafeStore);
        }
        Ok(())
    }
    fn verify(&self) -> Result<(), StoreError> {
        if Self::stamp(&self.path, self.directory)? != self.stamp
            || Stamp::from(&self.handle.metadata()?) != self.stamp
        {
            return Err(StoreError::UnsafeStore);
        }
        Ok(())
    }
}

#[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
/// Preview-time held catalog identity and exact preimage. The normal actor
/// retains its original lease. No backup is created or opened by preview.
pub(super) struct ProjectStorageMigrationCustody {
    root: HeldNode,
    database: HeldNode,
    source_sha256: [u8; 32],
}
#[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
impl ProjectStorageMigrationCustody {
    pub(super) fn capture(profile: &HostProfile) -> Result<Self, StoreError> {
        reject_legacy(profile.root())?;
        let root = HeldNode::open(profile.root().to_owned(), true)?;
        let database = HeldNode::open(profile.root().join(DB), false)?;
        if root.stamp.uid != database.stamp.uid || root.stamp.device != database.stamp.device {
            return Err(StoreError::UnsafeStore);
        }
        no_backup_sidecars(&database.path)?;
        let source_sha256 = Sha256::digest(private_database_bytes(&database.path)?).into();
        let custody = Self {
            root,
            database,
            source_sha256,
        };
        custody.verify_precommit(profile)?;
        Ok(custody)
    }
    pub(super) fn verify_precommit(&self, profile: &HostProfile) -> Result<(), StoreError> {
        if profile.root() != self.root.path || self.database.path != self.root.path.join(DB) {
            return Err(StoreError::UnsafeStore);
        }
        reject_legacy(profile.root())?;
        self.root.verify()?;
        self.database.verify()?;
        no_backup_sidecars(&self.database.path)?;
        if <[u8; 32]>::from(Sha256::digest(private_database_bytes(&self.database.path)?))
            != self.source_sha256
        {
            return Err(StoreError::UnsafeStore);
        }
        self.root.verify()?;
        self.database.verify()
    }
    /// The schema pragma and exclusively created backup may legitimately
    /// change timestamps. Require the same held root/DB identities, exact
    /// prior byte digest in the actual backup, and verified old prefix.
    pub(super) fn verify_committed(
        &self,
        profile: &HostProfile,
        active: &Connection,
        head: Head,
    ) -> Result<(), StoreError> {
        if profile.root() != self.root.path || self.database.path != self.root.path.join(DB) {
            return Err(StoreError::UnsafeStore);
        }
        self.root.verify_identity()?;
        self.database.verify_identity()?;
        no_backup_sidecars(&self.database.path)?;
        let predecessor = HeldNode::open(self.root.path.join(PRE_PROJECT_TOOL_V5_BACKUP), false)?;
        if predecessor.stamp.uid != self.root.stamp.uid
            || predecessor.stamp.device != self.root.stamp.device
            || predecessor.stamp.inode == self.database.stamp.inode
            || <[u8; 32]>::from(Sha256::digest(private_database_bytes(&predecessor.path)?))
                != self.source_sha256
        {
            return Err(StoreError::UnsafeStore);
        }
        verify_predecessor(active, head, &predecessor)?;
        predecessor.verify()?;
        self.root.verify_identity()?;
        self.database.verify_identity()?;
        no_backup_sidecars(&self.database.path)
    }
}

/// Ordinary explicitly read-only profile custody, distinct from all private
/// synthetic project fixture modes. Nothing here mints a durable grant.
pub(super) struct ProjectStorageReadOnlyCustody {
    root: HeldNode,
    database: HeldNode,
    predecessor: Option<HeldNode>,
    version: i64,
}
impl ProjectStorageReadOnlyCustody {
    pub(super) fn verify_nodes(&self, profile: &HostProfile) -> Result<(), StoreError> {
        self.verify_nodes_with_root_policy(profile, false)
    }
    fn verify_nodes_with_root_policy(
        &self,
        profile: &HostProfile,
        provider_sidecars: bool,
    ) -> Result<(), StoreError> {
        if profile.root() != self.root.path || self.database.path != self.root.path.join(DB) {
            return Err(StoreError::UnsafeStore);
        }
        reject_legacy(profile.root())?;
        // Only the already approved model-compatible writer can maintain
        // the fixed provider catalog sidecar. Root identity remains held;
        // the active catalog and predecessor retain full stamps.
        if provider_sidecars {
            #[cfg(feature = "project-storage-ordinary-model")]
            self.root.verify_identity()?;
            #[cfg(not(feature = "project-storage-ordinary-model"))]
            return Err(StoreError::CapabilitiesDisabled);
        } else {
            self.root.verify()?;
        }
        self.database.verify()?;
        // This slice never attempts hot rollback recovery. It never attempts hot rollback recovery
        // and never removes any existing journal, WAL or shared memory.
        no_backup_sidecars(&self.database.path)?;
        if self.database.stamp.uid != self.root.stamp.uid
            || self.database.stamp.device != self.root.stamp.device
        {
            return Err(StoreError::UnsafeStore);
        }
        match (&self.predecessor, self.version) {
            (None, TEAM_QUEUE_VERSION) => {}
            (Some(old), PRODUCT_TOOL_VERSION) => {
                if old.path != self.root.path.join(PRE_PROJECT_TOOL_V5_BACKUP)
                    || old.stamp.uid != self.root.stamp.uid
                    || old.stamp.device != self.root.stamp.device
                    || old.stamp.inode == self.database.stamp.inode
                {
                    return Err(StoreError::UnsafeStore);
                }
                old.verify()?;
                no_backup_sidecars(&old.path)?;
            }
            _ => return Err(StoreError::UnsupportedSchema),
        }
        Ok(())
    }

    /// Recheck the actual held profile, immutable active file and predecessor
    /// after a readback. The existing actor's cached state must still be
    /// exactly the current reconstructed state and head.
    pub(super) fn verify(
        &self,
        profile: &HostProfile,
        connection: &Connection,
        state: &Catalog,
        head: Head,
    ) -> Result<(), StoreError> {
        self.verify_nodes(profile)?;
        validate_connection(connection, self.version)?;
        let actual = reconstruct(connection)?;
        if actual.0 != *state || actual.1 != head {
            return Err(StoreError::CorruptState);
        }
        if let Some(predecessor) = &self.predecessor {
            verify_predecessor(connection, head, predecessor)?;
        }
        self.verify_nodes(profile)
    }
    pub(super) fn version(&self) -> i64 {
        self.version
    }
    pub(super) fn predecessor_verified(&self) -> bool {
        self.predecessor.is_some()
    }
}

/// The helper retains the original exclusive HostProfile and owns only a
/// read-only SQLite handle. The eventual CatalogActor may move these parts
/// into its own storage, retaining custody and a central read-only gate.
pub(super) struct VerifiedReadOnlyProjectStorage {
    // Drop SQLite before releasing the sole profile lease on a refused or
    // abandoned pre-actor preview.
    pub(super) conn: Connection,
    pub(super) profile: HostProfile,
    pub(super) state: Catalog,
    pub(super) head: Head,
    pub(super) custody: ProjectStorageReadOnlyCustody,
}

fn open_connection(path: &Path) -> Result<Connection, StoreError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(Duration::from_millis(500))?;
    // These are per-connection settings, never a storage schema migration.
    conn.pragma_update(None, "trusted_schema", "OFF")?;
    conn.pragma_update(None, "query_only", "ON")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    Ok(conn)
}
fn validate_connection(conn: &Connection, version: i64) -> Result<(), StoreError> {
    validate_connection_mode(conn, version, true)
}
fn validate_connection_mode(
    conn: &Connection,
    version: i64,
    readonly: bool,
) -> Result<(), StoreError> {
    if conn.is_readonly(rusqlite::DatabaseName::Main)? != readonly
        || conn.query_row("PRAGMA query_only", [], |r| r.get::<_, i64>(0))? != i64::from(readonly)
        || conn.query_row("PRAGMA trusted_schema", [], |r| r.get::<_, i64>(0))? != 0
        || conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))? != 1
        || conn.query_row("PRAGMA temp_store", [], |r| r.get::<_, i64>(0))? != 2
    {
        return Err(StoreError::UnsafeStore);
    }
    let app: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    if app != APP_ID
        || schema_version(conn)? != version
        || !matches!(version, TEAM_QUEUE_VERSION | PRODUCT_TOOL_VERSION)
    {
        return Err(StoreError::UnsupportedSchema);
    }
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(StoreError::UnsupportedSchema);
    }
    let page = unsigned(conn.query_row("PRAGMA page_size", [], |r| r.get(0))?)?;
    let pages = unsigned(conn.query_row("PRAGMA page_count", [], |r| r.get(0))?)?;
    if !(512..=65536).contains(&page) || !page.is_power_of_two() || pages > MAX_DB_BYTES / page {
        return Err(StoreError::Bound);
    }
    verify_schema(conn, version)?;
    check_health(conn)
}

/// Exact old v5 journal rows and associated body bytes must be the prefix
/// of the current verified v7 history. The backup itself must be a valid,
/// idle selected v5 catalog, as required by actual migration. This is a
/// compatibility/corruption check, NOT proof of past human consent.
fn verify_predecessor(
    active: &Connection,
    active_head: Head,
    predecessor: &HeldNode,
) -> Result<(), StoreError> {
    predecessor.verify()?;
    no_backup_sidecars(&predecessor.path)?;
    let old = open_connection(&predecessor.path)?;
    validate_connection(&old, TEAM_QUEUE_VERSION)?;
    let (old_state, old_head) = reconstruct(&old)?;
    if old_head.entries == 0
        || old_head.entries > active_head.entries
        || old_head.revision > active_head.revision
        || old_state.selected.is_none()
        || old_state.desks.values().any(|desk| {
            desk.workspace
                .list()
                .any(|run| run.phase != RunPhase::Closed)
        })
    {
        return Err(StoreError::CorruptState);
    }
    // Separate bounded read-only connections, no ATTACH or arbitrary SQL.
    // Compare exact typed cells, including the original body bytes. Both
    // schemas and all references/counts/hash chains were reconstructed.
    const OLD_ROWS: &str = "SELECT j.seq,j.request_id,j.prior_revision,j.committed_revision,j.changed,j.payload,j.digest,b.body FROM request_journal j LEFT JOIN transcript_body b ON b.request_id=j.request_id ORDER BY j.seq";
    const CURRENT_PREFIX: &str = "SELECT j.seq,j.request_id,j.prior_revision,j.committed_revision,j.changed,j.payload,j.digest,b.body FROM request_journal j LEFT JOIN transcript_body b ON b.request_id=j.request_id WHERE j.seq<=?1 ORDER BY j.seq";
    let mut old_query = old.prepare(OLD_ROWS)?;
    let mut current_query = active.prepare(CURRENT_PREFIX)?;
    let mut old_rows = old_query.query([])?;
    let mut current_rows =
        current_query.query([i64::try_from(old_head.entries).map_err(|_| StoreError::Bound)?])?;
    let mut matched = 0u64;
    while let Some(left) = old_rows.next()? {
        let right = current_rows.next()?.ok_or(StoreError::CorruptState)?;
        for column in 0..8 {
            if left.get::<_, rusqlite::types::Value>(column)?
                != right.get::<_, rusqlite::types::Value>(column)?
            {
                return Err(StoreError::CorruptState);
            }
        }
        matched = matched
            .checked_add(1)
            .filter(|n| *n <= MAX_ENTRIES)
            .ok_or(StoreError::Bound)?;
    }
    if matched != old_head.entries || current_rows.next()?.is_some() {
        return Err(StoreError::CorruptState);
    }
    drop(old_rows);
    drop(current_rows);
    drop(old_query);
    drop(current_query);
    drop(old);
    predecessor.verify()?;
    no_backup_sidecars(&predecessor.path)
}

impl VerifiedReadOnlyProjectStorage {
    /// Explicit already-existing v5/v7 read-only support. Unlike ordinary
    /// open this never calls ensure_db or setup and cannot create a catalog.
    pub(super) fn open(profile: HostProfile) -> Result<Self, StoreError> {
        let path = profile.root().to_owned();
        reject_legacy(&path)?;
        let root = HeldNode::open(path.clone(), true)?;
        let database = HeldNode::open(path.join(DB), false)?;
        no_backup_sidecars(&database.path)?;
        let conn = open_connection(&database.path)?;
        let version = schema_version(&conn)?;
        validate_connection(&conn, version)?;
        let (state, head) = reconstruct(&conn)?;
        let predecessor = if version == PRODUCT_TOOL_VERSION {
            Some(HeldNode::open(
                path.join(PRE_PROJECT_TOOL_V5_BACKUP),
                false,
            )?)
        } else {
            None
        };
        let custody = ProjectStorageReadOnlyCustody {
            root,
            database,
            predecessor,
            version,
        };
        custody.verify(&profile, &conn, &state, head)?;
        Ok(Self {
            profile,
            conn,
            state,
            head,
            custody,
        })
    }
}

#[cfg(feature = "project-storage-ordinary-compat")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompatibleV7OpenKind {
    Local,
    #[cfg(feature = "project-storage-ordinary-model")]
    Model,
    #[cfg(feature = "project-storage-ordinary-team")]
    Team,
    #[cfg(feature = "project-storage-project-initial")]
    ProjectInitial,
    #[cfg(feature = "project-storage-project-recovery")]
    ProjectRecovery,
}
#[cfg(feature = "project-storage-ordinary-compat")]
impl CompatibleV7OpenKind {
    #[cfg(feature = "project-storage-project-initial")]
    pub(super) fn is_project_initial(self) -> bool {
        matches!(self, Self::ProjectInitial)
    }
    #[cfg(feature = "project-storage-project-recovery")]
    pub(super) fn is_project_recovery(self) -> bool {
        matches!(self, Self::ProjectRecovery)
    }
    pub(super) fn is_model(self) -> bool {
        #[cfg(feature = "project-storage-ordinary-model")]
        {
            matches!(self, Self::Model) || self.is_team()
        }
        #[cfg(not(feature = "project-storage-ordinary-model"))]
        {
            let _ = self;
            false
        }
    }
    pub(super) fn is_team(self) -> bool {
        #[cfg(feature = "project-storage-ordinary-team")]
        {
            matches!(self, Self::Team)
        }
        #[cfg(not(feature = "project-storage-ordinary-team"))]
        {
            let _ = self;
            false
        }
    }
}
#[cfg(feature = "project-storage-ordinary-compat")]
pub(super) struct CompatibleV7Custody(ProjectStorageReadOnlyCustody, CompatibleV7OpenKind, bool);
#[cfg(feature = "project-storage-ordinary-compat")]
impl CompatibleV7Custody {
    #[cfg(feature = "project-storage-ordinary-model")]
    pub(super) fn model_compatible(&self) -> bool {
        self.1.is_model()
    }
    #[cfg(feature = "project-storage-project-initial")]
    pub(super) fn project_initial(&self) -> bool {
        self.1.is_project_initial()
    }
    #[cfg(feature = "project-storage-project-recovery")]
    pub(super) fn project_recovery(&self) -> bool {
        self.1.is_project_recovery()
    }
    #[cfg(feature = "project-storage-ordinary-team")]
    pub(super) fn team_compatible(&self) -> bool {
        self.1.is_team()
    }
    #[cfg(feature = "project-storage-ordinary-model")]
    pub(super) fn grant_provider_sidecars(
        &mut self,
        profile: &HostProfile,
    ) -> Result<(), StoreError> {
        let permitted = self.model_compatible();
        #[cfg(feature = "project-storage-project-initial")]
        let permitted = permitted || self.project_initial();
        if !permitted {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.0.verify_nodes(profile)?;
        self.2 = true;
        Ok(())
    }
    pub(super) fn verify_nodes(&self, profile: &HostProfile) -> Result<(), StoreError> {
        self.0.verify_nodes_with_root_policy(profile, self.2)
    }
    // Called only after the existing actor's transaction has returned. The
    // live catalog may have changed; the retained predecessor may not.
    pub(super) fn refresh(
        &mut self,
        profile: &HostProfile,
        conn: &Connection,
        state: &Catalog,
        head: Head,
    ) -> Result<(), StoreError> {
        let provider_sidecars = self.2;
        let custody = &mut self.0;
        custody.root.verify_identity()?;
        custody.database.verify_identity()?;
        for node in [&mut custody.root, &mut custody.database] {
            let next = HeldNode::stamp(&node.path, node.directory)?;
            if Stamp::from(&node.handle.metadata()?) != next {
                return Err(StoreError::UnsafeStore);
            }
            node.stamp = next;
        }
        custody.verify_nodes_with_root_policy(profile, provider_sidecars)?;
        if metadata(conn)? != head
            || state.revision != head.revision
            || schema_version(conn)? != PRODUCT_TOOL_VERSION
        {
            return Err(StoreError::CorruptState);
        }
        custody.verify_nodes_with_root_policy(profile, provider_sidecars)
    }
}

#[cfg(feature = "project-storage-ordinary-compat")]
impl VerifiedReadOnlyProjectStorage {
    // No project or fixture history is eligible. The separate model policy
    // admits only ordinary captured, fenced prior model uncertainty.
    pub(super) fn verify_compatible(&self, kind: CompatibleV7OpenKind) -> Result<(), StoreError> {
        self.custody
            .verify(&self.profile, &self.conn, &self.state, self.head)?;
        if self.custody.version() != PRODUCT_TOOL_VERSION || !self.custody.predecessor_verified() {
            return Err(StoreError::UnsupportedSchema);
        }
        #[cfg(feature = "project-storage-project-recovery")]
        if kind.is_project_recovery() {
            crate::project_recovery::capture_recovery(&self.state)?;
            return Ok(());
        }
        #[cfg(feature = "project-storage-project-initial")]
        let closed_project_history = kind.is_project_initial();
        #[cfg(not(feature = "project-storage-project-initial"))]
        let closed_project_history = false;
        #[cfg(feature = "project-storage-project-initial")]
        if closed_project_history && !self.state.project_initial_run_idle() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.state.desks.values().any(|desk| {
            (!closed_project_history && !desk.project_runs.is_empty())
                || desk.workspace.list().any(|run| {
                    if run.phase == RunPhase::Closed {
                        return false;
                    }
                    if let Some(binding) = desk
                        .team_runs
                        .bindings()
                        .find(|binding| binding.key == run.key)
                    {
                        if !kind.is_team() || desk.models.contains_key(&run.key.run) {
                            return true;
                        }
                        // Exact ordinary prior cohort only. No project state,
                        // live worker, result or previous terminal assertion.
                        return !matches!(
                            run.phase,
                            RunPhase::Queued | RunPhase::DispatchUncertain
                        ) || (run.phase == RunPhase::Queued) != run.fence.is_none()
                            || run.result_id.is_some()
                            || !desk
                                .team_runs
                                .read_execution(
                                    &desk.workspace,
                                    self.state.revision,
                                    binding.task.task,
                                )
                                .is_ok_and(|prior| {
                                    prior.is_some_and(|prior| {
                                        prior.binding == *binding
                                            && prior.run == *run
                                            && prior.result.is_none()
                                            && prior.termination.is_none()
                                    })
                                });
                    }
                    if let Some(binding) = desk.models.get(&run.key.run) {
                        return !kind.is_model()
                            || binding.key != run.key
                            || run.phase != RunPhase::DispatchUncertain
                            || run.fence.is_none()
                            || run.result_id.is_some()
                            || desk.model_ends.contains_key(&run.key.run);
                    }
                    run.phase != RunPhase::Queued
                })
        }) {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(feature = "tool-execution-rehearsal")]
        if self
            .state
            .desks
            .values()
            .any(|desk| !desk.tool_fixtures.is_empty())
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }

    pub(super) fn into_compatible(
        self,
        kind: CompatibleV7OpenKind,
    ) -> Result<CatalogStore, StoreError> {
        self.verify_compatible(kind)?;
        let Self {
            profile,
            conn,
            state,
            head,
            custody,
        } = self;
        // The same lease stays held. Drop the read-only connection BEFORE
        // opening exactly one writable handle; never use ordinary setup.
        drop(conn);
        custody.verify_nodes(&profile)?;
        let mut conn = Connection::open_with_flags(
            &custody.database.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(Duration::from_millis(500))?;
        conn.pragma_update(None, "trusted_schema", "OFF")?;
        conn.pragma_update(None, "query_only", "OFF")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "synchronous", "EXTRA")?;
        custody.verify_nodes(&profile)?;
        validate_connection_mode(&conn, PRODUCT_TOOL_VERSION, false)?;
        if conn.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0))? != 3 {
            return Err(StoreError::UnsafeStore);
        }
        let page = unsigned(conn.query_row("PRAGMA page_size", [], |r| r.get(0))?)?;
        let max = MAX_DB_BYTES / page;
        let actual =
            unsigned(conn.query_row(&format!("PRAGMA max_page_count={max}"), [], |r| r.get(0))?)?;
        if actual != max {
            return Err(StoreError::Bound);
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        validate_connection_mode(&tx, PRODUCT_TOOL_VERSION, false)?;
        let actual = reconstruct(&tx)?;
        if actual.0 != state || actual.1 != head {
            return Err(StoreError::RevisionConflict);
        }
        let predecessor = custody
            .predecessor
            .as_ref()
            .ok_or(StoreError::CorruptState)?;
        verify_predecessor(&tx, head, predecessor)?;
        custody.verify_nodes(&profile)?;
        tx.rollback()?;
        custody.verify_nodes(&profile)?;
        if metadata(&conn)? != head {
            return Err(StoreError::CorruptState);
        }
        Ok(CatalogStore {
            conn,
            state,
            head,
            profile,
            poisoned: false,
            #[cfg(feature = "provider-protocol-journal")]
            protocol_worker_claim: None,
            #[cfg(feature = "team-profile-set-activation")]
            team_profile_set_lock: false,
            #[cfg(feature = "project-initial-e2e-rehearsal")]
            initial_fixture: None,
            project_storage_readonly: None,
            project_migration_sealed: false,
            project_storage_compatible: Some(CompatibleV7Custody(custody, kind, false)),
        })
    }
}
